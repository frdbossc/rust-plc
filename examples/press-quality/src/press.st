(* Press controller with two tasks: Press runs every 1 ms to handle safety, faults, 1 ms force
   sampling, and the reject valve; Quality runs every 20 ms to inspect each completed force curve.

   Build, then run on the simulator:
     plcctl build examples/press-quality
     plc-runtime --project examples/press-quality --fieldbus sim --no-rt
   All inputs are off then (including the live-zero load-cell input %IW64 = 0), so the sensor
   broken-wire alarm trips at once and the press can't start. The files in tests/ show which
   inputs a start needs.

   The emergency stop and safety light curtain cut press hydraulic power in hardware. The program
   only follows. *)
PROGRAM Press
VAR
    SafetyOk AT %IX0.0 : BOOL; // contact of the external safety relay
    RawIsDown AT %IX0.1 : BOOL; // ram-down stroke switch, on while pressing
    StartButton AT %IX0.2 : BOOL;
    StopOk AT %IX0.3 : BOOL; // stop button, normally closed: off when pressed
    // or when its wire is broken
    ResetButton AT %IX0.4 : BOOL; // after a fault
    Sensor AT %IW64 : INT; // live-zero load cell: 1000 = 0 N, 0.1 N per count
    PressEnable AT %QX0.0 : BOOL;
    RejectValve AT %QX0.1 : BOOL;
    AlarmLamp AT %QX0.2 : BOOL;
    RunLamp AT %QX0.3 : BOOL; // the program runs
END_VAR
VAR CONSTANT
    MaxSamples : INT := 200; // at most 200 ms of force samples per stroke
    // Live-zero load-cell scaling (matching 2..10 V transmitter wiring): 0 V (raw 0) is an open
    // wire or unpowered amplifier, not 0 N. 1000 = 0.0 N, 13000 = 1200.0 N, < 500 = broken wire.
    ZeroRawForce : INT := 1000;
    MinRawForce : INT := 500;
    MaxRawForce : INT := 13000;
    RejectPulseTime : TIME := T#150ms;
END_VAR
VAR
    FirstScan : BOOL; // after a START of the PLC
    Start, Reset : R_TRIG;
    StartPressed, ResetPressed : BOOL; // on for one scan
    DownSwitch : SwitchFilter; // 3 ms on/off debounce for RawIsDown
    IsDown : BOOL; // debounced ram-down state
    StuckTimer : TON; // trips at 200 ms before sample 201 can be dropped
    SensorBad : BOOL; // load cell overload or broken wire (< MinRawForce)
    OverrunNow : BOOL; // a stroke completed before Quality evaluated the previous one
    // What went wrong. Each fault has its own latch so simultaneous faults never hide each
    // other.
    StuckFault : SR;
    SensorFault : SR;
    QualityOverrunFault : SR;
    AnyFault : BOOL;
    // Alarms, one for each fault plus safety status.
    StuckAlarm : ALARM := (Text := 'The press-down switch stayed on for 200 ms: check ram and switch');
    SensorAlarm : ALARM := (Text := 'Load-cell overload or broken wire: check press and sensor');
    QualityOverrunAlarm : ALARM := (Text := 'A new stroke finished before Quality evaluated the previous one');
    SafetyAlarm : ALARM := (Text := 'The safety relay is off', Class := AlarmClass#Info);
    // Sampling, handoff, and reject pulse state (non-retain: reset together on power cycle).
    Now : Stroke;
    i : INT;
    CountedVerdict : UDINT; // last verdict number added to Good/Rejected counters
    DismissedStroke : UDINT; // strokes at or before the last stop don't trigger Reject or count
    Rejecting : BOOL; // TRUE during the bounded 150 ms reject pulse
    RejectTimer : TON;
END_VAR
VAR RETAIN // kept across a power restart of the PLC
    StrokesTotal : UDINT; // completed strokes submitted to Quality
    StrokesGood : UDINT; // evaluated strokes that passed while running
    StrokesRejected : UDINT; // evaluated strokes that fired the reject valve
END_VAR

    // Variables keep their value while the PLC is in STOP, but outputs go off. So RunLamp is
    // still off in the first scan after every START, also at power-up. A button that is on in
    // that scan doesn't count: it is stuck, or somebody pressed it before the PLC was ready.
    FirstScan := NOT RunLamp;
    RunLamp := TRUE;
    Start(CLK := StartButton);
    Reset(CLK := ResetButton);
    StartPressed := Start.Q AND NOT FirstScan;
    ResetPressed := Reset.Q AND NOT FirstScan;

    // Debounce the mechanical press-down switch (3 ms on and off).
    DownSwitch(Signal := RawIsDown);
    IsDown := DownSwitch.State;

    // Stop goes before start, and nothing starts by itself: not at power-up, not when the
    // safety relay comes back, and not after a fault reset. Also refuse to energize the press
    // while the ram-down switch is active or still settling (prevents starting into a jammed
    // ram or stuck switch).
    IF NOT SafetyOk OR NOT StopOk OR AnyFault THEN
        PressEnable := FALSE;
    ELSIF StartPressed AND NOT RawIsDown AND NOT IsDown THEN
        PressEnable := TRUE;
    END_IF;

    // Faults. Evaluated before sampling and outputs so any fault drops PressEnable and
    // RejectValve in the same scan. Setting goes first in an SR, so there is no reset while a
    // fault cause is still present.
    // StuckTimer uses 200 ms so sample 201 can never be silently dropped.
    StuckTimer(IN := PressEnable AND IsDown, PT := T#200ms);
    SensorBad := Sensor > MaxRawForce OR Sensor < MinRawForce;
    // Never silently overwrite an unevaluated LastStroke when cycles arrive faster than Quality.
    OverrunNow := PressEnable AND NOT IsDown AND i > 0 AND LastStroke.Number > 0 AND LastVerdict.Number < LastStroke.Number;
    StuckFault(S1 := StuckTimer.Q OR (StuckFault.Q1 AND (RawIsDown OR IsDown)), R := ResetPressed);
    SensorFault(S1 := SensorBad, R := ResetPressed);
    QualityOverrunFault(
        S1 := OverrunNow OR (QualityOverrunFault.Q1 AND LastStroke.Number > 0 AND LastVerdict.Number < LastStroke.Number),
        R := ResetPressed
    );
    AnyFault := StuckFault.Q1 OR SensorFault.Q1 OR QualityOverrunFault.Q1;
    AlarmLamp := AnyFault;
    IF AnyFault THEN
        PressEnable := FALSE;
    END_IF;

    // Sample the load cell at 1 ms while the press is enabled and pressing down. Stopping
    // mid-stroke discards partial samples so Quality never evaluates an interrupted part.
    IF NOT PressEnable THEN
        i := 0;
        DismissedStroke := LastStroke.Number;
    ELSIF IsDown THEN
        IF i < MaxSamples THEN
            IF i = 0 THEN
                Now.Overflow := FALSE;
            END_IF;
            i := i + 1;
            Now.Force[i] := INT_TO_REAL(Sensor - ZeroRawForce) * 0.1;
        ELSE
            // Defense-in-depth: StuckTimer trips at 200 ms, and Overflow ensures Quality can
            // never pass a truncated curve as good.
            Now.Overflow := TRUE;
        END_IF;
    ELSIF i > 0 THEN
        Now.Number := Now.Number + 1;
        Now.Count := i;
        // One whole-struct assignment writes the full stroke atomically between statements
        // (R-16.3.1, R-16.3.2), so Quality never sees half of a stroke.
        LastStroke := Now;
        StrokesTotal := StrokesTotal + 1;
        i := 0;
    END_IF;

    // Expire or cancel any active reject pulse before checking for a new bad verdict, so a new
    // bad verdict arriving on the exact scan a previous pulse ends starts a fresh 150 ms pulse.
    RejectTimer(IN := PressEnable AND Rejecting, PT := RejectPulseTime);
    IF NOT PressEnable OR RejectTimer.Q THEN
        Rejecting := FALSE;
    END_IF;

    // Process each newly evaluated verdict only while running and not dismissed by a stop or
    // fault. Press is faster than Quality, so Quality never interrupts Press between reading
    // LastVerdict.Number and LastVerdict.IsGood. A bad verdict starts the 150 ms reject pulse
    // and increments StrokesRejected together, so StrokesRejected never counts a part whose
    // reject valve did not fire.
    IF PressEnable AND LastVerdict.Number > CountedVerdict AND LastVerdict.Number > DismissedStroke THEN
        CountedVerdict := LastVerdict.Number;
        IF LastVerdict.IsGood THEN
            StrokesGood := StrokesGood + 1;
        ELSE
            StrokesRejected := StrokesRejected + 1;
            Rejecting := TRUE;
            RejectTimer(IN := FALSE, PT := RejectPulseTime);
        END_IF;
    END_IF;

    RejectValve := PressEnable AND Rejecting;

    // Alarms, one for each fault plus safety status. The reset button also acknowledges.
    StuckAlarm(Signal := StuckFault.Q1, Ack := ResetPressed);
    SensorAlarm(Signal := SensorFault.Q1, Ack := ResetPressed);
    QualityOverrunAlarm(Signal := QualityOverrunFault.Q1, Ack := ResetPressed);
    SafetyAlarm(Signal := NOT SafetyOk);
END_PROGRAM

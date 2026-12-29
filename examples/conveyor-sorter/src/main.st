(* Conveyor sorter: sees each part at a photoeye, and pushes it off the belt after a fixed
   distance.

   Build, then run on the simulator:
     plcctl build examples/conveyor-sorter
     plc-runtime --project examples/conveyor-sorter --fieldbus sim --no-rt
   All inputs are off then, so the belt can't start. The files in tests/ show which inputs a
   start needs.

   One thing gives no alarm: a photoeye that stays on. Parts then go past without being seen,
   and only PartsSeen shows it, because it stands still.

   The emergency stop cuts the power of belt and valve in hardware. The program only follows. *)

PROGRAM Main
VAR
    SafetyOk      AT %IX0.0 : BOOL;    // contact of the safety relay
    BeamFree      AT %IX0.1 : BOOL;    // photoeye, on without a part. So a broken wire looks
                                       // like a part that never leaves, and gives an alarm
    StartButton   AT %IX0.2 : BOOL;
    StopOk        AT %IX0.3 : BOOL;    // stop button, normally closed: off when somebody
                                       // presses it, and also when its wire is broken
    ResetButton   AT %IX0.4 : BOOL;    // after a fault
    BeltPosition  AT %ID80  : DINT;    // encoder, in counts
    BeltRun       AT %QX0.0 : BOOL;
    DiverterValve AT %QX0.1 : BOOL;
    AlarmLamp     AT %QX0.2 : BOOL;
    RunLamp       AT %QX0.3 : BOOL;    // the program runs
END_VAR
VAR
    FirstScan    : BOOL;               // after a START of the PLC
    Start, Reset : R_TRIG;
    StartPressed, ResetPressed : BOOL; // on for one scan
    Pusher       : Diverter;
    Blocked      : TON;                // a jam at the photoeye, or it is dirty or broken
    // What went wrong. Each one has its own memory, so one fault never hides the other.
    LateFault    : SR;                 // a part never came to the diverter: the belt slips, or the
                                       // encoder is broken or turns the wrong way
    EyeFault     : SR;
    AnyFault     : BOOL;
    // These only tell people. Each one is in the list of alarms with its text.
    LateAlarm    : ALARM := (Text := 'A part never came to the diverter: check belt and encoder');
    EyeAlarm     : ALARM := (Text := 'The photoeye is blocked for 5 s: look for a jam');
    SafetyAlarm  : ALARM := (Text := 'The safety relay is off', Class := AlarmClass#Info);
END_VAR
VAR RETAIN                             // also after a restart of the PLC
    PartsSeen   : UDINT;               // at the photoeye
    PartsPushed : UDINT;               // less, when parts are too close together or the belt stops
    Infeed      : PartSensor;          // so a part that stands there isn't seen twice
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

    // Stop goes before start, and nothing starts by itself: not at power-up, and not when the
    // safety relay comes back. BeltRun is an output, so a STOP of the PLC turns it off, and it
    // is still off at the next START. A variable would keep its value.
    IF NOT SafetyOk OR NOT StopOk OR AnyFault THEN
        BeltRun := FALSE;
    ELSIF StartPressed THEN
        BeltRun := TRUE;
    END_IF;

    // No part arrives while the belt stands still. The sensor then keeps what it knows, so a
    // part that stands there counts once, however often the belt stops.
    IF BeltRun THEN
        Infeed(Signal := NOT BeamFree);
        IF Infeed.Arrived THEN
            PartsSeen := PartsSeen + 1;
        END_IF;
    END_IF;

    // When the belt stops, somebody may take parts off or move them. So the diverter forgets
    // the part on its way, and that part stays on the belt.
    Pusher(Enable := BeltRun, Part := Infeed.Arrived, Position := BeltPosition);
    DiverterValve := Pusher.Valve;
    IF Pusher.Pushed THEN
        PartsPushed := PartsPushed + 1;
    END_IF;

    // Faults. They stop the belt, because parts would pass without being sorted. They stay until
    // the reset button, and that starts nothing: the belt needs the start button. Setting goes
    // first in an SR, so there is no reset while the cause is still there.
    Blocked(IN := BeltRun AND Infeed.Present, PT := T#5s);
    LateFault(S1 := Pusher.Late, R := ResetPressed);
    EyeFault(S1 := Blocked.Q, R := ResetPressed);
    AnyFault := LateFault.Q1 OR EyeFault.Q1;
    AlarmLamp := AnyFault;

    // Alarms, one for each fault. The reset button also acknowledges. Somebody can acknowledge on
    // a screen too, but that changes nothing here: what stops looks at the faults.
    LateAlarm(Signal := LateFault.Q1, Ack := ResetPressed);
    EyeAlarm(Signal := EyeFault.Q1, Ack := ResetPressed);
    SafetyAlarm(Signal := NOT SafetyOk);
END_PROGRAM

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

TYPE
    SorterAlarm : (
        None,
        PartLate,     // a part never came to the diverter: the belt slips, or the encoder is
                      // broken or turns the wrong way
        EyeBlocked    // a jam at the photoeye, or it is dirty or broken
    );
END_TYPE

PROGRAM Main
VAR
    SafetyOk      AT %IX0.0 : BOOL;    // contact of the safety relay
    BeamFree      AT %IX0.1 : BOOL;    // photoeye, on without a part. So a broken wire looks
                                       // like a part that never leaves, and gives an alarm
    StartButton   AT %IX0.2 : BOOL;
    StopOk        AT %IX0.3 : BOOL;    // stop button, normally closed: off when somebody
                                       // presses it, and also when its wire is broken
    ResetButton   AT %IX0.4 : BOOL;    // for an alarm
    BeltPosition  AT %ID80  : DINT;    // encoder, in counts
    BeltRun       AT %QX0.0 : BOOL;
    DiverterValve AT %QX0.1 : BOOL;
    AlarmLamp     AT %QX0.2 : BOOL;
    RunLamp       AT %QX0.3 : BOOL;    // the program runs
END_VAR
VAR
    Alarm        : SorterAlarm;        // why the belt may not run; stays until the reset button
    FirstScan    : BOOL;               // after a START of the PLC
    Start, Reset : R_TRIG;
    StartPressed, ResetPressed : BOOL; // on for one scan
    Pusher       : Diverter;
    Blocked      : TON;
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
    IF NOT SafetyOk OR NOT StopOk OR Alarm <> SorterAlarm#None THEN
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

    // Alarms. They stop the belt, because parts would pass without being sorted.
    Blocked(IN := BeltRun AND Infeed.Present, PT := T#5s);
    IF Pusher.Late THEN
        Alarm := SorterAlarm#PartLate;
    ELSIF Blocked.Q THEN
        Alarm := SorterAlarm#EyeBlocked;
    ELSIF ResetPressed THEN            // starts nothing: the belt needs the start button
        Alarm := SorterAlarm#None;
    END_IF;
    AlarmLamp := Alarm <> SorterAlarm#None;

    // The reset button also acknowledges. Somebody can acknowledge on a screen too, but that
    // changes nothing here: only the button takes away Alarm, which keeps the belt off.
    LateAlarm(Signal := Alarm = SorterAlarm#PartLate, Ack := ResetPressed);
    EyeAlarm(Signal := Alarm = SorterAlarm#EyeBlocked, Ack := ResetPressed);
    SafetyAlarm(Signal := NOT SafetyOk);
END_PROGRAM

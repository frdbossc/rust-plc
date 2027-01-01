(* A line of eight devices: a drive at the infeed, three belts, a drive on an incline, and three
   belts more. Two kinds of devices, and one loop for what they have in common.

   Build, then run on the simulator:
     plcctl build examples/device-line
     plc-runtime --project examples/device-line --fieldbus sim --no-rt
   All inputs are off then, so the line can't start. The files in tests/ show which inputs a start
   needs.

   The emergency stop cuts the power of all motors in hardware. The program only follows. *)
PROGRAM Main
VAR
    SafetyOk AT %IX0.0 : BOOL; // contact of the safety relay
    StartButton AT %IX0.1 : BOOL;
    StopOk AT %IX0.2 : BOOL; // stop button, normally closed: off when somebody presses
    // it, and also when its wire is broken
    ResetButton AT %IX0.3 : BOOL; // after a fault
    InfeedSpeed AT %IW64 : INT; // of the drives, 0..30000 = 0..100 %
    InclineSpeed AT %IW66 : INT;
    InfeedOn AT %QX1.0 : BOOL;
    InclineOn AT %QX1.1 : BOOL;
    AlarmLamp AT %QX1.2 : BOOL;
    RunLamp AT %QX1.3 : BOOL; // the program runs
    InfeedSetpoint AT %QW64 : INT;
    InclineSetpoint AT %QW66 : INT;
END_VAR
VAR
    FirstScan : BOOL; // after a START of the PLC
    Start, Reset : R_TRIG;
    StartPressed, ResetPressed : BOOL; // on for one scan
    RunLine : BOOL;
    Infeed, Incline : Drive;
    Belts : ARRAY[1..6] OF Belt; // in the direction of the parts
    NextRuns, AnyFault : BOOL;
    i : INT;
    SafetyAlarm : ALARM := (Text := 'The safety relay is off', Class := AlarmClass#Info);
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

    // Stop goes before start, and nothing starts by itself: not after a START of the PLC, not when
    // the safety relay comes back, and not after the reset of a fault. AnyFault is that of the scan
    // before.
    IF FirstScan OR NOT SafetyOk OR NOT StopOk OR AnyFault THEN
        RunLine := FALSE;
    ELSIF StartPressed THEN
        RunLine := TRUE;
    END_IF;

    Belts[1].Contact := %IX1.0;
    Belts[2].Contact := %IX1.1;
    Belts[3].Contact := %IX1.2;
    Belts[4].Contact := %IX1.3;
    Belts[5].Contact := %IX1.4;
    Belts[6].Contact := %IX1.5;
    Infeed.Speed := INT_TO_REAL(InfeedSpeed) / 300.0;
    Incline.Speed := INT_TO_REAL(InclineSpeed) / 300.0;

    // From the last to the first. What is behind the last belt always takes the parts.
    NextRuns := TRUE;
    AnyFault := FALSE;
    FOR i := 6 TO 4 BY -1 DO
        StepDevice(
            RunLine := RunLine,
            Reset := ResetPressed,
            Device := Belts[i],
            NextRuns := NextRuns,
            AnyFault := AnyFault
        );
    END_FOR;
    StepDevice(
        RunLine := RunLine,
        Reset := ResetPressed,
        Device := Incline,
        NextRuns := NextRuns,
        AnyFault := AnyFault
    );
    FOR i := 3 TO 1 BY -1 DO
        StepDevice(
            RunLine := RunLine,
            Reset := ResetPressed,
            Device := Belts[i],
            NextRuns := NextRuns,
            AnyFault := AnyFault
        );
    END_FOR;
    StepDevice(
        RunLine := RunLine,
        Reset := ResetPressed,
        Device := Infeed,
        NextRuns := NextRuns,
        AnyFault := AnyFault
    );

    %QX0.0 := Belts[1].On;
    %QX0.1 := Belts[2].On;
    %QX0.2 := Belts[3].On;
    %QX0.3 := Belts[4].On;
    %QX0.4 := Belts[5].On;
    %QX0.5 := Belts[6].On;
    InfeedOn := Infeed.On;
    InclineOn := Incline.On;
    InfeedSetpoint := REAL_TO_INT(Infeed.Setpoint * 300.0);
    InclineSetpoint := REAL_TO_INT(Incline.Setpoint * 300.0);
    AlarmLamp := AnyFault;
    SafetyAlarm(Signal := NOT SafetyOk);
END_PROGRAM

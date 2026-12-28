(* Thermal skid: a pump sends water past an electric heater, and a PID keeps it at temperature.

   Build, then run on the simulator:
     plcctl build examples/thermal-skid
     plc-runtime --project examples/thermal-skid --fieldbus sim --no-rt
   All inputs are off then, so after 1 s there is an alarm: no signal from the transmitter. The
   files in tests/ show which inputs a start needs.

   THIS PROGRAM IS NO PROTECTION AGAINST OVERHEATING. The heater needs a hardwired temperature
   limiter that takes its power away without the PLC. Only that helps when the heater relay
   sticks on, when the transmitter hangs at a normal value, or when the pump fails while the
   flow switch sticks on. The emergency stop also cuts pump and heater in hardware; the program
   only follows. *)

TYPE
    SkidAlarm : (
        None,
        FlowWrong,    // no flow although the pump runs, or flow although it doesn't
        NoSignal,     // the transmitter has no power, or its wire is broken
        TooHot
    );
END_TYPE

PROGRAM Main
VAR
    SafetyOk       AT %IX0.0 : BOOL;    // contact of the safety relay
    Flow           AT %IX0.1 : BOOL;    // flow switch, on when the water flows
    StartButton    AT %IX0.2 : BOOL;
    StopOk         AT %IX0.3 : BOOL;    // stop button, normally closed: off when somebody
                                        // presses it, and also when its wire is broken
    ResetButton    AT %IX0.4 : BOOL;    // for an alarm
    RawTemperature AT %IW64  : INT;
    PumpRun        AT %QX0.0 : BOOL;
    AlarmLamp      AT %QX0.1 : BOOL;
    RunLamp        AT %QX0.2 : BOOL;    // the program runs
    HeaterCommand  AT %QW64  : INT;     // 0 to 10 V is 0 to 100 %
END_VAR
VAR CONSTANT
    // The transmitter gives 2 V at 0 degrees Celsius and 10 V at 200. It never gives less than
    // 2 V, so less means that something is broken. With 0 to 10 V a broken wire would look like
    // 0 degrees, and the heater would stay at 100 %. When an open input of your terminal
    // doesn't go to 0 V by itself, put a resistor across it.
    RawAt2V        : INT := 6553;
    RawAt10V       : INT := 32767;      // for the output too
    RawNoSignal    : INT := 4915;       // 1.5 V
    MaxTemperature : REAL := 100.0;     // set the hardwired limiter a little higher
END_VAR
VAR
    Temperature : REAL;                 // degrees Celsius
    Alarm       : SkidAlarm;            // why the heater may not run; stays until the reset button
    HeatOn      : BOOL;                 // somebody started it, and no alarm came since
    FirstScan   : BOOL;                 // after a START of the PLC
    Start, Reset               : R_TRIG;
    StartPressed, ResetPressed : BOOL;  // on for one scan
    FlowWrong, NoSignal, TooHot : TON;
    Heater : PID := (Setpoint := 85.0, Kp := 2.5, Ki := 0.4);
    // These only tell people. Each one is in the list of alarms with its text.
    FlowAlarm   : ALARM := (Text := 'The flow does not follow the pump: check pump, valves and switch');
    SignalAlarm : ALARM := (Text := 'No signal from the temperature transmitter: check its wire');
    HeatAlarm   : ALARM := (Text := 'The water was above 100 degrees: the heater is off');
    WarmAlarm   : ALARM := (Text := 'The water is above 95 degrees', Class := AlarmClass#Warning);
    SafetyAlarm : ALARM := (Text := 'The safety relay is off', Class := AlarmClass#Info);
END_VAR

    Temperature := SCALE_X(MIN := 0.0,
                           VALUE := NORM_X(MIN := RawAt2V, VALUE := RawTemperature,
                                           MAX := RawAt10V),
                           MAX := 200.0);
    // Variables keep their value while the PLC is in STOP, but outputs go off. So RunLamp is
    // still off in the first scan after every START, also at power-up. A button that is on in
    // that scan doesn't count: it is stuck, or somebody pressed it before the PLC was ready.
    FirstScan := NOT RunLamp;
    RunLamp := TRUE;
    Start(CLK := StartButton);
    Reset(CLK := ResetButton);
    StartPressed := Start.Q AND NOT FirstScan;
    ResetPressed := Reset.Q AND NOT FirstScan;

    // Alarms. Each one waits, so that a short disturbance gives no alarm. The heater doesn't
    // wait, see below. The flow has 5 s to come after a start, and to end after a stop.
    FlowWrong(IN := PumpRun XOR Flow, PT := T#5s);
    NoSignal(IN := RawTemperature < RawNoSignal, PT := T#1s);
    TooHot(IN := Temperature > MaxTemperature, PT := T#1s);
    IF FlowWrong.Q THEN
        Alarm := SkidAlarm#FlowWrong;
    ELSIF NoSignal.Q THEN
        Alarm := SkidAlarm#NoSignal;
    ELSIF TooHot.Q THEN
        Alarm := SkidAlarm#TooHot;
    ELSIF ResetPressed THEN             // last: no reset while something is still wrong
        Alarm := SkidAlarm#None;
    END_IF;
    AlarmLamp := Alarm <> SkidAlarm#None;

    // The reset button also acknowledges. Somebody can acknowledge on a screen too, but that
    // changes nothing here: only the button takes away Alarm, which keeps the heater off.
    FlowAlarm(Signal := Alarm = SkidAlarm#FlowWrong, Ack := ResetPressed);
    SignalAlarm(Signal := Alarm = SkidAlarm#NoSignal, Ack := ResetPressed);
    HeatAlarm(Signal := Alarm = SkidAlarm#TooHot, Ack := ResetPressed);
    SafetyAlarm(Signal := NOT SafetyOk);
    // Nothing stops for this one. It goes below 93, so that it doesn't waver around 95.
    WarmAlarm(Signal := Temperature > 95.0 OR WarmAlarm.Active AND Temperature > 93.0,
              Delay := T#1s);

    // Pump. Stop goes before start, and nothing starts by itself: not at power-up, and not when
    // the safety relay comes back. PumpRun is an output, so a STOP of the PLC turns it off, and
    // it is still off at the next START. A variable would keep its value.
    // Without flow the pump would run dry. When it is too hot, it goes on to cool.
    IF NOT SafetyOk OR NOT StopOk OR Alarm = SkidAlarm#FlowWrong THEN
        PumpRun := FALSE;
    ELSIF StartPressed THEN
        PumpRun := TRUE;
    END_IF;

    // Heater. After an alarm it needs a reset and then a start: a reset alone starts nothing.
    IF NOT PumpRun OR Alarm <> SkidAlarm#None THEN
        HeatOn := FALSE;
    ELSIF StartPressed THEN
        HeatOn := TRUE;
    END_IF;
    // It is off at once without flow, and with a temperature that is wrong or too high.
    Heater(Enable := HeatOn AND Flow AND NOT NoSignal.IN AND NOT TooHot.IN,
           Actual := Temperature);
    HeaterCommand := REAL_TO_INT(Heater.Output / 100.0 * RawAt10V);
END_PROGRAM

(* A PID controller. The output is in percent, from Low to High.

   It measures the time between two calls itself, so it doesn't need to run in every scan. The
   derivative looks at the actual value and not at the error, so a new setpoint gives no kick. *)

FUNCTION_BLOCK PID
VAR_INPUT
    Enable   : BOOL;          // off: the output is 0 and nothing is remembered
    Setpoint : REAL;
    Actual   : REAL;
    Kp       : REAL := 1.0;   // percent for each unit of error
    Ki       : REAL;          // percent for each unit of error and second
    Kd       : REAL;          // percent for each unit per second
    Low      : REAL := 0.0;
    High     : REAL := 100.0;
END_VAR
VAR_OUTPUT
    Output : REAL;
END_VAR
VAR
    // Percent. One scan adds very little to it. A REAL has 7 digits, and at 50 % it would lose
    // all steps below 0.000002 %: a small error would then stay for ever.
    Integral   : LREAL;
    LastActual : REAL;
    LastCall   : TIME;
    IsRunning  : BOOL;        // there was a call before this one
END_VAR
VAR_TEMP
    Error   : REAL;
    Seconds : LREAL;          // since the last call
    Rate    : LREAL;          // units per second
    Total   : LREAL;          // the output before its limits
END_VAR

    Error := Setpoint - Actual;
    IF IsRunning THEN
        Seconds := TIME_TO_LREAL(TIME() - LastCall) / 1000.0;
    END_IF;
    IF Seconds > 0.0 THEN
        Rate := (Actual - LastActual) / Seconds;
        Integral := Integral + Ki * Error * Seconds;
    END_IF;
    Total := Kp * Error + Integral - Kd * Rate;

    // An input that is infinite or no number at all (NaN) makes Total the same, and then the
    // difference isn't 0. The output goes to 0, and the next good value starts again.
    IF NOT Enable OR NOT (Total - Total = 0.0) THEN
        Output := 0.0;
        Integral := 0.0;
        IsRunning := FALSE;
        RETURN;
    END_IF;

    // At a limit the integral goes no further than the limit needs. So the output comes back at
    // once when the actual value does.
    IF Total > High THEN
        IF Integral > 0.0 THEN
            Integral := MAX(0.0, Integral - (Total - High));
        END_IF;
        Total := High;
    ELSIF Total < Low THEN
        IF Integral < 0.0 THEN
            Integral := MIN(0.0, Integral + (Low - Total));
        END_IF;
        Total := Low;
    END_IF;

    Output := LREAL_TO_REAL(Total);
    LastActual := Actual;
    LastCall := TIME();
    IsRunning := TRUE;
END_FUNCTION_BLOCK

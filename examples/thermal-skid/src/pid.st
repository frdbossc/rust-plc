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
    Integral   : REAL;        // percent
    LastActual : REAL;
    LastCall   : TIME;
    IsRunning  : BOOL;        // there was a call before this one
END_VAR
VAR_TEMP
    Error   : REAL;
    Seconds : REAL;           // since the last call
    Rate    : REAL;           // units per second
END_VAR

    IF NOT Enable THEN
        Output := 0.0;
        Integral := 0.0;
        IsRunning := FALSE;
        RETURN;
    END_IF;

    Error := Setpoint - Actual;
    // Infinity, or no number at all (NaN): everything stays, as if there was no call. Otherwise
    // the integral would never be a number again.
    IF NOT (Error - Error = 0.0) THEN
        RETURN;
    END_IF;

    IF IsRunning THEN
        Seconds := TIME_TO_REAL(TIME() - LastCall) / 1000.0;
    END_IF;
    IF Seconds > 0.0 THEN
        Rate := (Actual - LastActual) / Seconds;
        Integral := Integral + Ki * Error * Seconds;
    END_IF;
    Output := Kp * Error + Integral - Kd * Rate;

    // At a limit the integral goes no further than the limit needs. So the output comes back at
    // once when the actual value does.
    IF Output > High THEN
        IF Integral > 0.0 THEN
            Integral := MAX(0.0, Integral - (Output - High));
        END_IF;
        Output := High;
    ELSIF Output < Low THEN
        IF Integral < 0.0 THEN
            Integral := MIN(0.0, Integral + (Low - Output));
        END_IF;
        Output := Low;
    END_IF;

    LastActual := Actual;
    LastCall := TIME();
    IsRunning := TRUE;
END_FUNCTION_BLOCK

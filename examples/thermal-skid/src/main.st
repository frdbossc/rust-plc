(* Thermal skid: a pump, and a heater that a PID keeps at temperature.

   Build, then run:
     plcctl build examples/thermal-skid
     plc-runtime --project examples/thermal-skid --fieldbus sim --no-rt

   Assumed transmitter: 0 to 10 V is 0 to 200 degrees Celsius. The EL3004 gives 32767 at 10 V, and
   the EL4004 gives 10 V for 32767. *)

VAR_GLOBAL CONSTANT
    RawAt10V : INT := 32767;
END_VAR

PROGRAM Main
VAR
    SafetyOk       AT %IX0.0  : BOOL;   // contact of the external safety relay
    RawTemperature AT %IW64   : INT;
    PumpRun        AT %QX0.0  : BOOL;
    HeaterCommand  AT %QW64   : INT;
END_VAR
VAR
    Temperature : REAL;                 // degrees Celsius
    Heater      : PID := (Setpoint := 85.0, Kp := 2.5, Ki := 0.4);
END_VAR

    Temperature := SCALE_X(MIN := 0.0,
                           VALUE := NORM_X(MIN := 0, VALUE := RawTemperature, MAX := RawAt10V),
                           MAX := 200.0);
    PumpRun := SafetyOk;

    // Without the safety relay the output is 0, and the PID starts again afterwards.
    Heater(Enable := SafetyOk, Actual := Temperature);
    HeaterCommand := REAL_TO_INT(Heater.Output / 100.0 * RawAt10V);
END_PROGRAM

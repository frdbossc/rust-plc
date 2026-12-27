// Thermal Heating Skid — Pure IEC 61131-3 ST with Native Anti-Windup PID[0]
// Build, then run:
//   plcctl build examples/thermal-skid
//   plc-runtime --project examples/thermal-skid --no-rt
//
// Assumed transmitter on %IW0: 0..10 V = 0..200 C. The EL3004 gives 32767 at 10 V.
// The EL4004 gives 10 V for 32767, so 100 % of the PID output is 32767.

VAR
    TempC    : REAL;   // degrees Celsius
    HeaterCV : REAL;   // 0 to 100 %
END_VAR

TempC := %IW0 * 200.0 / 32767.0;

IF NOT %IX0.0 THEN
    // External safety relay tripped -> stop pump and zero heater SSR
    %QX0.0 := FALSE;
    HeaterCV := 0.0;
    %QW0 := 0;
ELSE
    %QX0.0 := TRUE;
    HeaterCV := PID(0, 85.0, TempC, 2.5, 0.4, 0.0);
    %QW0 := HeaterCV * 327.67;
END_IF;

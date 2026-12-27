// Thermal Heating Skid — Pure IEC 61131-3 ST with Native Anti-Windup PID[0]
// Run with: plc-runtime --project examples/thermal-skid --vm --no-rt

VAR
    HeaterCV : REAL;
END_VAR

IF NOT %IX0.0 THEN
    // External safety relay tripped -> stop pump and zero heater SSR
    %QX0.0 := FALSE;
    %QW0 := 0;
ELSE
    %QX0.0 := TRUE;
    HeaterCV := PID(0, 85.0, %IW0, 2.5, 0.4, 0.0);
    %QW0 := HeaterCV * 276.48;
END_IF;

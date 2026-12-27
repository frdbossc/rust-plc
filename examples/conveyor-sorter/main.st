// Conveyor Sorter — Pure IEC 61131-3 ST running on the rust-plc Hybrid Logic VM
// Build, then run:
//   plcctl build examples/conveyor-sorter
//   plc-runtime --project examples/conveyor-sorter --no-rt

VAR
    PartDetected : BOOL;
    CountEdge    : BOOL;
    SortedParts  : INT;
END_VAR

IF NOT %IX0.0 THEN
    // External safety relay tripped -> de-energize conveyor & diverter immediately
    %QX0.0 := FALSE;
    %QX0.1 := FALSE;
ELSE
    // Run conveyor belt
    %QX0.0 := TRUE;

    // Debounce photoeye (%IX0.1) for 20 ms using native Rust TON[0]
    PartDetected := TON(0, %IX0.1, 20);
    CountEdge := R_TRIG(0, PartDetected);
    IF CountEdge THEN
        SortedParts := SortedParts + 1;
    END_IF;

    // Fire pneumatic diverter (%QX0.1) when EL5101 encoder passes 10,000 cts
    IF PartDetected AND (%ENC0 >= 10000) THEN
        %QX0.1 := TRUE;
    ELSE
        %QX0.1 := FALSE;
    END_IF;
END_IF;

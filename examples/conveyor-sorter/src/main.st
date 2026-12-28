(* Conveyor sorter: counts the parts on a belt and pushes them off after a fixed distance.

   Build, then run:
     plcctl build examples/conveyor-sorter
     plc-runtime --project examples/conveyor-sorter --fieldbus sim --no-rt *)

PROGRAM Main
VAR
    SafetyOk      AT %IX0.0 : BOOL;   // contact of the external safety relay
    Photoeye      AT %IX0.1 : BOOL;   // a part is in front of it
    BeltPosition  AT %ID80  : DINT;   // encoder, in counts
    BeltRun       AT %QX0.0 : BOOL;
    DiverterValve AT %QX0.1 : BOOL;
END_VAR
VAR
    Infeed   : PartSensor;
    Pusher   : Diverter;
END_VAR
VAR RETAIN
    SortedParts : UDINT;              // also after a restart of the PLC
END_VAR

    BeltRun := SafetyOk;

    // Without the safety relay nothing counts as a part.
    Infeed(Signal := Photoeye AND SafetyOk);
    IF Infeed.Arrived THEN
        SortedParts := SortedParts + 1;
    END_IF;

    Pusher(Enable := SafetyOk, Part := Infeed.Arrived, Position := BeltPosition);
    DiverterValve := Pusher.Valve;
END_PROGRAM

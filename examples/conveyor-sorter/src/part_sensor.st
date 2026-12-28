(* A signal that bounces, such as that of a photoeye. A part is there when the signal stays on
   for the filter time. *)

FUNCTION_BLOCK PartSensor
VAR_INPUT
    Signal : BOOL;
    Filter : TIME := T#20ms;
END_VAR
VAR_OUTPUT
    Present : BOOL;    // a part is there
    Arrived : BOOL;    // on for one scan for each part
END_VAR
VAR
    Delay : TON;
    Edge  : R_TRIG;
END_VAR

    Delay(IN := Signal, PT := Filter);
    Present := Delay.Q;
    Edge(CLK := Present);
    Arrived := Edge.Q;
END_FUNCTION_BLOCK

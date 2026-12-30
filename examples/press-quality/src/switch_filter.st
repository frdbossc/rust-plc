(* Symmetric debounce filter for a mechanical switch. The output only changes once the raw
   input has held its new state for FilterTime (3 ms by default), so 1-2 ms contact bounces
   neither submit phantom strokes nor split a real stroke in two. *)
FUNCTION_BLOCK SwitchFilter
VAR_INPUT
    Signal : BOOL;
    FilterTime : TIME := T#3ms;
END_VAR
VAR_OUTPUT
    State : BOOL;
END_VAR
VAR
    OnDelay : TON;
    OffDelay : TON;
END_VAR

    OnDelay(IN := Signal AND NOT State, PT := FilterTime);
    OffDelay(IN := NOT Signal AND State, PT := FilterTime);
    IF OnDelay.Q THEN
        State := TRUE;
    ELSIF OffDelay.Q THEN
        State := FALSE;
    END_IF;
END_FUNCTION_BLOCK

(* A push button. Pressed is on for one scan, at the moment that somebody presses it.

   A button that is on already in the first scan doesn't count: it is stuck, or its wire has a
   short circuit. R_TRIG would see it as pressed, and the machine would start at power-up. *)

FUNCTION_BLOCK Button
VAR_INPUT
    Signal : BOOL;
END_VAR
VAR_OUTPUT
    Pressed : BOOL;
END_VAR
VAR
    WasOff : BOOL;    // in the scan before this one; FALSE at power-up
END_VAR

    Pressed := Signal AND WasOff;
    WasOff := NOT Signal;
END_FUNCTION_BLOCK

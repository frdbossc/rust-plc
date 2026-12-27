(* Pushes a part off the belt when it has travelled a distance past the photoeye. It follows one
   part at a time: a part that arrives while another one is on its way stays on the belt. *)

TYPE
    DiverterStep : (
        Idle,        // waits for a part
        Tracking,    // the part is on its way
        Pushing      // the valve is on
    );
END_TYPE

FUNCTION_BLOCK Diverter
VAR_INPUT
    Enable   : BOOL;               // off: valve off, and the part is forgotten
    Part     : BOOL;               // on for one scan when a part arrives
    Position : DINT;               // of the belt, in counts
    Distance : DINT := 10000;      // from the photoeye to the diverter
    PushTime : TIME := T#150ms;
END_VAR
VAR_OUTPUT
    Valve : BOOL;
    Step  : DiverterStep;
END_VAR
VAR
    Start : DINT;                  // where the belt was when the part arrived
    Push  : TON;
END_VAR

    CASE Step OF
        DiverterStep#Idle:
            IF Part THEN
                Start := Position;
                Step := DiverterStep#Tracking;
            END_IF;
        DiverterStep#Tracking:
            // The difference is also right when the encoder goes past its highest value.
            IF Position - Start >= Distance THEN
                Step := DiverterStep#Pushing;
            END_IF;
        DiverterStep#Pushing:
            IF Push.Q THEN
                Step := DiverterStep#Idle;
            END_IF;
    END_CASE;
    IF NOT Enable THEN
        Step := DiverterStep#Idle;
    END_IF;

    Valve := Step = DiverterStep#Pushing;
    Push(IN := Valve, PT := PushTime);
END_FUNCTION_BLOCK

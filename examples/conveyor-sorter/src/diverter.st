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
    Enable     : BOOL;             // off: valve off, and the part is forgotten
    Part       : BOOL;             // on for one scan when a part arrives
    Position   : DINT;             // of the belt, in counts
    Distance   : DINT := 10000;    // from the photoeye to the diverter
    TravelTime : TIME := T#10s;    // the longest that a part needs for it, with some margin
    PushTime   : TIME := T#150ms;
END_VAR
VAR_OUTPUT
    Valve  : BOOL;
    Pushed : BOOL;                 // on for one scan after each push
    Late   : BOOL;                 // the part isn't there after TravelTime
    Step   : DiverterStep;
END_VAR
VAR
    Start  : DINT;                 // where the belt was when the part arrived
    Travel : TON;
    Push   : TON;
END_VAR

    Pushed := FALSE;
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
                Pushed := TRUE;
                Step := DiverterStep#Idle;
            END_IF;
    END_CASE;
    IF NOT Enable THEN
        Step := DiverterStep#Idle;
    END_IF;

    // An encoder that stands still or turns the wrong way never gives the distance.
    Travel(IN := Step = DiverterStep#Tracking, PT := TravelTime);
    Late := Travel.Q;

    Valve := Step = DiverterStep#Pushing;
    Push(IN := Valve, PT := PushTime);
END_FUNCTION_BLOCK

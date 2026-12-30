(* Shared handoff types and globals between the fast Press task (1 ms) and the slow Quality task
   (20 ms).

   Each global structure has a single writer and moves across tasks in one whole-structure
   assignment. That assignment is atomic between statements (R-16.3.1, R-16.3.2), so no lock or
   handshake is needed. *)
TYPE
    Stroke : STRUCT
        Number : UDINT; // 0: none yet
        Count : INT; // how many values are valid in Force (1..200)
        Overflow : BOOL; // TRUE if the stroke exceeded the 200-sample buffer
        Force : ARRAY[1..200] OF REAL; // one sample per millisecond, in Newtons
    END_STRUCT;

    Verdict : STRUCT
        Number : UDINT; // stroke number this verdict belongs to (0: none yet)
        IsGood : BOOL;
        Highest : REAL; // peak force, in Newtons
        Work : REAL; // sum of 1 ms force samples, in N*ms
    END_STRUCT;
END_TYPE

VAR_GLOBAL
    LastStroke : Stroke; // written only by Press
    LastVerdict : Verdict; // written only by Quality
END_VAR

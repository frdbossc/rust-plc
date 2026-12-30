(* Slow quality task (20 ms): inspects the force curve of each completed stroke and publishes a
   single-writer Verdict back to Press. *)
PROGRAM Quality
VAR CONSTANT
    MaxSamples : INT := 200;
    MaxPeakForce : REAL := 900.0; // Newtons: above or equal means a bad part
    MinWork : REAL := 20000.0; // N*ms: below or equal means an incomplete press
END_VAR
VAR
    Mine : Stroke;
    Result : Verdict;
    n : INT;
    i : INT;
END_VAR

    // Skip when no new stroke has arrived since the last published verdict. Checking
    // LastVerdict.Number (not Result.Number) also stays safe if a PLC STOP drops an open run
    // mid-loop before LastVerdict is published.
    IF LastStroke.Number = LastVerdict.Number THEN
        RETURN;
    END_IF;

    // A new stroke may arrive between the check above and the copy below. That is fine: Mine
    // then holds the newer stroke, and we evaluate it consistently as a single snapshot.
    // Copying LastStroke into Mine before the loop avoids a torn read (W0107) while Press
    // runs between slices of Quality.
    Mine := LastStroke;
    // Clamp Mine.Count to the array bounds so even an out-of-range write cannot fault the VM.
    n := LIMIT(0, Mine.Count, MaxSamples);
    Result.Work := 0.0;
    IF n > 0 THEN
        Result.Highest := Mine.Force[1];
        FOR i := 1 TO n DO
            // Press runs in between slices, and Mine stays untouched. Only 1..n is read,
            // so old tail samples left over after a longer stroke are never summed.
            Result.Highest := MAX(Result.Highest, Mine.Force[i]);
            Result.Work := Result.Work + Mine.Force[i];
        END_FOR;
    ELSE
        Result.Highest := 0.0;
    END_IF;
    Result.Number := Mine.Number;
    Result.IsGood := NOT Mine.Overflow AND n > 0 AND Result.Highest < MaxPeakForce AND Result.Work > MinWork;
    LastVerdict := Result;
END_PROGRAM

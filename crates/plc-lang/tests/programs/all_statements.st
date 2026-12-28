(* Every kind of part, declaration and statement. It has no errors and no warnings. *)

TYPE
    Speed : REAL := 1.5;                       // another name, with its own start value
    Mode : (Off, Hand, Auto := 10, Test) := Hand;
    Drive : STRUCT
        Run : BOOL;
        Actual : Speed;
        Last : ARRAY[0..3] OF INT := [1, 2(5)];
    END_STRUCT;
    Row : ARRAY[1..3] OF INT := [10, 20, 30];
END_TYPE

VAR_GLOBAL CONSTANT
    Count : INT := 4;
    Size : INT := Count * 2;
    Fastest : LREAL := 1.0E3;
END_VAR

VAR_GLOBAL
    Total : DINT;
    Lamp AT %QX0.1 : BOOL;
    Level AT %IW64 : INT;
END_VAR

VAR_GLOBAL RETAIN
    Hours : UDINT;
END_VAR

/* A function with a result, an output and a variable of the caller. */
FUNCTION Average : REAL
VAR_INPUT
    A, B : INT;
    Weight : REAL := 0.5;
END_VAR
VAR_IN_OUT
    Calls : DINT;
END_VAR
VAR_OUTPUT
    Highest : INT;
END_VAR
VAR
    Sum : DINT;
END_VAR
    Sum := INT_TO_DINT(A) + B;
    Calls := Calls + 1;
    IF A > B THEN
        Highest := A;
        Average := DINT_TO_REAL(Sum) * Weight;
        RETURN;
    END_IF;
    Highest := B;
    Average := DINT_TO_REAL(Sum) * Weight;
END_FUNCTION

FUNCTION Note
VAR_INPUT
    Text : STRING[20];
END_VAR
    Total := Total + LEN(Text);
END_FUNCTION

FUNCTION_BLOCK Pump
VAR_INPUT
    Start, Stop : BOOL;
    Delay : TIME := T#1m30s;
END_VAR
VAR_OUTPUT
    Running : BOOL;
    Starts : UINT;
END_VAR
VAR
    Timer : TON;
    Edge : R_TRIG;
    Dry : ALARM := (Class := AlarmClass#Warning, Text := 'The pump runs dry', NeedsAck := TRUE);
END_VAR
VAR RETAIN
    Lifetime : UDINT;
END_VAR
VAR_TEMP
    Now : BOOL;
END_VAR
    Now := Start AND NOT Stop;
    Timer(IN := Now, PT := Delay);
    Edge(CLK := Timer.Q);
    Dry(Signal := Timer.Q AND NOT Now, Delay := T#3s, Ack := Stop);
    IF Edge.Q THEN
        Starts := Starts + 1;
        Lifetime := Lifetime + 1;
    END_IF;
    Running := Timer.Q;
END_FUNCTION_BLOCK

PROGRAM Main
VAR
    Pumps : ARRAY[1..Count] OF Pump;
    Belt : Drive := (Run := TRUE, Last := [4(7)]);
    State : Mode;
    Values : ARRAY[1..2, 0..Size] OF INT;
    Rows : ARRAY[0..1] OF Row;
    Bits : WORD := 16#00FF;
    Name : STRING := 'Line $'A$'';
    Mean : REAL;
    Top, i, k : INT;
    Up : UINT;
    Clock : TIME;
    On : ARRAY[1..Count] OF BOOL;
    Sensor AT %IX0.0 : BOOL;
END_VAR
VAR CONSTANT
    First : INT := 1;
END_VAR

    // Assignments and expressions
    Mean := Average(A := Values[1, 0], B := Rows[1][2], Calls := Total, Highest => Top);
    Mean := Average(3, Top, 0.25, Total) ** 2.0 + 1.5E-3;
    Bits := (Bits AND 16#F0) OR SHL(WORD#1, 3) XOR NOT Bits;
    Bits.3 := Sensor OR Belt.Run & %IX0.1;
    Belt.Run := Bits.%X0 AND (Mean >= 1.0 OR Mean < -1.0) = (Top <> 3);
    Belt.Last := Belt.Last;
    Rows[0] := Rows[1];
    Clock := TIME() + T#5s * 2 - T#1h2m / 4;
    Name := CONCAT(LEFT(Name, 3), '-', INT_TO_STRING(Top));
    Note(Name);
    %QW64 := INT_TO_WORD(LIMIT(0, Level, 27648));
    Lamp := State = Mode#Auto;

    // Statements
    CASE State OF
        Mode#Off, Mode.Hand:
            State := Mode#Auto;
        Mode#Auto:
            State := SEL(Sensor, Mode#Auto, Mode#Test);
    ELSE
        State := Mode#Off;
    END_CASE;

    CASE Top MOD 10 OF
        0: ;
        1, 3..5: Top := Top + 1;
        -First: Top := 0;
    END_CASE

    FOR i := 1 TO Count DO
        Pumps[i](Start := Sensor, Stop := i = 3, Running => On[i]);
        IF Pumps[i].Running THEN
            CONTINUE;
        ELSIF Pumps[i].Starts > 100 THEN
            EXIT;
        ELSE
            Pumps[i].Delay := T#10s;
        END_IF;
    END_FOR;

    FOR Up := 10 TO 0 BY -2 DO
        k := k + UINT_TO_INT(Up);
    END_FOR;

    WHILE k > 100 DO
        k := k / 2;
    END_WHILE;

    REPEAT
        k := k + 1;
    UNTIL k >= 10 END_REPEAT;
END_PROGRAM

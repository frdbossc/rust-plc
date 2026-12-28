(* Constants that types need, types that constants need, and values that both have from
   elsewhere. It has no errors, in any order. *)
TYPE
    Row : ARRAY[Low..High] OF Count := [Fill(Most)];
    Table : ARRAY[0..Low, Low..High] OF INT := [1, 2, High(7)];
    Count : INT := High * 2;
    State : (Idle := Low, Busy, Failed := High + 4) := Busy;
    Later : State := State#Failed;
    Name : STRING[High + 1] := 'pump';
    Set : STRUCT
        Rows : ARRAY[1..Low + 1] OF Row;
        Now : State;
        Title : STRING[Most];
        Fast : BOOL := Quick;
    END_STRUCT;
END_TYPE
VAR_GLOBAL CONSTANT
    High : INT := Low + 3;
    Low : INT := 1;
    Most : Count;
    Fill : INT := High - Low + 1;
    First : State;
    Same : State := First;
    Last : Later;
    Mask : WORD := WORD#16#00F0 OR 16#0001;
    Quick : BOOL := Mask.4 AND NOT Mask.1;
    Label : Name := 'valve';
    Usual : Row;
    Mine : Row := [Low, Most, 2(High)];
    Half : REAL := Most / 2.0;
    Long : TIME := T#1s * High;
END_VAR
FUNCTION Sum : Count
VAR_INPUT
    r : ARRAY[Low..High] OF Count;
    s : State := Same;
    t : STRING[High] := Label;
END_VAR
VAR_TEMP
    u : ARRAY[Low..High] OF Count;
    v : STRING[High];
END_VAR
VAR
    k : INT;
END_VAR
    u := r;
    v := t;
    Sum := LEN(v);
    FOR k := Low TO High DO
        Sum := Sum + u[k];
    END_FOR;
    IF s = First THEN
        Sum := Sum + 100;
    END_IF;
END_FUNCTION
FUNCTION_BLOCK Step
VAR_INPUT
    Want : State := Last;
END_VAR
VAR_OUTPUT
    Is : State;
END_VAR
VAR
    Seen : ARRAY[Low..High, Low..High] OF Count;
END_VAR
VAR CONSTANT
    Own : INT := High - 1;
    Mixed : ARRAY[1..Own] OF INT := [Own(3)];
END_VAR
    Seen[Own, High] := Seen[Own, High] + Mixed[Low];
    CASE Want OF
        First: Is := Last;
        Last: Is := First;
        State#Idle: Is := State#Idle;
    END_CASE;
END_FUNCTION_BLOCK
PROGRAM Main
VAR
    a : Row;
    b : Table;
    c : Set := (Title := Label);
    d : State;
    e : State := Last;
    x, y, z : INT;
    q : REAL;
    w : TIME := Long;
    f : ARRAY[Low..Low + 1] OF Step;
    n : ARRAY[Low..High] OF Name := [2(Label)];
    out AT %QW2 : WORD;
END_VAR
    a[High] := Usual[Low] + Mine[High];
    x := Sum(r := a);
    y := Sum(Mine, Last, 'ab');
    a := Mine;
    IF d = First THEN
        z := z + 1;
    END_IF;
    IF e <> Same AND Quick THEN
        z := z + 10;
    END_IF;
    e := Same;
    CASE z OF
        Low: x := x + 1;
        Fill * 2 + 3, High..Low + 5: x := x + 2;
        Most + High: x := x + 3;
    ELSE
        x := 0;
    END_CASE;
    f[Low](Want := d, Is => c.Now);
    f[Low + 1]();
    b[Low, High] := b[0, Low] + High;
    q := Half * b[Low, High];
    n[High] := CONCAT(n[Low], 'x');
    out := Mask;
    out.3 := out.0 AND Quick;
    w := w - Long / Low;
END_PROGRAM

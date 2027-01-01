// A tree of devices that hand a call on and ask each other: calls that come back.
TYPE Kind : (Leaf, Branch); END_TYPE

VAR_GLOBAL Log : DINT; END_VAR

FUNCTION_BLOCK Node
VAR_INPUT Weight : INT := 1; END_VAR
VAR Visits : INT; Sort : Kind; Late : TON; END_VAR
METHOD Visit : INT
VAR_INPUT Left : INT; END_VAR
VAR_IN_OUT Next : Node; END_VAR
VAR Own : INT; END_VAR
    Visits := Visits + 1;
    Own := Left * Weight;
    Late(IN := Left > 2, PT := T#5ms);
    IF Left > 0 THEN Visit := Next.Visit(Left := Left - 1, Next := THIS); END_IF;
    Visit := Visit + Own;
END_METHOD
METHOD Note Log := Log * 2 + Visits; END_METHOD
PROPERTY Total : INT GET Total := Visits * Weight; END_GET END_PROPERTY
    Note();
END_FUNCTION_BLOCK

FUNCTION_BLOCK Heavy EXTENDS Node
METHOD OVERRIDE Visit : INT
VAR_INPUT Left : INT; END_VAR
VAR_IN_OUT Next : Node; END_VAR
    Sort := Kind#Branch;
    Visit := SUPER.Visit(Left, Next) + Next.Total;
END_METHOD
    SUPER();
END_FUNCTION_BLOCK

FUNCTION Start : INT
VAR_INPUT Left : INT; END_VAR
VAR_IN_OUT A : Node; B : Node; END_VAR
    Start := A.Visit(Left := Left, Next := B);
    A();
END_FUNCTION

PROGRAM Main
VAR a : Node; b : Heavy := (Weight := 3); c : ARRAY[0..2] OF Heavy; i, sum : INT; END_VAR
    sum := Start(5, a, b) + Start(Left := 3, B := a, A := b);
    FOR i := 0 TO 2 DO sum := sum + Start(i, c[i], a); END_FOR;
END_PROGRAM

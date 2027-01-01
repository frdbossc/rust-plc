TYPE Mode : (Off, On); END_TYPE

VAR_GLOBAL Total : DINT; END_VAR

FUNCTION Twice : INT VAR_INPUT n : INT; END_VAR Twice := 2 * n; END_FUNCTION

FUNCTION_BLOCK ABSTRACT Device
VAR_INPUT Limit : INT := Size; END_VAR
VAR_OUTPUT State : Mode; END_VAR
VAR CONSTANT Size : INT := 5; END_VAR
VAR Late : TON; Bad : ALARM := (Text := 'Too late'); n : INT; END_VAR
METHOD Run VAR_INPUT Step : INT := 2; END_VAR VAR_IN_OUT Sum : INT; END_VAR
    Late(IN := IsOn(), PT := T#1s);
    Bad(Signal := Late.Q);
    n := n + THIS.Step2(a := Step);
    Sum := Sum + n;
END_METHOD
METHOD PROTECTED ABSTRACT IsOn : BOOL END_METHOD
METHOD PRIVATE Step2 : INT VAR_INPUT a : INT; END_VAR Step2 := Twice(a); END_METHOD
PROPERTY Count : INT
GET Count := n; END_GET
SET PROTECTED n := LIMIT(0, Count, Limit); END_SET
END_PROPERTY
    n := 0;
END_FUNCTION_BLOCK

FUNCTION_BLOCK Valve EXTENDS Device
VAR_INPUT Open : BOOL; END_VAR
METHOD PROTECTED OVERRIDE IsOn : BOOL IsOn := Open; END_METHOD
METHOD FINAL Clear Count := 0; END_METHOD
    SUPER();
END_FUNCTION_BLOCK

FUNCTION_BLOCK FINAL Pump EXTENDS Valve
METHOD OVERRIDE IsOn : BOOL IsOn := SUPER.IsOn() AND Limit > 1; END_METHOD
PROPERTY OVERRIDE Count : INT GET Count := SUPER^.Count + 1; END_GET END_PROPERTY
    SUPER^();
    IF THIS^.Count > 3 THEN Clear(); END_IF;
END_FUNCTION_BLOCK

FUNCTION Each VAR_IN_OUT d : Device; s : INT; END_VAR d.Run(Sum := s); END_FUNCTION

PROGRAM Main
VAR p : ARRAY[1..2] OF Pump; v : Valve; i, s : INT; END_VAR
    FOR i := 1 TO 2 DO p[i](Open := TRUE); Each(d := p[i], s := s); END_FOR;
    v(); v.Run(3, s); Total := v.Count + p[1].Count;
END_PROGRAM

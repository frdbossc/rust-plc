# The language

This is the Structured Text of rust-plc, version 1. It follows IEC 61131-3, edition 3. Where the standard leaves something open, this file decides, and it prefers what both TIA Portal SCL and TwinCAT do. Chapter 15 lists the differences.

**How to read it**

- A number in bold, at the start of a line or a table row, defines a rule. The same number in plain text, such as R-1.1.1, refers to it. A number never gets another meaning.
- Every rule has a test, see `docs/design/language.md`.
- `E` codes are compile errors, `W` codes are warnings, `F` codes are errors while the program runs. Chapters 11 and 13 list them.
- "Refused" means a compile error. The code is in brackets.
- "POU" is a PROGRAM, FUNCTION_BLOCK or FUNCTION. "Block" is short for function block, "instance" for a variable whose type is a block.
- In examples, `//` shows the result.

## 1. Source text

### 1.1 Characters and lines

- **R-1.1.1** A source file is UTF-8. Bytes that aren't UTF-8 are refused (E0107).
- **R-1.1.2** One byte order mark (U+FEFF) at the very start of a file is skipped. Anywhere else it is refused (E0101).
- **R-1.1.3** CR LF, LF and CR each end one line. Line numbers count from 1.
- **R-1.1.4** Between words, spaces, tabs and line ends are blank. A line end has no other meaning, except that it ends a `//` comment and may not be inside a literal.
- **R-1.1.5** Characters that make code look different from what the compiler reads are refused everywhere, also in comments and strings (E0101): control characters except tab, CR and LF; U+0080 to U+009F; U+00AD, U+061C, U+180E, U+200B to U+200F, U+2028 to U+202E, U+2060 to U+206F, U+FEFF and U+E0000 to U+E007F.
- **R-1.1.6** Outside comments and strings, every other character that isn't part of the language is refused (E0101), for example `é`, `?` and the no-break space U+00A0. In comments all visible characters are allowed.

### 1.2 Comments

- **R-1.2.1** `//` starts a comment up to the end of the line.
- **R-1.2.2** `(* ... *)` and `/* ... */` are comments that may cover several lines.
- **R-1.2.3** Comments of the same kind nest: `(* a (* b *) c *)` is one comment. The other two kinds have no meaning inside: `(* /* *)` is complete, and so is `/* (* // */`.
- **R-1.2.4** A comment that isn't closed is an error on the line where it starts (E0202).
- **R-1.2.5** A comment counts as a blank: `a(* x *)b` is two words.
- **R-1.2.6** Comment marks inside a string are text: `'(* a // b'` has 9 characters.

### 1.3 Names

- **R-1.3.1** A name has the letters `A` to `Z` and `a` to `z`, digits and underscores. It starts with a letter or an underscore, and has at least one letter or digit. `_a`, `a__b` and `a_` are fine; `_` alone is refused (E0201).
- **R-1.3.2** Upper and lower case are the same, in names, keywords, literals and addresses. Messages and the API show a name as it was declared.
- **R-1.3.3** A name has at most 128 characters (E0306).
- **R-1.3.4** The SCL forms `#name` and `"name"` are refused (E0108). The message says to write `name`. They are no part of the standard, and one name has one way to write it.
- **R-1.3.5** A keyword from the table can't be a name (E0303).
- **R-1.3.6** The names of standard functions, blocks and types of chapter 9, and of the conversions of chapter 5, can't be the name of a POU or a type (E0303). That includes the conversions that the enumerations of the project bring, such as `Mode_TO_INT`, with every name of the enumeration (R-4.3.6). They can be the name of a variable, a parameter or a member: `Left : BOOL;` is fine, and `LEFT(s, 2)` still calls the function. `Alarm : INT;` is fine too. Only a global variable can't be called `AlarmClass`, because that is a type (R-2.2.1).

| Keywords | |
|---|---|
| Parts | `PROGRAM END_PROGRAM FUNCTION END_FUNCTION FUNCTION_BLOCK END_FUNCTION_BLOCK TYPE END_TYPE STRUCT END_STRUCT` |
| Variables | `VAR VAR_INPUT VAR_OUTPUT VAR_IN_OUT VAR_TEMP VAR_GLOBAL VAR_EXTERNAL END_VAR CONSTANT RETAIN AT ARRAY OF` |
| Statements | `IF THEN ELSIF ELSE END_IF CASE END_CASE FOR TO BY DO END_FOR WHILE END_WHILE REPEAT UNTIL END_REPEAT EXIT CONTINUE RETURN` |
| Operators and values | `AND OR XOR NOT MOD TRUE FALSE` |
| Types | `BOOL BYTE WORD DWORD LWORD SINT USINT INT UINT DINT UDINT LINT ULINT REAL LREAL TIME STRING` |
| Not supported, but reserved | `NON_RETAIN PERSISTENT VAR_ACCESS VAR_CONFIG VAR_INST VAR_STAT CONFIGURATION END_CONFIGURATION RESOURCE END_RESOURCE NAMESPACE END_NAMESPACE CLASS END_CLASS METHOD END_METHOD INTERFACE END_INTERFACE PROPERTY END_PROPERTY EXTENDS IMPLEMENTS THIS SUPER UNION END_UNION POINTER REFERENCE REF_TO NULL CHAR WCHAR WSTRING LTIME DATE LDATE TIME_OF_DAY TOD LTOD DATE_AND_TIME DT LDT AND_THEN OR_ELSE GOTO` |

- **R-1.3.7** A reserved word that isn't supported, as in `METHOD` or `x : LTIME;`, outside a declaration of a name gives E0204, and the message names the feature. As a name it gives E0303. Only `Class` is also the name of a property of `ALARM` (R-9.10.3), and stands where the name of a member or parameter can.

Words such as `STEP`, `ACTION`, `TASK`, `ON` and `T` aren't keywords here, because they are common names.

### 1.4 Numbers

- **R-1.4.1** An integer is a row of digits: `0`, `42`, `007` (which is 7).
- **R-1.4.2** `2#`, `8#` and `16#` give the base: `2#1010` is 10, `8#17` is 15, `16#fF` is 255. Other bases are refused (E0102).
- **R-1.4.3** A single underscore may stand between two digits: `1_000_000`, `16#FF_FF`. Elsewhere, or two in a row, it is refused (E0102).
- **R-1.4.4** A real has decimal digits on both sides of a point: `1.5`, `0.5`. It may have an exponent: `1.5E3`, `1.5e-3`, `1.0E+3`. `1.`, `.5` and `1E3` are refused (E0102, and E0201 for `.5`).
- **R-1.4.5** `1..5` is the integer 1, two points and the integer 5.
- **R-1.4.6** The largest integer literal is 18446744073709551615. A larger one, or a real that is too large for LREAL, is refused (E0102). A real that is too small becomes 0.0.
- **R-1.4.7** A type name and `#` give a literal a type: `INT#5`, `INT#-5`, `UINT#16#FFFF`, `WORD#2#11`, `REAL#1.5`, `LREAL#-2.0E3`, `REAL#5`. This works for all integer types, bit strings, REAL, LREAL and BOOL. The value must fit the type (E0102): `INT#40000` and `REAL#1.0E39` are refused.
- **R-1.4.8** `TRUE` and `FALSE` are the values of BOOL. `BOOL#1`, `BOOL#0`, `BOOL#TRUE` and `BOOL#FALSE` are the same values. `0` and `1` alone are numbers, not BOOL.
- **R-1.4.9** A literal has no blanks inside. A letter or digit straight after it is refused (E0102): `12ab`, `16#FG`.

A minus sign in front of a number is an operator, except straight after `#`. R-6.2.2 makes sure that `-32768` still fits INT.

### 1.5 Times

- **R-1.5.1** `T#` or `TIME#` is followed by one or more parts, each a number with a unit: `d`, `h`, `m`, `s`, `ms`, `us`, `ns`. `T#1h2m3.5s` is 3723.5 s.
- **R-1.5.2** The units come in the order of R-1.5.1, each at most once. Otherwise E0106.
- **R-1.5.3** Only the last part may have a decimal point: `T#1.5s` is fine, `T#1.5h2m` is refused (E0106).
- **R-1.5.4** Only the first part may be larger than its unit allows: `T#90m` and `T#36h5m` are fine, `T#1h90m` is refused (E0106). The limits are 24 h, 60 m, 60 s, 1000 ms, 1000 us and 1000 ns, each not included.
- **R-1.5.5** A single underscore may stand between two parts, and between two digits: `T#1h_30m`, `T#10_000ms`.
- **R-1.5.6** A minus sign may follow the `#` and counts for the whole value: `T#-1m30s` is -90 s.
- **R-1.5.7** A value that isn't a whole number of nanoseconds, or that doesn't fit TIME, is refused (E0106): `T#0.5ns`.

### 1.6 Strings

- **R-1.6.1** A string stands between single quotes: `'abc'`, `''`. It must end on the same line (E0105).
- **R-1.6.2** One character is one byte. Characters U+0020 to U+007E and U+00A0 to U+00FF are allowed (without U+00AD, R-1.1.5) and get the byte with the same number, as in Latin-1: `'é'` has length 1 and holds the byte 16#E9. Any other character is refused (E0105), for example `'€'`.
- **R-1.6.3** `$` starts an escape. Letters may be lower case. Any other text after `$` is refused (E0105).

| Escape | Byte | |
|---|---|---|
| `$$` | 16#24 | dollar sign |
| `$'` | 16#27 | single quote |
| `$L`, `$N` | 16#0A | line feed, new line |
| `$P` | 16#0C | new page |
| `$R` | 16#0D | carriage return |
| `$T` | 16#09 | tab |
| `$` and two hexadecimal digits | that byte | `'$41'` is `'A'` |

- **R-1.6.4** A string literal has at most 254 characters after the escapes (E0105).

## 2. Program parts

### 2.1 Files

- **R-2.1.1** All files with the extension `.st` (in any case) in the folder `src` of the project and its subfolders form one program. Other files are ignored.
- **R-2.1.2** The order of files, and of parts inside a file, has no influence. Something may be used before it is declared, except a local variable, which stands above the code anyway.
- **R-2.1.3** A file holds any number of `PROGRAM`, `FUNCTION_BLOCK`, `FUNCTION`, `TYPE` and `VAR_GLOBAL` parts. Statements outside a POU are refused (E0201), and so are sections other than `VAR_GLOBAL` (E0309, R-3.1.1). One `;` may stand behind the end of a part or section, such as `END_VAR;` and `END_FUNCTION;`. A second one is refused (E0201), but after the last section of a POU it is an empty statement (R-7.1.2). An empty file, or one with only comments, is fine.
- **R-2.1.4** A project without `.st` files in `src` is refused (E0001). When there is a `main.st` next to `machine.toml`, the message says to move it into `src`.

This replaces the single `main.st` of phase 1. The old text goes inside a PROGRAM:

```iecst
PROGRAM Main
VAR
    Count : DINT;
END_VAR
    Count := Count + 1;
END_PROGRAM
```

### 2.2 Names of parts

- **R-2.2.1** POUs, types and global variables share one list of names for the whole project. A name that occurs twice is refused, also when it is in another file (E0302).
- **R-2.2.2** All parts are visible in all files.

### 2.3 PROGRAM

- **R-2.3.1** The project has exactly one PROGRAM, with any name. None or more than one is refused (E0307). Tasks in `machine.toml` come later.
- **R-2.3.2** In state RUN the PROGRAM runs once per scan, from its first statement to its end or to a `RETURN`.
- **R-2.3.3** A PROGRAM can't be called (E0501).

### 2.4 FUNCTION_BLOCK and FUNCTION

- **R-2.4.1** `FUNCTION_BLOCK Name ... END_FUNCTION_BLOCK` declares a type. Each variable of this type is an instance with its own memory, which keeps its values between calls.
- **R-2.4.2** `FUNCTION Name : Type ... END_FUNCTION` has a result. Inside the function its name is a variable that holds the result. It can be read and written, and has the start value of its type at the start of each call.
- **R-2.4.3** `FUNCTION Name ... END_FUNCTION`, without a type, has no result. It can only be called as a statement (E0401).
- **R-2.4.4** The result may have any type except a block (E0305).
- **R-2.4.5** A function keeps nothing between two calls.
- **R-2.4.6** Functions and blocks may read and write global variables.
- **R-2.4.7** A POU may not call itself, directly or through others. This is refused at the call (E0312). Only a call through a `VAR_IN_OUT` of a block may come back (R-17.6.1).
- **R-2.4.8** A POU without statements is fine. It does nothing.

### 2.5 TYPE

- **R-2.5.1** `TYPE ... END_TYPE` holds any number of types, also none, each ending with `;`. After `END_STRUCT` the `;` may be left out.

```iecst
TYPE
    Speed : REAL := 1.5;                          // another name for REAL, with its own start value
    Mode  : (Off, Hand, Auto := 10, Test);        // enumeration: 0, 1, 10, 11
    Drive : STRUCT
        Run   : BOOL;
        Actual : Speed;
    END_STRUCT;
    Row : ARRAY[1..3] OF INT := [10, 20, 30];
END_TYPE
```

- **R-2.5.2** A type can't contain itself, directly or through others (E0308).
- **R-2.5.3** Subranges, such as `INT(0..100)`, are refused (E0204).

## 3. Variables

### 3.1 Sections

- **R-3.1.1** These sections are allowed. Another combination is refused (E0309).

| Section | PROGRAM | FUNCTION_BLOCK | FUNCTION | Outside a POU | Keeps its value |
|---|---|---|---|---|---|
| `VAR` | yes | yes | yes | no | yes, in a FUNCTION no |
| `VAR_TEMP` | yes | yes | yes | no | no |
| `VAR_INPUT` | no | yes | yes | no | block: yes, function: no |
| `VAR_OUTPUT` | no | yes | yes | no | block: yes, function: no |
| `VAR_IN_OUT` | no | yes | yes | no | only during the call |
| `VAR_EXTERNAL` | yes | yes | yes | no | it is the global variable |
| `VAR_GLOBAL` | no | no | no | yes | yes |

- **R-3.1.2** `CONSTANT` may follow `VAR`, `VAR_GLOBAL` and `VAR_EXTERNAL`. `RETAIN` may follow `VAR_GLOBAL`, and `VAR` in a PROGRAM or FUNCTION_BLOCK. Both together, the same word twice, or elsewhere, is refused (E0309).
- **R-3.1.3** Sections may come in any order and more than once, but all before the first statement (E0201).
- **R-3.1.4** `a, b : INT := 5;` declares two variables, each with start value 5.
- **R-3.1.5** A name occurs once in a POU, over all its sections (E0302). The name of the POU itself also counts.
- **R-3.1.6** A global variable is visible in every POU without `VAR_EXTERNAL`. `VAR_EXTERNAL` is accepted for code from elsewhere. The global variable must exist, with the same type and the same CONSTANT, otherwise E0310.
- **R-3.1.7** A local variable, parameter or constant with the name of a global variable hides it in that POU. This gives the warning W0101. A method or property with such a name does so in its block, also with W0101.
- **R-3.1.8** A local variable may have the name of a type or of another POU. Where a type is needed the name is the type, before `(` R-8.1.1 decides, and elsewhere it is the variable.

### 3.2 Constants

- **R-3.2.1** A variable in a CONSTANT section never changes. Writing it is refused (E0402). It must have a start value (E0403), except where its type was declared with one, such as `TYPE Speed : REAL := 1.5; END_TYPE`.
- **R-3.2.2** A **constant expression** has only literals, constants of an elementary type, STRING or enumeration, single bits of such a constant (`w.3`), enumeration values, operators and brackets. It is needed for start values, array bounds, string lengths, enumeration values and CASE labels. Anything else there is refused (E0403), also a function call.
- **R-3.2.3** In a constant expression a result outside its type is refused (E0404), where the same calculation in a statement would wrap around: `VAR CONSTANT c : INT := INT#32767 + INT#1; END_VAR` is an error. A REAL or LREAL that would be infinite or NaN is refused too (E0404): `LREAL#1.0 / LREAL#0.0`.
- **R-3.2.4** Constants and types may refer to each other in any order. A circle is refused (E0308), also one through a type: `C1 : STRING[C1] := 'a';`, or `TYPE E : (A := C2); END_TYPE` with `C2 : E := E#A;`. A constant with its own value doesn't need the start value of its type.
- **R-3.2.5** A constant can't be an instance (E0305). It may be a structure, array or string.

### 3.3 Start values

- **R-3.3.1** Without a start value, a variable has the start value of its type. For the types of chapter 4 this is 0, 0.0, FALSE, `T#0s` or `''`, for an enumeration its first value in the list, and for a structure or array the start values of its members or elements. A type with its own start value gives that one.
- **R-3.3.2** The value converts as in an assignment (chapter 5): `r : REAL := 5;` is fine, `i : INT := 5.0;` is refused (E0401).
- **R-3.3.3** Arrays take a list: `[1, 2, 3]`. `n(v)` stands for `n` times `v`: `[1, 3(0), 2]` is `[1, 0, 0, 0, 2]`. `n` is an integer literal or the name of a constant, 1 or more. With several dimensions the last index changes fastest: for `ARRAY[1..2, 1..3]` the list is `[1,1] [1,2] [1,3] [2,1] [2,2] [2,3]`.
- **R-3.3.4** A shorter list leaves the last elements at the start value of the element type. A longer list is refused (E0406).
- **R-3.3.5** Structures take names: `(Run := TRUE, Actual := 2.0)`. Members that aren't named keep their own start value, which is the one in the declaration of this structure. An unknown name is E0412, the same name twice E0406.
- **R-3.3.6** An instance takes the same form, only for its `VAR_INPUT`: `t : TON := (PT := T#5s);`. Another name is refused (E0412). An `ALARM` also takes its properties there (R-9.10.3).
- **R-3.3.7** Lists and names nest: `[(Run := TRUE), (Actual := 3.0)]`. They can only be used in declarations. In a statement they are refused (E0201).
- **R-3.3.8** Start values are set once, when the PLC process loads the program, before the first scan. A change from STOP to RUN, and a reset of a fault, keep all values.
- **R-3.3.9** `VAR_IN_OUT`, `VAR_EXTERNAL` and variables with `AT` can't have a start value (E0309).
- **R-3.3.10** A start value that is too long for its STRING is cut off (R-5.1.3) and gives the warning W0103, for a constant too: `VAR CONSTANT s : STRING[3] := 'abcde'; END_VAR`.

### 3.4 Temporary variables

- **R-3.4.1** `VAR_TEMP`, and in a FUNCTION also `VAR`, `VAR_OUTPUT` and the result, get their start value at the start of every call. They never hold something from an earlier call.
- **R-3.4.2** An instance can't be temporary, so it is refused in `VAR_TEMP` and in `VAR` of a FUNCTION (E0305).

### 3.5 Retained variables

- **R-3.5.1** `RETAIN` variables keep their value when the PLC process stops and starts again. All others get their start value.
- **R-3.5.2** A retained instance, structure or array is retained completely, also the hidden state of a timer. In a block, `VAR RETAIN` retains these variables of every instance, also when the instance itself isn't in a RETAIN section.
- **R-3.5.3** At the start, a saved value is used when R-14.1.1 says that it is the same variable, and it is RETAIN in both programs. Otherwise the variable gets its start value.
- **R-3.5.4** The program time (R-9.1.1) is saved with the retained variables. A retained timer that was running goes on with the time it had. The time without power doesn't count.

When the values are saved is part of the runtime, see `docs/design/phase-1.md`.

### 3.6 Paths

A path is the full name of a variable for the API, scenario files, retained values and online changes.

- **R-3.6.1** The path of a global variable is its name. The path of a variable in the PROGRAM is the name of the PROGRAM, a point and its name: `Main.Count`. There is no short form.
- **R-3.6.2** A member of a structure, and an input, output or `VAR` of an instance, follows after a point: `Main.t1.ET`.
- **R-3.6.3** An element follows in square brackets, with decimal numbers, commas and no blanks: `Main.a[3]`, `Main.m[-1,2]`.
- **R-3.6.4** These have no path: `VAR_TEMP`, `VAR_IN_OUT`, constants and everything in a FUNCTION.

### 3.7 AT

- **R-3.7.1** `Sensor AT %IX0.0 : BOOL;` gives an address a name. Both read and write the same place (chapter 10).
- **R-3.7.2** `AT` is allowed in `VAR` of a PROGRAM and in `VAR_GLOBAL`, both without CONSTANT and RETAIN, and with one name per declaration. Elsewhere it is refused (E0311).
- **R-3.7.3** The type must be one that R-10.2.1 lists for the address (E0311).
- **R-3.7.4** Several variables may use the same or overlapping addresses.

## 4. Types

### 4.1 Elementary types

- **R-4.1.1** The elementary types have these sizes and ranges.

| Type | Bits | Values |
|---|---|---|
| `BOOL` | 1 (stored in a byte) | FALSE, TRUE |
| `BYTE`, `WORD`, `DWORD`, `LWORD` | 8, 16, 32, 64 | bit strings, from 0 to 16#FF, 16#FFFF, 16#FFFF_FFFF, 16#FFFF_FFFF_FFFF_FFFF |
| `SINT` | 8 | -128 to 127 |
| `USINT` | 8 | 0 to 255 |
| `INT` | 16 | -32768 to 32767 |
| `UINT` | 16 | 0 to 65535 |
| `DINT` | 32 | -2147483648 to 2147483647 |
| `UDINT` | 32 | 0 to 4294967295 |
| `LINT` | 64 | -9223372036854775808 to 9223372036854775807 |
| `ULINT` | 64 | 0 to 18446744073709551615 |
| `REAL` | 32 | IEEE 754 binary32, about 7 digits, up to 3.4E38 |
| `LREAL` | 64 | IEEE 754 binary64, about 15 digits, up to 1.8E308 |
| `TIME` | 64 | a signed number of nanoseconds, about -292 to 292 years |

- **R-4.1.2** `TIME` has nanoseconds: `T#100us` is not zero, and `T#1ms + T#1ns` is larger than `T#1ms`. It has 32 bits and milliseconds in TIA and TwinCAT. The scan here can be shorter than 1 ms.
- **R-4.1.3** `LTIME`, `CHAR`, `WCHAR`, `WSTRING`, `DATE`, `TIME_OF_DAY`, `DATE_AND_TIME` and their long forms are refused (E0204).

### 4.2 STRING

- **R-4.2.1** `STRING[n]` holds 0 to `n` characters of one byte. `n` is a constant expression from 1 to 254 (E0405). `STRING` alone is `STRING[80]`, as in TwinCAT; TIA takes 254. `STRING(n)` is refused (E0201).
- **R-4.2.2** A string knows its length. It may hold every byte, also 0.
- **R-4.2.3** Single characters can't be reached with `s[1]` (E0411), because TIA counts from 1 and TwinCAT from 0. Use `MID`.

### 4.3 Enumerations

- **R-4.3.1** `(A, B := 5, C)` gives each name a number: the first is 0, each next one is one more than the one before, unless it has its own. Here 0, 5 and 6.
- **R-4.3.2** The numbers are of type INT (E0404). The same name or the same number twice in one enumeration is refused (E0302).
- **R-4.3.3** A value is written `Mode#Auto` or, as in TwinCAT, `Mode.Auto`. The name alone is refused (E0301). There are no blanks around the `#`. In `Mode.Auto`, a variable called `Mode` goes first. `T#` and `TIME#` always start a time (R-1.5.1), so a value of an enumeration called `T` is written `T.Auto`.
- **R-4.3.4** The start value of the type is its first value, or the one after the list: `TYPE Mode : (Off, Auto) := Auto; END_TYPE`. Inside the type the name stands alone.
- **R-4.3.5** Two values of the same enumeration can be compared with `=` and `<>`, and assigned. Other operators, numbers and other enumerations are refused (E0401).
- **R-4.3.6** `Mode_TO_INT(m)`, with the name of the type, gives the number. Another name of the type does the same: with `M2 : Mode;` in TYPE, `M2_TO_INT(m)` works too. There is no conversion from a number to an enumeration, so a variable always holds a value of its list.
- **R-4.3.7** An enumeration is always declared in `TYPE` with a name. In a variable section, or with another base type such as `(A, B) DINT`, it is refused (E0204).

### 4.4 Structures

- **R-4.4.1** A structure has one or more members of any type except blocks (E0305), each with a start value if needed. A structure is always declared in `TYPE` with a name; elsewhere it is refused (E0204).
- **R-4.4.2** `s.Member` is a variable. An unknown member is refused (E0412). Members may have the name of anything else.

### 4.5 Arrays

- **R-4.5.1** `ARRAY[lo..hi] OF Type` has the elements `lo` to `hi`. Both are constant expressions within DINT, `lo` may be negative, and `lo` may not be above `hi` (E0405).
- **R-4.5.2** `ARRAY[1..2, 0..9] OF Type` has two dimensions, used as `a[i, j]`. There are at most 6 (E0405). `a[i][j]` is for an array of arrays and doesn't fit here (E0411), nor the other way round.
- **R-4.5.3** An index is an integer of a type that converts to LINT by itself, or LINT. ULINT is refused (E0401). A constant index outside the bounds is refused (E0404). Another one is checked at run time and gives F0001. Each dimension is checked on its own.
- **R-4.5.4** The elements may have any type, also instances: `t : ARRAY[1..4] OF TON;`.
- **R-4.5.5** `ARRAY[*]` is refused (E0204).

### 4.6 The same type

- **R-4.6.1** `TYPE Speed : REAL; END_TYPE` is another name for REAL. Both are the same type.
- **R-4.6.2** Two arrays have the same type when their bounds are equal in every dimension and their element types are the same. Two `STRING[n]` are the same type when `n` is equal. Structures, enumerations and blocks are the same type only when they have the same name.
- **R-4.6.3** A block, and an array of blocks, can be the type of a variable in `VAR` of a PROGRAM or FUNCTION_BLOCK, `VAR_GLOBAL`, `VAR_EXTERNAL` and `VAR_IN_OUT`. An `ALARM` can't be in an array or a `VAR_IN_OUT` (R-9.10.5). Everywhere else a block is refused (E0305): in `VAR_INPUT`, `VAR_OUTPUT`, `VAR_TEMP`, constants, structures, and as a result or in `VAR` of a FUNCTION. It is never copied: an assignment is refused (E0401).

## 5. Conversions

### 5.1 By itself

- **R-5.1.1** A value converts by itself only when nothing can get lost:

| From | To |
|---|---|
| `SINT` | `INT DINT LINT REAL LREAL` |
| `USINT` | `INT UINT DINT UDINT LINT ULINT REAL LREAL` |
| `INT` | `DINT LINT REAL LREAL` |
| `UINT` | `DINT UDINT LINT ULINT REAL LREAL` |
| `DINT` | `LINT LREAL` |
| `UDINT` | `LINT ULINT LREAL` |
| `REAL` | `LREAL` |
| `BYTE` | `WORD DWORD LWORD` |
| `WORD` | `DWORD LWORD` |
| `DWORD` | `LWORD` |

- **R-5.1.2** Everything else is refused (E0401), and the message names the conversion to use. That includes `DINT` to `REAL`, `LINT` to `LREAL`, `UINT` to `INT`, and every step between numbers, bit strings, BOOL and TIME.
- **R-5.1.3** The exception is the string: `STRING[n]` converts to every other length. A text that is too long is cut off at the end, without an error: with `s : STRING[3];`, `s := 'abcde';` gives `'abc'`.

### 5.2 Explicit conversions

- **R-5.2.1** `X_TO_Y(v)` exists for two different types X and Y with "yes" here. Others are refused (E0501).

| From \ To | BOOL | integer | bit string | REAL, LREAL | TIME | STRING |
|---|---|---|---|---|---|---|
| BOOL | | yes | yes | no | no | yes |
| integer | yes | yes | yes | yes | yes | yes |
| bit string | yes | yes | yes | no | no | no |
| REAL, LREAL | no | yes | no | yes | yes | yes |
| TIME | no | yes | no | yes | | no |
| STRING | yes | yes | no | yes | no | |

`REAL_TO_DWORD` and `WORD_TO_STRING` are left out because TIA and TwinCAT give them different meanings.

- **R-5.2.2** The argument first converts to X by itself: `DINT_TO_REAL(i)` with an INT is fine.
- **R-5.2.3** The result of `X_TO_STRING` fits in `STRING[24]`. `STRING_TO_Y` takes a string of any length.

### 5.3 Exact results

- **R-5.3.1** Between integers and bit strings of any size, the result has the value modulo 2 to the power of the bits of Y. In other words, the low bits stay and a signed value is extended with its sign.

| Expression | Result |
|---|---|
| `DINT_TO_INT(70000)` | 4464 |
| `UINT_TO_INT(40000)` | -25536 |
| `INT_TO_UINT(-1)` | 65535 |
| `INT_TO_DWORD(-1)` | 16#FFFF_FFFF |
| `BYTE_TO_SINT(16#80)` | -128 |
| `BYTE_TO_INT(16#80)` | 128 |

- **R-5.3.2** Integer to REAL or LREAL gives the nearest value, and halfway the one with an even last bit: `DINT_TO_REAL(16777217)` is 16777216.0.
- **R-5.3.3** LREAL to REAL rounds in the same way. Above the range of REAL it gives plus or minus infinity. NaN stays NaN.
- **R-5.3.4** REAL or LREAL to an integer rounds to the nearest whole number, and halfway to the even one: 2.5 gives 2, 3.5 gives 4, -2.5 gives -2.
- **R-5.3.5** REAL or LREAL outside the range of the integer gives its nearest limit, also for infinity: `REAL_TO_INT(1.0E10)` is 32767, `REAL_TO_USINT(-3.0)` is 0. NaN gives 0.
- **R-5.3.6** `BOOL_TO_Y` gives 0 or 1. `X_TO_BOOL` gives FALSE for 0 and TRUE for everything else: `INT_TO_BOOL(2)` is TRUE.
- **R-5.3.7** TIME to an integer gives whole milliseconds. The rest is dropped: `TIME_TO_DINT(T#1.9ms)` is 1, and -1 for `T#-1.9ms`. Then R-5.3.1 applies.
- **R-5.3.8** An integer to TIME counts milliseconds: `INT_TO_TIME(1500)` is `T#1.5s`. For LINT and ULINT a result outside TIME wraps around.
- **R-5.3.9** TIME to LREAL gives milliseconds with their fraction. It calculates the nanoseconds `/ 1000000.0` in LREAL: `TIME_TO_LREAL(T#1500us)` is 1.5. `TIME_TO_REAL` rounds that result to REAL.
- **R-5.3.10** REAL or LREAL to TIME takes milliseconds, calculates `v * 1000000.0` in LREAL and makes nanoseconds of it as in R-5.3.4 and R-5.3.5: `REAL_TO_TIME(0.5)` is `T#500us`.
- **R-5.3.11** `BOOL_TO_STRING` gives `'TRUE'` or `'FALSE'`. An integer gives its decimal digits, with `-` when negative: `INT_TO_STRING(-5)` is `'-5'`.
- **R-5.3.12** REAL or LREAL to STRING gives the shortest digits that read back as the same value of that type, with at least one digit after the point. From 1.0E-4 up to but not including 1.0E16, and for zero, there is no exponent. Otherwise there is one digit before the point, then `E` and the exponent without `+`. The digits themselves decide this, not the exact value: `REAL#1.0E-4` gives `'0.0001'`, although the nearest REAL lies just below 1.0E-4.

| Value | Text |
|---|---|
| 0.1 (REAL or LREAL) | `'0.1'` |
| 100.0 | `'100.0'` |
| -0.0 | `'-0.0'` |
| 1.0E16 | `'1.0E16'` |
| 0.00005 | `'5.0E-5'` |
| infinity, minus infinity, NaN | `'INF'`, `'-INF'`, `'NAN'` |

- **R-5.3.13** STRING to a number ignores spaces at the start and the end. The rest must be, for an integer, an optional `+` or `-` and digits; for a real, also an optional point with digits after it and an optional `E` or `e` with an optional sign and digits. A text in another form, and a number outside the range of Y, gives 0: `STRING_TO_INT(' -12 ')` is -12, `STRING_TO_INT('12x')`, `STRING_TO_INT('')` and `STRING_TO_INT('40000')` are 0. `'INF'` and `'NAN'` have another form too, so `STRING_TO_REAL('INF')` is 0.0.
- **R-5.3.14** `STRING_TO_BOOL` gives TRUE for `'TRUE'` in any case and for `'1'`, also with spaces around it. Everything else gives FALSE.

## 6. Expressions

### 6.1 Priority

- **R-6.1.1** Operators with a higher priority bind first. On the same level the order is from left to right: `10 - 4 - 3` is 3.

| Priority | Operators |
|---|---|
| 1 (first) | brackets, function calls, literals, variables |
| 2 | `-` and `+` with one operand, `NOT` |
| 3 | `**` |
| 4 | `*` `/` `MOD` |
| 5 | `+` `-` |
| 6 | `<` `>` `<=` `>=` |
| 7 | `=` `<>` |
| 8 | `AND` `&` |
| 9 | `XOR` |
| 10 (last) | `OR` |

- **R-6.1.2** `NOT a = b` is `(NOT a) = b`.
- **R-6.1.3** `-a ** b` and `a ** b ** c` are refused (E0205). Languages don't agree on what they mean, so write the brackets. The same counts for `+` and `NOT` in front, and for a literal: `-2.0 ** 2.0`. `a ** -b` is fine.
- **R-6.1.4** `&` is the same as `AND`.

### 6.2 Untyped numbers

A number without a type name, such as `5` or `0.1`, is **untyped**. It takes its type from what stands next to it.

- **R-6.2.1** When all operands of `+ - * / MOD **` are untyped, the compiler calculates the result, and the result is untyped too. With only integers it is an exact integer, and `/` drops the fraction: `7 / 2` is 3. When one of them is a real, it calculates in LREAL. `MOD` needs integers (E0401). `**` always calculates in LREAL and gives an untyped real: `r : REAL := 2.0 ** 3.0;` is 8.0, and `i : INT := 2 ** 3;` is refused (E0401).
- **R-6.2.2** So `-32768` is one untyped number that fits INT, and `100 * 1000` is 100000 in a DINT.
- **R-6.2.3** An untyped integer result must lie between -9223372036854775808 and 18446744073709551615 (E0404), and an untyped real result must be finite (E0404). Dividing an untyped number by an untyped zero is E0410, also `1.0 / 0.0`.
- **R-6.2.4** An untyped integer next to an operand of an integer or bit string type gets that type. It must fit (E0404): with `i : INT`, `i + 1` is INT, and `i + 40000` and `i > 40000` are refused. The message suggests `DINT#40000`.
- **R-6.2.5** An untyped number next to a REAL or LREAL gets that type, rounded to the nearest value. Above the range it is refused (E0404). An untyped real has the precision of LREAL before that; `REAL#0.1` is rounded only once.
- **R-6.2.6** An untyped real next to an operand of an integer type makes both REAL when that type converts to REAL by itself, and otherwise LREAL: `i * 0.5` is REAL for an INT and LREAL for a DINT. LINT and ULINT are refused (E0401).
- **R-6.2.7** In an assignment, a start value, a parameter, a CASE label or a FOR limit, an untyped number gets the type that is needed there, by R-6.2.4 and R-6.2.5. An untyped real for an integer is refused (E0401).
- **R-6.2.8** A call of a standard function whose result has the common type `T` of its arguments (R-9.5.8) is untyped itself when all arguments for `T` are untyped. It is an untyped real when one of them is a real or when the function always calculates in reals (`SQRT`, `NORM_X`), and otherwise an untyped integer. A type that is needed at its place (R-6.2.4 to R-6.2.7) becomes `T`, also for such a call inside it, and every number must fit it (E0404): with `i : INT`, `i := ABS(MIN(-5, 3));` and `i + SEL(b, 1, 2)` calculate in INT, and `i := MAX(1, 40000);` is refused.
- **R-6.2.9** Comparing two untyped numbers compares their exact values: `5 > 4` is TRUE, `1 = 1.0` is TRUE.
- **R-6.2.10** `AND`, `OR`, `XOR` and `NOT` with only untyped numbers are refused (E0401), because the number of bits isn't known: write `BYTE#16#F0 OR 16#0F`.
- **R-6.2.11** Where no type is needed, such as for an index or in `CASE ABS(-5) OF`, an untyped integer is DINT, or LINT or ULINT when it doesn't fit DINT, in this order. A call takes the first of these that holds all its numbers; without one it is refused (E0401). An untyped real is LREAL. This also holds for a call of R-6.2.8 behind a sign or next to another untyped operand: `SEL(b, 1, 2) * 10` is DINT, so for an INT write `SEL(b, INT#1, 2) * 10`. `SHL`, `SHR`, `ROL` and `ROR` are refused with only untyped numbers (E0401).

A constant with a name has the type of its declaration. It isn't untyped.

### 6.3 Types in an operation

- **R-6.3.1** Two typed operands become their **common type**: the first in the list to which both convert by themselves (R-5.1.1) or that they already have.
  - Numbers: SINT, USINT, INT, UINT, DINT, UDINT, LINT, ULINT, REAL, LREAL
  - Bit strings: BYTE, WORD, DWORD, LWORD
- **R-6.3.2** Without a common type the operation is refused (E0401).

| Operands | Common type |
|---|---|
| INT and INT | INT |
| SINT and USINT | INT |
| INT and UINT | DINT |
| DINT and UDINT | LINT |
| INT and REAL | REAL |
| DINT and REAL | LREAL |
| LINT and ULINT | none |
| LINT and LREAL | none |

- **R-6.3.3** The operation is done in the common type, and for `+ - * / MOD` that is also the type of the result. The target of an assignment has no influence. With `a, b : INT := 200;` and `d : DINT;`, `d := a * b;` gives -25536. Write `INT_TO_DINT(a) * b` to get 40000.

### 6.4 Arithmetic

- **R-6.4.1** `+ - * /` work on integers and reals, `MOD` only on integers. Bit strings, BOOL, strings and enumerations are refused (E0401).
- **R-6.4.2** An integer result outside its type wraps around: 32767 + 1 is -32768 in INT, and 0 - 1 is 255 in USINT. It is not an error.
- **R-6.4.3** Integer `/` drops the fraction: `-7 / 2` is -3.
- **R-6.4.4** `MOD` has the sign of the left operand: `-7 MOD 3` is -1, `7 MOD -3` is 1. So `(a / b) * b + (a MOD b)` is `a`.
- **R-6.4.5** The lowest value divided by -1 wraps around to itself: -32768 / -1 is -32768 in INT. `MOD -1` is 0.
- **R-6.4.6** Integer `/` and `MOD` by zero stop the program with F0002. When the divisor is a constant expression, it is refused (E0410).
- **R-6.4.7** Reals follow IEEE 754, each operation rounded to the nearest value of its own type and halves to even. They never stop the program: with `a : REAL := 1.0;` and `z : REAL;`, `a / z` and `a / 0.0` are infinity and `z / z` is NaN.
- **R-6.4.8** `-` with one operand works on signed integers, reals and TIME. The lowest integer stays itself. For unsigned types it is refused (E0401). `+` with one operand works on all numbers and TIME and changes nothing.
- **R-6.4.9** `**` takes the common type of its operands. An integer type then becomes REAL when it converts to REAL by itself, LREAL when it converts to LREAL, and is otherwise refused (E0401). The result has that type: with `i : INT := 3;`, `i ** 2` is the REAL 9.0. It is the function `EXPT` (R-9.6.3).
- **R-6.4.10** A divisor, an index (R-4.5.3) or a step (R-7.5.6) with only constants is checked with the value that it would have in the running program, so with wrap-around: `5 / (INT#32767 + INT#1 + INT#-32768)` is refused (E0410), because the divisor is 0.

### 6.5 TIME

- **R-6.5.1** `TIME + TIME` and `TIME - TIME` give TIME. Results outside TIME wrap around.
- **R-6.5.2** `TIME * number`, `number * TIME` and `TIME / number` give TIME. An integer must convert to LINT by itself, or be LINT (E0401). The result of an integer division drops the fraction of a nanosecond; division by zero gives F0002 or E0410. Multiplication wraps around.
- **R-6.5.3** With a REAL or LREAL, the nanoseconds are calculated in LREAL and converted as in R-5.3.4 and R-5.3.5: `T#1s * 0.5` is `T#500ms`, and `T#1s / 0.0` with a real variable that is 0.0 is the largest TIME.
- **R-6.5.4** Untyped numbers are LINT or LREAL here: `T#1s * 2` is `T#2s`.
- **R-6.5.5** Other operations with TIME are refused (E0401), also `TIME / TIME` and `T#1s + 5`.

### 6.6 Comparing

- **R-6.6.1** The result of a comparison is BOOL. Numbers and bit strings are compared in their common type, bit strings as numbers without a sign.
- **R-6.6.2** With REAL and LREAL, a comparison with NaN is FALSE, except `<>`, which is TRUE. -0.0 equals 0.0.
- **R-6.6.3** BOOL can only be compared with `=` and `<>`.
- **R-6.6.4** TIME is compared with TIME.
- **R-6.6.5** Strings are compared byte by byte, whatever their maximum length. The first different byte decides. When one string is the start of the other, the shorter one is smaller: `'ab' < 'abc'`, `'B' < 'a'`.
- **R-6.6.6** Structures, arrays and instances can't be compared (E0401).

### 6.7 AND, OR, XOR, NOT

- **R-6.7.1** With BOOL, `AND` doesn't evaluate its right side when the left side is FALSE, and `OR` not when it is TRUE. So `IF i <= 10 AND a[i] > 0 THEN` is safe for `a : ARRAY[1..10]`. TwinCAT evaluates both sides, except with `AND_THEN` and `OR_ELSE`.
- **R-6.7.2** `XOR` evaluates both sides.
- **R-6.7.3** With bit strings the operators work on each bit, in the common type, and both sides are evaluated: `16#F0 AND b` with `b : BYTE := 16#3C` is 16#30. `NOT BYTE#16#0F` is 16#F0.
- **R-6.7.4** Integers are refused (E0401). Convert them, as in `INT_TO_WORD(i) AND 16#FF`. A BOOL together with a bit string is refused too.

### 6.8 Single bits

- **R-6.8.1** `w.3` and `w.%X3` are bit 3 of a variable of type BYTE, WORD, DWORD or LWORD, as a BOOL. Bit 0 is the lowest: for `w := 16#0008`, `w.3` is TRUE.
- **R-6.8.2** The bit can be written: `w.0 := TRUE;` changes only that bit.
- **R-6.8.3** The number is a literal. Outside the type it is refused (E0404). Other types are refused (E0412).
- **R-6.8.4** Bytes and words inside a variable (`w.%B0`) are refused (E0204).

### 6.9 Order of evaluation

- **R-6.9.1** Operands are evaluated from left to right, and a value is read at that moment. If the function `Up` adds 1 to the global `g` and returns it, and `g` is 1, then `g + Up()` is 1 + 2.
- **R-6.9.2** Arguments of a call are evaluated in the order in which they are written, all before the call starts.
- **R-6.9.3** An assignment first evaluates its right side, then the indexes on its left side: with `i = 1` and a function `F` that sets the global `i` to 2, `a[i] := F();` writes `a[2]`.
- **R-6.9.4** An index is checked as soon as it is evaluated, before the next one: when `i` is outside its bounds, `a[i, F()]` stops the program without a call of `F`.

## 7. Statements

### 7.1 General

- **R-7.1.1** An assignment, a call, `EXIT`, `CONTINUE` and `RETURN` end with `;` (E0201). After `END_IF`, `END_CASE`, `END_FOR`, `END_WHILE` and `END_REPEAT` it may be left out.
- **R-7.1.2** A `;` alone is an empty statement and does nothing. A body may have no statements.
- **R-7.1.3** The compiler reports all errors it finds, in the order of file name and place, up to 100. After an error it goes on with the next statement. A name that isn't declared is reported once in each POU, and errors that only follow from another one aren't reported.

### 7.2 Assignment

- **R-7.2.1** `variable := expression;`. The value converts by itself to the type of the variable (chapter 5), otherwise E0401.
- **R-7.2.2** Whole structures and arrays, except arrays of instances (R-4.6.3), are copied when both sides have the same type (R-4.6.2), otherwise E0401.
- **R-7.2.3** Instances can't be assigned (E0401).
- **R-7.2.4** These can't be written (E0402): constants, inputs `%I`, `VAR_INPUT` inside its own POU, and from outside an instance everything except its `VAR_INPUT`. TIA and TwinCAT allow a POU to write its own inputs.
- **R-7.2.5** `a := b := 5;`, `a += 1;` and `S=` are refused (E0201).

### 7.3 IF

- **R-7.3.1** `IF c THEN ... ELSIF d THEN ... ELSE ... END_IF`. Conditions are BOOL (E0401). They are evaluated in order up to the first that is TRUE, and only that part runs. `ELSIF` may be repeated.

### 7.4 CASE

```iecst
CASE n OF
    1:        x := 1;
    2, 5..7:  x := 2;
ELSE
    x := 0;
END_CASE;
```

- **R-7.4.1** The selector is an integer, a bit string or an enumeration (E0401). It is evaluated once.
- **R-7.4.2** The first matching part runs, and then the CASE is ready. There is no fall-through. Without a match the `ELSE` part runs, and without `ELSE` nothing.
- **R-7.4.3** A label is a constant expression, a range `lo..hi` that includes both ends, or a list of these. It converts to the type of the selector (E0401, E0404).
- **R-7.4.4** A value that occurs in two labels, also through a range, and a range with `lo` above `hi`, are refused (E0409).
- **R-7.4.5** Labels of an enumeration are written in full: `Mode#Auto:` or `Mode.Auto:`. Ranges of an enumeration are refused (E0401).

### 7.5 FOR

`FOR i := start TO limit BY step DO ... END_FOR`. Without `BY` the step is 1.

- **R-7.5.1** The loop variable is an integer variable from `VAR` or `VAR_TEMP` of the same POU, without `AT`, index or member (E0413).
- **R-7.5.2** `start` and `limit` convert by themselves to the type of the loop variable (E0401). `step` converts by itself to LINT or is LINT, so it can be negative for an unsigned loop variable.
- **R-7.5.3** `start`, `limit` and `step` are evaluated once, in this order, before the loop variable gets its first value: with `i` = 5, `FOR i := 1 TO i` makes 5 passes. Later changes of their variables have no influence.
- **R-7.5.4** The loop variable gets `start`. Before each pass, also the first, the loop ends when the variable is above `limit` with a positive step, or below it with a negative step.
- **R-7.5.5** After each pass, the step is added without wrap-around. When the sum doesn't fit the type of the loop variable, the loop ends and the variable keeps its last value.

| Loop | Passes | Variable afterwards |
|---|---|---|
| `FOR i := 1 TO 3` | 1, 2, 3 | 4 |
| `FOR i := 1 TO 10 BY 4` | 1, 5, 9 | 13 |
| `FOR i := 3 TO 1` | none | 3 |
| `FOR u := 0 TO 255`, USINT | 256 passes | 255 |
| `FOR u := 2 TO 0 BY -1`, UINT | 2, 1, 0 | 0 |

- **R-7.5.6** A step that is a constant 0 is refused (E0408). A calculated step of 0 stops the program with F0003, also when no pass would run.
- **R-7.5.7** In the body the loop variable can only be read. An assignment to it, its use as `VAR_IN_OUT` or `=>` argument, and an inner FOR with the same variable are refused (E0407). Use `EXIT` to stop early. TIA and TwinCAT allow the change.

### 7.6 WHILE and REPEAT

- **R-7.6.1** `WHILE c DO ... END_WHILE` tests before each pass and runs while `c` is TRUE.
- **R-7.6.2** `REPEAT ... UNTIL c END_REPEAT` tests after each pass and stops when `c` is TRUE. The body runs at least once. A `;` after the condition is allowed.
- **R-7.6.3** The conditions are BOOL (E0401). A loop that takes too long stops the program with F0004.

### 7.7 EXIT, CONTINUE, RETURN

- **R-7.7.1** `EXIT` leaves the innermost loop. The variable of a FOR keeps its value of that moment.
- **R-7.7.2** `CONTINUE` ends the current pass of the innermost loop. FOR goes on with adding the step, WHILE and REPEAT with testing the condition.
- **R-7.7.3** `EXIT` and `CONTINUE` outside a loop are refused (E0206).
- **R-7.7.4** `RETURN` ends the POU. In the PROGRAM it ends the work of this scan.

## 8. Calls

### 8.1 Arguments

- **R-8.1.1** A name before `(` is first looked up as an instance, and otherwise as a function. Only a variable whose type is a block counts as an instance. With any other variable of that name, also an array of instances, the function is called. A name that is neither is refused (E0501).
- **R-8.1.2** With names: `F(IN := a, IO := b, Q => c)`. The order is free. An unknown name is E0505, the same name twice E0507. `:=` is for `VAR_INPUT` and `VAR_IN_OUT`, `=>` for `VAR_OUTPUT`; the wrong one is E0505.
- **R-8.1.3** Without names: `F(a, b)`. This is only for functions. The values fill `VAR_INPUT` and `VAR_IN_OUT` in the order of declaration, and all of them must be there (E0506 for too few, E0507 for too many). `F()` has no values at all, so it counts as a call with names (R-8.3.2). `VAR_OUTPUT` can't be reached in this way.
- **R-8.1.4** A mix of both, and an instance call without names, is refused (E0508).
- **R-8.1.5** An input converts as in an assignment. An output converts to its target in the same way (E0401).
- **R-8.1.6** `Q => c` copies the output to a variable after the call, in the order in which it is written. The indexes in `c` are evaluated at that moment. What is copied, and the result of a function, are always those of this call: in `x := F(Q => a[G()], R => b);` they don't change when `G` calls `F` too. The target must be writable (E0402). Outputs may always be left out.
- **R-8.1.7** Structures, arrays and strings as `VAR_INPUT` are copied. The caller's variable doesn't change.

### 8.2 VAR_IN_OUT

- **R-8.2.1** The POU works directly on the variable of the caller. A change is visible there at once.
- **R-8.2.2** A `VAR_IN_OUT` must always be given (E0506).
- **R-8.2.3** The argument is a variable of exactly the same type (R-4.6.2), otherwise E0509. That includes the length of a STRING. An instance may be passed too.
- **R-8.2.4** These can't be passed (E0509): expressions, constants, `VAR_INPUT` of the calling POU, outputs of an instance such as `t.Q`, inputs `%I`, and single bits such as `w.3` and `%QX0.0`, also with a name by `AT`.
- **R-8.2.5** An index in the argument is evaluated once, before the call: with `Swap(a[i], b)`, a change of `i` during the call has no influence.
- **R-8.2.6** The same variable may be passed twice. Then both names are the same place.
- **R-8.2.7** From outside, `inst.IO` can't be used (E0412).

### 8.3 Functions

- **R-8.3.1** A function with a result is used in an expression, or as a statement. Then the result is dropped.
- **R-8.3.2** Inputs that are left out in a call with names get their declared start value. In `F()` these are all inputs. For standard functions all inputs must be given (E0506).
- **R-8.3.3** `F(x).Member` and `F(x)[1]` are refused (E0201). Assign the result first.

### 8.4 Instances

- **R-8.4.1** `inst(IN := a, PT := T#5s);` first evaluates all arguments, then sets the inputs, then runs the body. It is a statement and has no value (E0401).
- **R-8.4.2** Inputs that are left out keep the value they had.
- **R-8.4.3** `inst.Q` reads an output, and `inst.IN` an input, at any moment. Before the first call they have their start value.
- **R-8.4.4** `inst.PT := T#5s;` sets an input without a call. Other `VAR` sections of the block can't be reached from code outside (E0412).
- **R-8.4.5** Each call runs the body, also a second one in the same scan. The state after the first call is where the second one starts.
- **R-8.4.6** An instance that isn't called does nothing and keeps all its values. Its timers use R-9.1.4 at the next call.
- **R-8.4.7** Two instances never share memory.
- **R-8.4.8** An element of an array of instances is called with its index: `t[i](IN := a);`. The index is evaluated once, before the arguments.
- **R-8.4.9** An instance that is called nowhere and isn't passed as `VAR_IN_OUT` gives the warning W0102. An array of instances counts as one. For a global instance, and for one in a block that runs, only the POUs, methods and properties count that the PROGRAM calls, directly or through others. A call counts also when it never runs, such as after `RETURN` or in `IF FALSE`.

## 9. Standard library

All names can be used without a declaration or library. They can't be replaced.

### 9.1 Program time

- **R-9.1.1** The program time is 0 in the first scan of the PROGRAM. At the start of each later scan the scan time is added. It is the same during a whole scan.
- **R-9.1.2** The scan time is `scan_period_us` of the project in simulated tests; in `plc-runtime` too, from one planned start of a scan to the next. When a scan takes so long that others can't start, the next one adds the scan times that were lost. So one long scan moves all timers on at once, in one step. The step has a limit: a scan that takes longer than the watchdog time of the PLC, or that starts longer than that after the end of the last one, is a fault. That time is 20 scan times and at least 20 ms, or at least 500 ms with `--no-rt`.
- **R-9.1.3** In STOP and FAULT the program time stands still. An online change doesn't change it. R-3.5.4 tells what happens at a restart.
- **R-9.1.4** Timers use the difference in program time between two calls. So a second call in the same scan adds nothing, and a call after three scans without one adds four scan times.
- **R-9.1.5** `TIME()` gives the program time, as in TwinCAT. It isn't part of the standard.

### 9.2 Timers

`TON`, `TOF` and `TP` have the same parameters.

| | Name | Type | |
|---|---|---|---|
| in | `IN` | BOOL | |
| in | `PT` | TIME | preset time |
| out | `Q` | BOOL | |
| out | `ET` | TIME | elapsed time |

- **R-9.2.1** The elapsed time is 0 in the call that sees the edge of `IN`. Before the first call, `IN` counts as FALSE. With a call in each scan, a scan time of 10 ms and the edge in scan 1:

| PT | `TON` comes on | `TOF` goes off | `TP` goes off |
|---|---|---|---|
| 0 ms | scan 1 | scan 1 | never on |
| 10 ms | scan 2 | scan 2 | scan 2 |
| 15 ms | scan 3 | scan 3 | scan 3 |
| 20 ms | scan 3 | scan 3 | scan 3 |

- **R-9.2.2** `TON`: while `IN` is TRUE, `ET` grows up to `PT`. `Q` is TRUE when `IN` is TRUE and `ET` has reached `PT`. When `IN` is FALSE, `ET` is 0 and `Q` is FALSE.
- **R-9.2.3** `TOF`: `Q` is TRUE while `IN` is TRUE, with `ET` 0. After `IN` goes to FALSE, `ET` grows up to `PT`; then `Q` goes to FALSE and `ET` stays at `PT` until `IN` is TRUE again. A `TOF` that never saw `IN` TRUE has `Q` FALSE and `ET` 0.
- **R-9.2.4** `TP`: a rising edge of `IN` starts a pulse. `Q` is TRUE until `ET` reaches `PT`, whatever `IN` does. An edge during the pulse is ignored. An edge in the call in which the pulse ends starts a new one. After the pulse `ET` stays at `PT` while `IN` is TRUE, and is 0 when `IN` is FALSE.

With `PT := T#20ms` and 10 ms scans:

| Scan | 1 | 2 | 3 | 4 | 5 |
|---|---|---|---|---|---|
| `TON` IN | TRUE | TRUE | TRUE | TRUE | FALSE |
| Q, ET in ms | FALSE, 0 | FALSE, 10 | TRUE, 20 | TRUE, 20 | FALSE, 0 |
| `TOF` IN | TRUE | FALSE | FALSE | FALSE | FALSE |
| Q, ET in ms | TRUE, 0 | TRUE, 0 | TRUE, 10 | FALSE, 20 | FALSE, 20 |
| `TP` IN | TRUE | FALSE | FALSE | TRUE | TRUE |
| Q, ET in ms | TRUE, 0 | TRUE, 10 | FALSE, 0 | TRUE, 0 | TRUE, 10 |

- **R-9.2.5** `ET` stops at `PT`: with `PT := T#15ms` it is 0, 10 and then 15 ms.
- **R-9.2.6** `PT` is read at each call. A shorter `PT` counts at once. A longer `PT` while the timer runs, or after `TON` has come on, lets `ET` go on from where it is. After a `TOF` or a pulse of `TP` has ended, another `PT` changes nothing: `ET` keeps the value it had at the end.
- **R-9.2.7** A negative `PT` counts as 0.

### 9.3 Edges and latches

| Block | Inputs | Output |
|---|---|---|
| `R_TRIG`, `F_TRIG` | `CLK : BOOL` | `Q : BOOL` |
| `SR` | `S1, R : BOOL` | `Q1 : BOOL` |
| `RS` | `S, R1 : BOOL` | `Q1 : BOOL` |

- **R-9.3.1** `R_TRIG`: `Q` is TRUE in the call where `CLK` is TRUE and was FALSE in the call before. Before the first call `CLK` counts as FALSE, so TRUE in the first call is an edge.
- **R-9.3.2** `F_TRIG`: `Q` is TRUE in the call where `CLK` is FALSE and was TRUE in the call before. FALSE in the first call is no edge.
- **R-9.3.3** `SR`: `Q1 := S1 OR (NOT R AND Q1)`. Setting wins.
- **R-9.3.4** `RS`: `Q1 := NOT R1 AND (S OR Q1)`. Resetting wins.

### 9.4 Counters

| Block | Inputs | Outputs |
|---|---|---|
| `CTU` | `CU, R : BOOL; PV : INT` | `Q : BOOL; CV : INT` |
| `CTD` | `CD, LD : BOOL; PV : INT` | `Q : BOOL; CV : INT` |
| `CTUD` | `CU, CD, R, LD : BOOL; PV : INT` | `QU, QD : BOOL; CV : INT` |

- **R-9.4.1** `CU` and `CD` count on a rising edge, as in `R_TRIG`. An edge during a reset or load is seen but not counted.
- **R-9.4.2** `CTU`: with `R`, `CV` is 0. Otherwise an edge of `CU` adds 1, up to 32767. Then `Q := CV >= PV`.
- **R-9.4.3** `CTD`: with `LD`, `CV` is `PV`. Otherwise an edge of `CD` takes off 1, down to -32768. Then `Q := CV <= 0`.
- **R-9.4.4** `CTUD`: `R` goes before `LD`, and `LD` before counting. When both edges come in the same call, `CV` doesn't change. The limits are those of `CTU` and `CTD`. Then `QU := CV >= PV` and `QD := CV <= 0`.

To count further than 32767, use a DINT and `R_TRIG`.

### 9.5 Selection

`T` is the common type of the arguments, see R-9.5.8.

| Function | Allowed for T |
|---|---|
| `MIN(IN1, IN2, ...) : T`, `MAX(IN1, IN2, ...) : T`, 2 to 16 inputs | numbers, TIME |
| `LIMIT(MN, IN, MX) : T` | numbers, TIME |
| `SEL(G : BOOL, IN0, IN1) : T` | elementary types, STRING, enumerations |
| `MUX(K : DINT, IN0, IN1, ...) : T`, 1 to 16 inputs after `K` | as `SEL` |
| `MOVE(IN) : T` | as `SEL` |

- **R-9.5.1** `MIN` and `MAX` give the smallest and largest value. With NaN, the result is the other value; when all are NaN, it is NaN. Of two equal values it gives the first, which matters only for -0.0 and 0.0.
- **R-9.5.2** `LIMIT` is `MIN(MAX(IN, MN), MX)`. So when `MN` is above `MX` the result is `MX`, and when `IN` is NaN it is `MN`.
- **R-9.5.3** `SEL` gives `IN0` when `G` is FALSE and `IN1` when it is TRUE.
- **R-9.5.4** `MUX` gives the input with number `K`. `K` below 0 gives `IN0`, above the last one the last one.
- **R-9.5.5** All arguments are evaluated, also those that aren't chosen. `SEL(i <= 10, 0, a[i])` still stops with F0001 for `i` = 11.
- **R-9.5.6** `MOVE` gives its input.
- **R-9.5.7** For strings, `T` is a STRING with the largest length of the arguments.
- **R-9.5.8** First the typed arguments get a common type: the first in the list of R-6.3.1 to which all of them convert, whatever their order. `MAX(d, ud, lr)` with a DINT, a UDINT and an LREAL is LREAL. Then every untyped number joins as if it stands next to a value of that type (R-6.2.4 to R-6.2.6). When all are untyped, R-6.2.8 and R-6.2.11 give `T`. Without a common type the call is refused (E0401). This also holds for `NORM_X` and `SCALE_X`, and for the two arguments of `ATAN2` and `EXPT`.
- **R-9.5.9** `MIN`, `MAX`, `MUX` and `CONCAT` take at most 16 inputs, `K` not counted (E0507). Their names are `IN1`, `IN2` and so on, for `MUX` from `IN0`.

### 9.6 Numbers

- **R-9.6.1** These take and give REAL or LREAL. An integer argument becomes one of them as in R-6.4.9.

| Function | Result |
|---|---|
| `SQRT(IN)` | square root; NaN below 0 |
| `LN(IN)`, `LOG(IN)` | natural logarithm and base 10; minus infinity for 0, NaN below 0 |
| `EXP(IN)` | e to the power `IN` |
| `SIN(IN)`, `COS(IN)`, `TAN(IN)` | `IN` in radians |
| `ASIN(IN)`, `ACOS(IN)` | radians; NaN outside -1 to 1 |
| `ATAN(IN)` | radians, between -pi/2 and pi/2 |
| `ATAN2(Y, X)` | angle of the point (X, Y) in radians, between -pi and pi |

- **R-9.6.2** The results are the same on every PC. `SQRT` is rounded exactly. The others differ from the exact result by at most 2 units in the last place of their type.
- **R-9.6.3** `EXPT(IN1, IN2)` is `IN1 ** IN2`. `x ** 0.0` is 1.0 for every `x`. A negative base with a whole exponent gives the right sign, and otherwise NaN: `(-2.0) ** 3.0` is -8.0. Infinity isn't a whole exponent: with `inf : LREAL` holding infinity, `(-2.0) ** inf` and `(-1.0) ** inf` are NaN.
- **R-9.6.4** `ABS(IN)` works on all numbers and keeps their type. The lowest signed integer stays itself: `ABS(INT#-32768)` is -32768.
- **R-9.6.5** `TRUNC(IN)` takes a REAL or LREAL, drops the fraction and gives a DINT: 2.7 gives 2, -2.7 gives -2. Outside DINT and for NaN, R-5.3.5 applies.

### 9.7 Shifting

`SHL`, `SHR`, `ROL` and `ROR` have the parameters `(IN, N : DINT)`. `IN` is a bit string, and the result has its type. Integers are refused (E0401).

- **R-9.7.1** `SHL` shifts to the left and `SHR` to the right by `N` bits. Zeros come in. From `N` equal to the number of bits, the result is 0.
- **R-9.7.2** `ROL` and `ROR` rotate. `N` may be larger than the number of bits: `ROL(b, 9)` is `ROL(b, 1)` for a BYTE.
- **R-9.7.3** A negative `N` counts as 0.

For `b : BYTE := 16#81;`: `SHL(b, 1)` is 16#02, `SHR(b, 1)` is 16#40, `ROL(b, 1)` is 16#03, `ROR(b, 1)` is 16#C0.

### 9.8 Strings

Positions count from 1. `L`, `P` and the result of `LEN` count characters.

| Function | Result |
|---|---|
| `LEN(IN) : INT` | current length |
| `LEFT(IN, L : DINT)` | the first `L` characters |
| `RIGHT(IN, L : DINT)` | the last `L` characters |
| `MID(IN, L : DINT, P : DINT)` | `L` characters from position `P` |
| `CONCAT(IN1, IN2, ...)`, 2 to 16 inputs | all inputs one after the other |
| `INSERT(IN1, IN2, P : DINT)` | `IN1` with `IN2` put in after position `P` |
| `DELETE(IN, L : DINT, P : DINT)` | `IN` without `L` characters from position `P` |
| `REPLACE(IN1, IN2, L : DINT, P : DINT)` | `IN1` with `IN2` in place of `L` characters from position `P` |
| `FIND(IN1, IN2) : INT` | position of the first `IN2` in `IN1`, 0 when it isn't there |

- **R-9.8.1** With `s := 'ABCDE'`:

| Call | Result |
|---|---|
| `LEN(s)` | 5 |
| `LEFT(s, 2)`, `RIGHT(s, 2)` | `'AB'`, `'DE'` |
| `MID(s, 2, 3)` | `'CD'` |
| `CONCAT(s, 'X', 'Y')` | `'ABCDEXY'` |
| `INSERT(s, 'X', 2)` | `'ABXCDE'` |
| `DELETE(s, 2, 3)` | `'ABE'` |
| `REPLACE(s, 'X', 2, 3)` | `'ABXE'` |
| `FIND(s, 'CD')` | 3 |

- **R-9.8.2** No string function stops the program. `L` below 0 counts as 0. `L` larger than what is there takes what is there.
- **R-9.8.3** For `MID`, `DELETE` and `REPLACE`, `P` below 1 counts as 1. With `P` after the last character, `MID` gives `''`, `DELETE` gives `IN`, and `REPLACE` puts `IN2` at the end.
- **R-9.8.4** For `INSERT`, `P` below 1 puts `IN2` at the start, and `P` at or above the length puts it at the end.
- **R-9.8.5** `FIND` with an empty `IN2` gives 0.
- **R-9.8.6** A result is a STRING with at most 254 characters. What is longer is cut off at the end. The assignment then cuts to the length of its target.

### 9.9 Scaling

As in TIA. The common type of the arguments must be a number type and becomes REAL or LREAL as in R-6.4.9. That is the type of the result. The calculation is done in that type.

- **R-9.9.1** `NORM_X(MIN, VALUE, MAX)` is `(VALUE - MIN) / (MAX - MIN)`. When `MAX` equals `MIN` the result is 0.0.
- **R-9.9.2** `SCALE_X(MIN, VALUE, MAX)` is `VALUE * (MAX - MIN) + MIN`.
- **R-9.9.3** Neither limits its result: `NORM_X(0, 200, 100)` is 2.0. Use `LIMIT`.

With `raw : INT := 13824;`, `SCALE_X(MIN := 0.0, VALUE := NORM_X(MIN := 0, VALUE := raw, MAX := 27648), MAX := 80.0)` is 40.0. `SCALE_X` gives a real here, also for whole limits; add `REAL_TO_INT` for an analog output.

There is no PID block. A PID is a block written in ST, with `TIME()` for the time between two calls.

### 9.10 Alarms

An `ALARM` tells people that something is wrong. It stops nothing by itself: what must stop the machine is a statement in the program.

| | Name | Type | |
|---|---|---|---|
| in | `Signal` | BOOL | something is wrong |
| in | `Delay` | TIME | how long it must be wrong before the alarm comes |
| in | `Ack` | BOOL | a rising edge acknowledges, such as a reset button |
| out | `Active` | BOOL | it is wrong now, and has been for `Delay` |
| out | `Waiting` | BOOL | it came, and nobody has acknowledged it yet |

```iecst
FUNCTION_BLOCK Valve
VAR_INPUT
    Open, IsOpen, Reset : BOOL;
END_VAR
VAR
    Timeout : ALARM := (Text := 'The valve did not open in time');
    Slow : ALARM := (Text := 'The valve is slow', Class := AlarmClass#Warning);
END_VAR
    Timeout(Signal := Open AND NOT IsOpen, Delay := T#2s, Ack := Reset);
    Slow(Signal := Open AND NOT IsOpen, Delay := T#1s);
END_FUNCTION_BLOCK
```

- **R-9.10.1** An `ALARM` is an instance like every other block (8.4): inputs that are left out keep their value, and without a call nothing changes. An `ALARM` that is never called can never come, and gives the warning W0102.
- **R-9.10.2** Each instance is an alarm of its own, and its name is its path (3.6). With `Valves : ARRAY[1..50] OF Valve;` in the PROGRAM `Main`, `Main.Valves[1].Timeout` to `Main.Valves[50].Timeout` are 50 alarms with the same text.
- **R-9.10.3** Three **properties** stand in the declaration, next to the start values of the inputs. They are constant expressions (R-3.2.2):

| Name | Type | Without it |
|---|---|---|
| `Text` | STRING of 1 to 254 characters, not only blanks, and without control characters such as `$N` (E0313) | refused (E0313) |
| `Class` | `AlarmClass` | `AlarmClass#Error` |
| `NeedsAck` | BOOL | TRUE when `Class` is `Error`, FALSE otherwise |

- **R-9.10.4** A property belongs to the declaration. It is no variable and has no path. It can't be read, written or given in a call. An `ALARM` can't have a start value in `TYPE`, also not for its inputs, because each variable needs its own (E0313). After an online change the new properties count at once, while `Active`, `Waiting` and the delay go on (R-14.2.4). An alarm that is waiting stays so until somebody acknowledges it, also when `NeedsAck` is FALSE now.
- **R-9.10.5** `ARRAY OF ALARM` is refused (E0305), because all of them would have the same text. Put the `ALARM` in a FUNCTION_BLOCK, and make an array of that. `a, b : ALARM := (Text := 'x');` is allowed, and gives two alarms with the same text. As `VAR_IN_OUT` an `ALARM` is refused too (E0305), because the block would not know the properties. A block with an `ALARM` inside can be passed.
- **R-9.10.6** A call does this, in this order:
  1. A rising edge of `Ack` makes `Waiting` FALSE. Before the first call `Ack` counts as FALSE.
  2. `Active` becomes what `Q` of a `TON` would be, with `Signal` as `IN` and `Delay` as `PT` (9.2). So the alarm goes as soon as `Signal` is FALSE, and also when `Delay` gets longer than the time so far.
  3. When `Active` was FALSE before the call and is TRUE now, and `NeedsAck` is TRUE, `Waiting` becomes TRUE.

Two calls in one scan work one after the other, as with each block. `Active` can then become TRUE and FALSE again in the same scan. The PLC looks at the alarms after the scan, so only `Waiting` tells that such an alarm came.

A button that is held down acknowledges nothing that comes later, and an edge in the scan in which the alarm comes doesn't either. With `Delay := T#20ms`, 10 ms scans and `NeedsAck` TRUE:

| Scan | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 |
|---|---|---|---|---|---|---|---|---|---|---|
| `Signal` | TRUE | TRUE | TRUE | FALSE | FALSE | TRUE | TRUE | TRUE | TRUE | TRUE |
| `Ack` | FALSE | FALSE | FALSE | FALSE | TRUE | TRUE | TRUE | TRUE | FALSE | TRUE |
| `Active` | FALSE | FALSE | TRUE | FALSE | FALSE | FALSE | FALSE | TRUE | TRUE | TRUE |
| `Waiting` | FALSE | FALSE | TRUE | TRUE | FALSE | FALSE | FALSE | TRUE | TRUE | FALSE |

- **R-9.10.7** `AlarmClass` is an enumeration that each project has: `(Error, Warning, Info)`. It can do what every enumeration can (4.3).

Not there yet: values in the text, and a text of its own for one instance of a block.

For a number that wavers around a limit, write the hysteresis in the condition: `Hot(Signal := Temp > 80.0 OR Hot.Active AND Temp > 78.0);`.

## 10. Addresses

### 10.1 Form

- **R-10.1.1** `%` is followed by `I` (input) or `Q` (output), a size and a byte number: `%IB0`, `%QW64`. `X` or no size means one bit, with a point and the bit number 0 to 7: `%IX0.3`, `%I0.3`. Numbers have no leading zeros. Another form is refused (E0103), also `%IW64.3`.
- **R-10.1.2** The number counts bytes, for every size: `%IW2` is bytes 2 and 3, `%ID2` bytes 2 to 5. Odd numbers are allowed.
- **R-10.1.3** `%M`, the size `L` and addresses with `*` are refused (E0204).

### 10.2 Types

- **R-10.2.1** An address without a name has the first type of its row. With `AT` it can have any type of its row.

| Size | Bytes | Types |
|---|---|---|
| `X` or none | one bit | `BOOL` |
| `B` | 1 | `BYTE`, `SINT`, `USINT` |
| `W` | 2 | `WORD`, `INT`, `UINT` |
| `D` | 4 | `DWORD`, `DINT`, `UDINT`, `REAL` |

So `%IW64 * 2` is refused (E0401). Write `WORD_TO_INT(%IW64)`, or better, give it a name: `Raw AT %IW64 : INT;`.

- **R-10.2.2** The lowest byte number holds the lowest bits, as in TwinCAT and on EtherCAT. TIA has it the other way round. When `%QB0` is 16#34 and `%QB1` is 16#12, `%QW0` is 16#1234.
- **R-10.2.3** Bit `n` of `%QWb` is `%QX(b + n / 8).(n MOD 8)`: bit 0 of `%QW0` is `%QX0.0`, and bit 8 is `%QX1.0`.

### 10.3 Reading and writing

- **R-10.3.1** Inputs are read once before the scan and don't change during it. A forced input has its forced value.
- **R-10.3.2** Outputs can be read. They give what the program wrote last, also in an earlier scan, and not a forced value.
- **R-10.3.3** Outputs are FALSE and 0 before the first scan. When the PLC leaves RUN they go to FALSE and 0, and that is what the program reads after the next start.
- **R-10.3.4** Overlapping addresses are the same memory: after `%QB0 := 16#01;`, `%QX0.0` is TRUE.
- **R-10.3.5** Writing one bit doesn't change the other bits of its byte.

### 10.4 Which addresses exist

This table is **provisional**. In phase 4 the project sets the addresses, and the map below goes away.

| Address | Content |
|---|---|
| `%IB0` to `%IB7` | digital inputs, 64 bits |
| `%IW64`, `%IW66` to `%IW78` | analog inputs 0 to 7, each an INT |
| `%ID80`, `%ID84`, `%ID88`, `%ID92` | positions of encoders 0 to 3, each a DINT |
| `%QB0` to `%QB7` | digital outputs, 64 bits |
| `%QW64`, `%QW66` to `%QW78` | analog outputs 0 to 7, each an INT |

- **R-10.4.1** The bytes 0 to 7 and 64 to 95 of `%I`, and 0 to 7 and 64 to 79 of `%Q`, exist. An address with a byte outside these is refused (E0104), for example `%IX8.0`, `%IW7`, `%ID6` and `%QB80`. `%IW65` is allowed and holds parts of two channels.
- **R-10.4.2** Analog input `n` is at byte `64 + 2 * n`, encoder `n` at byte `80 + 4 * n`, analog output `n` at byte `64 + 2 * n`.
- **R-10.4.3** An analog input value outside INT, which only the simulator or a force can give, is limited to -32768 or 32767. The value of an analog output is always read as INT: `%QW64 := 16#FFFF;` gives -1.
- **R-10.4.4** An address that exists but has no terminal behind it reads 0, and what is written to it goes nowhere. It isn't an error yet; `plcctl check` will report it in phase 4.

| Until phase 3 | Now |
|---|---|
| `%IW2`, analog channel 2 | `Raw AT %IW68 : INT;` |
| `%QW0` | `Valve AT %QW64 : INT;` |
| `%ENC0` | `Position AT %ID80 : DINT;` |

Give these a name with a type with a sign. `%ID80` alone is a DWORD, so `%ID80 >= 10000` compiles, but it is also TRUE for a negative position.

## 11. Errors while the program runs

- **R-11.1.1** An error stops the program at that place. The PLC goes to FAULT in the same scan. The outputs go off, except those with a value in `[safe_outputs]` of `machine.toml`. Variables keep what was written before the error.
- **R-11.1.2** The message has the code, what was wrong, the file, the line and the POU, and for a block the path of the instance:

```text
F0001: index 11 is outside 1..10, at src/main.st:14 in Main
F0002: division by zero, at src/mixer.st:31 in Mixer (Main.mixers[2])
```

  In a statement of more than one line, it is the line of the operator or index that failed. For F0003 it is the line of the `FOR`.

- **R-11.1.3** After a reset and a start, the next scan begins at the first statement of the PROGRAM, with all variables as they were.

These are the only errors. String functions, conversions, REAL arithmetic and integer overflow never stop the program.

| Rule | Code | Error |
|---|---|---|
| **R-11.2.1** | F0001 | an array index outside its bounds |
| **R-11.2.2** | F0002 | an integer or TIME divided by an integer 0, or `MOD` 0 |
| **R-11.2.3** | F0003 | a FOR with a step of 0 |
| **R-11.2.4** | F0004 | the scan needed more steps than the limit (R-12.2.2) |
| | F0008 | a run of a task took ten times its time, and at least 100 ms (R-16.2.6) |

F0005 is an internal error: the PLC found something that its own checks should have made impossible. It is a bug in rust-plc. The program stops in the same way.

## 12. Limits

### 12.1 Fixed limits

| Rule | What | Limit | Error |
|---|---|---|---|
| **R-12.1.1** | statements, brackets, one-operand operators, calls and indexes inside each other, counted together | 64 levels | E0203 |
| **R-12.1.2** | structures, arrays and other names for types inside each other, and constants that need other constants, counted together where they need each other; and also blocks inside blocks, with the structures and arrays in them, where other names for a type don't count | 32 levels | E0203 |
| **R-12.1.3** | values that one expression holds at the same time; the place of an element while its index is calculated counts as one | 64 | E0602 |
| **R-12.1.4** | POUs that call each other, with the PROGRAM as the first; reported once | 32 levels | E0604 |
| **R-12.1.5** | instructions of the compiled program | 1,000,000 | E0601 |
| **R-12.1.6** | one source file | 1 MiB | E0605 |
| **R-12.1.7** | all source files together | 1,000 files, 16 MiB | E0605 |

- **R-12.1.8** A POU that the PROGRAM doesn't call, directly or through others, isn't in the compiled program. It has to be right, but it doesn't count for R-12.1.3, R-12.1.5 and R-12.2.1. Only a single variable that is larger than the highest limit of R-12.2.1 is refused everywhere (E0603).
- **R-12.1.9** The variables that have a path (R-3.6.4) can have 65,536 types, and 250,000 names together: of types, variables, members and values of enumerations. More is refused (E0601).
- **R-12.1.10** A compiled program has at most 65,536 of each of these (E0601): POUs, CASE statements, `VAR_IN_OUT`, and kinds of index, where two indexes are of the same kind when their bounds and the size of what they choose are the same. A place with an index that the compiler has to remember, such as in `a[i](...)`, counts as a `VAR_IN_OUT`.
- **R-12.1.11** A program has at most 5,000 alarms (R-9.10.2), with those in all elements of arrays. More is refused (E0601).
- **R-12.1.12** The instances of blocks whose methods have more than one version or that implement an interface stand in at most 262,144 rows (E0601). An array is one row when each element has one of them. An array of a block with two of them has two rows for each element. With so many rows more than three blocks deep, the limit can come earlier.

Other fixed limits are in their own rules: names (R-1.3.3), strings (R-1.6.4, R-4.2.1), dimensions (R-4.5.2), number of inputs (R-9.5.9).

### 12.2 Limits of the project

`machine.toml` can change these. A value outside the range is an error in the project (E0001).

```toml
[limits]
memory_kib = 1024
steps_per_scan = 1000000
```

| Rule | What | Default | Range | Error |
|---|---|---|---|---|
| **R-12.2.1** | memory of the program: variables, constants and temporary variables | 1,024 KiB | 64 to 16,384 | E0603 |
| **R-12.2.2** | steps in one scan | 1,000,000 | 1,000 to 100,000,000 | F0004 |

A step is about one operation. An assignment such as `a := b + c;` takes 4. Copying and strings take more steps when they are longer. The number for a program can change with a new version of the compiler.

## 13. Compile errors and warnings

Codes never change their meaning. A retired code isn't used again.

| Code | Meaning |
|---|---|
| E0001, E0002 | an error in a project file, or in a scenario file; see `docs/design/phase-1.md` |
| E0101 | a character that isn't allowed |
| E0102 | a number that is malformed, too large, or doesn't fit its type name |
| E0103 | an address that is malformed |
| E0104 | an address that doesn't exist |
| E0105 | a string that isn't closed, is too long, or has a wrong character or escape |
| E0106 | a time that is malformed or doesn't fit |
| E0107 | the file isn't UTF-8 |
| E0108 | the SCL form `#name` or `"name"` |
| E0201 | something is missing or in the wrong place |
| E0202 | a part, statement or comment that isn't closed |
| E0203 | nested too deep |
| E0204 | a part of the standard, SCL or TwinCAT that isn't supported |
| E0205 | `**` needs brackets here |
| E0206 | `EXIT` or `CONTINUE` outside a loop |
| E0301 | a name that isn't declared |
| E0302 | a name that is declared twice |
| E0303 | a name that is a word of the language |
| E0304 | retired (too many variables) |
| E0305 | an unknown type, or a type that isn't allowed here |
| E0306 | a name that is too long |
| E0307 | no PROGRAM, or more than one |
| E0308 | a type or constant that needs itself |
| E0309 | a section, CONSTANT, RETAIN or start value that isn't allowed here |
| E0310 | `VAR_EXTERNAL` doesn't match a global variable |
| E0311 | `AT` isn't allowed here, or the type doesn't fit the address |
| E0312 | a POU that calls itself |
| E0313 | a property or start value of an `ALARM` that is missing, or in the wrong place |
| E0314 | an output or an instance that two tasks use |
| E0315 | `OVERRIDE`, `FINAL` or `ABSTRACT` is missing, or doesn't fit |
| E0316 | a method or property that a block must have is missing, or has other parameters |
| E0317 | a variable that can't have a reference |
| E0401 | a value of the wrong type |
| E0402 | something that can't be written |
| E0403 | a constant is needed here |
| E0404 | a constant, index or bit number outside its range |
| E0405 | wrong array bounds, number of dimensions or string length |
| E0406 | a start value that doesn't match its array or structure |
| E0407 | a FOR variable is changed in its loop |
| E0408 | a step of 0 |
| E0409 | a CASE label that occurs twice, or an empty range |
| E0410 | division by a constant 0 |
| E0411 | the wrong number of indexes, or an index on something that isn't an array |
| E0412 | a member that doesn't exist or can't be used from here |
| E0413 | a variable that can't be a FOR variable |
| E0501 | an unknown function or block, or something that can't be called |
| E0502, E0503, E0504 | retired (block numbers and constant block parameters) |
| E0505 | an unknown parameter, or `:=` and `=>` mixed up |
| E0506 | a parameter is missing |
| E0507 | a parameter is given twice, or there are too many |
| E0508 | parameters with and without names mixed, or names are needed |
| E0509 | this can't be passed to a `VAR_IN_OUT` |
| E0601 | the program is too large |
| E0602 | the expression is too complex |
| E0603 | the program needs too much memory |
| E0604 | calls are nested too deep |
| E0605 | too much source text |
| E0901 | a bug in the compiler |
| W0001, W0002 | see `docs/design/phase-1.md` |
| W0101 | a local name hides a global variable |
| W0102 | an instance that is never called |
| W0103 | a start value that is too long for its STRING |
| W0104 | the body of the block behind `EXTENDS` is never run |
| W0105 | a name in a method hides one of the block |
| W0106 | a variable that two tasks write |
| W0107 | parts of a variable are read one after the other, while a faster task can replace it |

- **R-13.1.1** Each error has a code, a file, a line, a column and a text. A warning doesn't stop the build.
- **R-13.1.2** One mistake gives one error. What needs something that is wrong gives no error because of that: after `N : INT := 40000;` (E0404), nothing is said about `ARRAY[1..N]` or about what uses such an array.

## 14. Online change

An online change puts a new program in the place of the running one, between two scans. The rules also decide which retained values are used after a restart (R-3.5.3).

### 14.1 The same variable

- **R-14.1.1** A variable of the old and one of the new program are the same when their paths are equal, ignoring case, and their types are equal, on every level of the path:
  - elementary types: the same type, after replacing other names (R-4.6.1)
  - STRING: the same maximum length
  - structures and blocks: the same name of the type. The members are then compared one by one. A structure and a block are never the same, also with the same name.
  - arrays: the same number of dimensions, and elements of the same type. The elements are then compared one by one, by index.
  - enumerations: the same name of the type, and every value of the old one still exists with the same number
- **R-14.1.2** The order of declarations, the file, the section and RETAIN don't matter. Moving a variable from the PROGRAM to `VAR_GLOBAL` changes its path.
- **R-14.1.3** A variable with `AT` has no value of its own. It shows its address, before and after the change, also when the address in its declaration is another one. For outputs R-14.2.6 applies.

### 14.2 What happens

- **R-14.2.1** The same variable keeps its value of the last scan. A new start value isn't used.
- **R-14.2.2** A new variable, and one whose type has changed, gets its start value. The value of a variable that is gone is lost. A new name is a new variable.
- **R-14.2.3** New members of a structure or block, and new elements of an array, get their start value. The others keep theirs: when `ARRAY[1..5]` becomes `ARRAY[0..7]`, the elements 1 to 5 stay.
- **R-14.2.4** Instances keep everything, also their hidden state. A running timer goes on as if there was no change, and an edge isn't seen twice or missed.
- **R-14.2.5** Constants always have the value of the new program.
- **R-14.2.6** Outputs keep their value until the new program writes them. A bit of an output that no statement of the new program writes goes to FALSE. Otherwise it would stay on with nothing to turn it off. Passing it to a `VAR_IN_OUT` counts as writing. A statement counts also when it doesn't run now, such as in an IF, but not when it can never run, because no way leads to it: with `RETURN; %QB0 := 1;` as the whole PROGRAM, `%QB0` goes to 0.
- **R-14.2.7** No scan is left out, and the new program starts at its first statement.
- **R-14.2.8** Before the change, the tools can show which variables are kept, new, lost, or have another type.
- **R-14.2.9** An online change is also allowed in STOP and FAULT, with the same rules. The state doesn't change.

| Old | New | Result |
|---|---|---|
| `n : INT := 1;`, now 7 | `n : INT := 5;` | 7 |
| `n : INT;`, now 7 | `n : DINT;` | 0 |
| `t : TON;`, `ET` is 300 ms | a variable is added above `t` | `ET` goes on from 300 ms |
| `s : STRING[20];` | `s : STRING[40];` | `''` |

## 15. What is different

### 15.1 Not supported in version 1

The keywords of these give E0204 (R-1.3.7).

| Planned later | Not planned |
|---|---|
| tasks and more than one PROGRAM | `GOTO` and labels |
| methods, properties, interfaces, inheritance | `EN` and `ENO` |
| pointers and references | instruction list |
| `DATE`, `TIME_OF_DAY`, `DATE_AND_TIME`, `WSTRING`, `LTIME` | `%M` and other memory addresses; use variables |
| subranges, `UNION`, `ARRAY[*]`, enumerations with another base type | pragmas `{...}` |
| namespaces and libraries | |
| ladder and function block diagrams | |
| import of SCL and TwinCAT files | |

- **R-15.1.1** A pragma `{...}` and the sign `^` are refused (E0204).

### 15.2 Moving code from TIA and TwinCAT

| Subject | Here | TIA Portal SCL | TwinCAT 3 |
|---|---|---|---|
| Names | `name` | `#name`, `"name"` | `name` |
| Timers | `t : TON;` and `t(IN := a, PT := b);` | `t.TON(IN := a, PT := b);` for an instance in a block | as here |
| `TIME` | 64 bits, ns | 32 bits, ms | 32 bits, ms |
| `STRING` without length | 80 | 254 | 80 |
| Byte order in `%IW0` | `%IB0` is the low byte | `%IB0` is the high byte | as here |
| `%IW2` | bytes 2 and 3 | same | same |
| `%M`, data blocks | not there; use global variables | yes | `%M` yes |
| WORD to INT | `WORD_TO_INT(w)` | automatic when the IEC check is off | automatic, with a warning |
| Real to integer, halfway | to even | to even | up |
| Real to integer, outside the range | nearest limit, NaN gives 0 | reported in ENO | not defined |
| Integer division by zero | FAULT | reported in ENO, the program goes on | the program stops |
| Array index outside the bounds | FAULT | programming error, STOP without OB 121 | only checked with `CheckBounds` |
| `a AND b` with BOOL | `b` only when needed | not known to us | both, `AND_THEN` when needed |
| Own inputs | read-only | can be written | can be written |
| FOR variable in the body | read-only | can be written | can be written |
| Inputs of a FUNCTION left out | start value | not allowed | not known to us |
| STOP to RUN | values stay | not retained values get their start value | values stay |
| Enumeration values | `Mode#Auto`, `Mode.Auto` | named value types | `Mode.Auto`, `Auto` |
| Enumeration to number | `Mode_TO_INT(m)` | | automatic |
| `CTU` | INT | several types | WORD |
| Time now | `TIME()`, the same during a scan | `TIME_TCK()`, `RUNTIME()` | `TIME()` |
| `ROUND`, `CEIL`, `FLOOR` | `REAL_TO_DINT`; the others not there | yes | in libraries |
| `NORM_X`, `SCALE_X` | yes, `SCALE_X` gives a real | yes, any number type | not there |
| `s[1]` on a string | not there, use `MID` | first character | second character |
| Alarms | `ALARM` with its text | `Program_Alarm` | the event logger |
| `EN`, `ENO` | not there | yes | not in ST |
| `x += 1` | not there | yes | not there |

# Part 2: what comes next

The rules of chapters 16 to 20 aren't built yet. They are complete, so that everybody can build against them. `docs/rules-pending.txt` lists those without a test. Until a chapter is built, its words give E0204 (R-1.3.7), and the rules of part 1 hold. Where a chapter changes rules of part 1 on that day, a table at its start tells which.

New codes stand in their chapter until then, and move to the tables of chapters 11 and 13.

## 16. Programs and tasks

| Rule of part 1 | Becomes |
|---|---|
| R-2.3.1 one PROGRAM | R-16.1.1 |
| R-2.3.2 once per scan | R-16.2.1 |
| R-3.6.1 path of a variable of the PROGRAM | each PROGRAM has paths with its own name |
| R-9.1.1 program time | also R-16.5.1 |
| R-11.1.3 after a reset | all tasks start at their first statement (R-16.6.2) |
| R-12.1.4, R-12.1.8 calls, and what is in the program | count for each PROGRAM |
| R-14.2.7 no scan is left out | also R-16.7.1 |

### 16.1 More than one PROGRAM

- **R-16.1.1** A project has 1 to 64 PROGRAMs. With one, nothing else is needed: it runs in every scan. It may also stand in a task. With more, `machine.toml` puts each one in a task (R-16.1.3); without tasks this is refused (E0307).
- **R-16.1.2** Each PROGRAM has its own variables, with paths such as `Main.Count` and `Vision.Count`. All of them see the global variables.
- **R-16.1.3** Tasks stand in `machine.toml`:

```toml
[[tasks]]
name = "fast"
every_ms = 1
programs = ["Main"]

[[tasks]]
name = "slow"
every_ms = 100
programs = ["Vision", "Recipes"]
```

- **R-16.1.4** `every_ms` is a multiple of the scan time of the project, and may have decimals: `0.5` with a scan time of 250 us. It is at most 3,600,000. There are at most 16 tasks, each with a name (R-1.3.1) of its own. Every PROGRAM stands in exactly one task. Anything else is an error in `machine.toml`, with its line (E0001).
- **R-16.1.5** Every POU can read a variable of a PROGRAM with the name of that in front: `IF Vision.PartOk THEN`. Only the PROGRAM itself can write it (E0402), call its instances (E0412) or pass it as `VAR_IN_OUT` (E0509). What more than one writes stands in `VAR_GLOBAL`, or the PROGRAM gives out a reference to it (19.5). A local variable with the name of a PROGRAM hides it (R-3.1.8). TwinCAT allows all of it from everywhere.

### 16.2 When a task runs

- **R-16.2.1** A **run** of a task is one pass through its programs, in the order of `machine.toml`. A task starts a run in the first scan after a START, and then every `every_ms`, counted from that scan. The time is a number of scans. So when scans come late, a task starts later too, while its timers use the real time (R-9.1.2).
- **R-16.2.2** In each scan, tasks with a shorter `every_ms` go first, and with the same one the order of `machine.toml` counts.
- **R-16.2.3** A task whose `every_ms` is the scan time always finishes its run in the same scan. All of these together have the limit `steps_per_scan` (F0004).
- **R-16.2.4** The other tasks share a number of steps in each scan, the **slice**. When it is used up, the task that runs is put aside, and goes on in the next scan where it was. So a long run spreads over many scans, and no scan gets longer than its fast tasks and one slice, with the statement that is running then. The slice is `steps_per_slice` in `[limits]`: 1,000 to 100,000,000. Without it, it is 100 steps for each microsecond of the scan time, about a fifth of the scan.
- **R-16.2.5** When a task should start and its last run isn't finished, this start is left out. The PLC counts it and gives a warning. The next start is at the next multiple of `every_ms`. While an online change waits (R-16.7.1), no start counts as left out.
- **R-16.2.6** A run that is still open ten times `every_ms` after its start stops the program (F0008), but never before 100 ms. An endless loop in a slow task ends in this way.
- **R-16.2.7** The watchdog and the overrun limit of the PLC look at whole scans, and not at tasks: the tasks of R-16.2.3 and one slice together. When that takes longer than the scan time, it is an overrun, as with one PROGRAM. Then make the slice smaller or the scan time longer. A slow task that takes many scans is no overrun.

With a scan of 1 ms, `fast` every 1 ms and `slow` every 4 ms, where `slow` needs two and a half slices:

| Scan | 1 | 2 | 3 | 4 | 5 | 6 |
|---|---|---|---|---|---|---|
| first | `fast` | `fast` | `fast` | `fast` | `fast` | `fast` |
| then | `slow` starts | `slow` goes on | `slow` ends | | `slow` starts | `slow` goes on |

Steps are counted, and no clock is read. So the same inputs always give the same order, also in the tests of a project.

### 16.3 What tasks see of each other

- **R-16.3.1** A task is put aside only just before a statement begins, or a new pass of a loop. What stands between two of these places is never cut in two. That holds for a whole assignment, also of a structure or an array, for a condition behind IF, ELSIF, WHILE and UNTIL, and for the first line of a FOR or CASE.

| Statement in the slow task | Can the fast task run in the middle? |
|---|---|
| `Count := Count + 1;` | no |
| `Recipe := NewRecipe;` with 10,000 bytes | no |
| `IF Level > 10 AND Level < 20 THEN` | no |
| `a := Speed; b := Speed;` | yes, between the two, so `a` and `b` can differ |
| `x := x + F();` | only inside `F`, before each statement in there. `x` was read before that |

- **R-16.3.2** So data that belongs together stands in one structure, and goes from one task to the other with one assignment. No lock is needed, and there is none. Edition 4 of the standard and TwinCAT have them; then a fast task can wait for a slow one.
- **R-16.3.3** A variable that two tasks write gives the warning W0106. A statement in a FUNCTION counts for every task that calls it. For this rule a global variable counts as a whole, with all its members and elements. What is written through a reference or a `VAR_IN_OUT` of a block isn't seen.
- **R-16.3.4** An instance that two tasks use by its name is refused (E0314): the fast call would find it half way. To use it is to call its body or a method, or to pass it as `VAR_IN_OUT`. A call through a reference or an interface isn't seen here. Its statements then mix as in R-16.3.1.
- **R-16.3.5** Writes from outside, such as from the API or a screen, come between two scans. So a task that is put aside can find them between two of its statements.
- **R-16.3.6** When one task writes a variable as a whole, its parts belong together. A task that can be put aside, and that reads parts of it at more than one place, can get them from two different moments. That gives the warning W0107, when the task that writes goes before the one that reads (R-16.2.2). A place is a statement or a condition; one in a loop counts as two, and of the branches of an IF or CASE only the one with the most counts. Reading the whole variable is no such place, so a copy first is the answer:

```iecst
FOR i := 1 TO 200 DO Sum := Sum + LastStroke.Force[i]; END_FOR;                    // W0107
Mine := LastStroke; FOR i := 1 TO 200 DO Sum := Sum + Mine.Force[i]; END_FOR;      // right
```

### 16.4 Inputs and outputs

- **R-16.4.1** A run sees all inputs as they were when it started, however long it takes.
- **R-16.4.2** What a run writes to outputs goes to the terminals when the run ends, all of it together. Until then the terminals and the other tasks have the values of before. After a START all outputs are off, so those of a slow task stay off until its first run ends.
- **R-16.4.3** A run that reads an output of another task gets the value that it had when the run started.
- **R-16.4.4** A bit of an output that statements of two tasks write is refused (E0314). Every statement counts that the task can reach, and for a call through an interface or a reference the methods of all blocks that fit. TwinCAT and TIA let the last one win.

### 16.5 Time, alarms and copies

- **R-16.5.1** `TIME()`, timers and `ALARM` use the program time of the scan in which the run started. It is the same during the whole run.
- **R-16.5.2** The PLC looks at the alarms after each scan, also when a task is put aside.
- **R-16.5.3** What readers get and what is saved is a copy at the end of a scan. A task that is put aside is seen as it is then, between two statements.

### 16.6 Errors and states

- **R-16.6.1** An error in any task stops all of them, and the PLC goes to FAULT (R-11.1.1).
- **R-16.6.2** A run that isn't finished at a STOP, at an error or when the bus stops is dropped. Its outputs aren't sent. At the next start every task begins at the first statement of its first program, in the same scan.

### 16.7 Online change

- **R-16.7.1** An online change happens between two scans when no run is open. While one waits, open runs go on to their end, and the tasks stop starting new ones from the slowest to the fastest: a task starts no new run as soon as no slower task has an open one. For the same `every_ms` the later one in `machine.toml` counts as slower. Tasks of R-16.2.3 go on in every scan. So a task of 10 ms doesn't stand still while one of 10 s finishes. The change waits at most for one run of each task, and R-16.2.6 limits those.
- **R-16.7.2** After the change each task starts at its next multiple of `every_ms`, counted from the first scan after the last START. Starts that were left out while the change waited aren't made up for.
- **R-16.7.3** Tasks can be added, removed and changed by an online change. A PROGRAM may move to another task. Its variables stay, because the path is the same. Of `machine.toml` only `[[tasks]]` goes with the program, and the scan time has to be that of the PLC. At its next start the PLC compares the program with the `machine.toml` in its folder, and refuses it when `[[tasks]]` is another one there.

| New code | Meaning |
|---|---|
| E0314 | an output or an instance that two tasks use |
| E0315 | `OVERRIDE`, `FINAL` or `ABSTRACT` is missing, or doesn't fit |
| E0316 | a method or property that a block must have is missing, or has other parameters |
| E0317 | a variable that can't have a reference |
| W0106 | a variable that two tasks write |
| W0107 | parts of a variable are read one after the other, while a faster task can replace it |
| F0008 | a run of a task took ten times its time, and at least 100 ms |

| Subject | Here | TIA Portal | TwinCAT 3 |
|---|---|---|---|
| Where a task stands | `machine.toml` | cyclic interrupt OB | task configuration |
| A fast task interrupts a slow one | before a statement | between two instructions | anywhere |
| Data for two tasks | one assignment of a structure | copy in and out, or disable alarms | `FB_IecCriticalSection`, `TestAndSet`, buffers |
| Inputs and outputs of a task | as in 16.4 | process image partition | image of the task |
| A task that isn't ready in time | start left out, counted | OB 80, or STOP | exceed counter |

## 17. Methods, properties and inheritance

| Rule of part 1 | Becomes |
|---|---|
| R-2.4.7 a POU doesn't call itself | R-17.6.1 |
| R-3.1.1 sections | also R-17.1.3 |
| R-8.1.1 a name before `(` | an instance, then a method of the block, then a function |
| R-8.2.3 exactly the same type | for a block also one that extends it (R-17.3.8) |
| R-8.4.4 `VAR` from outside | methods and properties can be reached (R-17.1.6) |
| R-12.1.4 calls that go deep | also R-17.6.2 |
| R-12.1.8 what is in the program | also R-17.5.3 |

### 17.1 Methods

```iecst
FUNCTION_BLOCK Motor
VAR_OUTPUT
    Running : BOOL;
END_VAR
VAR
    Starts : UDINT;
END_VAR

METHOD Start : BOOL                    // TRUE when it could start
VAR_INPUT
    Speed : REAL := 50.0;
END_VAR
    IF Speed <= 0.0 THEN
        RETURN;
    END_IF;
    Running := TRUE;
    Starts := Starts + 1;
    Start := TRUE;
END_METHOD

METHOD PRIVATE Log
    ;
END_METHOD

    // the body of the block, for inst(...)
END_FUNCTION_BLOCK
```

- **R-17.1.1** `METHOD Name : Type ... END_METHOD` stands in a FUNCTION_BLOCK, behind its sections and before its first statement (E0201). A block has any number of methods, and may have methods, a body or both. A PROGRAM and a FUNCTION have no methods (E0204). A method can't be named `FB_init`, `FB_exit` or `FB_reinit` (E0204): TwinCAT calls those by itself, and here nothing would.
- **R-17.1.2** A method has a result or none, as a FUNCTION (R-2.4.2, R-2.4.3). Inside, its name is the variable with the result.
- **R-17.1.3** It can have `VAR_INPUT`, `VAR_OUTPUT`, `VAR_IN_OUT`, `VAR`, `VAR_TEMP`, `VAR CONSTANT` and `VAR_EXTERNAL`. All of them get their start value in each call, except `VAR_IN_OUT`: a method keeps nothing between two calls. What must stay belongs in `VAR` of the block. `RETAIN` is refused (E0309), and `VAR_INST` too (E0204). An instance can't be one of its variables (E0305), as in a FUNCTION (R-3.4.2).
- **R-17.1.4** A method can use the inputs, outputs, `VAR`, constants, methods and properties of its block without a prefix. The inputs can only be read there, as in the body (R-7.2.4). The `VAR_TEMP` and `VAR_IN_OUT` of the block only exist while its body runs, so a method can't use them (E0412).
- **R-17.1.5** Methods, properties and variables of a block share one list of names (E0302). A variable of a method may have the name of a variable of the block, and hides it (W0105). `THIS.Name` reaches the hidden one.
- **R-17.1.6** One word in front of the name tells who can use it. Another use is refused (E0412):

| Word | Who |
|---|---|
| `PUBLIC`, or no word | everybody |
| `PROTECTED` | the block and those that extend it |
| `PRIVATE` | the block alone |
| `INTERNAL` | the namespace of the block (20.1). Without namespaces that is the whole project |

  In the standard no word means `PROTECTED`, in TwinCAT `PUBLIC`. Here it is `PUBLIC`: every program that is right with the rule of the standard is also right with this one, and code from TwinCAT works.
- **R-17.1.7** `inst.Start(Speed := 30.0)` calls it. Inside the block `Start()` and `THIS.Start()` do the same. The rules of 8.1 to 8.3 hold as for a FUNCTION: with or without names, inputs that are left out get their start value, and a result may be dropped. The method doesn't run the body of the block.
- **R-17.1.8** The instance stands in front, with its indexes evaluated once and before the arguments: `m[i].Start()`.
- **R-17.1.9** A call of a method counts for the warning W0102: such an instance is used. An instance or `ALARM` that only a method calls which nobody calls isn't (R-8.4.9).
- **R-17.1.10** `PUBLIC PRIVATE PROTECTED INTERNAL OVERRIDE FINAL ABSTRACT GET SET` have a meaning only at the places of this chapter, and are names everywhere else. `END_GET` and `END_SET` become reserved words (E0303). In front of a name they may stand in any order, each once, and at most one of the first four (E0315).

### 17.2 Properties

A property with `Get` and `Set` is what TwinCAT has. There each part is a window of its own. The text around them, with `END_GET` and `END_SET`, is ours.

```iecst
PROPERTY Speed : REAL
GET
    Speed := Raw / 10.0;
END_GET
SET
    Raw := LIMIT(0.0, Speed, 100.0) * 10.0;
END_SET
END_PROPERTY
```

- **R-17.2.1** A property looks like a variable from outside, and runs code. `x := inst.Speed;` runs `GET`, and `inst.Speed := 5.0;` runs `SET`. The order is that of an assignment to a variable (R-6.9.3). It stands where a method can.
- **R-17.2.2** In both parts the name of the property is a variable of its type. `GET` gives what is in it at the end, and it starts with the start value of the type. In `SET` it is the new value, and can only be read (E0402).
- **R-17.2.3** `GET` or `SET` may be missing, but not both (E0201). Then the property can only be written, or only be read (E0412, E0402).
- **R-17.2.4** Each part can have `VAR`, `VAR_TEMP` and `VAR CONSTANT` before its first statement. The words of R-17.1.6 stand behind `PROPERTY`, and may stand behind `GET` or `SET` to allow less for that part: `SET PRIVATE`.
- **R-17.2.5** The type can be every type except a block. A member, an element or a bit can't be reached directly, as with the result of a function: `inst.Limits.Max` is refused (E0201). Assign it to a variable first.
- **R-17.2.6** A property is no variable. It can't be passed as `VAR_IN_OUT` (E0509), take an output with `=>` (E0402), or have a reference (E0317). It has no path, so tools don't show it.

### 17.3 Inheritance

```iecst
FUNCTION_BLOCK Belt EXTENDS Motor
VAR
    Length : REAL := 2.0;
END_VAR

METHOD OVERRIDE Start : BOOL
VAR_INPUT
    Speed : REAL := 50.0;
END_VAR
    Start := SUPER.Start(Speed := Speed * 0.5);
END_METHOD

    SUPER();          // runs the body of Motor
END_FUNCTION_BLOCK
```

- **R-17.3.1** `FUNCTION_BLOCK B EXTENDS A` gives `B` all variables, methods and properties of `A`. There is one block behind `EXTENDS`, and it isn't a standard block (E0305). A block can't extend itself, directly or through others (E0308), and the row has at most 16 blocks (E0203).
- **R-17.3.2** `B` can use the inputs, outputs, `VAR` and constants of `A`, but not its `VAR_TEMP` (E0412). The inputs, outputs and `VAR_IN_OUT` of `A` are also those of `B`: a call of the body of `B` gives them all. The timers, alarms and other instances in `A` are in each instance of `B`.
- **R-17.3.3** A variable of `B` can't have a name that `A` has, and a method or property of `B` not that of a variable of `A` (E0302). A method or property of the same name is another version, see below.
- **R-17.3.4** The body of `A` isn't inherited. `SUPER();` runs it, with the inputs and `VAR_IN_OUT` as they are. It takes no arguments (E0507), and stands only in the body of `B`, not in a method or property (E0501). When `A` has statements and no statement of `B` calls `SUPER()`, that gives the warning W0104. TwinCAT is silent about this.
- **R-17.3.5** `METHOD OVERRIDE Start` replaces a method of `A`. Its inputs, outputs, `VAR_IN_OUT` and result must be the same: names, types, order and start values (E0316). The word that tells who can use it is the same too, or left out; another one is refused (E0315). Without `OVERRIDE` it is refused (E0315), and also with `OVERRIDE` when `A` has no such method, or when it is `PRIVATE` there. A method can't replace a property, and a property no method (E0315). A property works in the same way, and a part that isn't there comes from `A`.
- **R-17.3.6** `FINAL` in front of a method or property, or behind `FUNCTION_BLOCK`, forbids to replace or extend it (E0315). It doesn't go together with `ABSTRACT`, and `ABSTRACT` not with `PRIVATE` (E0315). `ABSTRACT` in front of a method or property gives it no statements (E0315), and each block that isn't abstract must have one of its own or from a block in between (E0316).
- **R-17.3.7** A block with an abstract method is written `FUNCTION_BLOCK ABSTRACT Name` (E0315). A variable can't have it as its type (E0305). It can be the type of a `VAR_IN_OUT` or behind `REF_TO`.
- **R-17.3.8** An instance of `B` can stand for a `VAR_IN_OUT` of type `A`, and `REF_TO A` can point to it. Arrays of them don't fit, because their elements have other sizes (E0509, E0401).

### 17.4 THIS and SUPER

- **R-17.4.1** `THIS` is the instance itself, in the body, methods and properties of a block. `THIS.Name` is a variable, method or property of it. `THIS` alone can be assigned to an interface (18.2), stand in `REF(THIS)` (19.1), and be passed as `VAR_IN_OUT`. Outside a block it is refused (E0301).
- **R-17.4.2** `SUPER.Name(...)` and `SUPER.Property` call the version of the block behind `EXTENDS`, and `SUPER()` its body. Without `EXTENDS` it is refused (E0301). `SUPER.Name` of a variable is refused (E0412), because there is only one.
- **R-17.4.3** The forms of TwinCAT, `THIS^.Name`, `SUPER^.Name()` and `SUPER^()`, mean the same.

### 17.5 Which version runs

- **R-17.5.1** The instance decides, and not the type of the name for it. When a method of `A` calls `Start()`, and the instance is a `Belt`, the `Start` of `Belt` runs. The same holds for a `VAR_IN_OUT` and a reference, and for the body: `r^()` runs the body of the block that the instance has. Only `SUPER` always means the block behind `EXTENDS`.

| Call | With `c : Belt` | Version |
|---|---|---|
| `c.Start()` | | `Belt` |
| `m.Start()`, `m` is a `VAR_IN_OUT` of type `Motor` | `m := c` | `Belt` |
| `Start()` in a method `Restart` of `Motor` | `c.Restart()` | `Belt` |
| `SUPER.Start()` in `Belt` | | `Motor` |

- **R-17.5.2** The body can't be called through a `VAR_IN_OUT` or a reference of type `A` when a block of the project that extends `A` adds a `VAR_IN_OUT` (E0501): nobody would give it. The message names that block.
- **R-17.5.3** For R-12.1.8, R-14.2.6 and the checks of chapter 16, a call through a `VAR_IN_OUT`, a reference or an interface counts as a call of every version of a block that fits and has an instance in the program.

### 17.6 Calls that come back

- **R-17.6.1** A POU, method or property that calls itself is refused (E0312), directly or through others, when each call on the way names a FUNCTION, an instance, `THIS` or `SUPER`. For `THIS` this is looked at with the versions that each block has, and the same method counts apart for instances of different blocks. So a device can have another device of its base in it and call its methods, also from a method with the same name: that ends by itself. When a call through a `VAR_IN_OUT`, a reference or an interface is on the way, it is allowed, because that is normally another instance: a device that starts the next one, or a node that asks its branches.
- **R-17.6.2** The compiler follows all calls, with every version that fits (R-17.5.3). When none can come back to itself, it knows how deep they go: at most 32 (R-12.1.4), and nothing can happen when the program runs. When one can come back, at most 128 calls can be open at the same time in a task, with the PROGRAM as the first, and their variables can use `call_memory_kib` of `[limits]`, on top of what each POU needs once: 64 by default, 16 to 1,024. More stops the program (F0007). Each task that can reach such a call gets this memory, and it counts for R-12.2.1. The build prints which call can come back. A row of more than 32 POUs without a call through a `VAR_IN_OUT`, a reference or an interface in it is refused also then (E0604).
- **R-17.6.3** Each open call has its own variables. When a call comes back to an instance that is in the middle of a method, it finds the variables of the block as they are at that moment.

### 17.7 Paths and online change

- **R-17.7.1** The variables of `A` have the path of the instance and their own name: `Main.c.Starts`. Which block declares them doesn't show.
- **R-17.7.2** So for R-14.1.1 the type of the instance is `Belt`, and all variables are compared by name. A variable that moves from `B` to `A` keeps its value.
- **R-17.7.3** An online change can change, add and remove methods, properties and `EXTENDS`. It waits for a run that is in the middle of a method, as for every run (R-16.7.1).

| New code | Meaning |
|---|---|
| E0315 | `OVERRIDE`, `FINAL` or `ABSTRACT` is missing, or doesn't fit |
| E0316 | a method or property that a block must have is missing, or has other parameters |
| E0317 | a variable that can't have a reference |
| W0104 | the body of the block behind `EXTENDS` is never run |
| W0105 | a name in a method hides one of the block |
| F0007 | too many calls are open |

| Subject | Here | TwinCAT 3 |
|---|---|---|
| A method without a word such as `PUBLIC` | everybody | everybody |
| A method that replaces another | needs `OVERRIDE` | `OVERRIDE` may be left out |
| `FB_init`, `FB_exit`, `FB_reinit` | not there; start values, and a method that the program calls | called by the system |
| `VAR_INST` | not there; `VAR` of the block | yes |
| Methods of a PROGRAM, `ACTION` | not there | yes |
| `SUPER^`, `THIS^` | the `^` may be left out | pointers |

TIA Portal SCL has none of this chapter.

## 18. Interfaces

### 18.1 Declaration

```iecst
INTERFACE Device
    METHOD Start : BOOL
    END_METHOD
    METHOD Stop
    END_METHOD
    PROPERTY Ready : BOOL
        GET
        END_GET
    END_PROPERTY
END_INTERFACE

FUNCTION_BLOCK Pump IMPLEMENTS Device
    // METHOD Start, METHOD Stop and PROPERTY Ready
END_FUNCTION_BLOCK
```

- **R-18.1.1** `INTERFACE Name ... END_INTERFACE` stands where a POU can, and has methods and properties without statements and without `VAR`. Statements are refused (E0201). Everything in it is public, and a word such as `PRIVATE` is refused (E0315).
- **R-18.1.2** `INTERFACE C EXTENDS A, B` has everything of `A` and `B` too. The same name with other parameters is refused (E0316). An interface can't extend itself (E0308), and the row has at most 16 (E0203).
- **R-18.1.3** `FUNCTION_BLOCK X EXTENDS Y IMPLEMENTS A, B` must have every method and property of `A` and `B`, public and with the same inputs, outputs, `VAR_IN_OUT` and result: names, types, order and start values (E0316). They may come from `Y`. An abstract block may leave some out; the blocks that extend it must have them.
  A method that only an interface asks for is new in the block, so it has no `OVERRIDE` (E0315).
- **R-18.1.4** A block that extends `Y` also implements everything that `Y` does.
- **R-18.1.5** One method can serve two interfaces, when both ask for the same.
- **R-18.1.6** A block has at most 32 interfaces, counted with those behind `EXTENDS` (E0601).

### 18.2 Variables of an interface

- **R-18.2.1** An interface can be the type of a variable, parameter, result, member and element: `Line : ARRAY[1..50] OF Device;`. Such a variable holds no block. It points to one, or to nothing. Its start value is `NULL`, which is nothing.
- **R-18.2.2** `d := Pump1;` lets `d` point to the instance `Pump1`. The right side is an instance that implements the interface, `THIS`, `NULL`, or a variable of the same interface or of one that extends it (E0401). An instance behind an index or a member is fine: `d := Pumps[i];`. The instance may be a `VAR_IN_OUT`. One in another PROGRAM is refused (E0317).
- **R-18.2.3** A start value can be `NULL`, or an instance in `VAR_GLOBAL` or in a PROGRAM with constant indexes and its whole name: `Line : ARRAY[1..3] OF Device := [Pump1, Main.Belts[1], Main.Belts[2]];`. Anything else is refused (E0403). R-19.2.4 tells which PROGRAM.
- **R-18.2.4** `d.Start()` and `d.Ready` run the version of the instance that `d` points to (R-17.5.1). When `d` is `NULL`, the program stops (F0006). The body can't be called through an interface (E0501), and its variables can't be reached (E0412). The result of a function is assigned first: `F().Start()` is refused (E0201), as in R-8.3.3.
- **R-18.2.5** `d = NULL` and `d <> NULL` ask whether there is something in it. `d = e` is TRUE when both point to the same instance, or both to nothing. Both sides have the same interface, or one extends the other, or one side is an instance that implements it or `THIS` (E0401). A number is refused, also 0 (E0401).
- **R-18.2.6** `h ?= d;` lets `h` point to the same instance when that implements the interface of `h`, and makes it `NULL` otherwise. The program asks afterwards: `IF h <> NULL THEN`. TwinCAT has `__QUERYINTERFACE` for this.
- **R-18.2.7** Assigning an instance to an interface, or giving it as a start value, counts for the warning W0102.
- **R-18.2.8** What 19.3 to 19.5 say about references holds for interfaces too: a program can't make a wrong one, an online change lets it point to the same instance, and tools show a path.

`d` in `d.Start(x := F())` is read before the arguments. So the call goes to the instance of that moment.

## 19. References

| Rule of part 1 | Becomes |
|---|---|
| R-2.5.2 a type can't contain itself | a reference to it isn't a part of it |
| R-14.2.1 the same variable keeps its value | for a reference R-19.4.1 |
| R-15.1.1 the sign `^` is refused | it follows a reference |

### 19.1 What a reference is

```iecst
VAR
    Values : ARRAY[1..10] OF REAL;
    r      : REF_TO REAL;
END_VAR
    r := REF(Values[3]);
    IF r <> NULL THEN
        r^ := r^ + 1.0;           // changes Values[3]
    END_IF;
```

- **R-19.1.1** `REF_TO Type` is the type of a variable that points to a variable of that type, or to nothing. The start value is `NULL`. It can be the type of every variable, parameter, result, member and element.
- **R-19.1.2** `Type` is an elementary type, STRING, enumeration, structure, array or block. `REF_TO REF_TO`, a reference to an interface, and to an `ALARM` are refused (E0305).
- **R-19.1.3** A type may have a reference to itself: `Node : STRUCT Value : INT; Next : REF_TO Node; END_STRUCT;`.
- **R-19.1.4** `REF(variable)` gives a reference to a variable, member, element or instance. `REF(THIS)` is one to the instance itself. `REF` is a name such as that of every standard function.
- **R-19.1.5** The variable must stay where it is, and the program must be able to write it. These are refused (E0317): `VAR_TEMP`, every variable of a FUNCTION or method, a `VAR_IN_OUT` that isn't a block, constants, the inputs of the block itself, outputs of another instance, variables of another PROGRAM, variables with `AT`, addresses, bits, and properties. So a reference never outlives what it points to, and never switches an output.
- **R-19.1.6** `r^` is the variable. It can be used wherever a variable can: `r^.Speed`, `r^[2]`, `r^.Start()`, `m := r^;`, and as `VAR_IN_OUT`. It can also be written when `r` itself is an input. When `r` is `NULL`, the program stops (F0006). `r.Speed` is refused, and the message says to write `r^.Speed` (E0412). `F()^` is refused (E0201): assign the result first.
- **R-19.1.7** A constant can't have a reference or an interface in it (E0305).
- **R-19.1.8** When `r^` is a `VAR_IN_OUT` or the instance of a call, `r` is read once, before the call.

### 19.2 Using references

- **R-19.2.1** `r := s;` copies the reference and not the variable. The right side is a reference to the same type (R-4.6.2), for a block also to one that extends it, `REF(...)` or `NULL` (E0401).
- **R-19.2.2** `r = s`, `r <> NULL` and so on compare where they point to. Both have the same type, or one block extends the other (E0401). Other operators are refused (E0401).
- **R-19.2.3** `r ?= s;` for blocks lets `r` point to the same instance when its block is that of `r` or extends it, and makes it `NULL` otherwise. `s` is a reference to a block, or an interface.
- **R-19.2.4** A start value is `NULL`, or `REF(...)` of a variable in `VAR_GLOBAL` or a PROGRAM, with constant indexes and its whole name: `r : REF_TO REAL := REF(Main.Values[3]);` (E0403). In a PROGRAM only its own variables and global ones are allowed, in `VAR_GLOBAL` those of every PROGRAM, and in a FUNCTION_BLOCK, FUNCTION or method only global ones (E0317).
- **R-19.2.5** A structure with references is copied like every other one. Then both point to the same variables.
- **R-19.2.6** `POINTER TO` and `REFERENCE TO` of TwinCAT are refused (E0204), also `ADR`, `SIZEOF` and calculating with addresses. The message names `REF_TO` and `VAR_IN_OUT`.

### 19.3 Nothing wrong can be in it

- **R-19.3.1** Nothing outside the program can write a reference or an interface: the API answers 409, and `plcctl set` says so.
- **R-19.3.2** The API, `plcctl`, tests of a project and OPC UA show the path of the variable as a text: `"Main.Values[3]"`. `NULL` is `null` in JSON, and `""` in tests of a project and OPC UA. The type is written `REF_TO REAL`, and an interface has its name.
- **R-19.3.3** What `r^` is has no path of its own: `Main.r^` isn't one. It is found under its real path. A trace can't record a reference.

### 19.4 Online change and restart

- **R-19.4.1** After an online change, a reference that stays (R-14.1.1) points to the variable that is the same as before (R-14.1.1), wherever it stands now. When there is none, or it can't have a reference any more, it is `NULL`, and the report tells how many and the first of them.
- **R-19.4.2** For this rule the type of the reference is the same when the type behind `REF_TO` is. An interface is the same when it has the same name. When the instance doesn't implement it any more, it is `NULL`.
- **R-19.4.3** A `RETAIN` reference is saved with its path. After a restart it points to the same variable, or to nothing, by the same rules. The variable itself needs no `RETAIN`.
- **R-19.4.4** A program has at most 4,096 references and interfaces in variables that keep their value (E0601).

### 19.5 Tasks

- **R-19.5.1** `r^` can be a variable of another task. The rules of 16.3 hold for it. W0106 and E0314 don't see it.

| New code | Meaning |
|---|---|
| E0317 | a variable that can't have a reference |
| F0006 | a reference or interface that is `NULL` was used |

| Subject | Here | TIA Portal SCL | TwinCAT 3 |
|---|---|---|---|
| Reference | `REF_TO T`, `REF(x)`, `r^` | `REF_TO T`, `REF(x)`, `r^` | `POINTER TO T`, `ADR(x)`, `p^` |
| Where it can stand | everywhere | not in static variables | everywhere |
| Empty | `NULL`, stops the program when it is used | `NULL`, error | `0`, crash or exception |
| Calculating with addresses | no | no | yes |
| After an online change | the same variable, by name | nothing is kept from one cycle to the next | the same variable since version 4026; before that, the old address |

## 20. The other gaps

| Rule of part 1 | Becomes |
|---|---|
| R-2.2.1 names of the project | whole names (R-20.1.2) |
| R-4.1.3 types that are refused | only those of R-20.6.2 |
| R-4.3.2, R-4.3.6, R-4.3.7 enumerations are INT | 20.4 |
| R-4.5.5 `ARRAY[*]` is refused | 20.3 |
| R-6.8.4 `w.%B0` is refused | R-20.5.2 |

| Gap | Decision |
|---|---|
| `NAMESPACE`, `USING` | built, 20.1 |
| `DATE`, `TIME_OF_DAY`, `DATE_AND_TIME` | built, 20.2 |
| `LTIME`, `LDATE`, `LTOD`, `LDT` | built as other names, 20.2 |
| `ARRAY[*]` | built, 20.3 |
| enumerations with another base type | built, 20.4 |
| `UNION` | not built, but its use is, 20.5 |
| subranges | not built, 20.6 |
| `WSTRING`, `WCHAR`, `CHAR` | not built, 20.6 |
| `CLASS` | not built, 20.6 |

### 20.1 Namespaces

```iecst
NAMESPACE Acme.Drives
FUNCTION_BLOCK Motor
    ;
END_FUNCTION_BLOCK
END_NAMESPACE

USING Acme.Drives;
PROGRAM Main
VAR
    a : Motor;
    b : Acme.Drives.Motor;        // the same
END_VAR
    ;
END_PROGRAM
```

- **R-20.1.1** `NAMESPACE A.B ... END_NAMESPACE` holds what a file can hold, except a PROGRAM (E0201), and also other namespaces. Several of the same name, also in several files, are one.
- **R-20.1.2** The whole name of something in it has the names of the namespaces in front: `A.B.Motor`. R-2.2.1 holds for whole names, and a namespace can't have the whole name of something else (E0302). At most 8 names stand in front (E0203).
- **R-20.1.3** A name without a prefix is looked for in this order: the variables of the method or POU, those of its block, the namespace around it, then the one around that, up to the outermost, and then the namespaces of `USING`. The first that has it counts. When two namespaces of `USING` have it, that is refused (E0302), and the message gives both whole names.
- **R-20.1.4** `USING A.B;` stands at the start of a file or of a namespace, before everything else (E0201), and counts for the rest of it. It doesn't count for `A.B.C`. An unknown namespace is E0301. `USING` becomes a reserved word (E0303).
- **R-20.1.5** In `x.y`, a variable called `x` goes first, then a type or PROGRAM, then a namespace. A value of an enumeration is written `A.B.Mode#Auto`.
- **R-20.1.6** `INTERNAL` in front of the name of a POU, a type or a method lets only the same namespace use it, with those inside it (E0412).
- **R-20.1.7** A global variable in a namespace has its whole name as its path: `Acme.Drives.Count`. Messages show whole names. For R-14.1.1, the name of a type is its whole name.

### 20.2 Dates and the clock

- **R-20.2.1** `LTIME` is another name for `TIME`, and `LTIME#5s` and `LT#5s` are the same as `T#5s`. The functions with LTIME in their name are there too. TIME here has 64 bits and nanoseconds already.
- **R-20.2.2** `DATE` is a day, `TIME_OF_DAY` (`TOD`) a time from midnight up to 24 hours, and `DATE_AND_TIME` (`DT`) both together. `LDATE`, `LTOD` (`LTIME_OF_DAY`) and `LDT` (`LDATE_AND_TIME`) are other names for them. All have 64 bits and nanoseconds. A DATE goes from 1677-09-22 to 2262-04-11, and a DT to 2262-04-11-23:47:16.854775807. They know no time zone.
- **R-20.2.3** Literals: `D#2026-12-28`, `TOD#14:30:00.5`, `DT#2026-12-28-14:30:00`, and with `DATE#`, `TIME_OF_DAY#`, `DATE_AND_TIME#`, `LD#`, `LTOD#`, `LDT#` and the long names. As with `T#` (R-4.3.3), a value of an enumeration called `D`, `LD` or `LT` is written with a point: `D.Auto`. A day or time that doesn't exist is refused (E0106). The start values are `D#1970-01-01`, `TOD#00:00:00` and `DT#1970-01-01-00:00:00`.
- **R-20.2.4** These operations are allowed, and comparing two of the same type. Everything else is refused (E0401). A result outside the range wraps around, and a TOD goes on at midnight.

| Operation | Result |
|---|---|
| `DT - DT`, `DATE - DATE`, `TOD - TOD` | TIME |
| `DT + TIME`, `DT - TIME` | DT |
| `TOD + TIME`, `TOD - TIME` | TOD |

- **R-20.2.5** The names of these functions are those of the standard, except those with STRING. Before 5.1 is built, their parameters are compared with it:

| Function | Result |
|---|---|
| `DT_TO_DATE(dt)`, `DT_TO_TOD(dt)` | the day, and the time of the day |
| `CONCAT_DATE_TOD(IN1 := d, IN2 := t)` | a DT |
| `CONCAT_DATE(YEAR := y, MONTH := m, DAY := d)` with INT | a DATE; `D#1970-01-01` when there is no such day |
| `SPLIT_DATE(IN := d, YEAR => y, MONTH => m, DAY => n)` | three INT, no result |
| `SPLIT_TOD(IN := t, HOUR => h, MINUTE => m, SECOND => s, MILLISECOND => ms)` | four INT, no result |
| `DAY_OF_WEEK(d)` | an INT, Sunday is 0 and Saturday 6 |
| `DATE_TO_STRING`, `TOD_TO_STRING`, `DT_TO_STRING` | the text of the literal without its prefix: `'2026-12-28'`, `'14:30:00.5'` |

- **R-20.2.6** `UTC_NOW()` and `LOCAL_NOW()` give the clock of the PC as a DT, in UTC and with its time zone. The value is that of the scan in which the run started, and the same during the run. This clock can jump, when somebody sets it or for summer time. For how long something takes, use `TIME()` or a timer.
- **R-20.2.7** The API writes them as in ISO 8601: `"2026-12-28"`, `"14:30:00.5"` and `"2026-12-28T14:30:00"`.

### 20.3 Arrays of any length

- **R-20.3.1** `VAR_IN_OUT a : ARRAY[*] OF REAL;` takes every array with one dimension and this type of element. `ARRAY[*, *]` takes those with two, and so on up to 6. Elsewhere `[*]` is refused (E0305).
- **R-20.3.2** `LOWER_BOUND(a, 1)` and `UPPER_BOUND(a, 1)` give the bounds of a dimension as a DINT. The second argument is a constant (E0403) from 1 to the number of dimensions (E0404).
- **R-20.3.3** `a[i]` is checked with the bounds of the array that was passed (F0001). `a` can be passed on to another `[*]`. It can't be assigned as a whole, or have a reference (E0401, E0317).

### 20.4 Enumerations with another base type

- **R-20.4.1** `TYPE Mode : (Off, Auto := 16#8000_0000) UDINT; END_TYPE`: behind the list stands an integer type, and the numbers fit in it (E0404). Without it the type is INT. A bit string or something else is refused (E0305). In the standard the type stands in front, `TYPE Mode : UDINT (Off := 0); END_TYPE`, and such a type also takes other numbers. That form is refused (E0201), and the message shows this one, which is that of TwinCAT.
- **R-20.4.2** The conversion has the name of the base type: `Mode_TO_UDINT(m)`. `Mode_TO_INT` is there when the base type is INT. For R-14.1.1 the base type counts.

### 20.5 The bits of a value

- **R-20.5.1** `REAL_BITS(r) : DWORD`, `BITS_REAL(w) : REAL`, `LREAL_BITS(l) : LWORD` and `BITS_LREAL(w) : LREAL` take the bits as they are, and not the number. `REAL_TO_DWORD` stays refused: it takes the bits in TIA, and the number in TwinCAT.
- **R-20.5.2** `w.%B1` is byte 1 of a WORD, DWORD or LWORD, as in the standard and in TIA; 0 is the lowest. `w.%W1` is a word of a DWORD or LWORD, and `w.%D1` a double word of an LWORD. They can be read and written: `w.%B0 := Low; w.%B1 := High;` puts a WORD together. The number is a literal inside the type (E0404). As with a bit, a `VAR_IN_OUT` or a reference to it is refused (E0509, E0317). TwinCAT has only bits.
- **R-20.5.3** `UNION` is refused (E0204). It is used to look at the bytes of a number, and these functions do that. A union would give two names to the same bytes. Then an online change doesn't know which one to keep, a write to one changes the other, and a wrong value can get into an enumeration or a reference.

### 20.6 Not built

- **R-20.6.1** Subranges, such as `INT(0..100)`, stay refused (E0204). Either nobody checks them, and then they are only a comment, or a value outside stops the machine. `LIMIT` says what should happen. TwinCAT checks constants, and the rest only when somebody adds functions for it.
- **R-20.6.2** `WSTRING`, `WCHAR` and `CHAR` stay refused (E0204). STRING has the letters of Western Europe, and texts in other languages belong to the screen that shows them. Edition 4 of the standard (2025) adds `USTRING`, a string in UTF-8. When a program needs other letters, that is what to build, and not a second kind with 16 bits.
- **R-20.6.3** `CLASS` stays refused (E0204). A FUNCTION_BLOCK without a body does the same, and the message says so.

| Subject | Here | TIA Portal SCL | TwinCAT 3 |
|---|---|---|---|
| Namespaces | yes | software units | yes |
| Date and time | 64 bits, nanoseconds | `DTL`, `LDT`, `DATE` with 16 bits | `DT` with 32 bits and seconds, `LDT` |
| The clock | `UTC_NOW()`, `LOCAL_NOW()` | `RD_SYS_T`, `RD_LOC_T` | `NT_GetTime` and others, over several cycles |
| Array of any length | `VAR_IN_OUT` | `ARRAY[*]` in `VAR_IN_OUT` and others | `VAR_IN_OUT` |
| Bits of a REAL as DWORD | `REAL_BITS(r)` | `REAL_TO_DWORD(r)` | a pointer or `UNION` |

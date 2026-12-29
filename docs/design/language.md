# Phase 3 design: compiler and VM

How the language of [language.md](../language.md) is built. That file says what a program does; this one says how. If the code and this file disagree, fix one of them in the same change.

Rust shown here fixes names and meaning, not every derive or helper.

## 1. Overview

```text
src/*.st --lexer--> tokens --parser--> syntax tree     one file at a time
         --checker--> checked tree --layout, emitter--> Program + Symbols   the whole project
         --encode--> build/program.plcb --decode, verify--> Machine --> scan loop
```

Main choices:

| Choice | Why |
|---|---|
| Stack machine with typed instructions of 8 bytes | The smallest compiler and the smallest verifier. Section 8 shows that it is fast enough. |
| One flat memory, addresses fixed by the compiler | Inputs, outputs, variables, constants and temporary variables use the same instructions. |
| No recursion, so every POU has one fixed work area | No stack frames, no frame pointer. A function call is a jump that comes back. |
| Values on the stack have no tag | The verifier has proven the types, so the VM doesn't check them. |
| Addresses only exist as a stack type with a proven length | `VAR_IN_OUT`, array elements and instances can't leave the memory. |
| The scan moves one `Box` in and one out at an online change | No allocation, freeing or waiting in the scan, and no size limit on the program. |

`plc-lang` depends on `plc-vm` for the instruction set and the symbols. `plc-vm` depends on `plc-core` and `libm`, stays `no_std` with `alloc`, and has `#![forbid(unsafe_code)]`, as has `plc-lang`.

## 2. plc-lang

| Module | Job |
|---|---|
| `source` | `Sources` with all files, `FileId`, `Span`, line and column of a position, `Problem` |
| `lexer` | text to tokens, with blanks and comments (chapter 1) |
| `literal` | values of numbers, times, strings and addresses |
| `ast` | the syntax tree |
| `parser` | tokens to syntax tree, goes on after an error |
| `names` | the list of names of the project, keywords |
| `types` | type table, common types, conversions by itself (chapters 4 to 6) |
| `consts` | values of constant expressions, with `libm` for `**` as in the VM |
| `stdlib` | table with the functions and conversions of chapters 5 and 9 |
| `check` | syntax trees to checked tree (declarations, constants, expressions, places, calls, statements) |
| `tree` | the checked tree |
| `layout` | sizes, addresses, and start values as bytes |
| `emit` | checked tree to instructions, line table and symbols (code, places, values, texts, calls, symbols) |
| `diag` | `Diagnostic` and the codes, each with one line of meaning |

```rust
pub struct SourceFile { pub path: String, pub text: Vec<u8> }      // path relative to the project, with '/'
pub struct Limits { pub memory: u32, pub steps_per_scan: u32 }     // from machine.toml
pub struct Output { pub artifact: Option<Artifact>, pub diagnostics: Vec<Diagnostic> }
pub fn compile(files: &[SourceFile], limits: &Limits) -> Output;    // artifact is None when there is an error
pub fn listing(files: &[SourceFile], limits: &Limits) -> Option<String>;   // the instructions as text, also when the verifier refuses them

pub struct Diagnostic {
    pub code: &'static str,                                        // severity() follows from the first letter
    pub file: String, pub line: u32, pub column: u32, pub span: Range<u32>,
    pub message: String, pub help: Option<String>,
}

// The steps, for the formatter and the language server
pub fn parse(file: FileId, text: &str) -> Parsed;                   // depends on this file only
pub struct Parsed { pub file: FileId, pub tokens: Vec<Token>, pub parts: Vec<ast::Part>, pub problems: Vec<Problem> }
pub fn check(sources: &Sources, parsed: &[Parsed]) -> (Checked, Vec<Problem>);
pub fn analyze(files: &[SourceFile]) -> Analysis;                   // all of it: Checked and the diagnostics
```

### Tokens and syntax tree

```rust
pub struct Token { pub kind: TokenKind, pub start: u32, pub len: u32 }   // text comes from the file
pub enum TokenKind { Blank, LineEnd, Comment, Unknown(Reported), Word, Number, Time, Text, Address, Partial, Symbol(Sym), Bad(Reported), End }

pub struct Node<T> { pub value: T, pub span: Span }                      // bytes in the file
pub enum Expr {
    Literal(Literal), Address(Address), EnumValue(Name, Name),
    Variable { name: Name, steps: Vec<Node<Step>> },                    // Step: Member(Name), Bit(u8), Index(Vec<Node<Expr>>)
    Unary(UnaryOp, Box<Node<Expr>>),
    Chain { first: Box<Node<Expr>>, rest: Vec<(BinaryOp, Node<Expr>)> },   // one priority, from left to right
    Brackets(Box<Node<Expr>>), Call(Call), Bad(Reported),
}
pub enum Stmt { Assign, Call, If, Case, For, While, Repeat, Exit, Continue, Return, Empty, Bad(Reported) }  // each with its parts
```

- The tokens together are exactly the text of the file. Nothing is thrown away, so the formatter can write everything back. A comment belongs to the tree node whose span is around it.
- A chain such as `a + b - c`, and the steps of `a.b[1].c`, are lists and not trees. A file of 1 MiB can hold one expression with 500,000 operands, and as a tree, walking or dropping it would overflow the stack. The checked tree keeps this form.
- The parser is written by hand, with one function per rule of the grammar and one level counter for R-12.1.1. Its recursion is therefore limited.
- After an error, the parser puts a `Bad` node in the tree and skips to the next `;`, or to a word that ends or starts a statement, section or part. The checker gives no errors about `Bad` nodes, and about names whose declaration is `Bad`.
- `Mode.Auto` is parsed as a variable with a member. Only the checker knows whether `Mode` is a variable or a type.
- A `Problem` is a `Diagnostic` that still has a `FileId` and a `Span` in place of path, line and column. `Sources::diagnostics` sorts them, looks up the lines and keeps the first 100.
- `parse` is a pure function. A language server keeps `Parsed` for each file by the hash of its text and parses only what changed. `check` always runs over the whole project; for 10,000 statements that takes milliseconds.

### Checker

It works in this order, and collects all errors:

1. Names of all POUs, types and global variables.
2. Types and constants, each calculated when first needed, with a mark for "busy" to find circles.
3. Variables of each POU and their start values. A repetition stays one entry with a count, so `[1000000(0)]` costs nothing.
4. Statements of each POU.
5. The call graph: recursion, depth, the order of the functions, instances that are never called.

The result has no names and no untyped numbers left. It is in `tree`; this is the outline:

```rust
pub struct Checked { pub types: TypeTable, pub globals: Vec<Variable>, pub pous: Vec<Pou>, pub order: Vec<PouId> }
pub struct Variable { name, ty: TypeId, class: Class, retain: bool, start: Start, at: Option<Address>, file, span }
pub enum Class { Var, Temp, Input, Output, InOut, Result, Constant }
pub struct Expression { pub ty: TypeId, pub kind: ExpressionKind, pub span: Span }        // in the file of the POU
pub enum ExpressionKind { Const(Value), Load(Place), Negate(..), Not(..), Chain { first, rest: Vec<Link> },
    Convert(..), ConvertTo(..), Call(..), Standard { function, arguments, evaluate } }
pub struct Link { pub op: Operation, pub right: Expression, pub ty: TypeId, pub span: Span }
pub struct Place { pub base: Base, pub steps: Vec<Step>, pub bit: Option<u8>, pub ty: TypeId }
pub enum Base { Global(u32), Local(u32), Io(Address) }
pub enum Step { Member(u32), Index(Vec<Expression>) }                                      // each index is a LINT
```

- Every conversion, also one by itself, is a node: `Convert` when it happens by itself, `ConvertTo` for a function such as `DINT_TO_INT`. The types of the value and of the node say which one. So the emitter never decides about types.
- Both sides of an operation have the same type. Only TIME with a number has operations of its own.
- A constant with a single value is a `Const`, so it needs no memory. Structures and arrays that are constant are loaded from the constants.
- `TypeId`s are equal exactly when R-4.6.1 and R-4.6.2 call the types the same. An own start value of a type (R-2.5.1) isn't in the `TypeId`, but in the `Start` of each variable.
- After an error the checker goes on with something in the place of what is wrong, see below.
- `analyze(files)` does everything up to here. `compile` starts from its result when there is no error.

### Nothing gets lost without an error

A statement with an error is left out of the checked tree, because there will be no program anyway. When there is no error in that place, the PLC would run a program that isn't the one in the source, and nobody would know. Three things keep that from happening.

1. **Proof.** `reported::Reported` is a value without content that nobody can make, except `Reports::error`, which adds an error to the list. Everything that stands for "wrong, and already reported" holds one: the `Bad` nodes of the syntax tree, bad tokens, `Operand::Bad`, an unknown type (`TypeId::unknown(reported)`), and every `Err` of the checker (`Outcome<T>` is `Result<T, Reported>`). So a silent one doesn't compile. A function that finds something impossible calls `bug`, which reports E0901 and so also gives the proof. Nobody can take a problem out of `Reports`. It keeps at most 10,000 errors and 10,000 warnings, counted on their own, so the first error is always there.
2. **"Not yet" isn't "wrong".** A type or constant that nobody has worked out yet is `Lazy::NotYet`. Whoever needs it works it out at that moment, at its own place in the source, and reports its errors there. `Lazy::Busy` is a circle.
3. **A second look.** When there is no error, `complete::missing` counts the variables, statements and CASE labels of the syntax tree and of the checked tree, and looks for unknown types. A difference is E0901.

Types and constants need each other in any order. `Checker::deeper` counts how many are in a row, for R-12.1.2, and limits the recursion with that.

### Emitter

- One pass over the checked tree. A jump forward is filled in when its target is known.
- Only POUs that the PROGRAM calls, directly or through others, get instructions and a work area. A block without an instance could be larger than the whole memory, which the verifier refuses.
- The emitter leaves out code that can't be reached, for example after `RETURN`, because the verifier refuses it. It keeps one flag for this, with the same meaning as in point 12 of section 6. The end of a loop is left out too when nothing leads to it.
- An expression is **plain** when it has no call of a user function and nothing that can fail: no variable index, and no integer division by something that isn't a constant.
- `AND` and `OR` on BOOL use `AND_B` and `OR_B` when the right side is plain, because nobody can see the difference. Otherwise they use `AND_JUMP` and `OR_JUMP`.
- Arguments are evaluated onto the stack and then stored from last to first. An argument is stored at once when all arguments after it are plain and don't read this instance. So a call with 100 simple inputs doesn't need 100 places on the stack. A `VAR_IN_OUT` can be another name for the instance or for one of its inputs. So when the instance or the variable that is read is one, the answer is "may read it".
- A string or structure that comes from the instance itself is copied to a hidden temporary variable first: in `b(p := b.q, q := b.p)` both get the old value of the other.
- Outputs and the result of a function stand in its work area. When an index behind `=>` has a call of a user function, all of them are copied to hidden temporary variables straight after the call, because that function may call this one again (R-8.1.6).
- Arguments of a standard function are evaluated in the order of the parameters when all are plain. Otherwise, with names in another order, they go to hidden temporary variables in the order of the source first.
- For an instance or `VAR_IN_OUT` behind a variable index, the address goes into a reference of the caller first (R-8.2.5, R-8.4.8).
- A string, structure or array that a function gives back is used where it stands, in the work area of the function. A string, structure or array that is used as a value (so not for `VAR_IN_OUT`) is an address on the stack, so its value would be read later than R-6.9.1 to R-6.9.3 say. When something that is evaluated after it, and before it is used, has a call of a user function, the emitter first copies it to a hidden temporary variable. Example: in `CONCAT(s, G())`, where `G` writes the global `s`, the old `s` counts. The same holds for `s = G()`, `F(st, G())`, `a[G()] := st`, and for the result of a function.
- `SEL` and `MUX` with strings copy all arguments to a hidden array, and the number is its index. So there is no jump.
- Bits of an element with a variable index need the address twice. It goes into a hidden reference.
- Each statement gives its hidden temporary variables and references back, and a value does so when it is on the stack. A FOR keeps its own during its body. No two POUs share hidden ones, because one can call the other.
- Addresses in the work area count from 2^31 while the instructions are made. The area starts behind the constants, and how many there are is only known at the end.
- `CASE` uses one `CASE` instruction, whatever the labels.
- FOR keeps `limit` and `step` in hidden temporary variables, or in the instructions when they are constant:

```text
    start, limit, step                all three on the stack first (R-7.5.3)
    STORE ts;  STORE tl;  STORE i
    load i, tl, ts;  LOOP_TEST;  JUMP_F end
body:
    ...                               CONTINUE jumps to next
next:
    load i, tl, ts;  LOOP_NEXT        leaves "go on" and the new value
    STORE i;  JUMP_T body
end:                                  EXIT jumps to here
```

## 3. Memory

One `Box<[u8]>`. Its size is in the `.plcb` file, and it is allocated once, before the program runs. All numbers in it are little-endian.

| Area | Bytes | Content |
|---|---|---|
| inputs | 0 to 95 | `%IB0` to `%IB95` |
| outputs | 96 to 175 | `%QB0` to `%QB79` |
| data | 192 to `data_end` | global variables, then the variables of the PROGRAM |
| constants | after the data | string literals, structures and arrays that are constant, start values for temporary variables |
| work | to the end | for each POU: parameters, result and temporary variables; for a block only `VAR_TEMP` and hidden ones |

- Bytes 176 to 191 are not used. The inputs and outputs that don't exist (R-10.4.1) are there but the compiler never uses them.
- **Alignment.** A value of 1, 2, 4 or 8 bytes starts at a multiple of its size. A structure, block or array element has the alignment of its largest member, and its size is rounded up to that. Members stay in the order of declaration. BOOL is one byte, 0 or 1. Alignment is only for speed; no rule depends on it.
- **STRING[n]** takes `n + 1` bytes: the length, then the characters. What comes after the length isn't defined and never shown.
- **Enumerations** are an INT.
- **Instances** are structures. A block inside a block lies inside its memory. The standard blocks have a fixed layout in `plc-vm::blocks`, with their hidden members (last `CLK`, last program time) at the end or in gaps. A hidden member has a name that starts with `$`, so it can't meet a name of a program.
- **Retained variables** don't lie together, because a block can hold some (R-3.5.2). The symbols mark them. The code that saves them makes a list of byte ranges once.
- **References** for `VAR_IN_OUT` aren't in this memory. They are in a second table, `refs: Box<[u32]>`, which only `REF_SET` can write. Each has a fixed length that the verifier knows. A POU has its own references. Because of R-2.4.7 a POU is active only once at a time, so that is enough, also for blocks.
- The limit of R-12.2.1 counts all areas from byte 192.

Each task gets its own memory for work when tasks come (PLAN 2.12). How tasks share global variables is decided there.

## 4. Instructions

### Stack

64-bit places without a tag. The verifier knows one of these types for each:

| Type | Content |
|---|---|
| `B` | 0 or 1 |
| `I` | every integer, bit string, enumeration and TIME; extended to 64 bits with its sign, or with zeros for an unsigned type |
| `F` | REAL, its 32 bits |
| `D` | LREAL, its 64 bits |
| `A(n)` | an address with at least `n` bytes of memory behind it. `n` exists only in the verifier |

### Operands

| Name | Meaning |
|---|---|
| `t` | type in memory: BOOL, I8, U8, I16, U16, I32, U32, I64, F32, F64. ULINT and LWORD use I64, which has the same bits |
| `w` | integer type: I8, U8, I16, U16, I32, U32, I64, U64 |
| `u` | 1 for unsigned 64-bit, otherwise 0. All smaller types fit in a signed 64-bit number |
| `c` | EQ, NE, LT, LE, GT, GE |
| `a`, `o` | address; offset, 32 bits |
| `k` | number in a table of the program |

### List

"Stack" shows what is taken and what is put back; the right-hand one is on top.

| Code | Instruction | Stack | Does |
|---|---|---|---|
| 00 | `RET` | → | back to the caller; from the PROGRAM: end of the scan |
| 01 | `JUMP to` | → | |
| 02 | `JUMP_F to` | B → | jumps when FALSE |
| 03 | `JUMP_T to` | B → | jumps when TRUE |
| 04 | `AND_JUMP to` | B → B or → | FALSE: jumps and keeps it. TRUE: takes it off and goes on |
| 05 | `OR_JUMP to` | B → B or → | the same for TRUE |
| 06 | `CASE k` | I → | jumps by a table |
| 07 | `CALL f` | → | runs function `f` |
| 08 | `CALL_FB f` | A(n) → | runs block `f` with this instance |
| 10 | `PUSH_B v` | → B | |
| 11 | `PUSH_I v` | → I | 32 bits, extended with the sign |
| 12 | `PUSH_I64 k` | → I | from the table of 64-bit numbers |
| 13 | `PUSH_F v` | → F | |
| 14 | `PUSH_D k` | → D | from the same table |
| 15 | `ADDR a` | → A(memory length - a) | |
| 16 | `ADDR_THIS o` | → A(instance size - o) | |
| 17 | `OFFSET o` | A(n) → A(n - o) | |
| 18 | `INDEX k` | A(n), I → A(m) | one dimension; F0001 |
| 19 | `REF_GET r` | → A(length of r) | |
| 1A | `REF_SET r` | A(n) → | |
| 1B | `DROP` | x → | x is B, I, F or D |
| 20 | `LOAD t a` | → x | |
| 21 | `LOAD_THIS t o` | → x | in the current instance |
| 22 | `LOAD_AT t` | A(n) → x | |
| 23 | `STORE t a` | x → | |
| 24 | `STORE_THIS t o` | x → | |
| 25 | `STORE_AT t` | x, A(n) → | |
| 26 | `COPY len` | A source, A target → | |
| 27 | `ZERO len` | A → | |
| 30 to 34 | `ADD w` `SUB w` `MUL w` `DIV w` `MOD w` | I, I → I | calculates in 64 bits and wraps to `w`; DIV and MOD: F0002 |
| 35, 36 | `NEG w` `ABS w` | I → I | |
| 37 | `WRAP w` | I → I | R-5.3.1 |
| 38 | `CMP_I c u` | I, I → B | |
| 39, 3A | `MIN_I u` `MAX_I u` | I, I → I | |
| 3B | `LIMIT_I u` | I, I, I → I | order MN, IN, MX |
| 40 | `NOT_B` | B → B | |
| 41 to 43 | `AND_B` `OR_B` `XOR_B` | B, B → B | |
| 44 | `NOT_I w` | I → I | |
| 45 to 47 | `AND_I` `OR_I` `XOR_I` | I, I → I | |
| 48 to 4B | `SHL w` `SHR w` `ROL w` `ROR w` | I value, I n → I | R-9.7.1 to R-9.7.3 |
| 4C | `BIT_GET n` | I → B | |
| 4D | `BIT_SET n` | B, I old → I | |
| 50, 51 | `MATH1_F m` `MATH1_D m` | F → F, D → D | NEG ABS SQRT LN LOG EXP SIN COS TAN ASIN ACOS ATAN |
| 52, 53 | `MATH2_F m` `MATH2_D m` | F, F → F and D, D → D | ADD SUB MUL DIV MIN MAX POW ATAN2 |
| 54, 55 | `MATH3_F m` `MATH3_D m` | three → one | LIMIT NORM SCALE |
| 56, 57 | `CMP_F c` `CMP_D c` | F, F → B and D, D → B | |
| 60, 61 | `I_TO_F u` `I_TO_D u` | I → F, I → D | |
| 62, 63 | `F_TO_D` `D_TO_F` | | |
| 64, 65 | `F_TO_I w` `D_TO_I w` | F → I, D → I | R-5.3.4, R-5.3.5 |
| 66, 67 | `F_TRUNC` `D_TRUNC` | F → I, D → I | to DINT, R-9.6.5 |
| 68, 69 | `B_TO_I` `I_TO_B` | | |
| 70 | `SELECT` | B, x, x → x | x is B, I, F or D |
| 71 | `MUX n` | I, x (n times) → x | |
| 72 | `LOOP_TEST w` | I i, I limit, I step → B | R-7.5.4; F0003 |
| 73 | `LOOP_NEXT w` | I i, I limit, I step → B, I | R-7.5.5: go on, and the new value |
| 80 | `STR_COPY d s` | A source, A target → | cuts to `d` |
| 81 | `STR_CMP c x y` | A, A → B | |
| 82 | `STR_LEN s` | A → I | |
| 83 | `STR_FIND x y` | A, A → I | |
| 84, 85 | `STR_LEFT d s` `STR_RIGHT d s` | A, I L, A target → | |
| 86 | `STR_MID d s` | A, I L, I P, A target → | |
| 87 | `STR_CONCAT d x y` | A, A, A target → | |
| 88 | `STR_INSERT d x y` | A, A, I P, A target → | |
| 89 | `STR_DELETE d s` | A, I L, I P, A target → | |
| 8A | `STR_REPLACE d x y` | A, A, I L, I P, A target → | |
| 8B | `I_TO_STR d u` | I, A target → | |
| 8C to 8E | `B_TO_STR d` `F_TO_STR d` `D_TO_STR d` | x, A target → | |
| 8F | `STR_TO_I s w` | A → I | |
| 90 to 92 | `STR_TO_B s` `STR_TO_F s` `STR_TO_D s` | A → x | |
| A0 | `BLOCK b` | A(n) → | runs a standard block: TON TOF TP R_TRIG F_TRIG SR RS CTU CTD CTUD |
| A2 | `ALARM b` | A(32) → | runs an ALARM; `b` is `NeedsAck` of its declaration |
| A1 | `NOW` | → I | program time |

Notes:

- `d`, `s`, `x` and `y` of the string instructions are maximum lengths, 1 to 254. The VM uses at most that many characters of a source, even when the length byte is higher. The result is made in a buffer of 254 bytes in the VM first, so the target may be one of the sources.
- `AND_JUMP` with target `L`: at `L` there is one B, on both ways.
- `w.3 := x` becomes: x, `LOAD w`, `BIT_SET 3`, `STORE w`. `%QX0.3` works in the same way on its byte.
- BOOL `=` is `XOR_B`, `NOT_B`. `<>` is `XOR_B`.
- TIME to milliseconds, `T#` times a number and the like are made from the instructions above.
- `LOOP_TEST` and `LOOP_NEXT` read `limit` as type `w` and `step` as I64. They calculate in 128 bits, or with checks that give the same result.
- `F_TO_I` for TIME, `ABS` of the lowest value, `POW` and so on: the rules in language.md are the definition.
- SQRT uses `libm::sqrt`, the others the functions of the crate `libm`, for REAL the versions for f32. Its feature `arch` is off, so every PC gives the same bits.

### In memory and in the file

In memory an instruction is `enum Op`, exactly 8 bytes; a compile-time check guards that. That is why 64-bit numbers and the data of `INDEX` and `CASE` are in tables:

```rust
pub struct IndexTable { pub low: i32, pub count: u32, pub stride: u32 }
pub struct CaseTable { pub unsigned: bool, pub ranges: Box<[CaseRange]>, pub other: u32 }   // sorted
pub struct CaseRange { pub low: i64, pub high: i64, pub to: u32 }
```

`INDEX` checks `low <= index < low + count` in 64 bits with sign, and adds `(index - low) * stride`. An index is never ULINT (R-4.5.3), so this is enough.

In the file an instruction is its code (1 byte) and its operands without gaps: `t`, `w`, `c`, `u`, `m`, `n`, `b`, `d`, `s`, `x`, `y` and a BOOL take 1 byte, `k`, `f` and `r` 2 bytes, except the table number of `PUSH_I64` and `PUSH_D`, which takes 4, as do `a`, `o`, `len`, `to` and the values of `PUSH_I` and `PUSH_F`. `to` is the number of an instruction, not a byte. A program that needs more than 65,536 functions, references or entries in the tables of `INDEX` or `CASE` is refused with E0601.

### Calls

```rust
pub struct Function { pub name: String, pub start: u32, pub end: u32, pub this_size: u32 }   // 0: not a block
```

- The functions stand in the file in such an order that each one only calls functions before it. The PROGRAM is the last.
- `CALL` saves the next instruction and the current instance in a list of 32, and goes to `start`. `RET` takes them back.
- Arguments don't stay on the stack during a call. The caller writes inputs of a function into its work area, inputs of a block into the instance, and `VAR_IN_OUT` into the references. It reads the result and outputs after the call from the same places.
- A block reaches its variables with `LOAD_THIS` and `STORE_THIS`, a `VAR_IN_OUT` with `REF_GET`, everything else with fixed addresses.
- The code of a function starts with setting its result, outputs and temporary variables to their start values: one `ZERO` for all of them when any starts with 0, and then the others, with `COPY` from the constants or `PUSH` and `STORE`. Inputs that a call leaves out are written by the caller.

Example, with `m : ARRAY[1..4] OF Motor;` in the PROGRAM at address 200, `Motor` 24 bytes, its input `On` at offset 0 and output `Busy` at 1, and `i : INT` at 192. `m[i](On := %IX0.2);` becomes:

```text
ADDR 200;  LOAD I16 192;  INDEX 0        table 0: low 1, count 4, stride 24
REF_SET 0
LOAD U8 0;  BIT_GET 2                    the argument
REF_GET 0;  STORE_AT BOOL
REF_GET 0;  CALL_FB 0
```

## 5. The program in plc-vm

| Module | Job |
|---|---|
| `op` | `Op`, its codes, stack effect, jumps, fixed places and steps, as data for the compiler, the verifier and the VM |
| `memory` | the areas, the limits, and which addresses exist (R-10.4.1) |
| `program` | `Program`, `Function`, tables |
| `lines` | `Lines` |
| `verify` | section 6 |
| `machine` | `Machine`: memory, stack, `scan` |
| `run` | the loop over the instructions |
| `int` | integer arithmetic, for every `i64` |
| `listing` | a program as text, one instruction on each line |
| `num`, `text` | conversions and string functions, each tested alone |
| `blocks` | layout and work of the standard blocks, on `plc_core::fb` |
| `symbols` | types and symbols |
| `check` | the check of symbols that come from a file |
| `paths` | from a path to a place, all values in order, and from an address to an instance |
| `value` | `Value`: one value of a variable, from and to bytes, and from and to the forms of JSON and TOML |
| `time` | TIME from and to text; the compiler uses it too |
| `retained` | the bytes of the retained variables |
| `plan` | `CopyPlan` for section 9 |
| `artifact` | the `.plcb` file |
| `alarms` | the texts of the alarms, and the list of all alarms of a program |
| `fault` | `VmFault` |

```rust
pub struct Program {
    pub id: u32,                        // CRC-32 of the .plcb file, not a part of it; 0 before encode
    pub steps_per_scan: u32,
    pub memory_len: u32, pub data_end: u32,
    pub code: Box<[Op]>, pub functions: Box<[Function]>,
    pub numbers: Box<[u64]>, pub indexes: Box<[IndexTable]>, pub cases: Box<[CaseTable]>,
    pub refs: Box<[u32]>,               // length of each reference
    pub image: Box<[u8]>,               // start values: the memory from byte 192 up to the work area
    pub written: [u8; 80],              // bits of the outputs that the program writes
}
pub struct Artifact { pub program: Arc<Program>, pub symbols: Arc<Symbols>, pub lines: Arc<Lines>, pub alarms: Arc<Alarms>, pub source_hash: [u8; 32] }

pub struct Machine { /* Arc<Program>, memory, refs, stack: Box<[u64; 2048]>, calls, now_ns, started */ }
impl Machine {
    pub fn new(program: Arc<Program>) -> Machine;            // allocates everything, touches every page
    pub fn scan(&mut self, dt_ns: u64, io: &mut IoBytes) -> Result<(), VmFault>;
    pub fn data(&self) -> &[u8];                             // from byte 0 to data_end
    pub fn now_ns(&self) -> i64;                             // to save, with set_now_ns to restore
    pub fn write(&mut self, offset: u32, value: &[u8]) -> bool;   // false: outside the data
    pub fn take_over(&mut self, old: &Machine, plan: &CopyPlan);
}
pub struct IoBytes { pub inputs: [u8; 96], pub outputs: [u8; 80] }
pub struct VmFault { pub error: VmError, pub pc: u32, pub this: u32, pub value: i64 }

pub fn verify(program: &Program) -> Result<(), VerifyError>;     // the instruction and the reason
impl Artifact {
    pub fn encode(&self) -> Vec<u8>;
    pub fn decode(file: &[u8]) -> Result<Artifact, ArtifactError>;
}
impl VmFault {
    pub fn message(&self, program: &Program, symbols: &Symbols, lines: &Lines) -> String;   // R-11.1.2
}
```

A `Program` can be printed: one instruction on each line, with what it means.

`Machine::scan`:

1. Except in the first scan, adds `dt_ns` to the program time (R-9.1.1).
2. Copies the inputs into memory. Copies the outputs into memory, each byte `AND` its byte of `written`. This gives R-10.3.3, because the engine clears its outputs outside RUN, and R-14.2.6 without a special case.
3. Runs the PROGRAM.
4. Copies the outputs back, also after a fault. The engine then turns them off.

`plc-runtime` turns the process image into `IoBytes` and back, with the map of R-10.4.2 and the limits of R-10.4.3. This is the only place with that map, together with the points in `plc_project::Address`, and phase 4 replaces both. A test compares the two.

**Timers** use `plc_core::fb` as it is. The block keeps `IN` of the last call, `ET`, `Q` and the program time of the last call with `IN` TRUE (for `TOF` and `TP`: of the last call while they run or see an edge). It passes the difference as `dt_ns`. A timer that rests doesn't write a new time. `plc-core` needs a way to make a timer from its stored parts.

### Alarms

The properties of an `ALARM` belong to the declaration and not to the instance (R-9.10.4), so none of them is in the memory or in the symbols.

- `NeedsAck` is the operand of `ALARM`. The compiler always knows the declaration, because an `ALARM` is never an element, a member that others can call, or a `VAR_IN_OUT`.
- The class and the text are in `Alarms`, one entry for each declaration that the program uses. An entry names its variable by the type around it and the position in there, or by the position in the roots. Fifty instances of a block share one text.
- `Alarms::list` makes the list of all alarms: the path, the places of `Active` and `Waiting`, the class and the text. It counts the alarms of each type first, so it never walks through an array without alarms. It allocates, so it runs outside the scan.
- `decode` checks that there is exactly one entry for each variable of type `ALARM`, that this type has the members of the block at the same places, and that there are at most 5,000 alarms.
- The file with retained variables has only the symbols. It needs no texts: the state of a retained alarm is copied like that of each block.

### Where an error happened

`Lines` has a sorted list of `(first instruction, file, line)`, one entry for each change of line, and the names of the files. A search gives the line of an instruction. The line is that of the operator or the `[` that failed. The function list gives the POU, and `this` with the symbols gives the path of the instance. All of this is done outside the scan; the scan only passes on `VmFault`.

### The `.plcb` file, version 3

Little-endian. `PLCB`, version (2 bytes), source hash (32), then the parts of `Program`, `Symbols`, `Lines` and `Alarms` in the order above, each list with its number of items (4 bytes) first, and a CRC-32 of everything before it at the end.

`decode` first checks the magic, version and CRC. It checks each number of items against the bytes that are left, and a list grows with what is really there. What has few bytes in the file and many in memory has its own limit: 1,000,000 instructions, 65,536 types, 250,000 names in the symbols (R-12.1.9), 5,000 declarations of alarms, and 65,536 entries in each table. So the largest file that the HTTP API takes, 64 MiB, needs a few times its length and not more, whatever is in it. Only the memory of the `Machine` is larger, with its own limit of 16 MiB. It checks everything in section 6 before it returns, and it never panics. Bytes that are left at the end are refused too, so a file has one form. The source hash is the SHA-256 of, for each file in order of path: the length of the path and the path, the length of the text and the text. Lengths have 8 bytes. In the text CR LF counts as LF, so the same commit makes the same file on Windows and Linux. Nothing else in the file depends on line ends: it has line numbers, no positions, and no text can hold a line end (R-1.1.4).

## 6. Verification

`decode` refuses a program unless all of this holds. The checks go through the code once, from the first to the last instruction, without repeating anything.

**Tables**

1. The functions lie one after the other and cover the code. The PROGRAM is the last and isn't a block.
2. Every reference has a length from 1 to `memory_len`. So the start value 0 of a reference is a valid address.
3. `count` and `stride` are 1 or more, and `count * stride` is at most `memory_len`, calculated in 64 bits. `low + count - 1` fits DINT.
4. The ranges of a `CASE` are sorted and don't overlap.
5. `192 <= data_end <= 192 + length of image <= memory_len <= 192 + 16 MiB`. The step limit and the number of instructions and entries are inside their limits, an instance isn't larger than the memory, and the names of the functions are names (R-1.3.1).

**Code**, for each function, with the list of types on the stack, which starts empty:

6. Each instruction finds the types it needs, and the stack never has more than 64 places.
7. `LOAD t a`, `STORE t a`: `a + size(t)` is at most `memory_len`. `ADDR a`: `a` is less than `memory_len`. With `THIS` the same holds for `o` and `this_size`, so these are refused in a function that isn't a block.
8. `LOAD_AT`, `STORE_AT`, `COPY`, `ZERO`: the size is at most `n` of the address. String instructions: the maximum length plus 1 is at most `n`. `BLOCK`: the size of the block is at most `n`.
9. `OFFSET o`: `o` is less than `n`. `INDEX`: `count * stride` is at most `n`, and the result has `m = n - (count - 1) * stride`. `REF_SET r`: the length of `r` is at most `n`.
10. `CALL f` and `CALL_FB f`: `f` is lower than the number of this function. So there is no recursion. The depth of each function is one more than the highest of those it calls, and at most 32. `CALL` needs a function, `CALL_FB` a block with `this_size` at most `n`.
11. A jump stays inside the function. A jump forward stores the types on the stack for its target; all ways to a target must have the same types. A jump back goes to an instruction where the stack was empty, and is only allowed when it is empty now. `AND_JUMP`, `OR_JUMP` and `CASE` only jump forward. Each `CASE` has its own table: with one table of 1,000,000 ranges for 300,000 of them, there would be 300,000,000,000 jumps to check.
12. After `RET`, `JUMP` and `CASE`, the next instruction must be the target of an earlier jump. So there is no code that can't be reached.
13. At `RET` the stack is empty. The function doesn't run past its end.

**What this proves.** Every type on the stack is right. Every access is inside the memory. The stack needs at most 32 times 64 places, and the call list 32. So a scan can only end by `RET`, or by F0001 to F0004.

**What it doesn't prove.** That the compiler chose the right address inside the memory, that an `I` is in the range of its type, or that `written` is complete. A mistake there gives a wrong value in this program, never something outside it. The tests of the rules and the comparison with other compilers (PLAN 3.13) are for that.

The VM is safe Rust. It reads memory with `get`, and the stack with an index that is cut to 2047. When something is impossible after verification and still happens, the answer is F0005, not a panic. Tests change bytes of valid files and check that `decode` refuses them or that the program runs without F0005 and without a panic.

Symbols are checked too, by `Symbols::check`. The same function checks the symbols in the retain file:

- Types only refer to types before them and are at most 32 deep. Every type has at least 1 byte, and at most 16 MiB.
- Names are names, and unique without case. A name starts with `$` exactly when the member is hidden.
- The PROGRAM is the last root, and nothing else is one.
- Every variable lies in the data area, or is an elementary type at an address that exists. Only a BOOL there is a bit.
- No two variables, members or elements share a byte. So there are never more values than bytes. Without this, 32 structures in each other, each with two members at the same place, would make a list of variables with 4 billion entries from a file of 2 KB.

## 7. Steps and scan time

- The VM counts down from `steps_per_scan`. Each instruction takes 1. Below 0 the program stops with F0004.
- Instructions that do more work take more, so that one step never takes much longer than a few nanoseconds:

| Instruction | Steps |
|---|---|
| `COPY`, `ZERO` | 1 + length / 64 |
| `STR_FIND x y` | 8 + x * y / 64 |
| other string instructions, except `STR_LEN` | 8 + the sum of the maximum lengths / 16 |
| text to number and back | 64 |
| SQRT | 2 |
| other functions of `libm` | 16 |
| `CASE` | 4 |
| `BLOCK`, `ALARM` | 4 |

- The cost only depends on the instruction, not on the data. The verifier calculates none of it.
- The default of 1,000,000 steps takes about 2 ms. So with the default an endless loop ends in FAULT before the watchdog, which waits at least 20 ms. A project that allows many more steps can't count on that: 100,000,000 steps take about 0.2 s, and then the watchdog ends the scan.
- Around the program, the scan has fixed work: 176 bytes of inputs and outputs, at most 16 requests, at most one online change (section 9) and at most one copy of the data for readers (section 10).

## 8. Speed

**Target:** 10,000 statements in 500 microseconds on a normal PC, so 50 ns for a statement (gate 3).

Measured in step B5 with `cargo bench -p plc-vm`, on a laptop with a Core Ultra 7 155H in a container, with other work on the PC. These are microseconds for 10,000 statements, the best and the median of 2,000 scans:

| Program | Best | Median | Steps for a statement |
|---|---|---|---|
| `a := b + c;` with DINT | 68 | 81 | 4 |
| `q := (a OR q) AND NOT b;` | 93 | 120 | 7 |
| `r := a * 0.5 + b;` with REAL | 136 | 159 | 6 |
| IF with ELSE | 49 | 55 | 3 |
| `a[i] := a[i] + i;` in a FOR | 262 | 319 | 16 |
| CASE with 100 labels | 253 | 278 | 4 |
| calls of a block in an array, with a `TON` | 105 | 128 | 7 |
| `s := CONCAT(t, 'abc');` | 123 | 157 | 21 |
| a mix of these | 111 | 131 | 5 |

So the mix takes about a quarter of the target, and a step 1.5 to 2.5 ns. The branches in these programs go the same way in each scan, which is easier for the processor than a real machine.

Measured in step J1 with `cargo bench -p plc-lang`, on the same laptop: a program as people write it, from the compiler. It has DINT, INT, REAL and BOOL calculations, IF, CASE, FOR over an array, blocks with a timer in an array, bits, scaling and strings.

| | Median |
|---|---|
| scan of 10,000 statements (54,000 instructions) | 165 microseconds |
| reading and checking the text (9,000 lines, 280 KB) | 14 ms |
| `compile`, all of it with the verifier | 17 ms |
| writing the `.plcb` file and reading it back | 3 ms |
| scan that calls 5,000 alarms, each with its condition | 123 microseconds |
| `Alarms::list` of those, with the paths | 0.3 ms |

| Choice | Effect |
|---|---|
| Instructions of 8 bytes, decoded at load | 80,000 instructions are 640 KB and are read in order |
| Types proven before | no tags, no checks while running |
| Fixed addresses | a variable is one instruction, without a base or a frame |
| Stack index cut with `& 2047` | no bounds check and no `unsafe` |
| `CASE` with a search in a sorted table | a sequence with 100 steps takes about 7 comparisons |
| No copying of inputs of functions, except strings and structures | |

`cargo bench` in `plc-vm` measures programs of 10,000 statements: assignments, REAL calculations, IF, FOR over an array, and block calls. The target isn't missed, so none of this is built. If it is one day, do this in order, and measure after each: give `LOAD` and `STORE` of BOOL, INT, DINT and REAL their own `Op`; join `LOAD, LOAD, op`; join `CMP, JUMP_F`. These change the instructions only. No design in this file depends on them.

## 9. Online change

### Handing over a program

A program has any size, and needs memory that the scan can write. So a `Box` goes in and a `Box` comes back. In the scan nothing is allocated, freed or copied, except the values of the variables.

```rust
pub struct Change {
    pub machine: Machine,                  // new, with start values
    pub plan: CopyPlan,
    pub from: u32, pub generation: u32,    // the program the plan is made for, and the new number
    pub copies: Writer<Snapshot>,          // buffers for readers, section 10
}
// plc-rt::spsc_channel, both with room for 4
to_scan: Box<Change>      from_scan: (Box<Change>, bool)   // false: refused
```

Every program that is loaded gets the next `generation`. The CRC isn't enough, because the same file can be loaded twice.

Outside the scan, in `Desk::change`, one at a time:

1. `decode`, which verifies.
2. `Machine::new`. It writes every page of its memory, so the scan never waits for a page.
3. Make the plan from the symbols of the active and the new program.
4. Send the `Box`.

In the scan, at its start, after the requests and before the program:

5. Take the `Box`, if there is one. When `from` isn't the active generation, send it back as refused.
6. `new.take_over(&old, &plan)`: copy each range from the old memory to the new, and with them the program time and `started`. Without `started`, the first scan of the new program would not add its scan time, and every running timer would lose one scan (R-14.2.4).
7. Exchange the machine and the buffers for readers in the `Box` with the active ones, and set the active generation.
8. Send the `Box`, now with the old machine, back.
9. In RUN, run the new program in this same scan.

Outside again:

10. Take the old `Box` and free it. Replace the active symbols. Log what was kept, new and lost.

`Desk::plan` does step 3 only: `POST /api/program/plan` and `plcctl deploy --plan` show the report without a change. The PLC makes this plan, and not `plcctl`, because it has the symbols of the program that really runs. So nothing has to be sent back, and the plan is the one that the change would use.

**No value gets lost**, because the copy is made in the scan thread, between the last instruction of the old program and the first of the new one. Nobody else writes that memory: writes from the API are requests that the scan itself carries out.

**The text of a fault** needs the program that failed. A repaired program is accepted in FAULT, so the fault carries its generation, and the service keeps the program of before and the text once somebody has asked for it.

**When the scan doesn't answer in time**, the request gives 503, and the change may still happen later. The service keeps the new symbols and the reader of the new buffers as "sent". Each read looks at the generation in the frame and takes the symbols that belong to it. A next change gets 409 until the first `Box` has come back. So at most one is on its way and the channel back always has room. Should it still be full, the scan keeps the `Box` in a field and tries again in the next scan. It never drops one.

When the scan ends, everything that is left is dropped after the bus has stopped, outside the timed part.

### The plan

```rust
pub struct CopyPlan { pub ranges: Box<[CopyRange]> }                  // CopyRange { from: u32, to: u32, len: u32 }
pub struct ChangeReport { pub kept: usize, pub new: Vec<String>, pub lost: Vec<String>, pub retyped: Vec<Retyped>, pub left_out: usize }
pub fn plan(old: &Symbols, new: &Symbols, only: Filter) -> Result<(CopyPlan, ChangeReport), PlanTooLarge>;
```

- It compares both trees of symbols from the top by R-14.1.1. Two parts with the same type and the same layout give one range, with gaps and hidden members. Otherwise it goes one level down.
- Ranges that follow each other in both programs are joined. For an array of structures the ranges of one element are made once and repeated.
- Inputs and outputs aren't in the plan. `scan` copies them from the process image.
- The report names the highest level that is new or lost: `Main.pump`, not each member. Elements of an array are together: `Main.a[6..7]`, `Main.m[1..4].Speed`. `kept` counts values. A list stops at 10,000 names, and `left_out` counts the others.
- A variable with `AT` isn't in the plan, and not in the report as kept, new or lost, because it has no value of its own. When a variable gets or loses its `AT`, the one with a value is lost or new.
- Hidden members are kept only when all members of that block are the same. A half timer would jump.
- Elements whose type hasn't changed are copied together with the gaps between them, so a row is one range.
- At most 16,384 ranges. Above that, the change is refused with 409 and the advice to restart.

**Time in the scan.** The limits are the memory limit and the number of ranges. Measured: 1 MiB in one range takes about 25 microseconds, and 16,384 ranges of 64 bytes about 55 microseconds. That is with both memories in the cache of the processor. A new program isn't, so expect some times more. When that makes a scan too long, it counts as an overrun and nothing else.

### Requests with an old address

A write carries the generation for which its address was made. The scan refuses it when that isn't the active one, and the service tries once more with the new symbols.

```rust
Command::Write { generation: u32, offset: u32, len: u8, bytes: [u8; 255] }    // a STRING takes up to 255
```

`Command` stays `Copy`. The queue of 64 takes about 17 KB.

### Retained variables

The retain file, version 3, holds the name of the project, the symbols of the program that wrote it, the program time, and the bytes of the retained ranges. At start, `plan` with `Filter::Retained` on both sides gives the ranges to copy into the new machine. So a restart and an online change follow the same rules (R-3.5.3), with one piece of code. The program time and the hidden times in timers change in every scan. So the comparison "did something change since the last save" leaves both out: these members have the flag `clock`. When something else changed, everything is written together, so the times in one file always belong to each other. Other symbols are a reason to write too. When only the times changed, they are written once a minute, on `stop` and at the end. The plan has no limit on its ranges here, because nobody waits for the copy. Files of another version are refused with a `WARN` event, and start values are used. A file with values that would be lost is kept under another name before it is overwritten; [phase-1.md](phase-1.md) says when.

## 10. Symbols and values

```rust
pub struct Symbols { pub types: Vec<TypeDef>, pub roots: Vec<Symbol> }     // global variables and the PROGRAM
pub struct Symbol { pub name: String, pub ty: TypeId, pub place: Place, pub flags: Flags }
pub enum Place { Byte(u32), Bit(u32, u8) }                                 // Bit only for AT %IX and %QX
pub enum TypeDef {
    Elementary(Elementary),
    Text { max: u8 },
    Enumeration { name: String, values: Vec<(String, i16)> },
    Structure { name: String, kind: Kind, size: u32, members: Vec<Symbol> },   // Kind: Structure, Block, Program
    Array { bounds: Vec<(i32, i32)>, element: TypeId, stride: u32 },
}
pub struct Flags { pub retain: bool, pub input: bool, pub output: bool, pub hidden: bool, pub clock: bool }
impl Symbols {
    pub fn find(&self, path: &str) -> Option<Leaf>;                        // Leaf: type, place, flags
    pub fn leaves(&self, prefix: &str) -> impl Iterator<Item = (String, Leaf)>;
    pub fn read(&self, leaf: &Leaf, data: &[u8]) -> Option<Value>;
}
pub enum Value { Bool(bool), Int(i64), Uint(u64), Real(f32), Lreal(f64), Time(i64), Text(Vec<u8>), Enumeration(i16) }
impl Value {
    pub fn read(ty: &TypeDef, bytes: &[u8]) -> Option<Value>;
    pub fn to_bytes(&self, ty: &TypeDef) -> Option<Vec<u8>>;               // None: not a value of this type
}
```

- The PROGRAM is a structure at address 0 with size 0, so the places of its members are full addresses.
- `retain` stands only where RETAIN was declared. It holds for everything inside, without a flag there. Inside other structures, `Byte` counts from the start of the structure.
- Paths are those of R-3.6.1 to R-3.6.4. Hidden members have no path. They are only there for copying.
- `find` also finds structures, arrays and instances, and `retain` in a `Leaf` counts what is around it. `leaves` only gives values, one by one.
- The table has one entry for each declaration, not for each element. An array of 100,000 elements costs one entry.

| User | How it uses the symbols |
|---|---|
| monitoring, API, OPC UA, scenario files | `find` and `leaves`, then reads the bytes at the place |
| trace of variables (PLAN 6.5) | a list of places, chosen outside the scan; the scan copies these bytes |
| retained variables | leaves and parts with `retain`, as ranges |
| online change | both tables, for the plan |
| fault text | from an address to the path of the instance |

### Reading values

`Frame` stays small and `Copy`, and is published in every scan as today. It loses `vars`, and gets `ProgramFrame { turn, generation, data_turn }`: the number of this look at the requests, the active program, and the turn of the last copy of the data. A turn is a scan, or a look at the requests while no scan runs. The cycle can't be used here, because it stands still while the bus is stopped, and variables can be read and written then too.

The data itself goes through a triple buffer. Each of its three buffers has a turn, a cycle, the program time and a `Box<[u8]>` of the size of the data. They are made outside the scan together with the `Machine` and hold the start values, so there is always something to read and the scan never waits for a page. The scan writes straight into its free buffer with `Writer::write_with`. The buffers belong to one program, so its generation tells which symbols fit.

The scan makes a copy at the end of a turn when

- a reader asked for one since the last copy (one `AtomicBool`), the last one for a reader was at least 10 ms and 50 times the time of a copy ago, and the scan before wasn't too late,
- the program is new in this turn, because its buffers still have the start values,
- the state leaves RUN, or a run of the engine ends (`PlcProgram::on_engine_end`). So the last values are always there, also for saving.

**What a copy costs.** Each copy is of all variables, also when somebody asks for one of them, or when only a few are retained. Saving asks for one every 5 s, when the program has retained variables, and OPC UA for 20 in each second. It is one copy of memory at the end of a scan. Measured in the release build on the laptop of section 8, as the time of a whole scan: 0.12 ms with 1 MB of variables, which is the default limit, and 1.3 ms with 16 MB, at most 2.5 ms. All readers share a copy, and copying takes about 2 % of the time at most, so reading can make a scan late but can't stop the PLC. When it becomes too long for a scan, copy only the retained ranges for saving, or a part in each scan.

The inputs and outputs in the copy come from the process image, because the `Machine` only gets them in a scan. So a variable with `AT` is right in every state.

A reader looks at the turn of the newest frame, sets the flag, waits for a frame with a higher `data_turn`, and reads the buffer. So a value that was written before the question is always in it. When the process stops or the scan thread is gone, it reads the last copy without waiting. When the scan thread broke off in the turn of an online change, before the first copy of the new program, the values are gone: reading gives 409, and nothing is saved over the last file. When the scan doesn't answer, reading gives 503: an old value must never look like a new one. Only one thread at a time reads the buffers; `Desk` keeps them behind a lock, and never holds it while it waits.

### `/api/variables`

```text
GET /api/variables?prefix=Main.pumps&offset=0&limit=1000
{"total": 2310, "variables": [
  {"name": "Main.pumps[1].Run", "type": "BOOL", "value": true, "retain": false}, ...]}
```

- The list has only variables of an elementary type, STRING or enumeration, each with its full path, in the order of declaration. Structures, arrays and instances appear as their members and elements.
- `prefix` is a path. It gives that variable, or everything inside it. `limit` is 1,000 by default and at most 10,000. `total` counts everything under `prefix`, so a client sees when there is more. An answer has about 2 MiB of names and values at most, so it can have fewer variables than `limit`.
- `GET` and `PUT /api/variables/{path}` take one variable from this list. A path to a structure, array or instance gives 400. `[`, `]` and `,` may be percent-encoded.
- A variable with `AT` can be read. Writing it gives 409: use a force or a simulated input.

| Type | JSON |
|---|---|
| BOOL | `true`, `false` |
| integers and bit strings up to 32 bits | number |
| LINT, ULINT, LWORD | text with decimal digits, because JSON readers lose digits above 2^53. A number is accepted too |
| REAL, LREAL | number with the shortest digits that read back; NaN and infinity are `null` and can't be written |
| TIME | text such as `"T#1m30s500ms"`, `"T#-5ms"`, `"T#0s"`: all parts that aren't 0. Every literal of R-1.5.1 to R-1.5.7 can be written |
| STRING | text; byte `n` is character U+00`n`. A text that is too long or has other characters is refused with 400 |
| enumeration | text, the name of the value: `"Auto"`. Another name is refused with 400 |

Scenario files use the same paths and the same forms of values.

### Addresses outside the program

Forces, simulated inputs, scenario files and `tags.toml` don't know types. They accept exactly the points of R-10.4.2, and nothing else:

| Address | Value |
|---|---|
| `%IX0.0` to `%IX7.7`, `%QX0.0` to `%QX7.7` | `true`, `false` |
| `%IW64`, `%IW66` to `%IW78`, and the same for `%QW` | whole number from -32768 to 32767 |
| `%ID80`, `%ID84`, `%ID88`, `%ID92` | whole number from -2147483648 to 2147483647 |

So words have a sign here, although `%IW64` in a program is a WORD. Another address, such as `%IB0` or `%IW65`, gives 404 or an error in the file.

## 11. Tests and rules

- A test that proves a rule has a comment on the line above `#[test]`, with one or more numbers:

```rust
// R-6.3.3, R-6.4.2
#[test]
fn a_product_wraps_in_the_type_of_its_operands() {
```

- `cargo xtask rules` reads the rules from `docs/language.md`: a number in bold at the start of a line, list item or table row. It reads the comments in all `.rs` files under `crates/`. It fails when
  - a rule has no test and isn't in `docs/rules-pending.txt`,
  - a rule in that file has a test,
  - a comment names a rule that doesn't exist, or stands above a test with `#[ignore]` or above something else,
  - two rules have the same number,
  - the codes in chapter 13 and in `plc_lang::diag` differ, except the retired ones and those of the project files.
- `rules-pending.txt` starts with all rules, one on each line. So the tree is green from the first step, and each change takes out the rules it proves. Gate 3 needs an empty file.
- The step only finds a missing test, not a bad one. A review compares the test with the text of the rule.
- Rule tests that compile and run are in `crates/plc-lang/tests/rules/`, one file for each chapter. A helper compiles a text, runs scans with given inputs and gives values by path. Rules about the runtime (R-3.5.1, R-9.1.3, R-11.1.1, chapter 14) are tested in `plc-runtime` or `plc-vm`, those about files in `plc-project` or `plc-cli`.
- The results in language.md, in tables and examples, are in the tests exactly as they stand there.
- `tests/compare/constants.rs` makes random programs of constants and types that need each other. It knows itself what every statement must give, and which one error a program with one mistake must have, in several orders and files. The comparison with the second interpreter can't find what the checker loses, because both read the checked tree.
- `tests/front_end_random.rs` leaves out and doubles every word of two programs: that must give an error or another syntax tree, so the parser passes over nothing.
- `crates/plc-lang/tests/tables/` has more than a thousand results that people worked out by hand from language.md, most of them from an independent review. The form is explained in its `main.rs`. When one of them differs, first read the rule: change the table only when the rule says so, not because the compiler does. `generated` has programs with the results that generators in Python worked out on their own; `main.rs` tells how to make more. Every source there is also written back from its syntax tree, and must have the same tokens. Every program there also runs with its parts and declarations in other orders, and random constant expressions are compared with the running program.
- **A second interpreter.** `crates/plc-lang/tests/compare/` makes random valid programs with every kind of statement, expression, call and type, and runs them in two ways: compiled in the VM, and by walking the checked tree with a simple interpreter that knows no addresses and uses nothing of the VM. Each statement runs alone in a scan. After each scan all variables, the outputs and the message of an error must be equal.
  - A test counts what the interpreter did and compares it with lists that follow from the tables of the language: every operator with every type, every conversion, every function. Every instruction must occur too.
  - Functions with a result change what the expression around them reads. Without them, the comparison missed mistakes in the order of evaluation that were put into the emitter on purpose.
  - The checked tree is the same for both, so this doesn't test the checker. The rule tests do.
  - `SEED=7` shows one program, `PROGRAMS=100000` makes the test longer.
- Also beside the rules: random text into the compiler, changed `.plcb` files, no allocation in `scan` and in the takeover, and the same programs through other compilers (PLAN 3.13, 3.14).

## 12. Differences from the phase 1 contract

The switch (section 13) has made these changes, and [phase-1.md](phase-1.md) has them.

| Phase 1 | Phase 3 |
|---|---|
| `main.st` without a PROGRAM | all `.st` files under `src/`, with one PROGRAM |
| INT and DINT are the same, 32 bits; REAL has 64 bits | INT 16, DINT 32, REAL 32, LREAL 64 bits |
| INT results stop at the limits | they wrap around (R-6.4.2) |
| division by zero gives 0 | F0002 for integers (PLAN 2.3, 3.10), infinity or NaN for reals |
| REAL assigned to INT rounds by itself | only with `REAL_TO_INT` |
| a byte order mark is refused | accepted at the start of a file |
| `TON(0, in, 20)`, block numbers, built-in `PID` | instances; a PID is a block in ST |
| `%IW2` is channel 2, `%ENC0` | bytes: `%IW68`, `%ID80` (R-10.4.2) |
| timers add the scan time at each call | the program time between two calls (R-9.1.4). The table of scans stays the same |
| variable `Count` in the API, scenarios and retain file | `Main.Count` |
| online change only with the same variables | by path, with a report |
| a program that passes `verify` can only stop on the step budget | F0001 to F0004 |
| `VmProgram`, `VarImage`, `VmState` are `Copy`; 512 instructions | section 5 |
| `/api/variables` is a list | an object with `total` and `variables` |
| request body up to 1 MiB | up to `memory_kib` plus 24 MiB for a program, one at a time; 1 MiB for `/mcp`; 16 KiB for the rest |
| `.plcb` and retain file version 1 | `.plcb` version 2 (3 since the alarms) and retain file version 3; others are refused with a clear message |

`Hysteresis`, `Pid`, `RTrig` and `FTrig` of `plc-core` had no user any more and are deleted. The edges are in `plc_vm::blocks`.

## 13. Order of building

All of this is built, except what the table says about J3. Each step left `cargo xtask ci` green. Until the switch, the new code stood in `plc_lang::v2` and `plc_vm::v2`, next to the old, and only tests used it. A is the agent for `plc-lang`, B the one for `plc-vm`.

| Step | Who | PLAN | Content | Ready when |
|---|---|---|---|---|
| 0 | one | 3.1 | `xtask rules` with the pending list. In `plc_vm::v2`: `op`, `program`, `symbols`, the layout of the standard blocks, `VmFault`, and the signatures of `Machine`. In `plc_lang::v2`: `SourceFile`, `Limits`, `Output`, `Diagnostic` with all codes | both crates compile. After this, a change of these types needs both agents |
| A1 | A | 3.2 | `source`, `lexer` | tokens give back the exact text of any file; chapter 1 |
| A2 | A | 3.2 | `ast`, `parser` | several errors from one file; random text gives no panic |
| A3 | A | 3.3 | `names`, `types`, `consts`, `stdlib`, declarations | all errors of chapters 2 to 4 |
| A4 | A | 3.3 | expressions, statements, calls, call graph | all errors of chapters 5 to 8 |
| B1 | B | 3.8, 3.9 | `verify`, and `Machine` with memory, jumps, calls, integers and BOOL | hand-made programs run; changed ones are refused |
| B2 | B | 3.8 | reals, `num`, `text`, `blocks` | exact results of chapters 5 and 9 on these functions; the timer table |
| B3 | B | 3.9, 3.10 | `artifact` version 2, `Lines`, fault texts | a file goes out and in unchanged; random bytes give no panic |
| B4 | B | 3.11, 3.12 | `find`, `leaves`, `plan`, `take_over` | chapter 14, with hand-made symbols |
| B5 | B | 3.15 | benchmark | the target of section 8 on hand-made programs |
| J1 | A, B | 3.4 to 3.7 | `layout`, `emit`: elementary types and statements first, then functions and blocks, then strings, structures and arrays. B tests, reviews, and prepares the runtime parts of J2 that can stand alone: `write_with`, `Change` | the rules of chapters 2 to 9 run |
| J2 | one | 3.18 in part | **the switch**, below | both examples and all tools use the new compiler |
| J3 | A, B | 3.12 | `plcctl deploy` shows the report and the remaining rules, both done in J2; more random tests | `rules-pending.txt` is empty |

A1 to A4 and B1 to B5 run at the same time.

**The switch** is one change, because half of it doesn't work:

- `plc-project`: reads `src/`, `[limits]`, and addresses by the new map. `Address` is one of the points of R-10.4.2 and tells its byte, bit and size.
- `plc-testing`: `Machine`, paths and values of all types.
- `plc-runtime`: `IoBytes`, `Change`, reading values, requests with a generation, retain file version 3, forces, simulated inputs and tags with the new addresses, fault texts, the API of section 10, MCP and OPC UA (a name for each variable of the list, up to 10,000). The library for OPC UA can't take a name away, so the server starts again when an online change adds, removes or retypes a variable.
- `plcctl`: paths, new values, the new answer of `/api/variables`. The web page follows in another change.
- Both examples move to the new language, with their tests, tags and address texts. The PID of one of them becomes a block in ST.
- The old compiler, VM, their tests and `v2` as a name go away. The files move one level up.
- `phase-1.md`, `README.md` and `AGENTS.md` get the changes of section 12.

After this the old dialect is gone, so what remains of PLAN 3.18 is done. The formatter (3.16) and the language server (3.17) can start after A4, because they only need `parse` and `check`.

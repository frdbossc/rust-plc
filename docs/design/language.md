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
| One flat memory | Inputs, outputs, variables and constants have fixed addresses. |
| Each open call has a frame in that memory | Parameters, results and temporary variables. Functions that are never open together share the memory, and one can be open twice (sections 14 to 16). The verifier proves how much all of them need. |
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
- Only POUs that the PROGRAM calls, directly or through others, get instructions and a frame. A block without an instance could be larger than the whole memory, which the verifier refuses.
- The emitter leaves out code that can't be reached, for example after `RETURN`, because the verifier refuses it. It keeps one flag for this, with the same meaning as in point 12 of section 6. The end of a loop is left out too when nothing leads to it.
- An expression is **plain** when it has no call of a user function and nothing that can fail: no variable index, and no integer division by something that isn't a constant.
- `AND` and `OR` on BOOL use `AND_B` and `OR_B` when the right side is plain, because nobody can see the difference. Otherwise they use `AND_JUMP` and `OR_JUMP`.
- Arguments are evaluated onto the stack and then stored from last to first. An argument is stored at once when all arguments after it are plain and don't read this instance. So a call with 100 simple inputs doesn't need 100 places on the stack. A `VAR_IN_OUT` can be another name for the instance or for one of its inputs. So when the instance or the variable that is read is one, the answer is "may read it".
- A string or structure that comes from the instance itself is copied to a hidden temporary variable first: in `b(p := b.q, q := b.p)` both get the old value of the other.
- The parameters and the result of a function are the start of its frame. They lie in the frame of the caller like a hidden temporary variable, from before the arguments are evaluated until the statement or value is done. A call that comes in between, also one in its own arguments, has its frame behind them. So no call changes the result of another one, or its outputs.
- The outputs of an instance are in the instance. When an index behind `=>` has a call of a user function, they are copied to hidden temporary variables straight after the call, because that function may call the instance again (R-8.1.6).
- A `VAR_IN_OUT` is found in the order of the source, and handed on with `REF_ARG` just before the call. With a variable index its address waits in a hidden reference.
- Arguments of a standard function are evaluated in the order of the parameters when all are plain. Otherwise, with names in another order, they go to hidden temporary variables in the order of the source first.
- For an instance or `VAR_IN_OUT` behind a variable index, the address goes into a reference of the caller first (R-8.2.5, R-8.4.8).
- A string, structure or array that a function gives back is used where it stands. A string, structure or array that is used as a value (so not for `VAR_IN_OUT`) is an address on the stack, so its value would be read later than R-6.9.1 to R-6.9.3 say. When something that is evaluated after it, and before it is used, has a call of a user function, the emitter first copies it to a hidden temporary variable. Example: in `CONCAT(s, G())`, where `G` writes the global `s`, the old `s` counts. The same holds for `s = G()`, `F(st, G())` and `a[G()] := st`. The result of a function needs no copy.
- `SEL` and `MUX` with strings copy all arguments to a hidden array, and the number is its index. So there is no jump.
- Bits of an element with a variable index need the address twice. It goes into a hidden reference.
- Each statement gives its hidden temporary variables and references back, and a value does so when it is on the stack. A FOR keeps its own during its body.
- The frame of the PROGRAM is always at the same place. At the end, when the length of the constants is known, its instructions get fixed addresses instead of those that count from the frame, because these are faster.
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
| frames | from `frames` to the end | for each open call: parameters, result, temporary variables and hidden ones; for a block only `VAR_TEMP` and hidden ones |

- Bytes 176 to 191 are not used. The inputs and outputs that don't exist (R-10.4.1) are there but the compiler never uses them.
- **Alignment.** A value of 1, 2, 4 or 8 bytes starts at a multiple of its size. A structure, block or array element has the alignment of its largest member, and its size is rounded up to that. Members stay in the order of declaration. BOOL is one byte, 0 or 1. Alignment is only for speed; no rule depends on it.
- **STRING[n]** takes `n + 1` bytes: the length, then the characters. What comes after the length isn't defined and never shown.
- **Enumerations** are an INT.
- **Instances** are structures. A block inside a block lies inside its memory. The standard blocks have a fixed layout in `plc-vm::blocks`, with their hidden members (last `CLK`, last program time) at the end or in gaps. A hidden member has a name that starts with `$`, so it can't meet a name of a program.
- **Retained variables** don't lie together, because a block can hold some (R-3.5.2). The symbols mark them. The code that saves them makes a list of byte ranges once.
- **References** for `VAR_IN_OUT` aren't in this memory. They are in a second list, `refs: Box<[u32]>`, which only `REF_SET` and `REF_ARG` can write. Each open call has its own part of it: first its `VAR_IN_OUT`, then the hidden ones of the compiler. Each has a fixed length that the verifier knows.
- The limit of R-12.2.1 counts all areas from byte 192.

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
| 07 | `CALL f by` | given → | runs function `f`, with its frame `by` bytes behind this one |
| 08 | `CALL_FB f by` | given, A(n) → | runs block `f` with this instance |
| 09 | `CALL_V m by` | given, A(1) → | looks up the block's function in family `m` and runs it; F0006, F0007 |
| 10 | `PUSH_B v` | → B | |
| 11 | `PUSH_I v` | → I | 32 bits, extended with the sign |
| 12 | `PUSH_I64 k` | → I | from the table of 64-bit numbers |
| 13 | `PUSH_F v` | → F | |
| 14 | `PUSH_D k` | → D | from the same table |
| 15 | `ADDR a` | → A(memory length - a) | |
| 16 | `ADDR_THIS o` | → A(instance size - o) | |
| 1C | `ADDR_FRAME o` | → A(window - o) | |
| 17 | `OFFSET o` | A(n) → A(n - o) | |
| 18 | `INDEX k` | A(n), I → A(m) | one dimension; F0001 |
| 19 | `REF_GET r` | → A(length of r) | |
| 1A | `REF_SET r` | A(n) → | |
| 1D | `REF_ARG r` | A(n) → given(n) | `VAR_IN_OUT` number `r` of the next call |
| 1E | `AS_BLOCK b` | A(n) → A(n) | puts the number `b` + 1 in the upper half; requires `n >= blocks[b].size` |
| 1F | `TO_REF` | A(1) → I | the address with its number as a value for a variable; F0005 when it isn't a variable of that type |
| 1B | `DROP` | x → | x is B, I, F or D |
| 20 | `LOAD t a` | → x | |
| 21 | `LOAD_THIS t o` | → x | in the current instance |
| 28 | `LOAD_FRAME t o` | → x | in the current frame |
| 22 | `LOAD_AT t` | A(n) → x | |
| 23 | `STORE t a` | x → | |
| 24 | `STORE_THIS t o` | x → | |
| 29 | `STORE_FRAME t o` | x → | |
| 2A | `DEREF k n` | I → A(n) | the address in a reference or interface; F0006 for `NULL`, F0005 when no variable that can be used as `k` stands there, or it is shorter than n |
| 2B | `CAST k` | I → I | the same when it can be used as `k`, otherwise `NULL` |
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

In the file an instruction is its code (1 byte) and its operands without gaps: `t`, `w`, `c`, `u`, `m`, `n`, `b`, `d`, `s`, `x`, `y` and a BOOL take 1 byte, `k`, `f` and `r` 2 bytes, except the table number of `PUSH_I64` and `PUSH_D`, which takes 4, as do `a`, `o`, `by`, `len`, `to` and the values of `PUSH_I` and `PUSH_F`. `to` is the number of an instruction, not a byte. A program that needs more than 65,536 functions, references or entries in the tables of `INDEX` or `CASE` is refused with E0601.

### Calls

```rust
pub struct Function {
    pub name: String, pub start: u32, pub end: u32,
    pub this_size: u32,          // 0: not a block
    pub window: u32,             // bytes that it uses from the start of its frame on
    pub in_outs: u32,            // how many of `refs` are VAR_IN_OUT; they come first
    pub refs: Box<[u32]>,        // length of each reference
}
```

- The functions stand in the file in such an order that each one only calls functions before it. The PROGRAM is the last.
- An open call is `this`, the start of its frame, and its part of the references. `CALL` saves these and the next instruction in a list of 32, moves the frame by `by` bytes and the references behind those of the caller, and goes to `start`. `RET` takes them back. No call checks anything: all of it is proven (section 6).
- Arguments don't stay on the stack during a call. The caller writes the inputs of a function to the start of its frame, which is `by` bytes behind its own, the inputs of a block into the instance, and the `VAR_IN_OUT` with `REF_ARG`. It reads the result and outputs after the call from the same places.
- `CALL` sets the hidden references of `f` to 0. Another function may have left an address with less memory behind it there. Most functions have none.
- A block reaches its variables with `LOAD_THIS` and `STORE_THIS`, a `VAR_IN_OUT` with `REF_GET`, its temporary variables with `LOAD_FRAME` and `STORE_FRAME`, and everything else with fixed addresses.
- The code of a function starts with setting its result, outputs and temporary variables to their start values: one `ZERO` for all of them when any starts with 0, and then the others, with `COPY` from the constants or `PUSH` and `STORE`. Inputs that a call leaves out are written by the caller.

Example, with `m : ARRAY[1..4] OF Motor;` in the PROGRAM at address 200, `Motor` 24 bytes, its input `On` at offset 0 and output `Busy` at 1, and `i : INT` at 192. `m[i](On := %IX0.2);` becomes:

```text
ADDR 200;  LOAD I16 192;  INDEX 0        table 0: low 1, count 4, stride 24
REF_SET 0
LOAD U8 0;  BIT_GET 2                    the argument
REF_GET 0;  STORE_AT BOOL
REF_GET 0;  CALL_FB 0 0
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
    pub memory_len: u32, pub data_end: u32, pub frames: u32,
    pub ref_places: u32,                // the most references that all open calls have together
    pub code: Box<[Op]>, pub functions: Box<[Function]>,
    pub numbers: Box<[u64]>, pub indexes: Box<[IndexTable]>, pub cases: Box<[CaseTable]>,
    pub image: Box<[u8]>,               // start values: the memory from byte 192 up to the frames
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

### The `.plcb` file, version 8

Little-endian. `PLCB`, version (2 bytes, currently 8: v5 added multi-task `scan_us`, `steps_per_slice`, `marks`, and `tasks`; v6 added `blocks` and `families` for virtual dispatch; v7 added `extends`, which block extends which, by name; v8 added references and interfaces to the types, and the list `numbered` to the symbols), source hash (32), then the parts of `Program`, `Symbols`, `Lines` and `Alarms` in the order above, each list with its number of items (4 bytes) first, and a CRC-32 of everything before it at the end.

`decode` first checks the magic, version and CRC. It checks each number of items against the bytes that are left, and a list grows with what is really there. What has few bytes in the file and many in memory has its own limit: 1,000,000 instructions, 65,536 types, 250,000 names in the symbols (R-12.1.9), 5,000 declarations of alarms, and 65,536 entries in each table. So the largest file that the HTTP API takes, 64 MiB, needs a few times its length and not more, whatever is in it. Only the memory of the `Machine` is larger, with its own limit of 16 MiB. It checks everything in section 6 before it returns, and it never panics. Bytes that are left at the end are refused too, so a file has one form. The source hash is the SHA-256 of, for each file in order of path: the length of the path and the path, the length of the text and the text. Lengths have 8 bytes. In the text CR LF counts as LF, so the same commit makes the same file on Windows and Linux. Nothing else in the file depends on line ends: it has line numbers, no positions, and no text can hold a line end (R-1.1.4).

## 6. Verification

`decode` refuses a program unless all of this holds. The checks go through the code once, from the first to the last instruction, without repeating anything.

**Tables**

1. The functions lie one after the other and cover the code. The PROGRAM is the last, isn't a block and has no `VAR_IN_OUT`.
2. Every reference has a length from 1 to `memory_len`. So the start value 0 of a reference is a valid address. A function has at least as many references as `VAR_IN_OUT`, and a window that isn't larger than the memory.
3. `count` and `stride` are 1 or more, and `count * stride` is at most `memory_len`, calculated in 64 bits. `low + count - 1` fits DINT.
4. The ranges of a `CASE` are sorted and don't overlap.
5. `192 <= data_end <= 192 + length of image <= frames <= memory_len <= 192 + 16 MiB`. The step limit and the number of instructions and entries are inside their limits, an instance isn't larger than the memory, and the names of the functions are names (R-1.3.1).

**Code**, for each function, with the list of types on the stack, which starts empty:

6. Each instruction finds the types it needs, and the stack never has more than 64 places.
7. `LOAD t a`, `STORE t a`: `a + size(t)` is at most `memory_len`. `ADDR a`: `a` is less than `memory_len`. With `THIS` the same holds for `o` and `this_size`, so these are refused in a function that isn't a block, and with `FRAME` for `o` and `window`.
8. `LOAD_AT`, `STORE_AT`, `COPY`, `ZERO`: the size is at most `n` of the address. String instructions: the maximum length plus 1 is at most `n`. `BLOCK`: the size of the block is at most `n`.
9. `OFFSET o`: `o` is less than `n`. `INDEX`: `count * stride` is at most `n`, and the result has `m = n - (count - 1) * stride`. `REF_SET r`: the length of `r` is at most `n`.
10. `CALL f by` and `CALL_FB f by`: `f` is lower than the number of this function. So there is no recursion, and what `f` needs is known. The depth of each function is one more than the highest of those it calls, and at most 32. `CALL` needs a function, `CALL_FB` a block with `this_size` at most `n`.
11. A jump stays inside the function. A jump forward stores the types on the stack for its target; all ways to a target must have the same types. A jump back goes to an instruction where the stack was empty, and is only allowed when it is empty now. `AND_JUMP`, `OR_JUMP` and `CASE` only jump forward. Each `CASE` has its own table: with one table of 1,000,000 ranges for 300,000 of them, there would be 300,000,000,000 jumps to check.
12. After `RET`, `JUMP` and `CASE`, the next instruction must be the target of an earlier jump. So there is no code that can't be reached.
13. At `RET` the stack is empty. The function doesn't run past its end.
14. `REF_ARG r` puts "given, with `n` bytes" on the list of types. The real stack has nothing there. `r` is the number that are given already. A call takes exactly its `VAR_IN_OUT` from the list, each long enough, and no other may be left. So points 11 and 13 also hold for a call that is half prepared: no jump leads into it or around a part of it.

**At the end**

15. What a function needs of the frames is its window, or `by` plus what `f` needs for each of its calls, whichever is the most. For the PROGRAM that is at most `memory_len - frames`. In the same way its references with those of the calls are at most `ref_places`.

**What this proves.** Every type on the stack is right. Every access is inside the memory. The stack needs at most 32 times 64 places, the call list 32, and the frames and references of all open calls fit. So a scan can only end by `RET`, or by F0001 to F0004, and by what the VM checks when it runs: F0006 and F0007 (sections 16 and 17).

**What it doesn't prove.** That the compiler chose the right address inside the memory, that an `I` is in the range of its type, or that `written` is complete. A mistake there gives a wrong value in this program, never something outside it. The tests of the rules and the comparison with other compilers (PLAN 3.13) are for that.

The VM is safe Rust. It reads memory with `get`, and the stack with an index that is cut to 2047. When something is impossible after verification and still happens, the answer is F0005, not a panic. Tests change bytes of valid files and check that `decode` refuses them or that the program runs without F0005 and without a panic.

Symbols are checked too, by `Symbols::check`. The same function checks the symbols in the retain file:

- Types only refer to types before them and are at most 32 deep. Only `REF_TO` can name a structure or block behind it. There are at most 4,096 references and interfaces.
- `numbered` has each type once, with itself in its list. `decode` also checks that it says the same as `Program.blocks`. Every type has at least 1 byte, and at most 16 MiB.
- Names are names, and unique without case. A name starts with `$` exactly when the member is hidden.
- The PROGRAM is the last root, and nothing else is one.
- Every variable lies in the data area, or is an elementary type at an address that exists. Only a BOOL there is a bit.
- No two variables, members or elements share a byte. So there are never more values than bytes. Without this, 32 structures in each other, each with two members at the same place, would make a list of variables with 4 billion entries from a file of 2 KB.

## 7. Steps and scan time

- The VM counts down from `steps_per_scan`. Each instruction takes 1. Below 0 the program stops with F0004.
- The steps and the number of values on the stack are in one variable, the steps from bit 12 on. Every instruction changes both. As two variables they don't both get a register, and then each instruction waits until the one before has stored the steps.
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
| Fixed addresses, also in the frame of the PROGRAM | a variable is one instruction, without a base |
| What only calls need is in memory (`run::Call`) | the loop has enough registers for what every instruction needs |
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
6. `new.take_over(&old, &mut plan)`: copy each range from the old memory to the new, and with them the program time and `started`. Without `started`, the first scan of the new program would not add its scan time, and every running timer would lose one scan (R-14.2.4).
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
pub struct CopyPlan { pub ranges: Box<[CopyRange]>, pub links: LinkPlan }   // CopyRange { from: u32, to: u32, len: u32 }; LinkPlan: section 17
pub struct ChangeReport { pub kept: usize, pub new: Vec<String>, pub lost: Vec<String>, pub retyped: Vec<Retyped>, pub cleared: Vec<String>, pub left_out: usize }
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

The retain file, version 4, holds the name of the project, the symbols of the program that wrote it, the program time, and the bytes of the retained ranges. At start, `plan` with `Filter::Retained` on both sides gives the ranges to copy into the new machine. So a restart and an online change follow the same rules (R-3.5.3), with one piece of code. The program time and the hidden times in timers change in every scan. So the comparison "did something change since the last save" leaves both out: these members have the flag `clock`. When something else changed, everything is written together, so the times in one file always belong to each other. Other symbols are a reason to write too. When only the times changed, they are written once a minute, on `stop` and at the end. The plan has no limit on its ranges here, because nobody waits for the copy. Version 3, which had no list of numbers, is still read. Files of another version are refused with a `WARN` event, and start values are used. A file with values that would be lost is kept under another name before it is overwritten; [phase-1.md](phase-1.md) says when.

## 10. Symbols and values

```rust
pub struct Symbols { pub types: Vec<TypeDef>, pub roots: Vec<Symbol>, pub numbered: Vec<Numbered> }     // roots: global variables and the PROGRAM
pub struct Symbol { pub name: String, pub ty: TypeId, pub place: Place, pub flags: Flags }
pub enum Place { Byte(u32), Bit(u32, u8) }                                 // Bit only for AT %IX and %QX
pub enum TypeDef {
    Elementary(Elementary),
    Text { max: u8 },
    Enumeration { name: String, values: Vec<(String, i16)> },
    Structure { name: String, kind: Kind, size: u32, members: Vec<Symbol> },   // Kind: Structure, Block, Program
    Array { bounds: Vec<(i32, i32)>, element: TypeId, stride: u32 },
    Reference { to: TypeId },
    Interface { name: String },
}
pub struct Flags { pub retain: bool, pub input: bool, pub output: bool, pub hidden: bool, pub clock: bool }
impl Symbols {
    pub fn find(&self, path: &str) -> Option<Leaf>;                        // Leaf: type, place, flags
    pub fn leaves(&self, prefix: &str) -> impl Iterator<Item = (String, Leaf)>;
    pub fn read(&self, leaf: &Leaf, data: &[u8]) -> Option<Value>;
}
pub enum Value { Bool(bool), Int(i64), Uint(u64), Real(f32), Lreal(f64), Time(i64), Text(Vec<u8>), Enumeration(i16), Path(Option<String>) }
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
| `.plcb` and retain file version 1 | `.plcb` version 2 (3 since the alarms, 4 since the frames) and retain file version 3; others are refused with a clear message |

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

## 14. The full language: frames

Sections 14 to 21 are the design for chapters 16 to 20 of language.md. Each step of section 20 moves its part to the sections above when it is done. Frames are built (step 1.1): sections 3 to 6 describe them. The rest isn't.

Three of the new features needed the same thing first.

- A slow task can be put aside inside a FUNCTION, and then the fast task calls the same one.
- A method can come back to itself on another instance.
- Both would have written over the parameters and temporary variables of the first call, because each POU had one fixed work area.

| Choice | For | Against |
|---|---|---|
| Refuse calls that come back, and compile each POU once for each task | no change in the VM | forbids a chain of devices and a tree, which people build with interfaces; twice the code; the compiler has to guess what an interface can reach |
| Save and restore the work area when that happens | fixed addresses stay | copying in the scan, and a rule for when it is needed |
| **Frames: each open call has its own piece of memory** | one rule for all three; less memory, because calls that are never open together share it | every POU changes once |

How a `VAR_IN_OUT` gets to the function was the hard part of the proof:

| Choice | For | Against |
|---|---|---|
| On the stack of values, and `CALL` takes them | nothing new to prove | 64 places, and R-12.1.10 allows 65,536 |
| In the frame, as an address | nothing special at all | everything can write a frame, so each use needs a check |
| **`REF_ARG` before the call, and the verifier keeps a list of what is given** | no limit, no check while running | one more kind of entry in the list of types |

What comes on top of this:

- **Tasks.** Each task has its own frames, references and stack of values. The PROGRAMs of a task start at the start of its frames, so they keep fixed addresses.
- **Calls that come back.** The compiler builds the graph of all calls, with every version that fits. Without a circle in it, the frames are as long as the longest way through it, and F0007 can't come. With a circle, `call_memory_kib` comes on top, and only `CALL_V` checks (section 16). A loop over fifty devices has no circle, so most programs with interfaces are proven too. The list of open calls and the stack of values get 128 calls in that case: 64 KB for each task.
- **`SUPER()`** passes the `VAR_IN_OUT` of the block on: `REF_GET` and `REF_ARG` for each. Those of `A` come first in `B`, so a call of the body through a reference finds them at the same places.
- An address in a frame can be passed as `VAR_IN_OUT`, because the frame of the caller is there during the whole call. It can't get into a reference, see section 17.

## 15. Tasks

### Which order, and who decides

| Choice | For | Against |
|---|---|---|
| One thread for each task | uses more cores | locks around the memory, or `unsafe`; an order that nobody can repeat in a test |
| A slow task runs for a time, by the clock | uses the scan better | another order in each run; tests of a project depend on the PC |
| **A slow task runs for a number of steps** | the same inputs give the same order, on every PC and in every test; the VM counts steps already | the slice has to be chosen; its default follows the scan time |

The counting costs nothing: the VM already takes one step off for each instruction and stops at 0. What is new is only what happens at 0.

### Putting a task aside

```rust
struct Task {                               // in Machine, made outside the scan
    stack: Box<[u64; 8192]>, callers: [Caller; 128], refs: Box<[u64]>,
    at: Registers,                          // pc, this, frame, places on the stack, open calls
    open: bool, started_in: u64, program: usize,
    now_ns: i64, image: [u8; 176], left_out: u32,
}
pub struct TaskInfo { name: String, every: u32, programs: Box<[u16]>, written: [u8; 80], frames: u32, refs: u32 }
```

- `run` gets the registers from the task, and gives them back when it stops. `this`, the frame and the references are in one record already (`run::Call`). The next instruction and the count of steps and values are variables of the loop.
- **Where it can stop.** The VM could stop after every instruction. Then `Count := Count + 1` could lose a count, and `IF Level > 10 AND Level < 20` could see two different levels. TwinCAT has exactly these problems, and Beckhoff warns about both. So a task stops only at a **mark**: the compiler marks the first instruction of each statement and of each pass of a loop, one bit for each instruction.
- When the steps are used up, `run` goes on in a second copy of the loop, which looks at the marks and stops at the next one. The loop has a type parameter for something that sees each instruction (`run::Hook`); the coverage of tests uses it. With another one that can also stop, this is the second copy. It has `steps_per_scan` as its own limit. The normal loop never reads the marks, so it doesn't get slower. A statement between two marks has no loop, so the rest is short, except for a copy of a very large array, which is one instruction anyway.
- Marks can't do harm in a made-up file: at a wrong one everything is saved all the same. Without marks the second loop ends with F0004.

| What a slow task sees of the variables of others | For | Against |
|---|---|---|
| A copy of its own, made at its start and written back at its end | no surprises at all | copies of everything in the scan; two writers give a riddle; nobody in the PLC world expects it |
| **The variables themselves, but never in the middle of a statement** | one sentence to explain; a structure goes over with one assignment | two statements can see two values |
| The variables, and locks | known from TwinCAT | waiting, forgotten locks, and a fast task that waits for a slow one |

**The trap that is left, and a warning for it.** A slow task that reads two parts of a shared structure in two statements can get them from two moments. A warning for every variable that is read twice would mostly be wrong: many projects have one large global structure with values that have nothing to do with each other, and reading two of them is fine. People would learn to ignore it.

But the program itself says when parts belong together: when the other task writes the variable with **one** assignment of the whole. Somebody who writes `LastStroke := Now;` hands something over. W0107 (R-16.3.6) only looks at those. It is wrong when the reader needs two parts that don't depend on each other, and then one more assignment ends it. What it doesn't see: a writer that fills the parts one by one, and everything behind a reference. The compiler knows all of this from the lists that W0106 needs, with the kind of access and a count for each statement, so it costs little to build.

### Inputs, outputs and time

- Bytes 0 to 175 of the memory are the inputs and outputs of the task that runs now. At the start of a run they are filled from the process image. When a task is put aside they go to its `image`, and come back later: 176 bytes, twice. When phase 4 brings a larger process image, this copy grows with it, and only the bytes that the task uses should go.
- At the end of a run, the bits in `written` of the task go to the process image, and no others. The compiler makes `written` for each task, and refuses a bit that is in two of them (E0314). A bit that no task writes is 0 (R-14.2.6).
- `NOW` gives `now_ns` of the task. A timer that two tasks call can see a time that isn't later than the last one; then no time has passed, as now.
- The clock for `UTC_NOW` and `LOCAL_NOW` comes in with the scan: UTC and the difference of the time zone. The runtime asks for the time zone outside the scan.

### The scan

```text
program time and clock
for each task, short every first:
    is it time?          no open run: start one. An open run: count it as left out
    every = 1 scan:      run to the end, with what is left of steps_per_scan
    otherwise:           run or go on, with what is left of the slice
    at the end of a run: send its outputs
```

A run that is open for more than 10 times `every`, and for at least 100 ms, gives F0008. Both are numbers of scans. `STOP`, a fault and the end of the engine set `open` to false, and nothing else has to be cleaned up.

- The watchdog and the overrun limit stay as they are, around the whole scan. The slice is a number of steps and not a time, so on a slow PC it can be too long. Then the scan overruns, and `/api/status` shows both the overruns and the time of the scan. A hung scan can still only be seen by the separate thread of phase 1.
- `/api/status` gets a list of the tasks: name, `every_ms`, starts, left out, and the longest run in scans and in steps. So the slice can be chosen with numbers.
- Alarms and the copy for readers stay at the end of the scan. A copy can show a slow task half way, between two statements.
- `plcctl test` runs the same code with the same slice, so a test sees the same order as the PLC.

### Online change

| Choice | For | Against |
|---|---|---|
| Find the same place in the new program | no waiting | nobody can prove it when the code around it has changed |
| Drop the open run, and start it again | at once | half of its work is done twice, or never |
| Finish the open runs, and start no new ones | each run has one program from its first to its last statement | a task of 10 ms stands still while one of 10 s finishes |
| **The same, but the slowest stops first** (R-16.7.1) | also that; each task stands still only for runs of faster ones | the change waits |

The `Box` stays in a field of the scan until no task is open. The question at each start is one comparison: is a slower task open? The wait is at most one run of each task, and F0008 ends an endless one. In STOP and FAULT no task is open, so there it is at once. The request answers 503 when it takes longer than its limit, with the known text: the change may still happen. `/api/status` says that one is waiting.

### The runtime (step 1.3)

Not built yet. This is what `plc-runtime`, `plc-testing` and `plcctl` need from steps 1.1 and 1.2, and what they do with it.

**What the VM has to offer.** `Machine` keeps the tasks. The runtime calls one function in each scan, as today.

```rust
impl Machine {
    pub fn scan(&mut self, dt_ns: u64, io: &mut IoBytes) -> Result<(), VmFault>;    // all tasks, as above
    pub fn drop_runs(&mut self);                 // R-16.6.2. The next scan is the first one again
    pub fn hold(&mut self, waits: bool);         // R-16.7.1: start no run behind a slower one
    pub fn is_open(&self) -> bool;               // any run
    pub fn slice_is_used_up(&self) -> bool;      // in the last scan
    pub fn tasks(&self) -> &[TaskState];         // at most 16, in the order of machine.toml
}
#[derive(Copy, Clone)]
pub struct TaskState { starts: u64, ends: u64, left_out: u64, open_scans: u32, longest_scans: u32, longest_steps: u64 }
```

- `Machine` counts the scans since the last START in a number of its own (`tick`). A task starts when `tick % every == 0`. `ScanContext::cycle` can't be used: it also counts scans in STOP. `take_over` takes `tick` along, `drop_runs` sets it to 0, and `restore` leaves it at 0.
- `VmFault` gets the number of the task. A FUNCTION can run in each task, so the place alone doesn't tell which one stopped. The message of R-11.1.2 then names it, and F0008 can say how long the run took.
- The stacks of all tasks are written once when the `Machine` is made. A piece of memory that is only reserved would be fetched by the first run of a slow task, in the scan.

**The scan.** `ProgramHost::step` does these things in this order. Only the marked ones are new.

1. Take the requests, and write variables.
2. *When the PLC isn't in RUN: `drop_runs`.* A START after a STOP always comes in a later turn, so one place is enough for that. After an error `scan` drops them itself, and `on_engine_end` does it when the bus stops.
3. *Exchange the program, or let the change wait.* `ScanProgram` gets a field for the change that waits, next to `held`. It is compared with the generation when it comes. While it waits, `hold(true)`.
4. `Machine::scan`, then a look at the alarms, then the copy for readers.

**Inputs and outputs.** After a scan, bytes 0 to 175 of `Machine::data()` belong to the task that ran last, and for a task that was put aside they are old. So nobody may read them. `ScanProgram::copy` puts the process image over them already. `plc-testing` reads a variable with an address from there, and has to read it from `IoBytes`.

**Status.** The states go into `ProgramFrame`, with each scan, and not into the copy of the variables: `/api/status` answers also when the scan doesn't.

```json
"tasks": [
  {"name": "press", "every_ms": 1, "starts": 48210, "ends": 48210, "left_out": 0, "open_ms": null,
   "longest_ms": 1, "longest_steps": 5120},
  {"name": "quality", "every_ms": 20, "starts": 2411, "ends": 2410, "left_out": 3, "open_ms": 7,
   "longest_ms": 43, "longest_steps": 4100231}],
"full_slice_us": 310,
"change": {"waits_for": ["quality"], "since_ms": 12}
```

- A project without `[[tasks]]` has one task with the name of the PROGRAM. So a client has one form to show.
- The numbers start again with each program and each START. Taking them along by name would mix the longest runs of two programs. Whoever makes a difference between two reads compares the generation first.
- `change` is `null` when none waits.
- `/metrics` gets `plc_task_left_out_total{task="quality"}` and `plc_task_longest_seconds`. A name of a task needs no escaping (R-16.1.4).

**Events.**

| Event | When |
|---|---|
| `WARN Tasks`: "quality: 3 starts left out since the last such message, because its run had not ended. Its longest run took 43 ms, and it starts every 20 ms" | at most one for all tasks in each `LATE_EVENT_INTERVAL`, as for overruns |
| `INFO Program`: "Online change to program ... waits for a run of quality" | once, when it waits longer than one scan |
| `FAULT 8` | F0008 |

A long run needs no event of its own. From the moment it is longer than `every_ms` it leaves out starts, and at ten times it is F0008.

**An online change that waits.**

- `PUT /api/program` waits for the scan for 3 periods and 1 second, then it answers 503. Until now this meant that something is wrong. With a task that takes 5 seconds it is normal. So while the change waits in the scan, the request waits with it, up to 8 seconds, because `plcctl` gives up after 10. After that the 503 says for which task it waits, and that a STOP takes it at once.
- The next change gives 409 until then, as now. A change can't be taken back; STOP is the way out. A request to cancel can come when somebody misses it.
- `plcctl deploy` looks for the new program for 5 seconds. It has to look as long as `change` isn't `null`.
- `plcctl deploy` calls a program good after 50 scans. A task of 10 seconds has not run then, and its first run can still stop the PLC. So it waits until each task has one end, 30 seconds at most, and otherwise says which tasks it has not seen.
- Values that are written and alarms that are acknowledged while a change waits go to the old program, and the exchange copies them. Nothing is new there.
- The retained values are saved before the request and after the exchange, as now.

**Watchdog and hang.** Nothing changes. Both look at the whole scan, and a slice is a number of steps. But the default slice is a fifth of the scan on the laptop of section 8, where a step takes about 1.8 ns. On a PC that is four times slower it is most of the scan, and nobody sees that before there are overruns. So `plcctl deploy` measures it after the first runs, and warns when a scan with a full slice takes more than half of the scan time. For that `/api/status` has `full_slice_us`: the longest call of `Machine::scan` in which the slice was used up, or `null`. `ProgramHost` measures it, because the VM reads no clock.

**Trace.** A sample gets one number of 16 bits, with a bit for each task that ran in that scan. Without it, nobody can tell why an output changed five scans after the input. `PlcProgram` gets `fn tasks_run(&self) -> u16` next to `fault_code`, and the CSV one column at the end. The recording gets 512 bytes larger.

**Scenarios.** `plcctl test` calls the same `Machine::scan` with the same slice, so it sees the same order.

- After `restart = "stop"` the runner calls `drop_runs`.
- An input reaches a slow task at its next start, and its outputs come at the end of the run. `run_ms = 0`, one scan, is too short to see that. When an `expect` fails on an output or a variable of a PROGRAM that has not ended a run in that step, the message says so.
- The result of a file tells the starts that were left out. The steps are the same as on the PLC, so a test finds a slice that is too small in the office.

**What is checked before a program runs.**

- `machine.toml` isn't part of the hash of the sources. `program_file::load` compares `steps_per_scan` with the project today. It also has to compare `steps_per_slice`, and the tasks with their programs and times.
- `TaskInfo::every` is a number of scans. When `plcctl deploy --other-machine` sends a program to a PLC with another scan time, every task runs at another speed, and nothing says so. So `Program` gets `scan_us: u32` from the compiler, and the PLC refuses a program with another scan time (409), also when it has only one task: `plcctl deploy` compares them already, and `--other-machine` can't change this any more.

**What it costs in the scan.** Measured alone, the best and the median of 2,000 times 1,000 on the laptop of section 8, while others were building:

| | Best | Median |
|---|---|---|
| look whether it is time, for 16 tasks | 24 ns | 45 ns |
| put 176 bytes of inputs and outputs away, and take them back | 11 ns | 11 to 13 ns |
| the states of 16 tasks into the frame | 13 ns | 25 ns |

The states of 16 tasks make a frame 640 bytes larger. For each task, a program has 64 KB for the stack of values and its piece of memory for calls: with 16 tasks 1 MiB and 16 times `call_memory_kib`. An online change needs that twice, so the table in [phase-1.md](phase-1.md) gets about 4 MiB more with the default, and 34 MiB with 1,024 KiB. That is counted, not measured.

**Decided.** Six questions came up here, and the rules of chapter 16 have the answers: tasks count from the last START (R-16.2.1), a change that waits counts no late starts (R-16.2.5), F0008 never comes before 100 ms (R-16.2.6), outputs of a slow task are off until its first run ends (R-16.4.2), and what goes with the program is only `[[tasks]]` (R-16.7.3). The sixth is for tools: `Symbols::meant` and `plcctl` take the last root as the PROGRAM today. They have to look for a name in every root.

## 16. Methods and inheritance

### Layout

The variables of `A` come first in the memory of `B`, at the same places, and then those of `B`. So every method of `A` works on an instance of `B` without knowing it. Its `this_size` is that of `A`.

A block has at least 1 byte, also one without variables. That stays: with interfaces such blocks are normal, and two instances at the same address would be equal in `d = e`.

`Symbols` has one structure for `B` with all variables in it, each with its own name. So paths, the online change and the retain file don't know about inheritance, and a variable that moves from `B` to `A` stays (R-17.7.2).

### Who knows which block an instance is

| Choice | For | Against |
|---|---|---|
| A hidden number at the start of each instance | the usual way in other languages | each instance gets larger; the number changes with an online change, so it cuts every array of instances in as many ranges as elements; everything that writes memory can write it |
| **The one who points to it knows it** | the memory of the instances stays as it is; an instance in a variable needs no number, because the compiler knows its type | an address of an instance is two numbers of 32 bits |

An address on the stack has 64 bits already, and uses 32. The upper half gets the number of the block. The same holds for `this`, for the list of `VAR_IN_OUT`, and for a reference or interface in memory. `AS_BLOCK b` puts the number in, when a variable is passed to a `VAR_IN_OUT` or assigned to an interface.

### Calling the right version

```rust
pub struct BlockInfo {                                          // one for each type with a number
    pub size: u32,
    pub is: Box<[u16]>,                                         // the blocks and interfaces that it is, by type in the symbols, sorted
    pub at: Box<[Run]>,                                         // where its variables stand; not in the file (section 17)
}
pub struct Family {                                             // one for each method, GET, SET and body that can have versions
    pub in_outs: Box<[u32]>,                                    // length of each VAR_IN_OUT
    pub first: u16, pub functions: Box<[u16]>,                  // by number of the block; 65535: none
}
```

- A method that is declared for the first time, in a block or an interface, starts a family. `OVERRIDE` adds a version to it. When a block implements two interfaces with the same method, its function stands in both.
- `CALL_V m by` takes an address with its block, looks the function up in one step, and goes on as `CALL_FB`.
- The compiler uses `CALL_FB` when it knows the version: for a variable, for `SUPER`, and for `THIS` when no block in the program has another version. So a call costs more only when there is something to decide.
- The parameters stand at the start of the frame, in the order of the declaration. All versions of a family have the same ones (R-17.3.5), so the caller writes them without knowing which version it will be.
- A `GET` is a function with a result, and a `SET` one with an input. The checker turns `a.P := x` into a call.

### What the compiler does (step 2.3)

- **Which calls go through a table.** Those of which the version isn't known, and those that can come back: the callee doesn't stand before the caller in `Checked.order`. All others are `CALL_FB`.
- **Numbers of blocks.** Only a block with an instance in the program and a version in one of those families has one. Its instances get it with `AS_BLOCK`, in front of a call and when they are given to a `VAR_IN_OUT`. `THIS` and a `VAR_IN_OUT` have it already, and it can be that of a block that extends the one in the declaration. So a program without such a call has none of these instructions, and is the same as before.
- **Positions of parameters.** `Target::Method` has `declared`, the version that the type of the instance has. The caller goes by its frame. It can be abstract: then it is laid out and not in the program.
- **What a PROGRAM needs** is worked out from pairs: the block that `THIS` is, and the POU (`emit/versions.rs`). A method of a base block calls other versions for each block, so one number for each method would be too much, and the outputs of two tasks would seem to overlap. In a circle each POU counts once, and `call_memory_kib` comes on top.
- **A device in a device of its base** (R-17.6.1) is no circle, although the same POU is on the way twice. Three things rest on circles, and each still holds. *Order:* a call in an instruction goes to one fixed POU, whatever block `THIS` is. Suppose such calls made a circle of POUs. Each of them either keeps the block of the instance or sets it to a fixed one, so after one turn the block is the same as after the next, and the checker would have found a circle for that block. So every circle of POUs without an error has a call through the table in it. *Depth and memory* are counted for pairs of block and POU, and those have no circle.
- **A fault** in a method names it as `Motor.Start`, or `Motor.Speed.GET`. The instance can be of a block that extends `Motor`; `Program.extends` tells which.

### How the verifier proves it

It can't know which block comes. It proves that every one that can come is right:

1. Each function in a family has the same `VAR_IN_OUT` as the family, and is a block function. Its `this_size` is at most the `size` of the block where it stands.
2. `CALL_V` finds the `VAR_IN_OUT` of the family among those that are given.

And the VM checks, when it runs:

3. The address isn't 0 (F0006) and has a number. The instance with the `size` of its block lies in the variables.
4. The block has a function in this family.
5. The frames, the references and the number of open calls have room for what this function needs with everything that it calls by name (point 15 of section 6). Otherwise F0007.

So only a `CALL_V` checks, and never a `CALL` or `CALL_FB`: what they need was counted at the `CALL_V` before them, or at the start. Apart from `NULL`, points 3 and 4 can only fail in a made-up file, or by a bug, and give F0005.

## 17. References and interfaces

### In memory

A reference or interface is 8 bytes in a variable. The low half is the address. The high half is the number of the type that stands there, plus 1, so that no number and number 0 are not the same. `NULL` is 0. It is loaded, stored and copied like a LINT, so a task never sees half of one. `d = e` compares all 8 bytes, because the first member of a block has the same address as the block.

Every type that something can point to has a number, also REAL when the program has a `REF_TO REAL`. It is a position in `Program.blocks` and in `Symbols.numbered`, which has the same ones, because the file with retained values has only the symbols. `Numbered { ty, is }` names the type and what it can be used as.

| Choice | For | Against |
|---|---|---|
| Prove for every place in memory that only `REF` writes it | nothing to check when it runs | the verifier must know the type of every byte, and everything that copies memory must respect it. It would be the largest part of the verifier |
| A number in a table of all variables that somebody refers to | an online change only changes the table | the compiler can't know them: `REF(a[i])`; so the table needs an owner and gets full |
| An address of which only the range is checked | two comparisons for each use | wrong bits reach the middle of another variable, and a method of one block runs on the memory of another |
| **An address that is looked up in the places of its type** | whatever bits stand there, it is a whole variable of the right type; the verifier stays as it is; everything can copy it | a search for each use |

Three things together make a wrong one impossible. The second one holds alone, whatever the others do.

1. **The compiler** only makes them from `REF`, from an instance and from `NULL`, with the right type (chapter 19).
2. **`DEREF k n`** turns the 8 bytes into an address on the stack. 0 gives F0006. Otherwise the address must be exactly one of the places in `BlockInfo.at` of its number, and `is` must have `k`. Everything else gives F0005. Inputs, outputs, variables with `AT`, constants, frames and hidden members are in no such list. `TO_REF`, and `r ?= s` as `CAST k`, look in the same way.
3. **Everything else that writes variables** knows these 8 bytes. The API refuses them. The online change and the start with retained values translate them. `check` for symbols from a file knows them as a type of their own, `TypeDef::Reference` and `TypeDef::Interface`.

**The places** are rows `Run { start, stride, count }`, sorted. An array of pumps is one row, so a program has few of them, and the search takes a few steps. `Symbols::places` works them out. Nobody has to believe a file: it doesn't have them, and `decode` makes them from the symbols that it has checked. There are at most 262,144 for all types (R-12.1.12), which is 3 MB.

`TypeDef::Reference { to }` is the only place where a type may name one that stands behind it, because `Node` can have a reference to `Node`. Nobody who walks through the memory follows it, so there are no circles.

### Online change

The address in a reference is wrong after an online change, because its variable stands somewhere else. The plan from outside can't have the answer, because the program changes references until the last scan. So the scan translates them, with a table that is made outside: `LinkPlan`.

- **The table** has, for each number of the old program, the rows of variables that are the same by R-14.1.1, sorted by their old place, each with its new place, stride and number. It doesn't depend on what is copied: after a restart a `RETAIN` reference can point to a variable without `RETAIN` (R-19.4.3).
- **Rows** of both programs are joined as in `places`, so a large array is one entry. At an online change there are at most 262,144, otherwise it is refused like one with too many ranges. At a start there is no limit, because nobody waits for it.
- **One reference** is then one search. Without a row that has it, or when the new type can't be used as the type of the reference any more, it is `NULL`.
- **Which ones.** Only those that were copied. A new one has its start value, which is an address of the new program already. This is also needed where a whole part was copied in one range, because what it points to can have moved.
- At an online change no run is open (section 15), so there is no reference in a frame.
- The scan notes those that became `NULL` in a list in the `Box`, which has room for all of them. The report gets their paths when the `Box` is back (`cleared`). Before the change nobody can know them, so `plan` leaves that list empty.

**Time in the scan**, measured on 2 January 2027 on the laptop of section 8 (`cargo bench -p plc-vm`), for 4,096 references far from each other, the most that a program can have (R-19.4.4):

| Rows of variables | Microseconds in a loop | The same once, with nothing in the cache of the processor |
|---|---|---|
| 100 | 50 | 65, at most 190 |
| 262,144, the most | 330 | 1,500, at most 2,100, with the copy of 2 MiB |

A real change is the last column. So it is about 0.02 microseconds for each reference in a normal program. In the worst one that the limits allow, it is about 0.4, and 0.5 at most. That can cost one scan of 1 ms, which then counts as an overrun like a large copy does, and it needs a program with 262,144 separate rows. So the limit of 4,096 stays.

At the start with retained values the same code runs. The file has all symbols of the program that wrote it, so the old address of a reference leads to a path, also when that variable isn't in the file itself.

### What tools see

`Symbols::linked_path` makes the path. The way down is the one that finds the instance of a fault today.

| | Shows |
|---|---|
| API | `{"name": "Main.r", "type": "REF_TO REAL", "value": "Main.Values[3]"}`, or `null` |
| tests of a project | `expect = { "Main.r" = "Main.Values[3]" }`, `""` for `NULL` |
| OPC UA | a String that can't be written |
| trace | nothing yet: it records inputs, outputs and tasks, and no variables |

### Compiling interfaces

- **Checked tree.** `PouKind::Interface` and `Type::Interface { pou, name, extends }` (size 8, alignment 8). `TypeTable::converts` handles interface widening everywhere, including `=>`. Interface methods and property accessors are abstract POUs with the interface as `owner`, each with its own dispatch family. `Pou.implements` holds the transitive list of implemented interfaces (through both block `EXTENDS` and interface `EXTENDS`), and `Checked::is_a` consults it. Each concrete block implementing an interface is added to `versions` of every interface family it serves.
- **Expressions and statements.** `ExpressionKind::Link(place)` produces an interface value from an instance (`ADDR` + `AS_BLOCK` except for `THIS` / `VAR_IN_OUT` which already carry their block number + `TO_REF`). `ExpressionKind::Cast(inner)` lowers `h ?= d` as an assignment with `CAST kind` (only an interface value may stand on the right of `?=`; otherwise `E0401`). `NULL` lowers to `Const(Value::Int(0))` with interface type; `=` and `<>` compare the 64-bit values with `CMP_I`.
- **Call evaluation order.** For `d.M(args)` and property `GET`: load `d`, `DEREF kind 1`, and `REF_SET` into a hidden reference of length 1 *before* evaluating `args`, then `REF_GET` and `CALL_V`. Thus `F0006` fires before arguments run, and an argument that mutates `d` does not change the receiver. For `d.P := F()` (`SET`): evaluate `F()` first (`R-17.2.1`), then load `d`, `DEREF kind 1`, and `CALL_V`. Calling through an interface variable of another `PROGRAM` is allowed.
- **Symbols and tables.** All `TypeDef::Interface` entries are emitted first in `Symbols.types` so every interface's `kind: u16` is fixed before code generation (including interfaces used only in frames). Every instantiated block implementing an interface receives a block number in `Tables::new`, and `Symbols.numbered[n].is` lists the block's own type, all its implemented interfaces, and its base blocks. When an interface family has zero concrete instances, `Tables::build` takes `in_outs` lengths from the declared method and `versions::totals` budgets those `VAR_IN_OUT` ref places so `CALL_V` always verifies. `Start::Link` encodes initial interface values with `plc_vm::link(address, number)`, and `symbols.count_links() > MAX_LINKS` reports `E0601` (`R-19.4.4`).

## 18. The front end, and that nothing gets lost

- **Syntax tree.** `Pou` gets `extends`, `implements`, `methods` and `properties`; `Part` gets `Interface` and `Namespace`. `Step` gets `Deref`, and `Variable` can start with `THIS` or `SUPER`. All `Bad` nodes hold a `Reported`, as now.
- **Names.** The list of names has the whole name as its key, and a lookup goes through the levels of R-20.1.3. That is built in step 5.1; until then there is one level.
- **Checked tree.** Methods, `GET`, `SET` and bodies are `Pou`s with an owner, so everything that walks through POUs sees them. `Target` gets `Method { family, version: Option<PouId>, place }`. A property that is written is a call, but keeps its span.
- **What the checker gives to the emitter.** `Checked.order` puts a POU behind every one that it calls with a known version; a callee that doesn't stand before its caller goes through the table. `Checked.reached` has for each PROGRAM all POUs that it can run, worked out for each block with its own versions. `Checked.comes_back` has the calls that can come back, for F0007, `call_memory_kib` and what the build prints. It has only the first call of each POU to each method or body, so whether a call is direct or goes through the table is decided by the position in `order` alone. `families` has the version of each block that isn't abstract.
- **Whole-project checks** at the end, next to the call graph: recursion for each block with its own versions (R-17.6.1), abstract methods, W0104, `written` for each task, W0106 and E0314.
- **`complete`** also counts methods, both parts of each property, interfaces with what is in them, the entries in `IMPLEMENTS`, and `USING`. For each family it checks that every block that isn't abstract has a function in it. Without that, a missing version would be F0005 in the machine and not an error in the office.
- **The printer** of the tests writes all new nodes back, and leaving out or doubling a word finds what the parser passes over.

### Tests by another way

| Feature | The second interpreter | The generators in Python |
|---|---|---|
| Frames | runs as now; it never had fixed places | `calls.py` gets functions that call each other in every order |
| Tasks | each task on a thread of its own that waits before each mark. The VM tells how many marks it passed in each slice, and the interpreter lets the task go on for exactly that many | programs that share nothing must give the same with every slice, also with 1 step; programs that share get their order from the simulation |
| Methods | looks for the version from the block of the instance, by name, without families | random blocks that extend each other, with overrides and `SUPER`, simulated with classes of Python |
| References | a reference is a path, such as `Values, element 3` | random lists and trees, with objects of Python |
| Online change | the same path before and after | random programs with members that are added, moved and removed, while references point into them |

The interpreter reads the same checked tree, so it doesn't test the checker. The rule tests, the tables and the generators do. Every new instruction and every new kind of file error goes into the tests of made-up files.

## 19. What it costs

**Frames, as built in step 1.1.** The version before them (`main` of 29 December 2026) against the one with them, on the laptop of section 8 with nothing else of ours running. Microseconds for 10,000 statements.

How fast the loop of the VM is depends on where the linker puts it: the same machine code takes up to 10% more or less time at another start in a cache line of 64 bytes. One build of each version says nothing about 3%. So each number is the mean over the four possible starts, at each start the best of two or three programs that ran in turns, each with 2,000 or 3,000 scans.

To measure in this way again:

1. Build `cargo bench --bench scan --no-run` of `plc-lang` and `plc-vm` for both versions, each in its own target folder. Copy the same `crates/plc-lang/benches/scan.rs` to the old version.
2. In a copy of the source, add six small functions `#[no_mangle] #[inline(never)] pub extern "C" fn pad_a() -> u32 { 1 }` up to `pad_f` to the bench, and a `#[used]` static that holds them. Find the name of `Machine::scan` with `nm`. Link four times with `RUSTFLAGS="-Clink-arg=-fuse-ld=lld -Clink-arg=-Wl,--symbol-ordering-file=FILE"`, where FILE has 0, 1, 3 or 6 of these names and then that of the scan. Check with `nm` that the address of the scan ends on four different multiples of 16 within 64.
3. Run the eight programs in turns, one at a time, on one core (`--cpuset-cpus 5`), two rounds or more. Nothing else may build meanwhile. Take the best of each program for each line, and then the mean over the four starts.

`objdump -d` of `Machine::scan` tells more than a clock when two versions differ a little: count the accesses to `(%rsp)` on the way from one jump of the loop to the next.

| Programs in ST (`cargo bench -p plc-lang --bench scan`) | Before | With frames | |
|---|---|---|---|
| `a := b + c;` with DINT | 60.0 | 58.4 | -2.7% |
| the same with `VAR_TEMP` of the PROGRAM | 61.5 | 59.0 | -4.0% |
| BOOL | 99.7 | 94.4 | -5.4% |
| REAL | 127.8 | 125.3 | -2.0% |
| IF | 45.6 | 44.4 | -2.6% |
| CASE | 103.9 | 105.5 | +1.5% |
| FOR over an array | 243.0 | 238.9 | -1.7% |
| block with a timer | 87.7 | 84.7 | -3.4% |
| block with a variable index | 107.0 | 102.5 | -4.1% |
| block in a block | 84.0 | 83.2 | -0.9% |
| `VAR_TEMP` in a block | 70.7 | 69.2 | -2.1% |
| functions in a block | 113.8 | 111.8 | -1.7% |
| function | 114.7 | 109.7 | -4.4% |
| function with a variable | 113.4 | 110.6 | -2.5% |
| function in a function | 157.6 | 148.7 | -5.6% |
| function with a `VAR_IN_OUT` | 73.5 | 65.9 | -10.2% |
| function with strings | 208.3 | 203.3 | -2.4% |

The programs of `cargo bench -p plc-vm` give the same picture: every line of the scan between -10.4% and +0.5%. Reading the file of 80,000 instructions takes 3% longer, 2.2 ms, because the verifier proves more.

The first version was up to 13% slower. Three things made up for it, and more:

- The PROGRAM keeps fixed addresses.
- What only calls need is in memory, so the loop has more registers.
- The steps and the number of values on the stack are one variable (section 7). This helps every program, with or without frames.

**Methods, as built in step 2.3**, measured in the same way on 1 January 2027, three rounds, before against after. The loop of the VM didn't change, and 675 programs of the tables and examples have the same instructions as before. So all 17 lines above lie between -0.5% and +0.4%, and the mean is 0.0%. New are, for 10,000 statements:

| | Microseconds | One call with its statement |
|---|---|---|
| a method with one statement, version known | 49.1 | 10 ns |
| the same through a `VAR_IN_OUT` with more versions | 59.1 | about 13 ns |

**References and interfaces in the VM, as built in step 3.1**, measured in the same way on 2 January 2027, three rounds. Programs without them take 0.3% longer in the mean. 18 of the 19 lines lie between -2.0% and +1.9%. REAL is 4.8% slower, more than the 3% that was the aim, and it was between 4.0% and 4.8% in three forms of the new code. The cause is probably the place of the code inside the loop, which isn't proven: 686 of the 695 pieces of the loop have the same instructions as before, apart from which register they use, and the others that have to do with reals only turn a REAL into an integer. That line has none of these.

A call through an interface looks the address up (`cargo bench -p plc-vm`, lines `link`). With its statement in the method:

| Rows where such an instance stands | ns |
|---|---|
| 1 | 16 |
| 4,096, far from each other | 36 |

**What isn't built yet**, measured before in a copy of the VM, which only checked the range of an address:

| One call or statement | ns |
|---|---|
| a method through an interface or a reference, with all checks | 12 |
| `r^ := r^ + 1;`, where `a := a + 1` takes about 7 | 12 |

Not measured yet: the second loop with the marks, putting a task aside, which I expect to take less than a microsecond.

## 20. The steps

Each step ends with `cargo xtask ci` green, takes its rules out of `rules-pending.txt`, and changes the rules of part 1 that its chapter names. "A" and "B" can work at the same time. What they share is fixed before they start: the types that this file shows.

| Step | A | B | Done when |
|---|---|---|---|
| **1. Tasks** | | | |
| 1.1 | Frames in the VM, the verifier and the emitter, `.plcb` version 4. The language doesn't change | | all tests of before pass, and no line of the benchmark is more than 3% slower. **Built**; what is left stands below the table |
| 1.2 | VM: tasks, marks, slices, images, F0008 | `[[tasks]]` in plc-project (16.1); compiler: more PROGRAMs, marks, `written` for each task, W0106, W0107, E0314 | the second interpreter agrees for random slices |
| 1.3 | runtime: scan, status, online change that waits, retain | plc-testing, `plcctl`, API and MCP with tasks | rules of 16.7 with the real scan |
| 1.4 | an example with two tasks | generator for tasks; review | the review has no open findings |
| **2. Methods** | | | |
| 2.1 | parser and printer for all of chapters 17 and 18 | VM: families, `AS_BLOCK`, `CALL_V`, verifier, made-up files | both alone, with their own tests |
| 2.2 | checker: methods, properties, who can use what | checker: `EXTENDS`, versions, `THIS`, `SUPER`, recursion for each block | after a common start with the names of a block |
| 2.3 | layout, emitter, `complete`, F0007 | second interpreter, generator with classes, table by hand | both agree |
| 2.4 | online change, retain, paths: nothing to build, all of it goes by name | proofs, an example; review | |
| **3. Interfaces** | | | |
| 3.1 | references and interfaces in `Symbols`, in the plan, the translation in the scan, the API and tests of a project | checker for chapter 18 | |
| 3.2 | emitter, `?=`, F0006 | interpreter, generator, the line of fifty devices as an example; review | |
| **4. References** | | | |
| 4.1 | checker and emitter for chapter 19 | generator with lists and trees, online change while they point somewhere | |
| 4.2 | the recipe manager as an example | review | |
| **5. The gaps** | each alone, in this order | | |
| 5.1 | namespaces and `USING` | dates and the clock | |
| 5.2 | `ARRAY[*]` | enumerations with a base type, the bits of a value | |

- **Left in 1.1:** the comparison of random programs (`--test compare`) and the whole `cargo xtask ci` with the last change of the loop in `run.rs`; the other thirteen of sixteen deliberate mistakes; a file with retained variables from the version before, read by this one; and merging `main` again.
- **1.1 goes first and alone in the VM.** It changes the ground under everything, and changes nothing that a user sees. So every test of today is a test for it.
- References and interfaces have the same form in memory, so the hard half of step 4 is in 3.1. That is why interfaces come first.
- The syntax of methods and interfaces is built once, in 2.1. Until step 3, an interface gives E0204 after it was read.
- Before 2.1, somebody with edition 4 of the standard (2025) compares the properties. Its table of contents says that it has them. We have only seen that table, so chapter 17 follows TwinCAT.

## 21. Three programs

How the language reads when people use it. These become examples, with tests, in the steps above.

### A line of fifty devices

```iecst
TYPE
    DeviceState : (Stopped, Starting, Running, Faulted);
END_TYPE

INTERFACE Device
    METHOD Start
    END_METHOD
    METHOD Stop
    END_METHOD
    METHOD Run                                   // once in each scan
    VAR_INPUT
        Reset : BOOL;
    END_VAR
    END_METHOD
    PROPERTY State : DeviceState
        GET
        END_GET
    END_PROPERTY
END_INTERFACE

(* What every device does in the same way. A new kind only says how it knows that it runs. *)
FUNCTION_BLOCK ABSTRACT BaseDevice IMPLEMENTS Device
VAR_INPUT
    StartTime : TIME := T#3s;
END_VAR
VAR_OUTPUT
    Contactor : BOOL;
END_VAR
VAR
    Now     : DeviceState;
    Late    : TON;
    NotRunning : ALARM := (Text := 'The device stopped, or did not start in time');
END_VAR

METHOD Start
    IF Now = DeviceState#Stopped THEN
        Now := DeviceState#Starting;
    END_IF;
END_METHOD

METHOD Stop
    IF Now <> DeviceState#Faulted THEN
        Now := DeviceState#Stopped;
    END_IF;
END_METHOD

METHOD Run
VAR_INPUT
    Reset : BOOL;
END_VAR
    Late(IN := Now = DeviceState#Starting, PT := StartTime);
    CASE Now OF
        DeviceState#Starting:
            IF IsRunning() THEN
                Now := DeviceState#Running;
            ELSIF Late.Q THEN
                Now := DeviceState#Faulted;
            END_IF;
        DeviceState#Running:
            IF NOT IsRunning() THEN
                Now := DeviceState#Faulted;
            END_IF;
        DeviceState#Faulted:
            IF Reset THEN
                Now := DeviceState#Stopped;
            END_IF;
    END_CASE;
    Contactor := Now = DeviceState#Starting OR Now = DeviceState#Running;
    NotRunning(Signal := Now = DeviceState#Faulted, Ack := Reset);
END_METHOD

METHOD PROTECTED ABSTRACT IsRunning : BOOL
END_METHOD

PROPERTY State : DeviceState
GET
    State := Now;
END_GET
END_PROPERTY
END_FUNCTION_BLOCK

FUNCTION_BLOCK Belt EXTENDS BaseDevice
VAR_INPUT
    Contact : BOOL;                              // of the contactor
END_VAR

METHOD PROTECTED OVERRIDE IsRunning : BOOL
    IsRunning := Contact;
END_METHOD
END_FUNCTION_BLOCK

FUNCTION_BLOCK Drive EXTENDS BaseDevice
VAR_INPUT
    Speed, Wanted : REAL;
END_VAR

METHOD PROTECTED OVERRIDE IsRunning : BOOL
    IsRunning := Speed > 0.9 * Wanted;
END_METHOD
END_FUNCTION_BLOCK

PROGRAM Main
VAR
    Belts   : ARRAY[1..40] OF Belt;
    Drives  : ARRAY[1..10] OF Drive;
    Line    : ARRAY[1..50] OF Device;            // in the order of the machine
    RunLine, Reset : BOOL;
    AllRun  : BOOL;
    i       : INT;
END_VAR
    // Left out here: the inputs of each device, and its contactor on an output. RunLine and
    // Reset come from the screen.
    FOR i := 1 TO 40 DO
        Line[i] := Belts[i];
    END_FOR;
    FOR i := 1 TO 10 DO
        Line[40 + i] := Drives[i];
    END_FOR;

    // From the last to the first: each one starts when everything behind it runs, and stops
    // when something behind it stops. So nothing runs onto a belt that stands still.
    AllRun := TRUE;
    FOR i := 50 TO 1 BY -1 DO
        IF RunLine AND AllRun THEN
            Line[i].Start();
        ELSE
            Line[i].Stop();
        END_IF;
        Line[i].Run(Reset := Reset);
        AllRun := AllRun AND Line[i].State = DeviceState#Running;
    END_FOR;
END_PROGRAM
```

**What exists now.** `examples/device-line` is this line with eight devices and without interfaces: a FUNCTION takes each device as `VAR_IN_OUT` of the base block, and the PROGRAM names them in the order of the machine. Step 3.2 can turn that into the list above. The example has more than this text: a contactor that sticks, no start by itself after a reset, and a count of the starts that is retained. Two things that this text leaves out showed there: `Now` keeps its value in a STOP while the outputs go off, so the first scan must stop all devices; and a fault must take the order to run away, or the line starts again with the reset.

**Judgement.** This is what the user asked for: fifty devices, one loop, and a new kind of device in ten lines. In TIA the same machine is fifty calls, or an array for each kind with a loop for each. A few things showed while writing.

- `Line` is filled in every scan. That should cost less than a microsecond, and it is right after an online change with one more belt. Filling it once, in the first scan, would leave the new place `NULL`, and the line would stop with F0006. The example should say so.
- All alarms have the same text, and only the path tells which device it is. That is right for the PLC, and a screen should show the path as a name. A text with a value in it is not in the first version of the alarms.
- `ABSTRACT`, `PROTECTED` and `OVERRIDE` in a row are a lot for somebody from TIA. Each one catches a real mistake, and an example is the best place to learn them.

### Recipes

```iecst
TYPE
    Recipe : STRUCT
        Name        : STRING[20];
        Temperature : REAL;
        Duration    : TIME;
    END_STRUCT;
END_TYPE

VAR_GLOBAL RETAIN
    Recipes : ARRAY[1..100] OF Recipe;           // the operator changes them on a screen
END_VAR

FUNCTION FindRecipe : REF_TO Recipe              // NULL when there is none
VAR_INPUT
    Name : STRING[20];
END_VAR
VAR
    i : INT;
END_VAR
    FOR i := 1 TO 100 DO
        IF Recipes[i].Name = Name THEN
            FindRecipe := REF(Recipes[i]);
            RETURN;
        END_IF;
    END_FOR;
END_FUNCTION

FUNCTION_BLOCK RecipeManager
VAR_OUTPUT
    Active : Recipe;                             // a copy, so nobody changes a batch that runs
END_VAR
VAR
    Source : REF_TO Recipe;                      // where it came from
END_VAR

METHOD Load : BOOL                               // FALSE when there is no such recipe
VAR_INPUT
    Name : STRING[20];
END_VAR
VAR
    Found : REF_TO Recipe;
END_VAR
    Found := FindRecipe(Name);
    IF Found = NULL THEN
        RETURN;
    END_IF;
    Source := Found;
    Active := Source^;
    Load := TRUE;
END_METHOD

METHOD Save                                      // what the operator changed during the batch
    IF Source <> NULL THEN
        Source^ := Active;
    END_IF;
END_METHOD
END_FUNCTION_BLOCK

PROGRAM Main
VAR RETAIN
    Manager : RecipeManager;                     // goes on with the same recipe after a restart
END_VAR
VAR
    Wanted  : STRING[20];                        // this and the next two come from the screen
    LoadNow, SaveNow : BOOL;
    Unknown : BOOL;
    Setpoint : REAL;
END_VAR
    IF LoadNow THEN
        Unknown := NOT Manager.Load(Wanted);
        LoadNow := FALSE;
    END_IF;
    IF SaveNow THEN
        Manager.Save();
        SaveNow := FALSE;
    END_IF;
    Setpoint := Manager.Active.Temperature;
END_PROGRAM
```

**Judgement.** It reads well, and `NULL` as "not found" is clearer than an index of 0. In TIA and in most TwinCAT projects, `FindRecipe` gives a number, and everybody checks it differently.

- The first version of this example let `Setpoint` read `Source^.Temperature`. Then somebody who edits a recipe on the screen changes the batch that runs. So the example copies, and keeps the reference only for `Save`. A reference is for "which one", not for "give me the value".
- After an online change that adds a member to `Recipe`, `Source` still points to the same recipe. In TwinCAT before version 4026 a pointer keeps the old address, and this program could write over other variables.
- The reference helps less than methods do here. That agrees with the order of the steps.

### A fast and a slow task

```iecst
TYPE
    Stroke : STRUCT
        Number : UDINT;                          // 0: none yet
        Count  : INT;                            // how many values are in Force
        Force  : ARRAY[1..200] OF REAL;          // one for each millisecond
    END_STRUCT;
    Verdict : STRUCT
        Number  : UDINT;
        IsGood  : BOOL;
        Highest : REAL;
        Work    : REAL;
    END_STRUCT;
END_TYPE

VAR_GLOBAL
    LastStroke  : Stroke;                        // written by Press
    LastVerdict : Verdict;                       // written by Quality
END_VAR

PROGRAM Press                                    // every 1 ms
VAR
    Sensor AT %IW64  : INT;
    Reject AT %QX0.0 : BOOL;
    IsDown AT %IX0.0 : BOOL;
    Now    : Stroke;
    i      : INT;
END_VAR
    IF IsDown AND i < 200 THEN
        i := i + 1;
        Now.Force[i] := Sensor * 0.1;
    ELSIF NOT IsDown AND i > 0 THEN
        Now.Number := Now.Number + 1;
        Now.Count := i;
        LastStroke := Now;                       // 808 bytes, and nobody sees half of it
        i := 0;
    END_IF;
    Reject := LastVerdict.Number > 0 AND LastVerdict.Number = LastStroke.Number
        AND NOT LastVerdict.IsGood;
END_PROGRAM

PROGRAM Quality                                  // every 20 ms
VAR
    Mine   : Stroke;
    Result : Verdict;
    i      : INT;
END_VAR
    IF LastStroke.Number = Result.Number THEN
        RETURN;                                  // nothing new
    END_IF;
    Mine := LastStroke;
    Result.Number := Mine.Number;
    Result.Highest := 0.0;
    Result.Work := 0.0;
    FOR i := 1 TO Mine.Count DO                  // Press runs in between, and that is fine
        Result.Highest := MAX(Result.Highest, Mine.Force[i]);
        Result.Work := Result.Work + Mine.Force[i];
    END_FOR;
    Result.IsGood := Result.Highest < 900.0 AND Result.Work > 20000.0;
    LastVerdict := Result;
END_PROGRAM
```

```toml
[[tasks]]
name = "press"
every_ms = 1
programs = ["Press"]

[[tasks]]
name = "quality"
every_ms = 20
programs = ["Quality"]
```

**Judgement.** The pattern is the whole lesson: each structure has one writer, and goes over with one assignment. There is no lock and no handshake. The same in TwinCAT needs `FB_IecCriticalSection` or two buffers with a flag, and in TIA a copy with alarms disabled.

- What looks wrong is right here: `Reject` reads three members of `LastVerdict` in one statement, so they belong together. Over two statements they would too, because a slow task never interrupts a fast one. Only the slow side has to be careful, and it copies first.
- `IF LastStroke.Number = Result.Number` and `Mine := LastStroke` are two statements. A new stroke can come between them. Then `Mine` has the newer one, and nothing is wrong. The example should say why.
- Whoever forgets the copy and reads `LastStroke.Force[i]` in the loop gets values of two strokes. This is the one trap, and W0107 warns about it: `Press` writes `LastStroke` as a whole, and the loop reads its parts (section 15).
- The first version of this program had two mistakes that have nothing to do with tasks: it added up old values after a short stroke, and it rejected a part before the first stroke. A test of the project finds both. The examples get those tests.

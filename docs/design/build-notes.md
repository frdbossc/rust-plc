# Notes for building phase 3

For the two agents after step 0. Read [language.md](../language.md) and the [design](language.md) first; this file only adds what they don't say. It is deleted after the switch (J2).

## For both

**Who owns what**

| | A | B |
|---|---|---|
| Folders | `crates/plc-lang` | `crates/plc-vm`, and `crates/plc-core/src/fb.rs` |
| Steps | A1 to A4 | B1 to B5 |

- These files are shared: `plc-vm/src/v2/` `op.rs`, `memory.rs`, `program.rs`, `symbols.rs`, `blocks.rs`, `lines.rs`, `artifact.rs` (the struct and `source_hash`), and `plc-lang/src/v2/mod.rs`. Adding a method is fine. Changing or removing something needs a word with the other agent, and a change of the design in the same commit.
- When a rule of the language can be read in two ways, change the rule so that it can't, with an example. Don't decide it only in the code.
- Tests of rules are about source text. So only A cites rules in A1 to A4, and only rules that are completely proven by an error or by the tokens. A rule with an error and a result waits for J1. B tests the same results on hand-made programs, but doesn't cite, except the rules of chapter 14 on hand-made symbols. This also keeps `rules-pending.txt` free of conflicts.
- Tables in language.md go into tests as tables, with every row.
- `Op` has a variant `Copy`. Inside a file with `use Op::*`, `#[derive(Copy)]` and `T: Copy` then mean the wrong thing. Write `Op::Copy`, without that import.
- `op::Slot` is the type of a place on the stack. The name `Value` is free for a value of a variable (B4).

## A: the compiler

**Order:** A1, A2, A3, A4, each committed alone. Start A3 with `names`, `types` and `consts`; expressions in constants and in statements must use the same code for types and untyped numbers, or R-6.2.1 to R-6.3.3 will be built twice.

**Provide for B and J1**

| Helper | When | Why |
|---|---|---|
| `errors(text) -> Vec<(code, line)>` in the tests | A1 | all error tests look the same |
| `stdlib` as a table that a test can walk through: name, parameters, types, result | A3 | tests that nothing is missing, `plcctl explain`, completion later |
| size and alignment of a type, on `memory::align_up` and `Elementary::size` | A3 | R-12.2.1 and the layout in J1 |
| three or four checked programs as text, 50 to 100 lines each, with all kinds of statements | A4 | B uses them in J1 for the first complete runs |

**Traps, lexer**

- `1..5` and `1.5`: look at two characters after the point. `w.3` is a name, a point and a number: straight after a point, read digits only, so that `s.w.3` and `a.1` never become a real.
- `Mode#Auto`, `INT#5` and `T#5s` start the same way. The word before `#` decides: a keyword of a type, `T` or `TIME`, or another name. `T` and `D` alone are names.
- `INT#-5` has its sign inside the token. `INT#5-3` is two numbers and a minus.
- Addresses: `%IX0.0`, but `w.%X3` after a point is a bit and `w.%B0` is E0204.
- A string or number that is wrong is still one token (`Bad`), so that the next one is right. Otherwise one missing quote gives an error for each word up to the end.
- A string that isn't closed ends at the end of its line.
- Columns count characters, spans count bytes. A string token holds UTF-8, its value is Latin-1: `é` is two bytes in the file and one in the program.
- A file that isn't UTF-8 gives E0107 and nothing else.

**Traps, parser**

- Nothing may recurse over the length of the source, only over its nesting. That counts for chains (see the design), `ELSIF`, lists of statements, and also for the drop of the tree.
- `TIME` before `(` is the function of R-9.1.5, elsewhere a type.
- `(` in a declaration after `:=` starts an expression or the names of a structure. `(a := ...` decides.
- `[` after `:=` is a list. `3(0)` in a list is a repetition, not a call.
- `-a ** b` is E0205, also when `-a` is the literal `-2.0`. But `x - a ** b` is fine: only the operator with one operand counts.
- `REPEAT ... UNTIL c END_REPEAT` has no `;` after `c`, but one is allowed.
- Skipping after an error must always take at least one token, or it never ends.
- Don't report E0307 "no PROGRAM" when a part or a whole file could not be read. The user would look for a second mistake that isn't there.

**Traps, checker**

- Untyped integers go from -2^63 to 2^64 - 1. Calculate in `i128` with `checked_mul`: 2^64 times 2^64 doesn't fit in `i128` either.
- `REAL#0.1` is read as `f32` from the text. Reading it as `f64` first rounds twice.
- Compare an untyped integer with an untyped real exactly (R-6.2.9). Converting to `f64` makes 9007199254740993 equal to 9007199254740992.0.
- Sizes: six dimensions with bounds in DINT overflow 64 bits. Use checked calculation, and report E0603.
- `[2000000000(0)]`: compare the count with the array before making anything of it.
- A name is unique without case, but messages show it as declared.
- `x.y` where `x` is a type and also a local variable: the variable goes first (R-4.3.3).
- `VAR_IN_OUT` of a type with another name for the same type is fine (R-4.6.1). Of a `STRING` with another length it isn't.
- The call graph has an edge for each block that is called, not for each instance that is declared. A block whose instance is only declared isn't in the depth. An instance as `VAR_IN_OUT` that is called there is an edge too.
- Keep the arguments of a call in the checked tree in the order of the text, not of the declaration. They are evaluated in that order (R-6.9.2).
- Sort the diagnostics at the end, and count only errors for `MAX_ERRORS`.

## B: the VM

**Order:** B1, B2, B3, B4, B5. Do a first version of B5 right after B1, with only integers and jumps: when an instruction costs 10 ns instead of 3, that is the moment to know it.

**Provide for A and J1**

| Helper | When | Why |
|---|---|---|
| `verify(&Program)` as a public function, with an error that has the instruction and the reason | B1 | the compiler runs it on its own result; a refusal is E0901 |
| a text form of a program, one instruction on each line with its number | B1 | debugging the emitter, and tests on its result |
| a small builder for programs in the tests, with labels for jumps | B1 | B2 to B5 |
| `Value`: one value of a variable, with read from and write to bytes by type | B4 | tests by path, the API, scenario files |
| `Artifact::encode` and `decode` | B3 | J1 runs every test program through the file |
| fault text from `VmFault`, `Program`, `Symbols` and `Lines` | B3 | R-11.1.2 |

**Traps, verifier**

- Look up every table number before using `effect()`: `Need` and `Reach` only name the entry. Check `operands_ok()` first; `MUX` with 17 inputs has a wrong effect otherwise.
- Calculate `at + len` and `count * stride` in 64 bits.
- Storing the whole stack for each jump makes 1,000,000 jumps with 60 values each take half a gigabyte. Keep the stacks as a tree instead: a node has a type and the node below it, and the same pair always gives the same node. Then a stack is one number, comparing is `==`, and a push makes at most one node.
- A jump to `end` of the function is outside it.
- `this_size` of 0 makes `ADDR_THIS 0` wrong, which is what we want. Don't make an exception.
- Two addresses at a target must have the same length behind them. Don't take the smaller one: that needs a second pass.

**Traps, VM**

- Start each scan with an empty stack and call list. The last one may have ended in a fault.
- Count one step for each instruction in the loop, and take `steps() - 1` more only in the instructions that cost more. A lookup for each instruction costs more than the work. A test compares both for all instructions.
- A BOOL in memory may have another value than 0 or 1 after a write from outside or a damaged file. `LOAD` gives `byte != 0`.
- Normalize after each integer operation: a value in a place of the stack is always extended from its own type. `WRAP` and `ADD` can share the code.
- `DIV` for ULINT needs unsigned division, `CMP_I` and `CASE` a flag. All other types are right as `i64`.
- `f as i64` in Rust drops the fraction, so round first. `core` may not have rounding to even without `std`; `state.rs` of the old VM has a function that works.
- `MIN` and `MAX` of reals: write the comparisons yourself. Those of Rust don't promise what happens with -0.0 and 0.0 (R-9.5.1).
- For `REAL` use the `f32` functions. Calculating in `f64` and rounding gives other bits.
- `libm` with `default-features = false`. Another crate can still switch `arch` on for the whole build; test the exact bits of a few results.
- Text to real: check the form yourself (R-5.3.13), then let Rust read it. Rust also accepts `1.`, `.5`, `inf` and `nan`, and gives infinity for a number that is too large.
- Real to text: take the digits from `{:e}`, which are the shortest, and place the point yourself by R-5.3.12.
- The start value of `$TIME` is 0. It only counts when `$IN` is TRUE or the timer runs, and then it was set. When it is later than the program time, the difference is 0.
- `PT` is signed and `fb.rs` takes `u64`: negative is 0.
- `fb.rs` is also used by the old VM. Add to it, and don't change it before the switch.

**Traps, file and plan**

- The current CRC goes bit by bit. For a file of 10 MB use a table.
- Names in the file can be anything. Check them (R-1.3.1, or `$` for a hidden member) before a path or a message uses them.
- `leaves` and `plan` recurse over types. `decode` must limit their depth to `MAX_TYPE_DEPTH`.
- An array of 1,000,000 structures that has changed gives 1,000,000 ranges. Stop at `MAX_COPY_RANGES` while making them, not after.
- `retain` stands only on the level where it was declared. Pass it down while walking.
- The PROGRAM has size 0, and its members can lie in the inputs and outputs (`AT`). These are never in a plan and never retained.
- `Machine::take_over` leaves out a range outside the memory. `plan` must have a test that this never happens.

## J1 and J2

What A leaves for J1:

- `plc_lang::v2::analyze(files)` gives the checked tree and the diagnostics. Without errors the tree is complete.
- `TypeTable::layout(ty)` gives size, alignment and depth of every type, also of blocks, after `check`. `types::Packer` gives the offsets of members in the same way, so the emitter must use it for structures and blocks. The members of a block are its variables of class `Var`, `Input` and `Output`, in the order of `Pou::variables`.
- `consts::evaluate(types, expression)` gives the value of a constant expression, or says why there is none. `integer_value` is the short form for a divisor or index.
- `Standard::evaluate` has the order of the source for arguments with names (R-6.9.2). `arguments` is in the order of the parameters.
- An address in `Base::Io` and in `Variable::at` has its bit in the `Address`, not in `Place::bit`.
- Inputs that a call of a FUNCTION leaves out aren't in `Call::arguments`. The emitter writes their start values.
- Not checked yet, because only the emitter knows the numbers: E0601, E0602 and E0603 for the sum of all variables. A single variable that is too large has E0603 already.
- `tests/programs/all_statements.st` has every kind of statement, and `tests/rules/support.rs` the helpers of the rule tests. `main_with(variables, statements)` puts the statements on line 5.
- Rules that are half proven by an error are still pending, with the test of that half in place: look for tests without a rule above them in `tests/rules/`.

For B: `Symbols` has the PROGRAM as a structure around everything. So a limit on the depth of types in a file must be higher than `MAX_TYPE_DEPTH`, which counts from the variable.


- `compile` runs `verify` on its result in every build, not only in tests.
- The helper for tests of rules (`compile a text, run scans, read by path`) goes to `crates/plc-lang/tests/rules/` and is the first thing in J1, with one test: `x := 1;`.
- `cargo xtask rules` reads the codes from `crates/plc-lang/src/v2/diag.rs`. The path is a constant in `xtask/src/rules.rs`, and the switch moves the file.
- The byte maps of `memory::IO_MAP` and `plc-project::address` must agree after the switch. `plc-runtime` can test that, because it sees both.

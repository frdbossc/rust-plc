# Plan for the full language

For whoever builds it, and works from this repository alone. The user asked for "a full PLC language to build on": several PROGRAMs with tasks, methods, properties, inheritance, interfaces, references, and the gaps after that.

The rules and the design are finished. What is left is building and proving, step by step. This file says in which order, how each step is tested, and when it is done.

## 1. Where to read what

| Question | File |
|---|---|
| What the user wants, and the choices that are made | [full-language.md](full-language.md) |
| What a program means: the rules, each with a number | [language.md](../language.md), chapters 16 to 20 |
| How it is built, with the alternatives and why | [language.md](language.md) in this folder, sections 14 to 21 |
| Which rules aren't built yet | [rules-pending.txt](../rules-pending.txt) |
| What the runtime, API and `plcctl` promise | [phase-1.md](phase-1.md) |
| How to work in this repository | [AGENTS.md](../../AGENTS.md) |

When this file and a rule differ, the rule counts. When a rule turns out to be wrong, change the rule first, in the same pull request, and say why.

## 2. What must stay true

These come before every feature. A step that breaks one of them isn't done.

1. **Nothing gets lost without an error.** Whatever a source says ends up in the program or gives an error. `reported.rs` makes this a matter of types, and `complete.rs` counts. New syntax goes into both.
2. **A program can't reach memory that isn't its own**, not even from a made-up `.plcb`. The verifier proves it before the first scan. What it can't prove, the VM checks at each use.
3. **The scan allocates nothing, locks nothing and waits for nothing.** Tests count this.
4. **An online change keeps values by name.** So does a restart for RETAIN.
5. **The same inputs give the same outputs, on every PC and in every test.** So tasks are switched by counted steps and never by a clock.
6. **Existing programs don't get slower** by more than 3 %, measured as in section 19 of the design.
7. **On every fault and every STOP the outputs do what [phase-1.md](phase-1.md) says.** New faults (F0006, F0007, F0008) are program errors like the others.
8. `plc-vm` and `plc-lang` keep `#![forbid(unsafe_code)]`.

## 3. Where it stands

Phase 1 (steps 1.1–1.4: frames, tasks in VM/compiler/runtime/testing/`plcctl`, two-task example, and task generator) is done and proven.

- **Proven in 1.1:** all sixteen deliberate mistakes caught, retain files round-trip byte-for-byte with pre-frame `main`, independent review signed off.
- **Proven in 1.2:** all 27 rules of 16.1–16.6 have tests and are out of `rules-pending.txt`, threaded multi-task second interpreter agrees on random multi-task programs across random slices and `slice = 1`, disjoint tasks match across all slices, all 14 deliberate mistakes caught, single-task scan speed unchanged, and independent review caught and verified fixes for 6 findings before sign-off.
- **Proven in 1.3:** `R-16.7.1`–`R-16.7.3` tested and out of `rules-pending.txt` (97 pending), real-scan + Modbus output logging (atomic commit & STOP/fault/bus-loss/watchdog turn-off), waiting online change + 8 s timeout + STOP-at-once, F0008 endless slow loop with fast task never late, zero-alloc trace `tasks_run`, 5x consecutive runtime stability runs, 8/8 deliberate mistakes caught, and independent review caught and verified fixes for 9 findings before sign-off.
- **Proven in 1.4:** `examples/press-quality/` (1 ms `Press` + 20 ms `Quality` with 3 ms switch debounce, live-zero load-cell fault detection, start-while-down interlock, 200 ms over-length protection, quality-overrun fault latch, bounded 150 ms reject pulse, and 18 scenarios passing with 0 errors and 0 warnings), 96,000-scan decoupled random-input invariant test across 4 slices, 25 hand-worked multi-task table cases + independent Python task generator (`120` generated cases / `14,715` checked results across all slices), and independent review caught and verified fixes for 11 findings before sign-off.
- **Proven in 2.1:** full lexer, contextual/reserved keywords (`R-17.1.10`), AST, parser, formatter (`plcctl fmt`), test printer, random dropped/doubled-word fuzzing, and `E0204` checker stubs for all of chapters 17 and 18 (`INTERFACE`, `METHOD`, `PROPERTY`/`GET`/`SET`/`END_GET`/`END_SET`, `EXTENDS`, `IMPLEMENTS`, modifiers, `THIS`/`SUPER`/`^`, `?=`, `NULL`); `plc-vm` `BlockInfo`, `Family`, `AS_BLOCK`, `CALL_V`, 64-bit tagged addresses across `this`/`refs`, 128-call dynamic limit (`F0007`), `F0006` (`NullRef`), `.plcb` format v6, verifier proofs, made-up/damaged file tests, zero-alloc scan + benchmark check (`100.7` us best / `108.7` us median for 10k VM statements), deliberate-mistake checks, and independent review caught and verified fixes for 6 findings + 1 re-audit regression before sign-off.
- **Proven in 2.2:** the checker of chapter 17. A test for each rule that needs no running program, each block followed with its own versions for recursion and for tasks, one program with everything of the chapter in 150 orders of parts and files and with each word left out, doubled and exchanged, habits from TwinCAT, projects at the limit of a file, and deliberate mistakes.
- **Proven in 2.3:** methods run. 40,000 random programs with blocks that extend each other do the same in the second interpreter, which looks for versions by name; 20,000 do the same when a slow task runs them in slices; 5,000 from a generator with classes of Python have its results; a table by hand. 675 older programs have the same instructions as before, and the scan is as fast (section 19 of the design).
- **Proven in 2.4:** online change and RETAIN go by name, so they needed no new code. 600 random pairs of programs in which members move between the blocks of a row, come and go, while bases are added, removed and exchanged, with timers and alarms, for an online change and a start with retained values. A table by hand, and a change over HTTP while a slow task is in a method. The trace has only inputs, outputs and tasks, so nothing of a block. `examples/device-line/` with a base block: nine scenarios, and 2,000,000 scans with random inputs against a model of its own.
- **Proven in 3.1**, with programs and values made by hand, because the checker knows neither yet: each address with each number, and 240,000 random values, in an interface or reference reach a whole variable of the right type, or stop with F0005 or F0006 and change nothing. 6,000 random pairs of programs with about 25,000 references, half as an online change and half as a start with retained values, against a model that goes by paths; some had bits that no program makes. A slow task that holds an address and a copy of a reference in its frame while a change waits, and a STOP. Each form of a value from HTTP, MCP and in scenarios, also for what is around it, and a retain file with 1,000 other values in it. Twenty deliberate mistakes: three weren't seen at first, and now each one is.
- **Still open from 3.1:** an outside review was stopped halfway. It found no value that reaches a wrong variable, one mistake that matters for step 4, and five suspicions. Hostile files and slow tasks weren't looked at. Statements with REAL are 4.8 % slower. All of it is in [step-3-2.md](step-3-2.md).
- **Next:** step 3.2 (the checker and emitter for interfaces). Nothing of it is written; the design, the traps and the order of work are in [step-3-2.md](step-3-2.md). The VM checks a value with a table of the places of its type, and section 17 of the design tells why. The instructions `TO_REF`, `DEREF` and `CAST` and the file need no change for it, nor for step 4.

## 4. The steps

One pull request for each step. The numbers are those of section 20 of the design. Don't start a step before the one in front of it is in `main`, except where the table there says that two people can work at the same time.

### 1.2 Tasks in the VM and the compiler

**Build**
- `plc-vm`: `Task` and `TaskInfo`, marks (one bit for each instruction), the slice, the inputs, outputs and time of a run, F0008. The second loop is another `run::Hook`. The normal loop never looks at the marks.
- `plc-vm`: the interface that the runtime needs: `drop_runs`, `hold`, `is_open`, `tasks`. See "The runtime" in section 15.
- `plc-lang`: more than one PROGRAM (R-16.1), marks at each statement and each pass of a loop, `written` for each task, E0314, W0106, W0107.
- `scan_us` in the program, so that a PLC with another scan time can refuse it.
- `plc-project`: only the JSON schema is missing (`schemas/machine.schema.json`: `[[tasks]]`, `steps_per_slice`, `call_memory_kib`).

**Prove**
- The second interpreter runs each task on a thread of its own, and lets it go on for exactly the number of marks that the VM passed. Random programs, random slices, also a slice of 1 step.
- Programs whose tasks share nothing give the same with every slice.
- By hand: `Count := Count + 1` in both tasks loses nothing; a structure of 10,000 bytes is never seen half; the table with six scans in R-16.2.
- Damaged files with marks in wrong places can't do harm.
- Time: putting a task aside and taking it back; a program with one task is as fast as before.

**Done when** the rules of 16.1 to 16.6 have tests and are out of `rules-pending.txt`.

### 1.3 Tasks in the runtime and the tools

**Build**
- `plc-runtime`: the scan in the order of section 15, the states of tasks in the status and in `/metrics`, events for starts that were left out, the online change that waits (R-16.7), the trace with a bit for each task.
- `plc-testing`: the same `Machine::scan` with the same slice. `restart = "stop"` drops the runs. A failed `expect` says so when the PROGRAM hasn't ended a run in that step.
- `plcctl`: `deploy` waits until each task has ended one run, at most 30 s; it warns when a scan with a full slice takes more than half of the scan time. Names are looked for in every root.
- `program_file::load` compares the slice, the tasks and the scan time with the project.
- Take away the refusal of `[[tasks]]`, last of all.

**Prove**
- With the real scan and a Modbus device that logs its outputs: outputs of a slow task go out together at the end of its run; STOP, a program error, a lost bus and the watchdog turn them off while a run is open; after a START they are off until its first run ends.
- An online change while a slow task is in the middle of a long run: it waits, the fast task goes on in every scan, no value is lost, and a STOP lets it through at once.
- An endless loop in the slow task ends with F0008, and the fast task was never late before that.
- The runtime tests five times in a row on a PC with busy CPUs.

### 1.4 An example with two tasks

`examples/` gets the press and its quality task from section 21, with scenarios. Look at it as somebody who will copy it: two faults at the same time, STOP and START in the middle, a button that sticks. **Both older examples had a real mistake that only a check with random inputs over many scans found**, so make one here too.

### 2.1 to 2.4 Methods, properties and inheritance

**Before 2.1**, somebody with edition 4 of IEC 61131-3 (2025) compares its properties with chapter 17. Without that text, keep to chapter 17 and say so in the pull request.

**Build**
- 2.1: the parser and the printer of the tests for all of chapters 17 and 18, in one go. An interface gives E0204 until step 3.1. In the VM: families, `AS_BLOCK`, `CALL_V`.
- 2.2: the checker: who can use what, `EXTENDS`, `OVERRIDE`, `FINAL`, `ABSTRACT`, `THIS`, `SUPER`, and calls that come back (R-17.6).
- 2.3: layout, emitter, `complete.rs`, F0007.
- 2.4: online change, RETAIN and paths with inherited members.

**Prove**
- The second interpreter looks for the version of a method by the block of the instance and its name, and knows nothing of families.
- A generator in Python with real classes: random blocks that extend each other, with overrides and `SUPER`.
- `complete.rs`: each block that isn't abstract has a function in each of its families. Otherwise a missing version is F0005 in the machine.
- By hand: a timer and an `ALARM` in a base block, in two instances; a method that calls the same method of another instance; 128 open calls and one more.
- Only `CALL_V` checks something when the program runs. `CALL` stays as it is.

### 3.1 and 3.2 Interfaces

**Done** on `feat/step-3`: memory layout, `.plcb` v8, retain v4, online-change translation, API/MCP/OPC UA/scenarios, and the full chapter 18 checker, emitter, `?=`, `F0006`, second interpreter, independent Python generator (`objects.py`), compiled online-change tests, and `examples/device-line/`.

**Build** the form of references and interfaces in memory, their place in `Symbols`, the translation at an online change, and what the API, scenarios, OPC UA and the trace show (a path, or `NULL`). Then the checker and emitter for chapter 18, `?=` and F0006.

This is the most dangerous step: here a value in memory decides which code runs and which memory it changes.

**Prove**
- Made-up files and made-up values: whatever bits stand in an interface or a reference, the program can only reach variables of the right type, never an output, a frame or another block. Test it with random bits.
- Nobody can write them from outside: the API, MCP, OPC UA, a scenario and the retain file.
- An online change that adds, moves and removes what they point to. What is gone becomes `NULL`, and the report says so.
- Measure the translation. The limit of 4,096 (R-19.4.4) rested on a guess of 0.2 microseconds for each. Measured: 0.02 in a normal program, and about 0.4 in the worst one that the limits allow, so it stays.
- The line of fifty devices as an example, with alarms, and with random inputs.

### 4.1 and 4.2 References

The checker and emitter for chapter 19, and the recipe manager as an example. Prove it with a generator that builds random lists and trees, and changes the program while references point into them.

### 5.1 and 5.2 The gaps

Namespaces and `USING`; dates and the clock; `ARRAY[*]`; enumerations with a base type; the bits of a value. Each one alone. Before the dates, compare the names of the parameters (R-20.2.5) with the standard. `UNION`, subranges, `WSTRING`, `CHAR` and `CLASS` are left out, with the reasons in 20.5 and 20.6.

**Ask the user before step 5:** are letters outside Western Europe needed in texts of the PLC itself? If yes, UTF-8 strings come in here.

## 5. How each step is tested

A step needs all of these. They find different mistakes: in the first compiler, each one found something that the others had missed.

1. **A test for each rule**, with its number above it. The rule leaves `rules-pending.txt` in the same change.
2. **A table by hand** (`crates/plc-lang/tests/tables`): programs with results that a person has worked out, and never copied from the output.
3. **Random programs against the second interpreter** (`tests/compare`). It reads the same checked tree, so it can't see a mistake of the checker.
4. **A generator with its own model** (`tests/tables/generators`), which shares nothing with the compiler. This one does see mistakes of the checker.
5. **Damaged and made-up files** for each new instruction and each new part of the file (`plc-vm/tests/vm`), with the memory that they need.
6. **Source text that is wrong**: words left out, doubled and exchanged. Either an error, or a program that says the same.
7. **Online change and RETAIN**, also with the feature in the middle of something.
8. **No allocation in the scan**, and the time of the scan.
9. **Deliberate mistakes.** Take each new check away once, and see a test fail. A test that never failed proves nothing. One of ours had passed for weeks, because its files were refused before the part that it was about.
10. **`plcctl fmt`** knows the new syntax: a formatted program compiles to the same, twice is the same as once, no comment is lost. **`plcctl explain`** has a text for each new code.
11. **By hand**, as a user: a new project in an empty folder, typical mistakes, a change while it runs.

Then `cargo xtask ci` on a clean tree. It runs on Linux. CI also tests the crates that people use on Windows there.

## 6. Review

After each step somebody who didn't write it looks at it: another agent in a new conversation, with the code, the rules and this question: "Find a program that does something else than the rules say, or something that is lost without an error." Give that reviewer no list of what you tested. The review of the first compiler found programs in which a statement had disappeared, after all tests were green.

The reviewer says at the end whether they would switch real outputs with it. The pull request goes in after a yes.

## 7. Traps

- **A new instruction** changes `op.rs` (the table, `effect`, `static_access`, `steps`), `verify.rs`, `run.rs`, `listing.rs`, the table `EFFECTS` in `tests/vm/verify.rs`, the generator in `tests/vm/random.rs`, and section 4 of the design.
- **A change of the file** needs a new `FORMAT_VERSION` and the test of its bytes in `tests/vm/file.rs`.
- **`plcctl check` reads instructions** in `plc-cli/src/hardware.rs` to find outputs that are written twice. A change of what the compiler emits can break that silently. Better: let it read the checked tree.
- **`REF_ARG` stands directly before its call.** Another call in between overwrites it.
- **Hidden references are 0 at each call.** Only one test catches it: `a_hidden_reference_starts_at_address_0`.
- **The result of a call** stays valid only because later calls lie behind it. Whoever touches `temps.end` or `release` can break that.
- **The step counter has a sign on purpose.** Without it, a refused program ran for ever.
- **`VAR_IN_OUT` can't go over the value stack**: that has 64 places, and R-12.1.10 allows 65,536.
- **Tasks count scans, timers count time** (R-16.2.1). After a lost scan the two differ, and that is right.
- **Speed:** one build against one build says nothing about 3 %. The same code runs up to 10 % faster or slower at another start in a cache line. The check in CI only sees slowdowns of several times. Section 19 has the way to measure.
- **When the loop gets slower:** count the accesses to `(%rsp)` with `objdump`, move state that is rarely used into `Call`, move large match arms into functions with `#[inline(never)]`, and only then think of combined instructions.

## 8. Not a part of the language, and still open

- Three small points of an outside check of the tasks, which found no mistake in 12,000 random programs: the status of the terminals (`IO_AI_ERROR` and the others) isn't frozen for a slow run, while R-16.4.1 says "all inputs"; if RESET and START ever came in one turn of the scan, the safe outputs would stay until the first run ends, so clear the outputs whenever a run begins after another state; and F0008 names the task that was starved, and could also name the one that used the slices.
- Two small points of the outside review of methods: two instances of a block that writes a fixed output write the same one, and nothing warns; and `EXTENDS` of a `FINAL` block can give a second error for the same mistake.
- Two people who deploy at the same moment: `PUT /api/program?replaces=CRC`, with 409 when another program runs. It must be a query, because `plcctl serve` doesn't pass on unknown headers.
- One lamp and one reset button for all alarms of a program.
- The open line at 4.6 in [PLAN.md](../../PLAN.md): small points of the alarm list.
- Pull request 21 (EtherCAT) had no independent review.
- Nothing has run on real EtherCAT hardware or with a real-time kernel yet.

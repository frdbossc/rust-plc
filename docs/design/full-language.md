# The full language

The user wants "a full PLC language to build on". This is the order for it: what has to be possible, and the choices that are made already. The rules themselves come in `docs/language.md`, each with a number and a test.

Three things stay as they are: a program that compiles never leaves something out without an error, a program can't reach memory that isn't its own, and an online change keeps the values by name.

## 1. More programs, and tasks

- A project has one or more PROGRAMs, each with its own variables (`Main.Count`, `Vision.Count`).
- `machine.toml` says which programs run when, and in what order. A project with one PROGRAM needs none of this.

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

- `every_ms` is a multiple of the scan period. A task with a shorter time goes before one with a longer time.
- A long slow task must not make the fast one late. The VM can put the slow task aside just before a statement or a new pass of a loop, and go on with it after the next fast one, on the same thread. So no statement is ever cut in two. No second thread touches the memory of the program.
- What a task sees of inputs, outputs and variables of another task while it is put aside must be simple to explain, and safe by default.
- An online change, a fault, the watchdog, `TIME()`, timers, alarms, the copy for readers and the tests of a project work with all of this.

## 2. Methods, properties and inheritance

- `METHOD` in a FUNCTION_BLOCK, with inputs, outputs, `VAR_IN_OUT`, own variables and a result; `PUBLIC`, `PRIVATE`, `PROTECTED`, `INTERNAL`. Without one it is `PUBLIC`, as in TwinCAT.
- `PROPERTY` with `GET` and `SET`, as in TwinCAT, because everybody uses it.
- `EXTENDS`, `OVERRIDE`, `FINAL`, `ABSTRACT`, `THIS` and `SUPER`.
- `ALARM`, timers and every other instance work inside all of this.

## 3. Interfaces

- `INTERFACE` with methods and properties, `EXTENDS` for interfaces, `IMPLEMENTS` for blocks.
- Variables, parameters and arrays of an interface type. So one loop can run fifty different devices.
- A call on an empty one stops the program with file and line, and a program can ask first whether there is something in it.

## 4. References

- `REF_TO`, `REF()`, `^`, `NULL` and the test for `NULL`, as in the third edition of IEC 61131-3.
- A reference always points to a variable of the right type, or to nothing. There is no arithmetic with addresses and no conversion from a number, because one wrong address could switch an output. This is the one place where TwinCAT and CODESYS allow more.
- A reference can't outlive what it points to, so not to a temporary variable.
- After an online change it points to the variable with the same path. When that is gone, it is `NULL`, and the report tells it.
- Interfaces follow the same rules.

## 5. The other gaps of section 15.1

`NAMESPACE` and `USING`; `DATE`, `TIME_OF_DAY`, `DATE_AND_TIME` with the clock of the PC; `LTIME`; `WSTRING`; subranges; `ARRAY[*]`; enumerations with another base type; `UNION`. Each one is either built, or left out with a reason that convinces.

Ladder and function block diagrams, and the import of SCL and TwinCAT files, are not a part of this. Libraries as git packages (PLAN 8.6) follow when namespaces are there.

## 6. Order

1. Several programs and tasks
2. Methods, properties, inheritance
3. Interfaces
4. References
5. The other gaps

Each one is complete before the next: rules, compiler, VM and verifier, online change, tests by an independent way, an example, review, merge.

# Step 3.2: interfaces that run

This is the design for step 3.2 of [full-language-plan.md](full-language-plan.md), and the findings on step 3.1 that are still open. None of 3.2 is written yet. The design comes from reading the code at `933dc71`. It wasn't tried, so where the code disagrees, the code is right.

Fold what stays true into [language.md](language.md) when the step is done, and delete this file.

## 1. What is there

- The parser, `plcctl fmt` and the test printer know all of chapter 18, with `?=` and `NULL`.
- The VM has `TO_REF`, `DEREF kind len`, `CAST kind` and `CALL_V`.
- Online change, RETAIN, the API, MCP, OPC UA and scenarios know interfaces. This was proven with programs made by hand, never with a compiled one.

The checker refuses interfaces with E0204 in these places of `crates/plc-lang/src`:

| File | Where |
|---|---|
| `check/declarations.rs` | `declare` and `declare_pou` |
| `check/statements.rs` | `Stmt::Cast` |
| `check/expressions.rs`, `check/places.rs` | `Expr::Null` |
| `complete.rs` | `missing` also refuses `INTERFACE` and `IMPLEMENTS` |

`REF_TO` stays E0204 until step 4.

## 2. Findings on step 3.1

An outside reviewer looked at `933dc71`, but was stopped halfway.

**Nothing wrong found** in what the reviewer reached, against a model of its own: 14,991 versions of programs with 163,751 places, 564,280 uses of `DEREF` with right and random bits, 8,428 online changes, 2,998 changes back and 3,564 starts with retained values. That model was never seen to fail, because no mistakes were planted in it yet. 22 of its small programs were refused by the verifier, and nobody has looked at why (seeds 103 and 599).

### Proven

**F1, medium, before step 4.** A structure can't have a reference to an array of itself: `Node : STRUCT Kids : REF_TO ARRAY[1..3] OF Node; END_STRUCT`. R-19.1.2 and R-19.1.3 allow it, and a tree is written like this. `Symbols::check` refuses it in every order of the types, because a reference may point to a later type only when that is a structure (`crates/plc-vm/src/check.rs`, lines 138 to 142).
Either also allow a later array there, when the way to its elements reaches a structure, and then look again at everyone who walks through types (`type_name`, and `compare` in `plan.rs`). Or refuse it in chapter 19 with a message of its own. It doesn't change the 8 bytes or the file, so 3.2 can go first.

### Suspicions, from reading only

- **S1. Hidden members.** `links()` and `each_link` in `refs.rs` skip hidden members, but an online change copies them. A reference in one would keep its old address, and could reach a wrong variable without a message. The compiler makes none today. **Don't put an interface in a hidden member** until `check` refuses it or the change translates it.
- **S2. Memory with a made-up retain file.** A start has no limit on the rows (`plan.rs`, line 110), and `moves` copies the whole list at each level of types (line 797). Not measured.
- **S3. A guess that stays.** `matches` in `plan.rs` (line 300) writes down "true" before it has compared, for types that refer to themselves. Answers for other types that were found in between keep it, also when it turns out false. The repair of F1 may make this reachable.
- **S4. `cleared` can be missing** in the answer to a deploy, when the old program isn't back yet (`desk.rs`, line 461). No way to get there was found.
- **S5. Many rows with `REF_TO DINT`.** A structure with n members of that type gives n rows for each element, so 90,000 structures with three DINT would be refused (R-12.1.12), although nobody refers to them. Decide this before step 4.

### Not looked at yet

In this order:
1. Hostile and damaged files: `.plcb` version 8, retain files of version 3 and 4, a wrong `numbered`, symbols that overlap, and the time and memory of `decode`. Take S1 and S2 along.
2. A slow task that is put aside while a change or a STOP comes.
3. The ways in from outside: MCP, scenarios, OPC UA, alarms.
4. Deliberate mistakes for two late corrections: `last_change` in `desk.rs`, and the joining of rows in `moves_of_elements` in `plan.rs`.

### Speed

Statements with REAL are 4.8 % slower than before 3.1, over the limit of 3 %. The mean of all 19 lines is +0.3 %, and the other 18 lie between -2.0 and +1.9 %. That was accepted for 3.1. The cause isn't proven; the place of the code in the loop is the best guess. Measure again at the end of 3.2. More than 5 %, or other lines that get slower too, has to be solved.

## 3. The design

### How it is kept in the checked tree

1. `PouKind::Interface`, and `Type::Interface` with the `PouId`, the name and the interfaces that it extends. Then `TypeTable::converts` does the widening everywhere, also for `=>`. Size and alignment are 8. `PouInfo.block` stays `None`.
2. Methods, GET and SET of an interface are abstract POUs with the interface as `owner`. Each has a family of its own.
3. `Pou.implements` is the complete list, through `EXTENDS` of blocks and of interfaces. `is_subtype` and `Checked::is_a` use it. The call graph, the tasks and `versions::totals` then follow.
4. A method of a block keeps its own family. Each block that isn't abstract is **also** added to `versions` of every interface family that it serves.
5. New kinds of expression: `Link(place)` for the address of an instance, and `Cast(inner)`. `h ?= d` is an `Assign` with a `Cast` as its value. `NULL` is `Const(Value::Int(0))` with the type of the interface.
6. Only inside the checker: `Operand::Instance` and `Operand::Null`. `expression()` turns what is left over into the error of today, so only assignments, arguments, `=`, `<>` and `?=` see them. `wanted` must not decide what something means; it is only for help texts.

### Checker

- **Order.** Interfaces need an order of their own, bases first. `declare_property_types` and `resolve_members_and_families` only walk `fb_order`.
- **`IMPLEMENTS` (R-18.1.3).** Compare each member of each interface with that of the block: public, and the same signature (E0316). A block may have a SET that the interface doesn't ask for. An abstract block may leave members out, and a block that extends it is then checked in full.
- **Words and sections.** `PRIVATE` and the like in an interface are E0315. VAR sections are refused.
- **Limits.** More than 32 interfaces is E0601.
- **Constants.** An interface anywhere inside a constant is E0305.
- **E0317** is in the language document but not in `diag.rs`. It needs the code, a text for `plcctl explain` and a line in chapter 13.
- **Start values.** A new kind of `Start` with the variable and its constant members and indexes. `single_start` refuses variables, so this needs a way of its own, with the limits of R-19.2.4. In a `TYPE`, allow only global instances. It counts as a use for W0102.

### Emitter

- **The call `d.M(args)`:** load `d`, `DEREF kind 1`, `REF_SET` into a hidden reference of length 1, then the arguments, then `REF_GET` and `CALL_V`. So F0006 comes before the arguments run, and an argument that changes `d` doesn't change which instance is called. For `d.P := F()` the value comes first (R-17.2.1). Write both in the rules.
- **The value of an instance:** its address, `AS_BLOCK`, `TO_REF`. `THIS` and a `VAR_IN_OUT` have their number already, so they need no `AS_BLOCK`.
- **Numbers.** Every block that has an instance and implements something gets one in `Tables::new`. Otherwise `THIS` has none, and `TO_REF` gives F0005.
- **`kind` in the instructions** is the number of the type in the symbols, and those are made after the code. Put all interfaces first in `Symbols.types`, so the number is known early. That also covers interfaces that are only in frames.
- **`is`** in `emit/symbols.rs`: the block itself, its interfaces, and the base blocks that the symbols already have. No other change to the form of 3.1 is expected.
- **E0601 for R-19.4.4:** next to `count_alarms`, with `symbols.count_links() > MAX_LINKS`. `decode` already refuses such a file.
- **Start values as bytes:** `Starts` needs `Homes` and `Tables`. Use `plc_vm::link(address, number)`.

## 4. Traps

These go wrong without an error of the Rust compiler.

1. `record_method_call_site` falls through to `Direct`, and then the edge in the call graph disappears. Use `ViaInOut`.
2. `dispatch_version` must give `None` for an interface, also for `Line[i].Start()`.
3. `resolve_family_on_block` compares `m.family == family`. For the family of an interface, look in `versions`.
4. `versions::callee` gives `Who::Nobody` for what isn't a block, and `Instance` when there are steps. Test for an interface first, or frames, references and outputs are counted too low.
5. `Tables::new` returns early without families, and keeps only blocks whose way holds a root. Use `is_a`.
6. `Tables::build` takes the lengths of `VAR_IN_OUT` from a version that it found. An interface without any instance has none, so take them from the declared method. Otherwise expect E0901.
7. `walk_call` in `tasks.rs`: don't report an interface variable as an instance that is used or written. That gives false errors when two tasks call through one.
8. These have `_ =>` arms that need the interface: `mem_type`, `TypeTable::layout`, `start_value` in `emit/mod.rs`, `is_default_value`, `no_member`.
9. `is_plain` only looks at the indexes of `Load`. `Link(Pumps[i])` can stop with F0001 too.
10. `check/calls.rs` and `apply_steps` match only `Type::Block(..)`.
11. In `complete.rs`, work out "implements" from the source, and not from the list of the checker.
12. The message and the rule of R-12.1.12 must also name blocks that implement an interface.

## 5. Still to decide

- What may stand to the right of `?=`. Planned: only an interface value, otherwise E0401.
- A call through an interface variable of another PROGRAM. Planned: allowed, because reading it is.

## 6. Order of work

1. The open points of 3.1: the deliberate mistakes for the two late corrections, the reviewer's model as a test of the repo, and the files.
2. Checker and emitter. Keep the E0204 until both work, so that each commit is green.
3. The second interpreter and the generators (`tests/compare`, `tests/tables/generators/objects.py`). Remove the list `later` in `tests/compare/coverage.rs`, which skips the three new instructions.
4. Online change with compiled programs.
5. `examples/device-line` with an array of an interface and one loop for all devices, and scenarios for it.
6. Documents, the list of rules and the plan. Of chapters 18 and 19, R-19.3.1, 19.3.2 and 19.4.1 to 19.4.3 have tests already.

Put each change to `refs.rs`, `plan.rs` or `numbered` in a commit of its own. All safety rests on the list of places there.

## 7. Proofs

Besides everything in section 5 of the plan:

- **The second interpreter** keeps a reference as a path and never as an address. Compare the paths, and the place of F0006.
- **A generator with its own model.** The interpreter reads the same checked tree, so it can't see a mistake in `implements` or the families. Cover several interfaces, one that is reached in two ways, methods from a base block, abstract blocks in between, and `?=`.
- **Online change:** a block gains or loses an interface, an interface gets another name, an instance moves or goes, and a slow task has an interface in its frame.
- **A function in the arguments that changes `d`.**
- **Old programs stay the same:** without interfaces, the same instructions as at `933dc71`.
- **Deliberate mistakes:** at least for traps 1, 4, 5, 7 and 9, and for the order in a call.
- **An outside review** of 3.1 and 3.2 together, in a new conversation.

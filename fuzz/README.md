# Fuzzing & Concurrency Verification

This repository ships `cargo fuzz` targets for every parser and exhaustive `loom` + `miri` checks for `plc-rt`'s lock-free buffers.

## Fuzz targets (`fuzz/`)

| Target | Parser covered |
| --- | --- |
| `lang_compile` | `plc-lang` lexer, parser, type checker, bytecode emitter, and verifier |
| `vm_decode` | `plc-vm` `.plcb` binary decoder (raw + CRC-framed), symbol decoder, verifier, and single-scan execution |
| `project_parse` | `plc-project` `machine.toml`, `tags.toml`, and IEC address parser |
| `scenario_parse` | `plc-testing` `tests/*.toml` scenario parser |
| `retain_decode` | `plc-runtime` `PLCR` retain snapshot binary decoder (raw + CRC-framed) |

Run any target with `cargo-fuzz` on nightly:

```bash
cargo +nightly fuzz run lang_compile -- -max_total_time=60
cargo +nightly fuzz run vm_decode -- -max_total_time=60
cargo +nightly fuzz run project_parse -- -max_total_time=60
cargo +nightly fuzz run scenario_parse -- -max_total_time=60
cargo +nightly fuzz run retain_decode -- -max_total_time=60
```

The programs in `crates/plc-lang/tests/programs` have every kind of part and statement, with methods, inheritance and calls that come back. They are good seeds, as a second folder that only is read:

```bash
cargo +nightly fuzz run lang_compile fuzz/corpus/lang_compile crates/plc-lang/tests/programs -- -max_total_time=60
```

## Lock-free buffer verification (`plc-rt::spsc` & `plc-rt::triple_buffer`)

```bash
# Exhaustive weak-memory model checking via loom
cargo test --manifest-path verification/loom/Cargo.toml --release

# Undefined-behavior & data-race checking via Miri
cargo +nightly miri test -p plc-rt --lib -- spsc triple_buffer
```

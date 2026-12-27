.PHONY: all check fmt lint test twin build build-ethercat run hmi mcp bench clean

all: check test build

fmt:
	cargo fmt --all

check:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo clippy --workspace --all-features --all-targets -- -D warnings

lint:
	cargo clippy --workspace --all-features --all-targets -- -D warnings

test:
	cargo test --workspace --all-features

twin:
	cargo test -p plc-runtime --test virtual_commissioning -- --nocapture

build:
	cargo build --release

build-ethercat:
	cargo build --release --bin plc-runtime --features plc-runtime/ethercat

run:
	cargo run --release --bin plc-runtime -- --project examples/packaging-cell --period-us 1000 --no-rt

hmi:
	cargo run --release --bin plc-runtime -- --project examples/packaging-cell --period-us 1000 --no-rt --http 127.0.0.1:8080 --opcua-port 4840

mcp:
	cargo run --release --bin plc-runtime -- --period-us 1000 --no-rt --mcp-stdio

bench:
	cargo run --release --bin plc-runtime -- --headless --no-rt --period-us 500 --duration-s 5

clean:
	cargo clean
	rm -f plc_retain.bin plc_retain.bin.tmp

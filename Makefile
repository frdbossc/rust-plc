.PHONY: all check fmt test build build-ethercat run bench clean

PROJECT ?= examples/conveyor-sorter

all: check build

fmt:
	cargo fmt --all

check:
	cargo xtask ci

test:
	cargo xtask test

build:
	cargo build --release

build-ethercat:
	cargo build --release --bin plc-runtime --features plc-runtime/ethercat

# Builds the project and runs it on the simulator, with the web page on http://127.0.0.1:8080
run:
	cargo run --release --bin plcctl -- build $(PROJECT)
	cargo run --release --bin plc-runtime -- --project $(PROJECT) --fieldbus sim --no-rt

bench:
	cargo run --release --bin plcctl -- build $(PROJECT)
	cargo run --release --bin plc-runtime -- --project $(PROJECT) --fieldbus sim --no-rt --http off --period-us 500 --duration-s 5

clean:
	cargo clean

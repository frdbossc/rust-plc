//! `execute` must not allocate. `allocation_counter` counts what the global allocator gets from
//! this thread.

mod common;

use allocation_counter::measure;
use common::{Io, Rng};

#[test]
fn a_scan_does_not_allocate() {
    let control = measure(|| drop(std::hint::black_box(vec![1u8; 100])));
    assert_eq!(control.count_total, 1, "the counter must work");

    let mut rng = Rng(3);
    for _ in 0..2_000 {
        let program = rng.valid_program();
        let mut state = rng.state();
        let mut io = Io::new();
        rng.inputs(&mut io);
        let scan = measure(|| {
            for _ in 0..3 {
                let _ = std::hint::black_box(state.execute(&program, 1_000_000, &mut io));
            }
            std::hint::black_box(state.vars());
        });
        assert_eq!(scan.count_total, 0);
    }
}

//! The functions that the scan of the new VM calls don't allocate.

use allocation_counter::measure;
use plc_vm::blocks::{run, run_alarm};
use plc_vm::num::*;
use plc_vm::text::*;
use plc_vm::{Block, Cmp, IntType, Math1, Math2, Math3};
use std::hint::black_box;

const REALS: [f64; 10] = [
    0.0,
    -0.0,
    0.5,
    -2.5,
    1.0e-310,
    1.0e-7,
    12345.678,
    1.0e300,
    f64::INFINITY,
    f64::NAN,
];

#[test]
fn no_function_allocates() {
    let control = measure(|| drop(black_box(vec![1u8; 100])));
    assert_eq!(control.count_total, 1, "the counter must work");

    let calls = measure(|| {
        for v in REALS.map(black_box) {
            let x = v as f32;
            for &math in Math1::ALL {
                black_box((math1_32(math, x), math1_64(math, v)));
            }
            for &math in Math2::ALL {
                black_box((math2_32(math, x, 3.0), math2_64(math, v, 3.0)));
            }
            for &math in Math3::ALL {
                black_box((math3_32(math, 1.0, x, 3.0), math3_64(math, 1.0, v, 3.0)));
            }
            for &cmp in Cmp::ALL {
                black_box((cmp32(cmp, x, 1.0), cmp64(cmp, v, 1.0)));
            }
            for &w in IntType::ALL {
                black_box((f32_to_int(x, w), f64_to_int(v, w)));
            }
            black_box((trunc32(x), trunc64(v)));
        }
    });
    assert_eq!(calls.count_total, 0, "num");

    let long = black_box([254u8; 255]);
    let digits = black_box(*b"\x0b -123.4e+56 ");
    let calls = measure(|| {
        let a = Text::new(&long, 254);
        let b = Text::new(&digits, 254);
        let mut out = [0; 254];
        black_box(copy(a, &mut out));
        black_box((len(a), find(a, b)));
        for &cmp in Cmp::ALL {
            black_box(compare(cmp, a, b));
        }
        black_box((left(a, 3, &mut out), right(a, 3, &mut out)));
        black_box((mid(a, 3, 2, &mut out), delete(a, 3, 2, &mut out)));
        black_box((replace(a, b, 3, 2, &mut out), insert(a, b, 2, &mut out)));
        black_box(concat(a, b, &mut out));
        let mut target = [0; 20];
        store(&mut target, 10, &out);
        black_box(target);
        black_box((
            int_to_str(i64::MIN, false, &mut out),
            int_to_str(-1, true, &mut out),
        ));
        black_box(bool_to_str(true, &mut out));
        for v in REALS.map(black_box) {
            black_box((f32_to_str(v as f32, &mut out), f64_to_str(v, &mut out)));
        }
        for text in [a, b] {
            for &ty in IntType::ALL {
                black_box(str_to_int(text, ty));
            }
            black_box((str_to_bool(text), str_to_f32(text), str_to_f64(text)));
        }
    });
    assert_eq!(calls.count_total, 0, "text");

    let mut memory = black_box([1u8; 32]);
    let calls = measure(|| {
        for &block in Block::ALL {
            for now in [0, 5, i64::MAX, i64::MIN] {
                run(block, &mut memory, black_box(now));
                run_alarm(&mut memory, black_box(now), true);
            }
        }
        black_box(&memory);
    });
    assert_eq!(calls.count_total, 0, "blocks");
}

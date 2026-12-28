//! The standard blocks of chapters 9.2 to 9.4 and 9.10. The members are those of an instance, in the
//! order in which a program sees them, with the hidden ones at the end.

use plc_vm::Block;

use crate::interpreter::V;

fn on(value: &V) -> bool {
    match value {
        V::Bool(value) => *value,
        other => panic!("{other:?} as a BOOL"),
    }
}

fn int(value: &V) -> i128 {
    match value {
        V::Int(value) => *value,
        other => panic!("{other:?} as an integer"),
    }
}

pub fn run(block: Block, m: &mut [V], now: i128) {
    match block {
        Block::Ton | Block::Tof | Block::Tp => timer(block, m, now),
        Block::RTrig | Block::FTrig => {
            let (clk, before) = (on(&m[0]), on(&m[2]));
            let is_edge = if block == Block::RTrig {
                clk && !before
            } else {
                !clk && before
            };
            m[1] = V::Bool(is_edge);
            m[2] = V::Bool(clk);
        }
        Block::Sr => m[2] = V::Bool(on(&m[0]) || (!on(&m[1]) && on(&m[2]))),
        Block::Rs => m[2] = V::Bool(!on(&m[1]) && (on(&m[0]) || on(&m[2]))),
        Block::Ctu => {
            let edge = on(&m[0]) && !on(&m[5]);
            let mut cv = int(&m[4]);
            if on(&m[1]) {
                cv = 0;
            } else if edge && cv < 32767 {
                cv += 1;
            }
            (m[3], m[4], m[5]) = (V::Bool(cv >= int(&m[2])), V::Int(cv), m[0].clone());
        }
        Block::Ctd => {
            let edge = on(&m[0]) && !on(&m[5]);
            let mut cv = int(&m[4]);
            if on(&m[1]) {
                cv = int(&m[2]);
            } else if edge && cv > -32768 {
                cv -= 1;
            }
            (m[3], m[4], m[5]) = (V::Bool(cv <= 0), V::Int(cv), m[0].clone());
        }
        Block::Ctud => {
            let up = on(&m[0]) && !on(&m[8]);
            let down = on(&m[1]) && !on(&m[9]);
            let (pv, mut cv) = (int(&m[4]), int(&m[7]));
            if on(&m[2]) {
                cv = 0;
            } else if on(&m[3]) {
                cv = pv;
            } else if up && !down && cv < 32767 {
                cv += 1;
            } else if down && !up && cv > -32768 {
                cv -= 1;
            }
            (m[5], m[6], m[7]) = (V::Bool(cv >= pv), V::Bool(cv <= 0), V::Int(cv));
            (m[8], m[9]) = (m[0].clone(), m[1].clone());
        }
        Block::Alarm => panic!("an alarm needs its properties"),
    }
}

/// Chapter 9.10. `Signal`, `Delay`, `Ack`, `Active` and `Waiting`, then `Signal` and `Ack` of the
/// last call, how long the signal is there, and the time of the last call.
pub fn alarm(m: &mut [V], now: i128, needs_ack: bool) {
    let (signal, delay, ack) = (on(&m[0]), int(&m[1]), on(&m[2]));
    let is_pressed = ack && !on(&m[6]);
    let mut waiting = on(&m[4]) && !is_pressed;
    let since = match signal && on(&m[5]) {
        true => (int(&m[7]) + now - int(&m[8])).min(delay.max(0)),
        false => 0,
    };
    let active = signal && since >= delay;
    if active && !on(&m[3]) {
        waiting |= needs_ack;
    }
    (m[3], m[4]) = (V::Bool(active), V::Bool(waiting));
    (m[5], m[6]) = (V::Bool(signal), V::Bool(ack));
    (m[7], m[8]) = (V::Int(since), V::Int(now));
}

fn timer(block: Block, m: &mut [V], now: i128) {
    let (input, pt, before) = (on(&m[0]), int(&m[1]).max(0), on(&m[4]));
    let (mut q, mut et) = (on(&m[2]), int(&m[3]));
    // What passed since the last call.
    let passed = now - int(&m[5]);
    match block {
        Block::Ton => {
            et = match (input, before) {
                (false, _) | (true, false) => 0,
                (true, true) => (et + passed).min(pt),
            };
            q = input && et >= pt;
        }
        Block::Tof => {
            if input {
                (q, et) = (true, 0);
            } else if q {
                et = if before { 0 } else { (et + passed).min(pt) };
                q = et < pt;
            }
        }
        _ => {
            let edge = input && !before;
            let mut is_free = !q;
            if q {
                et = (et + passed).min(pt);
                q = et < pt;
                is_free = !q;
            }
            if is_free && edge {
                et = 0;
                q = pt > 0;
            } else if is_free && !input {
                et = 0;
            }
        }
    }
    (m[2], m[3], m[4], m[5]) = (V::Bool(q), V::Int(et), V::Bool(input), V::Int(now));
}

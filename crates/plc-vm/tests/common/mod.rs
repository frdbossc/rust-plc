//! Random programs and inputs for the tests. The same seed gives the same sequence.
#![allow(dead_code)] // each test file uses a part of this

use plc_core::ProcessImage;
use plc_vm::{Op, Value, VarType, VmProgram, VmState, MAX_VM_STACK};

pub type Io = ProcessImage<8, 8, 8, 8, 2>;

/// Number of different instructions.
pub const OP_KINDS: usize = 52;

/// SplitMix64.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// From 0 to `n - 1`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }

    pub fn int(&mut self) -> i32 {
        let any = self.next() as i32;
        self.pick(&[0, 1, -1, 2, i32::MIN, i32::MAX, i32::MIN + 1, any])
    }

    pub fn real(&mut self) -> f64 {
        let any = f64::from_bits(self.next());
        let small = f64::from(self.next() as i16) / 8.0;
        self.pick(&[
            0.0,
            -0.0,
            0.5,
            -2.5,
            1e300,
            f64::MAX,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            small,
            any,
        ])
    }

    /// An index below `limit`. With `wild`, sometimes any byte.
    fn index(&mut self, limit: usize, wild: bool) -> u8 {
        if wild && self.chance(5) {
            self.next() as u8
        } else {
            self.below(limit) as u8
        }
    }

    /// Any instruction. Without `wild`, its operands are valid and jumps stay below `len`.
    pub fn op(&mut self, len: usize, wild: bool) -> Op {
        let target_limit = len + usize::from(wild);
        match self.below(OP_KINDS) {
            0 => Op::Halt,
            1 => Op::PushBool(self.chance(50)),
            2 => Op::PushInt(self.int()),
            3 => Op::PushReal(self.real()),
            4 => Op::LoadDi {
                byte: self.index(8, wild),
                bit: self.index(8, wild),
            },
            5 => Op::LoadDq {
                byte: self.index(8, wild),
                bit: self.index(8, wild),
            },
            6 => Op::StoreDq {
                byte: self.index(8, wild),
                bit: self.index(8, wild),
            },
            7 => Op::LoadAi {
                ch: self.index(8, wild),
            },
            8 => Op::LoadAq {
                ch: self.index(8, wild),
            },
            9 => Op::StoreAq {
                ch: self.index(8, wild),
            },
            10 => Op::LoadEncPos {
                ch: self.index(4, wild),
            },
            11 => Op::LoadBool(self.index(64, wild)),
            12 => Op::StoreBool(self.index(64, wild)),
            13 => Op::LoadInt(self.index(64, wild)),
            14 => Op::StoreInt(self.index(64, wild)),
            15 => Op::LoadReal(self.index(32, wild)),
            16 => Op::StoreReal(self.index(32, wild)),
            17 => Op::Not,
            18 => Op::And,
            19 => Op::Or,
            20 => Op::Xor,
            21 => Op::AddInt,
            22 => Op::SubInt,
            23 => Op::MulInt,
            24 => Op::DivInt,
            25 => Op::NegInt,
            26 => Op::AddReal,
            27 => Op::SubReal,
            28 => Op::MulReal,
            29 => Op::DivReal,
            30 => Op::NegReal,
            31 => Op::IntToReal,
            32 => Op::RealToInt,
            33 => Op::EqInt,
            34 => Op::NeInt,
            35 => Op::LtInt,
            36 => Op::LeInt,
            37 => Op::GtInt,
            38 => Op::GeInt,
            39 => Op::EqReal,
            40 => Op::NeReal,
            41 => Op::LtReal,
            42 => Op::LeReal,
            43 => Op::GtReal,
            44 => Op::GeReal,
            45 => Op::Jump(self.below(target_limit) as u16),
            46 => Op::JumpIfFalse(self.below(target_limit) as u16),
            47 => Op::CallTon {
                id: self.index(16, wild),
                pt_ms: self.pick(&[0, 1, 5, u32::MAX]),
            },
            48 => Op::CallTof {
                id: self.index(8, wild),
                pt_ms: self.pick(&[0, 1, 5, u32::MAX]),
            },
            49 => Op::CallRTrig {
                id: self.index(16, wild),
            },
            50 => Op::CallFTrig {
                id: self.index(8, wild),
            },
            _ => {
                let mut gain = |special: f32| {
                    let v = self.pick(&[0.0, 1.0, -2.5, f32::MAX, f32::MIN, special]);
                    if wild || v.is_finite() {
                        v
                    } else {
                        0.0
                    }
                };
                let (kp, ki, kd) = (gain(f32::NAN), gain(f32::INFINITY), gain(0.1));
                let (a, b) = (gain(f32::NAN), gain(100.0));
                let sorted = wild || a <= b;
                Op::CallPid {
                    id: self.index(4, wild),
                    kp,
                    ki,
                    kd,
                    out_min: if sorted { a } else { b },
                    out_max: if sorted { b } else { a },
                }
            }
        }
    }

    /// A program without rules. `verify` refuses most of these.
    pub fn noise(&mut self, max_len: usize) -> VmProgram {
        let len = 1 + self.below(max_len);
        let ops: Vec<Op> = (0..len).map(|_| self.op(len, true)).collect();
        program(&ops)
    }

    /// A program that `verify` must accept, with branches, joins and loops.
    ///
    /// It follows the types on the stack while it adds instructions. A jump only goes to a place
    /// with the same stack.
    pub fn valid_program(&mut self) -> VmProgram {
        let len = 1 + self.below(120);
        let mut ops: Vec<Op> = Vec::new();
        let mut before: Vec<Vec<VarType>> = Vec::new();
        let mut stack: Vec<VarType> = Vec::new();
        let mut open: Vec<(usize, Vec<VarType>)> = Vec::new(); // forward jumps without target

        while ops.len() < len {
            let here = ops.len();
            open.retain(|(at, wanted)| {
                if *wanted != stack || !self.chance(40) {
                    return true;
                }
                ops[*at] = match ops[*at] {
                    Op::Jump(_) => Op::Jump(here as u16),
                    _ => Op::JumpIfFalse(here as u16),
                };
                false
            });

            let op = loop {
                let op = self.op(len, false);
                let (takes, gives) = op.signature();
                if stack.ends_with(takes)
                    && stack.len() - takes.len() + usize::from(gives.is_some()) <= MAX_VM_STACK
                {
                    break op;
                }
            };
            before.push(stack.clone());
            let (takes, gives) = op.signature();
            stack.truncate(stack.len() - takes.len());
            stack.extend(gives);
            ops.push(op);

            if matches!(op, Op::Jump(_) | Op::JumpIfFalse(_)) {
                let back: Vec<usize> = (0..=here).filter(|pc| before[*pc] == stack).collect();
                if !back.is_empty() && self.chance(20) {
                    let target = self.pick(&back) as u16;
                    ops[here] = match op {
                        Op::Jump(_) => Op::Jump(target),
                        _ => Op::JumpIfFalse(target),
                    };
                } else {
                    open.push((here, stack.clone()));
                }
            }
        }
        for (at, _) in open {
            ops[at] = match ops[at] {
                Op::Jump(_) => Op::Halt,
                _ => Op::StoreBool(0),
            };
        }
        program(&ops)
    }

    pub fn inputs(&mut self, io: &mut Io) {
        for i in 0..8 {
            io.di.set_byte(i, self.next() as u8);
            io.ai[i] = self.int();
        }
        for encoder in &mut io.encoders_in {
            encoder.position = self.int();
        }
    }

    pub fn state(&mut self) -> VmState {
        let mut state = VmState::new();
        for i in 0..64 {
            let values = [
                Value::Bool(self.chance(50)),
                Value::Int(self.int()),
                Value::Real(self.real()),
            ];
            for value in values {
                if usize::from(i) < value.ty().slots() {
                    state.write(value.ty(), i, value).unwrap();
                }
            }
        }
        state
    }

    pub fn period_ns(&mut self) -> u64 {
        let any = self.next();
        self.pick(&[0, 1, 1_000_000, 1_000_000, u64::MAX, any])
    }
}

pub fn program(ops: &[Op]) -> VmProgram {
    let mut program = VmProgram::empty();
    program.max_steps_per_scan = 500;
    for op in ops {
        program.push(*op).unwrap();
    }
    program
}

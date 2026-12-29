//! The standard blocks and the layout of their instances.
//!
//! The compiler declares them from this table, and the VM works on the bytes at these places.

use plc_core::fb::{Rs, Sr, Tof, Ton, Tp};

use super::op::operand_enum;
use super::symbols::{Elementary, Flags};

operand_enum! {
    /// The operand of `BLOCK`, except for `Alarm`.
    Block { Ton, Tof, Tp, RTrig, FTrig, Sr, Rs, Ctu, Ctd, Ctud, Alarm, }
}

/// One member of an instance.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BlockMember {
    /// Hidden members have a name that starts with `$`, which no name in a program can.
    pub name: &'static str,
    pub ty: Elementary,
    pub offset: u32,
    pub flags: Flags,
}

const fn member(name: &'static str, ty: Elementary, offset: u32, flags: Flags) -> BlockMember {
    BlockMember {
        name,
        ty,
        offset,
        flags,
    }
}

use Elementary::{Bool, Int, Time};

/// `$IN` is `IN` of the last call. `$TIME` is the program time of the last call that counted.
const TIMER: &[BlockMember] = &[
    member("IN", Bool, 0, Flags::INPUT),
    member("PT", Time, 8, Flags::INPUT),
    member("Q", Bool, 1, Flags::OUTPUT),
    member("ET", Time, 16, Flags::OUTPUT),
    member("$IN", Bool, 2, Flags::HIDDEN),
    member("$TIME", Time, 24, Flags::CLOCK),
];
/// `$CLK` is `CLK` of the last call, for both kinds of edge.
const EDGE: &[BlockMember] = &[
    member("CLK", Bool, 0, Flags::INPUT),
    member("Q", Bool, 1, Flags::OUTPUT),
    member("$CLK", Bool, 2, Flags::HIDDEN),
];
const SR: &[BlockMember] = &[
    member("S1", Bool, 0, Flags::INPUT),
    member("R", Bool, 1, Flags::INPUT),
    member("Q1", Bool, 2, Flags::OUTPUT),
];
const RS: &[BlockMember] = &[
    member("S", Bool, 0, Flags::INPUT),
    member("R1", Bool, 1, Flags::INPUT),
    member("Q1", Bool, 2, Flags::OUTPUT),
];
const CTU: &[BlockMember] = &[
    member("CU", Bool, 0, Flags::INPUT),
    member("R", Bool, 1, Flags::INPUT),
    member("PV", Int, 4, Flags::INPUT),
    member("Q", Bool, 2, Flags::OUTPUT),
    member("CV", Int, 6, Flags::OUTPUT),
    member("$CU", Bool, 3, Flags::HIDDEN),
];
const CTD: &[BlockMember] = &[
    member("CD", Bool, 0, Flags::INPUT),
    member("LD", Bool, 1, Flags::INPUT),
    member("PV", Int, 4, Flags::INPUT),
    member("Q", Bool, 2, Flags::OUTPUT),
    member("CV", Int, 6, Flags::OUTPUT),
    member("$CD", Bool, 3, Flags::HIDDEN),
];
const CTUD: &[BlockMember] = &[
    member("CU", Bool, 0, Flags::INPUT),
    member("CD", Bool, 1, Flags::INPUT),
    member("R", Bool, 2, Flags::INPUT),
    member("LD", Bool, 3, Flags::INPUT),
    member("PV", Int, 8, Flags::INPUT),
    member("QU", Bool, 4, Flags::OUTPUT),
    member("QD", Bool, 5, Flags::OUTPUT),
    member("CV", Int, 10, Flags::OUTPUT),
    member("$CU", Bool, 6, Flags::HIDDEN),
    member("$CD", Bool, 7, Flags::HIDDEN),
];

/// The places of a `TON` with other names, and the acknowledgement in the gap. `$Ack` is `Ack` of
/// the last call. The text, the class and `NeedsAck` aren't here: see [`Alarms`](super::Alarms).
const ALARM: &[BlockMember] = &[
    member("Signal", Bool, 0, Flags::INPUT),
    member("Delay", Time, 8, Flags::INPUT),
    member("Ack", Bool, 3, Flags::INPUT),
    member("Active", Bool, 1, Flags::OUTPUT),
    member("Waiting", Bool, 4, Flags::OUTPUT),
    member("$Signal", Bool, 2, Flags::HIDDEN),
    member("$Ack", Bool, 5, Flags::HIDDEN),
    member("$ET", Time, 16, Flags::HIDDEN),
    member("$TIME", Time, 24, Flags::CLOCK),
];

impl Block {
    /// The name in a program.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ton => "TON",
            Self::Tof => "TOF",
            Self::Tp => "TP",
            Self::RTrig => "R_TRIG",
            Self::FTrig => "F_TRIG",
            Self::Sr => "SR",
            Self::Rs => "RS",
            Self::Ctu => "CTU",
            Self::Ctd => "CTD",
            Self::Ctud => "CTUD",
            Self::Alarm => "ALARM",
        }
    }

    /// Ignores case.
    pub fn from_name(name: &str) -> Option<Self> {
        let is_name = |block: &&Self| block.name().eq_ignore_ascii_case(name);
        Self::ALL.iter().find(is_name).copied()
    }

    /// In the order of the declaration: inputs, outputs, hidden. All start values are 0.
    pub const fn members(self) -> &'static [BlockMember] {
        match self {
            Self::Ton | Self::Tof | Self::Tp => TIMER,
            Self::RTrig | Self::FTrig => EDGE,
            Self::Sr => SR,
            Self::Rs => RS,
            Self::Ctu => CTU,
            Self::Ctd => CTD,
            Self::Ctud => CTUD,
            Self::Alarm => ALARM,
        }
    }

    /// Where a member is in the instance. For the VM, which knows the names.
    pub fn offset(self, name: &str) -> Option<u32> {
        let mut members = self.members().iter();
        members.find(|m| m.name == name).map(|m| m.offset)
    }

    /// Bytes of an instance, a multiple of [`Block::align`].
    pub const fn size(self) -> u32 {
        match self {
            Self::Ton | Self::Tof | Self::Tp | Self::Alarm => 32,
            Self::RTrig | Self::FTrig | Self::Sr | Self::Rs => 3,
            Self::Ctu | Self::Ctd => 8,
            Self::Ctud => 12,
        }
    }

    pub const fn align(self) -> u32 {
        match self {
            Self::Ton | Self::Tof | Self::Tp | Self::Alarm => 8,
            Self::RTrig | Self::FTrig | Self::Sr | Self::Rs => 1,
            Self::Ctu | Self::Ctd | Self::Ctud => 2,
        }
    }
}

/// Runs `block` on its instance, which starts at `memory[0]`. `now_ns` is the program time.
/// Does nothing when `memory` is shorter than [`Block::size`], and for [`Block::Alarm`], which
/// needs [`run_alarm`].
pub fn run(block: Block, memory: &mut [u8], now_ns: i64) {
    match block {
        Block::Ton | Block::Tof | Block::Tp => {
            if let Some(m) = memory.first_chunk_mut() {
                timer(block, m, now_ns);
            }
        }
        Block::RTrig | Block::FTrig => {
            if let Some([clk, q, last]) = memory.first_chunk_mut() {
                let (now, before) = (*clk != 0, *last != 0);
                *q = u8::from(match block {
                    Block::RTrig => now && !before,
                    _ => !now && before,
                });
                *last = u8::from(now);
            }
        }
        Block::Sr | Block::Rs => {
            if let Some([a, b, q1]) = memory.first_chunk_mut() {
                let (a, b, old) = (*a != 0, *b != 0, *q1 != 0);
                *q1 = u8::from(match block {
                    Block::Sr => Sr { q1: old }.update(a, b),
                    _ => Rs { q1: old }.update(a, b),
                });
            }
        }
        Block::Ctu | Block::Ctd => {
            if let Some(m) = memory.first_chunk_mut() {
                counter(block, m);
            }
        }
        Block::Ctud => {
            if let Some(m) = memory.first_chunk_mut() {
                up_down(m);
            }
        }
        Block::Alarm => {}
    }
}

/// Runs an `ALARM` (R-9.10.6). `needs_ack` stands in its declaration, and never changes.
pub fn run_alarm(memory: &mut [u8], now_ns: i64, needs_ack: bool) {
    let Some(m) = memory.first_chunk_mut::<32>() else {
        return;
    };
    let (was_active, ack) = (m[1] != 0, m[3] != 0);
    if ack && m[5] == 0 {
        m[4] = 0;
    }
    m[5] = u8::from(ack);
    // `Signal`, `Delay` and `Active` are where `TON` has `IN`, `PT` and `Q`.
    timer(Block::Ton, m, now_ns);
    if m[1] != 0 && !was_active && needs_ack {
        m[4] = 1;
    }
}

/// The layout of `TIMER`.
fn timer(block: Block, m: &mut [u8; 32], now_ns: i64) {
    let time = |m: &[u8; 32], at: usize| {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&m[at..at + 8]);
        i64::from_le_bytes(bytes)
    };
    let (input, q, last_input) = (m[0] != 0, m[1] != 0, m[2] != 0);
    let pt = time(m, 8).max(0) as u64;
    let et = time(m, 16).max(0) as u64;
    let last = time(m, 24);
    // A time that isn't in the past adds nothing.
    let dt = if now_ns > last {
        now_ns.abs_diff(last)
    } else {
        0
    };

    let (q, et, keep_time) = match block {
        Block::Ton => {
            let mut t = Ton::from_parts(pt, et, q, last_input);
            t.update(input, dt);
            (t.q, t.et_ns, input)
        }
        Block::Tof => {
            let mut t = Tof::from_parts(pt, et, q, last_input);
            t.update(input, dt);
            (t.q, t.et_ns, input != last_input || (!input && q))
        }
        _ => {
            let mut t = Tp::from_parts(pt, et, q, last_input);
            t.update(input, dt);
            (t.q, t.et_ns, input != last_input || q)
        }
    };
    m[1] = u8::from(q);
    m[2] = u8::from(input);
    // ET is never above PT or its old value, which both came from an i64.
    m[16..24].copy_from_slice(&(et as i64).to_le_bytes());
    // TON keeps the time while IN is TRUE, TOF and TP while they run or see an edge. A timer
    // that rests doesn't write a new one.
    if keep_time {
        m[24..32].copy_from_slice(&now_ns.to_le_bytes());
    }
}

/// The layout of `CTU` and `CTD`: the count input, `R` or `LD`, `Q`, the last count input, `PV`
/// and `CV`.
fn counter(block: Block, m: &mut [u8; 8]) {
    let (count, other) = (m[0] != 0, m[1] != 0);
    let edge = count && m[3] == 0;
    let pv = i16::from_le_bytes([m[4], m[5]]);
    let mut cv = i16::from_le_bytes([m[6], m[7]]);
    let q = if block == Block::Ctu {
        if other {
            cv = 0;
        } else if edge {
            cv = cv.saturating_add(1);
        }
        cv >= pv
    } else {
        if other {
            cv = pv;
        } else if edge {
            cv = cv.saturating_sub(1);
        }
        cv <= 0
    };
    m[2] = u8::from(q);
    m[3] = u8::from(count);
    m[6..8].copy_from_slice(&cv.to_le_bytes());
}

/// The layout of `CTUD`.
fn up_down(m: &mut [u8; 12]) {
    let (cu, cd) = (m[0] != 0, m[1] != 0);
    let (reset, load) = (m[2] != 0, m[3] != 0);
    let (up, down) = (cu && m[6] == 0, cd && m[7] == 0);
    let pv = i16::from_le_bytes([m[8], m[9]]);
    let mut cv = i16::from_le_bytes([m[10], m[11]]);
    if reset {
        cv = 0;
    } else if load {
        cv = pv;
    } else if up && !down {
        cv = cv.saturating_add(1);
    } else if down && !up {
        cv = cv.saturating_sub(1);
    }
    m[4] = u8::from(cv >= pv);
    m[5] = u8::from(cv <= 0);
    m[6] = u8::from(cu);
    m[7] = u8::from(cd);
    m[10..12].copy_from_slice(&cv.to_le_bytes());
}

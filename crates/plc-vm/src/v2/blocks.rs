//! The standard blocks and the layout of their instances.
//!
//! The compiler declares them from this table, and the VM works on the bytes at these places.

use super::op::operand_enum;
use super::symbols::{Elementary, Flags};

operand_enum! {
    /// The operand of `BLOCK`.
    Block { Ton, Tof, Tp, RTrig, FTrig, Sr, Rs, Ctu, Ctd, Ctud, }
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
            Self::Ton | Self::Tof | Self::Tp => 32,
            Self::RTrig | Self::FTrig | Self::Sr | Self::Rs => 3,
            Self::Ctu | Self::Ctd => 8,
            Self::Ctud => 12,
        }
    }

    pub const fn align(self) -> u32 {
        match self {
            Self::Ton | Self::Tof | Self::Tp => 8,
            Self::RTrig | Self::FTrig | Self::Sr | Self::Rs => 1,
            Self::Ctu | Self::Ctd | Self::Ctud => 2,
        }
    }
}

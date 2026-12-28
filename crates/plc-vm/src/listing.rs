//! The text form of a program: one instruction on each line, with its number and after `;` what
//! it means. For looking for mistakes in the compiler, and for its tests.

use core::fmt;

use super::{Op, Program};

/// Works for every program, also for one that the verifier refuses.
impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "memory {}, variables up to {}, {} steps",
            self.memory_len, self.data_end, self.steps_per_scan
        )?;
        for (number, function) in self.functions.iter().enumerate() {
            write!(f, "\n{}", function.name)?;
            if number + 1 == self.functions.len() {
                writeln!(f, ": program")?;
            } else if function.this_size > 0 {
                writeln!(f, ": block {number}, {} bytes", function.this_size)?;
            } else {
                writeln!(f, ": function {number}")?;
            }
            let range = function.start as usize..function.end as usize;
            let code = self.code.get(range).unwrap_or_default();
            for (pc, op) in (function.start..).zip(code) {
                write!(f, "{pc:5}  {op}")?;
                self.note(op, f)?;
                writeln!(f)?;
            }
        }
        Ok(())
    }
}

impl Program {
    /// What the number of an entry in a table stands for.
    fn note(&self, op: &Op, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *op {
            Op::PushF { bits } => write!(f, " ; {:?}", f32::from_bits(bits)),
            Op::PushI64 { number } => match self.numbers.get(number as usize) {
                Some(number) => write!(f, " ; {}", *number as i64),
                None => Ok(()),
            },
            Op::PushD { number } => match self.numbers.get(number as usize) {
                Some(number) => write!(f, " ; {:?}", f64::from_bits(*number)),
                None => Ok(()),
            },
            Op::Index { table } => match self.indexes.get(usize::from(table)) {
                Some(table) => {
                    let high = i64::from(table.low) + i64::from(table.count) - 1;
                    write!(f, " ; {}..{high}, {} bytes", table.low, table.stride)
                }
                None => Ok(()),
            },
            Op::RefGet { slot } | Op::RefSet { slot } => match self.refs.get(usize::from(slot)) {
                Some(len) => write!(f, " ; {len} bytes"),
                None => Ok(()),
            },
            Op::Call { function } | Op::CallFb { function } => {
                match self.functions.get(usize::from(function)) {
                    Some(function) => write!(f, " ; {}", function.name),
                    None => Ok(()),
                }
            }
            Op::Case { table } => match self.cases.get(usize::from(table)) {
                Some(table) => {
                    f.write_str(" ;")?;
                    for range in &table.ranges {
                        if table.unsigned {
                            write!(f, " {}..{}", range.low as u64, range.high as u64)?;
                        } else {
                            write!(f, " {}..{}", range.low, range.high)?;
                        }
                        write!(f, " to {},", range.to)?;
                    }
                    write!(f, " other to {}", table.other)
                }
                None => Ok(()),
            },
            _ => Ok(()),
        }
    }
}

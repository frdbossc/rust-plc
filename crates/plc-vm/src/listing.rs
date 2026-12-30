//! The text form of a program: one instruction on each line, with its number and after `;` what
//! it means. For looking for mistakes in the compiler, and for its tests.

use core::fmt;

use super::{Function, Op, Program};

/// Works for every program, also for one that the verifier refuses.
impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "memory {}, variables up to {}, frames from {}, scan {} us, {} steps, slice {}",
            self.memory_len,
            self.data_end,
            self.frames,
            self.scan_us,
            self.steps_per_scan,
            self.steps_per_slice,
        )?;
        for task in &self.tasks {
            write!(f, "task {}: every {}, programs [", task.name, task.every)?;
            for (i, &p) in task.programs.iter().enumerate() {
                if i > 0 {
                    f.write_str(", ")?;
                }
                match self.functions.get(usize::from(p)) {
                    Some(func) => f.write_str(&func.name)?,
                    None => write!(f, "#{p}")?,
                }
            }
            writeln!(f, "], frame of {} bytes, {} refs", task.frames, task.refs)?;
        }
        for (number, block) in self.blocks.iter().enumerate() {
            writeln!(f, "block {number}: {} bytes, is {:?}", block.size, block.is)?;
        }
        for (number, family) in self.families.iter().enumerate() {
            writeln!(
                f,
                "family {number}: first {}, functions {:?}, in_outs {:?}",
                family.first, family.functions, family.in_outs
            )?;
        }
        for (number, function) in self.functions.iter().enumerate() {
            write!(f, "\n{}: ", function.name)?;
            let is_program = self
                .tasks
                .iter()
                .any(|task| task.programs.contains(&(number as u16)));
            if is_program {
                f.write_str("program")?;
            } else if function.this_size > 0 {
                write!(f, "block {number}, {} bytes", function.this_size)?;
            } else {
                write!(f, "function {number}")?;
            }
            write!(f, ", frame of {} bytes", function.window)?;
            if function.in_outs > 0 {
                write!(f, ", {} VAR_IN_OUT", function.in_outs)?;
            }
            writeln!(f)?;
            let range = function.start as usize..function.end as usize;
            let code = self.code.get(range).unwrap_or_default();
            for (pc, op) in (function.start..).zip(code) {
                let mark = if self.is_mark(pc as usize) { '*' } else { ' ' };
                write!(f, "{pc:5}{mark} {op}")?;
                self.note(function, op, f)?;
                writeln!(f)?;
            }
        }
        Ok(())
    }
}

impl Program {
    /// What the number of an entry in a table stands for.
    fn note(&self, function: &Function, op: &Op, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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
            Op::RefGet { slot } | Op::RefSet { slot } => {
                match function.refs.get(usize::from(slot)) {
                    Some(len) => write!(f, " ; {len} bytes"),
                    None => Ok(()),
                }
            }
            Op::Call { function, .. } | Op::CallFb { function, .. } => {
                match self.functions.get(usize::from(function)) {
                    Some(function) => write!(f, " ; {}", function.name),
                    None => Ok(()),
                }
            }
            Op::CallV { family, .. } => match self.families.get(usize::from(family)) {
                Some(fam) => write!(
                    f,
                    " ; {} versions from block {}",
                    fam.functions.len(),
                    fam.first
                ),
                None => Ok(()),
            },
            Op::AsBlock { block } => match self.blocks.get(usize::from(block)) {
                Some(info) => write!(f, " ; {} bytes", info.size),
                None => Ok(()),
            },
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

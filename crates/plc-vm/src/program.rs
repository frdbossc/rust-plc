use crate::{Op, VarType, VmError, VmFault, MAX_VM_OPS, MAX_VM_STACK};

/// Step budget of a new program.
pub const DEFAULT_STEPS_PER_SCAN: u32 = 2_048;
/// Highest step budget that `verify` accepts, so that no program can hold up the scan for long.
pub const MAX_STEPS_PER_SCAN: u32 = 65_536;

/// Bytecode of one program. Fixed size and `Copy`, so it can be handed to the scan thread
/// without allocation.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VmProgram {
    /// Checksum of the `.plcb` file with this program. Tells two programs apart.
    /// 0 for a program that was built by hand.
    pub crc32: u32,
    /// Number of instructions in use.
    pub len: usize,
    pub max_steps_per_scan: u32,
    pub code: [Op; MAX_VM_OPS],
}

impl Default for VmProgram {
    fn default() -> Self {
        Self::empty()
    }
}

impl VmProgram {
    pub const fn empty() -> Self {
        Self {
            crc32: 0,
            len: 0,
            max_steps_per_scan: DEFAULT_STEPS_PER_SCAN,
            code: [Op::Halt; MAX_VM_OPS],
        }
    }

    /// Adds an instruction and returns its position.
    pub fn push(&mut self, op: Op) -> Result<u16, VmError> {
        let slot = self
            .code
            .get_mut(self.len)
            .ok_or(VmError::ProgramTooLarge)?;
        *slot = op;
        let pos = self.len as u16;
        self.len += 1;
        Ok(pos)
    }

    /// Checks the whole program. After `Ok`, `execute` can only fail on the step budget.
    ///
    /// Every instruction must have valid numbers: jump targets, addresses, variables, blocks and
    /// PID parameters. Then all paths through the program are followed, with the types on the
    /// stack. Where paths meet, the stacks must be equal. That means each instruction needs only
    /// one visit.
    pub fn verify(&self) -> Result<(), VmFault> {
        let fault = |pc: usize, error| VmFault {
            error,
            pc: u16::try_from(pc).unwrap_or(u16::MAX),
        };
        let code = self
            .code
            .get(..self.len)
            .ok_or(fault(MAX_VM_OPS, VmError::ProgramTooLarge))?;
        if self.max_steps_per_scan == 0 || self.max_steps_per_scan > MAX_STEPS_PER_SCAN {
            return Err(fault(0, VmError::InvalidStepBudget));
        }
        for (pc, op) in code.iter().enumerate() {
            op.check_operands(self.len).map_err(|e| fault(pc, e))?;
        }

        // The stack before each instruction, once a path has reached it.
        let mut seen: [Option<TypeStack>; MAX_VM_OPS] = [None; MAX_VM_OPS];
        // Instructions that still need a visit. Each one is added once, when first reached.
        let mut todo = [0u16; MAX_VM_OPS];
        let mut todo_len = 0;

        if !code.is_empty() {
            seen[0] = Some(TypeStack::default());
            todo_len = 1;
        }
        while todo_len > 0 {
            todo_len -= 1;
            let pc = usize::from(todo[todo_len]);
            let op = &code[pc];
            let mut stack = seen[pc].unwrap_or_default();

            let (takes, gives) = op.signature();
            for ty in takes.iter().rev() {
                stack.pop(*ty).map_err(|e| fault(pc, e))?;
            }
            if let Some(ty) = gives {
                stack.push(ty).map_err(|e| fault(pc, e))?;
            }

            let (jump, next) = match *op {
                Op::Halt => (None, None),
                Op::Jump(target) => (Some(usize::from(target)), None),
                Op::JumpIfFalse(target) => (Some(usize::from(target)), Some(pc + 1)),
                _ => (None, Some(pc + 1)),
            };
            for target in [jump, next].into_iter().flatten() {
                if target >= code.len() {
                    continue; // past the last instruction: the scan ends
                }
                match seen[target] {
                    None => {
                        seen[target] = Some(stack);
                        todo[todo_len] = target as u16;
                        todo_len += 1;
                    }
                    Some(known) if known != stack => {
                        return Err(fault(target, VmError::StackMismatch));
                    }
                    Some(_) => {}
                }
            }
        }
        Ok(())
    }
}

/// The types on the stack, 2 bits each. Unused bits are 0, so `==` compares stacks.
#[derive(Copy, Clone, Default, PartialEq, Eq)]
struct TypeStack {
    len: usize,
    types: u128,
}

const _: () = assert!(MAX_VM_STACK * 2 <= u128::BITS as usize);

impl TypeStack {
    fn push(&mut self, ty: VarType) -> Result<(), VmError> {
        if self.len >= MAX_VM_STACK {
            return Err(VmError::StackOverflow);
        }
        self.types |= (ty as u128) << (self.len * 2);
        self.len += 1;
        Ok(())
    }

    fn pop(&mut self, expected: VarType) -> Result<(), VmError> {
        self.len = self.len.checked_sub(1).ok_or(VmError::StackUnderflow)?;
        let shift = self.len * 2;
        if (self.types >> shift) & 0b11 != expected as u128 {
            return Err(VmError::TypeMismatch);
        }
        self.types &= !(0b11 << shift);
        Ok(())
    }
}

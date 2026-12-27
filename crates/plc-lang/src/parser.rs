use plc_vm::{
    source_hash, Artifact, Op, Symbol, VarType, VmProgram, MAX_SYMBOL_NAME, MAX_VM_FTRIGS,
    MAX_VM_OPS, MAX_VM_PIDS, MAX_VM_RTRIGS, MAX_VM_STACK, MAX_VM_TOFS, MAX_VM_TONS,
};

use crate::lexer::{Address, Tok, Token};
use crate::{codes, fail, Diagnostic};

type Result<T> = std::result::Result<T, Diagnostic>;

/// How deep `IF`, parentheses, `NOT`, unary minus and block calls may be nested, together.
const MAX_NESTING: usize = 64;

/// Words that can't be a variable name. Also the standard keywords that are not supported yet, so
/// that programs stay valid when they are added.
const RESERVED: &[&str] = &[
    "VAR",
    "END_VAR",
    "RETAIN",
    "CONSTANT",
    "IF",
    "THEN",
    "ELSIF",
    "ELSE",
    "END_IF",
    "CASE",
    "OF",
    "END_CASE",
    "FOR",
    "TO",
    "BY",
    "DO",
    "END_FOR",
    "WHILE",
    "END_WHILE",
    "REPEAT",
    "UNTIL",
    "END_REPEAT",
    "EXIT",
    "CONTINUE",
    "RETURN",
    "OR",
    "XOR",
    "AND",
    "NOT",
    "MOD",
    "TRUE",
    "FALSE",
    "BOOL",
    "INT",
    "DINT",
    "REAL",
    "LREAL",
    "TON",
    "TOF",
    "R_TRIG",
    "F_TRIG",
    "PID",
];

/// The last token must be `Tok::End`.
pub fn parse(tokens: Vec<Token<'_>>, source: &str) -> Result<Artifact> {
    let mut parser = Parser {
        tokens,
        pos: 0,
        program: VmProgram::empty(),
        symbols: Vec::new(),
        blocks: Vec::new(),
        nesting: 0,
        stack: 0,
    };
    parser.var_blocks()?;
    parser.statements()?;
    let rest = parser.peek();
    if rest.tok != Tok::End {
        return fail(
            codes::SYNTAX,
            rest.line,
            format!("{} doesn't belong to an IF", rest.tok),
        );
    }
    parser.emit(Op::Halt)?;
    if let Err(fault) = parser.program.verify() {
        return fail(
            codes::INTERNAL,
            rest.line,
            format!("the compiler made invalid bytecode: {fault}"),
        );
    }
    Ok(Artifact::new(
        parser.program,
        parser.symbols,
        source_hash(source.as_bytes()),
    ))
}

struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    pos: usize,
    program: VmProgram,
    symbols: Vec<Symbol>,
    /// Kind, ID and line of every block call so far.
    blocks: Vec<(&'static str, u8, u32)>,
    nesting: usize,
    /// Values on the stack after the last instruction.
    stack: usize,
}

/// An expression whose code is already in the program.
struct Operand {
    ty: VarType,
    /// Where the source of the expression starts.
    line: u32,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Token<'a> {
        self.tokens[self.pos]
    }

    /// Takes a token. `Tok::End` stays, so `pos` never leaves the list.
    fn next(&mut self) -> Token<'a> {
        let token = self.peek();
        if token.tok != Tok::End {
            self.pos += 1;
        }
        token
    }

    /// Line of the token before this one: where something is missing, or what was just read.
    fn last_line(&self) -> u32 {
        self.tokens[self.pos.saturating_sub(1)].line
    }

    fn is_word(&self, word: &str) -> bool {
        matches!(self.peek().tok, Tok::Word(w) if w.eq_ignore_ascii_case(word))
    }

    fn take_word(&mut self, word: &str) -> bool {
        let found = self.is_word(word);
        if found {
            self.pos += 1;
        }
        found
    }

    fn take_symbol(&mut self, symbol: &'static str) -> bool {
        let found = self.peek().tok == Tok::Symbol(symbol);
        if found {
            self.pos += 1;
        }
        found
    }

    fn expect_symbol(&mut self, symbol: &'static str) -> Result<()> {
        if self.take_symbol(symbol) {
            return Ok(());
        }
        self.missing(symbol)
    }

    fn missing<T>(&self, what: &str) -> Result<T> {
        fail(
            codes::SYNTAX,
            self.last_line(),
            format!("expected '{what}' before {}", self.peek().tok),
        )
    }

    fn emit(&mut self, op: Op) -> Result<u16> {
        let (takes, gives) = op.signature();
        self.stack = self.stack.saturating_sub(takes.len()) + usize::from(gives.is_some());
        if self.stack > MAX_VM_STACK {
            return fail(
                codes::EXPRESSION_TOO_COMPLEX,
                self.last_line(),
                format!("the expression needs more than {MAX_VM_STACK} values at the same time; split it"),
            );
        }
        self.program.push(op).or_else(|_| {
            fail(
                codes::PROGRAM_TOO_LARGE,
                self.last_line(),
                format!("the program needs more than {MAX_VM_OPS} instructions"),
            )
        })
    }

    /// Runs `inner` one nesting level deeper. This keeps the recursion of the parser bounded.
    fn nested<T>(&mut self, line: u32, inner: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.nesting >= MAX_NESTING {
            return fail(
                codes::NESTED_TOO_DEEP,
                line,
                format!("nested more than {MAX_NESTING} levels deep"),
            );
        }
        self.nesting += 1;
        let result = inner(self);
        self.nesting -= 1;
        result
    }

    // Declarations

    fn var_blocks(&mut self) -> Result<()> {
        while self.is_word("VAR") {
            let start = self.next().line;
            let retain = self.take_word("RETAIN");
            while !self.take_word("END_VAR") {
                if self.peek().tok == Tok::End {
                    return fail(codes::NOT_CLOSED, start, "this VAR has no END_VAR");
                }
                self.declaration(retain)?;
            }
        }
        Ok(())
    }

    fn declaration(&mut self, retain: bool) -> Result<()> {
        let Token { tok, line } = self.next();
        let Tok::Word(name) = tok else {
            return fail(
                codes::SYNTAX,
                line,
                format!("expected a variable name, got {tok}"),
            );
        };
        if RESERVED.iter().any(|word| word.eq_ignore_ascii_case(name)) {
            return fail(
                codes::RESERVED_NAME,
                line,
                format!("'{name}' is a word of the language and can't be a variable name"),
            );
        }
        if name.len() > MAX_SYMBOL_NAME {
            return fail(
                codes::NAME_TOO_LONG,
                line,
                format!("a variable name can have {MAX_SYMBOL_NAME} characters at most"),
            );
        }
        if self.find(name).is_some() {
            return fail(
                codes::DUPLICATE_NAME,
                line,
                format!("'{name}' is already declared (upper and lower case are the same)"),
            );
        }
        self.expect_symbol(":")?;

        let Token { tok, line } = self.next();
        let ty = match tok {
            Tok::Word(word) => match word.to_ascii_uppercase().as_str() {
                "BOOL" => Some(VarType::Bool),
                "INT" | "DINT" => Some(VarType::Int),
                "REAL" | "LREAL" => Some(VarType::Real),
                _ => None,
            },
            _ => None,
        };
        let Some(ty) = ty else {
            return fail(
                codes::UNKNOWN_TYPE,
                line,
                format!("expected the type BOOL, INT or REAL, got {tok}"),
            );
        };
        self.expect_symbol(";")?;

        let index = self.symbols.iter().filter(|s| s.ty == ty).count();
        if index >= ty.slots() {
            return fail(
                codes::TOO_MANY_VARIABLES,
                line,
                format!("too many {ty} variables: the limit is {}", ty.slots()),
            );
        }
        self.symbols.push(Symbol {
            name: name.to_string(),
            ty,
            index: index as u8,
            retain,
        });
        Ok(())
    }

    fn find(&self, name: &str) -> Option<&Symbol> {
        self.symbols
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// Type and index of a variable that must exist.
    fn variable(&self, name: &str, line: u32) -> Result<(VarType, u8)> {
        match self.find(name) {
            Some(symbol) => Ok((symbol.ty, symbol.index)),
            None if RESERVED.iter().any(|word| word.eq_ignore_ascii_case(name)) => {
                fail(codes::SYNTAX, line, format!("'{name}' can't be used here"))
            }
            None => fail(
                codes::UNDECLARED,
                line,
                format!("'{name}' is not declared in VAR ... END_VAR"),
            ),
        }
    }

    // Statements

    /// Reads statements up to the end of the file or the next part of an `IF`.
    fn statements(&mut self) -> Result<()> {
        while self.peek().tok != Tok::End
            && !self.is_word("ELSIF")
            && !self.is_word("ELSE")
            && !self.is_word("END_IF")
        {
            self.statement()?;
        }
        Ok(())
    }

    fn statement(&mut self) -> Result<()> {
        let Token { tok, line } = self.next();
        let (ty, store) = match tok {
            Tok::Word(word) if word.eq_ignore_ascii_case("IF") => {
                return self.nested(line, |p| p.if_statement(line));
            }
            Tok::Word(name) => {
                let (ty, index) = self.variable(name, line)?;
                let store = match ty {
                    VarType::Bool => Op::StoreBool(index),
                    VarType::Int => Op::StoreInt(index),
                    VarType::Real => Op::StoreReal(index),
                };
                (ty, store)
            }
            Tok::Address(Address::Dq { byte, bit }) => (VarType::Bool, Op::StoreDq { byte, bit }),
            Tok::Address(Address::Aq(ch)) => (VarType::Int, Op::StoreAq { ch }),
            Tok::Address(address) => {
                return fail(
                    codes::NOT_WRITABLE,
                    line,
                    format!("{address} is an input and can't be written"),
                );
            }
            _ => {
                return fail(
                    codes::SYNTAX,
                    line,
                    format!("expected a statement, got {tok}"),
                );
            }
        };
        self.expect_symbol(":=")?;
        let value = self.expression()?;
        match (ty, value.ty) {
            (VarType::Real, VarType::Int) => {
                self.emit(Op::IntToReal)?;
            }
            (VarType::Int, VarType::Real) => {
                self.emit(Op::RealToInt)?;
            }
            (target, value_ty) if target == value_ty => {}
            (target, value_ty) => {
                return fail(
                    codes::TYPE_MISMATCH,
                    value.line,
                    format!("can't assign {value_ty} to {tok}, which is {target}"),
                );
            }
        }
        self.expect_symbol(";")?;
        self.emit(store)?;
        Ok(())
    }

    /// The word `IF`, on line `start`, is already taken.
    fn if_statement(&mut self, start: u32) -> Result<()> {
        let mut jumps_to_end = Vec::new();
        loop {
            let condition = self.expression()?;
            self.need_bool("IF", &condition)?;
            if !self.take_word("THEN") {
                return self.missing("THEN");
            }
            let skip = self.emit(Op::JumpIfFalse(0))?;
            self.statements()?;

            let another = self.take_word("ELSIF");
            let otherwise = !another && self.take_word("ELSE");
            if another || otherwise {
                jumps_to_end.push(self.emit(Op::Jump(0))?);
            }
            self.program.code[usize::from(skip)] = Op::JumpIfFalse(self.here());
            if another {
                continue;
            }
            if otherwise {
                self.statements()?;
            }
            break;
        }
        let end = self.peek();
        if !self.take_word("END_IF") {
            return match end.tok {
                Tok::End => fail(codes::NOT_CLOSED, start, "this IF has no END_IF"),
                _ => fail(
                    codes::SYNTAX,
                    end.line,
                    format!("expected END_IF, got {}", end.tok),
                ),
            };
        }
        self.take_symbol(";");
        for jump in jumps_to_end {
            self.program.code[usize::from(jump)] = Op::Jump(self.here());
        }
        Ok(())
    }

    /// Position of the next instruction.
    fn here(&self) -> u16 {
        self.program.len as u16
    }

    // Expressions, from low to high priority

    fn expression(&mut self) -> Result<Operand> {
        self.bool_operation("OR", Op::Or, |p| {
            p.bool_operation("XOR", Op::Xor, |p| {
                p.bool_operation("AND", Op::And, Self::comparison)
            })
        })
    }

    fn bool_operation(
        &mut self,
        word: &str,
        op: Op,
        mut operand: impl FnMut(&mut Self) -> Result<Operand>,
    ) -> Result<Operand> {
        let left = operand(self)?;
        while self.take_word(word) {
            self.need_bool(word, &left)?;
            let right = operand(self)?;
            self.need_bool(word, &right)?;
            self.emit(op)?;
        }
        Ok(left)
    }

    fn comparison(&mut self) -> Result<Operand> {
        let left = self.sum()?;
        let (int, real) = match self.peek().tok {
            Tok::Symbol("=") => (Op::EqInt, Op::EqReal),
            Tok::Symbol("<>") => (Op::NeInt, Op::NeReal),
            Tok::Symbol("<") => (Op::LtInt, Op::LtReal),
            Tok::Symbol("<=") => (Op::LeInt, Op::LeReal),
            Tok::Symbol(">") => (Op::GtInt, Op::GtReal),
            Tok::Symbol(">=") => (Op::GeInt, Op::GeReal),
            _ => return Ok(left),
        };
        self.number_operation(&left, int, real, Self::sum)?;
        Ok(Operand {
            ty: VarType::Bool,
            line: left.line,
        })
    }

    fn sum(&mut self) -> Result<Operand> {
        let mut left = self.product()?;
        loop {
            let (int, real) = match self.peek().tok {
                Tok::Symbol("+") => (Op::AddInt, Op::AddReal),
                Tok::Symbol("-") => (Op::SubInt, Op::SubReal),
                _ => return Ok(left),
            };
            left.ty = self.number_operation(&left, int, real, Self::product)?;
        }
    }

    fn product(&mut self) -> Result<Operand> {
        let mut left = self.unary()?;
        loop {
            let (int, real) = match self.peek().tok {
                Tok::Symbol("*") => (Op::MulInt, Op::MulReal),
                Tok::Symbol("/") => (Op::DivInt, Op::DivReal),
                _ => return Ok(left),
            };
            left.ty = self.number_operation(&left, int, real, Self::unary)?;
        }
    }

    /// Takes the operator and the right operand. Uses `int` when both sides are INT, otherwise
    /// `real` with the INT side converted. Returns the type of the operands.
    fn number_operation(
        &mut self,
        left: &Operand,
        int: Op,
        real: Op,
        operand: fn(&mut Self) -> Result<Operand>,
    ) -> Result<VarType> {
        let operator = self.next().tok;
        self.need_number(operator, left)?;
        let left_end = self.program.len;
        let right = operand(self)?;
        self.need_number(operator, &right)?;

        if left.ty == VarType::Int && right.ty == VarType::Int {
            self.emit(int)?;
            return Ok(VarType::Int);
        }
        if right.ty == VarType::Int {
            self.emit(Op::IntToReal)?;
        }
        if left.ty == VarType::Int {
            // Belongs right after the left operand. An expression has no jumps, so its code
            // can move.
            self.emit(Op::IntToReal)?;
            self.program.code[left_end..self.program.len].rotate_right(1);
        }
        self.emit(real)?;
        Ok(VarType::Real)
    }

    fn need_bool(&self, user: &str, operand: &Operand) -> Result<()> {
        if operand.ty == VarType::Bool {
            return Ok(());
        }
        fail(
            codes::TYPE_MISMATCH,
            operand.line,
            format!("{user} needs BOOL, got {}", operand.ty),
        )
    }

    fn need_number(&self, user: Tok<'_>, operand: &Operand) -> Result<()> {
        if operand.ty != VarType::Bool {
            return Ok(());
        }
        fail(
            codes::TYPE_MISMATCH,
            operand.line,
            format!("{user} needs INT or REAL, got BOOL"),
        )
    }

    fn unary(&mut self) -> Result<Operand> {
        let line = self.peek().line;
        if self.take_word("NOT") {
            let operand = self.nested(line, Self::unary)?;
            self.need_bool("NOT", &operand)?;
            self.emit(Op::Not)?;
            return Ok(Operand {
                ty: VarType::Bool,
                line,
            });
        }
        if self.take_symbol("-") {
            // `-2147483648` is one literal, because 2147483648 alone is too large.
            if let Tok::Int(v) = self.peek().tok {
                self.next();
                self.emit(Op::PushInt(0i32.wrapping_sub_unsigned(v)))?;
                return Ok(Operand {
                    ty: VarType::Int,
                    line,
                });
            }
            let operand = self.nested(line, Self::unary)?;
            self.need_number(Tok::Symbol("-"), &operand)?;
            self.emit(match operand.ty {
                VarType::Real => Op::NegReal,
                _ => Op::NegInt,
            })?;
            return Ok(Operand {
                ty: operand.ty,
                line,
            });
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Operand> {
        let Token { tok, line } = self.next();
        let op = match tok {
            Tok::Symbol("(") => {
                let inner = self.nested(line, Self::expression)?;
                self.expect_symbol(")")?;
                return Ok(Operand { ty: inner.ty, line });
            }
            Tok::Word(name) if self.peek().tok == Tok::Symbol("(") => {
                return self.nested(line, |p| p.block_call(name, line));
            }
            Tok::Word(word) if word.eq_ignore_ascii_case("TRUE") => Op::PushBool(true),
            Tok::Word(word) if word.eq_ignore_ascii_case("FALSE") => Op::PushBool(false),
            Tok::Word(name) => match self.variable(name, line)? {
                (VarType::Bool, index) => Op::LoadBool(index),
                (VarType::Int, index) => Op::LoadInt(index),
                (VarType::Real, index) => Op::LoadReal(index),
            },
            Tok::Int(v) => match i32::try_from(v) {
                Ok(v) => Op::PushInt(v),
                Err(_) => {
                    return fail(
                        codes::BAD_NUMBER,
                        line,
                        format!("{v} is too large: the highest INT is {}", i32::MAX),
                    );
                }
            },
            Tok::Real(v) => Op::PushReal(v),
            Tok::Address(Address::Di { byte, bit }) => Op::LoadDi { byte, bit },
            Tok::Address(Address::Dq { byte, bit }) => Op::LoadDq { byte, bit },
            Tok::Address(Address::Ai(ch)) => Op::LoadAi { ch },
            Tok::Address(Address::Aq(ch)) => Op::LoadAq { ch },
            Tok::Address(Address::Encoder(ch)) => Op::LoadEncPos { ch },
            Tok::Symbol(_) | Tok::End => {
                return fail(codes::SYNTAX, line, format!("expected a value, got {tok}"));
            }
        };
        self.emit(op)?;
        Ok(Operand {
            ty: op.signature().1.unwrap_or(VarType::Bool),
            line,
        })
    }

    // Blocks

    /// The name of the block, on line `line`, is already taken.
    fn block_call(&mut self, name: &str, line: u32) -> Result<Operand> {
        self.expect_symbol("(")?;
        let op = match name.to_ascii_uppercase().as_str() {
            "TON" => {
                let id = self.block_id("TON", MAX_VM_TONS, line)?;
                self.bool_argument("TON")?;
                let pt_ms = self.time_argument()?;
                Op::CallTon { id, pt_ms }
            }
            "TOF" => {
                let id = self.block_id("TOF", MAX_VM_TOFS, line)?;
                self.bool_argument("TOF")?;
                let pt_ms = self.time_argument()?;
                Op::CallTof { id, pt_ms }
            }
            "R_TRIG" => {
                let id = self.block_id("R_TRIG", MAX_VM_RTRIGS, line)?;
                self.bool_argument("R_TRIG")?;
                Op::CallRTrig { id }
            }
            "F_TRIG" => {
                let id = self.block_id("F_TRIG", MAX_VM_FTRIGS, line)?;
                self.bool_argument("F_TRIG")?;
                Op::CallFTrig { id }
            }
            "PID" => {
                let id = self.block_id("PID", MAX_VM_PIDS, line)?;
                self.real_argument()?;
                self.real_argument()?;
                Op::CallPid {
                    id,
                    kp: self.gain_argument()?,
                    ki: self.gain_argument()?,
                    kd: self.gain_argument()?,
                    out_min: 0.0,
                    out_max: 100.0,
                }
            }
            _ => {
                return fail(
                    codes::UNKNOWN_BLOCK,
                    line,
                    format!("there is no block '{name}'; use TON, TOF, R_TRIG, F_TRIG or PID"),
                );
            }
        };
        self.expect_symbol(")")?;
        self.emit(op)?;
        Ok(Operand {
            ty: op.signature().1.unwrap_or(VarType::Bool),
            line,
        })
    }

    fn block_id(&mut self, kind: &'static str, count: usize, call_line: u32) -> Result<u8> {
        let Token { tok, line } = self.next();
        let id = match tok {
            Tok::Int(v) => u8::try_from(v).ok().filter(|id| usize::from(*id) < count),
            _ => None,
        };
        let Some(id) = id else {
            return fail(
                codes::BAD_BLOCK_ID,
                line,
                format!(
                    "the ID of a {kind} must be a number from 0 to {}, got {tok}",
                    count - 1
                ),
            );
        };
        if let Some((_, _, first)) = self.blocks.iter().find(|b| b.0 == kind && b.1 == id) {
            return fail(
                codes::DUPLICATE_BLOCK_ID,
                line,
                format!("{kind} {id} is already used on line {first}; give each call its own ID"),
            );
        }
        self.blocks.push((kind, id, call_line));
        Ok(id)
    }

    fn bool_argument(&mut self, kind: &str) -> Result<()> {
        self.expect_symbol(",")?;
        let input = self.expression()?;
        self.need_bool(kind, &input)
    }

    fn real_argument(&mut self) -> Result<()> {
        self.expect_symbol(",")?;
        let input = self.expression()?;
        self.need_number(Tok::Word("PID"), &input)?;
        if input.ty == VarType::Int {
            self.emit(Op::IntToReal)?;
        }
        Ok(())
    }

    /// A time in milliseconds.
    fn time_argument(&mut self) -> Result<u32> {
        self.expect_symbol(",")?;
        let Token { tok, line } = self.next();
        match tok {
            Tok::Int(v) => Ok(v),
            _ => fail(
                codes::BAD_PARAMETER,
                line,
                format!("the time must be a whole number of milliseconds, got {tok}"),
            ),
        }
    }

    fn gain_argument(&mut self) -> Result<f32> {
        self.expect_symbol(",")?;
        let sign = if self.take_symbol("-") { -1.0 } else { 1.0 };
        let Token { tok, line } = self.next();
        let gain = match tok {
            Tok::Int(v) => v as f32,
            Tok::Real(v) => v as f32,
            _ => f32::INFINITY,
        };
        if !gain.is_finite() {
            return fail(
                codes::BAD_PARAMETER,
                line,
                format!("a PID gain must be a constant number, got {tok}"),
            );
        }
        Ok(sign * gain)
    }
}

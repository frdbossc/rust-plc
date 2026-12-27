//! Zero-dependency IEC 61131-3 Structured Text (ST / SCL) compiler targeting
//! `plc_core::VmProgram`.
//!
//! Supports:
//! - Optional `VAR ... END_VAR` symbolic variable declarations (`BOOL`, `INT`, `REAL`)
//! - Direct IEC 61131-3 hardware addresses (`%IXb.bit`, `%QXb.bit`, `%IWch`, `%QWch`, `%ENCch`)
//! - `IF ... THEN ... ELSIF ... THEN ... ELSE ... END_IF;` (arbitrarily nested)
//! - Expressions with full operator precedence (`OR`, `XOR`, `AND`, `NOT`, comparisons, `+ - * /`)
//! - Native Rust Function Blocks: `TON(id, in, pt_ms)`, `TOF(id, in, pt_ms)`,
//!   `R_TRIG(id, clk)`, `F_TRIG(id, clk)`, `PID(id, sp, pv, kp, ki, kd)`

use std::collections::BTreeMap;

use plc_core::{Op, VmProgram};

use crate::program_spec::crc32_bytes;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VarType {
    Bool,
    Int,
    Real,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct VarSlot {
    pub ty: VarType,
    pub index: u8,
}

#[derive(Clone, Debug)]
pub struct CompileOutput {
    pub program: VmProgram,
    pub symbols: BTreeMap<String, VarSlot>,
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Int(i32),
    Real(f64),
    IoDi(u8, u8),
    IoDq(u8, u8),
    IoAi(u8),
    IoAq(u8),
    IoEnc(u8),
    Assign, // :=
    Colon,  // :
    Semi,   // ;
    Comma,  // ,
    LParen, // (
    RParen, // )
    Plus,   // +
    Minus,  // -
    Star,   // *
    Slash,  // /
    Eq,     // =
    Ne,     // <>
    Lt,     // <
    Le,     // <=
    Gt,     // >
    Ge,     // >=
}

#[derive(Clone, Debug)]
struct SpannedTok {
    tok: Tok,
    line: usize,
}

fn tokenize(src: &str) -> Result<Vec<SpannedTok>, String> {
    let mut out = Vec::new();
    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.split("//").next().unwrap_or("");
        let bytes = line.as_bytes();
        let mut i = 0usize;

        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if b == b'%' {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.') {
                    i += 1;
                }
                let raw = &line[start..i];
                let tok = parse_io_addr(raw, line_no)?;
                out.push(SpannedTok { tok, line: line_no });
                continue;
            }
            if b.is_ascii_alphabetic() || b == b'_' {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push(SpannedTok {
                    tok: Tok::Ident(line[start..i].to_string()),
                    line: line_no,
                });
                continue;
            }
            if b.is_ascii_digit() {
                let start = i;
                let mut is_real = false;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    if bytes[i] == b'.' {
                        is_real = true;
                    }
                    i += 1;
                }
                let lit = &line[start..i];
                let tok = if is_real {
                    Tok::Real(
                        lit.parse::<f64>()
                            .map_err(|_| format!("line {line_no}: invalid REAL literal '{lit}'"))?,
                    )
                } else {
                    Tok::Int(
                        lit.parse::<i32>()
                            .map_err(|_| format!("line {line_no}: invalid INT literal '{lit}'"))?,
                    )
                };
                out.push(SpannedTok { tok, line: line_no });
                continue;
            }

            let next = bytes.get(i + 1).copied();
            let (tok, adv) = match (b, next) {
                (b':', Some(b'=')) => (Tok::Assign, 2),
                (b'<', Some(b'>')) => (Tok::Ne, 2),
                (b'<', Some(b'=')) => (Tok::Le, 2),
                (b'>', Some(b'=')) => (Tok::Ge, 2),
                (b':', _) => (Tok::Colon, 1),
                (b';', _) => (Tok::Semi, 1),
                (b',', _) => (Tok::Comma, 1),
                (b'(', _) => (Tok::LParen, 1),
                (b')', _) => (Tok::RParen, 1),
                (b'+', _) => (Tok::Plus, 1),
                (b'-', _) => (Tok::Minus, 1),
                (b'*', _) => (Tok::Star, 1),
                (b'/', _) => (Tok::Slash, 1),
                (b'=', _) => (Tok::Eq, 1),
                (b'<', _) => (Tok::Lt, 1),
                (b'>', _) => (Tok::Gt, 1),
                _ => {
                    return Err(format!(
                        "line {line_no}: unexpected character '{}'",
                        b as char
                    ));
                }
            };
            out.push(SpannedTok { tok, line: line_no });
            i += adv;
        }
    }
    Ok(out)
}

fn parse_io_addr(raw: &str, line: usize) -> Result<Tok, String> {
    let up = raw.to_ascii_uppercase();
    if let Some(rest) = up.strip_prefix("%IX") {
        let (b, bit) = rest
            .split_once('.')
            .ok_or_else(|| format!("line {line}: expected %IX<byte>.<bit>, got '{raw}'"))?;
        let byte = b
            .parse::<u8>()
            .map_err(|_| format!("line {line}: invalid byte in '{raw}'"))?;
        let bit_n = bit
            .parse::<u8>()
            .map_err(|_| format!("line {line}: invalid bit in '{raw}'"))?;
        if bit_n >= 8 {
            return Err(format!("line {line}: bit index must be 0..7 in '{raw}'"));
        }
        return Ok(Tok::IoDi(byte, bit_n));
    }
    if let Some(rest) = up.strip_prefix("%QX") {
        let (b, bit) = rest
            .split_once('.')
            .ok_or_else(|| format!("line {line}: expected %QX<byte>.<bit>, got '{raw}'"))?;
        let byte = b
            .parse::<u8>()
            .map_err(|_| format!("line {line}: invalid byte in '{raw}'"))?;
        let bit_n = bit
            .parse::<u8>()
            .map_err(|_| format!("line {line}: invalid bit in '{raw}'"))?;
        if bit_n >= 8 {
            return Err(format!("line {line}: bit index must be 0..7 in '{raw}'"));
        }
        return Ok(Tok::IoDq(byte, bit_n));
    }
    if let Some(rest) = up.strip_prefix("%IW") {
        let ch = rest
            .parse::<u8>()
            .map_err(|_| format!("line {line}: invalid analog input channel in '{raw}'"))?;
        return Ok(Tok::IoAi(ch));
    }
    if let Some(rest) = up.strip_prefix("%QW") {
        let ch = rest
            .parse::<u8>()
            .map_err(|_| format!("line {line}: invalid analog output channel in '{raw}'"))?;
        return Ok(Tok::IoAq(ch));
    }
    if let Some(rest) = up.strip_prefix("%ENC") {
        let ch = rest
            .parse::<u8>()
            .map_err(|_| format!("line {line}: invalid encoder channel in '{raw}'"))?;
        return Ok(Tok::IoEnc(ch));
    }
    Err(format!("line {line}: unsupported IEC address '{raw}'"))
}

struct Parser {
    toks: Vec<SpannedTok>,
    pos: usize,
    prog: VmProgram,
    symbols: BTreeMap<String, VarSlot>,
    next_bool: u8,
    next_int: u8,
    next_real: u8,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.tok)
    }

    fn line(&self) -> usize {
        self.toks
            .get(self.pos)
            .or_else(|| self.toks.last())
            .map(|t| t.line)
            .unwrap_or(1)
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(s)) if s.eq_ignore_ascii_case(kw))
    }

    fn consume_kw(&mut self, kw: &str) -> Result<(), String> {
        if self.is_kw(kw) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("line {}: expected keyword '{kw}'", self.line()))
        }
    }

    fn expect(&mut self, expected: Tok) -> Result<(), String> {
        if self.peek() == Some(&expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!(
                "line {}: expected {:?}, got {:?}",
                self.line(),
                expected,
                self.peek()
            ))
        }
    }

    fn emit(&mut self, op: Op) -> Result<u16, String> {
        self.prog
            .push(op)
            .map_err(|e| format!("line {}: bytecode error {e:?}", self.line()))
    }

    fn parse_var_blocks(&mut self) -> Result<(), String> {
        while self.is_kw("VAR") {
            self.pos += 1;
            while !self.is_kw("END_VAR") {
                let name = match self.peek().cloned() {
                    Some(Tok::Ident(n)) => {
                        self.pos += 1;
                        n
                    }
                    other => {
                        return Err(format!(
                            "line {}: expected variable name in VAR block, got {other:?}",
                            self.line()
                        ));
                    }
                };
                self.expect(Tok::Colon)?;
                let ty_name = match self.peek().cloned() {
                    Some(Tok::Ident(t)) => {
                        self.pos += 1;
                        t
                    }
                    other => {
                        return Err(format!(
                            "line {}: expected type (BOOL/INT/REAL), got {other:?}",
                            self.line()
                        ));
                    }
                };
                self.expect(Tok::Semi)?;
                let (ty, index) = match ty_name.to_ascii_uppercase().as_str() {
                    "BOOL" => {
                        let i = self.next_bool;
                        self.next_bool = self.next_bool.checked_add(1).ok_or("too many BOOLs")?;
                        (VarType::Bool, i)
                    }
                    "INT" | "DINT" => {
                        let i = self.next_int;
                        self.next_int = self.next_int.checked_add(1).ok_or("too many INTs")?;
                        (VarType::Int, i)
                    }
                    "REAL" | "LREAL" => {
                        let i = self.next_real;
                        self.next_real = self.next_real.checked_add(1).ok_or("too many REALs")?;
                        (VarType::Real, i)
                    }
                    other => {
                        return Err(format!(
                            "line {}: unsupported VAR type '{other}' (use BOOL, INT, REAL)",
                            self.line()
                        ));
                    }
                };
                self.symbols.insert(name, VarSlot { ty, index });
            }
            self.consume_kw("END_VAR")?;
        }
        Ok(())
    }

    fn parse_stmt_list(&mut self) -> Result<(), String> {
        while self.pos < self.toks.len() {
            if self.is_kw("END_IF") || self.is_kw("ELSE") || self.is_kw("ELSIF") {
                break;
            }
            self.parse_stmt()?;
        }
        Ok(())
    }

    fn parse_stmt(&mut self) -> Result<(), String> {
        if self.is_kw("IF") {
            return self.parse_if();
        }
        let target = self
            .peek()
            .cloned()
            .ok_or_else(|| format!("line {}: unexpected end of file", self.line()))?;
        self.pos += 1;
        self.expect(Tok::Assign)?;
        let rhs_ty = self.parse_expr()?;
        self.expect(Tok::Semi)?;

        match target {
            Tok::IoDq(byte, bit) => {
                if rhs_ty != VarType::Bool {
                    return Err(format!(
                        "line {}: %QX requires BOOL expression",
                        self.line()
                    ));
                }
                self.emit(Op::StoreDq { byte, bit })?;
            }
            Tok::IoAq(ch) => {
                if rhs_ty == VarType::Real {
                    self.emit(Op::RealToInt)?;
                }
                self.emit(Op::StoreAq { ch })?;
            }
            Tok::Ident(name) => {
                let slot = *self.symbols.get(&name).ok_or_else(|| {
                    format!(
                        "line {}: undeclared variable '{name}' (declare in VAR ... END_VAR)",
                        self.line()
                    )
                })?;
                match (slot.ty, rhs_ty) {
                    (VarType::Bool, VarType::Bool) => {
                        self.emit(Op::StoreBool(slot.index))?;
                    }
                    (VarType::Int, VarType::Int) => {
                        self.emit(Op::StoreInt(slot.index))?;
                    }
                    (VarType::Int, VarType::Real) => {
                        self.emit(Op::RealToInt)?;
                        self.emit(Op::StoreInt(slot.index))?;
                    }
                    (VarType::Real, VarType::Real) => {
                        self.emit(Op::StoreReal(slot.index))?;
                    }
                    (VarType::Real, VarType::Int) => {
                        self.emit(Op::IntToReal)?;
                        self.emit(Op::StoreReal(slot.index))?;
                    }
                    _ => {
                        return Err(format!(
                            "line {}: cannot assign {:?} to {:?} variable '{name}'",
                            self.line(),
                            rhs_ty,
                            slot.ty
                        ));
                    }
                }
            }
            other => {
                return Err(format!(
                    "line {}: invalid assignment target {other:?}",
                    self.line()
                ));
            }
        }
        Ok(())
    }

    fn parse_if(&mut self) -> Result<(), String> {
        self.consume_kw("IF")?;
        let mut end_jumps = Vec::new();

        loop {
            let cty = self.parse_expr()?;
            if cty != VarType::Bool {
                return Err(format!("line {}: IF condition must be BOOL", self.line()));
            }
            self.consume_kw("THEN")?;
            let jfalse = self.emit(Op::JumpIfFalse(0))?;
            self.parse_stmt_list()?;

            if self.is_kw("ELSIF") {
                let jend = self.emit(Op::Jump(0))?;
                end_jumps.push(jend);
                let next_pc = self.prog.len as u16;
                self.prog.code[usize::from(jfalse)] = Op::JumpIfFalse(next_pc);
                self.pos += 1; // consume ELSIF
                continue;
            }
            if self.is_kw("ELSE") {
                let jend = self.emit(Op::Jump(0))?;
                end_jumps.push(jend);
                let else_pc = self.prog.len as u16;
                self.prog.code[usize::from(jfalse)] = Op::JumpIfFalse(else_pc);
                self.pos += 1; // consume ELSE
                self.parse_stmt_list()?;
            } else {
                let after_pc = self.prog.len as u16;
                self.prog.code[usize::from(jfalse)] = Op::JumpIfFalse(after_pc);
            }
            break;
        }

        self.consume_kw("END_IF")?;
        let _ = self.expect(Tok::Semi);
        let end_pc = self.prog.len as u16;
        for j in end_jumps {
            self.prog.code[usize::from(j)] = Op::Jump(end_pc);
        }
        Ok(())
    }

    fn parse_expr(&mut self) -> Result<VarType, String> {
        let mut ty = self.parse_xor()?;
        while self.is_kw("OR") {
            self.pos += 1;
            let rhs = self.parse_xor()?;
            if ty != VarType::Bool || rhs != VarType::Bool {
                return Err(format!("line {}: OR requires BOOL operands", self.line()));
            }
            self.emit(Op::Or)?;
            ty = VarType::Bool;
        }
        Ok(ty)
    }

    fn parse_xor(&mut self) -> Result<VarType, String> {
        let mut ty = self.parse_and()?;
        while self.is_kw("XOR") {
            self.pos += 1;
            let rhs = self.parse_and()?;
            if ty != VarType::Bool || rhs != VarType::Bool {
                return Err(format!("line {}: XOR requires BOOL operands", self.line()));
            }
            self.emit(Op::Xor)?;
            ty = VarType::Bool;
        }
        Ok(ty)
    }

    fn parse_and(&mut self) -> Result<VarType, String> {
        let mut ty = self.parse_cmp()?;
        while self.is_kw("AND") {
            self.pos += 1;
            let rhs = self.parse_cmp()?;
            if ty != VarType::Bool || rhs != VarType::Bool {
                return Err(format!("line {}: AND requires BOOL operands", self.line()));
            }
            self.emit(Op::And)?;
            ty = VarType::Bool;
        }
        Ok(ty)
    }

    fn parse_cmp(&mut self) -> Result<VarType, String> {
        let lhs = self.parse_add()?;
        let op = match self.peek() {
            Some(Tok::Eq) => Some(Tok::Eq),
            Some(Tok::Ne) => Some(Tok::Ne),
            Some(Tok::Lt) => Some(Tok::Lt),
            Some(Tok::Le) => Some(Tok::Le),
            Some(Tok::Gt) => Some(Tok::Gt),
            Some(Tok::Ge) => Some(Tok::Ge),
            _ => None,
        };
        let Some(op) = op else {
            return Ok(lhs);
        };
        self.pos += 1;
        let rhs = self.parse_add()?;
        match (lhs, rhs) {
            (VarType::Int, VarType::Int) => {
                let instr = match op {
                    Tok::Eq => Op::EqInt,
                    Tok::Ne => Op::NeInt,
                    Tok::Lt => Op::LtInt,
                    Tok::Le => Op::LeInt,
                    Tok::Gt => Op::GtInt,
                    Tok::Ge => Op::GeInt,
                    _ => unreachable!(),
                };
                self.emit(instr)?;
                Ok(VarType::Bool)
            }
            (VarType::Real, VarType::Real)
            | (VarType::Real, VarType::Int)
            | (VarType::Int, VarType::Real) => {
                let instr = match op {
                    Tok::Lt | Tok::Le => Op::LtReal,
                    Tok::Gt | Tok::Ge => Op::GtReal,
                    _ => {
                        return Err(format!(
                            "line {}: use < or > for REAL comparisons",
                            self.line()
                        ));
                    }
                };
                self.emit(instr)?;
                Ok(VarType::Bool)
            }
            _ => Err(format!(
                "line {}: incompatible comparison types {:?} and {:?}",
                self.line(),
                lhs,
                rhs
            )),
        }
    }

    fn parse_add(&mut self) -> Result<VarType, String> {
        let mut lhs = self.parse_mul()?;
        while matches!(self.peek(), Some(Tok::Plus | Tok::Minus)) {
            let is_plus = matches!(self.peek(), Some(Tok::Plus));
            self.pos += 1;
            let rhs = self.parse_mul()?;
            if lhs == VarType::Real || rhs == VarType::Real {
                self.emit(if is_plus { Op::AddReal } else { Op::SubReal })?;
                lhs = VarType::Real;
            } else {
                self.emit(if is_plus { Op::AddInt } else { Op::SubInt })?;
                lhs = VarType::Int;
            }
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<VarType, String> {
        let mut lhs = self.parse_unary()?;
        while matches!(self.peek(), Some(Tok::Star | Tok::Slash)) {
            let is_mul = matches!(self.peek(), Some(Tok::Star));
            self.pos += 1;
            let rhs = self.parse_unary()?;
            if lhs == VarType::Real || rhs == VarType::Real {
                self.emit(if is_mul { Op::MulReal } else { Op::DivReal })?;
                lhs = VarType::Real;
            } else {
                self.emit(if is_mul { Op::MulInt } else { Op::DivInt })?;
                lhs = VarType::Int;
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<VarType, String> {
        if self.is_kw("NOT") {
            self.pos += 1;
            let t = self.parse_unary()?;
            if t != VarType::Bool {
                return Err(format!("line {}: NOT requires BOOL operand", self.line()));
            }
            self.emit(Op::Not)?;
            return Ok(VarType::Bool);
        }
        if matches!(self.peek(), Some(Tok::Minus)) {
            self.pos += 1;
            self.emit(Op::PushInt(0))?;
            let t = self.parse_unary()?;
            if t == VarType::Real {
                self.emit(Op::SubReal)?;
                return Ok(VarType::Real);
            }
            self.emit(Op::SubInt)?;
            return Ok(VarType::Int);
        }
        self.parse_primary()
    }

    fn parse_const_u8(&mut self) -> Result<u8, String> {
        match self.peek().cloned() {
            Some(Tok::Int(v)) if (0..=255).contains(&v) => {
                self.pos += 1;
                Ok(v as u8)
            }
            other => Err(format!(
                "line {}: expected constant u8 ID, got {other:?}",
                self.line()
            )),
        }
    }

    fn parse_const_u32(&mut self) -> Result<u32, String> {
        match self.peek().cloned() {
            Some(Tok::Int(v)) if v >= 0 => {
                self.pos += 1;
                Ok(v as u32)
            }
            other => Err(format!(
                "line {}: expected constant u32, got {other:?}",
                self.line()
            )),
        }
    }

    fn parse_const_f32(&mut self) -> Result<f32, String> {
        match self.peek().cloned() {
            Some(Tok::Real(v)) => {
                self.pos += 1;
                Ok(v as f32)
            }
            Some(Tok::Int(v)) => {
                self.pos += 1;
                Ok(v as f32)
            }
            other => Err(format!(
                "line {}: expected numeric constant, got {other:?}",
                self.line()
            )),
        }
    }

    fn parse_primary(&mut self) -> Result<VarType, String> {
        let tok = self
            .peek()
            .cloned()
            .ok_or_else(|| format!("line {}: unexpected EOF in expression", self.line()))?;
        self.pos += 1;

        match tok {
            Tok::Int(v) => {
                self.emit(Op::PushInt(v))?;
                Ok(VarType::Int)
            }
            Tok::Real(v) => {
                self.emit(Op::PushReal(v))?;
                Ok(VarType::Real)
            }
            Tok::IoDi(byte, bit) => {
                self.emit(Op::LoadDi { byte, bit })?;
                Ok(VarType::Bool)
            }
            Tok::IoDq(byte, bit) => {
                self.emit(Op::LoadDq { byte, bit })?;
                Ok(VarType::Bool)
            }
            Tok::IoAi(ch) => {
                self.emit(Op::LoadAi { ch })?;
                Ok(VarType::Int)
            }
            Tok::IoEnc(ch) => {
                self.emit(Op::LoadEncPos { ch })?;
                Ok(VarType::Int)
            }
            Tok::LParen => {
                let ty = self.parse_expr()?;
                self.expect(Tok::RParen)?;
                Ok(ty)
            }
            Tok::Ident(name) => {
                if name.eq_ignore_ascii_case("TRUE") {
                    self.emit(Op::PushBool(true))?;
                    return Ok(VarType::Bool);
                }
                if name.eq_ignore_ascii_case("FALSE") {
                    self.emit(Op::PushBool(false))?;
                    return Ok(VarType::Bool);
                }
                // Built-in native Rust Function Block calls
                if matches!(self.peek(), Some(Tok::LParen)) {
                    return self.parse_fb_call(&name);
                }
                let slot = *self.symbols.get(&name).ok_or_else(|| {
                    format!("line {}: undeclared identifier '{name}'", self.line())
                })?;
                match slot.ty {
                    VarType::Bool => self.emit(Op::LoadBool(slot.index))?,
                    VarType::Int => self.emit(Op::LoadInt(slot.index))?,
                    VarType::Real => self.emit(Op::LoadReal(slot.index))?,
                };
                Ok(slot.ty)
            }
            other => Err(format!("line {}: unexpected token {other:?}", self.line())),
        }
    }

    fn parse_fb_call(&mut self, name: &str) -> Result<VarType, String> {
        self.expect(Tok::LParen)?;
        match name.to_ascii_uppercase().as_str() {
            "TON" => {
                let id = self.parse_const_u8()?;
                self.expect(Tok::Comma)?;
                let in_ty = self.parse_expr()?;
                if in_ty != VarType::Bool {
                    return Err(format!("line {}: TON input must be BOOL", self.line()));
                }
                self.expect(Tok::Comma)?;
                let pt_ms = self.parse_const_u32()?;
                self.expect(Tok::RParen)?;
                self.emit(Op::CallTon { id, pt_ms })?;
                Ok(VarType::Bool)
            }
            "TOF" => {
                let id = self.parse_const_u8()?;
                self.expect(Tok::Comma)?;
                let in_ty = self.parse_expr()?;
                if in_ty != VarType::Bool {
                    return Err(format!("line {}: TOF input must be BOOL", self.line()));
                }
                self.expect(Tok::Comma)?;
                let pt_ms = self.parse_const_u32()?;
                self.expect(Tok::RParen)?;
                self.emit(Op::CallTof { id, pt_ms })?;
                Ok(VarType::Bool)
            }
            "R_TRIG" => {
                let id = self.parse_const_u8()?;
                self.expect(Tok::Comma)?;
                let in_ty = self.parse_expr()?;
                if in_ty != VarType::Bool {
                    return Err(format!("line {}: R_TRIG input must be BOOL", self.line()));
                }
                self.expect(Tok::RParen)?;
                self.emit(Op::CallRTrig { id })?;
                Ok(VarType::Bool)
            }
            "F_TRIG" => {
                let id = self.parse_const_u8()?;
                self.expect(Tok::Comma)?;
                let in_ty = self.parse_expr()?;
                if in_ty != VarType::Bool {
                    return Err(format!("line {}: F_TRIG input must be BOOL", self.line()));
                }
                self.expect(Tok::RParen)?;
                self.emit(Op::CallFTrig { id })?;
                Ok(VarType::Bool)
            }
            "PID" => {
                let id = self.parse_const_u8()?;
                self.expect(Tok::Comma)?;
                let _sp_ty = self.parse_expr()?;
                self.expect(Tok::Comma)?;
                let _pv_ty = self.parse_expr()?;
                self.expect(Tok::Comma)?;
                let kp = self.parse_const_f32()?;
                self.expect(Tok::Comma)?;
                let ki = self.parse_const_f32()?;
                self.expect(Tok::Comma)?;
                let kd = self.parse_const_f32()?;
                self.expect(Tok::RParen)?;
                self.emit(Op::CallPid {
                    id,
                    kp,
                    ki,
                    kd,
                    out_min: 0.0,
                    out_max: 100.0,
                })?;
                Ok(VarType::Real)
            }
            other => Err(format!(
                "line {}: unknown function block '{other}' (supported: TON, TOF, R_TRIG, F_TRIG, PID)",
                self.line()
            )),
        }
    }
}

/// Compiles IEC 61131-3 ST/SCL source code into a verified, zero-allocation `VmProgram`.
pub fn compile_st(source: &str, revision: u32) -> Result<CompileOutput, String> {
    let toks = tokenize(source)?;
    let mut parser = Parser {
        toks,
        pos: 0,
        prog: VmProgram {
            revision: revision.max(1),
            crc32: crc32_bytes(source.as_bytes()),
            ..VmProgram::empty()
        },
        symbols: BTreeMap::new(),
        next_bool: 0,
        next_int: 0,
        next_real: 0,
    };

    parser.parse_var_blocks()?;
    parser.parse_stmt_list()?;
    if parser.pos < parser.toks.len() {
        return Err(format!(
            "line {}: unexpected trailing token {:?}",
            parser.line(),
            parser.peek()
        ));
    }
    parser.emit(Op::Halt)?;
    parser
        .prog
        .verify()
        .map_err(|e| format!("bytecode verification failed: {e:?}"))?;

    Ok(CompileOutput {
        program: parser.prog,
        symbols: parser.symbols,
    })
}

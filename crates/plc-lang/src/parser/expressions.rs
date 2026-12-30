//! Expressions (chapter 6.1 of `docs/language.md`).

use super::*;

/// The operators from the last to the first that binds, without `**`.
const LEVELS: usize = 7;

/// The level and the operator of a token between two operands.
fn binary(token: Seen) -> Option<(usize, BinaryOp)> {
    Some(match (token.kind, token.keyword) {
        (_, Some(Keyword::Or)) => (0, BinaryOp::Or),
        (_, Some(Keyword::Xor)) => (1, BinaryOp::Xor),
        (_, Some(Keyword::And)) => (2, BinaryOp::And),
        (_, Some(Keyword::Mod)) => (6, BinaryOp::Mod),
        (TokenKind::Symbol(sym), _) => match sym {
            Sym::And => (2, BinaryOp::And),
            Sym::Equal => (3, BinaryOp::Equal),
            Sym::NotEqual => (3, BinaryOp::NotEqual),
            Sym::Less => (4, BinaryOp::Less),
            Sym::Greater => (4, BinaryOp::Greater),
            Sym::LessEqual => (4, BinaryOp::LessEqual),
            Sym::GreaterEqual => (4, BinaryOp::GreaterEqual),
            Sym::Plus => (5, BinaryOp::Plus),
            Sym::Minus => (5, BinaryOp::Minus),
            Sym::Times => (6, BinaryOp::Times),
            Sym::Divide => (6, BinaryOp::Divide),
            _ => return None,
        },
        _ => return None,
    })
}

impl Parser<'_> {
    pub(super) fn expression(&mut self) -> Outcome<Node<Expr>> {
        let expression = self.level(0)?;
        let token = self.cur();
        match token.keyword {
            // `AND_THEN` and `OR_ELSE` stand where an operator can stand.
            Some(Keyword::Unsupported(feature)) if !token.starts_line && !self.is_name(token) => {
                Err(self.unsupported(feature, token.span))
            }
            _ => Ok(expression),
        }
    }

    fn level(&mut self, level: usize) -> Outcome<Node<Expr>> {
        if level == LEVELS {
            return self.power();
        }
        let first = self.level(level + 1)?;
        let mut rest = Vec::new();
        while let Some((_, op)) = binary(self.cur()).filter(|(l, _)| *l == level) {
            let span = self.advance().span;
            let op = Node { value: op, span };
            rest.push((op, self.level(level + 1)?));
        }
        Ok(chain(first, rest))
    }

    /// `a ** b`, which needs brackets next to another operator of its kind (R-6.1.3).
    fn power(&mut self) -> Outcome<Node<Expr>> {
        let first = self.unary()?;
        let mut rest = Vec::new();
        while self.is_symbol(Sym::Power) {
            let span = self.advance().span;
            let wrong = if !rest.is_empty() {
                Some("write brackets: (a ** b) ** c or a ** (b ** c)".to_string())
            } else if let Expr::Unary(op, _) = &first.value {
                let op = op.value.text();
                let blank = if op == "NOT" { " " } else { "" };
                Some(format!(
                    "write brackets: ({op}{blank}a) ** b or {op}{blank}(a ** b)"
                ))
            } else {
                None
            };
            if let Some(message) = wrong {
                self.report(codes::POWER_NEEDS_BRACKETS, span, message);
            }
            let op = Node {
                value: BinaryOp::Power,
                span,
            };
            rest.push((op, self.unary()?));
        }
        Ok(chain(first, rest))
    }

    fn unary(&mut self) -> Outcome<Node<Expr>> {
        let token = self.cur();
        let op = match (token.kind, token.keyword) {
            (TokenKind::Symbol(Sym::Minus), _) => UnaryOp::Minus,
            (TokenKind::Symbol(Sym::Plus), _) => UnaryOp::Plus,
            (_, Some(Keyword::Not)) => UnaryOp::Not,
            _ => return self.primary(),
        };
        self.advance();
        let operand = self.nested(token.span, Self::unary)?;
        let span = token.span.to(operand.span);
        let op = Node {
            value: op,
            span: token.span,
        };
        Ok(Node {
            value: Expr::Unary(op, Box::new(operand)),
            span,
        })
    }

    pub(super) fn primary(&mut self) -> Outcome<Node<Expr>> {
        let token = self.cur();
        let text = self.slice(token.span);
        // The lexer has checked these with the same functions.
        let value = match token.kind {
            TokenKind::Number => literal::number(text).ok().map(Expr::Literal),
            TokenKind::Time => literal::time(text).ok().map(|ns| {
                let value = literal::Value::Int(ns.into());
                Expr::Literal(Literal::Typed(plc_vm::Elementary::Time, value))
            }),
            TokenKind::Text => {
                let inside = text.get(1..text.len() - 1).unwrap_or_default();
                let bytes = literal::string(inside).ok();
                bytes.map(|bytes| Expr::Literal(Literal::Text(bytes)))
            }
            TokenKind::Address => literal::address(text).ok().map(Expr::Address),
            TokenKind::Bad(reported) => Some(Expr::Bad(reported)),
            TokenKind::Word => return self.word_expression(token),
            TokenKind::Symbol(Sym::Open) => {
                return self.nested(token.span, |p| {
                    p.advance();
                    let inner = p.expression()?;
                    if p.is_symbol(Sym::Assign) {
                        return Err(p.list_outside_declaration(token.span));
                    }
                    p.expect(Sym::Close)?;
                    Ok(Node {
                        value: Expr::Brackets(Box::new(inner)),
                        span: token.span.to(p.last().span),
                    })
                });
            }
            TokenKind::Symbol(Sym::OpenIndex) => {
                return Err(self.list_outside_declaration(token.span));
            }
            _ => return Err(self.missing("a value")),
        };
        self.advance();
        Ok(Node {
            value: value.unwrap_or_else(|| Expr::Bad(self.bug(token.span))),
            span: token.span,
        })
    }

    fn list_outside_declaration(&mut self, span: Span) -> Reported {
        let message = "a list of values can only be used as a start value in a declaration";
        self.report(codes::SYNTAX, span, message)
    }

    fn word_expression(&mut self, token: Seen) -> Outcome<Node<Expr>> {
        let node = |value| Node {
            value,
            span: token.span,
        };
        let boolean = |value| {
            let value = literal::Value::Bool(value);
            Expr::Literal(Literal::Typed(plc_vm::Elementary::Bool, value))
        };
        if !self.is_name(token) {
            match token.keyword {
                Some(Keyword::True) => {
                    self.advance();
                    return Ok(node(boolean(true)));
                }
                Some(Keyword::False) => {
                    self.advance();
                    return Ok(node(boolean(false)));
                }
                Some(Keyword::Null) => {
                    self.advance();
                    return Ok(node(Expr::Null));
                }
                Some(Keyword::This | Keyword::Super) => {}
                // `TIME()` is a function.
                Some(Keyword::Time) if self.at(1).kind == TokenKind::Symbol(Sym::Open) => {}
                Some(Keyword::Unsupported(feature)) => {
                    return Err(self.unsupported(feature, token.span));
                }
                Some(keyword) if keyword.is_only_a_type() => {
                    let name = keyword.text();
                    return Err(self.fail(format!(
                        "'{name}' is a type; a conversion has two types, such as DINT_TO_{name}"
                    )));
                }
                _ => return Err(self.missing("a value")),
            }
        }
        let variable = self.variable()?;
        if let Some(value) = self.enum_value(&variable)? {
            return Ok(value);
        }
        if self.is_symbol(Sym::Open) {
            let call = self.call(variable)?;
            if self.is_symbol(Sym::Point)
                || self.is_symbol(Sym::OpenIndex)
                || self.is_symbol(Sym::Deref)
            {
                return Err(self.fail(
                    "a part of a result can't be used directly; assign the result to a variable \
                     first",
                ));
            }
            return Ok(Node {
                value: Expr::Call(Box::new(call)),
                span: token.span.to(self.last().span),
            });
        }
        Ok(Node {
            value: Expr::Variable(variable),
            span: token.span.to(self.last().span),
        })
    }

    /// The `#Auto` of `Mode#Auto`.
    fn enum_value(&mut self, ty: &Variable) -> Outcome<Option<Node<Expr>>> {
        let VarBase::Name(ty_name) = &ty.base else {
            return Ok(None);
        };
        if !self.is_symbol(Sym::Hash) || !ty.steps.is_empty() {
            return Ok(None);
        }
        self.advance();
        let token = self.advance();
        let value = Expr::EnumValue(ty_name.clone(), self.name_of(token));
        Ok(Some(Node {
            value,
            span: ty_name.span.to(token.span),
        }))
    }

    /// A name (or `THIS`/`SUPER`) and what follows it: `.Member`, `[i]`, `.3`, and `^`.
    pub(super) fn variable(&mut self) -> Outcome<Variable> {
        let token = self.advance();
        let base = match token.keyword {
            Some(Keyword::This) if !self.is_name(token) => VarBase::This(token.span),
            Some(Keyword::Super) if !self.is_name(token) => VarBase::Super(token.span),
            _ => VarBase::Name(self.name_of(token)),
        };
        let mut steps = Vec::new();
        loop {
            let first = self.cur().span;
            let step = if self.take_symbol(Sym::Point) {
                self.step()?
            } else if self.is_symbol(Sym::OpenIndex) {
                self.nested(first, Self::index)?
            } else if self.take_symbol(Sym::Deref) {
                Step::Deref
            } else {
                break;
            };
            steps.push(Node {
                value: step,
                span: first.to(self.last().span),
            });
        }
        Ok(Variable { base, steps })
    }

    /// Behind a point.
    fn step(&mut self) -> Outcome<Step> {
        let token = self.cur();
        let text = self.slice(token.span);
        match token.kind {
            TokenKind::Number if text.bytes().all(|b| b.is_ascii_digit()) => {
                self.advance();
                Ok(Step::Bit(text.parse().unwrap_or(u32::MAX)))
            }
            TokenKind::Partial => {
                self.advance();
                let bit = text[1..].strip_prefix(['x', 'X']);
                let digits = bit.filter(|b| !b.is_empty() && b.bytes().all(|b| b.is_ascii_digit()));
                match digits {
                    Some(digits) => Ok(Step::Bit(digits.parse().unwrap_or(u32::MAX))),
                    None => {
                        let message =
                            format!("'{text}': only a single bit can be reached, as in .%X3 or .3");
                        Err(self.report(codes::NOT_SUPPORTED, token.span, message))
                    }
                }
            }
            // `Class` is a word of the standard, and a property of an ALARM (R-1.3.7).
            _ if self.is_name(token) || text.eq_ignore_ascii_case("CLASS") => {
                self.advance();
                Ok(Step::Member(self.name_of(token)))
            }
            TokenKind::Bad(reported) => {
                self.advance();
                Err(reported)
            }
            _ => Err(self.missing("a member or bit number")),
        }
    }

    fn index(&mut self) -> Outcome<Step> {
        self.advance();
        let mut indexes = Vec::new();
        loop {
            indexes.push(self.expression()?);
            if !self.take_symbol(Sym::Comma) {
                break;
            }
        }
        self.expect(Sym::CloseIndex)?;
        Ok(Step::Index(indexes))
    }

    /// Starts at the opening bracket.
    pub(super) fn call(&mut self, target: Variable) -> Outcome<Call> {
        let open = self.cur().span;
        self.nested(open, |p| {
            p.advance();
            let mut arguments = Vec::new();
            if !p.is_symbol(Sym::Close) {
                loop {
                    arguments.push(p.argument()?);
                    if !p.take_symbol(Sym::Comma) {
                        break;
                    }
                }
            }
            p.expect(Sym::Close)?;
            Ok(Call {
                target,
                arguments,
                close: p.last().span,
            })
        })
    }

    fn argument(&mut self) -> Outcome<Argument> {
        let token = self.cur();
        let sign = self.at(1).kind;
        let is_output = sign == TokenKind::Symbol(Sym::Output);
        let has_name = is_output || sign == TokenKind::Symbol(Sym::Assign);
        let name = if token.kind == TokenKind::Word && has_name {
            self.advance();
            self.advance();
            Some(self.name_of(token))
        } else {
            None
        };
        let is_output = is_output && name.is_some();
        if is_output && (self.is_symbol(Sym::Comma) || self.is_symbol(Sym::Close)) {
            return Err(
                self.fail("a variable must follow =>; leave the output out if you don't need it")
            );
        }
        let value = self.expression()?;
        Ok(Argument {
            name,
            is_output,
            span: token.span.to(value.span),
            value,
        })
    }
}

fn chain(first: Node<Expr>, rest: Vec<(Node<BinaryOp>, Node<Expr>)>) -> Node<Expr> {
    let Some((_, last)) = rest.last() else {
        return first;
    };
    Node {
        span: first.span.to(last.span),
        value: Expr::Chain {
            first: Box::new(first),
            rest,
        },
    }
}

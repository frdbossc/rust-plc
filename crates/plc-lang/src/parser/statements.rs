//! Statements (chapter 7 of `docs/language.md`).

use super::*;

/// The variable, start, limit and step of a FOR.
type ForHeader = (Node<Expr>, Node<Expr>, Node<Expr>, Option<Node<Expr>>);

impl Open {
    fn accepts(&self, keyword: Keyword) -> bool {
        let inside = match self.keyword {
            Keyword::If => matches!(keyword, Keyword::Else | Keyword::Elsif),
            Keyword::Case => keyword == Keyword::Else,
            Keyword::Repeat => keyword == Keyword::Until,
            _ => false,
        };
        inside || keyword == self.end
    }
}

impl Parser<'_> {
    /// Statements up to a word that ends or continues an open statement, a label of an open
    /// CASE, or the end of the POU.
    pub(super) fn statements(&mut self) -> Vec<Node<Stmt>> {
        let mut statements = Vec::new();
        while !self.gave_up {
            let token = self.cur();
            if token.kind == TokenKind::End
                || is_part(token.keyword)
                || is_end_of_pou(token.keyword)
            {
                break;
            }
            if let Some(keyword) = token.keyword.filter(|k| is_end(Some(*k))) {
                if self.open.iter().any(|open| open.accepts(keyword)) {
                    break;
                }
                self.stray(keyword);
                continue;
            }
            if let Some(keyword) = token.keyword.filter(|k| section_kind(*k).is_some()) {
                let message = format!("{} must stand above the first statement", keyword.text());
                self.report(codes::SYNTAX, token.span, message);
                let section = self.section();
                self.late_sections.push(section);
                continue;
            }
            if self.is_label() {
                break;
            }
            let from = self.pos;
            let value = match self.statement() {
                Ok(statement) => statement,
                Err(Failed) => {
                    // Always go on, also when nothing was read.
                    if self.pos == from {
                        self.advance();
                    }
                    if !self.gave_up {
                        self.skip_statement();
                    }
                    Stmt::Bad
                }
            };
            statements.push(Node {
                value,
                span: token.span.to(self.last().span),
            });
        }
        statements
    }

    /// An end word, `ELSE`, `ELSIF` or `UNTIL` without its start.
    fn stray(&mut self, keyword: Keyword) {
        let start = match keyword {
            Keyword::EndIf | Keyword::Elsif => "IF",
            Keyword::Else => "IF or CASE",
            Keyword::EndCase => "CASE",
            Keyword::EndFor => "FOR",
            Keyword::EndWhile => "WHILE",
            Keyword::EndRepeat | Keyword::Until => "REPEAT",
            Keyword::EndVar => "VAR",
            Keyword::EndStruct => "STRUCT",
            _ => "TYPE",
        };
        self.fail(format!("this {} has no {start}", keyword.text()));
        self.advance();
        if keyword == Keyword::Elsif {
            self.skip_header(Keyword::Then);
        }
        self.take_symbol(Sym::Semicolon);
    }

    /// Skips to behind the next `;`, or to a keyword where reading can go on.
    fn skip_statement(&mut self) {
        loop {
            let token = self.cur();
            let stops = matches!(
                token.keyword,
                Some(
                    Keyword::If
                        | Keyword::Case
                        | Keyword::For
                        | Keyword::While
                        | Keyword::Repeat
                        | Keyword::Exit
                        | Keyword::Continue
                        | Keyword::Return
                )
            ) || is_end(token.keyword)
                || is_part(token.keyword)
                || token.keyword.and_then(section_kind).is_some()
                || token.kind == TokenKind::End
                || (token.starts_line && self.starts_simple_statement());
            if stops {
                return;
            }
            self.advance();
            if token.kind == TokenKind::Symbol(Sym::Semicolon) {
                return;
            }
        }
    }

    /// `x :=` or `t(IN :=`: what a new line rarely starts with inside a statement.
    fn starts_simple_statement(&self) -> bool {
        let next = |ahead: usize, sym| self.at(ahead).kind == TokenKind::Symbol(sym);
        self.is_name(self.cur())
            && (next(1, Sym::Assign)
                || (next(1, Sym::Open)
                    && self.at(2).kind == TokenKind::Word
                    && next(3, Sym::Assign)))
    }

    fn statement(&mut self) -> Parse<Stmt> {
        let token = self.cur();
        let simple = |p: &mut Self, statement| {
            p.advance();
            p.end_of_line("';'")?;
            Ok(statement)
        };
        if self.is_name(token) || token.kind == TokenKind::Address {
            return self.assignment_or_call();
        }
        match token.keyword {
            Some(Keyword::If) => self.block(Keyword::EndIf, Self::if_statement),
            Some(Keyword::Case) => self.block(Keyword::EndCase, Self::case_statement),
            Some(Keyword::For) => self.block(Keyword::EndFor, Self::for_statement),
            Some(Keyword::While) => self.block(Keyword::EndWhile, Self::while_statement),
            Some(Keyword::Repeat) => self.block(Keyword::EndRepeat, Self::repeat_statement),
            Some(Keyword::Exit) => simple(self, Stmt::Exit),
            Some(Keyword::Continue) => simple(self, Stmt::Continue),
            Some(Keyword::Return) => simple(self, Stmt::Return),
            Some(Keyword::Time) if self.at(1).kind == TokenKind::Symbol(Sym::Open) => {
                self.assignment_or_call()
            }
            Some(Keyword::Unsupported(feature)) => {
                self.advance();
                let failed = self.unsupported(feature, token.span);
                let word = self.slice(token.span).to_string();
                if !word.eq_ignore_ascii_case("GOTO") && self.skip_to_end_of(&word) {
                    self.take_symbol(Sym::Semicolon);
                    return Ok(Stmt::Bad);
                }
                Err(failed)
            }
            _ => {
                if self.take_symbol(Sym::Semicolon) {
                    return Ok(Stmt::Empty);
                }
                Err(self.fail(format!(
                    "expected a statement, got {}",
                    self.describe(token)
                )))
            }
        }
    }

    fn assignment_or_call(&mut self) -> Parse<Stmt> {
        let first = self.cur();
        let (target, name) = if first.kind == TokenKind::Address {
            let target = self.primary()?;
            let name = self.slice(first.span).to_string();
            (target, name)
        } else {
            let variable = self.variable()?;
            if self.is_symbol(Sym::Open) {
                let call = self.call(variable)?;
                if self.is_symbol(Sym::Assign) {
                    return Err(self.fail("a value can't be assigned to a call"));
                }
                self.end_of_line("';'")?;
                return Ok(Stmt::Call(call));
            }
            let span = first.span.to(self.last().span);
            let name = self.slice(span).to_string();
            let target = Node {
                value: Expr::Variable(variable),
                span,
            };
            (target, name)
        };

        let token = self.cur();
        let next_is_equal = self.at(1).kind == TokenKind::Symbol(Sym::Equal)
            && self.at(1).span.start == token.span.end;
        match token.kind {
            TokenKind::Symbol(Sym::Assign) => {
                self.advance();
            }
            TokenKind::Symbol(Sym::Equal) if !self.is_known() => {
                self.fail(format!("write {name} := ... to assign; = compares"));
                self.advance();
            }
            TokenKind::Symbol(op @ (Sym::Plus | Sym::Minus | Sym::Times | Sym::Divide))
                if next_is_equal =>
            {
                let op = op.text();
                return Err(self.fail(format!(
                    "write {name} := {name} {op} ...; {op}= doesn't exist"
                )));
            }
            TokenKind::Symbol(Sym::Colon) => {
                let equal = self.at(1).kind == TokenKind::Symbol(Sym::Equal);
                return Err(self.fail(if equal {
                    "write := without a blank inside".to_string()
                } else {
                    format!("'{name}:' is a jump label, which isn't supported; to assign, write :=")
                }));
            }
            _ => {
                let what = if name.contains(['.', '[', '%']) {
                    "':='".to_string()
                } else {
                    format!("':=' to assign or '(' to call '{name}'")
                };
                return Err(self.missing(&what));
            }
        }
        let value = self.expression()?;
        if self.is_symbol(Sym::Assign) && !self.cur().starts_line {
            return Err(self.fail("one assignment in each statement; write a := 5; b := 5;"));
        }
        self.end_of_line("';' or an operator")?;
        Ok(Stmt::Assign { target, value })
    }

    // Statements with a body

    fn indent(&self, token: Seen) -> Option<u32> {
        let before = &self.text[..token.span.start as usize];
        let start = before.rfind(['\r', '\n']).map_or(0, |i| i + 1);
        // Tabs and spaces count the same; people don't mix them in one file.
        token.starts_line.then(|| token.span.start - start as u32)
    }

    /// Reads a statement that ends with `end`. Starts at its keyword.
    fn block(&mut self, end: Keyword, inner: fn(&mut Self) -> Parse<Stmt>) -> Parse<Stmt> {
        let token = self.cur();
        if self.nesting >= MAX_NESTING {
            self.gave_up = true;
        }
        self.nested(token.span, |p| {
            p.open.push(Open {
                keyword: token.keyword.unwrap_or(end),
                end,
                span: token.span,
                indent: p.indent(token),
                suspect: None,
                else_if: false,
            });
            let depth = p.open.len();
            p.advance();
            let statement = inner(p);
            p.open.truncate(depth);
            if let Some(open) = p.open.pop() {
                p.close(open);
            }
            statement
        })
    }

    fn close(&mut self, open: Open) {
        if self.gave_up {
            return;
        }
        let token = self.cur();
        if token.keyword == Some(open.end) {
            // An end that stands under another statement than the one it closes: remember this,
            // because then an end is missing here and not where it is noticed.
            if let (Some(mine), Some(its)) = (open.indent, self.indent(token)) {
                let outer = self.open.iter_mut().rev().find(|o| o.end == open.end);
                if let Some(outer) = outer.filter(|o| its < mine && o.indent == Some(its)) {
                    outer.suspect.get_or_insert(open.span);
                }
            }
            self.advance();
            self.take_symbol(Sym::Semicolon);
            return;
        }
        if self.is_known() {
            return;
        }
        let word = open.keyword.text();
        let message = format!("this {word} has no {}", open.end.text());
        self.report(
            codes::NOT_CLOSED,
            open.suspect.unwrap_or(open.span),
            message,
        );
        if open.else_if && open.suspect.is_none() {
            self.help("write ELSIF for ELSE IF, or give the second IF its own END_IF");
        }
    }

    /// An expression up to `end`, such as `THEN`. After an error, `end` is still found.
    fn header(&mut self, end: Keyword) -> Node<Expr> {
        let first = self.cur().span;
        let Ok(condition) = self.expression() else {
            self.skip_header(end);
            return bad(first);
        };
        if self.is_symbol(Sym::Assign) {
            self.fail("write = to compare; := assigns");
        } else if self.take_keyword(end) {
            return condition;
        } else {
            let next_line = self.cur().starts_line;
            self.missing(end.text());
            if next_line {
                return condition;
            }
        }
        self.skip_header(end);
        bad(first)
    }

    /// Skips to behind `end`, but not over the end of the line's statement.
    fn skip_header(&mut self, end: Keyword) {
        loop {
            let token = self.cur();
            if token.keyword == Some(end) {
                self.advance();
                return;
            }
            let stops = token.kind == TokenKind::End
                || is_end(token.keyword)
                || is_part(token.keyword)
                || matches!(
                    token.keyword,
                    Some(
                        Keyword::If
                            | Keyword::Case
                            | Keyword::For
                            | Keyword::While
                            | Keyword::Repeat
                            | Keyword::Exit
                            | Keyword::Continue
                            | Keyword::Return
                    )
                )
                || (token.starts_line && self.starts_simple_statement());
            if stops {
                return;
            }
            self.advance();
            if token.kind == TokenKind::Symbol(Sym::Semicolon) {
                return;
            }
        }
    }

    fn if_statement(&mut self) -> Parse<Stmt> {
        let mut branches = Vec::new();
        loop {
            let condition = self.header(Keyword::Then);
            branches.push((condition, self.statements()));
            if !self.take_keyword(Keyword::Elsif) {
                break;
            }
        }
        let mut otherwise = None;
        if self.take_keyword(Keyword::Else) {
            let next = self.cur();
            if next.keyword == Some(Keyword::If) && !next.starts_line {
                if let Some(open) = self.open.last_mut() {
                    open.else_if = true;
                }
            }
            otherwise = Some(self.statements());
            while matches!(self.cur().keyword, Some(Keyword::Else | Keyword::Elsif))
                && !self.outer_accepts()
            {
                self.fail("nothing but END_IF can follow the ELSE part");
                if self.advance().keyword == Some(Keyword::Elsif) {
                    self.header(Keyword::Then);
                }
                self.statements();
            }
        }
        Ok(Stmt::If {
            branches,
            otherwise,
        })
    }

    /// Whether this word fits a statement around the innermost one.
    fn outer_accepts(&self) -> bool {
        let (Some(keyword), [outer @ .., _]) = (self.cur().keyword, self.open.as_slice()) else {
            return false;
        };
        outer.iter().any(|open| open.accepts(keyword))
    }

    fn case_statement(&mut self) -> Parse<Stmt> {
        let selector = self.header(Keyword::Of);
        let mut branches = Vec::new();
        loop {
            if !self.is_label() {
                let token = self.cur();
                if token.kind == TokenKind::End
                    || is_end(token.keyword)
                    || is_part(token.keyword)
                    || self.gave_up
                {
                    break;
                }
                // Statements in front of the first label, or a label without its colon.
                if token.kind == TokenKind::Number {
                    let labels = self.labels();
                    if labels.is_ok() {
                        self.missing("':' behind the label");
                    }
                } else {
                    self.fail(format!(
                        "expected a label such as 1: or END_CASE, got {}",
                        self.describe(token)
                    ));
                }
                let from = self.pos;
                self.statements();
                if self.pos == from && !is_end(self.cur().keyword) {
                    self.advance();
                }
                continue;
            }
            let labels = match self.labels() {
                Ok(labels) => labels,
                Err(Failed) => {
                    while !self.is_symbol(Sym::Colon) && self.cur().kind != TokenKind::End {
                        self.advance();
                    }
                    Vec::new()
                }
            };
            if !self.take_symbol(Sym::Colon) {
                self.missing("':' behind the label");
            }
            let body = self.statements();
            branches.push(CaseBranch { labels, body });
        }
        let otherwise = if self.take_keyword(Keyword::Else) {
            Some(self.statements())
        } else {
            None
        };
        Ok(Stmt::Case {
            selector,
            branches,
            otherwise,
        })
    }

    fn labels(&mut self) -> Parse<Vec<Label>> {
        let mut labels = Vec::new();
        loop {
            let low = self.expression()?;
            let high = if self.take_symbol(Sym::Range) {
                Some(self.expression()?)
            } else {
                None
            };
            labels.push(Label { low, high });
            if !self.take_symbol(Sym::Comma) {
                return Ok(labels);
            }
        }
    }

    /// Whether a label of an open CASE starts here: values and a colon. No statement looks like
    /// that.
    fn is_label(&self) -> bool {
        if !self.open.iter().any(|open| open.keyword == Keyword::Case) {
            return false;
        }
        let mut after_value = false;
        for (i, token) in self.tokens[self.pos..].iter().enumerate() {
            let is_value = match token.kind {
                TokenKind::Symbol(sym) => match sym {
                    Sym::Colon => return i > 0,
                    Sym::Comma | Sym::Range | Sym::Point | Sym::Hash => false,
                    Sym::Plus | Sym::Minus | Sym::Times | Sym::Divide => false,
                    // Behind a value this is a call.
                    Sym::Open if !after_value => false,
                    Sym::Close => {
                        after_value = false;
                        true
                    }
                    _ => return false,
                },
                TokenKind::Number | TokenKind::Text | TokenKind::Time | TokenKind::Bad => true,
                TokenKind::Word => match token.keyword {
                    Some(Keyword::True | Keyword::False) => true,
                    _ if self.is_name(*token) => true,
                    _ => return false,
                },
                _ => return false,
            };
            if is_value && after_value {
                return false;
            }
            after_value = is_value;
        }
        false
    }

    fn for_statement(&mut self) -> Parse<Stmt> {
        let first = self.cur().span;
        let header = self.for_header();
        let (variable, from, to, by) = match header {
            Ok(header) => header,
            Err(Failed) => {
                self.skip_header(Keyword::Do);
                (bad(first), bad(first), bad(first), None)
            }
        };
        Ok(Stmt::For {
            variable,
            from,
            to,
            by,
            body: self.statements(),
        })
    }

    fn for_header(&mut self) -> Parse<ForHeader> {
        let token = self.cur();
        if !self.is_name(token) {
            return Err(self.missing("the variable of the FOR"));
        }
        let variable = Expr::Variable(self.variable()?);
        let variable = Node {
            value: variable,
            span: token.span.to(self.last().span),
        };
        self.expect(Sym::Assign)?;
        let from = self.expression()?;
        if !self.take_keyword(Keyword::To) {
            return Err(self.missing("TO"));
        }
        let to = self.expression()?;
        let by = if self.take_keyword(Keyword::By) {
            Some(self.expression()?)
        } else {
            None
        };
        if !self.take_keyword(Keyword::Do) {
            let next_line = self.cur().starts_line;
            let failed = self.missing("DO");
            if !next_line {
                return Err(failed);
            }
        }
        Ok((variable, from, to, by))
    }

    fn while_statement(&mut self) -> Parse<Stmt> {
        Ok(Stmt::While {
            condition: self.header(Keyword::Do),
            body: self.statements(),
        })
    }

    fn repeat_statement(&mut self) -> Parse<Stmt> {
        let body = self.statements();
        let first = self.cur().span;
        let mut until = bad(first);
        if self.take_keyword(Keyword::Until) {
            match self.expression() {
                Ok(condition) => {
                    until = condition;
                    self.take_symbol(Sym::Semicolon);
                }
                Err(Failed) => {
                    while !is_end(self.cur().keyword)
                        && !is_part(self.cur().keyword)
                        && self.cur().kind != TokenKind::End
                        && !self.is_symbol(Sym::Semicolon)
                    {
                        self.advance();
                    }
                    self.take_symbol(Sym::Semicolon);
                }
            }
        } else if self.is_keyword(Keyword::EndRepeat) {
            self.missing("UNTIL and a condition");
        }
        Ok(Stmt::Repeat { body, until })
    }
}

fn bad(span: Span) -> Node<Expr> {
    Node {
        value: Expr::Bad,
        span,
    }
}

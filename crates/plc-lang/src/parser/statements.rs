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
        while self.gave_up.is_none() {
            let token = self.cur();
            if token.kind == TokenKind::End
                || is_part(token.keyword)
                || is_end_of_pou(token.keyword)
                || self.ends_member(token)
            {
                break;
            }
            if matches!(self.member_body, Some(MemberBody::Accessor(_)))
                && self.open.is_empty()
                && self.accessor_kind_at(0).is_some()
                && !is_stmt_continuation(self.at(1))
                && !is_bad_assign_start(self.at(1), self.at(2))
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
            if matches!(token.keyword, Some(Keyword::Method | Keyword::Property)) {
                let is_method = token.keyword == Some(Keyword::Method);
                let kind_word = if is_method { "METHOD" } else { "PROPERTY" };
                if self.member_body.is_none() && self.current_pou == Some(PouKind::FunctionBlock) {
                    self.report(
                        codes::SYNTAX,
                        token.span,
                        format!(
                            "{kind_word} must stand before the first statement of the \
                             FUNCTION_BLOCK"
                        ),
                    );
                    if is_method {
                        let m = self.method(false);
                        self.late_methods.push(m);
                    } else {
                        let p = self.property(false);
                        self.late_properties.push(p);
                    }
                    continue;
                }
                let message = match self.current_pou {
                    Some(pou) if self.member_body.is_none() => format!(
                        "a {} has no {}",
                        pou.text(),
                        if is_method { "methods" } else { "properties" }
                    ),
                    _ => format!("{kind_word} cannot stand inside a method or property"),
                };
                self.advance();
                let reported = self.report(codes::NOT_SUPPORTED, token.span, message);
                if self.skip_to_end_of(kind_word) {
                    self.take_symbol(Sym::Semicolon);
                } else {
                    self.skip_statement();
                }
                statements.push(Node {
                    value: Stmt::Bad(reported),
                    span: token.span.to(self.last().span),
                });
                continue;
            }
            // A section that isn't supported, such as VAR_INST of TwinCAT, with all that is in it.
            if let Some(Keyword::Unsupported(feature)) = token.keyword {
                let word = self.slice(token.span).to_ascii_uppercase();
                // `VAR_INST := 5;` is a wrong name.
                let next = self.tokens.get(self.pos + 1).copied();
                let is_name = next.is_some_and(is_stmt_continuation);
                if word.starts_with("VAR_") && !is_name {
                    self.advance();
                    let reported = self.unsupported(feature, token.span);
                    if word == "VAR_INST" {
                        self.help("a method keeps nothing between two calls: use VAR of its block");
                    }
                    self.skip_to_end_of("VAR");
                    statements.push(Node {
                        value: Stmt::Bad(reported),
                        span: token.span.to(self.last().span),
                    });
                    continue;
                }
            }
            if let Some(keyword) = token.keyword.filter(|k| section_kind(*k).is_some()) {
                // Behind such a section it is at the right place.
                let is_first = statements.iter().all(|s| matches!(s.value, Stmt::Bad(_)));
                if statements.is_empty() || !is_first {
                    let message =
                        format!("{} must stand above the first statement", keyword.text());
                    self.report(codes::SYNTAX, token.span, message);
                }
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
                Err(reported) => {
                    // Always go on, also when nothing was read.
                    if self.pos == from {
                        self.advance();
                    }
                    if self.gave_up.is_none() {
                        self.skip_statement();
                    }
                    Stmt::Bad(reported)
                }
            };
            statements.push(Node {
                value,
                span: token.span.to(self.last().span),
            });
        }
        statements
    }

    /// Whether `token` closes or exits the enclosing `METHOD`, `GET`, or `SET`.
    fn ends_member(&self, token: Seen) -> bool {
        match self.member_body {
            None => false,
            Some(MemberBody::Method) => matches!(
                token.keyword,
                Some(
                    Keyword::EndMethod
                        | Keyword::EndInterface
                        | Keyword::Method
                        | Keyword::Property
                )
            ),
            Some(MemberBody::Accessor(_)) => matches!(
                token.keyword,
                Some(
                    Keyword::EndGet
                        | Keyword::EndSet
                        | Keyword::EndProperty
                        | Keyword::EndInterface
                        | Keyword::Method
                        | Keyword::Property
                )
            ),
        }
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
            Keyword::EndInterface => "INTERFACE",
            Keyword::EndMethod => "METHOD",
            Keyword::EndProperty => "PROPERTY",
            Keyword::EndGet => "GET",
            Keyword::EndSet => "SET",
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
                        | Keyword::Method
                        | Keyword::Property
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

    /// `x :=`, `x ?=` or `t(IN :=`: what a new line rarely starts with inside a statement.
    fn starts_simple_statement(&self) -> bool {
        let next = |ahead: usize, sym| self.at(ahead).kind == TokenKind::Symbol(sym);
        let starts = self.is_name(self.cur())
            || matches!(self.cur().keyword, Some(Keyword::This | Keyword::Super));
        starts
            && (next(1, Sym::Assign)
                || next(1, Sym::Cast)
                || (next(1, Sym::Open)
                    && self.at(2).kind == TokenKind::Word
                    && next(3, Sym::Assign)))
    }

    fn statement(&mut self) -> Outcome<Stmt> {
        let token = self.cur();
        let simple = |p: &mut Self, statement| {
            p.advance();
            p.end_of_line("';'")?;
            Ok(statement)
        };
        if self.is_name(token)
            || token.kind == TokenKind::Address
            || matches!(token.keyword, Some(Keyword::This | Keyword::Super))
        {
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
                let reported = self.unsupported(feature, token.span);
                let word = self.slice(token.span).to_string();
                if !word.eq_ignore_ascii_case("GOTO") && self.skip_to_end_of(&word) {
                    self.take_symbol(Sym::Semicolon);
                    return Ok(Stmt::Bad(reported));
                }
                Err(reported)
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

    fn assignment_or_call(&mut self) -> Outcome<Stmt> {
        let first = self.cur();
        let (target, name) = if first.kind == TokenKind::Address {
            let target = self.primary()?;
            let name = self.slice(first.span).to_string();
            (target, name)
        } else {
            let variable = self.variable()?;
            if self.is_symbol(Sym::Open) {
                let call = self.call(variable)?;
                if self.is_symbol(Sym::Assign) || self.is_symbol(Sym::Cast) {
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
        let is_cast = match token.kind {
            TokenKind::Symbol(Sym::Assign) => {
                self.advance();
                false
            }
            TokenKind::Symbol(Sym::Cast) => {
                self.advance();
                true
            }
            TokenKind::Symbol(Sym::Equal) if self.known().is_none() => {
                self.fail(format!("write {name} := ... to assign; = compares"));
                self.advance();
                false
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
                let what = if name.contains(['.', '[', '%', '^']) {
                    "':='".to_string()
                } else {
                    format!("':=' to assign or '(' to call '{name}'")
                };
                let is_end = self.is_symbol(Sym::Semicolon);
                let missing = self.missing(&what);
                if is_end && !name.contains(['[', '%']) {
                    self.help(format!("to call a method, write {name}();"));
                }
                return Err(missing);
            }
        };
        let value = self.expression()?;
        if (self.is_symbol(Sym::Assign) || self.is_symbol(Sym::Cast)) && !self.cur().starts_line {
            return Err(self.fail("one assignment in each statement; write a := 5; b := 5;"));
        }
        self.end_of_line("';' or an operator")?;
        Ok(if is_cast {
            Stmt::Cast { target, value }
        } else {
            Stmt::Assign { target, value }
        })
    }

    // Statements with a body

    fn indent(&self, token: Seen) -> Option<u32> {
        // Only then, because a line can be as long as the file.
        token.starts_line.then(|| {
            let before = &self.text[..token.span.start as usize];
            let start = before.rfind(['\r', '\n']).map_or(0, |i| i + 1);
            // Tabs and spaces count the same; people don't mix them in one file.
            token.span.start - start as u32
        })
    }

    /// Reads a statement that ends with `end`. Starts at its keyword.
    fn block(&mut self, end: Keyword, inner: fn(&mut Self) -> Outcome<Stmt>) -> Outcome<Stmt> {
        let token = self.cur();
        let is_too_deep = self.nesting >= MAX_NESTING;
        let statement = self.nested(token.span, |p| {
            p.open.push(Open {
                keyword: token.keyword.unwrap_or(end),
                end,
                span: token.span,
                indent: p.indent(token),
                suspect: None,
                else_if: false,
                not_closed: None,
            });
            let depth = p.open.len();
            p.advance();
            let statement = inner(p);
            p.open.truncate(depth);
            if let Some(open) = p.open.pop() {
                p.close(open);
            }
            statement
        });
        if let (true, Err(reported)) = (is_too_deep, &statement) {
            self.gave_up = Some(*reported);
        }
        statement
    }

    fn close(&mut self, open: Open) {
        if self.gave_up.is_some() || open.not_closed.is_some() {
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
        self.not_closed(&open);
    }

    /// Reports that this statement has no end.
    fn not_closed(&mut self, open: &Open) -> Reported {
        if let Some(reported) = self.gave_up.or(self.known()).or(self.lost_end) {
            return reported;
        }
        let word = open.keyword.text();
        let message = format!("this {word} has no {}", open.end.text());
        let place = open.suspect.unwrap_or(open.span);
        let reported = self.report(codes::NOT_CLOSED, place, message);
        if open.else_if && open.suspect.is_none() {
            self.help("write ELSIF for ELSE IF, or give the second IF its own END_IF");
        }
        reported
    }

    /// An expression up to `end`, such as `THEN`. After an error, `end` is still found.
    fn header(&mut self, end: Keyword) -> Node<Expr> {
        let first = self.cur().span;
        let reported = match self.expression() {
            Err(reported) => reported,
            Ok(condition) => {
                if self.take_keyword(end) {
                    return condition;
                }
                if self.is_symbol(Sym::Assign) {
                    self.fail("write = to compare; := assigns")
                } else {
                    let next_line = self.cur().starts_line;
                    let reported = self.missing(end.text());
                    if next_line {
                        return condition;
                    }
                    reported
                }
            }
        };
        self.skip_header(end);
        bad(first, reported)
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
                            | Keyword::Method
                            | Keyword::Property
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

    fn if_statement(&mut self) -> Outcome<Stmt> {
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

    fn case_statement(&mut self) -> Outcome<Stmt> {
        let selector = self.header(Keyword::Of);
        let mut branches = Vec::new();
        loop {
            let token = self.cur();
            if !self.is_label() {
                if token.kind == TokenKind::End
                    || is_end(token.keyword)
                    || is_part(token.keyword)
                    || self.gave_up.is_some()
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
                Err(reported) => {
                    while !self.is_symbol(Sym::Colon) && self.cur().kind != TokenKind::End {
                        self.advance();
                    }
                    vec![Label {
                        low: bad(token.span, reported),
                        high: None,
                    }]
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

    fn labels(&mut self) -> Outcome<Vec<Label>> {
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

    /// Whether a label of an open CASE starts here: an expression and a colon. No statement looks
    /// like that.
    fn is_label(&self) -> bool {
        if !self.open.iter().any(|open| open.keyword == Keyword::Case) {
            return false;
        }
        let mut after_value = false;
        // Brackets of a call that are open here.
        let mut depth = 0usize;
        for (i, token) in self.tokens[self.pos..].iter().enumerate() {
            if depth > 0 {
                match token.kind {
                    TokenKind::Symbol(Sym::Open) => depth += 1,
                    TokenKind::Symbol(Sym::Close) => depth -= 1,
                    TokenKind::Symbol(Sym::Semicolon) | TokenKind::End => return false,
                    // Without this, every line would look at all lines behind it.
                    _ if token.starts_line => return false,
                    _ => {}
                }
                continue;
            }
            let is_value = match token.kind {
                TokenKind::Symbol(sym) => match sym {
                    Sym::Colon => return i > 0,
                    Sym::Comma | Sym::Range | Sym::Point | Sym::Hash => false,
                    Sym::Plus | Sym::Minus | Sym::Times | Sym::Divide | Sym::Power => false,
                    // A label is a constant expression, so it can compare too.
                    Sym::And | Sym::Equal | Sym::NotEqual => false,
                    Sym::Less | Sym::LessEqual | Sym::Greater | Sym::GreaterEqual => false,
                    // Behind a value this is a call. That can't be a label, but `F(1):` is meant
                    // as one.
                    Sym::Open if after_value => {
                        depth = 1;
                        continue;
                    }
                    Sym::Open => false,
                    Sym::Close => {
                        after_value = false;
                        true
                    }
                    _ => return false,
                },
                TokenKind::Number | TokenKind::Text | TokenKind::Time | TokenKind::Bad(_) => true,
                TokenKind::Word => match token.keyword {
                    Some(Keyword::True | Keyword::False) => true,
                    Some(
                        Keyword::And | Keyword::Or | Keyword::Xor | Keyword::Mod | Keyword::Not,
                    ) => false,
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

    fn for_statement(&mut self) -> Outcome<Stmt> {
        let first = self.cur().span;
        let header = self.for_header();
        let (variable, from, to, by) = match header {
            Ok(header) => header,
            Err(reported) => {
                self.skip_header(Keyword::Do);
                let bad = || bad(first, reported);
                (bad(), bad(), bad(), None)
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

    fn for_header(&mut self) -> Outcome<ForHeader> {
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

    fn while_statement(&mut self) -> Outcome<Stmt> {
        Ok(Stmt::While {
            condition: self.header(Keyword::Do),
            body: self.statements(),
        })
    }

    fn repeat_statement(&mut self) -> Outcome<Stmt> {
        let body = self.statements();
        let first = self.cur().span;
        let until = if self.take_keyword(Keyword::Until) {
            match self.expression() {
                Ok(condition) => {
                    self.take_symbol(Sym::Semicolon);
                    condition
                }
                Err(reported) => {
                    while !is_end(self.cur().keyword)
                        && !is_part(self.cur().keyword)
                        && self.cur().kind != TokenKind::End
                        && !self.is_symbol(Sym::Semicolon)
                    {
                        self.advance();
                    }
                    self.take_symbol(Sym::Semicolon);
                    bad(first, reported)
                }
            }
        } else if self.is_keyword(Keyword::EndRepeat) {
            bad(first, self.missing("UNTIL and a condition"))
        } else {
            // There is no end either, so this is all that will be said about it.
            let reported = match self.open.pop() {
                Some(mut open) => {
                    let reported = self.not_closed(&open);
                    open.not_closed = Some(reported);
                    self.open.push(open);
                    reported
                }
                None => self.bug(first),
            };
            bad(first, reported)
        };
        Ok(Stmt::Repeat { body, until })
    }
}

fn bad(span: Span, reported: Reported) -> Node<Expr> {
    Node {
        value: Expr::Bad(reported),
        span,
    }
}

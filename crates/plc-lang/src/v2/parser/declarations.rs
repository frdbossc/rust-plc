//! Sections, types and start values.

use plc_vm::v2::memory::MAX_NAME;

use super::*;

/// Address, type and start value of a declaration.
type DeclarationParts = (
    Option<Node<Option<Address>>>,
    Node<TypeExpr>,
    Option<Node<Start>>,
);

impl Parser<'_> {
    /// A name that is declared here.
    pub(super) fn declared_name(&mut self) -> Parse<Name> {
        let token = self.cur();
        if token.kind != TokenKind::Word {
            return Err(self.missing("a name"));
        }
        self.advance();
        let name = self.name_of(token);
        if let Some(keyword) = token.keyword {
            let text = self.slice(token.span);
            let message = format!("'{text}' is a word of the language and can't be a name");
            self.report(codes::RESERVED_NAME, token.span, message);
            if keyword.is_only_a_type() {
                self.as_names.insert(NoCase(text));
            }
        }
        if name.text.len() > MAX_NAME {
            let message = format!(
                "this name has {} characters; {MAX_NAME} is the limit",
                name.text.len()
            );
            self.report(codes::NAME_TOO_LONG, token.span, message);
        }
        Ok(name)
    }

    /// Starts at the keyword of a section.
    pub(super) fn section(&mut self) -> Section {
        let keyword = self.advance();
        let kind = keyword
            .keyword
            .and_then(section_kind)
            .unwrap_or(SectionKind::Var);
        let mut section = Section {
            kind,
            constant: None,
            retain: None,
            declarations: Vec::new(),
            keyword: keyword.span,
            span: keyword.span,
        };
        // `CONSTANT : INT;` is a declaration with a wrong name.
        while !self.starts_declaration() {
            let token = self.cur();
            match token.keyword {
                Some(Keyword::Constant) => section.constant = Some(token.span),
                Some(Keyword::Retain) => section.retain = Some(token.span),
                Some(Keyword::Unsupported(feature)) => {
                    self.unsupported(feature, token.span);
                }
                _ => break,
            }
            self.advance();
        }
        loop {
            if !self.starts_declaration() && self.take_keyword(Keyword::EndVar) {
                break;
            }
            if self.leaves_section() {
                if !self.is_known() {
                    let message = format!("this {} has no END_VAR", kind.text());
                    self.report(codes::NOT_CLOSED, keyword.span, message);
                }
                break;
            }
            section.declarations.extend(self.declaration());
        }
        section.span = keyword.span.to(self.last().span);
        self.take_symbol(Sym::Semicolon);
        section
    }

    /// Whether this is a word with `:`, `,` or `AT` behind it.
    fn starts_declaration(&self) -> bool {
        self.cur().kind == TokenKind::Word
            && (matches!(self.at(1).kind, TokenKind::Symbol(Sym::Colon | Sym::Comma))
                || self.at(1).keyword == Some(Keyword::At))
    }

    /// Whether the section must have ended before this token.
    fn leaves_section(&mut self) -> bool {
        let token = self.cur();
        if token.kind == TokenKind::End {
            return true;
        }
        if self.starts_declaration() {
            return false;
        }
        if let Some(keyword) = token.keyword {
            return !keyword.is_only_a_type();
        }
        // `x := 1;` is a statement, unless the section still goes on behind it.
        let looks_like_statement = token.kind == TokenKind::Word
            && matches!(
                self.at(1).kind,
                TokenKind::Symbol(Sym::Assign | Sym::Open | Sym::OpenIndex | Sym::Point)
            );
        looks_like_statement && !self.end_var_follows()
    }

    /// Whether `END_VAR` comes before another section or the end of the part.
    fn end_var_follows(&mut self) -> bool {
        let (from, to) = self.has_end_var;
        if (from..to).contains(&self.pos) {
            return true;
        }
        let stops = |t: &Seen| {
            t.kind == TokenKind::End
                || is_part(t.keyword)
                || is_end_of_pou(t.keyword)
                || t.keyword == Some(Keyword::EndVar)
                || t.keyword.and_then(section_kind).is_some()
        };
        let Some(offset) = self.tokens[self.pos..].iter().position(stops) else {
            return false;
        };
        let end = self.pos + offset;
        let found = self.tokens[end].keyword == Some(Keyword::EndVar);
        if found {
            self.has_end_var = (self.pos, end);
        }
        found
    }

    /// `None` when not even the names could be read.
    fn declaration(&mut self) -> Option<Declaration> {
        let start = self.cur().span;
        let mut names = Vec::new();
        let at_end = self.declaration_parts(&mut names);
        let (at, ty, value) = match at_end {
            Ok(parts) => parts,
            Err(Failed) => {
                self.skip_declaration();
                let bad = Node {
                    value: TypeExpr::Bad,
                    span: start,
                };
                (None, bad, None)
            }
        };
        if names.is_empty() {
            return None;
        }
        Some(Declaration {
            names,
            at,
            ty,
            start: value,
            span: start.to(self.last().span),
        })
    }

    fn declaration_parts(&mut self, names: &mut Vec<Name>) -> Parse<DeclarationParts> {
        loop {
            names.push(self.declared_name()?);
            if !self.take_symbol(Sym::Comma) {
                break;
            }
        }
        let mut at = None;
        if self.take_keyword(Keyword::At) {
            let token = self.cur();
            let address = match token.kind {
                TokenKind::Address => literal::address(self.slice(token.span)).ok(),
                TokenKind::Bad => None,
                _ => return Err(self.missing("an address such as %IX0.0")),
            };
            self.advance();
            at = Some(Node {
                value: address,
                span: token.span,
            });
        }
        if !self.take_symbol(Sym::Colon) {
            return Err(self.missing("':' and a type"));
        }
        let ty = self.good_type()?;
        let start = self.optional_start()?;
        self.end_of_line("';'")?;
        Ok((at, ty, start))
    }

    /// Skips to behind the next `;`, or to a word that can't be in a declaration.
    fn skip_declaration(&mut self) {
        loop {
            let token = self.cur();
            let stops = match token.keyword {
                Some(Keyword::Of | Keyword::At | Keyword::To | Keyword::Array) => false,
                Some(Keyword::Struct | Keyword::True | Keyword::False) => false,
                Some(keyword) => !keyword.is_only_a_type(),
                None => token.kind == TokenKind::End,
            };
            // Another declaration on the next line.
            if stops || (token.starts_line && self.starts_declaration()) {
                return;
            }
            self.advance();
            if token.kind == TokenKind::Symbol(Sym::Semicolon) {
                return;
            }
        }
    }

    fn optional_start(&mut self) -> Parse<Option<Node<Start>>> {
        if self.is_symbol(Sym::Equal) && !self.is_known() {
            self.fail("write := in front of a start value");
            self.advance();
        } else if !self.take_symbol(Sym::Assign) {
            return Ok(None);
        }
        self.start().map(Some)
    }

    /// The value behind `:=`.
    fn start(&mut self) -> Parse<Node<Start>> {
        let first = self.cur().span;
        let value = if self.is_symbol(Sym::OpenIndex) {
            self.nested(first, Self::start_list)?
        } else if self.is_symbol(Sym::Open)
            && self.at(1).kind == TokenKind::Word
            && self.at(2).kind == TokenKind::Symbol(Sym::Assign)
        {
            self.nested(first, Self::start_members)?
        } else {
            Start::Value(self.expression()?.value)
        };
        Ok(Node {
            value,
            span: first.to(self.last().span),
        })
    }

    fn start_list(&mut self) -> Parse<Start> {
        self.advance();
        let mut items = Vec::new();
        loop {
            // `3(0)`: with a number or the name of a constant.
            let token = self.cur();
            let is_count = token.kind == TokenKind::Number || self.is_name(token);
            let repeats = is_count && self.at(1).kind == TokenKind::Symbol(Sym::Open);
            let count = if repeats {
                let value = if token.kind == TokenKind::Number {
                    self.primary()?.value
                } else {
                    self.advance();
                    Expr::Variable(Variable {
                        name: self.name_of(token),
                        steps: Vec::new(),
                    })
                };
                self.expect(Sym::Open)?;
                Some(Node {
                    value,
                    span: token.span,
                })
            } else {
                None
            };
            let value = self.start()?;
            if repeats {
                if self.is_symbol(Sym::Comma) {
                    return Err(self.fail("n(v) repeats one value; write [1, 2, 1, 2] for more"));
                }
                self.expect(Sym::Close)?;
            }
            items.push(StartItem { count, value });
            if !self.take_symbol(Sym::Comma) {
                break;
            }
        }
        self.expect(Sym::CloseIndex)?;
        Ok(Start::List(items))
    }

    fn start_members(&mut self) -> Parse<Start> {
        self.advance();
        let mut members = Vec::new();
        loop {
            let token = self.cur();
            if token.kind != TokenKind::Word {
                return Err(self.missing("the name of a member"));
            }
            self.advance();
            self.expect(Sym::Assign)?;
            members.push((self.name_of(token), self.start()?));
            if !self.take_symbol(Sym::Comma) {
                break;
            }
        }
        self.expect(Sym::Close)?;
        Ok(Start::Members(members))
    }

    // Types

    /// `Bad` after an error. What belongs to the type is then skipped.
    pub(super) fn type_expr(&mut self) -> Node<TypeExpr> {
        let first = self.cur().span;
        let value = self.type_expr_value().unwrap_or(TypeExpr::Bad);
        Node {
            value,
            span: first.to(self.last().span),
        }
    }

    fn good_type(&mut self) -> Parse<Node<TypeExpr>> {
        let ty = self.type_expr();
        if ty.value == TypeExpr::Bad {
            return Err(Failed);
        }
        Ok(ty)
    }

    fn type_expr_value(&mut self) -> Parse<TypeExpr> {
        let token = self.cur();
        if self.is_symbol(Sym::Open) {
            let message = "an enumeration needs a name: declare it in TYPE ... END_TYPE";
            self.report(codes::NOT_SUPPORTED, token.span, message);
            self.skip_brackets();
            return Err(Failed);
        }
        if token.kind != TokenKind::Word {
            let failed = self.missing("a type");
            if token.kind == TokenKind::Bad {
                self.advance();
            }
            return Err(failed);
        }
        if token.keyword.is_none() {
            self.advance();
            return Ok(TypeExpr::Name(self.name_of(token)));
        }
        match token.keyword {
            Some(Keyword::Array) => self.nested(token.span, Self::array_type),
            Some(Keyword::String) => self.string_type(),
            Some(Keyword::Struct) => {
                let message = "a structure needs a name: declare it in TYPE ... END_TYPE";
                self.report(codes::NOT_SUPPORTED, token.span, message);
                self.skip_to_end_of("STRUCT");
                Err(Failed)
            }
            Some(Keyword::Unsupported(feature)) => {
                self.unsupported(feature, token.span);
                // `POINTER TO INT`
                while !matches!(
                    self.cur().kind,
                    TokenKind::End | TokenKind::Symbol(Sym::Semicolon | Sym::Assign)
                ) && !is_end(self.cur().keyword)
                    && !(self.cur().starts_line && self.starts_declaration())
                {
                    self.advance();
                }
                Err(Failed)
            }
            _ => match literal::elementary(self.slice(token.span)) {
                Some(ty) => {
                    self.advance();
                    if self.is_symbol(Sym::Open) {
                        let message = "a range of values, or an enumeration with its own base \
                                       type, is not supported; use the type alone";
                        self.report(codes::NOT_SUPPORTED, self.cur().span, message);
                        self.skip_brackets();
                    }
                    Ok(TypeExpr::Elementary(ty))
                }
                None => Err(self.missing("a type")),
            },
        }
    }

    fn string_type(&mut self) -> Parse<TypeExpr> {
        self.advance();
        let round = self.is_symbol(Sym::Open);
        if round {
            self.fail("the length of a STRING stands in square brackets: STRING[80]");
        }
        if !round && !self.is_symbol(Sym::OpenIndex) {
            return Ok(TypeExpr::Text(None));
        }
        self.advance();
        let length = self.expression()?;
        self.expect(if round { Sym::Close } else { Sym::CloseIndex })?;
        Ok(TypeExpr::Text(Some(Box::new(length))))
    }

    fn array_type(&mut self) -> Parse<TypeExpr> {
        self.advance();
        self.expect(Sym::OpenIndex)?;
        let mut bounds = Vec::new();
        loop {
            if self.is_symbol(Sym::Times) {
                let span = self.advance().span;
                let message = "ARRAY[*] is not supported; write the bounds, as in ARRAY[1..10]";
                self.report(codes::NOT_SUPPORTED, span, message);
                return Err(Failed);
            }
            let low = self.expression()?;
            if !self.take_symbol(Sym::Range) {
                return Err(self.missing("'..' and the highest index, as in ARRAY[1..10]"));
            }
            bounds.push((low, self.expression()?));
            if !self.take_symbol(Sym::Comma) {
                break;
            }
        }
        self.expect(Sym::CloseIndex)?;
        if !self.take_keyword(Keyword::Of) {
            return Err(self.missing("OF and the type of the elements"));
        }
        let element = self.good_type()?;
        Ok(TypeExpr::Array {
            bounds,
            element: Box::new(element),
        })
    }

    /// Starts at `TYPE`.
    pub(super) fn types(&mut self) -> Vec<TypeDecl> {
        let keyword = self.advance().span;
        let mut types = Vec::new();
        loop {
            if !self.starts_declaration() && self.take_keyword(Keyword::EndType) {
                self.take_symbol(Sym::Semicolon);
                return types;
            }
            let leaves = !self.starts_declaration()
                && (self.cur().keyword.is_some_and(|k| !k.is_only_a_type())
                    || self.cur().kind == TokenKind::End);
            if leaves {
                if !self.is_known() {
                    self.report(codes::NOT_CLOSED, keyword, "this TYPE has no END_TYPE");
                }
                return types;
            }
            let start = self.cur().span;
            let Ok(name) = self.declared_name() else {
                self.advance();
                self.skip_declaration();
                continue;
            };
            let body = match self.type_body() {
                Ok(body) => body,
                Err(Failed) => {
                    self.skip_declaration();
                    TypeBody::Bad
                }
            };
            types.push(TypeDecl {
                name,
                body,
                span: start.to(self.last().span),
            });
        }
    }

    /// Everything behind the name, with the `;`.
    fn type_body(&mut self) -> Parse<TypeBody> {
        if let Some(Keyword::Unsupported(feature)) = self.cur().keyword {
            // `Name EXTENDS Base : STRUCT`
            self.unsupported(feature, self.cur().span);
            while !self.is_symbol(Sym::Colon)
                && !self.cur().starts_line
                && self.cur().kind != TokenKind::End
            {
                self.advance();
            }
        }
        self.expect(Sym::Colon)?;
        let token = self.cur();
        if self.slice(token.span).eq_ignore_ascii_case("UNION") {
            self.unsupported("UNION", token.span);
            self.skip_to_end_of("UNION");
            self.take_symbol(Sym::Semicolon);
            return Ok(TypeBody::Bad);
        }
        if self.is_symbol(Sym::Open) {
            return self.enumeration();
        }
        if self.is_keyword(Keyword::Struct) {
            return self.structure();
        }
        let ty = self.good_type()?;
        let start = self.optional_start()?;
        self.end_of_line("';'")?;
        Ok(TypeBody::Alias { ty, start })
    }

    fn enumeration(&mut self) -> Parse<TypeBody> {
        self.advance();
        let mut values = Vec::new();
        loop {
            let name = self.declared_name()?;
            let number = if self.take_symbol(Sym::Assign) {
                Some(self.expression()?)
            } else {
                None
            };
            values.push(EnumValue { name, number });
            if !self.take_symbol(Sym::Comma) {
                break;
            }
        }
        self.expect(Sym::Close)?;
        let token = self.cur();
        if token.kind == TokenKind::Word && !token.starts_line && !is_end(token.keyword) {
            let message = "an enumeration is always an INT here; remove the type behind the list";
            self.report(codes::NOT_SUPPORTED, token.span, message);
            self.advance();
        }
        let start = if self.take_symbol(Sym::Assign) {
            let token = self.cur();
            if !self.is_name(token) {
                return Err(self.missing("a name from the list"));
            }
            self.advance();
            if self.is_symbol(Sym::Hash) || self.is_symbol(Sym::Point) {
                return Err(self.fail("here the value stands alone, without the type"));
            }
            Some(self.name_of(token))
        } else {
            None
        };
        self.end_of_line("';'")?;
        Ok(TypeBody::Enumeration { values, start })
    }

    fn structure(&mut self) -> Parse<TypeBody> {
        let keyword = self.advance().span;
        let mut members = Vec::new();
        loop {
            if !self.starts_declaration() && self.take_keyword(Keyword::EndStruct) {
                self.take_symbol(Sym::Semicolon);
                return Ok(TypeBody::Structure { members });
            }
            let token = self.cur();
            let leaves = !self.starts_declaration()
                && (token.kind == TokenKind::End
                    || token.keyword.is_some_and(|k| !k.is_only_a_type()));
            if leaves {
                if !self.is_known() {
                    let message = "this STRUCT has no END_STRUCT";
                    self.report(codes::NOT_CLOSED, keyword, message);
                }
                return Ok(TypeBody::Structure { members });
            }
            members.extend(self.declaration());
        }
    }
}

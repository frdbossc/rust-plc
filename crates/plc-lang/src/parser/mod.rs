//! Tokens to syntax tree.
//!
//! One function for each rule of the grammar. After an error, a function reports it and gives
//! the proof of that. The nearest list of statements or declarations then puts a `Bad` node in the tree
//! and goes on behind the next `;` or at the next keyword. So a mistake gives one error, and the
//! rest of the file is still read.
//!
//! Nothing here calls itself deeper than the nesting of the source, which is limited (R-12.1.1).

mod declarations;
mod expressions;
mod statements;

use std::collections::{HashMap, HashSet};

use super::ast::*;
use super::codes;
use super::lexer::{tokenize, Sym, Token, TokenKind};
use super::literal;
use super::names::{Keyword, NoCase};
use super::reported::{Outcome, Reported, Reports};
use super::source::{FileId, Problem, Span};
use super::MAX_NESTING;

/// One file, read without looking at any other file.
#[derive(Clone, Debug)]
pub struct Parsed {
    pub file: FileId,
    /// All of the text, with blanks and comments.
    pub tokens: Vec<Token>,
    pub parts: Vec<Part>,
    pub problems: Vec<Problem>,
}

/// Reads one file. It depends on nothing else, so the result can be kept as long as the text
/// is the same.
pub fn parse(file: FileId, text: &str) -> Parsed {
    let lexed = tokenize(file, text);
    let mut parser = Parser::new(file, text, &lexed.tokens);
    parser.problems = lexed.problems;
    parser.wrong_names = lexed.wrong_names;
    parser.open_comment = lexed.open_comment;
    parser.lost_end = lexed.lost_end;
    let parts = parser.parts();
    let problems = parser.problems.into_vec();
    Parsed {
        file,
        tokens: lexed.tokens,
        parts,
        problems,
    }
}

/// A token that isn't blank.
#[derive(Copy, Clone)]
struct Seen {
    kind: TokenKind,
    span: Span,
    keyword: Option<Keyword>,
    /// The first one on its line.
    starts_line: bool,
    /// Something that doesn't belong here stands in front of it. That has its own error.
    after_unknown: Option<Reported>,
}

/// A statement that is not closed yet.
struct Open {
    keyword: Keyword,
    end: Keyword,
    span: Span,
    /// Blanks in front of it on its line.
    indent: Option<u32>,
    /// A statement inside that took its end from the wrong place, going by the indentation.
    suspect: Option<Span>,
    /// Has `ELSE IF`, which needs an `END_IF` of its own.
    else_if: bool,
    /// The error that it has no end, when it is there before the end is looked for.
    not_closed: Option<Reported>,
}

/// Which member body the parser is currently reading, if any.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum MemberBody {
    Method,
    Accessor(AccessorKind),
}

struct Parser<'a> {
    file: FileId,
    text: &'a str,
    tokens: Vec<Seen>,
    pos: usize,
    problems: Reports,
    wrong_names: HashMap<u32, Reported>,
    open_comment: Option<Reported>,
    lost_end: Option<Reported>,
    /// Levels inside each other at this place.
    nesting: usize,
    open: Vec<Open>,
    /// This POU or member is nested too deep to go on.
    gave_up: Option<Reported>,
    /// Kind of the enclosing POU, when reading one.
    current_pou: Option<PouKind>,
    /// The enclosing METHOD, GET or SET, when reading one.
    member_body: Option<MemberBody>,
    /// Sections that stand between the statements. That is an error, but their names count.
    late_sections: Vec<Section>,
    /// Methods and properties that stand behind the first statement of a FUNCTION_BLOCK.
    late_methods: Vec<Method>,
    late_properties: Vec<Property>,
    /// Words of the language that this file declares as names. That is an error, but their uses
    /// are none.
    as_names: HashSet<NoCase<'a>>,
    /// End words that don't occur in the rest of the file.
    missing_ends: HashSet<String>,
    /// From the first to the second token, `END_VAR` follows before anything else that ends a
    /// section.
    has_end_var: (usize, usize),
}

impl<'a> Parser<'a> {
    fn new(file: FileId, text: &'a str, all: &[Token]) -> Self {
        let mut tokens = Vec::with_capacity(all.len() / 2 + 1);
        let mut starts_line = true;
        let mut after_unknown = None;
        for token in all {
            starts_line |= token.kind == TokenKind::LineEnd;
            if let TokenKind::Unknown(reported) = token.kind {
                after_unknown = Some(reported);
            }
            if token.kind.is_blank() {
                continue;
            }
            let span = token.span();
            let keyword = match token.kind {
                TokenKind::Word => Keyword::find(&text[span.range()]),
                _ => None,
            };
            tokens.push(Seen {
                kind: token.kind,
                span,
                keyword,
                starts_line,
                after_unknown,
            });
            (starts_line, after_unknown) = (false, None);
        }
        Self {
            file,
            text,
            tokens,
            pos: 0,
            problems: Reports::default(),
            wrong_names: HashMap::new(),
            open_comment: None,
            lost_end: None,
            nesting: 0,
            open: Vec::new(),
            gave_up: None,
            current_pou: None,
            member_body: None,
            late_sections: Vec::new(),
            late_methods: Vec::new(),
            late_properties: Vec::new(),
            as_names: HashSet::new(),
            missing_ends: HashSet::new(),
            has_end_var: (0, 0),
        }
    }

    // Looking at tokens. The last one is `End` and is never taken.

    fn at(&self, ahead: usize) -> Seen {
        self.tokens[(self.pos + ahead).min(self.tokens.len() - 1)]
    }

    fn cur(&self) -> Seen {
        self.tokens[self.pos]
    }

    /// The token before this one. At the start of the file: the first one.
    fn last(&self) -> Seen {
        self.tokens[self.pos.saturating_sub(1)]
    }

    fn advance(&mut self) -> Seen {
        let token = self.cur();
        if token.kind != TokenKind::End {
            self.pos += 1;
        }
        token
    }

    fn slice(&self, span: Span) -> &'a str {
        &self.text[span.range()]
    }

    fn is_symbol(&self, sym: Sym) -> bool {
        self.cur().kind == TokenKind::Symbol(sym)
    }

    fn take_symbol(&mut self, sym: Sym) -> bool {
        let found = self.is_symbol(sym);
        if found {
            self.pos += 1;
        }
        found
    }

    fn is_keyword(&self, keyword: Keyword) -> bool {
        self.cur().keyword == Some(keyword)
    }

    fn take_keyword(&mut self, keyword: Keyword) -> bool {
        let found = self.is_keyword(keyword);
        if found {
            self.pos += 1;
        }
        found
    }

    /// Whether this token can be the name of something that is used here.
    fn is_name(&self, token: Seen) -> bool {
        token.kind == TokenKind::Word
            && (token.keyword.is_none() || self.as_names.contains(&NoCase(self.slice(token.span))))
    }

    /// Contextual modifier (`PUBLIC`, `PRIVATE`, `ABSTRACT`, ...) at `ahead` tokens from `pos`.
    fn modifier_at(&self, ahead: usize) -> Option<Modifier> {
        let token = self.at(ahead);
        if token.kind != TokenKind::Word || token.keyword.is_some() {
            return None;
        }
        Modifier::from_word(self.slice(token.span))
    }

    /// Contextual `GET` or `SET` word at `ahead` tokens from `pos`.
    fn accessor_kind_at(&self, ahead: usize) -> Option<AccessorKind> {
        let token = self.at(ahead);
        if token.kind != TokenKind::Word || token.keyword.is_some() {
            return None;
        }
        let word = self.slice(token.span);
        if word.eq_ignore_ascii_case("GET") {
            Some(AccessorKind::Get)
        } else if word.eq_ignore_ascii_case("SET") {
            Some(AccessorKind::Set)
        } else {
            None
        }
    }

    /// Contextual modifiers before a declared name (in FUNCTION_BLOCK, METHOD, PROPERTY).
    /// A modifier word is only taken as a modifier when another word follows it that does not
    /// start a statement (R-17.1.10).
    fn modifiers_before_name(&mut self) -> Vec<Node<Modifier>> {
        let mut modifiers = Vec::new();
        while let Some(modifier) = self.modifier_at(0) {
            let next = self.at(1);
            if next.kind != TokenKind::Word {
                break;
            }
            if next.keyword.is_some() {
                // A same-line reserved word followed by `:` (e.g. `PROPERTY PUBLIC INT : INT`)
                // is a mistaken declaration name rather than a statement or section keyword.
                let reserved_as_name =
                    !next.starts_line && self.at(2).kind == TokenKind::Symbol(Sym::Colon);
                if !reserved_as_name {
                    break;
                }
            }
            let bad_assign = is_bad_assign_start(self.at(2), self.at(3))
                && self.at(2).kind != TokenKind::Symbol(Sym::Colon);
            if is_stmt_continuation(self.at(2)) || bad_assign {
                break;
            }
            let span = self.advance().span;
            modifiers.push(Node {
                value: modifier,
                span,
            });
        }
        modifiers
    }

    /// Contextual modifiers directly after `GET` or `SET` (R-17.2.4, R-17.1.10).
    /// A modifier word is only taken as a modifier when the next token does not continue it
    /// as a variable/call statement (`Private := 1;`, `Public();`, or a broken `Private;` on a
    /// new line).
    fn modifiers_after_accessor(&mut self) -> Vec<Node<Modifier>> {
        let mut modifiers = Vec::new();
        while let Some(modifier) = self.modifier_at(0) {
            let next = self.at(1);
            if is_stmt_continuation(next)
                || is_bad_assign_start(next, self.at(2))
                || (self.cur().starts_line && next.kind == TokenKind::Symbol(Sym::Semicolon))
            {
                break;
            }
            let span = self.advance().span;
            modifiers.push(Node {
                value: modifier,
                span,
            });
        }
        modifiers
    }

    /// The text of a word without the signs of SCL.
    fn name_of(&self, token: Seen) -> Name {
        let text = self.slice(token.span);
        Name {
            text: text.trim_start_matches('#').trim_matches('"').into(),
            span: token.span,
            wrong: self.wrong_names.get(&token.span.start).copied(),
        }
    }

    /// How a message calls this token.
    fn describe(&self, token: Seen) -> String {
        match token.kind {
            TokenKind::End => "the end of the file".to_string(),
            _ => format!("'{}'", self.slice(token.span)),
        }
    }

    // Reporting

    fn report(&mut self, code: &'static str, span: Span, message: impl Into<String>) -> Reported {
        self.problems.error(Problem {
            code,
            file: self.file,
            span,
            message: message.into(),
            help: None,
        })
    }

    fn help(&mut self, help: impl Into<String>) {
        self.problems.help(help);
    }

    /// The lexer and this parser don't agree. That is a mistake in the compiler, and the user
    /// must know that something of the program is missing.
    fn bug(&mut self, span: Span) -> Reported {
        let message = "a bug in the compiler: this can't be read";
        self.report(codes::INTERNAL, span, message)
    }

    /// The error that what is wrong at this token has already.
    fn known(&self) -> Option<Reported> {
        let token = self.cur();
        let its_own = match token.kind {
            TokenKind::Bad(reported) => Some(reported),
            TokenKind::End => token.after_unknown.or(self.open_comment),
            _ => token.after_unknown,
        };
        // Nobody knows where a wrong literal should have ended.
        its_own.or(match self.last().kind {
            TokenKind::Bad(reported) => Some(reported),
            _ => None,
        })
    }

    /// Reports that something has no end word, unless that is in a string without an end.
    fn no_end(&mut self, span: Span, message: impl Into<String>) -> Reported {
        match self.known().or(self.lost_end) {
            Some(reported) => reported,
            None => self.report(codes::NOT_CLOSED, span, message),
        }
    }

    /// Reports something at this token, unless it has an error already.
    fn fail(&mut self, message: impl Into<String>) -> Reported {
        match self.known() {
            Some(reported) => reported,
            None => self.report(codes::SYNTAX, self.cur().span, message),
        }
    }

    /// Reports that `what` is missing here. When this token is on another line, the place is the
    /// end of the token before it.
    fn missing(&mut self, what: &str) -> Reported {
        if let Some(reported) = self.known() {
            return reported;
        }
        let token = self.cur();
        if self.pos > 0 && (token.starts_line || token.kind == TokenKind::End) {
            let last = self.last();
            let message = format!("expected {what} after {}", self.describe(last));
            self.report(codes::SYNTAX, last.span.after(), message)
        } else {
            let message = format!("expected {what}, got {}", self.describe(token));
            self.report(codes::SYNTAX, token.span, message)
        }
    }

    fn expect(&mut self, sym: Sym) -> Outcome<()> {
        if self.take_symbol(sym) {
            return Ok(());
        }
        Err(self.missing(&format!("'{}'", sym.text())))
    }

    fn unsupported(&mut self, feature: &str, span: Span) -> Reported {
        let word = self.slice(span).to_string();
        let message = format!("'{word}': this version doesn't support {feature}");
        self.report(codes::NOT_SUPPORTED, span, message)
    }

    /// Runs `inner` one level deeper.
    fn nested<T>(&mut self, span: Span, inner: impl FnOnce(&mut Self) -> Outcome<T>) -> Outcome<T> {
        if self.nesting >= MAX_NESTING {
            let message = format!("more than {MAX_NESTING} levels inside each other");
            return Err(self.report(codes::NESTED_TOO_DEEP, span, message));
        }
        self.nesting += 1;
        let result = inner(self);
        self.nesting -= 1;
        result
    }

    // Going on after an error

    /// Skips the round, square or no brackets that start here, with all that is in them.
    fn skip_brackets(&mut self) {
        let mut depth = 0usize;
        loop {
            match self.cur().kind {
                TokenKind::End | TokenKind::Symbol(Sym::Semicolon) => return,
                TokenKind::Symbol(Sym::Open | Sym::OpenIndex) => depth += 1,
                TokenKind::Symbol(Sym::Close | Sym::CloseIndex) => {
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }
            if depth == 0 {
                self.advance();
                return;
            }
            self.advance();
        }
    }

    /// Skips up to and including the end word that belongs to `word`, such as `END_METHOD`.
    /// False when there is none.
    fn skip_to_end_of(&mut self, word: &str) -> bool {
        let end = format!("END_{}", word.to_ascii_uppercase());
        if self.missing_ends.contains(&end) {
            return false;
        }
        let rest = &self.tokens[self.pos..];
        let is_end = |t: &Seen| {
            t.kind == TokenKind::Word && self.text[t.span.range()].eq_ignore_ascii_case(&end)
        };
        match rest.iter().position(is_end) {
            Some(offset) => {
                self.pos += offset + 1;
                true
            }
            None => {
                self.missing_ends.insert(end);
                false
            }
        }
    }

    /// `;` behind a declaration or statement. When it is missing at the end of a line, the next
    /// line is read as if it was there.
    fn end_of_line(&mut self, what: &str) -> Outcome<()> {
        if self.take_symbol(Sym::Semicolon) {
            return Ok(());
        }
        let token = self.cur();
        let next_line = token.starts_line || token.kind == TokenKind::End || is_end(token.keyword);
        let failed = self.missing(what);
        if next_line {
            Ok(())
        } else {
            Err(failed)
        }
    }

    // Parts of the file

    fn parts(&mut self) -> Vec<Part> {
        let mut parts = Vec::new();
        // One error for a row of statements outside a POU.
        let mut lost = false;
        loop {
            let token = self.cur();
            if token.kind == TokenKind::End {
                return parts;
            }
            let was_lost = std::mem::replace(&mut lost, false);
            match token.keyword {
                Some(Keyword::Program) => parts.push(self.pou(PouKind::Program)),
                Some(Keyword::FunctionBlock) => parts.push(self.pou(PouKind::FunctionBlock)),
                Some(Keyword::Function) => parts.push(self.pou(PouKind::Function)),
                Some(Keyword::Interface) => parts.push(self.interface()),
                Some(Keyword::Type) => parts.push(Part::Types(self.types())),
                Some(keyword) if section_kind(keyword).is_some() => {
                    parts.push(Part::Section(self.section()));
                }
                Some(Keyword::Method | Keyword::Property) => {
                    self.advance();
                    let word = self.slice(token.span).to_string();
                    if !was_lost {
                        let kind = word.to_ascii_uppercase();
                        self.report(
                            codes::NOT_SUPPORTED,
                            token.span,
                            format!("{kind} can only stand in a FUNCTION_BLOCK or INTERFACE"),
                        );
                    }
                    let skipped = self.skip_to_end_of(&word);
                    if skipped {
                        self.take_symbol(Sym::Semicolon);
                    }
                    lost = !skipped;
                }
                Some(Keyword::Unsupported(feature)) => {
                    self.advance();
                    let word = self.slice(token.span).to_string();
                    if !was_lost {
                        self.unsupported(feature, token.span);
                    }
                    lost = !self.skip_to_end_of(&word);
                }
                _ => {
                    self.outside(token, was_lost);
                    lost = true;
                }
            }
        }
    }

    /// Something at the start of a part that starts no part.
    fn outside(&mut self, token: Seen, was_lost: bool) {
        self.advance();
        if was_lost || token.after_unknown.is_some() || matches!(token.kind, TokenKind::Bad(_)) {
            return;
        }
        let end_of = [
            (Keyword::EndProgram, "PROGRAM"),
            (Keyword::EndFunction, "FUNCTION"),
            (Keyword::EndFunctionBlock, "FUNCTION_BLOCK"),
            (Keyword::EndInterface, "INTERFACE"),
            (Keyword::EndMethod, "METHOD"),
            (Keyword::EndProperty, "PROPERTY"),
            (Keyword::EndGet, "GET"),
            (Keyword::EndSet, "SET"),
            (Keyword::EndType, "TYPE"),
            (Keyword::EndVar, "VAR"),
        ];
        let start = end_of.iter().find(|(end, _)| token.keyword == Some(*end));
        if token.kind == TokenKind::Symbol(Sym::Semicolon) {
            self.report(codes::SYNTAX, token.span, "no ';' behind the end of a part");
            return;
        }
        let text = self.describe(token);
        if let Some((_, start)) = start {
            let message = format!("this {text} has no {start} in front of it");
            self.report(codes::SYNTAX, token.span, message);
            return;
        }
        let message = format!("{text} stands outside a PROGRAM, FUNCTION_BLOCK or FUNCTION");
        self.report(codes::SYNTAX, token.span, message);
        self.help("put the statements between PROGRAM Main and END_PROGRAM");
    }

    fn pou(&mut self, kind: PouKind) -> Part {
        let start = self.advance().span;
        let end = match kind {
            PouKind::Program => Keyword::EndProgram,
            PouKind::FunctionBlock => Keyword::EndFunctionBlock,
            PouKind::Function => Keyword::EndFunction,
            PouKind::Interface => Keyword::EndInterface,
        };
        let modifiers = if kind == PouKind::FunctionBlock {
            self.modifiers_before_name()
        } else {
            Vec::new()
        };
        let name = self.name_of_part(kind.text());
        let mut result = None;
        if kind == PouKind::Function && self.take_symbol(Sym::Colon) {
            result = Some(self.type_expr());
        } else if self.is_symbol(Sym::Colon) {
            self.fail(format!("a {} has no result type", kind.text()));
            self.advance();
            self.type_expr();
        }
        let (extends, implements) = self.pou_inheritance(kind);
        if self.is_symbol(Sym::Semicolon) && !self.cur().starts_line {
            self.fail("no ';' behind the first line of a POU");
            self.advance();
        }

        let mut sections = Vec::new();
        while self.cur().keyword.and_then(section_kind).is_some() {
            sections.push(self.section());
        }
        let mut methods = Vec::new();
        let mut properties = Vec::new();
        if kind == PouKind::FunctionBlock {
            while matches!(
                self.cur().keyword,
                Some(Keyword::Method | Keyword::Property)
            ) {
                if self.is_keyword(Keyword::Method) {
                    methods.push(self.method(false));
                } else {
                    properties.push(self.property(false));
                }
            }
        }

        self.gave_up = None;
        self.open.clear();
        self.late_sections.clear();
        self.late_methods.clear();
        self.late_properties.clear();
        self.current_pou = Some(kind);
        self.member_body = None;
        let body = self.statements();
        self.current_pou = None;
        sections.append(&mut self.late_sections);
        methods.append(&mut self.late_methods);
        properties.append(&mut self.late_properties);

        if self.gave_up.is_some() {
            while !is_part(self.cur().keyword)
                && !is_end_of_pou(self.cur().keyword)
                && self.cur().kind != TokenKind::End
            {
                self.advance();
            }
        }
        if !self.take_keyword(end) {
            if is_end_of_pou(self.cur().keyword) {
                let text = self.describe(self.cur());
                self.fail(format!("expected {}, got {text}", end.text()));
                self.advance();
            } else {
                let message = format!("this {} has no {}", kind.text(), end.text());
                self.no_end(start.to(name.span), message);
            }
        }
        let span = start.to(self.last().span);
        // One may stand behind the end of every part.
        self.take_symbol(Sym::Semicolon);
        Part::Pou(Pou {
            kind,
            modifiers,
            name,
            result,
            extends,
            implements,
            sections,
            methods,
            properties,
            body,
            span,
        })
    }

    /// `EXTENDS Base` and `IMPLEMENTS I1, I2` on a POU header.
    fn pou_inheritance(&mut self, kind: PouKind) -> (Option<Name>, Vec<Name>) {
        let mut extends = None;
        let mut implements = Vec::new();
        while matches!(
            self.cur().keyword,
            Some(Keyword::Extends | Keyword::Implements)
        ) {
            let kw_tok = self.advance();
            let is_extends = kw_tok.keyword == Some(Keyword::Extends);
            if kind != PouKind::FunctionBlock {
                self.report(
                    codes::SYNTAX,
                    kw_tok.span,
                    format!(
                        "a {} cannot have {}",
                        kind.text(),
                        if is_extends { "EXTENDS" } else { "IMPLEMENTS" }
                    ),
                );
                let _ = self.name_list("a name");
                continue;
            }
            if is_extends {
                if extends.is_some() {
                    self.report(codes::SYNTAX, kw_tok.span, "EXTENDS can only appear once");
                } else if !implements.is_empty() {
                    self.report(
                        codes::SYNTAX,
                        kw_tok.span,
                        "EXTENDS must stand before IMPLEMENTS",
                    );
                }
                let names = self.name_list("a FUNCTION_BLOCK name");
                if names.len() > 1 {
                    self.report(
                        codes::SYNTAX,
                        names[1].span,
                        "a FUNCTION_BLOCK can extend only one block",
                    );
                }
                if extends.is_none() {
                    extends = names.into_iter().next();
                }
            } else {
                if !implements.is_empty() {
                    self.report(
                        codes::SYNTAX,
                        kw_tok.span,
                        "IMPLEMENTS can only appear once",
                    );
                }
                implements.extend(self.name_list("an interface name"));
            }
        }
        (extends, implements)
    }

    /// Comma-separated list of declared/referenced names in a header (`EXTENDS`, `IMPLEMENTS`).
    fn name_list(&mut self, what: &str) -> Vec<Name> {
        let mut names = Vec::new();
        loop {
            let token = self.cur();
            if token.kind == TokenKind::Word && token.keyword.is_none() {
                self.advance();
                names.push(self.name_of(token));
            } else if token.kind == TokenKind::Word && !token.starts_line {
                // Reserved word used as a type/interface name: report clearly.
                if let Ok(name) = self.declared_name() {
                    names.push(name);
                }
            } else {
                self.missing(what);
                break;
            }
            if !self.take_symbol(Sym::Comma) {
                break;
            }
        }
        names
    }

    /// `INTERFACE Name [EXTENDS A, B] ... END_INTERFACE`.
    fn interface(&mut self) -> Part {
        let start = self.advance().span;
        let name = self.name_of_part("INTERFACE");
        let mut extends = Vec::new();
        while matches!(
            self.cur().keyword,
            Some(Keyword::Extends | Keyword::Implements)
        ) {
            let kw_tok = self.advance();
            if kw_tok.keyword == Some(Keyword::Implements) {
                self.report(
                    codes::SYNTAX,
                    kw_tok.span,
                    "an INTERFACE uses EXTENDS, not IMPLEMENTS",
                );
                let _ = self.name_list("an interface name");
            } else {
                if !extends.is_empty() {
                    self.report(codes::SYNTAX, kw_tok.span, "EXTENDS can only appear once");
                }
                extends.extend(self.name_list("an interface name"));
            }
        }
        if self.is_symbol(Sym::Semicolon) && !self.cur().starts_line {
            self.fail("no ';' behind the first line of an INTERFACE");
            self.advance();
        }

        let mut methods = Vec::new();
        let mut properties = Vec::new();
        loop {
            if self.take_keyword(Keyword::EndInterface) {
                break;
            }
            let token = self.cur();
            if token.kind == TokenKind::End
                || is_part(token.keyword)
                || is_end_of_pou(token.keyword)
            {
                self.no_end(start.to(name.span), "this INTERFACE has no END_INTERFACE");
                break;
            }
            match token.keyword {
                Some(Keyword::Method) => methods.push(self.method(true)),
                Some(Keyword::Property) => properties.push(self.property(true)),
                Some(kw) if section_kind(kw).is_some() => {
                    self.report(codes::SYNTAX, token.span, "an INTERFACE has no variables");
                    let _ = self.section();
                }
                _ => {
                    self.fail(format!(
                        "expected METHOD, PROPERTY or END_INTERFACE, got {}",
                        self.describe(token)
                    ));
                    self.advance();
                    while self.cur().kind != TokenKind::End
                        && !is_part(self.cur().keyword)
                        && !is_end_of_pou(self.cur().keyword)
                        && !matches!(
                            self.cur().keyword,
                            Some(Keyword::EndInterface | Keyword::Method | Keyword::Property)
                        )
                    {
                        self.advance();
                    }
                }
            }
        }
        let span = start.to(self.last().span);
        self.take_symbol(Sym::Semicolon);
        Part::Interface(Interface {
            name,
            extends,
            methods,
            properties,
            span,
        })
    }

    /// `METHOD [modifiers...] Name [: Type] [sections...] [body...] END_METHOD`.
    pub(super) fn method(&mut self, in_interface: bool) -> Method {
        let start = self.advance().span;
        let modifiers = self.modifiers_before_name();
        let name = self.name_of_part("METHOD");
        let result = if self.take_symbol(Sym::Colon) {
            Some(self.type_expr())
        } else {
            None
        };
        if self.is_symbol(Sym::Semicolon) && !self.cur().starts_line {
            self.fail("no ';' behind the first line of a METHOD");
            self.advance();
        }
        let mut sections = Vec::new();
        while self.cur().keyword.and_then(section_kind).is_some() {
            sections.push(self.section());
        }

        let prev_open = std::mem::take(&mut self.open);
        let prev_late = std::mem::take(&mut self.late_sections);
        let prev_gave_up = self.gave_up.take();
        let prev_member = self.member_body.replace(MemberBody::Method);

        let body = self.statements();
        sections.append(&mut self.late_sections);

        if in_interface {
            if let Some(first) = body.first() {
                if !matches!(first.value, Stmt::Bad(_)) {
                    self.report(
                        codes::SYNTAX,
                        first.span,
                        "a method in an INTERFACE has no statements",
                    );
                }
            }
        }

        if self.gave_up.is_some() {
            while !is_part(self.cur().keyword)
                && !is_end_of_pou(self.cur().keyword)
                && !matches!(
                    self.cur().keyword,
                    Some(
                        Keyword::EndMethod
                            | Keyword::EndInterface
                            | Keyword::Method
                            | Keyword::Property
                    )
                )
                && self.cur().kind != TokenKind::End
            {
                self.advance();
            }
        }

        self.open = prev_open;
        self.late_sections = prev_late;
        self.gave_up = prev_gave_up;
        self.member_body = prev_member;

        if !self.take_keyword(Keyword::EndMethod) {
            self.no_end(start.to(name.span), "this METHOD has no END_METHOD");
        }
        let span = start.to(self.last().span);
        self.take_symbol(Sym::Semicolon);
        Method {
            modifiers,
            name,
            result,
            sections,
            body,
            span,
        }
    }

    /// `PROPERTY [modifiers...] Name : Type [GET ... END_GET | SET ... END_SET]... END_PROPERTY`.
    pub(super) fn property(&mut self, in_interface: bool) -> Property {
        let start = self.advance().span;
        let modifiers = self.modifiers_before_name();
        let name = self.name_of_part("PROPERTY");
        let mut had_error = false;
        let ty = if self.take_symbol(Sym::Colon) {
            let ty = self.type_expr();
            if matches!(ty.value, TypeExpr::Bad(_)) {
                had_error = true;
            }
            ty
        } else {
            had_error = true;
            let reported = self.missing("':' and the type of the property");
            Node {
                value: TypeExpr::Bad(reported),
                span: name.span.after(),
            }
        };
        if self.is_symbol(Sym::Semicolon) && !self.cur().starts_line {
            self.fail("no ';' behind the first line of a PROPERTY");
            self.advance();
        }

        let mut accessors = Vec::new();
        loop {
            if self.take_keyword(Keyword::EndProperty) {
                break;
            }
            let token = self.cur();
            if token.kind == TokenKind::End
                || is_part(token.keyword)
                || is_end_of_pou(token.keyword)
                || matches!(
                    token.keyword,
                    Some(Keyword::EndInterface | Keyword::Method | Keyword::Property)
                )
            {
                had_error = true;
                self.no_end(start.to(name.span), "this PROPERTY has no END_PROPERTY");
                break;
            }
            if let Some(kind) = self.accessor_kind_at(0) {
                accessors.push(self.accessor(kind, in_interface));
            } else {
                had_error = true;
                self.fail(format!(
                    "expected GET, SET or END_PROPERTY, got {}",
                    self.describe(token)
                ));
                self.advance();
                while self.cur().kind != TokenKind::End
                    && self.accessor_kind_at(0).is_none()
                    && !is_part(self.cur().keyword)
                    && !is_end_of_pou(self.cur().keyword)
                    && !matches!(
                        self.cur().keyword,
                        Some(
                            Keyword::EndProperty
                                | Keyword::EndInterface
                                | Keyword::Method
                                | Keyword::Property
                        )
                    )
                {
                    self.advance();
                }
            }
        }
        if accessors.is_empty() && !had_error {
            self.report(
                codes::SYNTAX,
                start.to(name.span),
                "a PROPERTY must have GET, SET, or both",
            );
        }
        let span = start.to(self.last().span);
        self.take_symbol(Sym::Semicolon);
        Property {
            modifiers,
            name,
            ty,
            accessors,
            span,
        }
    }

    fn accessor(&mut self, kind: AccessorKind, in_interface: bool) -> Accessor {
        let keyword = self.advance().span;
        let (end_kw, other_end) = match kind {
            AccessorKind::Get => (Keyword::EndGet, Keyword::EndSet),
            AccessorKind::Set => (Keyword::EndSet, Keyword::EndGet),
        };
        let modifiers = self.modifiers_after_accessor();
        if self.is_symbol(Sym::Semicolon) && !self.cur().starts_line {
            self.fail(format!("no ';' behind {}", kind.text()));
            self.advance();
        }

        let mut sections = Vec::new();
        while self.cur().keyword.and_then(section_kind).is_some() {
            sections.push(self.section());
        }

        let prev_open = std::mem::take(&mut self.open);
        let prev_late = std::mem::take(&mut self.late_sections);
        let prev_gave_up = self.gave_up.take();
        let prev_member = self.member_body.replace(MemberBody::Accessor(kind));

        let body = self.statements();
        sections.append(&mut self.late_sections);

        if in_interface {
            if let Some(first) = body.first() {
                if !matches!(first.value, Stmt::Bad(_)) {
                    self.report(
                        codes::SYNTAX,
                        first.span,
                        "a property in an INTERFACE has no statements",
                    );
                }
            }
        }

        if self.gave_up.is_some() {
            while !is_part(self.cur().keyword)
                && !is_end_of_pou(self.cur().keyword)
                && !matches!(
                    self.cur().keyword,
                    Some(
                        Keyword::EndGet
                            | Keyword::EndSet
                            | Keyword::EndProperty
                            | Keyword::EndInterface
                            | Keyword::Method
                            | Keyword::Property
                    )
                )
                && self.cur().kind != TokenKind::End
            {
                self.advance();
            }
        }

        self.open = prev_open;
        self.late_sections = prev_late;
        self.gave_up = prev_gave_up;
        self.member_body = prev_member;

        if !self.take_keyword(end_kw) {
            if self.cur().keyword == Some(other_end) {
                let text = self.describe(self.cur());
                self.fail(format!("expected {}, got {text}", end_kw.text()));
                self.advance();
            } else {
                let message = format!("this {} has no {}", kind.text(), end_kw.text());
                self.no_end(keyword, message);
            }
        }
        let span = keyword.to(self.last().span);
        self.take_symbol(Sym::Semicolon);
        Accessor {
            kind,
            modifiers,
            sections,
            body,
            keyword,
            span,
        }
    }

    /// The name behind `PROGRAM` and so on. Empty when it is missing.
    fn name_of_part(&mut self, what: &str) -> Name {
        let token = self.cur();
        let on_this_line = !token.starts_line && token.kind == TokenKind::Word;
        let name = if on_this_line || self.is_name(token) {
            self.declared_name()
        } else {
            Err(self.missing(&format!("the name of the {what}")))
        };
        name.unwrap_or_else(|reported| Name {
            text: "".into(),
            span: self.last().span.after(),
            wrong: Some(reported),
        })
    }
}

fn section_kind(keyword: Keyword) -> Option<SectionKind> {
    Some(match keyword {
        Keyword::Var => SectionKind::Var,
        Keyword::VarInput => SectionKind::Input,
        Keyword::VarOutput => SectionKind::Output,
        Keyword::VarInOut => SectionKind::InOut,
        Keyword::VarTemp => SectionKind::Temp,
        Keyword::VarGlobal => SectionKind::Global,
        Keyword::VarExternal => SectionKind::External,
        _ => return None,
    })
}

/// Whether `token` continues an identifier as a variable/call statement (`x :=`, `x ?=`,
/// `x(`, `x.y`, `x[i]`, `x^`).
fn is_stmt_continuation(token: Seen) -> bool {
    matches!(
        token.kind,
        TokenKind::Symbol(
            Sym::Assign | Sym::Cast | Sym::Open | Sym::Point | Sym::OpenIndex | Sym::Deref
        )
    )
}

/// Whether `first` and `second` look like a mistaken assignment (`x =`, `x +=`, `x :`).
fn is_bad_assign_start(first: Seen, second: Seen) -> bool {
    match first.kind {
        TokenKind::Symbol(Sym::Equal | Sym::Colon) => true,
        TokenKind::Symbol(Sym::Plus | Sym::Minus | Sym::Times | Sym::Divide) => {
            second.kind == TokenKind::Symbol(Sym::Equal) && second.span.start == first.span.end
        }
        _ => false,
    }
}

/// Whether a part of the file starts here. Sections don't count: they stand in a POU too.
fn is_part(keyword: Option<Keyword>) -> bool {
    matches!(
        keyword,
        Some(
            Keyword::Program
                | Keyword::Function
                | Keyword::FunctionBlock
                | Keyword::Interface
                | Keyword::Type
        )
    )
}

fn is_end_of_pou(keyword: Option<Keyword>) -> bool {
    matches!(
        keyword,
        Some(Keyword::EndProgram | Keyword::EndFunction | Keyword::EndFunctionBlock)
    )
}

/// Whether the word closes something.
fn is_end(keyword: Option<Keyword>) -> bool {
    is_end_of_pou(keyword)
        || matches!(
            keyword,
            Some(
                Keyword::EndInterface
                    | Keyword::EndMethod
                    | Keyword::EndProperty
                    | Keyword::EndGet
                    | Keyword::EndSet
                    | Keyword::EndVar
                    | Keyword::EndType
                    | Keyword::EndStruct
                    | Keyword::EndIf
                    | Keyword::EndCase
                    | Keyword::EndFor
                    | Keyword::EndWhile
                    | Keyword::EndRepeat
                    | Keyword::Else
                    | Keyword::Elsif
                    | Keyword::Until
            )
        )
}

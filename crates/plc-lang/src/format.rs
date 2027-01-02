//! Deterministic IEC 61131-3 Structured Text formatter.
//!
//! Produces a single canonical layout (4-space indentation, LF line endings, uppercase keywords,
//! normalized spacing around operators and delimiters) while preserving every comment and keeping
//! semantics identical. Refuses to format files that contain lexical or syntax errors.

use super::ast::*;
use super::diag::{severity, Diagnostic, Severity};
use super::lexer::{Sym, Token, TokenKind};
use super::names::Keyword;
use super::parser::parse;
use super::source::{FileId, LineIndex, Span};
use super::{SourceFile, Sources};

const INDENT: &str = "    ";
const MAX_LINE_WIDTH: usize = 100;
/// Two are enough for nearly every text.
const MAX_ROUNDS: usize = 10;

/// Formats one Structured Text source file into the canonical layout.
///
/// Returns `Err(diagnostics)` if the file has any lexical or syntax errors, so broken source is
/// never overwritten.
pub fn format(path: &str, text: &str) -> Result<String, Vec<Diagnostic>> {
    format_again(path, text, MAX_ROUNDS)
}

fn format_again(path: &str, text: &str, rounds: usize) -> Result<String, Vec<Diagnostic>> {
    let files = [SourceFile {
        path: path.to_string(),
        text: text.as_bytes().to_vec(),
    }];
    let sources = Sources::new(&files);
    let parsed = parse(FileId(0), text);
    if parsed
        .problems
        .iter()
        .any(|p| severity(p.code) == Severity::Error)
    {
        return Err(sources.diagnostics(parsed.problems));
    }

    let mut formatter = Formatter::new(text, &parsed.tokens);
    formatter.format_file(&parsed.parts);
    let once = formatter.finish();
    // A comment in an unusual place can move, and then another rule places it. Twice must give
    // the same as once, so go on until nothing moves.
    match rounds {
        0 => Ok(once),
        _ if once == text => Ok(once),
        _ => format_again(path, &once, rounds - 1),
    }
}

#[derive(Clone, Debug)]
struct Comment {
    start: u32,
    start_line: usize,
    orig_col: usize,
    trailing: bool,
    blank_before: bool,
    text: String,
}

struct Formatter<'a> {
    text: &'a str,
    tokens: &'a [Token],
    lines: LineIndex,
    comments: Vec<Comment>,
    next_comment: usize,
    out: String,
}

impl<'a> Formatter<'a> {
    fn new(text: &'a str, tokens: &'a [Token]) -> Self {
        let lines = LineIndex::new(text.as_bytes());
        let comments = collect_comments(text, tokens, &lines);
        Self {
            text,
            tokens,
            lines,
            comments,
            next_comment: 0,
            out: String::with_capacity(text.len() + 64),
        }
    }

    fn finish(mut self) -> String {
        self.flush_leading_comments(u32::MAX, 0, true);
        while self.out.ends_with('\n') {
            self.out.pop();
        }
        if !self.out.is_empty() {
            self.out.push('\n');
        }
        self.out
    }

    fn line_of(&self, byte_pos: u32) -> usize {
        self.lines.line(byte_pos) as usize
    }

    fn has_blank_between(&self, prev_end: u32, next_start: u32) -> bool {
        if prev_end >= next_start {
            return false;
        }
        let start = prev_end as usize;
        let end = (next_start as usize).min(self.text.len());
        let between = &self.text[start..end];
        let mut newlines = 0usize;
        let mut bytes = between.bytes().peekable();
        while let Some(b) = bytes.next() {
            match b {
                b'\r' => {
                    if bytes.peek() == Some(&b'\n') {
                        bytes.next();
                    }
                    newlines += 1;
                    if newlines >= 2 {
                        return true;
                    }
                }
                b'\n' => {
                    newlines += 1;
                    if newlines >= 2 {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn push_indent(&mut self, level: usize) {
        for _ in 0..level {
            self.out.push_str(INDENT);
        }
    }

    fn ensure_blank_line(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            if !self.out.ends_with('\n') {
                self.out.push('\n');
            }
            self.out.push('\n');
        }
    }

    /// Finds the span of the first keyword `kw` at or after `from_pos`, before `limit_pos`.
    fn find_keyword(&self, kw: Keyword, from_pos: u32, limit_pos: u32) -> Option<Span> {
        let mut depth = 0usize;
        for token in self.tokens {
            if token.start < from_pos {
                continue;
            }
            if token.start >= limit_pos {
                break;
            }
            if token.kind != TokenKind::Word {
                continue;
            }
            let word = &self.text[token.span().range()];
            let Some(found) = Keyword::find(word) else {
                continue;
            };
            if depth == 0 && found == kw {
                return Some(token.span());
            }
            if opens_block(found) {
                depth += 1;
            } else if closes_block(found) {
                depth = depth.saturating_sub(1);
            }
        }
        None
    }

    /// Finds the end byte of an optional trailing semicolon right after `pos`.
    fn end_after_semicolon(&self, pos: u32) -> u32 {
        for token in self.tokens {
            if token.start < pos {
                continue;
            }
            if token.kind.is_blank() {
                continue;
            }
            if token.kind == TokenKind::Symbol(Sym::Semicolon) {
                return token.span().end;
            }
            break;
        }
        pos
    }

    fn flush_leading_comments(&mut self, before_pos: u32, indent: usize, allow_blank: bool) {
        let mut first = true;
        while self.next_comment < self.comments.len()
            && self.comments[self.next_comment].start < before_pos
        {
            let comment = self.comments[self.next_comment].clone();
            self.next_comment += 1;

            if (allow_blank || !first) && comment.blank_before {
                self.ensure_blank_line();
            }
            first = false;
            self.write_comment_block(&comment, indent);
        }
    }

    fn write_comment_block(&mut self, comment: &Comment, indent: usize) {
        if !comment.text.contains('\n') {
            self.push_indent(indent);
            self.out.push_str(&comment.text);
            self.out.push('\n');
            return;
        }
        let target_cols = indent * INDENT.len();
        for (idx, line) in comment.text.split('\n').enumerate() {
            if idx == 0 {
                self.push_indent(indent);
                self.out.push_str(line);
                self.out.push('\n');
            } else if line.trim().is_empty() {
                self.out.push('\n');
            } else {
                let stripped = strip_up_to_spaces(line, comment.orig_col);
                for _ in 0..target_cols {
                    self.out.push(' ');
                }
                self.out.push_str(stripped);
                self.out.push('\n');
            }
        }
    }

    /// Emits any trailing same-line comment at the end of a line whose last token ended at
    /// `end_pos`, then terminates the line with `\n`.
    fn finish_line(&mut self, end_pos: u32, indent: usize) {
        let line = self.line_of(end_pos.saturating_sub(1));
        let mut multi_line = Vec::new();
        while self.next_comment < self.comments.len() {
            let next = &self.comments[self.next_comment];
            if next.trailing && next.start_line == line && next.start >= end_pos {
                let comment = next.clone();
                self.next_comment += 1;
                if comment.text.contains('\n') {
                    multi_line.push(comment);
                } else {
                    self.out.push(' ');
                    self.out.push_str(&comment.text);
                }
            } else {
                break;
            }
        }
        self.out.push('\n');
        for comment in multi_line {
            self.write_comment_block(&comment, indent);
        }
    }

    /// Collects any inline comments before `pos` inside an expression/header so none are lost.
    fn collect_inline_comments(&mut self, before_pos: u32, buf: &mut String, indent: usize) {
        while self.next_comment < self.comments.len()
            && self.comments[self.next_comment].start < before_pos
        {
            let comment = self.comments[self.next_comment].clone();
            self.next_comment += 1;
            if comment.text.starts_with("//") {
                buf.push(' ');
                buf.push_str(&comment.text);
                buf.push('\n');
                for _ in 0..indent {
                    buf.push_str(INDENT);
                }
            } else {
                if !buf.is_empty() && !buf.ends_with([' ', '(', '[', '\n']) {
                    buf.push(' ');
                }
                buf.push_str(&comment.text);
                buf.push(' ');
            }
        }
    }

    fn format_file(&mut self, parts: &[Part]) {
        let mut cursor = 0u32;
        for (i, part) in parts.iter().enumerate() {
            let part_start = self.part_start(part, cursor);
            if i > 0 {
                self.ensure_blank_line();
            }
            self.flush_leading_comments(part_start, 0, i == 0);
            cursor = self.format_part(part, part_start);
        }
    }

    fn part_start(&self, part: &Part, cursor: u32) -> u32 {
        match part {
            Part::Pou(pou) => pou.span.start,
            Part::Interface(iface) => iface.span.start,
            Part::Section(section) => section.span.start,
            Part::Types(types) => {
                let limit = types.first().map_or(u32::MAX, |t| t.span.start);
                self.find_keyword(Keyword::Type, cursor, limit)
                    .map_or(limit, |s| s.start)
            }
        }
    }

    fn format_part(&mut self, part: &Part, part_start: u32) -> u32 {
        match part {
            Part::Types(types) => self.format_types(types, part_start),
            Part::Section(section) => self.format_section(section, 0),
            Part::Pou(pou) => self.format_pou(pou),
            Part::Interface(iface) => self.format_interface(iface),
        }
    }

    fn format_types(&mut self, types: &[TypeDecl], type_start: u32) -> u32 {
        let type_kw_end = self
            .find_keyword(Keyword::Type, type_start, u32::MAX)
            .map_or(type_start, |s| s.end);
        self.out.push_str("TYPE");
        self.finish_line(type_kw_end, 0);

        let mut prev_end = type_kw_end;
        for (i, decl) in types.iter().enumerate() {
            if i > 0 && self.has_blank_between(prev_end, self.first_item_start(decl.span.start)) {
                self.ensure_blank_line();
            }
            self.flush_leading_comments(decl.span.start, 1, i > 0);
            self.format_type_decl(decl, 1);
            prev_end = self.end_after_semicolon(decl.span.end);
        }

        let end_kw = self
            .find_keyword(Keyword::EndType, prev_end, u32::MAX)
            .unwrap_or(Span {
                start: prev_end,
                end: prev_end,
            });
        self.flush_leading_comments(end_kw.start, 1, !types.is_empty());
        self.out.push_str("END_TYPE");
        let end_pos = self.end_after_semicolon(end_kw.end);
        self.finish_line(end_pos, 0);
        end_pos
    }

    fn format_type_decl(&mut self, decl: &TypeDecl, indent: usize) {
        match &decl.body {
            TypeBody::Alias { ty, start } => {
                self.push_indent(indent);
                self.out.push_str(&decl.name.text);
                self.out.push_str(" : ");
                let mut buf = String::new();
                self.write_type_expr(ty, &mut buf, indent);
                if let Some(start) = start {
                    buf.push_str(" := ");
                    self.write_start(start, &mut buf, indent);
                }
                self.out.push_str(&buf);
                self.out.push(';');
                let end_pos = self.end_after_semicolon(decl.span.end);
                self.finish_line(end_pos, indent);
            }
            TypeBody::Enumeration { values, start } => {
                self.push_indent(indent);
                self.out.push_str(&decl.name.text);
                self.out.push_str(" : (");
                let mut buf = String::new();
                for (i, value) in values.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    self.collect_inline_comments(value.name.span.start, &mut buf, indent + 1);
                    buf.push_str(&value.name.text);
                    if let Some(number) = &value.number {
                        buf.push_str(" := ");
                        self.write_expr(number, &mut buf, indent + 1);
                    }
                }
                self.out.push_str(&buf);
                self.out.push(')');
                if let Some(start) = start {
                    self.out.push_str(" := ");
                    self.out.push_str(&start.text);
                }
                self.out.push(';');
                let end_pos = self.end_after_semicolon(decl.span.end);
                self.finish_line(end_pos, indent);
            }
            TypeBody::Structure { members } => {
                let struct_kw_end = self
                    .find_keyword(Keyword::Struct, decl.name.span.end, decl.span.end)
                    .map_or(decl.name.span.end, |s| s.end);
                self.push_indent(indent);
                self.out.push_str(&decl.name.text);
                self.out.push_str(" : STRUCT");
                self.finish_line(struct_kw_end, indent);

                let mut prev_end = struct_kw_end;
                for (i, member) in members.iter().enumerate() {
                    if i > 0
                        && self
                            .has_blank_between(prev_end, self.first_item_start(member.span.start))
                    {
                        self.ensure_blank_line();
                    }
                    self.flush_leading_comments(member.span.start, indent + 1, i > 0);
                    self.format_declaration(member, indent + 1);
                    prev_end = self.end_after_semicolon(member.span.end);
                }

                let end_kw = self
                    .find_keyword(Keyword::EndStruct, prev_end, decl.span.end)
                    .unwrap_or(Span {
                        start: decl.span.end,
                        end: decl.span.end,
                    });
                self.flush_leading_comments(end_kw.start, indent + 1, !members.is_empty());
                self.push_indent(indent);
                self.out.push_str("END_STRUCT;");
                let end_pos = self.end_after_semicolon(end_kw.end);
                self.finish_line(end_pos, indent);
            }
            TypeBody::Bad(_) => {}
        }
    }

    fn format_section(&mut self, section: &Section, indent: usize) -> u32 {
        self.push_indent(indent);
        self.out.push_str(section.kind.text());
        let mut header_end = section.keyword.end;
        if let Some(span) = section.constant {
            self.out.push_str(" CONSTANT");
            header_end = header_end.max(span.end);
        }
        if let Some(span) = section.retain {
            self.out.push_str(" RETAIN");
            header_end = header_end.max(span.end);
        }
        self.finish_line(header_end, indent);

        let mut prev_end = header_end;
        for (i, decl) in section.declarations.iter().enumerate() {
            if i > 0 && self.has_blank_between(prev_end, self.first_item_start(decl.span.start)) {
                self.ensure_blank_line();
            }
            self.flush_leading_comments(decl.span.start, indent + 1, i > 0);
            self.format_declaration(decl, indent + 1);
            prev_end = self.end_after_semicolon(decl.span.end);
        }

        let end_kw = self
            .find_keyword(Keyword::EndVar, prev_end, section.span.end)
            .unwrap_or(Span {
                start: section.span.end,
                end: section.span.end,
            });
        self.flush_leading_comments(end_kw.start, indent + 1, !section.declarations.is_empty());
        self.push_indent(indent);
        self.out.push_str("END_VAR");
        let end_pos = self.end_after_semicolon(end_kw.end);
        self.finish_line(end_pos, indent);
        end_pos
    }

    fn format_declaration(&mut self, decl: &Declaration, indent: usize) {
        self.push_indent(indent);
        let mut buf = String::new();
        for (i, name) in decl.names.iter().enumerate() {
            if i > 0 {
                buf.push_str(", ");
            }
            buf.push_str(&name.text);
        }
        if let Some(at) = &decl.at {
            buf.push_str(" AT ");
            buf.push_str(&self.text[at.span.range()].to_ascii_uppercase());
        }
        buf.push_str(" : ");
        self.write_type_expr(&decl.ty, &mut buf, indent);
        if let Some(start) = &decl.start {
            buf.push_str(" := ");
            self.write_start(start, &mut buf, indent);
        }
        self.out.push_str(&buf);
        self.out.push(';');
        let end_pos = self.end_after_semicolon(decl.span.end);
        self.finish_line(end_pos, indent);
    }

    fn format_pou(&mut self, pou: &Pou) -> u32 {
        let mut buf = String::from(pou.kind.text());
        for modifier in &pou.modifiers {
            self.collect_inline_comments(modifier.span.start, &mut buf, 1);
            push_space(&mut buf);
            buf.push_str(modifier.value.text());
        }
        self.collect_inline_comments(pou.name.span.start, &mut buf, 1);
        push_space(&mut buf);
        buf.push_str(&pou.name.text);
        let mut header_end = pou.name.span.end;
        if let Some(result) = &pou.result {
            buf.push_str(" : ");
            self.write_type_expr(result, &mut buf, 0);
            header_end = result.span.end;
        }
        if let Some(base) = &pou.extends {
            if let Some(kw) = self.find_keyword(Keyword::Extends, header_end, base.span.start) {
                self.collect_inline_comments(kw.start, &mut buf, 1);
            }
            push_space(&mut buf);
            buf.push_str("EXTENDS");
            self.collect_inline_comments(base.span.start, &mut buf, 1);
            push_space(&mut buf);
            buf.push_str(&base.text);
            header_end = base.span.end;
        }
        if !pou.implements.is_empty() {
            if let Some(kw) = self.find_keyword(
                Keyword::Implements,
                header_end,
                pou.implements[0].span.start,
            ) {
                self.collect_inline_comments(kw.start, &mut buf, 1);
            }
            push_space(&mut buf);
            buf.push_str("IMPLEMENTS");
            for (i, iface) in pou.implements.iter().enumerate() {
                if i > 0 {
                    buf.push(',');
                }
                self.collect_inline_comments(iface.span.start, &mut buf, 1);
                push_space(&mut buf);
                buf.push_str(&iface.text);
                header_end = iface.span.end;
            }
        }
        self.out.push_str(&buf);
        self.finish_line(header_end, 0);

        let mut prev_end = header_end;
        for section in &pou.sections {
            self.flush_leading_comments(section.span.start, 0, true);
            prev_end = self.format_section(section, 0);
        }

        let has_members = !pou.methods.is_empty() || !pou.properties.is_empty();
        if has_members {
            prev_end = self.format_members(
                &pou.methods,
                &pou.properties,
                0,
                prev_end,
                !pou.sections.is_empty(),
            );
        }

        if let Some(first_stmt) = pou.body.first() {
            let next_start = self.first_item_start(first_stmt.span.start);
            if (!pou.sections.is_empty() || has_members)
                && self.has_blank_between(prev_end, next_start)
            {
                self.ensure_blank_line();
            }
        }

        prev_end = self.format_body(&pou.body, 1, prev_end);

        let end_kw = match pou.kind {
            PouKind::Program => Keyword::EndProgram,
            PouKind::FunctionBlock => Keyword::EndFunctionBlock,
            PouKind::Function => Keyword::EndFunction,
            PouKind::Interface => Keyword::EndInterface,
        };
        let end_span = self
            .find_keyword(end_kw, prev_end, pou.span.end)
            .unwrap_or(Span {
                start: pou.span.end,
                end: pou.span.end,
            });
        self.flush_leading_comments(end_span.start, 1, !pou.body.is_empty() || has_members);
        self.out.push_str(end_kw.text());
        let end_pos = self.end_after_semicolon(end_span.end);
        self.finish_line(end_pos, 0);
        end_pos
    }

    fn format_interface(&mut self, iface: &Interface) -> u32 {
        let mut buf = String::from("INTERFACE");
        self.collect_inline_comments(iface.name.span.start, &mut buf, 1);
        push_space(&mut buf);
        buf.push_str(&iface.name.text);
        let mut header_end = iface.name.span.end;
        if !iface.extends.is_empty() {
            if let Some(kw) =
                self.find_keyword(Keyword::Extends, header_end, iface.extends[0].span.start)
            {
                self.collect_inline_comments(kw.start, &mut buf, 1);
            }
            push_space(&mut buf);
            buf.push_str("EXTENDS");
            for (i, base) in iface.extends.iter().enumerate() {
                if i > 0 {
                    buf.push(',');
                }
                self.collect_inline_comments(base.span.start, &mut buf, 1);
                push_space(&mut buf);
                buf.push_str(&base.text);
                header_end = base.span.end;
            }
        }
        self.out.push_str(&buf);
        self.finish_line(header_end, 0);

        let has_members = !iface.methods.is_empty() || !iface.properties.is_empty();
        let prev_end = self.format_members(&iface.methods, &iface.properties, 1, header_end, false);

        let end_span = self
            .find_keyword(Keyword::EndInterface, prev_end, iface.span.end)
            .unwrap_or(Span {
                start: iface.span.end,
                end: iface.span.end,
            });
        self.flush_leading_comments(end_span.start, 1, has_members);
        self.out.push_str("END_INTERFACE");
        let end_pos = self.end_after_semicolon(end_span.end);
        self.finish_line(end_pos, 0);
        end_pos
    }

    fn format_members(
        &mut self,
        methods: &[Method],
        properties: &[Property],
        indent: usize,
        mut prev_end: u32,
        had_before: bool,
    ) -> u32 {
        enum MemberRef<'m> {
            Method(&'m Method),
            Property(&'m Property),
        }
        impl MemberRef<'_> {
            fn start(&self) -> u32 {
                match self {
                    Self::Method(m) => m.span.start,
                    Self::Property(p) => p.span.start,
                }
            }
        }
        let mut all: Vec<MemberRef<'_>> = methods
            .iter()
            .map(MemberRef::Method)
            .chain(properties.iter().map(MemberRef::Property))
            .collect();
        all.sort_by_key(MemberRef::start);

        for (i, member) in all.iter().enumerate() {
            let allow_blank = had_before || i > 0;
            if allow_blank
                && self.has_blank_between(prev_end, self.first_item_start(member.start()))
            {
                self.ensure_blank_line();
            }
            self.flush_leading_comments(member.start(), indent, allow_blank);
            prev_end = match member {
                MemberRef::Method(method) => self.format_method(method, indent),
                MemberRef::Property(prop) => self.format_property(prop, indent),
            };
        }
        prev_end
    }

    fn format_method(&mut self, method: &Method, indent: usize) -> u32 {
        self.push_indent(indent);
        let mut buf = String::from("METHOD");
        for modifier in &method.modifiers {
            self.collect_inline_comments(modifier.span.start, &mut buf, indent + 1);
            push_space(&mut buf);
            buf.push_str(modifier.value.text());
        }
        self.collect_inline_comments(method.name.span.start, &mut buf, indent + 1);
        push_space(&mut buf);
        buf.push_str(&method.name.text);
        let mut header_end = method.name.span.end;
        if let Some(result) = &method.result {
            buf.push_str(" : ");
            self.write_type_expr(result, &mut buf, indent);
            header_end = result.span.end;
        }
        self.out.push_str(&buf);
        self.finish_line(header_end, indent);

        let mut prev_end = header_end;
        for section in &method.sections {
            self.flush_leading_comments(section.span.start, indent, true);
            prev_end = self.format_section(section, indent);
        }

        if let Some(first_stmt) = method.body.first() {
            let next_start = self.first_item_start(first_stmt.span.start);
            if !method.sections.is_empty() && self.has_blank_between(prev_end, next_start) {
                self.ensure_blank_line();
            }
        }
        prev_end = self.format_body(&method.body, indent + 1, prev_end);

        let end_span = self
            .find_keyword(Keyword::EndMethod, prev_end, method.span.end)
            .unwrap_or(Span {
                start: method.span.end,
                end: method.span.end,
            });
        self.flush_leading_comments(end_span.start, indent + 1, !method.body.is_empty());
        self.push_indent(indent);
        self.out.push_str("END_METHOD");
        let end_pos = self.end_after_semicolon(end_span.end);
        self.finish_line(end_pos, indent);
        end_pos
    }

    fn format_property(&mut self, prop: &Property, indent: usize) -> u32 {
        self.push_indent(indent);
        let mut buf = String::from("PROPERTY");
        for modifier in &prop.modifiers {
            self.collect_inline_comments(modifier.span.start, &mut buf, indent + 1);
            push_space(&mut buf);
            buf.push_str(modifier.value.text());
        }
        self.collect_inline_comments(prop.name.span.start, &mut buf, indent + 1);
        push_space(&mut buf);
        buf.push_str(&prop.name.text);
        buf.push_str(" : ");
        self.write_type_expr(&prop.ty, &mut buf, indent);
        let header_end = prop.ty.span.end;
        self.out.push_str(&buf);
        self.finish_line(header_end, indent);

        let mut prev_end = header_end;
        for (i, acc) in prop.accessors.iter().enumerate() {
            if i > 0 && self.has_blank_between(prev_end, self.first_item_start(acc.span.start)) {
                self.ensure_blank_line();
            }
            self.flush_leading_comments(acc.span.start, indent, i > 0);
            prev_end = self.format_accessor(acc, indent);
        }

        let end_span = self
            .find_keyword(Keyword::EndProperty, prev_end, prop.span.end)
            .unwrap_or(Span {
                start: prop.span.end,
                end: prop.span.end,
            });
        self.flush_leading_comments(end_span.start, indent + 1, !prop.accessors.is_empty());
        self.push_indent(indent);
        self.out.push_str("END_PROPERTY");
        let end_pos = self.end_after_semicolon(end_span.end);
        self.finish_line(end_pos, indent);
        end_pos
    }

    fn format_accessor(&mut self, acc: &Accessor, indent: usize) -> u32 {
        self.push_indent(indent);
        let mut buf = String::from(acc.kind.text());
        let mut header_end = acc.keyword.end;
        for modifier in &acc.modifiers {
            self.collect_inline_comments(modifier.span.start, &mut buf, indent + 1);
            push_space(&mut buf);
            buf.push_str(modifier.value.text());
            header_end = modifier.span.end;
        }
        self.out.push_str(&buf);
        self.finish_line(header_end, indent);

        let mut prev_end = header_end;
        for section in &acc.sections {
            self.flush_leading_comments(section.span.start, indent, true);
            prev_end = self.format_section(section, indent);
        }

        if let Some(first_stmt) = acc.body.first() {
            let next_start = self.first_item_start(first_stmt.span.start);
            if !acc.sections.is_empty() && self.has_blank_between(prev_end, next_start) {
                self.ensure_blank_line();
            }
        }
        prev_end = self.format_body(&acc.body, indent + 1, prev_end);

        let end_kw = match acc.kind {
            AccessorKind::Get => Keyword::EndGet,
            AccessorKind::Set => Keyword::EndSet,
        };
        let end_span = self
            .find_keyword(end_kw, prev_end, acc.span.end)
            .unwrap_or(Span {
                start: acc.span.end,
                end: acc.span.end,
            });
        self.flush_leading_comments(end_span.start, indent + 1, !acc.body.is_empty());
        self.push_indent(indent);
        self.out.push_str(acc.kind.end_text());
        let end_pos = self.end_after_semicolon(end_span.end);
        self.finish_line(end_pos, indent);
        end_pos
    }

    fn first_item_start(&self, item_start: u32) -> u32 {
        if self.next_comment < self.comments.len()
            && self.comments[self.next_comment].start < item_start
        {
            self.comments[self.next_comment].start
        } else {
            item_start
        }
    }

    fn format_body(&mut self, stmts: &[Node<Stmt>], indent: usize, mut prev_end: u32) -> u32 {
        let mut emitted_any = false;
        for stmt in stmts {
            if matches!(stmt.value, Stmt::Empty) {
                self.flush_leading_comments(stmt.span.end, indent, emitted_any);
                prev_end = prev_end.max(stmt.span.end);
                continue;
            }
            if emitted_any
                && self.has_blank_between(prev_end, self.first_item_start(stmt.span.start))
            {
                self.ensure_blank_line();
            }
            self.flush_leading_comments(stmt.span.start, indent, emitted_any);
            prev_end = self.format_stmt(stmt, indent);
            emitted_any = true;
        }
        prev_end
    }

    fn format_stmt(&mut self, node: &Node<Stmt>, indent: usize) -> u32 {
        match &node.value {
            Stmt::Assign { target, value } => {
                self.push_indent(indent);
                let mut buf = String::new();
                self.write_expr(target, &mut buf, indent);
                buf.push_str(" := ");
                self.write_expr(value, &mut buf, indent);
                self.out.push_str(&buf);
                self.out.push(';');
                let end_pos = self.end_after_semicolon(node.span.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::Cast { target, value } => {
                self.push_indent(indent);
                let mut buf = String::new();
                self.write_expr(target, &mut buf, indent);
                buf.push_str(" ?= ");
                self.write_expr(value, &mut buf, indent);
                self.out.push_str(&buf);
                self.out.push(';');
                let end_pos = self.end_after_semicolon(node.span.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::Call(call) => {
                self.push_indent(indent);
                let mut buf = String::new();
                self.write_call(call, &mut buf, indent);
                self.out.push_str(&buf);
                self.out.push(';');
                let end_pos = self.end_after_semicolon(node.span.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::If {
                branches,
                otherwise,
            } => {
                let mut prev_end = node.span.start;
                for (i, (condition, body)) in branches.iter().enumerate() {
                    let kw = if i == 0 { Keyword::If } else { Keyword::Elsif };
                    if i > 0 {
                        let kw_span = self
                            .find_keyword(kw, prev_end, condition.span.start)
                            .unwrap_or(Span {
                                start: condition.span.start,
                                end: condition.span.start,
                            });
                        self.flush_leading_comments(kw_span.start, indent + 1, true);
                    }
                    self.push_indent(indent);
                    let mut buf = String::from(kw.text());
                    buf.push(' ');
                    self.write_expr(condition, &mut buf, indent);
                    buf.push_str(" THEN");
                    self.out.push_str(&buf);
                    let then_end = self
                        .find_keyword(Keyword::Then, condition.span.end, node.span.end)
                        .map_or(condition.span.end, |s| s.end);
                    self.finish_line(then_end, indent);
                    prev_end = self.format_body(body, indent + 1, then_end);
                }

                if let Some(else_body) = otherwise {
                    let else_span = self
                        .find_keyword(Keyword::Else, prev_end, node.span.end)
                        .unwrap_or(Span {
                            start: prev_end,
                            end: prev_end,
                        });
                    self.flush_leading_comments(else_span.start, indent + 1, true);
                    self.push_indent(indent);
                    self.out.push_str("ELSE");
                    self.finish_line(else_span.end, indent);
                    prev_end = self.format_body(else_body, indent + 1, else_span.end);
                }

                let end_kw = self
                    .find_keyword(Keyword::EndIf, prev_end, node.span.end)
                    .unwrap_or(Span {
                        start: node.span.end,
                        end: node.span.end,
                    });
                self.flush_leading_comments(end_kw.start, indent + 1, true);
                self.push_indent(indent);
                self.out.push_str("END_IF;");
                let end_pos = self.end_after_semicolon(end_kw.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::Case {
                selector,
                branches,
                otherwise,
            } => {
                self.push_indent(indent);
                let mut buf = String::from("CASE ");
                self.write_expr(selector, &mut buf, indent);
                buf.push_str(" OF");
                self.out.push_str(&buf);
                let of_end = self
                    .find_keyword(Keyword::Of, selector.span.end, node.span.end)
                    .map_or(selector.span.end, |s| s.end);
                self.finish_line(of_end, indent);

                let mut prev_end = of_end;
                for (i, branch) in branches.iter().enumerate() {
                    let branch_start = branch.labels.first().map_or(prev_end, |l| l.low.span.start);
                    if i > 0
                        && self.has_blank_between(prev_end, self.first_item_start(branch_start))
                    {
                        self.ensure_blank_line();
                    }
                    self.flush_leading_comments(branch_start, indent + 1, i > 0);

                    self.push_indent(indent + 1);
                    let mut lbl_buf = String::new();
                    let mut last_label_end = branch_start;
                    for (j, label) in branch.labels.iter().enumerate() {
                        if j > 0 {
                            lbl_buf.push_str(", ");
                        }
                        self.write_expr(&label.low, &mut lbl_buf, indent + 1);
                        last_label_end = label.low.span.end;
                        if let Some(high) = &label.high {
                            lbl_buf.push_str("..");
                            self.write_expr(high, &mut lbl_buf, indent + 1);
                            last_label_end = high.span.end;
                        }
                    }
                    self.out.push_str(&lbl_buf);
                    self.out.push(':');
                    let colon_end = self.find_symbol_end(Sym::Colon, last_label_end);
                    self.finish_line(colon_end, indent + 1);

                    let has_non_empty = branch.body.iter().any(|s| !matches!(s.value, Stmt::Empty));
                    if has_non_empty {
                        prev_end = self.format_body(&branch.body, indent + 2, colon_end);
                    } else {
                        let empty_end = branch
                            .body
                            .last()
                            .map_or(colon_end, |s| self.end_after_semicolon(s.span.end));
                        self.flush_leading_comments(empty_end, indent + 2, false);
                        self.push_indent(indent + 2);
                        self.out.push(';');
                        self.finish_line(empty_end, indent + 2);
                        prev_end = empty_end;
                    }
                }

                if let Some(else_body) = otherwise {
                    let else_span = self
                        .find_keyword(Keyword::Else, prev_end, node.span.end)
                        .unwrap_or(Span {
                            start: prev_end,
                            end: prev_end,
                        });
                    self.flush_leading_comments(else_span.start, indent + 1, true);
                    self.push_indent(indent);
                    self.out.push_str("ELSE");
                    self.finish_line(else_span.end, indent);
                    prev_end = self.format_body(else_body, indent + 1, else_span.end);
                }

                let end_kw = self
                    .find_keyword(Keyword::EndCase, prev_end, node.span.end)
                    .unwrap_or(Span {
                        start: node.span.end,
                        end: node.span.end,
                    });
                self.flush_leading_comments(end_kw.start, indent + 1, true);
                self.push_indent(indent);
                self.out.push_str("END_CASE;");
                let end_pos = self.end_after_semicolon(end_kw.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::For {
                variable,
                from,
                to,
                by,
                body,
            } => {
                self.push_indent(indent);
                let mut buf = String::from("FOR ");
                self.write_expr(variable, &mut buf, indent);
                buf.push_str(" := ");
                self.write_expr(from, &mut buf, indent);
                buf.push_str(" TO ");
                self.write_expr(to, &mut buf, indent);
                let mut after_header = to.span.end;
                if let Some(by) = by {
                    buf.push_str(" BY ");
                    self.write_expr(by, &mut buf, indent);
                    after_header = by.span.end;
                }
                buf.push_str(" DO");
                self.out.push_str(&buf);
                let do_end = self
                    .find_keyword(Keyword::Do, after_header, node.span.end)
                    .map_or(after_header, |s| s.end);
                self.finish_line(do_end, indent);

                let prev_end = self.format_body(body, indent + 1, do_end);
                let end_kw = self
                    .find_keyword(Keyword::EndFor, prev_end, node.span.end)
                    .unwrap_or(Span {
                        start: node.span.end,
                        end: node.span.end,
                    });
                self.flush_leading_comments(end_kw.start, indent + 1, true);
                self.push_indent(indent);
                self.out.push_str("END_FOR;");
                let end_pos = self.end_after_semicolon(end_kw.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::While { condition, body } => {
                self.push_indent(indent);
                let mut buf = String::from("WHILE ");
                self.write_expr(condition, &mut buf, indent);
                buf.push_str(" DO");
                self.out.push_str(&buf);
                let do_end = self
                    .find_keyword(Keyword::Do, condition.span.end, node.span.end)
                    .map_or(condition.span.end, |s| s.end);
                self.finish_line(do_end, indent);

                let prev_end = self.format_body(body, indent + 1, do_end);
                let end_kw = self
                    .find_keyword(Keyword::EndWhile, prev_end, node.span.end)
                    .unwrap_or(Span {
                        start: node.span.end,
                        end: node.span.end,
                    });
                self.flush_leading_comments(end_kw.start, indent + 1, true);
                self.push_indent(indent);
                self.out.push_str("END_WHILE;");
                let end_pos = self.end_after_semicolon(end_kw.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::Repeat { body, until } => {
                let repeat_end = self
                    .find_keyword(Keyword::Repeat, node.span.start, node.span.end)
                    .map_or(node.span.start, |s| s.end);
                self.push_indent(indent);
                self.out.push_str("REPEAT");
                self.finish_line(repeat_end, indent);

                let prev_end = self.format_body(body, indent + 1, repeat_end);
                let until_kw = self
                    .find_keyword(Keyword::Until, prev_end, until.span.start)
                    .unwrap_or(Span {
                        start: until.span.start,
                        end: until.span.start,
                    });
                self.flush_leading_comments(until_kw.start, indent + 1, true);
                self.push_indent(indent);
                let mut buf = String::from("UNTIL ");
                self.write_expr(until, &mut buf, indent);
                self.out.push_str(&buf);
                self.finish_line(until.span.end, indent);

                let end_kw = self
                    .find_keyword(Keyword::EndRepeat, until.span.end, node.span.end)
                    .unwrap_or(Span {
                        start: node.span.end,
                        end: node.span.end,
                    });
                self.flush_leading_comments(end_kw.start, indent, true);
                self.push_indent(indent);
                self.out.push_str("END_REPEAT;");
                let end_pos = self.end_after_semicolon(end_kw.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::Exit => {
                self.push_indent(indent);
                self.out.push_str("EXIT;");
                let end_pos = self.end_after_semicolon(node.span.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::Continue => {
                self.push_indent(indent);
                self.out.push_str("CONTINUE;");
                let end_pos = self.end_after_semicolon(node.span.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::Return => {
                self.push_indent(indent);
                self.out.push_str("RETURN;");
                let end_pos = self.end_after_semicolon(node.span.end);
                self.finish_line(end_pos, indent);
                end_pos
            }
            Stmt::Empty | Stmt::Bad(_) => node.span.end,
        }
    }

    fn find_symbol_end(&self, sym: Sym, from_pos: u32) -> u32 {
        for token in self.tokens {
            if token.start < from_pos {
                continue;
            }
            if token.kind == TokenKind::Symbol(sym) {
                return token.span().end;
            }
            if !token.kind.is_blank() {
                break;
            }
        }
        from_pos
    }

    fn write_type_expr(&mut self, node: &Node<TypeExpr>, buf: &mut String, indent: usize) {
        self.collect_inline_comments(node.span.start, buf, indent + 1);
        match &node.value {
            TypeExpr::Elementary(ty) => buf.push_str(ty.name()),
            TypeExpr::Text(length) => {
                buf.push_str("STRING");
                if let Some(length) = length {
                    buf.push('[');
                    self.write_expr(length, buf, indent);
                    buf.push(']');
                }
            }
            TypeExpr::Array { bounds, element } => {
                buf.push_str("ARRAY[");
                for (i, (low, high)) in bounds.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    self.write_expr(low, buf, indent);
                    buf.push_str("..");
                    self.write_expr(high, buf, indent);
                }
                buf.push_str("] OF ");
                self.write_type_expr(element, buf, indent);
            }
            TypeExpr::Name(name) => buf.push_str(&name.text),
            TypeExpr::Bad(_) => {}
        }
    }

    fn write_start(&mut self, node: &Node<Start>, buf: &mut String, indent: usize) {
        self.collect_inline_comments(node.span.start, buf, indent + 1);
        match &node.value {
            Start::Value(expr) => self.write_expr_inner(expr, node.span, buf, indent),
            Start::List(items) => {
                buf.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    if let Some(count) = &item.count {
                        self.write_expr(count, buf, indent);
                        buf.push('(');
                        self.write_start(&item.value, buf, indent);
                        buf.push(')');
                    } else {
                        self.write_start(&item.value, buf, indent);
                    }
                }
                buf.push(']');
            }
            Start::Members(members) => {
                buf.push('(');
                for (i, (name, value)) in members.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    self.collect_inline_comments(name.span.start, buf, indent + 1);
                    buf.push_str(&name.text);
                    buf.push_str(" := ");
                    self.write_start(value, buf, indent);
                }
                buf.push(')');
            }
            Start::Bad(_) => {}
        }
    }

    fn write_expr(&mut self, node: &Node<Expr>, buf: &mut String, indent: usize) {
        self.collect_inline_comments(node.span.start, buf, indent + 1);
        self.write_expr_inner(&node.value, node.span, buf, indent);
    }

    fn write_expr_inner(&mut self, expr: &Expr, span: Span, buf: &mut String, indent: usize) {
        match expr {
            Expr::Literal(_) => {
                let raw = &self.text[span.range()];
                if raw.eq_ignore_ascii_case("true") {
                    buf.push_str("TRUE");
                } else if raw.eq_ignore_ascii_case("false") {
                    buf.push_str("FALSE");
                } else {
                    buf.push_str(raw);
                }
            }
            Expr::Null => buf.push_str("NULL"),
            Expr::Address(_) => {
                buf.push_str(&self.text[span.range()].to_ascii_uppercase());
            }
            Expr::EnumValue(ty, name) => {
                buf.push_str(&ty.text);
                buf.push('#');
                buf.push_str(&name.text);
            }
            Expr::Variable(variable) => self.write_variable(variable, buf, indent),
            Expr::Unary(op, inner) => {
                let mut inner_buf = String::new();
                self.write_expr(inner, &mut inner_buf, indent);
                match op.value {
                    UnaryOp::Not => {
                        buf.push_str("NOT ");
                        buf.push_str(&inner_buf);
                    }
                    UnaryOp::Minus => {
                        buf.push('-');
                        if inner_buf.starts_with('-') {
                            buf.push(' ');
                        }
                        buf.push_str(&inner_buf);
                    }
                    UnaryOp::Plus => {
                        buf.push('+');
                        if inner_buf.starts_with('+') {
                            buf.push(' ');
                        }
                        buf.push_str(&inner_buf);
                    }
                }
            }
            Expr::Chain { first, rest } => {
                self.write_expr(first, buf, indent);
                for (op, right) in rest {
                    self.collect_inline_comments(op.span.start, buf, indent + 1);
                    buf.push(' ');
                    buf.push_str(op.value.text());
                    buf.push(' ');
                    self.write_expr(right, buf, indent);
                }
            }
            Expr::Brackets(inner) => {
                buf.push('(');
                self.write_expr(inner, buf, indent);
                self.collect_inline_comments(span.end, buf, indent + 1);
                buf.push(')');
            }
            Expr::Call(call) => self.write_call(call, buf, indent),
            Expr::Bad(_) => {}
        }
    }

    fn write_variable(&mut self, variable: &Variable, buf: &mut String, indent: usize) {
        match &variable.base {
            VarBase::Name(name) => buf.push_str(&name.text),
            VarBase::This(_) => buf.push_str("THIS"),
            VarBase::Super(_) => buf.push_str("SUPER"),
        }
        for step in &variable.steps {
            match &step.value {
                Step::Member(name) => {
                    buf.push('.');
                    buf.push_str(&name.text);
                }
                Step::Bit(_) => {
                    // A comment can stand between the point and the number. It comes later.
                    let range = step.span.range();
                    let inside = self.tokens.iter().filter(|token| {
                        let at = token.span().range();
                        at.start >= range.start && at.end <= range.end
                    });
                    for token in inside {
                        if !token.kind.is_blank() && token.kind != TokenKind::Comment {
                            let word = &self.text[token.span().range()];
                            buf.push_str(&word.to_ascii_uppercase());
                        }
                    }
                }
                Step::Index(indexes) => {
                    buf.push('[');
                    for (i, index) in indexes.iter().enumerate() {
                        if i > 0 {
                            buf.push_str(", ");
                        }
                        self.write_expr(index, buf, indent);
                    }
                    buf.push(']');
                }
                Step::Deref => buf.push('^'),
            }
        }
    }

    fn write_call(&mut self, call: &Call, buf: &mut String, indent: usize) {
        let mut target_buf = String::new();
        self.write_variable(&call.target, &mut target_buf, indent);

        let mut rendered_args = Vec::with_capacity(call.arguments.len());
        let mut has_newline = false;
        for arg in &call.arguments {
            let mut arg_buf = String::new();
            self.collect_inline_comments(arg.span.start, &mut arg_buf, indent + 1);
            if let Some(name) = &arg.name {
                arg_buf.push_str(&name.text);
                arg_buf.push_str(if arg.is_output { " => " } else { " := " });
            }
            self.write_expr(&arg.value, &mut arg_buf, indent + 1);
            if arg_buf.contains('\n') {
                has_newline = true;
            }
            rendered_args.push(arg_buf);
        }

        let mut trailing_in_call = String::new();
        self.collect_inline_comments(call.close.start, &mut trailing_in_call, indent + 1);
        if trailing_in_call.contains('\n') {
            has_newline = true;
        }

        let single_line_len: usize = indent * INDENT.len()
            + target_buf.len()
            + 2
            + rendered_args.iter().map(String::len).sum::<usize>()
            + rendered_args.len().saturating_sub(1) * 2
            + trailing_in_call.len();

        let wrap = call.arguments.len() > 1 && (has_newline || single_line_len > MAX_LINE_WIDTH);
        buf.push_str(&target_buf);
        buf.push('(');
        if wrap {
            buf.push('\n');
            for (i, arg) in rendered_args.iter().enumerate() {
                for _ in 0..=indent {
                    buf.push_str(INDENT);
                }
                buf.push_str(arg);
                if i + 1 < rendered_args.len() {
                    buf.push(',');
                }
                buf.push('\n');
            }
            if !trailing_in_call.is_empty() {
                for _ in 0..=indent {
                    buf.push_str(INDENT);
                }
                buf.push_str(trailing_in_call.trim());
                buf.push('\n');
            }
            for _ in 0..indent {
                buf.push_str(INDENT);
            }
        } else {
            for (i, arg) in rendered_args.iter().enumerate() {
                if i > 0 {
                    buf.push_str(", ");
                }
                buf.push_str(arg);
            }
            buf.push_str(&trailing_in_call);
        }
        buf.push(')');
    }
}

fn opens_block(kw: Keyword) -> bool {
    matches!(
        kw,
        Keyword::Program
            | Keyword::Function
            | Keyword::FunctionBlock
            | Keyword::Interface
            | Keyword::Method
            | Keyword::Property
            | Keyword::Type
            | Keyword::Struct
            | Keyword::Var
            | Keyword::VarInput
            | Keyword::VarOutput
            | Keyword::VarInOut
            | Keyword::VarTemp
            | Keyword::VarGlobal
            | Keyword::VarExternal
            | Keyword::If
            | Keyword::Case
            | Keyword::For
            | Keyword::While
            | Keyword::Repeat
    )
}

fn closes_block(kw: Keyword) -> bool {
    matches!(
        kw,
        Keyword::EndProgram
            | Keyword::EndFunction
            | Keyword::EndFunctionBlock
            | Keyword::EndInterface
            | Keyword::EndMethod
            | Keyword::EndProperty
            | Keyword::EndType
            | Keyword::EndStruct
            | Keyword::EndVar
            | Keyword::EndIf
            | Keyword::EndCase
            | Keyword::EndFor
            | Keyword::EndWhile
            | Keyword::EndRepeat
    )
}

fn collect_comments(text: &str, tokens: &[Token], lines: &LineIndex) -> Vec<Comment> {
    let mut comments = Vec::new();
    let mut prev_code_end_line: Option<usize> = None;
    let mut newlines_since_non_blank: usize = 0;

    for token in tokens {
        match token.kind {
            TokenKind::Blank => {}
            TokenKind::LineEnd => {
                newlines_since_non_blank += 1;
            }
            TokenKind::Comment => {
                let span = token.span();
                let (line, col) = lines.position(text.as_bytes(), span.start);
                let start_line = line as usize;
                let orig_col = (col as usize).saturating_sub(1);
                let trailing = prev_code_end_line == Some(start_line);
                let blank_before = !trailing && newlines_since_non_blank >= 2;
                let raw = &text[span.range()];
                let normalized = raw
                    .replace("\r\n", "\n")
                    .split('\n')
                    .map(str::trim_end)
                    .collect::<Vec<_>>()
                    .join("\n");
                comments.push(Comment {
                    start: span.start,
                    start_line,
                    orig_col,
                    trailing,
                    blank_before,
                    text: normalized,
                });
                newlines_since_non_blank = 0;
            }
            TokenKind::End => break,
            _ => {
                let end_pos = token.span().end.saturating_sub(1).max(token.span().start);
                prev_code_end_line = Some(lines.line(end_pos) as usize);
                newlines_since_non_blank = 0;
            }
        }
    }
    comments
}

fn strip_up_to_spaces(line: &str, max_spaces: usize) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < max_spaces && bytes[i] == b' ' {
        i += 1;
    }
    &line[i..]
}

/// Appends a single space unless `buf` already ends with whitespace (for example after an inline
/// `(* ... *)` or `//` comment).
fn push_space(buf: &mut String) {
    if !buf.ends_with([' ', '\n']) {
        buf.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compile, Limits};
    use std::path::Path;

    fn assert_idempotent_and_equivalent(name: &str, source: &str) {
        let once = format(name, source).expect("source must format cleanly");
        let twice = format(name, &once).expect("formatted output must format cleanly");
        assert_eq!(
            once, twice,
            "formatter is not idempotent on {name}:\n--- ONCE ---\n{once}\n--- TWICE ---\n{twice}"
        );

        // Verify every comment from the original source is still present.
        let orig_tokens = crate::lexer::tokenize(FileId(0), source).tokens;
        let orig_comments: Vec<String> = orig_tokens
            .iter()
            .filter(|t| t.kind == TokenKind::Comment)
            .map(|t| {
                source[t.span().range()]
                    .replace("\r\n", "\n")
                    .split('\n')
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect();
        let fmt_tokens = crate::lexer::tokenize(FileId(0), &once).tokens;
        let fmt_comments: Vec<String> = fmt_tokens
            .iter()
            .filter(|t| t.kind == TokenKind::Comment)
            .map(|t| {
                once[t.span().range()]
                    .split('\n')
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect();
        assert_eq!(
            orig_comments, fmt_comments,
            "comments changed during formatting of {name}"
        );

        // If the original compiles, the formatted version must compile to identical bytecode.
        let orig_out = compile(
            &[SourceFile {
                path: name.to_string(),
                text: source.as_bytes().to_vec(),
            }],
            &Limits::default(),
        );
        if let Some(orig_art) = orig_out.artifact {
            let fmt_out = compile(
                &[SourceFile {
                    path: name.to_string(),
                    text: once.as_bytes().to_vec(),
                }],
                &Limits::default(),
            );
            let fmt_art = fmt_out.artifact.unwrap_or_else(|| {
                panic!(
                    "formatted {name} failed to compile: {:?}",
                    fmt_out.diagnostics
                )
            });
            assert_eq!(
                orig_art.program.code, fmt_art.program.code,
                "bytecode changed after formatting {name}"
            );
            assert_eq!(
                orig_art.symbols, fmt_art.symbols,
                "symbols changed after formatting {name}"
            );
        }
    }

    #[test]
    fn normalizes_keywords_indentation_and_spacing() {
        let messy = "program Main\r\nvar\r\nx:int:=1;y at %ix0.0:bool;\r\nend_var\r\nif y and not false then x:=x+1;elsif x>=10 then x:=0;else x:=-x;end_if;\r\nend_program";
        let formatted = format("src/main.st", messy).unwrap();
        let expected = "\
PROGRAM Main
VAR
    x : INT := 1;
    y AT %IX0.0 : BOOL;
END_VAR
    IF y AND NOT FALSE THEN
        x := x + 1;
    ELSIF x >= 10 THEN
        x := 0;
    ELSE
        x := -x;
    END_IF;
END_PROGRAM
";
        assert_eq!(formatted, expected);
        assert_idempotent_and_equivalent("src/main.st", messy);
    }

    #[test]
    fn preserves_leading_trailing_and_multiline_comments() {
        let src = "\
(* Header comment
   line two *)
PROGRAM Main
VAR
    (* before a *)
    a : INT; // trailing a
    b : BOOL;
END_VAR

    // body comment
    IF b THEN
        // inside then
        a := 1; // set a
    ELSE
        // inside else
        a := 2;
    END_IF; // after if
END_PROGRAM
// trailing eof
";
        assert_idempotent_and_equivalent("src/comments.st", src);
    }

    #[test]
    fn refuses_files_with_syntax_errors() {
        let err = format(
            "src/bad.st",
            "PROGRAM Main\nVAR\n    x : ;\nEND_VAR\nEND_PROGRAM\n",
        )
        .expect_err("syntax error must be refused");
        assert!(!err.is_empty());
        assert!(err.iter().any(|d| d.severity() == Severity::Error));
    }

    #[test]
    fn formats_all_test_programs_and_examples_idempotently() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();

        let mut files = Vec::new();
        for dir in [
            manifest_dir.join("tests").join("programs"),
            workspace_root.join("examples"),
        ] {
            collect_st_files(&dir, &mut files);
        }
        assert!(!files.is_empty());
        for path in files {
            let text = std::fs::read_to_string(&path).unwrap();
            let rel = path
                .strip_prefix(workspace_root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            assert_idempotent_and_equivalent(&rel, &text);
        }
    }

    fn collect_st_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_st_files(&path, out);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("st"))
            {
                out.push(path);
            }
        }
    }
}

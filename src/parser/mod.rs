//! Parser: shell text to syntax tree.
//!
//! The parser works on a vector of characters and is incremental: `next_unit` returns one
//! complete command line at a time, so that definitions made by earlier lines (aliases, `shopt -s
//! extglob`) take effect on later ones, as in other shells.

pub mod ast;
mod cond;
mod words;

use ast::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

pub type AliasMap = BTreeMap<String, String>;

/// Parses `text` like the body of a here-document: only `$`, backquote and backslash are special.
pub fn heredoc_text(text: &str) -> Word {
    let mut p = Parser::new(text, 1, Options::default());
    p.heredoc_word(text)
}

/// Parses prompt text (after its backslash escapes were decoded) for expansion.
pub fn prompt_text(text: &str) -> Word {
    let mut p = Parser::new(text, 1, Options::default());
    p.prompt_word(text)
}

/// Decodes `$'...'` escapes in `chars`.
pub fn unescape_ansi(chars: &[char]) -> String {
    words::unescape_ansi_c(chars)
}

#[derive(Clone, Copy, Default)]
pub struct Options {
    pub extglob: bool,
    pub expand_aliases: bool,
    pub posix: bool,
    /// Keep the source text of every item (interactive shells show it in job listings).
    pub keep_text: bool,
}

#[derive(Debug, Clone)]
pub struct ParseError {
    pub msg: String,
    pub line: u32,
    /// More input could complete the command (an interactive shell should ask for it).
    pub incomplete: bool,
    /// The source line the error was found on, for the second line of the report.
    pub context: Option<String>,
}

pub type PResult<T> = Result<T, ParseError>;

#[derive(Clone, Copy)]
pub(crate) struct Mark {
    pos: usize,
    line: u32,
}

struct PendingHere {
    doc: Rc<RefCell<Heredoc>>,
}

pub struct Parser {
    pub(crate) s: Vec<char>,
    pub(crate) pos: usize,
    pub(crate) line: u32,
    pub(crate) opts: Options,
    pub(crate) aliases: Rc<AliasMap>,
    alias_active: Vec<(String, usize)>,
    alias_blank_end: Option<usize>,
    heredocs: Vec<PendingHere>,
    pub warnings: Vec<String>,
}

pub(crate) fn is_meta(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | '|' | '&' | ';' | '(' | ')' | '<' | '>'
    )
}
pub(crate) fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}
pub(crate) fn is_name_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic()
}
pub(crate) fn is_name_char(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric()
}
pub fn is_name(s: &str) -> bool {
    let mut it = s.chars();
    matches!(it.next(), Some(c) if is_name_start(c)) && it.all(is_name_char)
}

const RESERVED: &[&str] = &[
    "if", "then", "else", "elif", "fi", "case", "esac", "for", "select", "while", "until", "do",
    "done", "in", "function", "time", "{", "}", "[[", "]]", "!", "coproc",
];

impl Parser {
    pub fn new(text: &str, first_line: u32, opts: Options) -> Parser {
        Parser {
            s: text.chars().collect(),
            pos: 0,
            line: first_line,
            opts,
            aliases: Rc::new(AliasMap::new()),
            alias_active: Vec::new(),
            alias_blank_end: None,
            heredocs: Vec::new(),
            warnings: Vec::new(),
        }
    }

    pub fn set_aliases(&mut self, a: Rc<AliasMap>) {
        self.aliases = a;
    }
    pub fn set_options(&mut self, o: Options) {
        self.opts = o;
    }
    pub fn line(&self) -> u32 {
        self.line
    }
    /// Characters consumed so far.
    pub fn position(&self) -> usize {
        self.pos
    }
    /// The source text between two positions.
    pub fn source_slice(&self, from: usize, to: usize) -> String {
        let to = to.min(self.s.len());
        let from = from.min(to);
        self.s[from..to].iter().collect()
    }

    // ----- character access ----------------------------------------------------------------

    pub(crate) fn peek(&self) -> Option<char> {
        self.s.get(self.pos).copied()
    }
    pub(crate) fn peek_at(&self, n: usize) -> Option<char> {
        self.s.get(self.pos + n).copied()
    }
    pub(crate) fn next(&mut self) -> Option<char> {
        let c = self.s.get(self.pos).copied();
        if let Some(ch) = c {
            self.pos += 1;
            if ch == '\n' {
                self.line += 1;
            }
        }
        c
    }
    pub(crate) fn mark(&self) -> Mark {
        Mark {
            pos: self.pos,
            line: self.line,
        }
    }
    pub(crate) fn reset(&mut self, m: Mark) {
        self.pos = m.pos;
        self.line = m.line;
    }
    pub(crate) fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.next();
            true
        } else {
            false
        }
    }
    pub(crate) fn eat_str(&mut self, t: &str) -> bool {
        let n = t.chars().count();
        if self.s.len() >= self.pos + n
            && self.s[self.pos..self.pos + n].iter().copied().eq(t.chars())
        {
            for _ in 0..n {
                self.next();
            }
            true
        } else {
            false
        }
    }
    pub(crate) fn looking_at(&self, t: &str) -> bool {
        let n = t.chars().count();
        self.s.len() >= self.pos + n && self.s[self.pos..self.pos + n].iter().copied().eq(t.chars())
    }

    // ----- errors --------------------------------------------------------------------------

    pub(crate) fn line_text(&self, at: usize) -> String {
        let at = at.min(self.s.len());
        let mut a = at;
        while a > 0 && self.s[a - 1] != '\n' {
            a -= 1;
        }
        let mut b = at;
        while b < self.s.len() && self.s[b] != '\n' {
            b += 1;
        }
        self.s[a..b].iter().collect()
    }

    pub(crate) fn error(&self, msg: String, incomplete: bool) -> ParseError {
        ParseError {
            msg,
            line: self.line,
            incomplete,
            context: Some(self.line_text(self.pos)),
        }
    }

    pub(crate) fn unexpected_eof(&self) -> ParseError {
        let mut e = self.error("syntax error: unexpected end of file".to_string(), true);
        e.context = None;
        e
    }

    /// An error for the token at the current position.
    pub(crate) fn unexpected(&mut self) -> ParseError {
        self.skip_blank();
        let tok = match self.peek() {
            None => return self.unexpected_eof(),
            Some('\n') => "newline".to_string(),
            Some(_) => {
                if let Some((op, _)) = self.peek_operator() {
                    op.to_string()
                } else {
                    let m = self.mark();
                    let w = self.scan_plain_token();
                    self.reset(m);
                    w
                }
            }
        };
        self.error(
            format!("syntax error near unexpected token `{}'", tok),
            false,
        )
    }

    fn scan_plain_token(&self) -> String {
        let mut i = self.pos;
        let mut out = String::new();
        while i < self.s.len() && !is_meta(self.s[i]) {
            out.push(self.s[i]);
            i += 1;
        }
        out
    }

    // ----- whitespace ----------------------------------------------------------------------

    /// Blanks, line continuations and comments (not newlines).
    pub(crate) fn skip_blank(&mut self) {
        loop {
            match self.peek() {
                Some(' ') | Some('\t') => {
                    self.next();
                }
                Some('\\') if self.peek_at(1) == Some('\n') => {
                    self.next();
                    self.next();
                }
                Some('#') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.next();
                    }
                }
                _ => break,
            }
        }
    }

    /// Blanks, comments and newlines; heredoc bodies are read as newlines go by.
    pub(crate) fn skip_newlines(&mut self) {
        loop {
            self.skip_blank();
            if self.peek() == Some('\n') {
                self.next();
                self.read_heredocs();
            } else {
                break;
            }
        }
    }

    // ----- operators -----------------------------------------------------------------------

    pub(crate) fn peek_operator(&self) -> Option<(&'static str, usize)> {
        const OPS: &[&str] = &[
            "&>>", ";;&", "<<<", "<<-", "&&", "||", ";;", ";&", "|&", "&>", "<<", "<&", "<>", ">>",
            ">&", ">|", "|", "&", ";", "(", ")", "<", ">",
        ];
        for op in OPS {
            if self.looking_at(op) {
                return Some((op, op.len()));
            }
        }
        None
    }

    // ----- reserved words ------------------------------------------------------------------

    /// The reserved word at the current position, if the next word is exactly one.
    pub(crate) fn peek_reserved(&self) -> Option<&'static str> {
        let mut i = self.pos;
        let mut w = String::new();
        while i < self.s.len() {
            let c = self.s[i];
            if is_meta(c) {
                break;
            }
            if matches!(c, '\'' | '"' | '\\' | '$' | '`') {
                return None;
            }
            w.push(c);
            i += 1;
        }
        RESERVED.iter().find(|r| **r == w).copied()
    }

    fn expect_reserved(&mut self, kw: &str) -> PResult<()> {
        self.skip_newlines();
        if self.peek_reserved() == Some(RESERVED.iter().find(|r| **r == kw).copied().unwrap_or(""))
        {
            for _ in 0..kw.chars().count() {
                self.next();
            }
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    // ----- units and lists -----------------------------------------------------------------

    /// The next complete command line, or `None` at the end of the text.
    pub fn next_unit(&mut self) -> PResult<Option<(List, u32)>> {
        loop {
            self.skip_newlines();
            if self.peek().is_none() {
                return Ok(None);
            }
            let line = self.line;
            let list = self.parse_list(true)?;
            // whatever stopped the list must be the end of the line
            self.skip_blank();
            match self.peek() {
                None => {}
                Some('\n') => {
                    self.next();
                    self.read_heredocs();
                }
                Some(_) => return Err(self.unexpected()),
            }
            if list.items.is_empty() {
                continue;
            }
            return Ok(Some((list, line)));
        }
    }

    fn at_list_end(&mut self) -> bool {
        match self.peek() {
            None => true,
            Some(')') => true,
            Some(';') => self.peek_at(1) == Some(';') || self.peek_at(1) == Some('&'),
            Some(_) => matches!(
                self.peek_reserved(),
                Some("then" | "else" | "elif" | "fi" | "do" | "done" | "esac" | "}")
            ),
        }
    }

    /// Commands separated by `;`, `&` and newlines. With `top`, the list ends at the first newline.
    pub(crate) fn parse_list(&mut self, top: bool) -> PResult<List> {
        let mut items = Vec::new();
        loop {
            if top {
                self.skip_blank();
            } else {
                self.skip_newlines();
            }
            if self.peek().is_none() || (top && self.peek() == Some('\n')) {
                break;
            }
            if self.at_list_end() {
                break;
            }
            let line = self.line;
            let text_start = self.pos;
            let and_or = self.parse_and_or()?;
            let text_end = self.pos;
            self.skip_blank();
            let mut bg = false;
            let mut keep = self.opts.keep_text;
            match self.peek() {
                Some('&') if self.peek_at(1) != Some('&') => keep = true,
                _ => {}
            }
            let text: Rc<str> = if keep {
                Rc::from(normalize_text(
                    &self.s[text_start..text_end.max(text_start)],
                ))
            } else {
                Rc::from("")
            };
            match self.peek() {
                Some(';') => {
                    if matches!(self.peek_at(1), Some(';') | Some('&')) {
                        items.push(Item {
                            and_or,
                            bg,
                            line,
                            text,
                        });
                        break;
                    }
                    self.next();
                }
                Some('&') => {
                    if self.peek_at(1) == Some('&') {
                        return Err(self.unexpected());
                    }
                    self.next();
                    bg = true;
                }
                Some('\n') => {
                    items.push(Item {
                        and_or,
                        bg,
                        line,
                        text,
                    });
                    if top {
                        break;
                    }
                    self.next();
                    self.read_heredocs();
                    continue;
                }
                None => {
                    items.push(Item {
                        and_or,
                        bg,
                        line,
                        text,
                    });
                    break;
                }
                Some(_) => {
                    // `)` or a closing reserved word ends the list; anything else is an error
                    if self.peek() == Some(')') || self.at_list_end() {
                        items.push(Item {
                            and_or,
                            bg,
                            line,
                            text,
                        });
                        break;
                    }
                    return Err(self.unexpected());
                }
            }
            items.push(Item {
                and_or,
                bg,
                line,
                text,
            });
        }
        Ok(List { items })
    }

    fn parse_and_or(&mut self) -> PResult<AndOr> {
        let first = self.parse_pipeline()?;
        let mut rest = Vec::new();
        loop {
            self.skip_blank();
            let and = if self.looking_at("&&") {
                true
            } else if self.looking_at("||") {
                false
            } else {
                break;
            };
            self.next();
            self.next();
            self.skip_newlines();
            if self.peek().is_none() {
                return Err(self.unexpected_eof());
            }
            rest.push((and, self.parse_pipeline()?));
        }
        Ok(AndOr { first, rest })
    }

    fn parse_pipeline(&mut self) -> PResult<Pipeline> {
        let mut negate = false;
        let mut time = None;
        self.skip_blank();
        loop {
            match self.peek_reserved() {
                Some("time") if time.is_none() => {
                    for _ in 0..4 {
                        self.next();
                    }
                    self.skip_blank();
                    let mut posix = false;
                    if self.looking_at("-p") && self.peek_at(2).is_none_or(is_meta) {
                        self.next();
                        self.next();
                        posix = true;
                    }
                    if self.looking_at("--") && self.peek_at(2).is_none_or(is_meta) {
                        self.next();
                        self.next();
                    }
                    time = Some(posix);
                    self.skip_blank();
                }
                Some("!") => {
                    self.next();
                    negate = !negate;
                    self.skip_blank();
                }
                _ => break,
            }
        }
        let mut cmds = Vec::new();
        let mut err_pipe = Vec::new();
        if time.is_some()
            && (self.peek().is_none() || self.peek() == Some('\n') || self.peek() == Some(';'))
        {
            // a bare `time`
            let cmd = Command {
                kind: Kind::Simple(Simple::default()),
                redirs: Vec::new(),
                line: self.line,
            };
            return Ok(Pipeline {
                cmds: vec![Rc::new(cmd)],
                err_pipe,
                negate,
                time,
            });
        }
        cmds.push(Rc::new(self.parse_command()?));
        loop {
            self.skip_blank();
            if self.peek() == Some('|') && self.peek_at(1) != Some('|') {
                self.next();
                let err = self.eat('&');
                self.skip_newlines();
                if self.peek().is_none() {
                    return Err(self.unexpected_eof());
                }
                err_pipe.push(err);
                cmds.push(Rc::new(self.parse_command()?));
            } else {
                break;
            }
        }
        Ok(Pipeline {
            cmds,
            err_pipe,
            negate,
            time,
        })
    }

    // ----- aliases -------------------------------------------------------------------------

    fn release_aliases(&mut self) {
        while let Some((_, end)) = self.alias_active.last() {
            if self.pos >= *end {
                self.alias_active.pop();
            } else {
                break;
            }
        }
    }

    /// Replaces the alias at the current position by its value. True if a replacement was made.
    pub(crate) fn expand_alias_here(&mut self) -> bool {
        if !self.opts.expand_aliases || self.aliases.is_empty() {
            return false;
        }
        self.release_aliases();
        let start = self.pos;
        let mut i = start;
        let mut name = String::new();
        while i < self.s.len() {
            let c = self.s[i];
            if is_meta(c) || matches!(c, '\'' | '"' | '\\' | '$' | '`' | '/' | '=') {
                break;
            }
            name.push(c);
            i += 1;
        }
        if name.is_empty() || self.alias_active.iter().any(|(n, _)| *n == name) {
            return false;
        }
        let Some(value) = self.aliases.get(&name).cloned() else {
            return false;
        };
        let value_chars: Vec<char> = value.chars().collect();
        let delta = value_chars.len() as isize - (i - start) as isize;
        self.s.splice(start..i, value_chars.iter().copied());
        for (_, end) in self.alias_active.iter_mut() {
            *end = (*end as isize + delta) as usize;
        }
        let end = start + value_chars.len();
        self.alias_active.push((name, end));
        self.alias_blank_end = if value_chars.last().is_some_and(|c| is_blank(*c)) {
            Some(end)
        } else {
            None
        };
        true
    }

    // ----- commands ------------------------------------------------------------------------

    pub(crate) fn parse_command(&mut self) -> PResult<Command> {
        self.skip_blank();
        // aliases may expand to reserved words, so they are tried first
        let mut guard = 0;
        while self.expand_alias_here() && guard < 64 {
            self.skip_blank();
            guard += 1;
        }
        let line = self.line;
        let kind = match self.peek() {
            None => return Err(self.unexpected_eof()),
            Some('(') => {
                if self.peek_at(1) == Some('(') {
                    if let Some(k) = self.try_arith_command()? {
                        return self.finish_compound(k, line);
                    }
                }
                self.next();
                let body = self.parse_list(false)?;
                self.skip_newlines();
                if !self.eat(')') {
                    return Err(if self.peek().is_none() {
                        self.unexpected_eof()
                    } else {
                        self.unexpected()
                    });
                }
                Kind::Subshell(body)
            }
            Some(_) => match self.peek_reserved() {
                Some("if") => self.parse_if()?,
                Some("while") => self.parse_while(false)?,
                Some("until") => self.parse_while(true)?,
                Some("for") => self.parse_for(false)?,
                Some("select") => self.parse_for(true)?,
                Some("case") => self.parse_case()?,
                Some("{") => {
                    self.next();
                    let body = self.parse_list(false)?;
                    self.expect_reserved("}")?;
                    Kind::Group(body)
                }
                Some("[[") => {
                    for _ in 0..2 {
                        self.next();
                    }
                    Kind::Cond(self.parse_cond()?)
                }
                Some("function") => self.parse_function_keyword()?,
                Some("coproc") => self.parse_coproc()?,
                Some(_) => return Err(self.unexpected()),
                None => {
                    if let Some(k) = self.try_function_def()? {
                        k
                    } else {
                        return self.parse_simple();
                    }
                }
            },
        };
        self.finish_compound(kind, line)
    }

    fn finish_compound(&mut self, kind: Kind, line: u32) -> PResult<Command> {
        let mut redirs = Vec::new();
        loop {
            self.skip_blank();
            match self.try_redirect()? {
                Some(r) => redirs.push(r),
                None => break,
            }
        }
        Ok(Command { kind, redirs, line })
    }

    fn parse_if(&mut self) -> PResult<Kind> {
        self.next();
        self.next();
        let mut arms = Vec::new();
        let mut otherwise = None;
        loop {
            let cond = self.parse_list(false)?;
            if cond.items.is_empty() {
                return Err(self.unexpected());
            }
            self.expect_reserved("then")?;
            let body = self.parse_list(false)?;
            if body.items.is_empty() {
                return Err(self.unexpected());
            }
            arms.push((cond, body));
            self.skip_newlines();
            match self.peek_reserved() {
                Some("elif") => {
                    for _ in 0..4 {
                        self.next();
                    }
                }
                Some("else") => {
                    for _ in 0..4 {
                        self.next();
                    }
                    let b = self.parse_list(false)?;
                    if b.items.is_empty() {
                        return Err(self.unexpected());
                    }
                    otherwise = Some(b);
                    self.expect_reserved("fi")?;
                    break;
                }
                Some("fi") => {
                    self.next();
                    self.next();
                    break;
                }
                _ => return Err(self.unexpected()),
            }
        }
        Ok(Kind::If { arms, otherwise })
    }

    fn parse_while(&mut self, until: bool) -> PResult<Kind> {
        // "while" and "until" are both five characters long
        for _ in 0..5 {
            self.next();
        }
        let cond = self.parse_list(false)?;
        if cond.items.is_empty() {
            return Err(self.unexpected());
        }
        self.expect_reserved("do")?;
        let body = self.parse_list(false)?;
        if body.items.is_empty() {
            return Err(self.unexpected());
        }
        self.expect_reserved("done")?;
        Ok(Kind::While { cond, body, until })
    }

    fn parse_for(&mut self, select: bool) -> PResult<Kind> {
        for _ in 0..if select { 6 } else { 3 } {
            self.next();
        }
        self.skip_blank();
        if !select && self.looking_at("((") {
            return self.parse_arith_for();
        }
        // the variable name
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if is_meta(c) || c == '\'' || c == '"' {
                break;
            }
            name.push(c);
            self.next();
        }
        if name.is_empty() {
            return Err(self.unexpected());
        }
        if !is_name(&name) {
            return Err(self.error(format!("`{}': not a valid identifier", name), false));
        }
        self.skip_newlines();
        let mut words = None;
        if self.peek_reserved() == Some("in") {
            self.next();
            self.next();
            let mut list = Vec::new();
            loop {
                self.skip_blank();
                match self.peek() {
                    None => return Err(self.unexpected_eof()),
                    Some('\n') | Some(';') => break,
                    _ => {}
                }
                match self.read_word()? {
                    Some(w) => list.push(w),
                    None => return Err(self.unexpected()),
                }
            }
            words = Some(list);
        }
        self.skip_blank();
        if self.peek() == Some(';') {
            self.next();
        }
        self.expect_reserved("do")?;
        let body = self.parse_list(false)?;
        if body.items.is_empty() {
            return Err(self.unexpected());
        }
        self.expect_reserved("done")?;
        Ok(if select {
            Kind::Select {
                var: name,
                words,
                body,
            }
        } else {
            Kind::For {
                var: name,
                words,
                body,
            }
        })
    }

    fn parse_arith_for(&mut self) -> PResult<Kind> {
        self.next();
        self.next();
        let mut parts: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut depth = 0;
        loop {
            match self.next() {
                None => return Err(self.unexpected_eof()),
                Some('(') => {
                    depth += 1;
                    cur.push('(');
                }
                Some(')') => {
                    if depth == 0 {
                        if self.eat(')') {
                            parts.push(std::mem::take(&mut cur));
                            break;
                        }
                        return Err(self.unexpected());
                    }
                    depth -= 1;
                    cur.push(')');
                }
                Some(';') if depth == 0 => parts.push(std::mem::take(&mut cur)),
                Some(c) => cur.push(c),
            }
        }
        if parts.len() != 3 {
            return Err(self.error(
                "syntax error: arithmetic expression required".to_string(),
                false,
            ));
        }
        self.skip_blank();
        if self.peek() == Some(';') {
            self.next();
        }
        self.expect_reserved("do")?;
        let body = self.parse_list(false)?;
        self.expect_reserved("done")?;
        let w = |p: &mut Parser, t: &str| p.text_word(t);
        Ok(Kind::ArithFor {
            init: w(self, &parts[0]),
            cond: w(self, &parts[1]),
            step: w(self, &parts[2]),
            body,
        })
    }

    fn parse_case(&mut self) -> PResult<Kind> {
        for _ in 0..4 {
            self.next();
        }
        self.skip_blank();
        let word = match self.read_word()? {
            Some(w) => w,
            None => return Err(self.unexpected()),
        };
        self.skip_newlines();
        if self.peek_reserved() != Some("in") {
            return Err(self.unexpected());
        }
        self.next();
        self.next();
        let mut arms = Vec::new();
        loop {
            self.skip_newlines();
            if self.peek().is_none() {
                return Err(self.unexpected_eof());
            }
            if self.peek_reserved() == Some("esac") {
                for _ in 0..4 {
                    self.next();
                }
                break;
            }
            self.eat('(');
            let mut pats = Vec::new();
            loop {
                self.skip_blank();
                match self.read_word()? {
                    Some(w) => pats.push(w),
                    None => return Err(self.unexpected()),
                }
                self.skip_blank();
                if self.eat('|') {
                    continue;
                }
                break;
            }
            if !self.eat(')') {
                return Err(self.unexpected());
            }
            let body = self.parse_list(false)?;
            self.skip_blank();
            let end = if self.eat_str(";;&") {
                CaseEnd::Test
            } else if self.eat_str(";;") {
                CaseEnd::Break
            } else if self.eat_str(";&") {
                CaseEnd::Fall
            } else {
                // the last arm may omit its terminator before `esac`
                self.skip_newlines();
                if self.peek_reserved() == Some("esac") {
                    arms.push(CaseArm {
                        pats,
                        body,
                        end: CaseEnd::Break,
                    });
                    continue;
                }
                return Err(if self.peek().is_none() {
                    self.unexpected_eof()
                } else {
                    self.unexpected()
                });
            };
            arms.push(CaseArm { pats, body, end });
        }
        Ok(Kind::Case { word, arms })
    }

    fn try_arith_command(&mut self) -> PResult<Option<Kind>> {
        let m = self.mark();
        self.next();
        self.next();
        let mut text = String::new();
        let mut depth = 0;
        loop {
            match self.next() {
                None => {
                    self.reset(m);
                    return Ok(None);
                }
                Some('(') => {
                    depth += 1;
                    text.push('(');
                }
                Some(')') => {
                    if depth == 0 {
                        if self.eat(')') {
                            break;
                        }
                        // `( (cmd) )`: a subshell inside a subshell
                        self.reset(m);
                        return Ok(None);
                    }
                    depth -= 1;
                    text.push(')');
                }
                Some(c) => text.push(c),
            }
        }
        let w = self.text_word(&text);
        Ok(Some(Kind::Arith(w)))
    }

    fn parse_function_keyword(&mut self) -> PResult<Kind> {
        for _ in 0..8 {
            self.next();
        }
        self.skip_blank();
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if is_meta(c) {
                break;
            }
            name.push(c);
            self.next();
        }
        if name.is_empty() {
            return Err(self.unexpected());
        }
        self.skip_blank();
        if self.eat('(') {
            self.skip_blank();
            if !self.eat(')') {
                return Err(self.unexpected());
            }
        }
        self.skip_newlines();
        let body = self.parse_command()?;
        if !matches!(
            body.kind,
            Kind::Group(_)
                | Kind::Subshell(_)
                | Kind::If { .. }
                | Kind::While { .. }
                | Kind::For { .. }
                | Kind::ArithFor { .. }
                | Kind::Case { .. }
                | Kind::Select { .. }
                | Kind::Cond(_)
                | Kind::Arith(_)
        ) {
            return Err(self.unexpected());
        }
        Ok(Kind::Function {
            name,
            body: Rc::new(body),
        })
    }

    fn try_function_def(&mut self) -> PResult<Option<Kind>> {
        let m = self.mark();
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if is_meta(c) || matches!(c, '\'' | '"' | '\\' | '$' | '`' | '=') {
                break;
            }
            name.push(c);
            self.next();
        }
        if name.is_empty() {
            self.reset(m);
            return Ok(None);
        }
        self.skip_blank();
        if self.peek() != Some('(') {
            self.reset(m);
            return Ok(None);
        }
        self.next();
        self.skip_blank();
        if !self.eat(')') {
            self.reset(m);
            return Err(self.unexpected_after_open());
        }
        self.skip_newlines();
        let body = self.parse_command()?;
        if !matches!(
            body.kind,
            Kind::Group(_)
                | Kind::Subshell(_)
                | Kind::If { .. }
                | Kind::While { .. }
                | Kind::For { .. }
                | Kind::ArithFor { .. }
                | Kind::Case { .. }
                | Kind::Select { .. }
                | Kind::Cond(_)
                | Kind::Arith(_)
        ) {
            return Err(self.error(
                "syntax error near unexpected token `newline'".to_string(),
                false,
            ));
        }
        Ok(Some(Kind::Function {
            name,
            body: Rc::new(body),
        }))
    }

    fn unexpected_after_open(&mut self) -> ParseError {
        // `word (` that is not a function definition
        let mut e = self.error("syntax error near unexpected token `('".to_string(), false);
        e.context = Some(self.line_text(self.pos));
        e
    }

    fn parse_coproc(&mut self) -> PResult<Kind> {
        for _ in 0..6 {
            self.next();
        }
        self.skip_blank();
        let mut name = None;
        // `coproc NAME { ...; }` names the coprocess; a simple command is not named
        let m = self.mark();
        let mut w = String::new();
        while let Some(c) = self.peek() {
            if is_meta(c) || matches!(c, '\'' | '"' | '\\' | '$' | '`') {
                break;
            }
            w.push(c);
            self.next();
        }
        self.skip_blank();
        if is_name(&w)
            && !RESERVED.contains(&w.as_str())
            && (self.peek() == Some('{') || self.peek() == Some('('))
        {
            name = Some(w);
        } else {
            self.reset(m);
        }
        let body = self.parse_command()?;
        Ok(Kind::Coproc {
            name,
            body: Rc::new(body),
        })
    }

    // ----- simple commands -----------------------------------------------------------------

    fn parse_simple(&mut self) -> PResult<Command> {
        let line = self.line;
        let mut simple = Simple::default();
        let mut redirs = Vec::new();
        loop {
            self.skip_blank();
            if let Some(r) = self.try_redirect()? {
                redirs.push(r);
                continue;
            }
            match self.peek() {
                None | Some('\n') | Some('|') | Some('&') | Some(';') | Some(')') => break,
                Some('(') => {
                    if simple.args.is_empty() && simple.assigns.is_empty() && redirs.is_empty() {
                        return Err(self.unexpected());
                    }
                    return Err(self.unexpected());
                }
                _ => {}
            }
            if simple.args.is_empty() {
                if let Some(a) = self.try_assignment()? {
                    simple.assigns.push(a);
                    continue;
                }
            } else if simple.decl {
                if let Some(a) = self.try_assignment()? {
                    simple.args.push(Arg::Assign(a));
                    continue;
                }
            }
            if !simple.args.is_empty() {
                if let Some(end) = self.alias_blank_end {
                    if self.pos >= end {
                        self.alias_blank_end = None;
                        if self.expand_alias_here() {
                            continue;
                        }
                    }
                }
            } else if !simple.assigns.is_empty() {
                // an alias may follow assignments
                if self.expand_alias_here() {
                    continue;
                }
            }
            let Some(word) = self.read_word()? else {
                return Err(self.unexpected());
            };
            if simple.args.is_empty() {
                if let Some(t) = word.as_literal() {
                    if matches!(t, "declare" | "typeset" | "local" | "export" | "readonly") {
                        simple.decl = true;
                    }
                }
            } else if simple.args.len() == 1 && !simple.decl {
                // `command declare ...` and `builtin declare ...`
                if let (Some(Arg::Word(first)), Some(t)) = (simple.args.first(), word.as_literal())
                {
                    if matches!(first.as_literal(), Some("command" | "builtin"))
                        && matches!(t, "declare" | "typeset" | "local" | "export" | "readonly")
                    {
                        simple.decl = true;
                    }
                }
            }
            simple.args.push(Arg::Word(word));
        }
        if simple.args.is_empty() && simple.assigns.is_empty() && redirs.is_empty() {
            return Err(self.unexpected());
        }
        Ok(Command {
            kind: Kind::Simple(simple),
            redirs,
            line,
        })
    }

    fn try_assignment(&mut self) -> PResult<Option<Assign>> {
        let m = self.mark();
        if !self.peek().is_some_and(is_name_start) {
            return Ok(None);
        }
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if is_name_char(c) {
                name.push(c);
                self.next();
            } else {
                break;
            }
        }
        let mut sub = None;
        if self.peek() == Some('[') {
            match self.read_subscript_text() {
                Some(t) => sub = Some(Rc::new(self.text_word(&t))),
                None => {
                    self.reset(m);
                    return Ok(None);
                }
            }
        }
        let append;
        if self.peek() == Some('+') && self.peek_at(1) == Some('=') {
            append = true;
            self.next();
            self.next();
        } else if self.peek() == Some('=') {
            append = false;
            self.next();
        } else {
            self.reset(m);
            return Ok(None);
        }
        if self.peek() == Some('(') && sub.is_none() {
            self.next();
            let elems = self.parse_array_literal()?;
            return Ok(Some(Assign {
                name,
                sub,
                append,
                value: AssignVal::Array(elems),
            }));
        }
        let segs = self.read_segs(words::Ctx::word(true, true))?;
        Ok(Some(Assign {
            name,
            sub,
            append,
            value: AssignVal::Scalar(Word { segs }),
        }))
    }

    /// The text between `[` and the matching `]` (the cursor is on `[`).
    pub(crate) fn read_subscript_text(&mut self) -> Option<String> {
        let m = self.mark();
        self.next();
        let mut depth = 1;
        let mut text = String::new();
        while let Some(c) = self.next() {
            match c {
                '[' => {
                    depth += 1;
                    text.push(c);
                }
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(text);
                    }
                    text.push(c);
                }
                '\\' => {
                    text.push(c);
                    if let Some(n) = self.next() {
                        text.push(n);
                    }
                }
                '\'' | '"' => {
                    text.push(c);
                    while let Some(d) = self.next() {
                        text.push(d);
                        if d == c {
                            break;
                        }
                        if d == '\\' && c == '"' {
                            if let Some(n) = self.next() {
                                text.push(n);
                            }
                        }
                    }
                }
                '\n' => break,
                _ => text.push(c),
            }
        }
        self.reset(m);
        None
    }

    fn parse_array_literal(&mut self) -> PResult<Vec<ArrayElem>> {
        let mut elems = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek() {
                None => return Err(self.unexpected_eof()),
                Some(')') => {
                    self.next();
                    break;
                }
                _ => {}
            }
            let mut key = None;
            let mut append = false;
            if self.peek() == Some('[') {
                let m = self.mark();
                if let Some(t) = self.read_subscript_text() {
                    if self.peek() == Some('=')
                        || (self.peek() == Some('+') && self.peek_at(1) == Some('='))
                    {
                        if self.eat('+') {
                            append = true;
                        }
                        self.next();
                        key = Some(self.text_word(&t));
                    } else {
                        self.reset(m);
                    }
                } else {
                    self.reset(m);
                }
            }
            let segs = self.read_segs(words::Ctx::word(false, false))?;
            if segs.is_empty() && key.is_none() {
                return Err(self.unexpected());
            }
            elems.push(ArrayElem {
                key,
                val: Word { segs },
                append,
            });
        }
        Ok(elems)
    }

    // ----- redirections --------------------------------------------------------------------

    pub(crate) fn try_redirect(&mut self) -> PResult<Option<Redir>> {
        let m = self.mark();
        let line = self.line;
        let mut fd = RFd::Default;
        // `{var}>file`
        if self.peek() == Some('{') {
            let mut i = 1;
            let mut name = String::new();
            while let Some(c) = self.peek_at(i) {
                if is_name_char(c) {
                    name.push(c);
                    i += 1;
                } else {
                    break;
                }
            }
            if !name.is_empty()
                && is_name(&name)
                && self.peek_at(i) == Some('}')
                && matches!(self.peek_at(i + 1), Some('<') | Some('>'))
                && !(self.peek_at(i + 2) == Some('('))
            {
                for _ in 0..=i {
                    self.next();
                }
                fd = RFd::Var(name);
            }
        } else if self.peek().is_some_and(|c| c.is_ascii_digit()) {
            let mut i = 0;
            let mut n: i64 = 0;
            while let Some(c) = self.peek_at(i) {
                if c.is_ascii_digit() {
                    n = (n * 10 + c.to_digit(10).unwrap() as i64).min(i32::MAX as i64);
                    i += 1;
                } else {
                    break;
                }
            }
            if matches!(self.peek_at(i), Some('<') | Some('>')) && self.peek_at(i + 1) != Some('(')
            {
                for _ in 0..i {
                    self.next();
                }
                fd = RFd::Num(n as i32);
            }
        }
        let Some((op, len)) = self.peek_operator() else {
            self.reset(m);
            return Ok(None);
        };
        let is_redir = matches!(
            op,
            "<" | ">" | ">>" | ">|" | "<>" | "<&" | ">&" | "&>" | "&>>" | "<<" | "<<-" | "<<<"
        );
        if !is_redir || (matches!(op, "<" | ">") && self.peek_at(1) == Some('(')) {
            self.reset(m);
            return Ok(None);
        }
        if matches!(op, "&>" | "&>>") && !matches!(fd, RFd::Default) {
            self.reset(m);
            return Ok(None);
        }
        for _ in 0..len {
            self.next();
        }
        self.skip_blank();
        if op == "<<" || op == "<<-" {
            return self.parse_heredoc_operator(fd, op == "<<-", line).map(Some);
        }
        let target = match self.read_word()? {
            Some(w) => w,
            None => {
                return Err(self.unexpected());
            }
        };
        let kind = match op {
            "<" => RKind::In(target),
            ">" => RKind::Out(target),
            ">>" => RKind::Append(target),
            ">|" => RKind::Clobber(target),
            "<>" => RKind::InOut(target),
            "<&" => RKind::DupIn(target),
            ">&" => RKind::DupOut(target),
            "&>" => RKind::OutErr(target),
            "&>>" => RKind::AppendErr(target),
            "<<<" => RKind::HereStr(target),
            _ => unreachable!(),
        };
        Ok(Some(Redir { fd, kind, line }))
    }

    fn parse_heredoc_operator(&mut self, fd: RFd, strip: bool, line: u32) -> PResult<Redir> {
        let Some(word) = self.read_word()? else {
            return Err(self.unexpected());
        };
        let quoted = word.segs.iter().any(|s| !matches!(s, Seg::Lit(_)));
        let delim = word_text_for_delimiter(&word);
        let doc = Rc::new(RefCell::new(Heredoc {
            delim,
            quoted,
            strip,
            body: Word::default(),
        }));
        self.heredocs.push(PendingHere { doc: doc.clone() });
        Ok(Redir {
            fd,
            kind: RKind::Here(doc),
            line,
        })
    }

    /// Reads the bodies of the here-documents announced on the line that just ended.
    pub(crate) fn read_heredocs(&mut self) {
        if self.heredocs.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.heredocs);
        for p in pending {
            let (delim, quoted, strip) = {
                let d = p.doc.borrow();
                (d.delim.clone(), d.quoted, d.strip)
            };
            let mut body = String::new();
            let mut found = false;
            let start_line = self.line;
            while self.pos < self.s.len() {
                let mut line = String::new();
                while let Some(c) = self.peek() {
                    if c == '\n' {
                        break;
                    }
                    line.push(c);
                    self.next();
                }
                let had_nl = self.eat('\n');
                let cmp: &str = if strip {
                    line.trim_start_matches('\t')
                } else {
                    &line
                };
                if cmp == delim {
                    found = true;
                    break;
                }
                if strip {
                    body.push_str(line.trim_start_matches('\t'));
                } else {
                    body.push_str(&line);
                }
                if had_nl {
                    body.push('\n');
                }
            }
            if !found {
                self.warnings.push(format!(
                    "warning: here-document at line {} delimited by end-of-file (wanted `{}')",
                    start_line, delim
                ));
            }
            let word = if quoted {
                Word {
                    segs: if body.is_empty() {
                        Vec::new()
                    } else {
                        vec![Seg::Quoted(body)]
                    },
                }
            } else {
                self.heredoc_word(&body)
            };
            p.doc.borrow_mut().body = word;
        }
    }
}

/// Source text with runs of blanks outside quotes collapsed, as shown in job listings.
fn normalize_text(chars: &[char]) -> String {
    let mut out = String::new();
    let mut quote: Option<char> = None;
    let mut prev_blank = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) => {
                out.push(c);
                if c == '\\' && q == '"' && i + 1 < chars.len() {
                    i += 1;
                    out.push(chars[i]);
                } else if c == q {
                    quote = None;
                }
            }
            None => {
                if c == ' ' || c == '\t' || c == '\n' {
                    if !prev_blank && !out.is_empty() {
                        out.push(' ');
                    }
                    prev_blank = true;
                } else {
                    prev_blank = false;
                    if c == '\'' || c == '"' {
                        quote = Some(c);
                    }
                    out.push(c);
                    if c == '\\' && i + 1 < chars.len() {
                        i += 1;
                        out.push(chars[i]);
                    }
                }
            }
        }
        i += 1;
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// The delimiter of a here-document: the word with its quotes removed.
fn word_text_for_delimiter(w: &Word) -> String {
    let mut out = String::new();
    for s in &w.segs {
        match s {
            Seg::Lit(t) | Seg::Quoted(t) => out.push_str(t),
            Seg::Dq(v) => {
                for x in v {
                    if let Seg::Quoted(t) | Seg::Lit(t) = x {
                        out.push_str(t);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> Options {
        Options {
            extglob: true,
            expand_aliases: false,
            posix: false,
            keep_text: false,
        }
    }

    fn units(text: &str) -> Result<usize, ParseError> {
        let mut p = Parser::new(text, 1, opts());
        let mut n = 0;
        while p.next_unit()?.is_some() {
            n += 1;
        }
        Ok(n)
    }

    #[test]
    fn simple_and_lists() {
        assert_eq!(units("echo hi\necho there\n").unwrap(), 2);
        assert_eq!(units("a; b; c").unwrap(), 1);
        assert_eq!(units("a && b || c &\n").unwrap(), 1);
    }

    #[test]
    fn compounds() {
        assert_eq!(
            units("if a; then b; elif c; then d; else e; fi").unwrap(),
            1
        );
        assert_eq!(units("for i in 1 2 3; do echo $i; done").unwrap(), 1);
        assert_eq!(units("while true; do break; done").unwrap(), 1);
        assert_eq!(
            units("case x in a|b) echo 1;; *) echo 2;; esac").unwrap(),
            1
        );
        assert_eq!(units("f() { echo hi; }\nf").unwrap(), 2);
        assert_eq!(units("[[ -n $x && $y == z* ]]").unwrap(), 1);
        assert_eq!(units("(( x = 1 + 2 ))").unwrap(), 1);
        assert_eq!(units("for ((i=0;i<3;i++)); do :; done").unwrap(), 1);
    }

    #[test]
    fn heredoc() {
        let mut p = Parser::new("cat <<EOF\nhello $x\nEOF\necho after\n", 1, opts());
        assert!(p.next_unit().unwrap().is_some());
        assert!(p.next_unit().unwrap().is_some());
        assert!(p.next_unit().unwrap().is_none());
    }

    #[test]
    fn errors() {
        let e = units("if true; then\n").unwrap_err();
        assert!(e.incomplete);
        let e = units("echo )").unwrap_err();
        assert!(e.msg.contains("`)'"), "{}", e.msg);
        let e = units("fi").unwrap_err();
        assert!(e.msg.contains("`fi'"), "{}", e.msg);
    }

    #[test]
    fn expansions_parse() {
        assert_eq!(
            units("echo ${x:-a b} $(echo hi) $((1+2)) `date` \"$@\" '$x' $'a\\n'").unwrap(),
            1
        );
        assert_eq!(units("a=(1 2 [5]=x) b+=c arr[2]=3 cmd").unwrap(), 1);
    }
}

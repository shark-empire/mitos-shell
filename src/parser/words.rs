//! Words: quoting, `$` expansions, parameter expansion syntax.

use super::ast::*;
use super::*;

/// How the characters of a word are read.
#[derive(Clone, Copy)]
pub(crate) struct Ctx<'a> {
    /// Blanks and operators end the word.
    pub meta_break: bool,
    /// `'` starts single-quoted text.
    pub squote: bool,
    /// `"` starts a double-quoted string.
    pub dquote: bool,
    /// An unescaped `"` ends the text (inside a double-quoted string).
    pub end_dq: bool,
    /// Backslash quotes any character; otherwise only `$`, `` ` ``, `\`, newline (and `"`).
    pub bs_all: bool,
    /// In the restricted mode, `\"` is an escape.
    pub bs_dq: bool,
    /// Literal text is quoted (double-quoted strings and here-documents).
    pub quoted_text: bool,
    pub stops: &'a [char],
    pub esc_extra: &'a [char],
    pub tilde: bool,
    /// `~` is also expanded after `:`.
    pub assign: bool,
    /// Regular expression operand: parentheses nest and blanks only end the word outside them.
    pub parens: bool,
}

impl Ctx<'static> {
    pub fn word(tilde: bool, assign: bool) -> Ctx<'static> {
        Ctx {
            meta_break: true,
            squote: true,
            dquote: true,
            end_dq: false,
            bs_all: true,
            bs_dq: false,
            quoted_text: false,
            stops: &[],
            esc_extra: &[],
            tilde,
            assign,
            parens: false,
        }
    }
    pub fn dq() -> Ctx<'static> {
        Ctx {
            meta_break: false,
            squote: false,
            dquote: false,
            end_dq: true,
            bs_all: false,
            bs_dq: true,
            quoted_text: true,
            stops: &[],
            esc_extra: &[],
            tilde: false,
            assign: false,
            parens: false,
        }
    }
    pub fn heredoc() -> Ctx<'static> {
        Ctx {
            meta_break: false,
            squote: false,
            dquote: false,
            end_dq: false,
            bs_all: false,
            bs_dq: false,
            quoted_text: true,
            stops: &[],
            esc_extra: &[],
            tilde: false,
            assign: false,
            parens: false,
        }
    }
    /// Arithmetic expressions and subscripts.
    pub fn text() -> Ctx<'static> {
        Ctx {
            meta_break: false,
            squote: true,
            dquote: true,
            end_dq: false,
            bs_all: true,
            bs_dq: false,
            quoted_text: false,
            stops: &[],
            esc_extra: &[],
            tilde: false,
            assign: false,
            parens: false,
        }
    }
    pub fn regex() -> Ctx<'static> {
        Ctx {
            meta_break: false,
            parens: true,
            ..Ctx::word(false, false)
        }
    }
}

fn push_quoted(segs: &mut Vec<Seg>, text: &str) {
    if let Some(Seg::Quoted(prev)) = segs.last_mut() {
        prev.push_str(text);
    } else {
        segs.push(Seg::Quoted(text.to_string()));
    }
}

fn flush(segs: &mut Vec<Seg>, lit: &mut String, quoted: bool) {
    if !lit.is_empty() {
        if quoted {
            push_quoted(segs, lit);
        } else if let Some(Seg::Lit(prev)) = segs.last_mut() {
            prev.push_str(lit);
        } else {
            segs.push(Seg::Lit(lit.clone()));
        }
        lit.clear();
    }
}

impl Parser {
    /// One word, or `None` when the next token is an operator or the end of the text.
    pub(crate) fn read_word(&mut self) -> PResult<Option<Word>> {
        match self.peek() {
            None => return Ok(None),
            Some(c) if is_meta(c) && !((c == '<' || c == '>') && self.peek_at(1) == Some('(')) => {
                return Ok(None);
            }
            _ => {}
        }
        let segs = self.read_segs(Ctx::word(true, false))?;
        if segs.is_empty() {
            return Ok(None);
        }
        Ok(Some(Word { segs }))
    }

    pub(crate) fn read_regex_word(&mut self) -> PResult<Option<Word>> {
        self.skip_blank();
        let segs = self.read_segs(Ctx::regex())?;
        if segs.is_empty() {
            return Ok(None);
        }
        Ok(Some(Word { segs }))
    }

    /// A word made from text that was already extracted (arithmetic, subscripts).
    pub(crate) fn text_word(&mut self, text: &str) -> Word {
        let mut sub = Parser::new(text, self.line, self.opts);
        sub.aliases = self.aliases.clone();
        match sub.read_segs(Ctx::text()) {
            Ok(segs) => Word { segs },
            Err(_) => Word {
                segs: vec![Seg::Quoted(text.to_string())],
            },
        }
    }

    /// Prompt text: the inside of a double-quoted string in which a bare `"` is ordinary.
    pub(crate) fn prompt_word(&mut self, text: &str) -> Word {
        let mut sub = Parser::new(text, self.line, self.opts);
        let cx = Ctx {
            end_dq: false,
            ..Ctx::dq()
        };
        match sub.read_segs(cx) {
            Ok(segs) => Word { segs },
            Err(_) => Word {
                segs: vec![Seg::Quoted(text.to_string())],
            },
        }
    }

    pub(crate) fn heredoc_word(&mut self, text: &str) -> Word {
        let mut sub = Parser::new(text, self.line, self.opts);
        match sub.read_segs(Ctx::heredoc()) {
            Ok(segs) => Word { segs },
            Err(_) => Word {
                segs: vec![Seg::Quoted(text.to_string())],
            },
        }
    }

    pub(crate) fn read_segs(&mut self, cx: Ctx) -> PResult<Vec<Seg>> {
        let mut segs: Vec<Seg> = Vec::new();
        let mut lit = String::new();
        let mut depth = 0usize;
        let start = self.pos;
        loop {
            let Some(c) = self.peek() else { break };
            if cx.parens {
                match c {
                    '(' => {
                        depth += 1;
                        lit.push(c);
                        self.next();
                        continue;
                    }
                    ')' => {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                        lit.push(c);
                        self.next();
                        continue;
                    }
                    ' ' | '\t' | '\n' => {
                        if depth == 0 {
                            break;
                        }
                        lit.push(c);
                        self.next();
                        continue;
                    }
                    _ => {}
                }
            }
            if cx.stops.contains(&c) {
                break;
            }
            if cx.end_dq && c == '"' {
                break;
            }
            if cx.meta_break && is_meta(c) {
                if (c == '<' || c == '>')
                    && self.peek_at(1) == Some('(')
                    && segs.is_empty()
                    && lit.is_empty()
                {
                    flush(&mut segs, &mut lit, cx.quoted_text);
                    self.next();
                    self.next();
                    let list = self.parse_cmdsub_body()?;
                    segs.push(Seg::Proc(c == '<', list));
                    continue;
                }
                break;
            }
            match c {
                '\\' => {
                    self.next();
                    match self.peek() {
                        None => lit.push('\\'),
                        Some('\n') => {
                            self.next();
                        }
                        Some(n) => {
                            let special = cx.bs_all
                                || matches!(n, '$' | '`' | '\\')
                                || (n == '"' && cx.bs_dq)
                                || cx.esc_extra.contains(&n);
                            if special {
                                self.next();
                                flush(&mut segs, &mut lit, cx.quoted_text);
                                push_quoted(&mut segs, &n.to_string());
                            } else {
                                lit.push('\\');
                            }
                        }
                    }
                }
                '\'' if cx.squote => {
                    let open_line = self.line;
                    self.next();
                    flush(&mut segs, &mut lit, cx.quoted_text);
                    let mut t = String::new();
                    loop {
                        match self.next() {
                            None => return Err(self.eof_matching_at('\'', open_line)),
                            Some('\'') => break,
                            Some(ch) => t.push(ch),
                        }
                    }
                    if t.is_empty() && matches!(segs.last(), Some(Seg::Quoted(_))) {
                        continue;
                    }
                    push_quoted(&mut segs, &t);
                }
                '"' if cx.dquote => {
                    let open_line = self.line;
                    self.next();
                    flush(&mut segs, &mut lit, cx.quoted_text);
                    let inner = self.read_segs(Ctx::dq())?;
                    if !self.eat('"') {
                        return Err(self.eof_matching_at('"', open_line));
                    }
                    segs.push(Seg::Dq(inner));
                }
                '$' => {
                    let dq = cx.quoted_text || !cx.bs_all;
                    match self.parse_dollar(dq && cx.quoted_text)? {
                        Some(seg) => {
                            flush(&mut segs, &mut lit, cx.quoted_text);
                            segs.push(seg);
                        }
                        None => {
                            lit.push('$');
                            self.next();
                        }
                    }
                }
                '`' => {
                    flush(&mut segs, &mut lit, cx.quoted_text);
                    let seg = self.parse_backtick(cx.quoted_text && !cx.end_dq || cx.end_dq)?;
                    segs.push(seg);
                }
                '~' if cx.tilde && self.pos == start && segs.is_empty() && lit.is_empty() => {
                    self.next();
                    let t = self.tilde_prefix(cx.assign);
                    segs.push(Seg::Tilde(t));
                }
                ':' if cx.assign => {
                    lit.push(':');
                    self.next();
                    if self.peek() == Some('~') {
                        flush(&mut segs, &mut lit, cx.quoted_text);
                        self.next();
                        let t = self.tilde_prefix(true);
                        segs.push(Seg::Tilde(t));
                    }
                }
                '?' | '*' | '+' | '@' | '!'
                    if self.opts.extglob && self.peek_at(1) == Some('(') && !cx.quoted_text =>
                {
                    lit.push(c);
                    self.next();
                    self.next();
                    lit.push('(');
                    let mut d = 1;
                    while d > 0 {
                        match self.next() {
                            None => return Err(self.eof_matching(')')),
                            Some('(') => {
                                d += 1;
                                lit.push('(');
                            }
                            Some(')') => {
                                d -= 1;
                                lit.push(')');
                            }
                            Some('\\') => {
                                lit.push('\\');
                                if let Some(n) = self.next() {
                                    lit.push(n);
                                }
                            }
                            Some(ch) => lit.push(ch),
                        }
                    }
                }
                _ => {
                    lit.push(c);
                    self.next();
                }
            }
        }
        flush(&mut segs, &mut lit, cx.quoted_text);
        Ok(segs)
    }

    fn eof_matching_at(&self, c: char, line: u32) -> ParseError {
        let mut e = self.eof_matching(c);
        e.line = line;
        e
    }

    fn eof_matching(&self, c: char) -> ParseError {
        let mut e = self.error(
            format!("unexpected EOF while looking for matching `{}'", c),
            true,
        );
        e.context = None;
        e
    }

    /// The part of a tilde prefix after `~`: up to `/` (or `:` in assignments).
    fn tilde_prefix(&mut self, assign: bool) -> String {
        let mut t = String::from("~");
        while let Some(c) = self.peek() {
            if c == '/'
                || is_meta(c)
                || matches!(c, '\'' | '"' | '\\' | '$' | '`')
                || (assign && c == ':')
            {
                break;
            }
            t.push(c);
            self.next();
        }
        t
    }

    // ----- `$` -----------------------------------------------------------------------------

    /// The expansion starting at `$`, consuming it; `None` for a `$` that stands for itself.
    pub(crate) fn parse_dollar(&mut self, in_dq: bool) -> PResult<Option<Seg>> {
        let Some(n) = self.peek_at(1) else {
            return Ok(None);
        };
        match n {
            '(' => {
                if self.peek_at(2) == Some('(') {
                    if let Some(end) = self.scan_arith_end(self.pos + 3) {
                        let text: String = self.s[self.pos + 3..end].iter().collect();
                        self.skip_to(end + 2);
                        let w = self.text_word(&text);
                        return Ok(Some(Seg::Arith(Rc::new(w))));
                    }
                }
                self.next();
                self.next();
                let list = self.parse_cmdsub_body()?;
                Ok(Some(Seg::Cmd(list)))
            }
            '{' => Ok(Some(self.parse_param_brace(in_dq)?)),
            '[' => {
                // obsolete `$[expr]`
                let m = self.mark();
                self.next();
                match self.read_subscript_text() {
                    Some(t) => {
                        let w = self.text_word(&t);
                        Ok(Some(Seg::Arith(Rc::new(w))))
                    }
                    None => {
                        self.reset(m);
                        Ok(None)
                    }
                }
            }
            '\'' if !in_dq => {
                let open_line = self.line;
                self.next();
                self.next();
                let mut raw = Vec::new();
                loop {
                    match self.next() {
                        None => return Err(self.eof_matching_at('\'', open_line)),
                        Some('\'') => break,
                        Some('\\') => {
                            raw.push('\\');
                            match self.next() {
                                Some(c) => raw.push(c),
                                None => return Err(self.eof_matching_at('\'', open_line)),
                            }
                        }
                        Some(c) => raw.push(c),
                    }
                }
                Ok(Some(Seg::Quoted(unescape_ansi_c(&raw))))
            }
            '"' if !in_dq => {
                let open_line = self.line;
                self.next();
                self.next();
                let inner = self.read_segs(Ctx::dq())?;
                if !self.eat('"') {
                    return Err(self.eof_matching_at('"', open_line));
                }
                Ok(Some(Seg::Dq(inner)))
            }
            c if is_name_start(c) => {
                self.next();
                let mut name = String::new();
                while let Some(ch) = self.peek() {
                    if is_name_char(ch) {
                        name.push(ch);
                        self.next();
                    } else {
                        break;
                    }
                }
                Ok(Some(simple_param(name)))
            }
            c if c.is_ascii_digit() => {
                self.next();
                self.next();
                Ok(Some(simple_param(c.to_string())))
            }
            c if matches!(c, '@' | '*' | '#' | '?' | '-' | '$' | '!') => {
                self.next();
                self.next();
                Ok(Some(simple_param(c.to_string())))
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn skip_to(&mut self, to: usize) {
        while self.pos < to {
            self.next();
        }
    }

    /// Index of the first `)` of the `))` that closes the arithmetic expansion whose text starts at `i`.
    fn scan_arith_end(&self, mut i: usize) -> Option<usize> {
        let mut depth = 0usize;
        while i < self.s.len() {
            match self.s[i] {
                '(' => depth += 1,
                ')' => {
                    if depth == 0 {
                        return if self.s.get(i + 1) == Some(&')') {
                            Some(i)
                        } else {
                            None
                        };
                    }
                    depth -= 1;
                }
                '\\' => i += 1,
                '\'' => {
                    i += 1;
                    while i < self.s.len() && self.s[i] != '\'' {
                        i += 1;
                    }
                }
                '"' => {
                    i += 1;
                    while i < self.s.len() && self.s[i] != '"' {
                        if self.s[i] == '\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                '`' => {
                    i += 1;
                    while i < self.s.len() && self.s[i] != '`' {
                        if self.s[i] == '\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    /// The body of `$(` ... `)` or `<(` ... `)`; the opening has been consumed.
    pub(crate) fn parse_cmdsub_body(&mut self) -> PResult<Rc<List>> {
        let saved = std::mem::take(&mut self.heredocs);
        let list = self.parse_list(false)?;
        self.skip_newlines();
        if !self.eat(')') {
            return Err(if self.peek().is_none() {
                self.eof_matching(')')
            } else {
                self.unexpected()
            });
        }
        self.heredocs = saved;
        Ok(Rc::new(list))
    }

    fn parse_backtick(&mut self, dq: bool) -> PResult<Seg> {
        self.next();
        let mut text = String::new();
        loop {
            match self.next() {
                None => return Err(self.eof_matching('`')),
                Some('`') => break,
                Some('\\') => match self.peek() {
                    Some(c @ ('`' | '\\' | '$')) => {
                        text.push(c);
                        self.next();
                    }
                    Some('"') if dq => {
                        text.push('"');
                        self.next();
                    }
                    _ => text.push('\\'),
                },
                Some(c) => text.push(c),
            }
        }
        let mut sub = Parser::new(&text, self.line, self.opts);
        sub.aliases = self.aliases.clone();
        let list = sub.parse_list(false)?;
        sub.skip_newlines();
        if sub.peek().is_some() {
            return Err(sub.unexpected());
        }
        Ok(Seg::Cmd(Rc::new(list)))
    }

    // ----- ${...} --------------------------------------------------------------------------

    fn parse_param_brace(&mut self, in_dq: bool) -> PResult<Seg> {
        let open = self.mark();
        self.next();
        self.next();
        let mut p = Param {
            name: String::new(),
            sub: None,
            indirect: false,
            length: false,
            op: POp::None,
        };
        let mut bad = false;

        if self.peek() == Some('#')
            && !matches!(self.peek_at(1), Some('}') | None)
            && !matches!(self.peek_at(1), Some(c) if matches!(c, ':' | '/' | '%' | '=' | '+' | '^' | ',' | '~'))
        {
            self.next();
            p.length = true;
        } else if self.peek() == Some('!') && !matches!(self.peek_at(1), Some('}') | None) {
            self.next();
            p.indirect = true;
        }
        // the name
        match self.peek() {
            Some(c) if is_name_start(c) => {
                while let Some(ch) = self.peek() {
                    if is_name_char(ch) {
                        p.name.push(ch);
                        self.next();
                    } else {
                        break;
                    }
                }
            }
            Some(c) if c.is_ascii_digit() => {
                while let Some(ch) = self.peek() {
                    if ch.is_ascii_digit() {
                        p.name.push(ch);
                        self.next();
                    } else {
                        break;
                    }
                }
            }
            Some(c) if matches!(c, '@' | '*' | '#' | '?' | '-' | '$' | '!') => {
                p.name.push(c);
                self.next();
            }
            None => return Err(self.eof_matching('}')),
            _ => bad = true,
        }
        if !bad && self.peek() == Some('[') && is_name(&p.name) {
            let m = self.mark();
            match self.read_subscript_text() {
                Some(t) => {
                    p.sub = Some(match t.as_str() {
                        "@" => Subscript::All,
                        "*" => Subscript::Star,
                        _ => Subscript::Index(Rc::new(self.text_word(&t))),
                    });
                }
                None => {
                    self.reset(m);
                    bad = true;
                }
            }
        }
        if !bad
            && p.indirect
            && p.sub.is_none()
            && matches!(self.peek(), Some('*') | Some('@'))
            && is_name(&p.name)
        {
            let star = self.peek() == Some('*');
            self.next();
            p.indirect = false;
            p.op = POp::Prefix { star };
        } else if !bad {
            match self.parse_param_op(in_dq, &mut p) {
                Ok(()) => {}
                Err(e) if e.incomplete => return Err(e),
                Err(_) => bad = true,
            }
        }
        if bad || !self.eat('}') {
            // a malformed expansion is reported when the command runs
            self.reset(open);
            let text = self.scan_braced_text()?;
            return Ok(Seg::Param(Box::new(Param {
                name: String::new(),
                sub: None,
                indirect: false,
                length: false,
                op: POp::Bad(text),
            })));
        }
        Ok(Seg::Param(Box::new(p)))
    }

    /// The raw text of a `${...}` for error messages; consumes through the closing brace.
    fn scan_braced_text(&mut self) -> PResult<String> {
        let mut depth = 0;
        let mut t = String::new();
        loop {
            match self.next() {
                None => return Err(self.eof_matching('}')),
                Some('{') => {
                    depth += 1;
                    t.push('{');
                }
                Some('}') => {
                    depth -= 1;
                    t.push('}');
                    if depth == 0 {
                        break;
                    }
                }
                Some('\\') => {
                    t.push('\\');
                    if let Some(c) = self.next() {
                        t.push(c);
                    }
                }
                Some(c) => t.push(c),
            }
        }
        Ok(t)
    }

    fn operand(&mut self, in_dq: bool, stops: &[char]) -> PResult<Word> {
        let cx = if in_dq {
            Ctx {
                meta_break: false,
                squote: false,
                dquote: true,
                end_dq: false,
                bs_all: false,
                bs_dq: true,
                quoted_text: false,
                stops,
                esc_extra: &['}'],
                tilde: false,
                assign: false,
                parens: false,
            }
        } else {
            Ctx {
                meta_break: false,
                squote: true,
                dquote: true,
                end_dq: false,
                bs_all: true,
                bs_dq: false,
                quoted_text: false,
                stops,
                esc_extra: &[],
                tilde: false,
                assign: false,
                parens: false,
            }
        };
        let cx = Ctx {
            tilde: !in_dq,
            ..cx
        };
        let segs = self.read_segs(cx)?;
        Ok(Word { segs })
    }

    fn parse_param_op(&mut self, in_dq: bool, p: &mut Param) -> PResult<()> {
        let Some(c) = self.peek() else {
            return Err(self.eof_matching('}'));
        };
        match c {
            '}' => {}
            ':' => {
                self.next();
                match self.peek() {
                    Some(op @ ('-' | '=' | '?' | '+')) => {
                        self.next();
                        let word = self.operand(in_dq, &['}'])?;
                        p.op = match op {
                            '-' => POp::Default { colon: true, word },
                            '=' => POp::Assign { colon: true, word },
                            '?' => POp::Error { colon: true, word },
                            _ => POp::Alt { colon: true, word },
                        };
                    }
                    _ => {
                        let off = self.operand(in_dq, &[':', '}'])?;
                        let len = if self.eat(':') {
                            Some(self.operand(in_dq, &['}'])?)
                        } else {
                            None
                        };
                        p.op = POp::Substr { off, len };
                    }
                }
            }
            '-' | '=' | '?' | '+' => {
                self.next();
                let word = self.operand(in_dq, &['}'])?;
                p.op = match c {
                    '-' => POp::Default { colon: false, word },
                    '=' => POp::Assign { colon: false, word },
                    '?' => POp::Error { colon: false, word },
                    _ => POp::Alt { colon: false, word },
                };
            }
            '#' | '%' => {
                self.next();
                let long = self.eat(c);
                let pat = self.operand(in_dq, &['}'])?;
                p.op = POp::Trim {
                    suffix: c == '%',
                    long,
                    pat,
                };
            }
            '/' => {
                self.next();
                let mut all = false;
                let mut anchor = Anchor::None;
                if self.eat('/') {
                    all = true;
                } else if self.eat('#') {
                    anchor = Anchor::Start;
                } else if self.eat('%') {
                    anchor = Anchor::End;
                }
                let pat = self.operand(in_dq, &['/', '}'])?;
                let rep = if self.eat('/') {
                    Some(self.operand(in_dq, &['}'])?)
                } else {
                    None
                };
                p.op = POp::Replace {
                    all,
                    anchor,
                    pat,
                    rep,
                };
            }
            '^' | ',' => {
                self.next();
                let all = self.eat(c);
                let pat = if self.peek() == Some('}') {
                    None
                } else {
                    Some(self.operand(in_dq, &['}'])?)
                };
                p.op = POp::Case {
                    upper: c == '^',
                    all,
                    pat,
                };
            }
            '~' => {
                self.next();
                let all = self.eat('~');
                p.op = POp::Toggle { all };
            }
            '@' => {
                self.next();
                match self.next() {
                    Some(t) if t.is_ascii_alphabetic() => p.op = POp::Transform(t),
                    _ => return Err(self.error("bad substitution".to_string(), false)),
                }
            }
            _ => return Err(self.error("bad substitution".to_string(), false)),
        }
        Ok(())
    }
}

fn simple_param(name: String) -> Seg {
    Seg::Param(Box::new(Param {
        name,
        sub: None,
        indirect: false,
        length: false,
        op: POp::None,
    }))
}

/// Decodes the escapes of `$'...'` (the text between the quotes, backslashes intact).
pub fn unescape_ansi_c(raw: &[char]) -> String {
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    let mut buf = [0u8; 4];
    while i < raw.len() {
        let c = raw[i];
        i += 1;
        if c != '\\' || i >= raw.len() {
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        let e = raw[i];
        i += 1;
        match e {
            'a' => out.push(7),
            'b' => out.push(8),
            'e' | 'E' => out.push(27),
            'f' => out.push(12),
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            'v' => out.push(11),
            '\\' => out.push(b'\\'),
            '\'' => out.push(b'\''),
            '"' => out.push(b'"'),
            '?' => out.push(b'?'),
            '0'..='7' => {
                let mut v = e.to_digit(8).unwrap();
                let mut n = 1;
                while n < 3 && i < raw.len() && raw[i].is_digit(8) {
                    v = v * 8 + raw[i].to_digit(8).unwrap();
                    i += 1;
                    n += 1;
                }
                if v == 0 {
                    break;
                }
                out.push((v & 0xff) as u8);
            }
            'x' => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 2 && i < raw.len() && raw[i].is_ascii_hexdigit() {
                    v = v * 16 + raw[i].to_digit(16).unwrap();
                    i += 1;
                    n += 1;
                }
                if n == 0 {
                    out.extend_from_slice(b"\\x");
                } else if v == 0 {
                    break;
                } else {
                    out.push(v as u8);
                }
            }
            'u' | 'U' => {
                let max = if e == 'u' { 4 } else { 8 };
                let mut v = 0u32;
                let mut n = 0;
                while n < max && i < raw.len() && raw[i].is_ascii_hexdigit() {
                    v = v * 16 + raw[i].to_digit(16).unwrap();
                    i += 1;
                    n += 1;
                }
                if n == 0 {
                    out.push(b'\\');
                    out.push(e as u8);
                } else if let Some(ch) = char::from_u32(v) {
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
            }
            'c' => {
                if i < raw.len() {
                    let ch = raw[i];
                    i += 1;
                    out.push((ch.to_ascii_uppercase() as u8) ^ 0x40);
                } else {
                    out.extend_from_slice(b"\\c");
                }
            }
            other => {
                out.push(b'\\');
                out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    crate::bytes::decode_vec(out)
}

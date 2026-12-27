//! Word expansion: braces, tilde, parameters, commands, arithmetic, splitting, globbing.

pub mod arith;
pub mod brace;
pub mod glob;
mod param;

use crate::bytes;
use crate::parser::ast::*;
use crate::shell::{Ctl, Shell, R};

/// How a piece of a field came to be.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum K {
    /// Unquoted text of the word: glob characters are active, never split.
    Lit,
    /// Quoted text.
    Quoted,
    /// The result of an unquoted expansion: split at IFS, glob characters active.
    Exp,
}

#[derive(Clone, Debug, Default)]
pub struct Field {
    pub pieces: Vec<(String, K)>,
    /// The field contained quotes, so it exists even when empty.
    pub quoted: bool,
}

impl Field {
    pub fn text(&self) -> String {
        let mut s = String::new();
        for (t, _) in &self.pieces {
            s.push_str(t);
        }
        s
    }

    fn has_empty_text(&self) -> bool {
        self.pieces.iter().all(|(t, _)| t.is_empty())
    }

    fn has_exp(&self) -> bool {
        self.pieces.iter().any(|(_, k)| *k == K::Exp)
    }

    /// The field as a pattern: quoted text is escaped.
    pub fn pattern(&self) -> String {
        let mut s = String::new();
        for (t, k) in &self.pieces {
            if *k == K::Quoted {
                s.push_str(&glob::escape(t));
            } else {
                s.push_str(t);
            }
        }
        s
    }
}

pub struct Fb {
    pub done: Vec<Field>,
    pub cur: Field,
    /// Build one string: no field breaks.
    pub string_mode: bool,
    /// Literal text stays pattern text even in quoted context.
    pub pat_mode: bool,
}

impl Fb {
    pub fn new(string_mode: bool) -> Fb {
        Fb {
            done: Vec::new(),
            cur: Field::default(),
            string_mode,
            pat_mode: false,
        }
    }

    pub fn push(&mut self, text: &str, k: K) {
        if k == K::Quoted {
            self.cur.quoted = true;
        }
        if text.is_empty() {
            return;
        }
        if let Some(last) = self.cur.pieces.last_mut() {
            if last.1 == k {
                last.0.push_str(text);
                return;
            }
        }
        self.cur.pieces.push((text.to_string(), k));
    }

    /// Ends the current field (`"$@"` and friends).
    pub fn brk(&mut self) {
        if self.string_mode {
            self.push(" ", K::Quoted);
        } else {
            let f = std::mem::take(&mut self.cur);
            self.done.push(f);
        }
    }

    pub fn finish(mut self) -> Vec<Field> {
        if !self.cur.pieces.is_empty() || self.cur.quoted {
            self.done.push(self.cur);
        }
        self.done
    }
}

impl Shell {
    pub fn ifs(&mut self) -> String {
        match self.vars.get("IFS") {
            Some(v) => match v.scalar() {
                Some(s) => s.to_string(),
                None => " \t\n".to_string(),
            },
            None => " \t\n".to_string(),
        }
    }

    /// Expands a list of words into the final arguments.
    pub fn expand_words(&mut self, words: &[Word]) -> R<Vec<String>> {
        let mut out = Vec::with_capacity(words.len());
        for w in words {
            self.expand_word_into(w, &mut out)?;
        }
        Ok(out)
    }

    /// Full expansion of one word (brace, tilde, parameter, ..., splitting, globbing).
    pub fn expand_word_into(&mut self, w: &Word, out: &mut Vec<String>) -> R<()> {
        // fast path: a single literal with nothing to expand
        if let [Seg::Lit(t)] = w.segs.as_slice() {
            if !t.contains(['*', '?', '[', '{', '(']) && !t.contains("!(") {
                out.push(t.clone());
                return Ok(());
            }
        }
        if self.opts.braceexpand && brace::may_expand(w) {
            for bw in brace::expand(w) {
                self.expand_one(&bw, out)?;
            }
            Ok(())
        } else {
            self.expand_one(w, out)
        }
    }

    fn expand_one(&mut self, w: &Word, out: &mut Vec<String>) -> R<()> {
        let mut fb = Fb::new(false);
        for s in &w.segs {
            self.expand_seg(s, false, &mut fb)?;
        }
        let fields = fb.finish();
        let fields = self.split_fields(fields);
        for f in fields {
            if f.pieces.is_empty() && !f.quoted {
                continue;
            }
            if f.has_empty_text() && !f.quoted {
                continue;
            }
            if !self.opts.noglob && self.field_may_glob(&f) {
                let pat = f.pattern();
                let matches = self.glob_expand(&pat);
                if !matches.is_empty() {
                    out.extend(matches);
                    continue;
                }
                if self.shopts.failglob {
                    self.msg(&format!("no match: {}", f.text()));
                    self.status = 1;
                    return Err(Ctl::Abort);
                }
                if self.shopts.nullglob {
                    continue;
                }
            }
            out.push(f.text());
        }
        Ok(())
    }

    fn field_may_glob(&self, f: &Field) -> bool {
        let ext = self.shopts.extglob;
        f.pieces.iter().any(|(t, k)| {
            *k != K::Quoted && (t.contains(['*', '?', '[']) || (ext && t.contains('(')))
        })
    }

    pub fn glob_options(&mut self) -> glob::GlobOpts {
        let ignore = match self.var_str("GLOBIGNORE") {
            Some(s) if !s.is_empty() => s.split(':').map(|x| x.to_string()).collect(),
            _ => Vec::new(),
        };
        glob::GlobOpts {
            extglob: self.shopts.extglob,
            nocase: self.shopts.nocaseglob,
            dotglob: self.shopts.dotglob || !ignore.is_empty(),
            globstar: self.shopts.globstar,
            skipdots: self.shopts.globskipdots || !ignore.is_empty(),
            ignore,
        }
    }

    pub fn glob_expand(&mut self, pattern: &str) -> Vec<String> {
        if !glob::has_glob_chars(pattern, self.shopts.extglob) {
            return Vec::new();
        }
        let o = self.glob_options();
        glob::expand(pattern, &o)
    }

    /// Splits the expansion results of unquoted parameters at IFS.
    fn split_fields(&mut self, fields: Vec<Field>) -> Vec<Field> {
        if !fields.iter().any(|f| f.has_exp()) {
            return fields;
        }
        let ifs = self.ifs();
        if ifs.is_empty() {
            return fields;
        }
        let is_ws = |c: char| c == ' ' || c == '\t' || c == '\n';
        let ifs_ws: Vec<char> = ifs.chars().filter(|&c| is_ws(c)).collect();
        let ifs_other: Vec<char> = ifs.chars().filter(|&c| !is_ws(c)).collect();
        let mut out: Vec<Field> = Vec::new();
        for f in fields {
            if !f.has_exp() {
                out.push(f);
                continue;
            }
            let mut cur = Field::default();
            let mut after_ws = false;
            let mut open = false;
            for (text, k) in &f.pieces {
                if *k != K::Exp {
                    cur.pieces.push((text.clone(), *k));
                    if *k == K::Quoted {
                        cur.quoted = true;
                    }
                    open = true;
                    after_ws = false;
                    continue;
                }
                let mut buf = String::new();
                for c in text.chars() {
                    if ifs_ws.contains(&c) {
                        if !buf.is_empty() {
                            cur.pieces.push((std::mem::take(&mut buf), K::Exp));
                            open = true;
                        }
                        if open || cur.quoted {
                            out.push(std::mem::take(&mut cur));
                            open = false;
                            after_ws = true;
                        }
                    } else if ifs_other.contains(&c) {
                        if !buf.is_empty() {
                            cur.pieces.push((std::mem::take(&mut buf), K::Exp));
                            open = true;
                        }
                        if open || cur.quoted || !after_ws {
                            out.push(std::mem::take(&mut cur));
                        }
                        open = false;
                        after_ws = false;
                    } else {
                        buf.push(c);
                        after_ws = false;
                    }
                }
                if !buf.is_empty() {
                    cur.pieces.push((buf, K::Exp));
                    open = true;
                }
            }
            if open || cur.quoted {
                out.push(cur);
            }
        }
        out
    }

    pub fn expand_seg(&mut self, seg: &Seg, quoted: bool, fb: &mut Fb) -> R<()> {
        match seg {
            Seg::Lit(t) => fb.push(
                t,
                if quoted && !fb.pat_mode {
                    K::Quoted
                } else {
                    K::Lit
                },
            ),
            Seg::Quoted(t) => fb.push(t, K::Quoted),
            Seg::Dq(v) => {
                if v.is_empty() {
                    fb.push("", K::Quoted);
                }
                for s in v {
                    self.expand_seg(s, true, fb)?;
                }
            }
            Seg::Tilde(t) => {
                if quoted {
                    fb.push(t, K::Quoted);
                } else {
                    match self.tilde_expand(t) {
                        Some(s) => fb.push(&s, K::Quoted),
                        None => fb.push(t, K::Lit),
                    }
                }
            }
            Seg::Param(p) => self.expand_param(p, quoted, fb)?,
            Seg::Cmd(list) => {
                let s = self.command_substitution(list)?;
                fb.push(&s, if quoted { K::Quoted } else { K::Exp });
            }
            Seg::Arith(w) => {
                let text = self.expand_str(w)?;
                let n = self.eval_arith(&text)?;
                fb.push(&n.to_string(), if quoted { K::Quoted } else { K::Exp });
            }
            Seg::Proc(input, list) => {
                let p = self.process_substitution(*input, list)?;
                fb.push(&p, K::Quoted);
            }
        }
        Ok(())
    }

    /// Expansion without splitting or globbing: assignments, redirection targets, `case` words.
    pub fn expand_str(&mut self, w: &Word) -> R<String> {
        if let [Seg::Lit(t)] = w.segs.as_slice() {
            return Ok(t.clone());
        }
        let mut fb = Fb::new(true);
        for s in &w.segs {
            self.expand_seg(s, false, &mut fb)?;
        }
        Ok(fb.finish().iter().map(|f| f.text()).collect::<String>())
    }

    /// Expansion for use as a pattern: quoted text is escaped.
    pub fn expand_pattern(&mut self, w: &Word, in_dq: bool) -> R<String> {
        let mut fb = Fb::new(true);
        fb.pat_mode = true;
        for s in &w.segs {
            self.expand_seg(s, in_dq, &mut fb)?;
        }
        Ok(fb.finish().iter().map(|f| f.pattern()).collect::<String>())
    }

    /// Expansion for use as a regular expression: quoted text is escaped.
    pub fn expand_regex(&mut self, w: &Word) -> R<String> {
        let mut fb = Fb::new(true);
        fb.pat_mode = true;
        for s in &w.segs {
            self.expand_seg(s, false, &mut fb)?;
        }
        let mut out = String::new();
        for f in fb.finish() {
            for (t, k) in &f.pieces {
                if *k == K::Quoted {
                    for c in t.chars() {
                        if matches!(
                            c,
                            '.' | '['
                                | ']'
                                | '('
                                | ')'
                                | '{'
                                | '}'
                                | '*'
                                | '+'
                                | '?'
                                | '|'
                                | '^'
                                | '$'
                                | '\\'
                        ) {
                            out.push('\\');
                        }
                        out.push(c);
                    }
                } else {
                    out.push_str(t);
                }
            }
        }
        Ok(out)
    }

    /// `~`, `~user`, `~+`, `~-`, `~N`.
    pub fn tilde_expand(&mut self, t: &str) -> Option<String> {
        let rest = t.strip_prefix('~')?;
        match rest {
            "" => {
                let home = self.var_str("HOME");
                match home {
                    Some(h) => Some(h),
                    None => crate::sys::getpw_by_uid(crate::sys::getuid_()).map(|p| p.dir),
                }
            }
            "+" => self.var_str("PWD"),
            "-" => self.var_str("OLDPWD"),
            _ => {
                let (sign, digits) = match rest.chars().next() {
                    Some('+') => ('+', &rest[1..]),
                    Some('-') => ('-', &rest[1..]),
                    _ => ('+', rest),
                };
                if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                    let n: usize = digits.parse().ok()?;
                    let pwd = self.var_str("PWD").unwrap_or_default();
                    let mut stack = vec![pwd];
                    stack.extend(self.dirstack.iter().cloned());
                    let idx = if sign == '-' {
                        stack.len().checked_sub(1 + n)?
                    } else {
                        n
                    };
                    return stack.get(idx).cloned();
                }
                crate::sys::getpw_by_name(rest).map(|p| p.dir)
            }
        }
    }
}

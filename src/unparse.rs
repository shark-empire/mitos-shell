//! Turning syntax trees back into text (`declare -f`, `type`, error messages).

use crate::parser::ast::*;
use crate::parser::is_name_char;
use crate::quote;
use std::rc::Rc;

// ----- words ---------------------------------------------------------------------------------

fn needs_quote(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t'
            | '\n'
            | '|'
            | '&'
            | ';'
            | '('
            | ')'
            | '<'
            | '>'
            | '\''
            | '"'
            | '\\'
            | '$'
            | '`'
            | '*'
            | '?'
            | '['
            | ']'
            | '#'
            | '~'
            | '='
            | '%'
            | '{'
            | '}'
            | '!'
            | '^'
    )
}

fn dq_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '"' | '$' | '`' | '\\') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

fn quoted_text(s: &str, dq: bool) -> String {
    if dq {
        return dq_escape(s);
    }
    if s.is_empty() {
        return "''".to_string();
    }
    if s.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return quote::ansi_c(s);
    }
    if !s.contains('\'') {
        format!("'{}'", s)
    } else {
        format!("\"{}\"", dq_escape(s))
    }
}

pub fn word_text(w: &Word) -> String {
    segs_text(&w.segs, false)
}

pub fn segs_text(segs: &[Seg], dq: bool) -> String {
    let mut out = String::new();
    for (i, s) in segs.iter().enumerate() {
        let next = segs.get(i + 1);
        match s {
            Seg::Lit(t) => out.push_str(t),
            Seg::Quoted(t) => out.push_str(&quoted_text(t, dq)),
            Seg::Dq(v) => {
                out.push('"');
                out.push_str(&segs_text(v, true));
                out.push('"');
            }
            Seg::Tilde(t) => out.push_str(t),
            Seg::Param(p) => {
                let followed = match next {
                    Some(Seg::Lit(t)) | Some(Seg::Quoted(t)) => {
                        t.chars().next().is_some_and(is_name_char)
                    }
                    _ => false,
                };
                out.push_str(&param_text(p, followed));
            }
            Seg::Cmd(l) => {
                out.push_str("$(");
                out.push_str(&list_inline(l));
                out.push(')');
            }
            Seg::Arith(w) => {
                out.push_str("$((");
                out.push_str(&word_text(w));
                out.push_str("))");
            }
            Seg::Proc(input, l) => {
                out.push_str(if *input { "<(" } else { ">(" });
                out.push_str(&list_inline(l));
                out.push(')');
            }
        }
    }
    out
}

fn is_simple_name(n: &str) -> bool {
    !n.is_empty()
        && (n.chars().all(|c| c.is_ascii_digit())
            || matches!(n, "@" | "*" | "#" | "?" | "-" | "$" | "!" | "_")
            || (n
                .chars()
                .next()
                .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
                && n.chars().all(is_name_char)))
}

pub fn param_text(p: &Param, followed_by_name: bool) -> String {
    let plain = matches!(p.op, POp::None) && p.sub.is_none() && !p.indirect && !p.length;
    if plain && is_simple_name(&p.name) {
        let digits = p.name.chars().all(|c| c.is_ascii_digit()) && p.name.len() > 1;
        if !followed_by_name && !digits {
            return format!("${}", p.name);
        }
    }
    let mut s = String::from("${");
    if p.length {
        s.push('#');
    }
    if p.indirect {
        s.push('!');
    }
    s.push_str(&p.name);
    match &p.sub {
        None => {}
        Some(Subscript::All) => s.push_str("[@]"),
        Some(Subscript::Star) => s.push_str("[*]"),
        Some(Subscript::Index(w)) => {
            s.push('[');
            s.push_str(&word_text(w));
            s.push(']');
        }
    }
    let c = |colon: &bool| if *colon { ":" } else { "" };
    match &p.op {
        POp::None => {}
        POp::Default { colon, word } => s.push_str(&format!("{}-{}", c(colon), word_text(word))),
        POp::Assign { colon, word } => s.push_str(&format!("{}={}", c(colon), word_text(word))),
        POp::Error { colon, word } => s.push_str(&format!("{}?{}", c(colon), word_text(word))),
        POp::Alt { colon, word } => s.push_str(&format!("{}+{}", c(colon), word_text(word))),
        POp::Trim { suffix, long, pat } => {
            let op = match (suffix, long) {
                (false, false) => "#",
                (false, true) => "##",
                (true, false) => "%",
                (true, true) => "%%",
            };
            s.push_str(op);
            s.push_str(&word_text(pat));
        }
        POp::Replace {
            all,
            anchor,
            pat,
            rep,
        } => {
            s.push('/');
            if *all {
                s.push('/');
            }
            match anchor {
                Anchor::Start => s.push('#'),
                Anchor::End => s.push('%'),
                Anchor::None => {}
            }
            s.push_str(&word_text(pat));
            if let Some(r) = rep {
                s.push('/');
                s.push_str(&word_text(r));
            }
        }
        POp::Case { upper, all, pat } => {
            let ch = if *upper { '^' } else { ',' };
            s.push(ch);
            if *all {
                s.push(ch);
            }
            if let Some(p) = pat {
                s.push_str(&word_text(p));
            }
        }
        POp::Substr { off, len } => {
            s.push(':');
            s.push_str(&word_text(off));
            if let Some(l) = len {
                s.push(':');
                s.push_str(&word_text(l));
            }
        }
        POp::Transform(ch) => {
            s.push('@');
            s.push(*ch);
        }
        POp::Toggle { all } => s.push_str(if *all { "~~" } else { "~" }),
        POp::Prefix { star } => {
            s.clear();
            s.push_str("${!");
            s.push_str(&p.name);
            s.push(if *star { '*' } else { '@' });
        }
        POp::Bad(t) => {
            s.clear();
            s.push_str("${");
            s.push_str(t);
        }
    }
    s.push('}');
    s
}

// ----- conditionals --------------------------------------------------------------------------

pub fn cond_text(c: &Cond) -> String {
    match c {
        Cond::Not(x) => format!("! {}", cond_operand(x)),
        Cond::And(a, b) => format!("{} && {}", cond_in_and(a), cond_in_and(b)),
        Cond::Or(a, b) => format!("{} || {}", cond_text(a), cond_text(b)),
        Cond::Unary(op, w) => format!("{} {}", op, word_text(w)),
        Cond::Binary(l, op, r) => format!("{} {} {}", word_text(l), op, word_text(r)),
        Cond::Word(w) => word_text(w),
    }
}

fn cond_operand(c: &Cond) -> String {
    match c {
        Cond::And(..) | Cond::Or(..) => format!("( {} )", cond_text(c)),
        _ => cond_text(c),
    }
}

fn cond_in_and(c: &Cond) -> String {
    match c {
        Cond::Or(..) => format!("( {} )", cond_text(c)),
        _ => cond_text(c),
    }
}

// ----- commands ------------------------------------------------------------------------------

const INDENT: usize = 4;

struct Printer {
    out: String,
    indentation: usize,
    skip_indent: u32,
    in_func: u32,
    heredocs: Vec<(String, String)>,
    /// A here-document was written in the middle of the current command, so no `;` follows it.
    heredoc_broke_line: bool,
}

impl Printer {
    fn new() -> Printer {
        Printer {
            out: String::new(),
            indentation: 0,
            skip_indent: 0,
            in_func: 0,
            heredocs: Vec::new(),
            heredoc_broke_line: false,
        }
    }

    fn indent(&mut self, n: usize) {
        for _ in 0..n {
            self.out.push(' ');
        }
    }

    /// Writes pending here-documents and ends their line.
    fn end_heredocs(&mut self) -> bool {
        if self.heredocs.is_empty() {
            return false;
        }
        self.flush_heredocs();
        self.out.push('\n');
        self.heredoc_broke_line = true;
        true
    }

    fn semicolon(&mut self) {
        if self.end_heredocs() {
            return;
        }
        if let Some(c) = self.out.chars().last() {
            if c == '&' || c == '\n' {
                return;
            }
        }
        self.out.push(';');
    }

    fn newline(&mut self, s: &str) {
        self.end_heredocs();
        self.out.push('\n');
        self.indent(self.indentation);
        self.out.push_str(s);
    }

    fn flush_heredocs(&mut self) {
        let hs = std::mem::take(&mut self.heredocs);
        for (body, delim) in hs {
            self.out.push('\n');
            self.out.push_str(&body);
            self.out.push_str(&delim);
        }
    }

    fn list(&mut self, l: &List) {
        // a list is a chain of `;`/`&` connections; each command indents itself
        let n = l.items.len();
        for (i, it) in l.items.iter().enumerate() {
            self.heredoc_broke_line = false;
            self.and_or(&it.and_or);
            let last = i + 1 == n;
            if it.bg {
                self.out.push_str(" &");
                if !last {
                    if self.in_func > 0 {
                        self.out.push('\n');
                    } else {
                        self.out.push(' ');
                        self.skip_indent += 1;
                    }
                }
            } else if !last {
                let broke = std::mem::take(&mut self.heredoc_broke_line);
                if !self.end_heredocs() && !broke {
                    self.out.push(';');
                }
                if self.in_func > 0 {
                    self.out.push('\n');
                } else {
                    self.out.push(' ');
                    self.skip_indent += 1;
                }
            }
        }
    }

    fn and_or(&mut self, ao: &AndOr) {
        self.pipeline(&ao.first);
        for (is_and, p) in &ao.rest {
            self.out.push_str(if *is_and { " && " } else { " || " });
            self.skip_indent += 1;
            self.pipeline(p);
        }
    }

    fn pipeline(&mut self, p: &Pipeline) {
        if p.time.is_some() || p.negate {
            // the indentation goes before the prefix, not between it and the command
            if self.skip_indent > 0 {
                self.skip_indent -= 1;
            } else {
                self.indent(self.indentation);
            }
        }
        if let Some(posix) = p.time {
            self.out.push_str("time ");
            if posix {
                self.out.push_str("-p ");
            }
        }
        if p.negate {
            self.out.push_str("! ");
        }
        if p.time.is_some() || p.negate {
            self.skip_indent += 1;
        }
        for (i, c) in p.cmds.iter().enumerate() {
            if i > 0 {
                let err = p.err_pipe.get(i - 1).copied().unwrap_or(false);
                if self.heredocs.is_empty() {
                    self.out.push_str(if err { " |& " } else { " | " });
                } else {
                    self.out.push_str(if err { " |&" } else { " |" });
                    self.end_heredocs();
                    self.out.push_str("  ");
                }
                self.skip_indent += 1;
            }
            self.command(c);
        }
    }

    fn word_list(&mut self, ws: &[Word], sep: &str) {
        let v: Vec<String> = ws.iter().map(word_text).collect();
        self.out.push_str(&v.join(sep));
    }

    fn command(&mut self, c: &Command) {
        if self.skip_indent > 0 {
            self.skip_indent -= 1;
        } else {
            self.indent(self.indentation);
        }
        match &c.kind {
            Kind::Simple(s) => self.simple(s, &c.redirs),
            Kind::Subshell(l) => {
                self.out.push_str("( ");
                self.skip_indent += 1;
                self.list(l);
                self.out.push_str(" )");
                self.redirs(&c.redirs);
            }
            Kind::Group(l) => {
                self.out.push_str("{ ");
                if self.in_func == 0 {
                    self.skip_indent += 1;
                } else {
                    self.out.push('\n');
                    self.indentation += INDENT;
                }
                self.list(l);
                if self.in_func > 0 {
                    self.out.push('\n');
                    self.indentation -= INDENT;
                    self.indent(self.indentation);
                } else {
                    self.semicolon();
                    self.out.push(' ');
                }
                self.out.push('}');
                self.redirs(&c.redirs);
            }
            Kind::If { arms, otherwise } => {
                // `elif` is printed as a nested `if` inside `else`
                self.if_command(arms, otherwise.as_ref(), 0);
                self.redirs(&c.redirs);
            }
            Kind::While { cond, body, until } => {
                self.out.push_str(if *until { "until " } else { "while " });
                self.skip_indent += 1;
                self.list(cond);
                self.semicolon();
                self.out.push_str(" do\n");
                self.indentation += INDENT;
                self.list(body);
                self.indentation -= INDENT;
                self.semicolon();
                self.newline("done");
                self.redirs(&c.redirs);
            }
            Kind::For { var, words, body } => {
                self.out.push_str(&format!("for {} in ", var));
                match words {
                    Some(ws) => self.word_list(ws, " "),
                    None => self.out.push_str("\"$@\""),
                }
                self.semicolon();
                self.newline("do\n");
                self.indentation += INDENT;
                self.list(body);
                self.semicolon();
                self.indentation -= INDENT;
                self.newline("done");
                self.redirs(&c.redirs);
            }
            Kind::Select { var, words, body } => {
                self.out.push_str(&format!("select {} in ", var));
                match words {
                    Some(ws) => self.word_list(ws, " "),
                    None => self.out.push_str("\"$@\""),
                }
                self.semicolon();
                self.newline("do\n");
                self.indentation += INDENT;
                self.list(body);
                self.semicolon();
                self.indentation -= INDENT;
                self.newline("done");
                self.redirs(&c.redirs);
            }
            Kind::ArithFor {
                init,
                cond,
                step,
                body,
            } => {
                self.out.push_str(&format!(
                    "for (({}; {}; {}))",
                    word_text(init).trim(),
                    word_text(cond).trim(),
                    word_text(step).trim()
                ));
                self.newline("do\n");
                self.indentation += INDENT;
                self.list(body);
                self.semicolon();
                self.indentation -= INDENT;
                self.newline("done");
                self.redirs(&c.redirs);
            }
            Kind::Case { word, arms } => {
                self.out.push_str(&format!("case {} in ", word_text(word)));
                if !arms.is_empty() {
                    self.indentation += INDENT;
                    for arm in arms {
                        self.newline("");
                        self.word_list(&arm.pats, " | ");
                        self.out.push_str(")\n");
                        self.indentation += INDENT;
                        self.list(&arm.body);
                        self.indentation -= INDENT;
                        self.flush_heredocs();
                        match arm.end {
                            CaseEnd::Fall => self.newline(";&"),
                            CaseEnd::Test => self.newline(";;&"),
                            CaseEnd::Break => self.newline(";;"),
                        }
                    }
                    self.indentation -= INDENT;
                }
                self.newline("esac");
                self.redirs(&c.redirs);
            }
            Kind::Function { name, body } => {
                self.function_def(name, body);
                self.redirs(&c.redirs);
            }
            Kind::Arith(w) => {
                self.out.push_str(&format!("(( {} ))", word_text(w).trim()));
                self.redirs(&c.redirs);
            }
            Kind::Cond(cd) => {
                self.out.push_str(&format!("[[ {} ]]", cond_text(cd)));
                self.redirs(&c.redirs);
            }
            Kind::Coproc { name, body } => {
                self.out
                    .push_str(&format!("coproc {} ", name.as_deref().unwrap_or("COPROC")));
                self.skip_indent += 1;
                self.command(body);
                self.redirs(&c.redirs);
            }
        }
    }

    fn if_command(&mut self, arms: &[(List, List)], otherwise: Option<&List>, depth: usize) {
        let (cond, body) = &arms[0];
        self.out.push_str("if ");
        self.skip_indent += 1;
        self.list(cond);
        self.semicolon();
        self.out.push_str(" then\n");
        self.indentation += INDENT;
        self.list(body);
        self.indentation -= INDENT;
        if arms.len() > 1 {
            self.semicolon();
            self.newline("else\n");
            self.indentation += INDENT;
            self.indent(self.indentation);
            self.if_command(&arms[1..], otherwise, depth + 1);
            self.indentation -= INDENT;
        } else if let Some(o) = otherwise {
            self.semicolon();
            self.newline("else\n");
            self.indentation += INDENT;
            self.list(o);
            self.indentation -= INDENT;
        }
        self.semicolon();
        self.newline("fi");
    }

    fn function_def(&mut self, name: &str, body: &Rc<Command>) {
        self.out.push_str(&format!("function {} () \n", name));
        self.indent(self.indentation);
        self.out.push_str("{ \n");
        self.in_func += 1;
        self.indentation += INDENT;
        match &body.kind {
            Kind::Group(l) => {
                self.list(l);
                self.indentation -= INDENT;
                self.in_func -= 1;
                if body.redirs.is_empty() {
                    self.newline("}");
                } else {
                    self.newline("} ");
                    self.redirs_nospace(&body.redirs);
                }
            }
            _ => {
                self.command(body);
                self.indentation -= INDENT;
                self.in_func -= 1;
                self.newline("}");
            }
        }
    }

    fn simple(&mut self, s: &Simple, redirs: &[Redir]) {
        let mut parts: Vec<String> = Vec::new();
        for a in &s.assigns {
            parts.push(assign_text(a));
        }
        for a in &s.args {
            match a {
                Arg::Word(w) => parts.push(word_text(w)),
                Arg::Assign(asg) => parts.push(assign_text(asg)),
            }
        }
        self.out.push_str(&parts.join(" "));
        self.redirs(redirs);
    }

    fn redirs(&mut self, rs: &[Redir]) {
        if rs.is_empty() {
            return;
        }
        self.out.push(' ');
        self.redirs_nospace(rs);
    }

    fn redirs_nospace(&mut self, rs: &[Redir]) {
        let mut first = true;
        for r in rs {
            if !first {
                self.out.push(' ');
            }
            first = false;
            self.redir(r);
        }
    }

    fn fd_prefix(&self, r: &Redir, default: i32) -> String {
        match &r.fd {
            RFd::Default => String::new(),
            RFd::Num(n) => {
                if *n == default {
                    String::new()
                } else {
                    n.to_string()
                }
            }
            RFd::Var(v) => format!("{{{}}}", v),
        }
    }

    fn fd_always(&self, r: &Redir, default: i32) -> String {
        match &r.fd {
            RFd::Default => default.to_string(),
            RFd::Num(n) => n.to_string(),
            RFd::Var(v) => format!("{{{}}}", v),
        }
    }

    fn redir(&mut self, r: &Redir) {
        match &r.kind {
            RKind::In(w) => {
                self.out
                    .push_str(&format!("{}< {}", self.fd_prefix(r, 0), word_text(w)))
            }
            RKind::Out(w) => {
                self.out
                    .push_str(&format!("{}> {}", self.fd_prefix(r, 1), word_text(w)))
            }
            RKind::Append(w) => {
                self.out
                    .push_str(&format!("{}>> {}", self.fd_prefix(r, 1), word_text(w)))
            }
            RKind::Clobber(w) => {
                self.out
                    .push_str(&format!("{}>| {}", self.fd_prefix(r, 1), word_text(w)))
            }
            RKind::InOut(w) => {
                self.out
                    .push_str(&format!("{}<> {}", self.fd_prefix(r, 0), word_text(w)))
            }
            RKind::DupIn(w) => {
                self.out
                    .push_str(&format!("{}<&{}", self.fd_always(r, 0), word_text(w)))
            }
            RKind::DupOut(w) => {
                self.out
                    .push_str(&format!("{}>&{}", self.fd_always(r, 1), word_text(w)))
            }
            RKind::OutErr(w) => self.out.push_str(&format!("&> {}", word_text(w))),
            RKind::AppendErr(w) => self.out.push_str(&format!("&>> {}", word_text(w))),
            RKind::HereStr(w) => {
                let t = word_text(w);
                self.out
                    .push_str(&format!("{}<<< {}", self.fd_prefix(r, 0), t));
            }
            RKind::Here(doc) => {
                let d = doc.borrow();
                let delim = if d.quoted {
                    format!("'{}'", d.delim)
                } else {
                    d.delim.clone()
                };
                self.out.push_str(&format!(
                    "{}<<{}{}",
                    self.fd_prefix(r, 0),
                    if d.strip { "-" } else { "" },
                    delim
                ));
                let mut body = String::new();
                heredoc_body_text(&d.body, &mut body, d.quoted);
                if !body.ends_with('\n') {
                    body.push('\n');
                }
                let drop = self.heredocs.is_empty();
                let _ = drop;
                self.heredocs.push((body, d.delim.clone()));
            }
        }
    }
}

fn heredoc_body_text(w: &Word, out: &mut String, quoted: bool) {
    for s in &w.segs {
        match s {
            Seg::Lit(t) | Seg::Quoted(t) => out.push_str(t),
            other => out.push_str(&segs_text(std::slice::from_ref(other), true)),
        }
    }
    let _ = quoted;
}

pub fn assign_text(a: &Assign) -> String {
    let mut s = a.name.clone();
    if let Some(k) = &a.sub {
        s.push('[');
        s.push_str(&word_text(k));
        s.push(']');
    }
    s.push_str(if a.append { "+=" } else { "=" });
    match &a.value {
        AssignVal::Scalar(w) => s.push_str(&word_text(w)),
        AssignVal::Array(elems) => {
            s.push('(');
            let parts: Vec<String> = elems
                .iter()
                .map(|e| match &e.key {
                    Some(k) => format!(
                        "[{}]{}={}",
                        word_text(k),
                        if e.append { "+" } else { "" },
                        word_text(&e.val)
                    ),
                    None => word_text(&e.val),
                })
                .collect();
            s.push_str(&parts.join(" "));
            s.push(')');
        }
    }
    s
}

/// The text of a list on one line (command substitutions, process substitutions).
pub fn list_inline(l: &List) -> String {
    let mut p = Printer::new();
    p.list(l);
    p.flush_heredocs();
    p.out
}

pub fn command_text(c: &Command) -> String {
    let mut p = Printer::new();
    p.command(c);
    p.flush_heredocs();
    p.out
}

/// `name () \n{ \n    body\n}` as `declare -f` and `type` show functions.
pub fn function_text(name: &str, body: &Command) -> String {
    let mut p = Printer::new();
    p.out.push_str(&format!("{} () \n", name));
    p.out.push_str("{ \n");
    p.in_func += 1;
    p.indentation += INDENT;
    match &body.kind {
        Kind::Group(l) => {
            p.list(l);
            p.indentation -= INDENT;
            p.in_func -= 1;
            if body.redirs.is_empty() {
                p.newline("}");
            } else {
                p.newline("} ");
                p.redirs_nospace(&body.redirs);
            }
        }
        _ => {
            p.command(body);
            p.indentation -= INDENT;
            p.in_func -= 1;
            p.newline("}");
        }
    }
    p.out
}

/// The body of `$(< file)`: a lone input redirection.
pub fn cat_file_shortcut(l: &List) -> Option<&Word> {
    if l.items.len() != 1 {
        return None;
    }
    let it = &l.items[0];
    if it.bg || !it.and_or.rest.is_empty() {
        return None;
    }
    let p = &it.and_or.first;
    if p.cmds.len() != 1 || p.negate || p.time.is_some() {
        return None;
    }
    let c = &p.cmds[0];
    match &c.kind {
        Kind::Simple(s) if s.assigns.is_empty() && s.args.is_empty() && c.redirs.len() == 1 => {
            match (&c.redirs[0].fd, &c.redirs[0].kind) {
                (RFd::Default, RKind::In(w)) => Some(w),
                _ => None,
            }
        }
        _ => None,
    }
}

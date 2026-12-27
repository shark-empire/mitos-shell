//! Execution of the syntax tree: lists, pipelines, compound commands, simple commands.

use super::procs::{Lookup, Pg};
use super::redir::RMode;
use super::*;
use crate::expansion::glob;
use crate::parser::ast::*;
use crate::parser::is_name;
use std::rc::Rc;

/// The value of an evaluated assignment.
#[derive(Clone, Debug)]
pub enum DVal {
    Scalar(String),
    /// `(key, value, append)` triples; a missing key means "next index".
    Array(Vec<(Option<String>, String, bool)>),
}

/// An assignment whose words have been expanded.
#[derive(Clone, Debug)]
pub struct EvAssign {
    pub name: String,
    pub sub: Option<String>,
    pub append: bool,
    pub val: DVal,
}

/// Arguments of a declaration command (`declare`, `local`, `export`, ...).
#[derive(Clone, Debug)]
pub enum DArg {
    Word(String),
    Assign(EvAssign),
}

impl DArg {
    /// The argument as the text the user wrote after expansion.
    pub fn text(&self) -> String {
        match self {
            DArg::Word(w) => w.clone(),
            DArg::Assign(a) => {
                let mut s = a.name.clone();
                if let Some(k) = &a.sub {
                    s.push('[');
                    s.push_str(k);
                    s.push(']');
                }
                s.push_str(if a.append { "+=" } else { "=" });
                match &a.val {
                    DVal::Scalar(v) => s.push_str(v),
                    DVal::Array(items) => {
                        s.push('(');
                        let parts: Vec<String> = items
                            .iter()
                            .map(|(k, v, _)| match k {
                                Some(k) => format!("[{}]={}", k, v),
                                None => v.clone(),
                            })
                            .collect();
                        s.push_str(&parts.join(" "));
                        s.push(')');
                    }
                }
                s
            }
        }
    }
}

pub const DECL_COMMANDS: &[&str] = &["declare", "typeset", "local", "export", "readonly"];

/// Which commands count for `set -e` when they fail.
fn errexit_applies(k: &Kind) -> bool {
    matches!(
        k,
        Kind::Simple(_) | Kind::Subshell(_) | Kind::Cond(_) | Kind::Arith(_)
    )
}

impl Shell {
    // ----- lists -----------------------------------------------------------------------------

    pub fn run_list(&mut self, list: &List) -> R<i32> {
        let mut st = 0;
        for item in &list.items {
            st = self.run_item(item)?;
        }
        Ok(st)
    }

    pub fn run_item(&mut self, item: &Item) -> R<i32> {
        if traps::any_pending() {
            self.check_signals()?;
        }
        self.lineno = item.line;
        if self.opts.noexec {
            return Ok(0);
        }
        if !item.text.is_empty() {
            self.cur_text = item.text.clone();
        }
        let st = if item.bg {
            self.run_async(item)?
        } else {
            self.run_and_or(&item.and_or)?
        };
        self.status = st;
        Ok(st)
    }

    pub fn run_and_or(&mut self, ao: &AndOr) -> R<i32> {
        if ao.rest.is_empty() {
            return self.run_pipeline(&ao.first);
        }
        self.noerrexit += 1;
        let r = self.run_pipeline(&ao.first);
        self.noerrexit -= 1;
        let mut st = r?;
        let n = ao.rest.len();
        for (k, (is_and, p)) in ao.rest.iter().enumerate() {
            let run_it = if *is_and { st == 0 } else { st != 0 };
            if !run_it {
                continue;
            }
            self.status = st;
            let last = k == n - 1;
            if !last {
                self.noerrexit += 1;
            }
            let r = self.run_pipeline(p);
            if !last {
                self.noerrexit -= 1;
            }
            st = r?;
        }
        Ok(st)
    }

    pub fn run_pipeline(&mut self, p: &Pipeline) -> R<i32> {
        let timer = p
            .time
            .map(|posix| (posix, std::time::Instant::now(), sys::rusage(false)));
        if p.negate {
            self.noerrexit += 1;
        }
        let single = p.cmds.len() == 1;
        let r = if single {
            self.run_command(&p.cmds[0])
        } else {
            self.run_multi_pipeline(p)
        };
        if p.negate {
            self.noerrexit -= 1;
        }
        let mut st = r?;
        if single && (!matches!(p.cmds[0].kind, Kind::Simple(_)) || true) {
            self.pipestatus = vec![st];
        }
        if p.negate {
            st = if st == 0 { 1 } else { 0 };
        } else if (!single || true) && (errexit_applies(&p.cmds[p.cmds.len() - 1].kind) || !single)
        {
            self.errexit_check(st)?;
        }
        if let Some((posix, t0, r0)) = timer {
            self.print_times(posix, t0, r0);
        }
        Ok(st)
    }

    fn print_times(&mut self, posix: bool, t0: std::time::Instant, r0: sys::Rusage) {
        let r1 = sys::rusage(false);
        let real = t0.elapsed().as_secs_f64();
        let user =
            (r1.utime.sec - r0.utime.sec) as f64 + (r1.utime.usec - r0.utime.usec) as f64 / 1e6;
        let sysc =
            (r1.stime.sec - r0.stime.sec) as f64 + (r1.stime.usec - r0.stime.usec) as f64 / 1e6;
        let fmt = match self.var_str("TIMEFORMAT") {
            Some(f) => f,
            None => {
                if posix {
                    "real %2R\nuser %2U\nsys %2S".to_string()
                } else {
                    "\nreal\t%3lR\nuser\t%3lU\nsys\t%3lS".to_string()
                }
            }
        };
        let mut out = String::new();
        let cs: Vec<char> = fmt.chars().collect();
        let mut i = 0;
        while i < cs.len() {
            if cs[i] != '%' {
                out.push(cs[i]);
                i += 1;
                continue;
            }
            i += 1;
            if i >= cs.len() {
                out.push('%');
                break;
            }
            if cs[i] == '%' {
                out.push('%');
                i += 1;
                continue;
            }
            let mut prec = 3usize;
            if cs[i].is_ascii_digit() {
                prec = (cs[i] as u8 - b'0') as usize;
                if prec > 3 {
                    prec = 3;
                }
                i += 1;
            }
            let mut long = false;
            if i < cs.len() && cs[i] == 'l' {
                long = true;
                i += 1;
            }
            if i >= cs.len() {
                break;
            }
            let val = match cs[i] {
                'R' => Some(real),
                'U' => Some(user),
                'S' => Some(sysc),
                'P' => {
                    let tot = user + sysc;
                    let pct = if real > 0.0 { tot / real * 100.0 } else { 0.0 };
                    out.push_str(&format!("{:.*}", prec.min(3), pct));
                    None
                }
                c => {
                    out.push('%');
                    out.push(c);
                    None
                }
            };
            i += 1;
            if let Some(v) = val {
                if long {
                    let mins = (v / 60.0).floor();
                    let secs = v - mins * 60.0;
                    out.push_str(&format!("{}m{:.*}s", mins as i64, prec, secs));
                } else {
                    out.push_str(&format!("{:.*}", prec, v));
                }
            }
        }
        out.push('\n');
        self.err(&out);
    }

    /// `set -e` and the ERR trap after a failing command.
    pub fn errexit_check(&mut self, st: i32) -> R<()> {
        if st == 0 || self.noerrexit > 0 {
            return Ok(());
        }
        if self.traps.err.is_some()
            && (self.opts.errtrace || (self.func_depth() == 0 && !self.forked))
        {
            self.status = st;
            self.run_pseudo_trap(traps::Pseudo::Err)?;
        }
        if self.opts.errexit {
            self.status = st;
            return Err(Ctl::Exit(st));
        }
        Ok(())
    }

    // ----- commands --------------------------------------------------------------------------

    pub fn run_command(&mut self, c: &Command) -> R<i32> {
        match &c.kind {
            Kind::Simple(s) => self.run_simple(c, s, false),
            Kind::Function { name, body } => {
                self.lineno = c.line;
                self.define_function(name, body, c.line)
            }
            _ => {
                self.lineno = c.line;
                if c.redirs.is_empty() {
                    return self.run_compound(c);
                }
                let scope = match self.apply_redirs(&c.redirs, RMode::Save)? {
                    Some(s) => s,
                    None => return Ok(1),
                };
                let r = self.run_compound(c);
                self.restore_redirs(scope);
                r
            }
        }
    }

    /// A command run directly in a process that exists only to run it (pipeline elements,
    /// background commands, subshells): an external program is executed without another fork.
    pub fn run_child_command(&mut self, c: &Command) -> R<i32> {
        match &c.kind {
            Kind::Simple(s) => self.run_simple(c, s, true),
            _ => self.run_command(c),
        }
    }

    fn run_compound(&mut self, c: &Command) -> R<i32> {
        match &c.kind {
            Kind::Simple(_) | Kind::Function { .. } => unreachable!(),
            Kind::Group(list) => self.run_list(list),
            Kind::Subshell(list) => {
                let st = self.fork_fg(|sh| {
                    sh.subshell_level_inherit();
                    sh.run_list(list)
                })?;
                Ok(st)
            }
            Kind::If { arms, otherwise } => {
                for (cond, body) in arms {
                    self.noerrexit += 1;
                    let r = self.run_list(cond);
                    self.noerrexit -= 1;
                    if r? == 0 {
                        return self.run_list(body);
                    }
                }
                match otherwise {
                    Some(b) => self.run_list(b),
                    None => Ok(0),
                }
            }
            Kind::While { cond, body, until } => self.run_while(cond, body, *until),
            Kind::For { var, words, body } => self.run_for(var, words.as_deref(), body),
            Kind::ArithFor {
                init,
                cond,
                step,
                body,
            } => self.run_arith_for(init, cond, step, body),
            Kind::Select { var, words, body } => self.run_select(var, words.as_deref(), body),
            Kind::Case { word, arms } => self.run_case(word, arms),
            Kind::Arith(w) => {
                self.debug_trap()?;
                let text = self.expand_str(w)?;
                self.xtrace_text(&format!("(( {} ))", text));
                let st = match self.eval_arith_soft(&text, "((") {
                    Ok(v) => {
                        if v != 0 {
                            0
                        } else {
                            1
                        }
                    }
                    Err(()) => 1,
                };
                self.status = st;
                self.errexit_check(st)?;
                Ok(st)
            }
            Kind::Cond(cond) => {
                self.debug_trap()?;
                let st = match self.eval_cond_top(cond) {
                    Ok(true) => 0,
                    Ok(false) => 1,
                    Err(Ctl::Abort) => 2.min(self.status.max(1)),
                    Err(e) => return Err(e),
                };
                self.status = st;
                self.errexit_check(st)?;
                Ok(st)
            }
            Kind::Coproc { name, body } => self.run_coproc(name.as_deref(), body),
        }
    }

    pub fn debug_trap(&mut self) -> R<()> {
        if self.traps.debug.is_some()
            && !self.in_pseudo_trap
            && (self.opts.functrace || self.func_depth() == 0)
        {
            self.run_pseudo_trap(traps::Pseudo::Debug)?;
        }
        Ok(())
    }

    fn subshell_level_inherit(&mut self) {}

    // ----- loops -----------------------------------------------------------------------------

    /// Interprets the control-flow result of a loop body. `Ok(true)`: leave the loop.
    fn loop_ctl(&mut self, r: R<i32>, st: &mut i32) -> R<bool> {
        match r {
            Ok(s) => {
                *st = s;
                Ok(false)
            }
            Err(Ctl::Break(n)) => {
                if n > 1 {
                    self.loop_depth -= 1;
                    return Err(Ctl::Break(n - 1));
                }
                *st = 0;
                Ok(true)
            }
            Err(Ctl::Continue(n)) => {
                if n > 1 {
                    self.loop_depth -= 1;
                    return Err(Ctl::Continue(n - 1));
                }
                *st = 0;
                Ok(false)
            }
            Err(e) => {
                self.loop_depth -= 1;
                Err(e)
            }
        }
    }

    fn run_while(&mut self, cond: &List, body: &List, until: bool) -> R<i32> {
        let mut st = 0;
        self.loop_depth += 1;
        loop {
            self.noerrexit += 1;
            let c = self.run_list(cond);
            self.noerrexit -= 1;
            let c = match c {
                Ok(c) => c,
                Err(e) => {
                    self.loop_depth -= 1;
                    return Err(e);
                }
            };
            if (c == 0) == until {
                break;
            }
            let r = self.run_list(body);
            if self.loop_ctl(r, &mut st)? {
                break;
            }
            if traps::any_pending() {
                if let Err(e) = self.check_signals() {
                    self.loop_depth -= 1;
                    return Err(e);
                }
            }
        }
        self.loop_depth -= 1;
        Ok(st)
    }

    fn run_for(&mut self, var: &str, words: Option<&[Word]>, body: &List) -> R<i32> {
        self.debug_trap()?;
        let items: Vec<String> = match words {
            Some(ws) => self.expand_words(ws)?,
            None => self.args.clone(),
        };
        if !is_name(var) {
            self.msg(&format!("`{}': not a valid identifier", var));
            return Ok(1);
        }
        let mut st = 0;
        self.loop_depth += 1;
        for it in items.iter() {
            if self.opts.xtrace {
                let mut parts = vec!["for".to_string(), var.to_string(), "in".to_string()];
                parts.extend(items.iter().cloned());
                self.xtrace_words(&parts);
            }
            match self.assign_var(var, None, it.clone(), false) {
                Ok(true) => {}
                Ok(false) => {
                    self.loop_depth -= 1;
                    return Ok(1);
                }
                Err(e) => {
                    self.loop_depth -= 1;
                    return Err(e);
                }
            }
            let r = self.run_list(body);
            if self.loop_ctl(r, &mut st)? {
                break;
            }
            if traps::any_pending() {
                if let Err(e) = self.check_signals() {
                    self.loop_depth -= 1;
                    return Err(e);
                }
            }
        }
        self.loop_depth -= 1;
        Ok(st)
    }

    fn run_arith_for(&mut self, init: &Word, cond: &Word, step: &Word, body: &List) -> R<i32> {
        let it = self.expand_str(init)?;
        if !it.trim().is_empty() && self.eval_arith_soft(&it, "((").is_err() {
            return Ok(1);
        }
        let mut st = 0;
        self.loop_depth += 1;
        loop {
            let ct = match self.expand_str(cond) {
                Ok(c) => c,
                Err(e) => {
                    self.loop_depth -= 1;
                    return Err(e);
                }
            };
            if !ct.trim().is_empty() {
                match self.eval_arith_soft(&ct, "((") {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(()) => {
                        self.loop_depth -= 1;
                        return Ok(1);
                    }
                }
            }
            let r = self.run_list(body);
            if self.loop_ctl(r, &mut st)? {
                break;
            }
            let stp = match self.expand_str(step) {
                Ok(c) => c,
                Err(e) => {
                    self.loop_depth -= 1;
                    return Err(e);
                }
            };
            if !stp.trim().is_empty() && self.eval_arith_soft(&stp, "((").is_err() {
                self.loop_depth -= 1;
                return Ok(1);
            }
        }
        self.loop_depth -= 1;
        Ok(st)
    }

    fn run_select(&mut self, var: &str, words: Option<&[Word]>, body: &List) -> R<i32> {
        let items: Vec<String> = match words {
            Some(ws) => self.expand_words(ws)?,
            None => self.args.clone(),
        };
        if items.is_empty() {
            return Ok(0);
        }
        let mut st = 0;
        self.loop_depth += 1;
        let mut redraw = true;
        loop {
            if redraw {
                self.select_menu(&items);
                redraw = false;
            }
            let ps3 = self.var_str("PS3").unwrap_or_else(|| "#? ".to_string());
            self.err(&ps3);
            let line = match self.read_line_raw(0) {
                Some(l) => l,
                None => {
                    self.loop_depth -= 1;
                    return Ok(1);
                }
            };
            self.set_raw("REPLY", &line);
            let t = line.trim();
            if t.is_empty() {
                redraw = true;
                continue;
            }
            let choice = match t.parse::<usize>() {
                Ok(n) if n >= 1 && n <= items.len() => items[n - 1].clone(),
                _ => String::new(),
            };
            let _ = self.assign_var(var, None, choice, false);
            let r = self.run_list(body);
            if self.loop_ctl(r, &mut st)? {
                break;
            }
        }
        self.loop_depth -= 1;
        Ok(st)
    }

    fn select_menu(&mut self, items: &[String]) {
        let cols = self
            .var_str("COLUMNS")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(80);
        let n = items.len();
        let width_num = n.to_string().len();
        let maxlen = items.iter().map(|s| s.chars().count()).max().unwrap_or(0) + width_num + 2;
        let colw = maxlen + 2;
        let ncols = (cols / colw).max(1);
        let nrows = n.div_ceil(ncols);
        let mut out = String::new();
        for r in 0..nrows {
            for c in 0..ncols {
                let i = r + c * nrows;
                if i >= n {
                    break;
                }
                let cell = format!("{:>w$}) {}", i + 1, items[i], w = width_num);
                out.push_str(&cell);
                let pad = colw.saturating_sub(cell.chars().count());
                if i + nrows < n {
                    out.push_str(&" ".repeat(pad));
                }
            }
            out.push('\n');
        }
        self.err(&out);
    }

    /// Reads one line from `fd` a byte at a time (so nothing beyond the newline is consumed).
    pub fn read_line_raw(&mut self, fd: i32) -> Option<String> {
        let mut buf: Vec<u8> = Vec::new();
        let mut b = [0u8; 1];
        loop {
            match sys::read_(fd, &mut b) {
                Ok(0) => {
                    if buf.is_empty() {
                        return None;
                    }
                    break;
                }
                Ok(_) => {
                    if b[0] == b'\n' {
                        break;
                    }
                    buf.push(b[0]);
                }
                Err(e) if e.raw_os_error() == Some(sys::EINTR) => {
                    if traps::any_pending() {
                        let _ = self.check_signals();
                    }
                    continue;
                }
                Err(_) => return None,
            }
        }
        Some(bytes::decode_vec(buf))
    }

    fn run_case(&mut self, word: &Word, arms: &[CaseArm]) -> R<i32> {
        self.debug_trap()?;
        let w = self.expand_str(word)?;
        if self.opts.xtrace {
            self.xtrace_words(&["case".to_string(), w.clone(), "in".to_string()]);
        }
        let ext = self.shopts.extglob;
        let nocase = self.shopts.nocasematch;
        let mut i = 0;
        let mut forced = false;
        let mut st = 0;
        while i < arms.len() {
            let arm = &arms[i];
            let mut hit = forced;
            if !hit {
                for p in &arm.pats {
                    let pat = self.expand_pattern(p, false)?;
                    if glob::matches(&pat, &w, ext, nocase) {
                        hit = true;
                        break;
                    }
                }
            }
            if hit {
                st = self.run_list(&arm.body)?;
                match arm.end {
                    CaseEnd::Break => return Ok(st),
                    CaseEnd::Fall => {
                        forced = true;
                    }
                    CaseEnd::Test => {
                        forced = false;
                    }
                }
            }
            i += 1;
        }
        Ok(st)
    }

    // ----- functions -------------------------------------------------------------------------

    fn define_function(&mut self, name: &str, body: &Rc<Command>, line: u32) -> R<i32> {
        if let Some(old) = self.funcs.get(name) {
            if old.readonly {
                self.builtin_msg(name, "readonly function");
                return Ok(1);
            }
        }
        if self.mode.restricted && false {
            return Ok(1);
        }
        let (export, trace) = self
            .funcs
            .get(name)
            .map(|f| (f.export, f.trace))
            .unwrap_or((false, false));
        let def = FuncDef {
            body: body.clone(),
            file: self.current_file().to_string(),
            line,
            export,
            readonly: false,
            trace,
        };
        self.funcs.insert(name.to_string(), Rc::new(def));
        Ok(0)
    }

    pub fn call_function(&mut self, name: &str, def: Rc<FuncDef>, args: Vec<String>) -> R<i32> {
        if self.frames.len() >= self.func_nest_limit() {
            let lim = self.func_nest_limit();
            self.msg(&format!(
                "{}: maximum function nesting level exceeded ({})",
                name, lim
            ));
            self.status = 1;
            return Err(Ctl::Abort);
        }
        let saved_args = std::mem::replace(&mut self.args, args);
        self.frames.push(Frame {
            name: name.to_string(),
            kind: FrameKind::Func,
            call_line: self.lineno,
            caller_file: self.current_file().to_string(),
            saved_args: None,
        });
        self.src_stack.push(def.file.clone());
        self.vars.push_scope(true);
        let saved_loop = self.loop_depth;
        let saved_noerr = self.noerrexit;
        let trace = def.trace || self.opts.functrace;
        let mut r = self.run_command(&def.body);
        if let Err(Ctl::Return(n)) = r {
            r = Ok(n);
        }
        if trace && self.traps.ret.is_some() {
            if let Ok(st) = r {
                self.status = st;
            }
            if let Err(e) = self.run_pseudo_trap(traps::Pseudo::Return) {
                r = Err(e);
            }
        }
        self.noerrexit = saved_noerr;
        self.loop_depth = saved_loop;
        self.vars.pop_scope();
        self.src_stack.pop();
        self.frames.pop();
        self.args = saved_args;
        r
    }

    fn func_nest_limit(&mut self) -> usize {
        match self
            .vars
            .get("FUNCNEST")
            .and_then(|v| v.scalar())
            .and_then(|s| s.parse::<usize>().ok())
        {
            Some(n) if n > 0 => n,
            _ => 4000,
        }
    }

    // ----- xtrace ----------------------------------------------------------------------------

    pub fn ps4_text(&mut self) -> String {
        let ps4 = self.var_str("PS4").unwrap_or_else(|| "+ ".to_string());
        let expanded = if ps4.contains('$') || ps4.contains('`') {
            let w = crate::parser::heredoc_text(&ps4);
            let saved = self.opts.xtrace;
            self.opts.xtrace = false;
            let r = self.expand_str(&w).unwrap_or_else(|_| ps4.clone());
            self.opts.xtrace = saved;
            r
        } else {
            ps4
        };
        let mut chars = expanded.chars();
        match chars.next() {
            Some(first) => {
                let mut out = String::new();
                for _ in 0..self.ps4_depth + 1 {
                    out.push(first);
                }
                out.push_str(chars.as_str());
                out
            }
            None => String::new(),
        }
    }

    pub fn xtrace_words(&mut self, parts: &[String]) {
        if !self.opts.xtrace {
            return;
        }
        let mut line = self.ps4_text();
        let q: Vec<String> = parts.iter().map(|p| crate::quote::xtrace(p)).collect();
        line.push_str(&q.join(" "));
        line.push('\n');
        self.err(&line);
    }

    pub fn xtrace_text(&mut self, text: &str) {
        if !self.opts.xtrace {
            return;
        }
        let mut line = self.ps4_text();
        line.push_str(text);
        line.push('\n');
        self.err(&line);
    }

    // ----- assignments -----------------------------------------------------------------------

    pub fn eval_assign(&mut self, a: &Assign) -> R<EvAssign> {
        let sub = match &a.sub {
            Some(w) => Some(self.expand_str(w)?),
            None => None,
        };
        let val = match &a.value {
            AssignVal::Scalar(w) => DVal::Scalar(self.expand_str(w)?),
            AssignVal::Array(elems) => {
                let mut out = Vec::new();
                for e in elems {
                    match &e.key {
                        Some(k) => {
                            let key = self.expand_str(k)?;
                            let v = self.expand_str(&e.val)?;
                            out.push((Some(key), v, e.append));
                        }
                        None => {
                            let mut v = Vec::new();
                            self.expand_word_into(&e.val, &mut v)?;
                            for s in v {
                                out.push((None, s, false));
                            }
                        }
                    }
                }
                DVal::Array(out)
            }
        };
        Ok(EvAssign {
            name: a.name.clone(),
            sub,
            append: a.append,
            val,
        })
    }

    /// Performs an evaluated assignment in the current scope. `Ok(false)`: refused.
    pub fn store_assign(&mut self, ea: &EvAssign) -> R<bool> {
        let (resolved, _) = self.resolve_ref(&ea.name);
        match &ea.val {
            DVal::Scalar(v) => {
                let key = match &ea.sub {
                    Some(raw) => Some(self.subscript_key(&resolved, raw)?),
                    None => None,
                };
                self.assign_var(&ea.name, key, v.clone(), ea.append)
            }
            DVal::Array(elems) => {
                if ea.sub.is_some() {
                    self.builtin_msg(&ea.name, "cannot assign list to array member");
                    return Ok(false);
                }
                let mut items: Vec<(Option<Key>, String)> = Vec::with_capacity(elems.len());
                for (k, v, _) in elems {
                    let key = match k {
                        Some(raw) => Some(self.subscript_key(&resolved, raw)?),
                        None => None,
                    };
                    items.push((key, v.clone()));
                }
                self.assign_array(&ea.name, items, ea.append, false)
            }
        }
    }

    pub fn do_assign(&mut self, a: &Assign) -> R<bool> {
        let ea = self.eval_assign(a)?;
        self.store_assign(&ea)
    }

    // ----- simple commands -------------------------------------------------------------------

    fn expand_args(&mut self, s: &Simple) -> R<(Vec<String>, Vec<DArg>)> {
        let mut argv: Vec<String> = Vec::with_capacity(s.args.len());
        let mut dargs: Vec<DArg> = Vec::new();
        if !s.decl {
            for a in &s.args {
                if let Arg::Word(w) = a {
                    self.expand_word_into(w, &mut argv)?;
                }
            }
            return Ok((argv, dargs));
        }
        // declaration commands: keep the structure of assignment arguments
        for a in &s.args {
            match a {
                Arg::Word(w) => {
                    let before = argv.len();
                    self.expand_word_into(w, &mut argv)?;
                    for x in &argv[before..] {
                        dargs.push(DArg::Word(x.clone()));
                    }
                }
                Arg::Assign(asg) => {
                    let ea = self.eval_assign(asg)?;
                    let text = DArg::Assign(ea.clone()).text();
                    argv.push(text);
                    dargs.push(DArg::Assign(ea));
                }
            }
        }
        Ok((argv, dargs))
    }

    pub fn run_simple(&mut self, c: &Command, s: &Simple, direct: bool) -> R<i32> {
        self.lineno = c.line;
        self.status_from_subst = None;
        let (argv, dargs) = self.expand_args(s)?;
        if argv.is_empty() {
            return self.run_assignments_only(c, s);
        }
        // `a=1 b=2 cmd`: temporary environment
        let temp = !s.assigns.is_empty();
        if temp {
            self.vars.push_scope(false);
            for a in &s.assigns {
                match self.eval_assign(a) {
                    Ok(ea) => {
                        if let Err(e) = self.temp_assign(&ea) {
                            self.vars.pop_scope();
                            return Err(e);
                        }
                    }
                    Err(e) => {
                        self.vars.pop_scope();
                        return Err(e);
                    }
                }
            }
        }
        if self.opts.xtrace {
            let mut parts: Vec<String> = Vec::new();
            for a in &s.assigns {
                parts.push(self.assign_trace_text(a));
            }
            parts.extend(argv.iter().cloned());
            // assignments are printed unquoted: build the line by hand
            let mut line = self.ps4_text();
            let mut first = true;
            for a in &s.assigns {
                if !first {
                    line.push(' ');
                }
                first = false;
                line.push_str(&self.assign_trace_text(a));
            }
            for x in &argv {
                if !first {
                    line.push(' ');
                }
                first = false;
                line.push_str(&crate::quote::xtrace(x));
            }
            line.push('\n');
            self.err(&line);
        }
        if self.traps.debug.is_some() || self.traps.err.is_some() {
            self.cmd_text = argv.join(" ");
        }
        if let Err(e) = self.debug_trap() {
            if temp {
                self.vars.pop_scope();
            }
            return Err(e);
        }
        self.last_arg_pending = argv.last().cloned();
        let r = self.dispatch(c, &argv, dargs, direct, !s.assigns.is_empty());
        self.cmd_hash_bypass = false;
        if temp {
            self.vars.pop_scope();
        }
        if let Some(l) = self.last_arg_pending.take() {
            self.last_arg = l;
        }
        r
    }

    fn assign_trace_text(&mut self, a: &Assign) -> String {
        match &a.value {
            AssignVal::Scalar(w) => {
                let v = self.expand_str(w).unwrap_or_default();
                format!(
                    "{}{}{}",
                    a.name,
                    if a.append { "+=" } else { "=" },
                    crate::quote::xtrace(&v)
                )
            }
            AssignVal::Array(_) => format!("{}=(...)", a.name),
        }
    }

    /// A prefix assignment: goes into the innermost (temporary) scope and is exported.
    fn temp_assign(&mut self, ea: &EvAssign) -> R<()> {
        if self.vars.get(&ea.name).is_some_and(|v| v.readonly()) {
            // the command still runs, without the assignment
            self.builtin_msg(&ea.name, "readonly variable");
            return Ok(());
        }
        if let DVal::Scalar(v) = &ea.val {
            let mut val = v.clone();
            if ea.append {
                let old = self.var_str(&ea.name).unwrap_or_default();
                val = format!("{}{}", old, val);
            }
            let attrs = self
                .vars
                .get(&ea.name)
                .map(|x| x.attrs & !(READONLY | LOCAL))
                .unwrap_or(0)
                | EXPORT;
            if attrs & INTEGER != 0 {
                if let Ok(n) = self.eval_arith(&val) {
                    val = n.to_string();
                }
            }
            if ea.name == "PATH" {
                self.cmd_hash_bypass = true;
            }
            self.vars
                .set_here(&ea.name, Var::new(Value::Str(val), attrs));
        }
        Ok(())
    }

    fn run_assignments_only(&mut self, c: &Command, s: &Simple) -> R<i32> {
        let scope = if c.redirs.is_empty() {
            None
        } else {
            match self.apply_redirs(&c.redirs, RMode::Save)? {
                Some(sc) => Some(sc),
                None => return Ok(1),
            }
        };
        let mut st = 0;
        let mut failed = false;
        if self.opts.xtrace && !s.assigns.is_empty() {
            let mut line = self.ps4_text();
            let mut first = true;
            for a in &s.assigns {
                if !first {
                    line.push(' ');
                }
                first = false;
                line.push_str(&self.assign_trace_text(a));
            }
            line.push('\n');
            self.err(&line);
        }
        if !s.assigns.is_empty() {
            if let Err(e) = self.debug_trap() {
                if let Some(sc) = scope {
                    self.restore_redirs(sc);
                }
                return Err(e);
            }
        }
        self.readonly_hit = false;
        for a in &s.assigns {
            self.status_from_subst = None;
            match self.do_assign(a) {
                Ok(true) => {}
                Ok(false) => {
                    failed = true;
                    break;
                }
                Err(e) => {
                    if let Some(sc) = scope {
                        self.restore_redirs(sc);
                    }
                    return Err(e);
                }
            }
        }
        let readonly_abort = failed && std::mem::take(&mut self.readonly_hit);
        if failed {
            st = 1;
        } else if let Some(sub) = self.status_from_subst.take() {
            st = sub;
        } else if s.assigns.is_empty() {
            // only redirections (or nothing at all): the status of a command substitution in them
            st = 0;
        }
        if let Some(sc) = scope {
            self.restore_redirs(sc);
        }
        self.cleanup_procsubs();
        if readonly_abort {
            // an assignment to a readonly variable ends the command line
            self.status = 1;
            return if self.opts.posix && !self.mode.interactive {
                Err(Ctl::Exit(1))
            } else {
                Err(Ctl::Abort)
            };
        }
        Ok(st)
    }

    /// Runs the command named by `argv[0]`.
    fn dispatch(
        &mut self,
        c: &Command,
        argv: &[String],
        dargs: Vec<DArg>,
        direct: bool,
        has_prefix: bool,
    ) -> R<i32> {
        let name = argv[0].as_str();
        let posix_special = self.opts.posix && super::builtins::is_special_builtin(name);
        let lookup = self.lookup(name, posix_special);
        let st = match lookup {
            Lookup::Function(def) => {
                let scope = match self.apply_redirs(&c.redirs, RMode::Save)? {
                    Some(s) => s,
                    None => {
                        self.cleanup_procsubs();
                        return Ok(1);
                    }
                };
                let r = self.call_function(name, def, argv[1..].to_vec());
                self.restore_redirs(scope);
                self.cleanup_procsubs();
                r
            }
            Lookup::Builtin => {
                let is_exec = name == "exec"
                    || (name == "command" && argv.get(1).map(String::as_str) == Some("exec"));
                let mode = if is_exec && argv.len() == if name == "exec" { 1 } else { 2 } {
                    RMode::Permanent
                } else {
                    RMode::Save
                };
                let scope = match self.apply_redirs(&c.redirs, mode)? {
                    Some(s) => s,
                    None => {
                        self.cleanup_procsubs();
                        return Ok(1);
                    }
                };
                self.builtin_depth += 1;
                let r = self.run_builtin(name, argv, dargs);
                self.builtin_depth -= 1;
                self.restore_redirs(scope);
                self.cleanup_procsubs();
                r
            }
            Lookup::External(path) => {
                let st = if direct {
                    match self.apply_redirs(&c.redirs, RMode::Permanent)? {
                        Some(_) => {}
                        None => return Ok(1),
                    }
                    self.exec_here(&path, argv)
                } else {
                    let redirs = &c.redirs;
                    let argv_v = argv.to_vec();
                    let path_c = path.clone();
                    self.fork_fg(move |sh| {
                        match sh.apply_redirs(redirs, RMode::Permanent) {
                            Ok(Some(_)) => {}
                            Ok(None) => return Ok(1),
                            Err(e) => return Err(e),
                        }
                        Ok(sh.exec_here(&path_c, &argv_v))
                    })?
                };
                self.cleanup_procsubs();
                Ok(st)
            }
            Lookup::NotFound => {
                let scope = match self.apply_redirs(&c.redirs, RMode::Save)? {
                    Some(s) => s,
                    None => {
                        self.cleanup_procsubs();
                        return Ok(1);
                    }
                };
                let r = self.command_not_found(argv);
                self.restore_redirs(scope);
                self.cleanup_procsubs();
                r
            }
            Lookup::Error(code) => {
                self.cleanup_procsubs();
                Ok(code)
            }
        };
        let _ = has_prefix;
        st
    }

    // ----- background commands ---------------------------------------------------------------

    fn run_async(&mut self, item: &Item) -> R<i32> {
        let ao = &item.and_or;
        let text = item.text.to_string();
        let simple_pipe = ao.rest.is_empty() && !ao.first.negate && ao.first.time.is_none();
        if simple_pipe && ao.first.cmds.len() > 1 {
            let (id, pids) = self.launch_pipeline(&ao.first, false, &text)?;
            let last = pids.last().copied().unwrap_or(0);
            self.last_bg = last;
            self.announce_bg(id, &pids);
            return Ok(0);
        }
        let monitor = self.job_control_on();
        let pg = if monitor {
            Pg::New { fg: false }
        } else {
            Pg::Inherit
        };
        let single: Option<Rc<Command>> = if simple_pipe {
            Some(ao.first.cmds[0].clone())
        } else {
            None
        };
        let pid = match self.fork_with(pg, |sh| {
            sh.async_child_setup(monitor);
            match &single {
                Some(c) => sh.run_child_command(c),
                None => sh.run_and_or(ao),
            }
        }) {
            Ok(p) => p,
            Err(e) => {
                self.msg(&format!("fork: {}", sys::io_message(&e)));
                return Ok(1);
            }
        };
        let pgid = if monitor { pid } else { sys::getpgid_(0) };
        let id = self.jobs.add(pgid, &[pid], &text, false, monitor);
        self.last_bg = pid;
        self.announce_bg(id, &[pid]);
        Ok(0)
    }

    fn announce_bg(&mut self, id: u32, pids: &[i32]) {
        if self.mode.interactive && self.opts.monitor {
            let last = pids.last().copied().unwrap_or(0);
            self.err(&format!("[{}] {}\n", id, last));
        }
    }

    /// Done in the child of a background command.
    fn async_child_setup(&mut self, monitor: bool) {
        if !monitor {
            // without job control a background job ignores interrupts and reads no terminal input
            if self.traps.sigs[sys::SIGINT as usize].is_none() {
                traps::ignore(sys::SIGINT);
            }
            if self.traps.sigs[sys::SIGQUIT as usize].is_none() {
                traps::ignore(sys::SIGQUIT);
            }
            if let Ok(fd) = sys::open_(&bytes::cstring("/dev/null"), sys::O_RDONLY, 0) {
                if fd != 0 {
                    let _ = sys::dup2_(fd, 0);
                    sys::close_(fd);
                }
            }
        }
    }

    // ----- pipelines -------------------------------------------------------------------------

    fn run_multi_pipeline(&mut self, p: &Pipeline) -> R<i32> {
        let text = self.cur_text.to_string();
        if self.shopts.get("lastpipe").unwrap_or(false) && !self.job_control_on() {
            return self.run_lastpipe(p, &text);
        }
        let (id, _pids) = self.launch_pipeline(p, true, &text)?;
        let st = self.wait_job(id)?;
        Ok(st)
    }

    /// With `shopt -s lastpipe` the last command of a pipeline runs in the shell itself, reading
    /// from the pipe, so that its variable assignments stay.
    fn run_lastpipe(&mut self, p: &Pipeline, text: &str) -> R<i32> {
        let n = p.cmds.len();
        let (id, _pids, rfd) = self.launch_pipeline_ex(p, true, text, true)?;
        let saved = sys::dup_min(0, 10, true).ok();
        if rfd >= 0 {
            let _ = sys::dup2_(rfd, 0);
            sys::close_(rfd);
        }
        let result = self.run_command(&p.cmds[n - 1]);
        if let Some(s) = saved {
            let _ = sys::dup2_(s, 0);
            sys::close_(s);
        }
        let waited = self.wait_job(id);
        let last = result?;
        waited?;
        let mut statuses = self.pipestatus.clone();
        statuses.push(last);
        let mut st = last;
        if self.opts.pipefail {
            if let Some(&bad) = statuses.iter().rev().find(|&&s| s != 0) {
                st = bad;
            }
        }
        self.pipestatus = statuses;
        Ok(st)
    }

    /// Starts every command of a pipeline in its own process.
    pub fn launch_pipeline(&mut self, p: &Pipeline, fg: bool, text: &str) -> R<(u32, Vec<i32>)> {
        let (id, pids, _) = self.launch_pipeline_ex(p, fg, text, false)?;
        Ok((id, pids))
    }

    /// With `tail`, the last command is left to the caller and the read end of the pipe that
    /// would have fed it is returned.
    pub fn launch_pipeline_ex(
        &mut self,
        p: &Pipeline,
        fg: bool,
        text: &str,
        tail: bool,
    ) -> R<(u32, Vec<i32>, i32)> {
        let n = if tail { p.cmds.len() - 1 } else { p.cmds.len() };
        let monitor = self.job_control_on();
        let mut pids: Vec<i32> = Vec::with_capacity(n);
        let mut prev_read: i32 = -1;
        let mut pgid = 0;
        for i in 0..n {
            let last = i == n - 1 && !tail;
            let (r, w) = if !last {
                match sys::pipe_() {
                    Ok(x) => x,
                    Err(e) => {
                        self.msg(&format!(
                            "cannot make pipe for pipeline: {}",
                            sys::io_message(&e)
                        ));
                        if prev_read >= 0 {
                            sys::close_(prev_read);
                        }
                        break;
                    }
                }
            } else {
                (-1, -1)
            };
            let cmd = p.cmds[i].clone();
            let err_pipe = !last && p.err_pipe.get(i).copied().unwrap_or(false);
            let pg = if !monitor {
                Pg::Inherit
            } else if i == 0 {
                Pg::New { fg }
            } else {
                Pg::Join { pgid, fg }
            };
            let (in_fd, out_fd, close_r) = (prev_read, w, r);
            let res = self.fork_with(pg, move |sh| {
                if in_fd >= 0 {
                    let _ = sys::dup2_(in_fd, 0);
                    sys::close_(in_fd);
                }
                if out_fd >= 0 {
                    let _ = sys::dup2_(out_fd, 1);
                    if err_pipe {
                        let _ = sys::dup2_(out_fd, 2);
                    }
                    sys::close_(out_fd);
                }
                if close_r >= 0 {
                    sys::close_(close_r);
                }
                if !fg && !monitor && i == 0 {
                    sh.async_child_setup(false);
                }
                sh.run_child_command(&cmd)
            });
            if prev_read >= 0 {
                sys::close_(prev_read);
            }
            if w >= 0 {
                sys::close_(w);
            }
            prev_read = r;
            match res {
                Ok(pid) => {
                    if i == 0 {
                        pgid = if monitor { pid } else { sys::getpgid_(0) };
                    }
                    pids.push(pid);
                }
                Err(e) => {
                    self.msg(&format!("fork: {}", sys::io_message(&e)));
                    if prev_read >= 0 {
                        sys::close_(prev_read);
                        prev_read = -1;
                    }
                    break;
                }
            }
        }
        let id = self.jobs.add(pgid, &pids, text, fg, monitor);
        Ok((id, pids, if tail { prev_read } else { -1 }))
    }

    // ----- conditional expressions -----------------------------------------------------------

    pub fn eval_cond_top(&mut self, c: &Cond) -> R<bool> {
        if self.opts.xtrace {
            let text = crate::unparse::cond_text(c);
            let _ = text;
        }
        self.eval_cond(c)
    }

    pub fn eval_cond(&mut self, c: &Cond) -> R<bool> {
        match c {
            Cond::Not(x) => Ok(!self.eval_cond(x)?),
            Cond::And(a, b) => Ok(self.eval_cond(a)? && self.eval_cond(b)?),
            Cond::Or(a, b) => Ok(self.eval_cond(a)? || self.eval_cond(b)?),
            Cond::Word(w) => {
                let s = self.expand_str(w)?;
                self.xtrace_words(&["[[".to_string(), s.clone(), "]]".to_string()]);
                Ok(!s.is_empty())
            }
            Cond::Unary(op, w) => {
                let s = self.expand_str(w)?;
                self.xtrace_words(&["[[".to_string(), op.clone(), s.clone(), "]]".to_string()]);
                self.cond_unary(op, &s)
            }
            Cond::Binary(l, op, r) => self.cond_binary(l, op, r),
        }
    }

    fn cond_unary(&mut self, op: &str, s: &str) -> R<bool> {
        Ok(match op {
            "-z" => s.is_empty(),
            "-n" => !s.is_empty(),
            "-o" => self
                .opts
                .get(s)
                .or_else(|| self.shopts.get(s))
                .unwrap_or(false),
            "-v" => self.test_var_set(s),
            "-R" => self
                .vars
                .get(s)
                .is_some_and(|v| v.attrs & NAMEREF != 0 && v.is_set()),
            "-t" => match s.trim().parse::<i32>() {
                Ok(n) => sys::isatty_(n),
                Err(_) => false,
            },
            _ => super::test::file_unary(op, s).unwrap_or_default(),
        })
    }

    pub fn test_var_set(&mut self, s: &str) -> bool {
        if let (Some(i), true) = (s.find('['), s.ends_with(']')) {
            let name = &s[..i];
            let sub = &s[i + 1..s.len() - 1];
            if !is_name(name) {
                return false;
            }
            if sub == "@" || sub == "*" {
                return self.is_set(name);
            }
            return match self.subscript_key(name, sub) {
                Ok(k) => self.read_elem(name, &k).is_some(),
                Err(_) => false,
            };
        }
        if let Ok(n) = s.parse::<usize>() {
            return n >= 1 && n <= self.args.len() || (n == 0);
        }
        match s {
            "@" | "*" => !self.args.is_empty(),
            "#" | "?" | "-" | "$" | "0" | "_" => true,
            "!" => self.last_bg > 0,
            _ => is_name(s) && self.is_set(s),
        }
    }

    fn cond_binary(&mut self, l: &Word, op: &str, r: &Word) -> R<bool> {
        match op {
            "==" | "=" | "!=" => {
                let ls = self.expand_str(l)?;
                let pat = self.expand_pattern(r, false)?;
                let rs = self.expand_str(r)?;
                self.xtrace_words(&[
                    "[[".to_string(),
                    ls.clone(),
                    op.to_string(),
                    rs,
                    "]]".to_string(),
                ]);
                let m = glob::matches(&pat, &ls, self.shopts.extglob, self.shopts.nocasematch);
                Ok(if op == "!=" { !m } else { m })
            }
            "=~" => {
                let ls = self.expand_str(l)?;
                let re = self.expand_regex(r)?;
                self.xtrace_words(&[
                    "[[".to_string(),
                    ls.clone(),
                    "=~".to_string(),
                    re.clone(),
                    "]]".to_string(),
                ]);
                self.regex_match(&ls, &re)
            }
            "<" | ">" => {
                let ls = self.expand_str(l)?;
                let rs = self.expand_str(r)?;
                self.xtrace_words(&[
                    "[[".to_string(),
                    ls.clone(),
                    op.to_string(),
                    rs.clone(),
                    "]]".to_string(),
                ]);
                Ok(if op == "<" { ls < rs } else { ls > rs })
            }
            "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
                let ls = self.expand_str(l)?;
                let rs = self.expand_str(r)?;
                self.xtrace_words(&[
                    "[[".to_string(),
                    ls.clone(),
                    op.to_string(),
                    rs.clone(),
                    "]]".to_string(),
                ]);
                let a = self.eval_arith(&ls)?;
                let b = self.eval_arith(&rs)?;
                Ok(match op {
                    "-eq" => a == b,
                    "-ne" => a != b,
                    "-lt" => a < b,
                    "-le" => a <= b,
                    "-gt" => a > b,
                    _ => a >= b,
                })
            }
            "-nt" | "-ot" | "-ef" => {
                let ls = self.expand_str(l)?;
                let rs = self.expand_str(r)?;
                self.xtrace_words(&[
                    "[[".to_string(),
                    ls.clone(),
                    op.to_string(),
                    rs.clone(),
                    "]]".to_string(),
                ]);
                Ok(super::test::file_binary(op, &ls, &rs))
            }
            _ => Ok(false),
        }
    }

    /// `[[ s =~ re ]]`: sets BASH_REMATCH.
    pub fn regex_match(&mut self, text: &str, re: &str) -> R<bool> {
        let icase = self.shopts.nocasematch;
        let compiled = match self
            .cond_regex_cache
            .iter()
            .find(|(p, ic, _)| p == re && *ic == icase)
        {
            Some((_, _, r)) => r.clone(),
            None => match sys::Regex::new(re, icase) {
                Ok(r) => {
                    let r = Rc::new(r);
                    if self.cond_regex_cache.len() > 32 {
                        self.cond_regex_cache.remove(0);
                    }
                    self.cond_regex_cache
                        .push((re.to_string(), icase, r.clone()));
                    r
                }
                Err(_) => {
                    self.msg(&format!(
                        "[[: invalid regular expression `{}': Invalid regular expression",
                        re
                    ));
                    self.status = 2;
                    return Err(Ctl::Abort);
                }
            },
        };
        match compiled.find(text) {
            Some(groups) => {
                let mut m = std::collections::BTreeMap::new();
                for (i, g) in groups.iter().enumerate() {
                    let s = match g {
                        Some((a, b)) => bytes::decode(&bytes::encode(text)[*a..*b]),
                        None => String::new(),
                    };
                    m.insert(i as i64, s);
                }
                self.vars
                    .set_global("BASH_REMATCH", Var::new(Value::Arr(m), ARRAY));
                Ok(true)
            }
            None => {
                self.vars.set_global(
                    "BASH_REMATCH",
                    Var::new(Value::Arr(std::collections::BTreeMap::new()), ARRAY),
                );
                Ok(false)
            }
        }
    }
}

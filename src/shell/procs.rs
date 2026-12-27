//! Processes: command lookup, fork and exec, waiting, jobs, substitutions, coprocesses.

use super::jobs::{JState, PState};
use super::traps::Action;
use super::*;
use crate::parser::ast::{Command, List};
use std::ffi::CString;
use std::rc::Rc;

pub enum Lookup {
    Function(Rc<FuncDef>),
    Builtin,
    External(String),
    NotFound,
    /// Already reported; the status to return.
    Error(i32),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pg {
    /// Stay in the shell's process group.
    Inherit,
    /// Start a new group (job control).
    New {
        fg: bool,
    },
    Join {
        pgid: i32,
        fg: bool,
    },
}

pub struct Coproc {
    pub name: String,
    pub pid: i32,
    pub read_fd: i32,
    pub write_fd: i32,
}

pub fn is_executable(path: &str) -> bool {
    let p = bytes::path(path);
    match std::fs::metadata(&p) {
        Ok(m) => m.is_file() && sys::access(&bytes::cstring(path), sys::X_OK),
        Err(_) => false,
    }
}

pub fn is_directory(path: &str) -> bool {
    std::fs::metadata(bytes::path(path))
        .map(|m| m.is_dir())
        .unwrap_or(false)
}

const DEFAULT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

impl Shell {
    // ----- lookup ----------------------------------------------------------------------------

    pub fn path_dirs(&mut self) -> Vec<String> {
        let p = match self.var_str("PATH") {
            Some(p) => p,
            None => DEFAULT_PATH.to_string(),
        };
        p.split(':')
            .map(|s| {
                if s.is_empty() {
                    ".".to_string()
                } else {
                    s.to_string()
                }
            })
            .collect()
    }

    /// Every executable called `name` along PATH, in order (the first one when `all` is false).
    pub fn search_path(&mut self, name: &str, all: bool) -> Vec<String> {
        let mut out = Vec::new();
        for d in self.path_dirs() {
            let full = if d.ends_with('/') {
                format!("{}{}", d, name)
            } else {
                format!("{}/{}", d, name)
            };
            if is_executable(&full) {
                out.push(full);
                if !all {
                    break;
                }
            }
        }
        out
    }

    pub fn lookup(&mut self, name: &str, posix_special: bool) -> Lookup {
        if posix_special {
            return Lookup::Builtin;
        }
        if name.contains('/') {
            if self.mode.restricted {
                self.msg(&format!(
                    "{}: restricted: cannot specify `/' in command names",
                    name
                ));
                return Lookup::Error(1);
            }
            return Lookup::External(name.to_string());
        }
        if let Some(f) = self.funcs.get(name) {
            return Lookup::Function(f.clone());
        }
        if super::builtins::is_builtin(name) && !self.disabled_builtins.contains(name) {
            return Lookup::Builtin;
        }
        self.lookup_external(name)
    }

    /// PATH search with the hash table.
    pub fn lookup_external(&mut self, name: &str) -> Lookup {
        let use_hash = self.opts.hashall && !self.cmd_hash_bypass;
        if use_hash {
            if let Some(e) = self.cmd_hash.get_mut(name) {
                if !self.shopts.checkhash || is_executable(&e.path) {
                    e.hits += 1;
                    return Lookup::External(e.path.clone());
                }
            }
            if self.cmd_hash.contains_key(name) {
                self.cmd_hash.remove(name);
            }
        }
        let mut denied = false;
        for d in self.path_dirs() {
            let full = if d.ends_with('/') {
                format!("{}{}", d, name)
            } else {
                format!("{}/{}", d, name)
            };
            if is_executable(&full) {
                if use_hash {
                    self.cmd_hash.insert(
                        name.to_string(),
                        HashEntry {
                            path: full.clone(),
                            hits: 1,
                        },
                    );
                }
                return Lookup::External(full);
            }
            if let Ok(m) = std::fs::metadata(bytes::path(&full)) {
                if m.is_file() {
                    denied = true;
                }
            }
        }
        if denied {
            self.msg(&format!("{}: Permission denied", name));
            return Lookup::Error(126);
        }
        Lookup::NotFound
    }

    pub fn command_not_found(&mut self, argv: &[String]) -> R<i32> {
        let name = &argv[0];
        if let Some(def) = self.funcs.get("command_not_found_handle").cloned() {
            return self.call_function("command_not_found_handle", def, argv.to_vec());
        }
        let mut text = format!("{}: command not found", name);
        if self.mode.interactive && !name.contains('/') {
            if let Some(s) = self.suggest_command(name) {
                text.push_str(&format!("\n{}Did you mean `{}'?", self.prefix(), s));
            }
        }
        self.msg(&text);
        Ok(127)
    }

    /// The closest command name to `name`, for "did you mean".
    pub fn suggest_command(&mut self, name: &str) -> Option<String> {
        if name.is_empty() || name.chars().count() > 40 {
            return None;
        }
        let mut best: Option<(usize, String)> = None;
        let limit = if name.chars().count() <= 3 { 1 } else { 2 };
        let consider = |cand: &str, best: &mut Option<(usize, String)>| {
            let d = edit_distance(name, cand, limit);
            if let Some(d) = d {
                if d > 0 && best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                    *best = Some((d, cand.to_string()));
                }
            }
        };
        for b in super::builtins::BUILTIN_NAMES {
            consider(b, &mut best);
        }
        let fnames: Vec<String> = self.funcs.keys().cloned().collect();
        for f in &fnames {
            consider(f, &mut best);
        }
        let anames: Vec<String> = self.aliases.keys().cloned().collect();
        for a in &anames {
            consider(a, &mut best);
        }
        for d in self.path_dirs() {
            if let Ok(rd) = std::fs::read_dir(bytes::path(&d)) {
                for e in rd.flatten() {
                    let n = bytes::os_to_string(&e.file_name());
                    let ln = n.chars().count() as i64 - name.chars().count() as i64;
                    if ln.abs() > limit as i64 {
                        continue;
                    }
                    consider(&n, &mut best);
                }
            }
        }
        best.map(|(_, s)| s)
    }

    // ----- fork ------------------------------------------------------------------------------

    pub fn job_control_on(&self) -> bool {
        self.opts.monitor && self.term.job_control && !self.forked
    }

    pub fn give_terminal(&mut self, pgid: i32) {
        if self.term.tty >= 0 {
            let _ = sys::tcsetpgrp_(self.term.tty, pgid);
        }
    }

    pub fn fork_with<F>(&mut self, pg: Pg, f: F) -> std::io::Result<i32>
    where
        F: FnOnce(&mut Shell) -> R<i32>,
    {
        let pid = sys::fork_()?;
        if pid == 0 {
            self.enter_child(pg);
            let r = f(self);
            let code = self.finish_child(r);
            sys::exit_now(code);
        }
        match pg {
            Pg::New { .. } => {
                let _ = sys::setpgid_(pid, pid);
            }
            Pg::Join { pgid, .. } => {
                let _ = sys::setpgid_(pid, pgid);
            }
            Pg::Inherit => {}
        }
        Ok(pid)
    }

    fn enter_child(&mut self, pg: Pg) {
        match pg {
            Pg::New { fg } => {
                let _ = sys::setpgid_(0, 0);
                if fg {
                    let me = sys::getpid_();
                    self.give_terminal(me);
                }
            }
            Pg::Join { pgid, fg } => {
                let _ = sys::setpgid_(0, pgid);
                if fg {
                    self.give_terminal(pgid);
                }
            }
            Pg::Inherit => {}
        }
        self.forked = true;
        self.subshell_level += 1;
        self.jobs = jobs::Jobs::new();
        self.coprocs.clear();
        self.procsub_pids.clear();
        // traps that run commands are not inherited; ignored signals stay ignored
        for sig in 1..=64usize {
            if let Some(Action::Run(_)) = self.traps.sigs[sig] {
                self.traps.sigs[sig] = None;
            }
        }
        self.traps.exit = None;
        if !self.opts.errtrace {
            self.traps.err = None;
        }
        if !self.opts.functrace {
            self.traps.debug = None;
            self.traps.ret = None;
        }
        self.reset_child_signals();
    }

    /// Restores default dispositions for signals the shell itself handles or ignores.
    pub fn reset_child_signals(&mut self) {
        let relevant = [
            sys::SIGHUP,
            sys::SIGINT,
            sys::SIGQUIT,
            sys::SIGTERM,
            sys::SIGTSTP,
            sys::SIGTTIN,
            sys::SIGTTOU,
            sys::SIGCHLD,
            sys::SIGWINCH,
            sys::SIGPIPE,
        ];
        for &sig in &relevant {
            match &self.traps.sigs[sig as usize] {
                Some(Action::Ignore) => {}
                _ => {
                    if !self.traps.inherited_ignored[sig as usize] {
                        traps::default(sig);
                    }
                }
            }
        }
        for sig in 1..=64usize {
            if let Some(Action::Run(_)) = self.traps.sigs[sig] {
                traps::default(sig as i32);
            }
        }
    }

    fn finish_child(&mut self, r: R<i32>) -> i32 {
        let code = match r {
            Ok(c) => c,
            Err(Ctl::Exit(c)) | Err(Ctl::Return(c)) => c,
            Err(Ctl::Break(_)) | Err(Ctl::Continue(_)) | Err(Ctl::Abort) => self.status,
        };
        let code = self.run_exit_trap(code);
        code & 0xff
    }

    /// Runs `f` in a child as a foreground job and waits for it.
    pub fn fork_fg<F>(&mut self, f: F) -> R<i32>
    where
        F: FnOnce(&mut Shell) -> R<i32>,
    {
        let monitor = self.job_control_on();
        let pg = if monitor {
            Pg::New { fg: true }
        } else {
            Pg::Inherit
        };
        let pid = match self.fork_with(pg, f) {
            Ok(p) => p,
            Err(e) => {
                self.msg(&format!("fork: {}", sys::io_message(&e)));
                return Ok(1);
            }
        };
        let pgid = if monitor { pid } else { sys::getpgid_(0) };
        let text = self.cur_text.to_string();
        let id = self.jobs.add(pgid, &[pid], &text, true, monitor);
        self.wait_job(id)
    }

    // ----- waiting ---------------------------------------------------------------------------

    pub fn wait_job(&mut self, id: u32) -> R<i32> {
        let (pgid, own) = match self.jobs.get(id) {
            Some(j) => (j.pgid, j.own_group),
            None => return Ok(self.status),
        };
        let monitor = self.job_control_on() && own;
        if monitor {
            self.give_terminal(pgid);
        }
        loop {
            let (state, first_running) = match self.jobs.get(id) {
                Some(j) => (
                    j.state(),
                    j.procs
                        .iter()
                        .find(|p| p.state == PState::Running)
                        .map(|p| p.pid),
                ),
                None => break,
            };
            if state != JState::Running {
                break;
            }
            let r = if monitor {
                sys::waitpid_(-pgid, sys::WUNTRACED)
            } else {
                match first_running {
                    Some(pid) => sys::waitpid_(pid, 0),
                    None => break,
                }
            };
            match r {
                Ok(Some((pid, raw))) => {
                    self.jobs.update(pid, raw);
                }
                Ok(None) => {}
                Err(e) => match e.raw_os_error() {
                    Some(sys::EINTR) => continue,
                    _ => {
                        // the children are gone (reaped elsewhere)
                        if let Some(j) = self.jobs.get_mut(id) {
                            for p in j.procs.iter_mut() {
                                if p.state == PState::Running {
                                    p.state = PState::Exited(127);
                                }
                            }
                        }
                        break;
                    }
                },
            }
        }
        let job = match self.jobs.get(id) {
            Some(j) => j.clone(),
            None => return Ok(self.status),
        };
        if monitor {
            let shell_pgid = self.term.pgid;
            self.give_terminal(shell_pgid);
            if job.state() == JState::Stopped {
                if let Ok(t) = sys::tc_get(self.term.tty) {
                    if let Some(j) = self.jobs.get_mut(id) {
                        j.tmodes = Some(t);
                    }
                }
            }
            if let Some(m) = self.term.modes {
                let _ = sys::tc_set(self.term.tty, sys::TCSADRAIN, &m);
            }
        }
        match job.state() {
            JState::Stopped => {
                if let Some(j) = self.jobs.get_mut(id) {
                    j.fg = false;
                    j.notified = true;
                }
                self.jobs.make_current(id);
                let st = 128 + job.stop_sig;
                if self.mode.interactive {
                    let line = self.format_job_line(&job, true, false);
                    self.err(&format!("\n{}\n", line));
                }
                self.pipestatus = job.statuses();
                Ok(st)
            }
            _ => {
                let statuses = job.statuses();
                let mut st = job.status();
                if self.opts.pipefail {
                    if let Some(&bad) = statuses.iter().rev().find(|&&s| s != 0) {
                        st = bad;
                    }
                }
                self.pipestatus = statuses;
                self.report_fg_signal(&job);
                self.jobs.remove(id);
                if self.mode.interactive && self.shopts.checkwinsize {
                    self.update_window_size();
                }
                Ok(st)
            }
        }
    }

    /// Messages for foreground jobs that died from a signal (other than the usual SIGINT/SIGPIPE).
    fn report_fg_signal(&mut self, job: &jobs::Job) {
        if let Some((sig, core)) = job.killed_by() {
            if sig == sys::SIGINT || sig == sys::SIGPIPE {
                if sig == sys::SIGINT && self.mode.interactive {
                    self.err("\n");
                }
                return;
            }
            let mut desc = signals::description(sig);
            if core {
                desc.push_str(" (core dumped)");
            }
            if self.mode.interactive {
                self.err(&format!("{}{}\n", desc, ""));
            } else {
                let pid = job.procs.last().map(|p| p.pid).unwrap_or(0);
                let line = format!("{}{} {:<20} {}\n", self.prefix(), pid, desc, job.text);
                // bash pads the description so that the command lines up
                let line = line.replacen(&format!("{} ", pid), &format!("{:>5} ", pid), 1);
                self.err(&line);
            }
        }
    }

    /// Collects the state of background children without blocking.
    pub fn reap_background(&mut self) {
        let monitor = self.job_control_on();
        let mut pids: Vec<i32> = Vec::new();
        for j in &self.jobs.list {
            if j.fg {
                continue;
            }
            for p in &j.procs {
                if p.state == PState::Running {
                    pids.push(p.pid);
                }
            }
        }
        let flags = sys::WNOHANG
            | if monitor {
                sys::WUNTRACED | sys::WCONTINUED
            } else {
                0
            };
        for pid in pids {
            loop {
                match sys::waitpid_(pid, flags) {
                    Ok(Some((p, raw))) => {
                        self.jobs.update(p, raw);
                        if sys::wifstopped(raw) || sys::wifcontinued(raw) {
                            continue;
                        }
                        break;
                    }
                    Ok(None) => break,
                    Err(e) if e.raw_os_error() == Some(sys::EINTR) => continue,
                    Err(_) => {
                        // not our child any more
                        let raw = 0;
                        self.jobs.update(pid, raw);
                        break;
                    }
                }
            }
        }
        let leftover = std::mem::take(&mut self.procsub_pids);
        for pid in leftover {
            if let Ok(None) = sys::waitpid_(pid, sys::WNOHANG) {
                self.procsub_pids.push(pid)
            }
        }
        for c in std::mem::take(&mut self.coprocs) {
            match sys::waitpid_(c.pid, sys::WNOHANG) {
                Ok(None) => self.coprocs.push(c),
                _ => {
                    sys::close_(c.read_fd);
                    sys::close_(c.write_fd);
                    self.vars.unset(&c.name);
                    self.vars.unset(&format!("{}_PID", c.name));
                }
            }
        }
    }

    pub fn update_window_size(&mut self) {
        if !self.shopts.checkwinsize {
            return;
        }
        let tty = if self.term.tty >= 0 { self.term.tty } else { 2 };
        if let Some((rows, cols)) = sys::winsize(tty) {
            if rows > 0 && cols > 0 {
                self.set_raw("LINES", &rows.to_string());
                self.set_raw("COLUMNS", &cols.to_string());
            }
        }
    }

    pub fn hangup_jobs(&mut self) {
        for j in &self.jobs.list {
            if j.state() == JState::Done {
                continue;
            }
            if j.own_group {
                let _ = sys::kill_(-j.pgid, sys::SIGHUP);
                let _ = sys::kill_(-j.pgid, sys::SIGCONT);
            } else {
                for p in &j.procs {
                    let _ = sys::kill_(p.pid, sys::SIGHUP);
                    let _ = sys::kill_(p.pid, sys::SIGCONT);
                }
            }
        }
    }

    /// `[1]+  Stopped   cmd` (the form `jobs` and the notifications use).
    pub fn format_job_line(&self, j: &jobs::Job, show_marker: bool, long: bool) -> String {
        let marker = if !show_marker {
            ' '
        } else if self.jobs.current == Some(j.id) {
            '+'
        } else if self.jobs.previous == Some(j.id) {
            '-'
        } else {
            ' '
        };
        let status = self.job_status_text(j);
        let mut text = j.text.clone();
        if j.state() == JState::Running && !j.fg && !text.trim_end().ends_with('&') {
            text.push_str(" &");
        }
        if long {
            let mut out = String::new();
            for (i, p) in j.procs.iter().enumerate() {
                let st = match p.state {
                    PState::Running => "Running".to_string(),
                    PState::Stopped(s) => {
                        if s == sys::SIGTSTP {
                            "Stopped".to_string()
                        } else {
                            format!("Stopped ({})", signals::name_with_prefix(s))
                        }
                    }
                    PState::Exited(0) => "Done".to_string(),
                    PState::Exited(c) => format!("Exit {}", c),
                    PState::Signaled(s, c) => format!(
                        "{}{}",
                        signals::description(s),
                        if c { " (core dumped)" } else { "" }
                    ),
                };
                if i == 0 {
                    out.push_str(&format!(
                        "[{}]{}  {} {:<24}{}",
                        j.id, marker, p.pid, st, text
                    ));
                } else {
                    out.push_str(&format!("\n     {} {:<24}|", p.pid, st));
                }
            }
            return out;
        }
        format!("[{}]{}  {:<24}{}", j.id, marker, status, text)
    }

    pub fn job_status_text(&self, j: &jobs::Job) -> String {
        match j.state() {
            JState::Running => "Running".to_string(),
            JState::Stopped => {
                if j.stop_sig == sys::SIGTSTP || j.stop_sig == 0 {
                    "Stopped".to_string()
                } else {
                    format!("Stopped ({})", signals::name_with_prefix(j.stop_sig))
                }
            }
            JState::Done => match j.killed_by() {
                Some((s, core)) => format!(
                    "{}{}",
                    signals::description(s),
                    if core { " (core dumped)" } else { "" }
                ),
                None => match j.status() {
                    0 => "Done".to_string(),
                    c => format!("Exit {}", c),
                },
            },
        }
    }

    /// Reports changes in background jobs (before a prompt); finished jobs leave the table.
    pub fn notify_jobs(&mut self) {
        self.reap_background();
        let ids: Vec<u32> = self.jobs.list.iter().map(|j| j.id).collect();
        let mut out = String::new();
        for id in ids {
            let j = match self.jobs.get(id) {
                Some(j) => j.clone(),
                None => continue,
            };
            match j.state() {
                JState::Done => {
                    if !j.notified && self.mode.interactive {
                        out.push_str(&self.format_job_line(&j, true, false));
                        out.push('\n');
                    }
                    self.jobs.remove(id);
                }
                JState::Stopped => {
                    if !j.notified {
                        out.push_str(&self.format_job_line(&j, true, false));
                        out.push('\n');
                        if let Some(jm) = self.jobs.get_mut(id) {
                            jm.notified = true;
                        }
                    }
                }
                JState::Running => {}
            }
        }
        if !out.is_empty() {
            self.err(&out);
        }
    }

    // ----- exec ------------------------------------------------------------------------------

    /// Replaces this process with the program. Only returns (with a status) when that failed.
    pub fn exec_here(&mut self, path: &str, argv: &[String]) -> i32 {
        let envp = self.child_env();
        self.exec_with(path, argv, envp)
    }

    /// Like `exec_here` with an explicit environment.
    pub fn exec_with(&mut self, path: &str, argv: &[String], envp: Vec<CString>) -> i32 {
        self.reset_child_signals();
        let cpath = bytes::cstring(path);
        let cargv: Vec<CString> = argv.iter().map(|a| bytes::cstring(a)).collect();
        if path.contains('/') && is_directory(path) {
            self.msg(&format!("{}: Is a directory", path));
            return 126;
        }
        let e = sys::exec(&cpath, &cargv, &envp);
        let code = e.raw_os_error().unwrap_or(0);
        if code == sys::ENOEXEC {
            return self.exec_script(path, argv, &envp);
        }
        let name = argv.first().map(|s| s.as_str()).unwrap_or(path);
        let _ = name;
        let (msg, st) = match code {
            sys::ENOENT => ("No such file or directory".to_string(), 127),
            sys::ENOTDIR => ("Not a directory".to_string(), 126),
            _ => (sys::strerror(code), 126),
        };
        self.msg(&format!("{}: {}", path, msg));
        st
    }

    /// Runs an already resolved command (no redirections): used by `command`, `jobs -x`, ...
    pub fn run_resolved(&mut self, lookup: Lookup, argv: &[String]) -> R<i32> {
        match lookup {
            Lookup::Function(def) => self.call_function(&argv[0], def, argv[1..].to_vec()),
            Lookup::Builtin => {
                self.builtin_depth += 1;
                let r = self.run_builtin(&argv[0], argv, Vec::new());
                self.builtin_depth -= 1;
                r
            }
            Lookup::External(path) => {
                let argv_v = argv.to_vec();
                self.fork_fg(move |sh| Ok(sh.exec_here(&path, &argv_v)))
            }
            Lookup::NotFound => self.command_not_found(argv),
            Lookup::Error(code) => Ok(code),
        }
    }

    /// A file without a `#!` line: run it with this shell.
    fn exec_script(&mut self, path: &str, argv: &[String], envp: &[CString]) -> i32 {
        // refuse binaries
        let mut head = [0u8; 128];
        let n = match std::fs::File::open(bytes::path(path)) {
            Ok(mut f) => {
                use std::io::Read;
                f.read(&mut head).unwrap_or(0)
            }
            Err(_) => 0,
        };
        let h = &head[..n];
        let first_line = h.split(|&b| b == b'\n').next().unwrap_or(h);
        if first_line.contains(&0) {
            self.msg(&format!(
                "{}: cannot execute binary file: Exec format error",
                path
            ));
            return 126;
        }
        let exe = bytes::cstring(&self.self_exe);
        let mut a: Vec<CString> = vec![bytes::cstring(&self.self_exe_name()), bytes::cstring(path)];
        for x in &argv[1..] {
            a.push(bytes::cstring(x));
        }
        let e = sys::exec(&exe, &a, envp);
        self.msg(&format!("{}: {}", path, sys::io_message(&e)));
        126
    }

    fn self_exe_name(&self) -> String {
        "mitos".to_string()
    }

    // ----- command and process substitution --------------------------------------------------

    pub fn command_substitution(&mut self, list: &Rc<List>) -> R<String> {
        // `$(< file)`
        if let Some(path_word) = crate::unparse::cat_file_shortcut(list) {
            let path = self.expand_str(path_word)?;
            return match std::fs::read(bytes::path(&path)) {
                Ok(data) => {
                    self.status_from_subst = Some(0);
                    Ok(finish_subst(data))
                }
                Err(e) => {
                    self.msg(&format!("{}: {}", path, sys::io_message(&e)));
                    self.status_from_subst = Some(1);
                    Ok(String::new())
                }
            };
        }
        let (r, w) = match sys::pipe_() {
            Ok(x) => x,
            Err(e) => {
                self.msg(&format!(
                    "cannot make pipe for command substitution: {}",
                    sys::io_message(&e)
                ));
                self.status = 1;
                return Err(Ctl::Abort);
            }
        };
        let l = list.clone();
        let pid = match self.fork_with(Pg::Inherit, move |sh| {
            let _ = sys::dup2_(w, 1);
            sys::close_(w);
            sys::close_(r);
            sh.ps4_depth += 1;
            if !sh.shopts.inherit_errexit {
                sh.opts.errexit = false;
            }
            sh.noerrexit = 0;
            sh.run_list(&l)
        }) {
            Ok(p) => p,
            Err(e) => {
                sys::close_(r);
                sys::close_(w);
                self.msg(&format!(
                    "cannot make child for command substitution: {}",
                    sys::io_message(&e)
                ));
                self.status = 1;
                return Err(Ctl::Abort);
            }
        };
        sys::close_(w);
        let mut data: Vec<u8> = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match sys::read_(r, &mut buf) {
                Ok(0) => break,
                Ok(n) => data.extend_from_slice(&buf[..n]),
                Err(e) if e.raw_os_error() == Some(sys::EINTR) => continue,
                Err(_) => break,
            }
        }
        sys::close_(r);
        let st = loop {
            match sys::waitpid_(pid, 0) {
                Ok(Some((_, raw))) => {
                    break if sys::wifsignaled(raw) {
                        128 + sys::wtermsig(raw)
                    } else {
                        sys::wexitstatus(raw)
                    };
                }
                Ok(None) => continue,
                Err(e) if e.raw_os_error() == Some(sys::EINTR) => continue,
                Err(_) => break 127,
            }
        };
        self.status_from_subst = Some(st);
        self.status = st;
        Ok(finish_subst(data))
    }

    pub fn process_substitution(&mut self, input: bool, list: &Rc<List>) -> R<String> {
        let (r, w) = match sys::pipe_() {
            Ok(x) => x,
            Err(e) => {
                self.msg(&format!(
                    "cannot make pipe for process substitution: {}",
                    sys::io_message(&e)
                ));
                self.status = 1;
                return Err(Ctl::Abort);
            }
        };
        let l = list.clone();
        let (child_end, parent_end) = if input { (w, r) } else { (r, w) };
        let target = if input { 1 } else { 0 };
        let pid = match self.fork_with(Pg::Inherit, move |sh| {
            let _ = sys::dup2_(child_end, target);
            sys::close_(r);
            sys::close_(w);
            sh.run_list(&l)
        }) {
            Ok(p) => p,
            Err(e) => {
                sys::close_(r);
                sys::close_(w);
                self.msg(&format!(
                    "cannot make child for process substitution: {}",
                    sys::io_message(&e)
                ));
                self.status = 1;
                return Err(Ctl::Abort);
            }
        };
        sys::close_(child_end);
        sys::set_cloexec(parent_end, false);
        self.procsubs.push((parent_end, pid));
        Ok(format!("/dev/fd/{}", parent_end))
    }

    pub fn cleanup_procsubs(&mut self) {
        if self.procsubs.is_empty() {
            return;
        }
        for (fd, pid) in std::mem::take(&mut self.procsubs) {
            sys::close_(fd);
            if let Ok(None) = sys::waitpid_(pid, sys::WNOHANG) {
                self.procsub_pids.push(pid)
            }
        }
    }

    // ----- coprocesses -----------------------------------------------------------------------

    pub fn run_coproc(&mut self, name: Option<&str>, body: &Rc<Command>) -> R<i32> {
        let name = name.unwrap_or("COPROC").to_string();
        let (in_r, in_w) = match sys::pipe_() {
            Ok(x) => x,
            Err(_) => return Ok(1),
        };
        let (out_r, out_w) = match sys::pipe_() {
            Ok(x) => x,
            Err(_) => return Ok(1),
        };
        let b = body.clone();
        let pid = match self.fork_with(Pg::Inherit, move |sh| {
            let _ = sys::dup2_(in_r, 0);
            let _ = sys::dup2_(out_w, 1);
            for fd in [in_r, in_w, out_r, out_w] {
                if fd > 1 {
                    sys::close_(fd);
                }
            }
            sh.run_child_command(&b)
        }) {
            Ok(p) => p,
            Err(e) => {
                self.msg(&format!("fork: {}", sys::io_message(&e)));
                return Ok(1);
            }
        };
        sys::close_(in_r);
        sys::close_(out_w);
        let rfd = sys::dup_min(out_r, 10, false).unwrap_or(out_r);
        let wfd = sys::dup_min(in_w, 10, false).unwrap_or(in_w);
        if rfd != out_r {
            sys::close_(out_r);
        }
        if wfd != in_w {
            sys::close_(in_w);
        }
        let mut m = std::collections::BTreeMap::new();
        m.insert(0, rfd.to_string());
        m.insert(1, wfd.to_string());
        self.vars.set_global(&name, Var::new(Value::Arr(m), ARRAY));
        self.vars
            .set_global(&format!("{}_PID", name), Var::str(&pid.to_string()));
        let pgid = sys::getpgid_(0);
        let text = self.cur_text.to_string();
        let _ = self.jobs.add(pgid, &[pid], &text, false, false);
        self.last_bg = pid;
        self.coprocs.push(Coproc {
            name,
            pid,
            read_fd: rfd,
            write_fd: wfd,
        });
        Ok(0)
    }

    // ----- terminal --------------------------------------------------------------------------

    /// Takes the controlling terminal for job control. Returns false when there is none.
    pub fn init_job_control(&mut self) -> bool {
        let tty = if sys::isatty_(0) {
            sys::dup_min(0, 100, true).or_else(|_| sys::dup_min(0, 10, true))
        } else if sys::isatty_(2) {
            sys::dup_min(2, 100, true).or_else(|_| sys::dup_min(2, 10, true))
        } else {
            match sys::open_(&bytes::cstring("/dev/tty"), sys::O_RDWR | sys::O_CLOEXEC, 0) {
                Ok(fd) => sys::dup_min(fd, 100, true).inspect(|n| {
                    sys::close_(fd);
                }),
                Err(e) => Err(e),
            }
        };
        let tty = match tty {
            Ok(t) => t,
            Err(_) => return false,
        };
        // wait until we are in the foreground
        for _ in 0..50 {
            let pgrp = sys::getpgid_(0);
            match sys::tcgetpgrp_(tty) {
                Ok(fg) if fg != pgrp => {
                    let _ = sys::kill_(-pgrp, sys::SIGTTIN);
                }
                _ => break,
            }
        }
        let me = sys::getpid_();
        if sys::getpgid_(0) != me {
            let _ = sys::setpgid_(0, me);
        }
        traps::ignore(sys::SIGTSTP);
        traps::ignore(sys::SIGTTIN);
        traps::ignore(sys::SIGTTOU);
        if sys::tcsetpgrp_(tty, me).is_err() {
            sys::close_(tty);
            return false;
        }
        self.term.tty = tty;
        self.term.pgid = me;
        self.term.job_control = true;
        self.term.modes = sys::tc_get(tty).ok();
        true
    }
}

fn finish_subst(mut data: Vec<u8>) -> String {
    data.retain(|&b| b != 0);
    while data.last() == Some(&b'\n') {
        data.pop();
    }
    bytes::decode_vec(data)
}

/// Edit distance of at most `limit` (None when larger); transpositions count as one edit.
pub fn edit_distance(a: &str, b: &str, limit: usize) -> Option<usize> {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if (a.len() as i64 - b.len() as i64).unsigned_abs() as usize > limit {
        return None;
    }
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        d[i][0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            let mut v = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    let r = d[a.len()][b.len()];
    if r <= limit {
        Some(r)
    } else {
        None
    }
}

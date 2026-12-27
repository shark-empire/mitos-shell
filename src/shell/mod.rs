//! The shell proper: state, execution, jobs, traps.

pub mod assign;
pub mod builtins;
pub mod exec;
pub mod history;
pub mod interactive;
pub mod jobs;
pub mod options;
pub mod procs;
pub mod prompt;
pub mod redir;
pub mod run;
pub mod signals;
pub mod special;
pub mod startup;
pub mod test;
pub mod traps;
pub mod vars;

use crate::bytes;
use crate::parser::ast::Command;
use crate::parser::AliasMap;
use crate::sys;
use options::{Opts, ShOpts};
use std::collections::HashSet;
use std::rc::Rc;
use vars::*;

/// Non-local control flow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ctl {
    Break(u32),
    Continue(u32),
    Return(i32),
    /// Leave the shell with this status (after the EXIT trap).
    Exit(i32),
    /// Give up on the current command line; the status is already set.
    Abort,
}

pub type R<T = i32> = Result<T, Ctl>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SrcKind {
    File,
    CommandString,
    Eval,
    Stdin,
}

#[derive(Clone, Default)]
pub struct Mode {
    pub interactive: bool,
    pub login: bool,
    pub command_string: bool,
    pub stdin_script: bool,
    pub restricted: bool,
    /// Started with the real and effective user differing (or `-p`).
    pub privileged: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FrameKind {
    Func,
    Source,
}

pub struct Frame {
    pub name: String,
    pub kind: FrameKind,
    /// Line in the caller where the function was called.
    pub call_line: u32,
    /// File the caller was executing.
    pub caller_file: String,
    pub saved_args: Option<Vec<String>>,
}

pub struct FuncDef {
    pub body: Rc<Command>,
    pub file: String,
    pub line: u32,
    pub export: bool,
    pub readonly: bool,
    pub trace: bool,
}

pub struct HashEntry {
    pub path: String,
    pub hits: u32,
}

#[derive(Default)]
pub struct TermState {
    /// The descriptor of the controlling terminal used for job control (-1: none).
    pub tty: i32,
    pub pgid: i32,
    pub modes: Option<sys::Termios>,
    pub job_control: bool,
}

pub struct Shell {
    pub vars: Vars,
    pub funcs: FastMap<String, Rc<FuncDef>>,
    pub aliases: Rc<AliasMap>,
    pub opts: Opts,
    pub shopts: ShOpts,
    pub mode: Mode,
    pub status: i32,
    pub pipestatus: Vec<i32>,
    /// Positional parameters `$1...`
    pub args: Vec<String>,
    pub arg0: String,
    pub frames: Vec<Frame>,
    /// The file being executed, innermost last, for messages and BASH_SOURCE.
    pub src_stack: Vec<String>,
    pub lineno: u32,
    pub jobs: jobs::Jobs,
    pub traps: traps::Traps,
    pub dirstack: Vec<String>,
    pub cmd_hash: FastMap<String, HashEntry>,
    pub last_bg: i32,
    pub shell_pid: i32,
    /// BASH_SUBSHELL
    pub subshell_level: u32,
    /// True in a forked child.
    pub forked: bool,
    pub loop_depth: u32,
    /// Contexts in which `set -e` does not apply (conditions, `&&` lists, `!`).
    pub noerrexit: u32,
    pub trap_depth: u32,
    pub in_pseudo_trap: bool,
    pub eval_depth: u32,
    pub source_depth: u32,
    pub start_secs: i64,
    pub start_instant: std::time::Instant,
    pub rng: u64,
    pub srandom: u64,
    pub term: TermState,
    pub disabled_builtins: HashSet<String>,
    pub last_arg: String,
    pub cmd_text: String,
    pub command_number: u64,
    /// Process substitutions in flight: descriptor to close and process to reap.
    pub procsubs: Vec<(i32, i32)>,
    /// `getopts` state: position inside the current option cluster.
    pub getopts_pos: usize,
    pub getopts_last: String,
    /// Set by the signal handler path when SIGINT interrupted a foreground wait.
    pub interrupted: bool,
    /// Commands remaining before `set -t` exits.
    pub exit_on_next: bool,
    pub sigint_seen_in_wait: bool,
    pub builtin_depth: u32,
    /// A `return` or `break` outside its construct was already reported.
    pub coprocs: Vec<crate::shell::procs::Coproc>,
    pub hist_cmd_number: u64,
    pub inherited_env_invalid: Vec<(String, String)>,
    pub exec_failed_notified: bool,
    pub ps4_depth: u32,
    pub cond_regex_cache: Vec<(String, bool, Rc<sys::Regex>)>,
    /// Text of the item being executed (job listings).
    pub cur_text: Rc<str>,
    /// Status of the last command substitution of the current simple command.
    pub status_from_subst: Option<i32>,
    pub last_arg_pending: Option<String>,
    /// A prefix assignment changed PATH: do not use the command hash.
    pub cmd_hash_bypass: bool,
    /// Process substitution children that still have to be reaped.
    pub procsub_pids: Vec<i32>,
    /// The shell executable, for running scripts without a `#!` line.
    pub self_exe: String,
    /// Source lines of the file being read (for `set -v`).
    pub echo_input: bool,
    /// The name the shell was started as (`\s` in prompts).
    pub shell_name: String,
    /// The user was told about stopped jobs once; a second `exit` leaves.
    pub exit_warned: bool,
    /// An assignment to a readonly variable was refused during the current command.
    pub readonly_hit: bool,
    pub history: history::History,
}

pub fn basename(s: &str) -> &str {
    match s.rfind('/') {
        Some(i) if i + 1 < s.len() => &s[i + 1..],
        _ => s,
    }
}

impl Shell {
    pub fn new() -> Shell {
        let now = sys::now_secs();
        let pid = sys::getpid_();
        let mut sh = Shell {
            vars: Vars::new(),
            funcs: FastMap::default(),
            aliases: Rc::new(AliasMap::new()),
            opts: Opts::new(),
            shopts: ShOpts::new(),
            mode: Mode::default(),
            status: 0,
            pipestatus: vec![0],
            args: Vec::new(),
            arg0: "mitos".to_string(),
            frames: Vec::new(),
            src_stack: vec!["mitos".to_string()],
            lineno: 0,
            jobs: jobs::Jobs::new(),
            traps: traps::Traps::new(),
            dirstack: Vec::new(),
            cmd_hash: FastMap::default(),
            last_bg: 0,
            shell_pid: pid,
            subshell_level: 0,
            forked: false,
            loop_depth: 0,
            noerrexit: 0,
            trap_depth: 0,
            in_pseudo_trap: false,
            eval_depth: 0,
            source_depth: 0,
            start_secs: now,
            start_instant: std::time::Instant::now(),
            rng: (now as u64) ^ ((pid as u64) << 16) ^ 0x9E37_79B9_7F4A_7C15,
            srandom: (now as u64).wrapping_mul(0x2545_F491_4F6C_DD1D) ^ pid as u64,
            term: TermState {
                tty: -1,
                ..Default::default()
            },
            disabled_builtins: HashSet::new(),
            last_arg: String::new(),
            cmd_text: String::new(),
            command_number: 0,
            procsubs: Vec::new(),
            getopts_pos: 0,
            getopts_last: String::new(),
            interrupted: false,
            exit_on_next: false,
            sigint_seen_in_wait: false,
            builtin_depth: 0,
            coprocs: Vec::new(),
            hist_cmd_number: 0,
            inherited_env_invalid: Vec::new(),
            exec_failed_notified: false,
            ps4_depth: 0,
            cond_regex_cache: Vec::new(),
            cur_text: Rc::from(""),
            status_from_subst: None,
            last_arg_pending: None,
            cmd_hash_bypass: false,
            procsub_pids: Vec::new(),
            self_exe: "/proc/self/exe".to_string(),
            echo_input: false,
            shell_name: "mitos".to_string(),
            exit_warned: false,
            readonly_hit: false,
            history: history::History::new(),
        };
        sh.set_default_vars();
        sh
    }

    fn set_default_vars(&mut self) {
        self.vars.set_global("IFS", Var::str(" \t\n"));
        self.vars.set_global("OPTIND", Var::str("1"));
        self.vars.set_global("PS2", Var::str("> "));
        self.vars.set_global("PS4", Var::str("+ "));
        self.vars.set_global(
            "PPID",
            Var::new(Value::Str(sys::getppid_().to_string()), READONLY),
        );
        self.vars.set_global(
            "UID",
            Var::new(Value::Str(sys::getuid_().to_string()), READONLY),
        );
        self.vars.set_global(
            "EUID",
            Var::new(Value::Str(sys::geteuid_().to_string()), READONLY),
        );
    }

    // ----- identity ------------------------------------------------------------------------

    pub fn func_depth(&self) -> usize {
        self.frames
            .iter()
            .filter(|f| f.kind == FrameKind::Func)
            .count()
    }

    pub fn current_file(&self) -> &str {
        self.src_stack.last().map(|s| s.as_str()).unwrap_or("mitos")
    }

    // ----- output --------------------------------------------------------------------------

    /// Writes to standard output; false when the write failed.
    pub fn out(&mut self, s: &str) -> bool {
        sys::write_all(1, &bytes::encode(s)).is_ok()
    }

    /// Writes to standard output, reporting a failure as `name: write error: ...`.
    pub fn out_checked(&mut self, name: &str, s: &str) -> i32 {
        match sys::write_all(1, &bytes::encode(s)) {
            Ok(()) => 0,
            Err(e) => {
                if e.raw_os_error() != Some(sys::EPIPE) {
                    self.builtin_msg(name, &format!("write error: {}", sys::io_message(&e)));
                }
                1
            }
        }
    }

    pub fn err(&mut self, s: &str) {
        let _ = sys::write_all(2, &bytes::encode(s));
    }

    /// The `name: line N: ` prefix of error messages.
    pub fn prefix(&self) -> String {
        let top_level = self.src_stack.len() <= 1 && self.eval_depth == 0;
        let outside_calls = self.source_depth == 0 && self.func_depth() == 0;
        if self.mode.interactive && (top_level || outside_calls) {
            format!("{}: ", basename(&self.arg0))
        } else {
            format!("{}: line {}: ", self.current_file(), self.lineno)
        }
    }

    /// An error message with the usual prefix.
    pub fn msg(&mut self, text: &str) {
        let line = format!("{}{}\n", self.prefix(), text);
        self.err(&line);
    }

    pub fn builtin_msg(&mut self, name: &str, text: &str) {
        self.msg(&format!("{}: {}", name, text));
    }

    /// A warning that does not use the line-number prefix.
    pub fn plain_msg(&mut self, text: &str) {
        let line = format!("{}: {}\n", basename(&self.arg0), text);
        self.err(&line);
    }
}

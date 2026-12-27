//! The interactive shell: set-up, rc files, prompts and the read-eval loop.

use super::startup::{Cli, LineResult, LineSource};
use super::*;

/// The prompt shown when `PS1` is not set.
pub const DEFAULT_PS1: &str = "[\\[\\e[1;32m\\]\\u@mitos\\[\\e[0m\\]]-[\\[\\e[1;34m\\]\\w\\[\\e[0m\\]\\[\\e[33m\\]\\G\\[\\e[0m\\]]-\\$ ";
pub const DEFAULT_PS2: &str = "> ";

impl Shell {
    /// What an interactive shell does before reading its first command.
    pub fn interactive_setup(&mut self, cli: &Cli) {
        self.opts.history = true;
        self.opts.histexpand = true;
        self.opts.emacs = !self.opts.vi;
        self.opts.monitor = true;
        if self.vars.get("PS1").is_none() {
            self.vars.set_global("PS1", Var::str(DEFAULT_PS1));
        }
        if self.vars.get("PS2").is_none() {
            self.vars.set_global("PS2", Var::str(DEFAULT_PS2));
        }
        if self.vars.get("HISTFILE").is_none() {
            if let Some(home) = self
                .var_str_plain("HOME")
                .or_else(|| sys::getpw_by_uid(sys::getuid_()).map(|p| p.dir))
            {
                self.vars.set_global(
                    "HISTFILE",
                    Var::str(&format!("{}/.mitos_history", home.trim_end_matches('/'))),
                );
            }
        }
        if self.vars.get("HISTSIZE").is_none() {
            self.vars.set_global("HISTSIZE", Var::str("500"));
        }
        if self.vars.get("HISTFILESIZE").is_none() {
            self.vars.set_global("HISTFILESIZE", Var::str("500"));
        }
        self.term.tty = -1;
        if self.init_job_control() {
            self.term.job_control = true;
        } else {
            self.opts.monitor = false;
        }
        self.update_window_size();
        self.load_history();
        let _ = cli;
    }

    /// `/etc/mitosrc` and `~/.mitosrc` (and, for a login shell, the profile files first).
    pub fn read_interactive_rc(&mut self, cli: &Cli) {
        if std::env::var_os("MITOS_NO_RC").is_some() {
            return;
        }
        let home = self
            .var_str_plain("HOME")
            .or_else(|| sys::getpw_by_uid(sys::getuid_()).map(|p| p.dir))
            .unwrap_or_default();
        if self.mode.login && !cli.noprofile {
            let _ = self.source_quietly_pub("/etc/profile");
            for name in [".mitos_profile", ".profile"] {
                let f = format!("{}/{}", home, name);
                if std::fs::metadata(bytes::path(&f))
                    .map(|m| m.is_file())
                    .unwrap_or(false)
                {
                    let _ = self.source_quietly_pub(&f);
                    break;
                }
            }
        }
        if cli.norc {
            return;
        }
        if let Some(f) = &cli.rcfile {
            let _ = self.source_quietly_pub(f);
            return;
        }
        let _ = self.source_quietly_pub("/etc/mitosrc");
        if !home.is_empty() {
            let _ = self.source_quietly_pub(&format!("{}/.mitosrc", home));
        }
    }

    pub fn source_quietly_pub(&mut self, path: &str) -> R<i32> {
        match std::fs::read(bytes::path(path)) {
            Ok(data) => {
                let r = self.source_data(path, data, None);
                match r {
                    Err(Ctl::Exit(c)) => Err(Ctl::Exit(c)),
                    other => other,
                }
            }
            Err(_) => Ok(0),
        }
    }

    pub fn run_interactive(&mut self) -> R<i32> {
        let mut src = TtySource::new();
        self.run_stream(&mut src, SrcKind::Stdin)
    }

    /// Things done before each prompt: pending traps, job notices and `PROMPT_COMMAND`.
    pub fn before_prompt(&mut self) {
        let _ = self.check_signals();
        self.reap_background();
        self.notify_jobs();
        if let Some(v) = self.vars.get("PROMPT_COMMAND").cloned() {
            let cmds: Vec<String> = match &v.value {
                Value::Str(s) => vec![s.clone()],
                Value::Arr(m) => m.values().cloned().collect(),
                _ => Vec::new(),
            };
            for c in cmds {
                if c.trim().is_empty() {
                    continue;
                }
                let saved = self.status;
                let _ = self.run_text(&c, "PROMPT_COMMAND", 1, SrcKind::Eval);
                self.status = saved;
            }
        }
    }

    pub fn prompt_ps1(&mut self) -> String {
        let ps1 = self
            .var_str("PS1")
            .unwrap_or_else(|| DEFAULT_PS1.to_string());
        self.expand_prompt_with(&ps1, true)
    }

    pub fn prompt_ps2(&mut self) -> String {
        let ps2 = self
            .var_str("PS2")
            .unwrap_or_else(|| DEFAULT_PS2.to_string());
        self.expand_prompt_with(&ps2, true)
    }
}

/// Reads lines from the terminal in its ordinary line mode.
pub struct TtySource {
    buf: Vec<u8>,
}

impl TtySource {
    pub fn new() -> TtySource {
        TtySource { buf: Vec::new() }
    }
}

fn visible(prompt: &str) -> String {
    let mut out = String::new();
    for c in prompt.chars() {
        if c != super::prompt::MARK_START && c != super::prompt::MARK_END {
            out.push(c);
        }
    }
    out
}

impl LineSource for TtySource {
    fn next_line(&mut self, sh: &mut Shell, prompt: Option<&str>) -> LineResult {
        if let Some(p) = prompt {
            sh.err(&visible(p));
        }
        loop {
            if let Some(n) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=n).collect();
                return LineResult::Line(bytes::decode_vec(line));
            }
            let mut chunk = [0u8; 1024];
            match sys::read_(0, &mut chunk) {
                Ok(0) => {
                    if self.buf.is_empty() {
                        return LineResult::Eof;
                    }
                    let line = std::mem::take(&mut self.buf);
                    return LineResult::Line(bytes::decode_vec(line));
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.raw_os_error() == Some(sys::EINTR) => {
                    if traps::is_pending(sys::SIGINT) {
                        traps::clear(sys::SIGINT);
                        sh.err("\n");
                        self.buf.clear();
                        return LineResult::Interrupted;
                    }
                    let _ = sh.check_signals();
                }
                Err(_) => return LineResult::Eof,
            }
        }
    }
}

//! Signals and traps.

use super::*;
use crate::sys::{self, Disposition};
use std::sync::atomic::{AtomicU64, Ordering};

static PENDING: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

extern "C" fn on_signal(sig: i32) {
    if (0..128).contains(&sig) {
        PENDING[(sig / 64) as usize].fetch_or(1u64 << (sig % 64), Ordering::SeqCst);
    }
}

pub fn catch(sig: i32) {
    let _ = sys::set_disposition(sig, Disposition::Catch(on_signal));
}
pub fn ignore(sig: i32) {
    let _ = sys::set_disposition(sig, Disposition::Ignore);
}
pub fn default(sig: i32) {
    let _ = sys::set_disposition(sig, Disposition::Default);
}
pub fn any_pending() -> bool {
    PENDING[0].load(Ordering::Relaxed) != 0 || PENDING[1].load(Ordering::Relaxed) != 0
}
pub fn is_pending(sig: i32) -> bool {
    PENDING[(sig / 64) as usize].load(Ordering::SeqCst) & (1u64 << (sig % 64)) != 0
}
pub fn clear(sig: i32) {
    PENDING[(sig / 64) as usize].fetch_and(!(1u64 << (sig % 64)), Ordering::SeqCst);
}
pub fn take_pending() -> Vec<i32> {
    let mut out = Vec::new();
    for (i, w) in PENDING.iter().enumerate() {
        let bits = w.swap(0, Ordering::SeqCst);
        for b in 0..64 {
            if bits & (1u64 << b) != 0 {
                out.push(i as i32 * 64 + b);
            }
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Ignore,
    Run(String),
}

#[derive(Clone)]
pub struct Traps {
    pub sigs: Vec<Option<Action>>,
    pub exit: Option<Action>,
    pub debug: Option<Action>,
    pub err: Option<Action>,
    pub ret: Option<Action>,
    /// Signals that were ignored when the shell started; a non-interactive shell cannot trap them.
    pub inherited_ignored: Vec<bool>,
}

impl Traps {
    pub fn new() -> Traps {
        Traps {
            sigs: vec![None; 65],
            exit: None,
            debug: None,
            err: None,
            ret: None,
            inherited_ignored: vec![false; 65],
        }
    }

    pub fn any_set(&self) -> bool {
        self.exit.is_some()
            || self.debug.is_some()
            || self.err.is_some()
            || self.ret.is_some()
            || self.sigs.iter().any(|s| s.is_some())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pseudo {
    Exit,
    Debug,
    Err,
    Return,
}

impl Shell {
    /// Records `action` for a real signal and installs the matching disposition.
    pub fn set_signal_trap(&mut self, sig: i32, action: Option<Action>) {
        if sig <= 0 || sig > 64 {
            return;
        }
        self.traps.sigs[sig as usize] = action.clone();
        match action {
            None => self.restore_signal_default(sig),
            Some(Action::Ignore) => ignore(sig),
            Some(Action::Run(_)) => catch(sig),
        }
    }

    /// What a signal does when no trap is set: the shell's own handling when interactive.
    pub fn restore_signal_default(&mut self, sig: i32) {
        if self.mode.interactive {
            match sig {
                sys::SIGINT | sys::SIGHUP | sys::SIGTERM | sys::SIGCHLD | sys::SIGWINCH => {
                    catch(sig)
                }
                sys::SIGQUIT | sys::SIGTSTP | sys::SIGTTIN | sys::SIGTTOU
                    if self.opts.monitor || sig == sys::SIGQUIT =>
                {
                    ignore(sig)
                }
                _ => default(sig),
            }
        } else if self.traps.inherited_ignored[sig as usize] {
            ignore(sig);
        } else {
            default(sig);
        }
    }

    pub fn trap_for(&self, p: Pseudo) -> Option<&Action> {
        match p {
            Pseudo::Exit => self.traps.exit.as_ref(),
            Pseudo::Debug => self.traps.debug.as_ref(),
            Pseudo::Err => self.traps.err.as_ref(),
            Pseudo::Return => self.traps.ret.as_ref(),
        }
    }

    /// Runs trap commands for signals that arrived since the last check.
    pub fn check_signals(&mut self) -> R<()> {
        if !any_pending() {
            return Ok(());
        }
        for sig in take_pending() {
            if sig == sys::SIGCHLD {
                self.reap_background();
            }
            if sig == sys::SIGWINCH {
                self.update_window_size();
            }
            if let Some(Some(Action::Run(cmd))) = self.traps.sigs.get(sig as usize).cloned() {
                self.run_trap_command(&cmd, sig)?;
            } else if sig == sys::SIGINT && !self.mode.interactive {
                // a non-interactive shell that caught SIGINT only to wait for a child
            } else if (sig == sys::SIGHUP || sig == sys::SIGTERM)
                && self.mode.interactive
                && self.traps.sigs[sig as usize].is_none()
            {
                self.hangup_jobs();
                return Err(Ctl::Exit(128 + sig));
            }
        }
        Ok(())
    }

    /// Runs `cmd` as a trap handler; `$?` is preserved across it.
    pub fn run_trap_command(&mut self, cmd: &str, sig: i32) -> R<()> {
        let saved = self.status;
        let saved_pipe = self.pipestatus.clone();
        let saved_lineno = self.lineno;
        self.trap_depth += 1;
        let r = self.run_text(cmd, "trap", 1, SrcKind::Eval);
        self.trap_depth -= 1;
        self.lineno = saved_lineno;
        match r {
            Ok(_) => {
                self.status = saved;
                self.pipestatus = saved_pipe;
                Ok(())
            }
            Err(Ctl::Return(n)) if self.func_depth() == 0 => {
                self.status = n;
                Ok(())
            }
            Err(e) => {
                let _ = sig;
                Err(e)
            }
        }
    }

    /// The EXIT trap, run once as the shell exits.
    pub fn run_exit_trap(&mut self, status: i32) -> i32 {
        if let Some(Action::Run(cmd)) = self.traps.exit.take() {
            self.status = status;
            return match self.run_text(&cmd, "trap", 1, SrcKind::Eval) {
                Ok(_) => self.status,
                Err(Ctl::Exit(c)) => c,
                Err(_) => self.status,
            };
        }
        status
    }

    /// Runs the DEBUG, ERR or RETURN trap if one is set (and not already running).
    pub fn run_pseudo_trap(&mut self, p: Pseudo) -> R<()> {
        let Some(Action::Run(cmd)) = self.trap_for(p).cloned() else {
            return Ok(());
        };
        if self.in_pseudo_trap {
            return Ok(());
        }
        self.in_pseudo_trap = true;
        let saved = self.status;
        let saved_lineno = self.lineno;
        let r = self.run_text(&cmd, "trap", 1, SrcKind::Eval);
        self.in_pseudo_trap = false;
        self.lineno = saved_lineno;
        match r {
            Ok(_) => {
                self.status = saved;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }
}

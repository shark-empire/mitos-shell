//! The job table.

use crate::sys::{self, Termios};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PState {
    Running,
    Stopped(i32),
    Exited(i32),
    Signaled(i32, bool),
}

#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: i32,
    pub state: PState,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JState {
    Running,
    Stopped,
    Done,
}

#[derive(Clone)]
pub struct Job {
    pub id: u32,
    pub pgid: i32,
    pub procs: Vec<Proc>,
    pub text: String,
    /// The user has been told about the state it is in.
    pub notified: bool,
    pub fg: bool,
    /// The job was started with its own process group (job control).
    pub own_group: bool,
    pub tmodes: Option<Termios>,
    /// Status of the last stop, to print "Stopped (SIGTSTP)" and friends.
    pub stop_sig: i32,
    /// `disown -h`: do not send SIGHUP when the shell exits.
    pub nohup: bool,
}

impl Job {
    pub fn state(&self) -> JState {
        if self.procs.iter().any(|p| p.state == PState::Running) {
            JState::Running
        } else if self
            .procs
            .iter()
            .any(|p| matches!(p.state, PState::Stopped(_)))
        {
            JState::Stopped
        } else {
            JState::Done
        }
    }

    /// The exit status of the job: that of its last process.
    pub fn status(&self) -> i32 {
        match self.procs.last().map(|p| p.state) {
            Some(PState::Exited(c)) => c,
            Some(PState::Signaled(s, _)) => 128 + s,
            Some(PState::Stopped(s)) => 128 + s,
            _ => 0,
        }
    }

    pub fn statuses(&self) -> Vec<i32> {
        self.procs
            .iter()
            .map(|p| match p.state {
                PState::Exited(c) => c,
                PState::Signaled(s, _) => 128 + s,
                PState::Stopped(s) => 128 + s,
                PState::Running => 0,
            })
            .collect()
    }

    /// The signal that killed the job, if it ended that way.
    pub fn killed_by(&self) -> Option<(i32, bool)> {
        self.procs.iter().find_map(|p| match p.state {
            PState::Signaled(s, core) => Some((s, core)),
            _ => None,
        })
    }

    pub fn set_proc(&mut self, pid: i32, st: PState) -> bool {
        match self.procs.iter_mut().find(|p| p.pid == pid) {
            Some(p) => {
                p.state = st;
                true
            }
            None => false,
        }
    }
}

#[derive(Default)]
pub struct Jobs {
    pub list: Vec<Job>,
    pub current: Option<u32>,
    pub previous: Option<u32>,
    /// Exit statuses of processes whose job left the table, so `wait pid` still works.
    pub done: std::collections::VecDeque<(i32, i32)>,
}

impl Jobs {
    pub fn new() -> Jobs {
        Jobs::default()
    }

    fn next_id(&self) -> u32 {
        let mut id = 1;
        while self.list.iter().any(|j| j.id == id) {
            id += 1;
        }
        id
    }

    pub fn add(&mut self, pgid: i32, pids: &[i32], text: &str, fg: bool, own_group: bool) -> u32 {
        let id = self.next_id();
        self.list.push(Job {
            id,
            pgid,
            procs: pids
                .iter()
                .map(|&pid| Proc {
                    pid,
                    state: PState::Running,
                })
                .collect(),
            text: text.to_string(),
            notified: false,
            fg,
            own_group,
            tmodes: None,
            stop_sig: 0,
            nohup: false,
        });
        if !fg {
            self.make_current(id);
        }
        id
    }

    pub fn make_current(&mut self, id: u32) {
        if self.current == Some(id) {
            return;
        }
        if self.previous == Some(id) {
            std::mem::swap(&mut self.current, &mut self.previous);
            return;
        }
        self.previous = self.current;
        self.current = Some(id);
    }

    pub fn get(&self, id: u32) -> Option<&Job> {
        self.list.iter().find(|j| j.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Job> {
        self.list.iter_mut().find(|j| j.id == id)
    }

    pub fn index_of_pid(&self, pid: i32) -> Option<usize> {
        self.list
            .iter()
            .position(|j| j.procs.iter().any(|p| p.pid == pid))
    }

    pub fn remove(&mut self, id: u32) {
        if let Some(j) = self.get(id) {
            let rec: Vec<(i32, i32)> = j
                .procs
                .iter()
                .zip(j.statuses())
                .map(|(p, s)| (p.pid, s))
                .collect();
            for r in rec {
                self.done.push_back(r);
            }
            while self.done.len() > 4096 {
                self.done.pop_front();
            }
        }
        self.list.retain(|j| j.id != id);
        if self.current == Some(id) {
            self.current = self.previous.take();
        }
        if self.previous == Some(id) {
            self.previous = None;
        }
        if self.previous.is_none() {
            // the most recent other job becomes the previous one
            self.previous = self
                .list
                .iter()
                .rev()
                .map(|j| j.id)
                .find(|&i| Some(i) != self.current);
        }
        if self.current.is_none() {
            self.current = self.list.last().map(|j| j.id);
            self.previous = self
                .list
                .iter()
                .rev()
                .map(|j| j.id)
                .find(|&i| Some(i) != self.current);
        }
    }

    /// `%n`, `%%`, `%+`, `%-`, `%string`, `%?string`, or a bare number.
    pub fn find(&self, spec: &str) -> Result<u32, String> {
        let s = spec.strip_prefix('%').unwrap_or(spec);
        if s.is_empty() || s == "%" || s == "+" {
            return self.current.ok_or_else(|| "no current job".to_string());
        }
        if s == "-" {
            return self.previous.ok_or_else(|| "no previous job".to_string());
        }
        if let Ok(n) = s.parse::<u32>() {
            return if self.get(n).is_some() {
                Ok(n)
            } else {
                Err("no such job".to_string())
            };
        }
        let (needle, anywhere) = match s.strip_prefix('?') {
            Some(r) => (r, true),
            None => (s, false),
        };
        let mut found: Vec<u32> = self
            .list
            .iter()
            .filter(|j| {
                if anywhere {
                    j.text.contains(needle)
                } else {
                    j.text.starts_with(needle)
                }
            })
            .map(|j| j.id)
            .collect();
        match found.len() {
            0 => Err("no such job".to_string()),
            1 => Ok(found.remove(0)),
            _ => Err("ambiguous job spec".to_string()),
        }
    }

    pub fn any_stopped(&self) -> bool {
        self.list.iter().any(|j| j.state() == JState::Stopped)
    }

    pub fn any_running_or_stopped(&self) -> bool {
        self.list.iter().any(|j| j.state() != JState::Done)
    }

    /// Records a wait status for `pid`; returns the job id when the pid belongs to a job.
    pub fn update(&mut self, pid: i32, raw: i32) -> Option<u32> {
        let st = if sys::wifstopped(raw) {
            PState::Stopped(sys::wstopsig(raw))
        } else if sys::wifcontinued(raw) {
            PState::Running
        } else if sys::wifsignaled(raw) {
            PState::Signaled(sys::wtermsig(raw), sys::wcoredump(raw))
        } else {
            PState::Exited(sys::wexitstatus(raw))
        };
        let idx = self.index_of_pid(pid)?;
        let job = &mut self.list[idx];
        job.set_proc(pid, st);
        if let PState::Stopped(sig) = st {
            job.stop_sig = sig;
            job.notified = false;
        }
        if st == PState::Running {
            job.notified = false;
        }
        Some(job.id)
    }
}

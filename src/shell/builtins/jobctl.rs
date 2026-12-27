//! Job control and signal built-ins: jobs, fg, bg, wait, kill, disown, suspend, trap.

use super::*;
use crate::parser::is_name;
use crate::quote;
use crate::shell::jobs::{JState, PState};
use crate::shell::signals;
use crate::shell::traps::{self, Action};

/// `kill -l` / `trap -l` listing: five `NN) SIGNAME` cells per row.
pub fn signal_table() -> String {
    let mut out = String::new();
    let mut col = 0;
    for n in 1..=signals::MAX {
        if n == 32 || n == 33 {
            continue;
        }
        if col > 0 {
            out.push('\t');
        }
        out.push_str(&format!("{:>2}) {}", n, signals::name_with_prefix(n)));
        col += 1;
        if col == 5 {
            out.push('\n');
            col = 0;
        }
    }
    if col > 0 {
        out.push('\n');
    }
    out
}

/// Splits the text of a pipeline at its top-level `|` into the commands of each process.
pub fn split_pipeline_text(text: &str, n: usize) -> Vec<String> {
    if n <= 1 {
        return vec![text.to_string()];
    }
    let chars: Vec<char> = text.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let (mut sq, mut dq, mut depth) = (false, false, 0i32);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if sq {
            cur.push(c);
            if c == '\'' {
                sq = false;
            }
        } else if dq {
            cur.push(c);
            if c == '\\' && i + 1 < chars.len() {
                i += 1;
                cur.push(chars[i]);
            } else if c == '"' {
                dq = false;
            }
        } else {
            match c {
                '\'' => {
                    sq = true;
                    cur.push(c);
                }
                '"' => {
                    dq = true;
                    cur.push(c);
                }
                '\\' => {
                    cur.push(c);
                    if i + 1 < chars.len() {
                        i += 1;
                        cur.push(chars[i]);
                    }
                }
                '(' | '{' => {
                    depth += 1;
                    cur.push(c);
                }
                ')' | '}' => {
                    depth -= 1;
                    cur.push(c);
                }
                '|' if depth == 0
                    && chars.get(i + 1) != Some(&'|')
                    && (i == 0 || chars[i - 1] != '|') =>
                {
                    let mut piece = cur.trim().to_string();
                    if piece.ends_with(' ') {
                        piece.pop();
                    }
                    parts.push(piece);
                    cur.clear();
                    if chars.get(i + 1) == Some(&'&') {
                        i += 1;
                    }
                }
                _ => cur.push(c),
            }
        }
        i += 1;
    }
    parts.push(cur.trim().to_string());
    if parts.len() != n {
        return vec![text.to_string()];
    }
    parts
}

fn name_of_trap_signal(sig: i32) -> String {
    format!("SIG{}", signals::name(sig))
}

impl Shell {
    /// Resolves a job specification, reporting failures as `name: spec: no such job`.
    pub fn job_by_spec(&mut self, name: &str, spec: &str) -> Option<u32> {
        match self.jobs.find(spec) {
            Ok(id) => Some(id),
            Err(e) => {
                let text = match e.as_str() {
                    "no current job" => "current: no such job".to_string(),
                    "no previous job" => "previous: no such job".to_string(),
                    "no such job" => format!("{}: no such job", spec),
                    other => format!("{}: {}", spec, other),
                };
                self.builtin_msg(name, &text);
                None
            }
        }
    }

    // ----- jobs -----------------------------------------------------------------------------------

    pub fn bi_jobs(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("jobs", args, "lnprsx", false) {
            Ok(p) => p,
            Err(rc) => return Ok(rc),
        };
        let ops = &args[p.idx..];
        if p.has('x') {
            return self.jobs_x(ops);
        }
        self.reap_background();
        let mut status = 0;
        let mut ids: Vec<u32> = Vec::new();
        if ops.is_empty() {
            ids = self.jobs.list.iter().map(|j| j.id).collect();
        } else {
            for s in ops {
                match self.jobs.find(s) {
                    Ok(id) => ids.push(id),
                    Err(e) => {
                        let text = if e == "no such job" {
                            format!("{}: no such job", s)
                        } else {
                            format!("{}: {}", s, e)
                        };
                        self.builtin_msg("jobs", &text);
                        status = 1;
                    }
                }
            }
        }
        let mut out = String::new();
        for id in ids {
            let j = match self.jobs.get(id) {
                Some(j) => j.clone(),
                None => continue,
            };
            if p.has('r') && j.state() != JState::Running {
                continue;
            }
            if p.has('s') && j.state() != JState::Stopped {
                continue;
            }
            if p.has('n') && j.notified {
                continue;
            }
            if p.has('p') {
                out.push_str(&format!(
                    "{}\n",
                    j.procs.first().map(|x| x.pid).unwrap_or(j.pgid)
                ));
            } else {
                out.push_str(&self.format_job_line(&j, true, p.has('l')));
                out.push('\n');
            }
            // a job still running has news to report later
            if j.state() != JState::Running {
                if let Some(jm) = self.jobs.get_mut(id) {
                    jm.notified = true;
                }
            }
        }
        if !out.is_empty() {
            self.out(&out);
        }
        // finished jobs are forgotten once they have been listed
        let done: Vec<u32> = self
            .jobs
            .list
            .iter()
            .filter(|j| j.state() == JState::Done && j.notified)
            .map(|j| j.id)
            .collect();
        for id in done {
            self.jobs.remove(id);
        }
        Ok(status)
    }

    /// `jobs -x command args`: job specifications in the arguments become process-group ids.
    fn jobs_x(&mut self, ops: &[String]) -> R<i32> {
        if ops.is_empty() {
            self.print_usage("jobs");
            return Ok(2);
        }
        let mut argv: Vec<String> = Vec::new();
        for a in ops {
            if a.starts_with('%') {
                match self.jobs.find(a) {
                    Ok(id) => {
                        let pgid = self.jobs.get(id).map(|j| j.pgid).unwrap_or(0);
                        argv.push(pgid.to_string());
                    }
                    Err(_) => {
                        self.builtin_msg("jobs", &format!("{}: no such job", a));
                        return Ok(1);
                    }
                }
            } else {
                argv.push(a.clone());
            }
        }
        let lookup = self.lookup(&argv[0], false);
        self.run_resolved(lookup, &argv)
    }

    // ----- fg / bg --------------------------------------------------------------------------------

    pub fn bi_fg(&mut self, args: &[String], fg: bool) -> R<i32> {
        let name = if fg { "fg" } else { "bg" };
        let p = match self.parse_opts(name, args, "", false) {
            Ok(p) => p,
            Err(rc) => return Ok(rc),
        };
        if !self.job_control_on() {
            self.builtin_msg(name, "no job control");
            return Ok(1);
        }
        let specs: Vec<String> = args[p.idx..].to_vec();
        let mut ids: Vec<u32> = Vec::new();
        if specs.is_empty() {
            match self.jobs.current {
                Some(id) => ids.push(id),
                None => {
                    self.builtin_msg(name, "current: no such job");
                    return Ok(1);
                }
            }
        } else {
            for s in &specs {
                match self.job_by_spec(name, s) {
                    Some(id) => ids.push(id),
                    None => return Ok(1),
                }
                if fg {
                    break;
                }
            }
        }
        let mut status = 0;
        for id in ids {
            let st = if fg {
                self.continue_fg(id)?
            } else {
                self.continue_bg(id)
            };
            status = st;
        }
        Ok(status)
    }

    fn resume_procs(&mut self, id: u32) {
        let (pgid, own, stopped) = match self.jobs.get(id) {
            Some(j) => (j.pgid, j.own_group, j.state() == JState::Stopped),
            None => return,
        };
        if let Some(j) = self.jobs.get_mut(id) {
            for pr in j.procs.iter_mut() {
                if matches!(pr.state, PState::Stopped(_)) {
                    pr.state = PState::Running;
                }
            }
            j.notified = false;
        }
        if stopped || true {
            if own {
                let _ = sys::kill_(-pgid, sys::SIGCONT);
            } else {
                let pids: Vec<i32> = self
                    .jobs
                    .get(id)
                    .map(|j| j.procs.iter().map(|x| x.pid).collect())
                    .unwrap_or_default();
                for pid in pids {
                    let _ = sys::kill_(pid, sys::SIGCONT);
                }
            }
        }
    }

    fn continue_fg(&mut self, id: u32) -> R<i32> {
        let job = match self.jobs.get(id) {
            Some(j) => j.clone(),
            None => return Ok(1),
        };
        let mut text = job.text.clone();
        if text.ends_with(" &") {
            text.truncate(text.len() - 2);
        }
        self.out(&format!("{}\n", text));
        if let Some(j) = self.jobs.get_mut(id) {
            j.fg = true;
        }
        if job.state() == JState::Stopped {
            if let Some(t) = &job.tmodes {
                if self.term.tty >= 0 {
                    let _ = sys::tc_set(self.term.tty, sys::TCSADRAIN, t);
                }
            }
        }
        self.give_terminal(job.pgid);
        self.resume_procs(id);
        self.wait_job(id)
    }

    fn continue_bg(&mut self, id: u32) -> i32 {
        let job = match self.jobs.get(id) {
            Some(j) => j.clone(),
            None => return 1,
        };
        if job.state() == JState::Running {
            self.builtin_msg("bg", &format!("job {} already in background", id));
            return 0;
        }
        self.resume_procs(id);
        if let Some(j) = self.jobs.get_mut(id) {
            j.fg = false;
        }
        self.jobs.make_current(id);
        if let Some(j) = self.jobs.get(id).cloned() {
            // `[1]+ cmd &` (no status column)
            let marker = if self.jobs.current == Some(id) {
                '+'
            } else if self.jobs.previous == Some(id) {
                '-'
            } else {
                ' '
            };
            let line = format!(
                "[{}]{} {}",
                id,
                marker,
                if j.text.ends_with('&') {
                    j.text.clone()
                } else {
                    format!("{} &", j.text)
                }
            );
            self.out(&format!("{}\n", line));
        }
        0
    }

    // ----- wait -----------------------------------------------------------------------------------

    pub fn bi_wait(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("wait", args, "fnp:", false) {
            Ok(p) => p,
            Err(rc) => return Ok(rc),
        };
        let any = p.has('n');
        let var = p.arg('p').map(|s| s.to_string());
        if let Some(v) = &var {
            if !is_name(v) {
                self.builtin_msg("wait", &format!("`{}': not a valid identifier", v));
                return Ok(1);
            }
        }
        let ops: Vec<String> = args[p.idx..].to_vec();
        self.reap_background();
        let mut result = 0;
        let mut waited_pid: Option<i32> = None;
        if ops.is_empty() {
            if any {
                match self.wait_any(None)? {
                    Some((pid, st)) => {
                        result = st;
                        waited_pid = Some(pid);
                    }
                    None => result = 127,
                }
            } else {
                self.wait_all()?;
                result = 0;
            }
        } else {
            let mut targets: Vec<(Option<u32>, i32)> = Vec::new(); // (job, pid)
            let mut errors = Vec::new();
            for a in &ops {
                if a.starts_with('%') {
                    match self.jobs.find(a) {
                        Ok(id) => {
                            let pid = self
                                .jobs
                                .get(id)
                                .and_then(|j| j.procs.last().map(|x| x.pid))
                                .unwrap_or(0);
                            targets.push((Some(id), pid));
                        }
                        Err(e) => {
                            let text = if e == "no such job" {
                                format!("{}: no such job", a)
                            } else {
                                format!("{}: {}", a, e)
                            };
                            self.builtin_msg("wait", &text);
                            errors.push(127);
                            targets.push((None, -1));
                        }
                    }
                } else if let Ok(pid) = a.parse::<i32>() {
                    match self.jobs.index_of_pid(pid) {
                        Some(idx) => {
                            let id = self.jobs.list[idx].id;
                            targets.push((Some(id), pid));
                        }
                        None => {
                            if let Some(pos) = self.jobs.done.iter().position(|(p, _)| *p == pid) {
                                targets.push((None, pid));
                                let _ = pos;
                            } else {
                                self.builtin_msg(
                                    "wait",
                                    &format!("pid {} is not a child of this shell", pid),
                                );
                                errors.push(127);
                                targets.push((None, -1));
                            }
                        }
                    }
                } else {
                    self.builtin_msg("wait", &format!("`{}': not a pid or valid job spec", a));
                    errors.push(1);
                    targets.push((None, -1));
                }
            }
            if any {
                let ids: Vec<u32> = targets.iter().filter_map(|(j, _)| *j).collect();
                // a job that is already finished counts at once
                match self.wait_any(Some(ids))? {
                    Some((pid, st)) => {
                        result = st;
                        waited_pid = Some(pid);
                    }
                    None => result = 127,
                }
            } else {
                for ((job, pid), _) in targets.iter().zip(0..) {
                    if *pid < 0 {
                        result = errors.remove(0);
                        continue;
                    }
                    match job {
                        Some(id) => {
                            let (st, _) = self.wait_for(*id, *pid)?;
                            result = st;
                        }
                        None => {
                            if let Some(pos) = self.jobs.done.iter().position(|(p, _)| p == pid) {
                                result = self.jobs.done[pos].1;
                                self.jobs.done.remove(pos);
                            }
                        }
                    }
                    waited_pid = Some(*pid);
                }
            }
        }
        if let (Some(v), Some(pid)) = (var, waited_pid) {
            self.assign_var(&v, None, pid.to_string(), false)?;
        }
        Ok(result)
    }

    /// Reaps any child and records it; returns `(pid, status)` of what was reaped.
    fn reap_one_blocking(&mut self) -> R<Option<(i32, i32)>> {
        loop {
            match sys::waitpid_(-1, sys::WUNTRACED) {
                Ok(Some((pid, raw))) => {
                    self.jobs.update(pid, raw);
                    self.procsub_pids.retain(|p| *p != pid);
                    let st = if sys::wifstopped(raw) {
                        128 + sys::wstopsig(raw)
                    } else if sys::wifsignaled(raw) {
                        128 + sys::wtermsig(raw)
                    } else {
                        sys::wexitstatus(raw)
                    };
                    return Ok(Some((pid, st)));
                }
                Ok(None) => return Ok(None),
                Err(e) if e.raw_os_error() == Some(sys::EINTR) => {
                    if let Some(code) = self.wait_interrupted()? {
                        return Err(Ctl::Exit(code)).or(Ok(Some((-1, code))));
                    }
                    continue;
                }
                Err(_) => return Ok(None),
            }
        }
    }

    /// A signal interrupted a wait: run its trap. `Some(status)` when the wait must end.
    fn wait_interrupted(&mut self) -> R<Option<i32>> {
        if !traps::any_pending() {
            return Ok(None);
        }
        let pending: Vec<i32> = (1..=64).filter(|s| traps::is_pending(*s)).collect();
        let only_chld = pending.iter().all(|s| *s == sys::SIGCHLD);
        self.check_signals()?;
        if only_chld {
            return Ok(None);
        }
        let sig = pending
            .iter()
            .copied()
            .find(|s| *s != sys::SIGCHLD)
            .unwrap_or(0);
        Ok(Some(128 + sig))
    }

    /// Waits until the job `id` is done (or stopped); returns its status (or that of `pid`).
    fn wait_for(&mut self, id: u32, pid: i32) -> R<(i32, bool)> {
        loop {
            let (state, running_pid) = match self.jobs.get(id) {
                Some(j) => (
                    j.state(),
                    j.procs
                        .iter()
                        .find(|x| x.state == PState::Running)
                        .map(|x| x.pid),
                ),
                None => break,
            };
            if state != JState::Running {
                break;
            }
            let target = running_pid.unwrap_or(pid);
            match sys::waitpid_(target, sys::WUNTRACED) {
                Ok(Some((p, raw))) => {
                    self.jobs.update(p, raw);
                }
                Ok(None) => {}
                Err(e) if e.raw_os_error() == Some(sys::EINTR) => {
                    if let Some(code) = self.wait_interrupted()? {
                        return Ok((code, true));
                    }
                }
                Err(_) => {
                    if let Some(j) = self.jobs.get_mut(id) {
                        for pr in j.procs.iter_mut() {
                            if pr.state == PState::Running {
                                pr.state = PState::Exited(127);
                            }
                        }
                    }
                    break;
                }
            }
        }
        let job = match self.jobs.get(id) {
            Some(j) => j.clone(),
            None => return Ok((127, false)),
        };
        let st = match job.procs.iter().find(|x| x.pid == pid) {
            Some(pr) => match pr.state {
                PState::Exited(c) => c,
                PState::Signaled(s, _) => 128 + s,
                PState::Stopped(s) => 128 + s,
                PState::Running => 0,
            },
            None => job.status(),
        };
        if job.state() == JState::Done {
            self.report_job_signal(&job);
            self.jobs.remove(id);
        }
        Ok((st, false))
    }

    fn wait_all(&mut self) -> R<()> {
        loop {
            let running: Vec<u32> = self
                .jobs
                .list
                .iter()
                .filter(|j| !j.fg && j.state() == JState::Running)
                .map(|j| j.id)
                .collect();
            if running.is_empty() {
                break;
            }
            let id = running[0];
            let pid = self
                .jobs
                .get(id)
                .and_then(|j| j.procs.last().map(|x| x.pid))
                .unwrap_or(0);
            let (code, interrupted) = self.wait_for(id, pid)?;
            if interrupted {
                self.status = code;
                return Err(Ctl::Abort).or(Ok(()));
            }
        }
        // finished jobs are consumed by `wait`
        let done: Vec<u32> = self
            .jobs
            .list
            .iter()
            .filter(|j| !j.fg && j.state() == JState::Done)
            .map(|j| j.id)
            .collect();
        for id in done {
            if let Some(j) = self.jobs.get(id).cloned() {
                self.report_job_signal(&j);
            }
            self.jobs.remove(id);
        }
        Ok(())
    }

    /// `wait -n`: the first of `among` (or of all background jobs) to finish.
    fn wait_any(&mut self, among: Option<Vec<u32>>) -> R<Option<(i32, i32)>> {
        let candidates = |sh: &Shell| -> Vec<u32> {
            match &among {
                Some(v) => v.clone(),
                None => sh
                    .jobs
                    .list
                    .iter()
                    .filter(|j| !j.fg)
                    .map(|j| j.id)
                    .collect(),
            }
        };
        loop {
            let ids = candidates(self);
            if ids.is_empty() {
                return Ok(None);
            }
            for id in &ids {
                if let Some(j) = self.jobs.get(*id).cloned() {
                    if j.state() == JState::Done {
                        let pid = j.procs.last().map(|x| x.pid).unwrap_or(0);
                        let st = j.status();
                        self.report_job_signal(&j);
                        self.jobs.remove(*id);
                        return Ok(Some((pid, st)));
                    }
                }
            }
            if !ids.iter().any(|id| {
                self.jobs
                    .get(*id)
                    .is_some_and(|j| j.state() == JState::Running)
            }) {
                return Ok(None);
            }
            match self.reap_one_blocking()? {
                Some((-1, code)) => return Ok(Some((0, code))),
                Some(_) => {}
                None => return Ok(None),
            }
        }
    }

    /// Reports a background job killed by a signal (non-interactive shells print this text).
    pub fn report_job_signal(&mut self, job: &jobs::Job) {
        if self.mode.interactive {
            return;
        }
        if let Some((sig, core)) = job.killed_by() {
            if sig == sys::SIGINT || sig == sys::SIGPIPE || sig == sys::SIGTERM {
                return;
            }
            let texts = split_pipeline_text(&job.text, job.procs.len());
            let mut out = String::new();
            for (i, p) in job.procs.iter().enumerate() {
                let st = match p.state {
                    PState::Signaled(s, c) => format!(
                        "{}{}",
                        signals::description(s),
                        if c { " (core dumped)" } else { "" }
                    ),
                    PState::Exited(0) => "Done".to_string(),
                    PState::Exited(c) => format!("Exit {}", c),
                    _ => String::new(),
                };
                if i == 0 {
                    out.push_str(&format!(
                        "{}{:>5} {:<24}{}",
                        self.prefix(),
                        p.pid,
                        st,
                        texts[0]
                    ));
                } else {
                    out.push_str(&format!(
                        "\n     {:>5} {:<22}| {}",
                        p.pid,
                        "",
                        texts.get(i).cloned().unwrap_or_default()
                    ));
                }
            }
            let _ = (sig, core);
            out.push('\n');
            self.err(&out);
        }
    }

    // ----- kill -----------------------------------------------------------------------------------

    pub fn bi_kill(&mut self, args: &[String]) -> R<i32> {
        let mut sig: i32 = sys::SIGTERM;
        let mut i = 0;
        let mut list = false;
        while i < args.len() {
            let a = &args[i];
            if a == "--" {
                i += 1;
                break;
            }
            if !a.starts_with('-') || a.len() < 2 {
                break;
            }
            let body = &a[1..];
            if body == "l" || body == "L" {
                list = true;
                i += 1;
                break;
            }
            if body.starts_with('s') || body.starts_with('n') {
                let is_n = body.starts_with('n');
                let val = if body.len() > 1 {
                    body[1..].to_string()
                } else {
                    i += 1;
                    match args.get(i) {
                        Some(v) => v.clone(),
                        None => {
                            self.builtin_msg(
                                "kill",
                                &format!(
                                    "-{}: option requires an argument",
                                    if is_n { 'n' } else { 's' }
                                ),
                            );
                            self.print_usage("kill");
                            return Ok(2);
                        }
                    }
                };
                match signals::number(&val) {
                    Some(n) if is_n || n >= 0 => sig = n,
                    _ => {
                        self.builtin_msg("kill", &format!("{}: invalid signal specification", val));
                        return Ok(1);
                    }
                }
                i += 1;
                continue;
            }
            match signals::number(body) {
                Some(n) => {
                    sig = n;
                    i += 1;
                    continue;
                }
                None => {
                    if body.chars().all(|c| c.is_ascii_digit())
                        || body.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                    {
                        self.builtin_msg(
                            "kill",
                            &format!("{}: invalid signal specification", body),
                        );
                        return Ok(1);
                    }
                    break;
                }
            }
        }
        let rest = &args[i..];
        if list {
            if rest.is_empty() {
                let t = signal_table();
                return Ok(self.out_checked("kill", &t));
            }
            let mut status = 0;
            let mut out = String::new();
            for a in rest {
                if let Ok(n) = a.parse::<i32>() {
                    let n = if n > 128 { n - 128 } else { n };
                    if (1..=signals::MAX).contains(&n) && n != 32 && n != 33 {
                        out.push_str(&format!("{}\n", signals::name(n)));
                    } else if n == 0 {
                        out.push_str("EXIT\n");
                    } else {
                        self.builtin_msg("kill", &format!("{}: invalid signal specification", a));
                        status = 1;
                    }
                } else {
                    match signals::number(a) {
                        Some(n) if n > 0 => out.push_str(&format!("{}\n", n)),
                        _ => {
                            self.builtin_msg(
                                "kill",
                                &format!("{}: invalid signal specification", a),
                            );
                            status = 1;
                        }
                    }
                }
            }
            self.out(&out);
            return Ok(status);
        }
        if rest.is_empty() {
            self.print_usage("kill");
            return Ok(2);
        }
        let mut status = 0;
        for a in rest {
            if a.starts_with('%') {
                let id = match self.job_by_spec("kill", a) {
                    Some(id) => id,
                    None => {
                        status = 1;
                        continue;
                    }
                };
                let (pgid, own, pids, stopped) = match self.jobs.get(id) {
                    Some(j) => (
                        j.pgid,
                        j.own_group,
                        j.procs.iter().map(|p| p.pid).collect::<Vec<_>>(),
                        j.state() == JState::Stopped,
                    ),
                    None => continue,
                };
                let targets: Vec<i32> = if own { vec![-pgid] } else { pids };
                for t in targets {
                    if let Err(e) = sys::kill_(t, sig) {
                        self.builtin_msg(
                            "kill",
                            &format!("({}) - {}", t.abs(), sys::io_message(&e)),
                        );
                        status = 1;
                    } else if stopped && (sig == sys::SIGTERM || sig == sys::SIGHUP) {
                        let _ = sys::kill_(t, sys::SIGCONT);
                    }
                }
                continue;
            }
            let pid: i32 = match a.parse() {
                Ok(p) => p,
                Err(_) => {
                    self.builtin_msg(
                        "kill",
                        &format!("{}: arguments must be process or job IDs", a),
                    );
                    status = 1;
                    continue;
                }
            };
            if let Err(e) = sys::kill_(pid, sig) {
                self.builtin_msg("kill", &format!("({}) - {}", pid, sys::io_message(&e)));
                status = 1;
            }
        }
        Ok(status)
    }

    // ----- disown / suspend -------------------------------------------------------------------------

    pub fn bi_disown(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("disown", args, "ahr", false) {
            Ok(p) => p,
            Err(rc) => return Ok(rc),
        };
        let (all, nohup, running) = (p.has('a'), p.has('h'), p.has('r'));
        let ops = &args[p.idx..];
        let mut ids: Vec<u32> = Vec::new();
        let mut status = 0;
        if ops.is_empty() {
            if all || running {
                ids = self
                    .jobs
                    .list
                    .iter()
                    .filter(|j| !running || j.state() == JState::Running)
                    .map(|j| j.id)
                    .collect();
            } else {
                match self.jobs.current {
                    Some(id) => ids.push(id),
                    None => {
                        self.builtin_msg("disown", "current: no such job");
                        return Ok(1);
                    }
                }
            }
        } else {
            for s in ops {
                if let Some(id) = self.job_by_spec("disown", s).or_else(|| {
                    // a process id also names a job
                    s.parse::<i32>()
                        .ok()
                        .and_then(|pid| self.jobs.index_of_pid(pid))
                        .map(|i| self.jobs.list[i].id)
                }) {
                    ids.push(id);
                } else {
                    status = 1;
                }
            }
        }
        for id in ids {
            if nohup {
                if let Some(j) = self.jobs.get_mut(id) {
                    j.nohup = true;
                }
            } else {
                self.jobs.remove(id);
            }
        }
        Ok(status)
    }

    pub fn bi_suspend(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("suspend", args, "f", false) {
            Ok(p) => p,
            Err(rc) => return Ok(rc),
        };
        if !p.has('f') {
            if self.mode.login {
                self.builtin_msg("suspend", "cannot suspend a login shell");
                return Ok(1);
            }
            if !self.job_control_on() {
                self.builtin_msg("suspend", "cannot suspend: no job control");
                return Ok(1);
            }
        }
        self.give_terminal(self.term.pgid);
        let _ = sys::kill_(0, sys::SIGSTOP);
        Ok(0)
    }

    // ----- trap -----------------------------------------------------------------------------------

    fn trap_spec(&self, s: &str) -> Option<TrapSpec> {
        match s {
            "EXIT" | "0" => return Some(TrapSpec::Pseudo(traps::Pseudo::Exit)),
            "DEBUG" => return Some(TrapSpec::Pseudo(traps::Pseudo::Debug)),
            "ERR" => return Some(TrapSpec::Pseudo(traps::Pseudo::Err)),
            "RETURN" => return Some(TrapSpec::Pseudo(traps::Pseudo::Return)),
            _ => {}
        }
        match signals::number(s) {
            Some(n) if n > 0 => Some(TrapSpec::Sig(n)),
            _ => None,
        }
    }

    fn trap_lines(&self, only: Option<&[TrapSpec]>) -> String {
        let mut out = String::new();
        let want = |t: &TrapSpec| only.is_none_or(|o| o.contains(t));
        let line = |name: &str, a: &Action| -> String {
            let cmd = match a {
                Action::Ignore => String::new(),
                Action::Run(c) => c.clone(),
            };
            format!("trap -- {} {}\n", quote::single(&cmd), name)
        };
        if let Some(a) = &self.traps.exit {
            if want(&TrapSpec::Pseudo(traps::Pseudo::Exit)) {
                out.push_str(&line("EXIT", a));
            }
        }
        for sig in 1..=64usize {
            if let Some(a) = &self.traps.sigs[sig] {
                if want(&TrapSpec::Sig(sig as i32)) {
                    out.push_str(&line(&name_of_trap_signal(sig as i32), a));
                }
            }
        }
        for (p, a, n) in [
            (traps::Pseudo::Debug, &self.traps.debug, "DEBUG"),
            (traps::Pseudo::Err, &self.traps.err, "ERR"),
            (traps::Pseudo::Return, &self.traps.ret, "RETURN"),
        ] {
            if let Some(a) = a {
                if want(&TrapSpec::Pseudo(p)) {
                    out.push_str(&line(n, a));
                }
            }
        }
        out
    }

    pub fn bi_trap(&mut self, args: &[String]) -> R<i32> {
        let mut i = 0;
        let (mut list, mut print) = (false, false);
        while i < args.len() {
            let a = &args[i];
            if a == "--" {
                i += 1;
                break;
            }
            if a.len() < 2 || !a.starts_with('-') {
                break;
            }
            for c in a.chars().skip(1) {
                match c {
                    'l' => list = true,
                    'p' => print = true,
                    _ => {
                        self.builtin_msg("trap", &format!("-{}: invalid option", c));
                        self.print_usage("trap");
                        return Ok(2);
                    }
                }
            }
            i += 1;
        }
        let rest = &args[i..];
        if list {
            let t = signal_table();
            return Ok(self.out_checked("trap", &t));
        }
        if print || rest.is_empty() {
            if rest.is_empty() {
                let t = self.trap_lines(None);
                return Ok(self.out_checked("trap", &t));
            }
            let mut specs = Vec::new();
            let mut status = 0;
            for r in rest {
                match self.trap_spec(r) {
                    Some(s) => specs.push(s),
                    None => {
                        self.builtin_msg("trap", &format!("{}: invalid signal specification", r));
                        status = 1;
                    }
                }
            }
            let t = self.trap_lines(Some(&specs));
            self.out(&t);
            return Ok(status);
        }
        // trap [-] [arg] sigspec...
        let first = rest[0].as_str();
        let (command, sigs): (Option<Action>, &[String]) = if first == "-" {
            (None, &rest[1..])
        } else if self.trap_spec(first).is_some() && first.chars().all(|c| c.is_ascii_digit())
            || (self.trap_spec(first).is_some() && rest.len() == 1)
        {
            (None, rest)
        } else if first.is_empty() {
            (Some(Action::Ignore), &rest[1..])
        } else {
            (Some(Action::Run(first.to_string())), &rest[1..])
        };
        if sigs.is_empty() {
            self.print_usage("trap");
            return Ok(2);
        }
        let mut status = 0;
        for s in sigs {
            let spec = match self.trap_spec(s) {
                Some(sp) => sp,
                None => {
                    self.builtin_msg("trap", &format!("{}: invalid signal specification", s));
                    status = 1;
                    continue;
                }
            };
            match spec {
                TrapSpec::Pseudo(p) => {
                    let slot = match p {
                        traps::Pseudo::Exit => &mut self.traps.exit,
                        traps::Pseudo::Debug => &mut self.traps.debug,
                        traps::Pseudo::Err => &mut self.traps.err,
                        traps::Pseudo::Return => &mut self.traps.ret,
                    };
                    *slot = command.clone();
                }
                TrapSpec::Sig(n) => {
                    if !self.mode.interactive && self.traps.inherited_ignored[n as usize] {
                        continue;
                    }
                    if n == sys::SIGKILL || n == sys::SIGSTOP {
                        // these cannot be caught; bash records the trap but it never fires
                        self.traps.sigs[n as usize] = command.clone();
                        continue;
                    }
                    self.set_signal_trap(n, command.clone());
                }
            }
        }
        Ok(status)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum TrapSpec {
    Sig(i32),
    Pseudo(traps::Pseudo),
}

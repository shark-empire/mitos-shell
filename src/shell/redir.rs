//! Redirections: opening files, duplicating descriptors, here-documents.

use super::*;
use crate::parser::ast::*;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RMode {
    /// Remember the old descriptors so that they can be put back.
    Save,
    /// Permanent (`exec`, or in a process that is about to run one command).
    Permanent,
}

#[derive(Default)]
pub struct RedirScope {
    /// `(fd, saved copy)`; the copy is -1 when the descriptor was closed before.
    saved: Vec<(i32, i32)>,
    close_after: Vec<i32>,
}

static HERE_COUNTER: AtomicU32 = AtomicU32::new(0);

/// A descriptor the shell keeps for itself: high, and closed on exec.
pub fn internal_fd(fd: i32) -> i32 {
    match sys::dup_min(fd, 100, true) {
        Ok(n) => n,
        Err(_) => sys::dup_min(fd, 10, true).unwrap_or(-1),
    }
}

enum Src {
    /// An open descriptor to duplicate onto the target; `own` says whether to close it afterwards.
    Fd {
        fd: i32,
        own: bool,
    },
    Close,
    /// `n>&m-`: duplicate and close m.
    Move(i32),
    Fail,
}

impl Shell {
    pub fn apply_redirs(&mut self, redirs: &[Redir], mode: RMode) -> R<Option<RedirScope>> {
        let mut scope = RedirScope::default();
        for r in redirs {
            self.lineno = if r.line > 0 { r.line } else { self.lineno };
            let ok = self.apply_one(r, mode, &mut scope)?;
            if !ok {
                self.restore_redirs(scope);
                self.status = 1;
                return Ok(None);
            }
        }
        Ok(Some(scope))
    }

    pub fn restore_redirs(&mut self, scope: RedirScope) {
        for (fd, copy) in scope.saved.into_iter().rev() {
            if copy >= 0 {
                let _ = sys::dup2_(copy, fd);
                sys::close_(copy);
            } else {
                sys::close_(fd);
            }
        }
        for fd in scope.close_after {
            sys::close_(fd);
        }
    }

    fn save_fd(&mut self, fd: i32, scope: &mut RedirScope, mode: RMode) {
        if mode != RMode::Save || scope.saved.iter().any(|(f, _)| *f == fd) {
            return;
        }
        if sys::fd_is_open(fd) {
            let copy = internal_fd(fd);
            scope.saved.push((fd, copy));
        } else {
            scope.saved.push((fd, -1));
        }
    }

    /// Expands a redirection target word to exactly one string.
    fn redir_word(&mut self, w: &Word) -> R<Option<String>> {
        let mut v = Vec::new();
        self.expand_word_into(w, &mut v)?;
        if v.len() != 1 {
            let text = crate::unparse::word_text(w);
            self.msg(&format!("{}: ambiguous redirect", text));
            return Ok(None);
        }
        Ok(v.pop())
    }

    fn redir_error(&mut self, what: &str, e: &std::io::Error) {
        self.msg(&format!("{}: {}", what, sys::io_message(e)));
    }

    fn open_file(&mut self, kind: &RKind, path: &str) -> Option<i32> {
        if let Some(fd) = self.special_path(path) {
            return fd;
        }
        let (flags, clobber_check) = match kind {
            RKind::In(_) => (sys::O_RDONLY, false),
            RKind::Out(_) | RKind::OutErr(_) => (sys::O_WRONLY | sys::O_CREAT | sys::O_TRUNC, true),
            RKind::Clobber(_) => (sys::O_WRONLY | sys::O_CREAT | sys::O_TRUNC, false),
            RKind::Append(_) | RKind::AppendErr(_) => {
                (sys::O_WRONLY | sys::O_CREAT | sys::O_APPEND, false)
            }
            RKind::InOut(_) => (sys::O_RDWR | sys::O_CREAT, false),
            _ => (sys::O_RDONLY, false),
        };
        let c = bytes::cstring(path);
        if clobber_check && self.opts.noclobber {
            match sys::open_(
                &c,
                (flags & !sys::O_TRUNC) | sys::O_EXCL | sys::O_CLOEXEC,
                0o666,
            ) {
                Ok(fd) => return Some(fd),
                Err(e) if e.raw_os_error() == Some(sys::EEXIST) => {
                    let regular = std::fs::metadata(bytes::path(path))
                        .map(|m| m.is_file())
                        .unwrap_or(false);
                    if regular {
                        self.msg(&format!("{}: cannot overwrite existing file", path));
                        return None;
                    }
                    return match sys::open_(&c, (flags & !sys::O_TRUNC) | sys::O_CLOEXEC, 0o666) {
                        Ok(fd) => Some(fd),
                        Err(e) => {
                            self.redir_error(path, &e);
                            None
                        }
                    };
                }
                Err(e) => {
                    self.redir_error(path, &e);
                    return None;
                }
            }
        }
        match sys::open_(&c, flags | sys::O_CLOEXEC, 0o666) {
            Ok(fd) => Some(fd),
            Err(e) => {
                self.redir_error(path, &e);
                None
            }
        }
    }

    /// `/dev/fd/N`, `/dev/stdin`, `/dev/tcp/host/port` and friends. `Some(None)`: reported failure.
    fn special_path(&mut self, path: &str) -> Option<Option<i32>> {
        let n = match path {
            "/dev/stdin" => Some(0),
            "/dev/stdout" => Some(1),
            "/dev/stderr" => Some(2),
            _ => path
                .strip_prefix("/dev/fd/")
                .and_then(|s| s.parse::<i32>().ok()),
        };
        if let Some(n) = n {
            if sys::fd_is_open(n) {
                return Some(sys::dup_min(n, 3, true).ok());
            }
            return None;
        }
        let net = path
            .strip_prefix("/dev/tcp/")
            .map(|r| (r, true))
            .or_else(|| path.strip_prefix("/dev/udp/").map(|r| (r, false)));
        if let Some((rest, tcp)) = net {
            let mut it = rest.splitn(2, '/');
            let host = it.next().unwrap_or("");
            let port = it.next().unwrap_or("");
            if host.is_empty() || port.is_empty() {
                return None;
            }
            use std::os::unix::io::IntoRawFd;
            let addr = format!("{}:{}", host, port);
            let fd = if tcp {
                match std::net::TcpStream::connect(addr.as_str()) {
                    Ok(s) => Ok(s.into_raw_fd()),
                    Err(e) => Err(e),
                }
            } else {
                match std::net::UdpSocket::bind("0.0.0.0:0")
                    .and_then(|s| s.connect(addr.as_str()).map(|_| s))
                {
                    Ok(s) => Ok(s.into_raw_fd()),
                    Err(e) => Err(e),
                }
            };
            return match fd {
                Ok(fd) => {
                    sys::set_cloexec(fd, true);
                    Some(Some(fd))
                }
                Err(e) => {
                    self.redir_error(path, &e);
                    Some(None)
                }
            };
        }
        None
    }

    /// A descriptor to read `text` from.
    pub fn text_fd(&mut self, text: &str) -> std::io::Result<i32> {
        let data = bytes::encode(text);
        let (r, w) = sys::pipe_()?;
        if data.len() <= 4096 {
            let _ = sys::write_all(w, &data);
            sys::close_(w);
            return Ok(r);
        }
        sys::set_nonblock(w, true);
        let wrote = match sys::write_(w, &data) {
            Ok(n) => n == data.len(),
            Err(_) => false,
        };
        if wrote {
            sys::close_(w);
            return Ok(r);
        }
        sys::close_(w);
        sys::close_(r);
        // too big for a pipe: unlinked temporary file
        let dir = self
            .var_str("TMPDIR")
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "/tmp".to_string());
        let pid = sys::getpid_();
        for _ in 0..100 {
            let n = HERE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = format!("{}/mitos-here-{}-{}-{}", dir, pid, n, self.next_random());
            let c = bytes::cstring(&path);
            match sys::open_(
                &c,
                sys::O_RDWR | sys::O_CREAT | sys::O_EXCL | sys::O_CLOEXEC,
                0o600,
            ) {
                Ok(fd) => {
                    let _ = std::fs::remove_file(bytes::path(&path));
                    sys::write_all(fd, &data)?;
                    sys::seek(fd, 0, 0)?;
                    return Ok(fd);
                }
                Err(e) if e.raw_os_error() == Some(sys::EEXIST) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::from_raw_os_error(sys::EEXIST))
    }

    fn apply_one(&mut self, r: &Redir, mode: RMode, scope: &mut RedirScope) -> R<bool> {
        let is_input = matches!(
            r.kind,
            RKind::In(_) | RKind::InOut(_) | RKind::DupIn(_) | RKind::Here(_) | RKind::HereStr(_)
        );
        let both = matches!(r.kind, RKind::OutErr(_) | RKind::AppendErr(_));
        // the descriptor being redirected
        let mut var_target: Option<String> = None;
        let target: i32 = match &r.fd {
            RFd::Default => {
                if is_input {
                    0
                } else {
                    1
                }
            }
            RFd::Num(n) => *n,
            RFd::Var(name) => {
                // `{var}>&-` closes the descriptor the variable holds; otherwise allocate one
                let closing = matches!(&r.kind, RKind::DupIn(w) | RKind::DupOut(w) if w.as_plain().as_deref() == Some("-"));
                if closing {
                    match self
                        .var_str(name)
                        .and_then(|s| s.trim().parse::<i32>().ok())
                    {
                        Some(n) => n,
                        None => {
                            self.msg(&format!("{}: ambiguous redirect", name));
                            return Ok(false);
                        }
                    }
                } else {
                    var_target = Some(name.clone());
                    -1
                }
            }
        };
        let src = match &r.kind {
            RKind::In(w)
            | RKind::Out(w)
            | RKind::Append(w)
            | RKind::Clobber(w)
            | RKind::InOut(w)
            | RKind::OutErr(w)
            | RKind::AppendErr(w) => {
                let path = match self.redir_word(w)? {
                    Some(p) => p,
                    None => return Ok(false),
                };
                if self.mode.restricted && !matches!(r.kind, RKind::In(_)) {
                    self.msg(&format!("{}: restricted: cannot redirect output", path));
                    return Ok(false);
                }
                match self.open_file(&r.kind, &path) {
                    Some(fd) => Src::Fd { fd, own: true },
                    None => {
                        if path.starts_with("/dev/fd/") || path.starts_with("/dev/std") {
                            let what = path.rsplit('/').next().unwrap_or("").to_string();
                            if what.chars().all(|c| c.is_ascii_digit()) && !what.is_empty() {
                                self.msg(&format!("{}: Bad file descriptor", what));
                            }
                        }
                        return Ok(false);
                    }
                }
            }
            RKind::DupIn(w) | RKind::DupOut(w) => {
                let t = self.expand_str(w)?;
                if t == "-" {
                    Src::Close
                } else if !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()) {
                    match t.parse::<i32>() {
                        Ok(n) if sys::fd_is_open(n) => Src::Fd { fd: n, own: false },
                        _ => {
                            self.msg(&format!("{}: Bad file descriptor", t));
                            return Ok(false);
                        }
                    }
                } else if let Some(d) = t
                    .strip_suffix('-')
                    .filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
                {
                    match d.parse::<i32>() {
                        Ok(n) if sys::fd_is_open(n) => Src::Move(n),
                        _ => {
                            self.msg(&format!("{}: Bad file descriptor", d));
                            return Ok(false);
                        }
                    }
                } else if matches!(r.kind, RKind::DupOut(_)) && matches!(r.fd, RFd::Default) {
                    // `>&file` is `&>file`
                    match self.open_file(&RKind::Out(w.clone()), &t) {
                        Some(fd) => {
                            return self.finish_both(fd, mode, scope);
                        }
                        None => return Ok(false),
                    }
                } else {
                    let text = crate::unparse::word_text(w);
                    self.msg(&format!("{}: ambiguous redirect", text));
                    return Ok(false);
                }
            }
            RKind::Here(doc) => {
                let (body, quoted) = {
                    let d = doc.borrow();
                    (d.body.clone(), d.quoted)
                };
                let _ = quoted;
                let text = self.expand_str(&body)?;
                match self.text_fd(&text) {
                    Ok(fd) => Src::Fd { fd, own: true },
                    Err(e) => {
                        self.msg(&format!(
                            "cannot create temp file for here-document: {}",
                            sys::io_message(&e)
                        ));
                        return Ok(false);
                    }
                }
            }
            RKind::HereStr(w) => {
                let mut text = self.expand_str(w)?;
                text.push('\n');
                match self.text_fd(&text) {
                    Ok(fd) => Src::Fd { fd, own: true },
                    Err(e) => {
                        self.msg(&format!(
                            "cannot create temp file for here-document: {}",
                            sys::io_message(&e)
                        ));
                        return Ok(false);
                    }
                }
            }
        };
        if both {
            if let Src::Fd { fd, .. } = src {
                return self.finish_both(fd, mode, scope);
            }
            return Ok(false);
        }
        if let Some(name) = var_target {
            // allocate a descriptor for the variable
            let fd = match src {
                Src::Fd { fd, own } => {
                    let n = match sys::dup_min(fd, 10, false) {
                        Ok(n) => n,
                        Err(e) => {
                            self.redir_error("redirection", &e);
                            return Ok(false);
                        }
                    };
                    if own {
                        sys::close_(fd);
                    }
                    n
                }
                _ => return Ok(false),
            };
            if !self.set_var(&name, &fd.to_string()) {
                sys::close_(fd);
                return Ok(false);
            }
            if mode == RMode::Save {
                scope.close_after.push(fd);
            }
            return Ok(true);
        }
        match src {
            Src::Close => {
                self.save_fd(target, scope, mode);
                sys::close_(target);
            }
            Src::Move(from) => {
                self.save_fd(target, scope, mode);
                if from != target {
                    let _ = sys::dup2_(from, target);
                    sys::close_(from);
                }
            }
            Src::Fd { fd, own } => {
                self.save_fd(target, scope, mode);
                if fd == target {
                    sys::set_cloexec(fd, false);
                } else {
                    if sys::dup2_(fd, target).is_err() {
                        let e = std::io::Error::last_os_error();
                        self.redir_error(&target.to_string(), &e);
                        if own {
                            sys::close_(fd);
                        }
                        return Ok(false);
                    }
                    if own {
                        sys::close_(fd);
                    }
                }
            }
            Src::Fail => return Ok(false),
        }
        Ok(true)
    }

    /// `&>file`: standard output and standard error.
    fn finish_both(&mut self, fd: i32, mode: RMode, scope: &mut RedirScope) -> R<bool> {
        self.save_fd(1, scope, mode);
        self.save_fd(2, scope, mode);
        if fd != 1 {
            let _ = sys::dup2_(fd, 1);
        } else {
            sys::set_cloexec(1, false);
        }
        let _ = sys::dup2_(1, 2);
        if fd > 2 {
            sys::close_(fd);
        }
        Ok(true)
    }
}

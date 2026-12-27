//! The `read` and `mapfile` (`readarray`) built-ins.

use super::declare::split_subscript;
use super::*;
use crate::shell::vars::Key;
use std::time::{Duration, Instant};

/// Why reading stopped early.
enum Stop {
    Timeout,
    Interrupted,
    Failed(std::io::Error),
}

/// Reads a descriptor one byte at a time, so that nothing past what was asked for is consumed.
/// A seekable file is read ahead instead, and the unused part is given back at the end.
struct Input {
    fd: sys::Fd,
    seekable: bool,
    buf: Vec<u8>,
    pos: usize,
}

impl Input {
    fn new(fd: sys::Fd) -> Input {
        let seekable = sys::seek(fd, 0, 1).is_ok();
        Input {
            fd,
            seekable,
            buf: Vec::new(),
            pos: 0,
        }
    }

    /// The next byte; `Ok(None)` at the end of the input.
    fn getc(&mut self, deadline: Option<Instant>) -> Result<Option<u8>, Stop> {
        if self.pos < self.buf.len() {
            let b = self.buf[self.pos];
            self.pos += 1;
            return Ok(Some(b));
        }
        self.buf.clear();
        self.pos = 0;
        let mut must_wait = false;
        loop {
            if deadline.is_some() || must_wait {
                let ms = match deadline {
                    Some(d) => {
                        let now = Instant::now();
                        if now >= d {
                            return Err(Stop::Timeout);
                        }
                        ((d - now).as_millis() + 1).min(i32::MAX as u128) as i32
                    }
                    None => -1,
                };
                match sys::wait_readable(&[self.fd], ms, None) {
                    Ok(0) => continue,
                    Ok(_) => {}
                    Err(e) if e.raw_os_error() == Some(sys::EINTR) => {
                        return Err(Stop::Interrupted)
                    }
                    Err(e) => return Err(Stop::Failed(e)),
                }
            }
            let want = if self.seekable { 256 } else { 1 };
            self.buf.resize(want, 0);
            match sys::read_(self.fd, &mut self.buf) {
                Ok(0) => {
                    self.buf.clear();
                    return Ok(None);
                }
                Ok(n) => {
                    self.buf.truncate(n);
                    self.pos = 1;
                    return Ok(Some(self.buf[0]));
                }
                Err(e) => {
                    self.buf.clear();
                    match e.raw_os_error() {
                        Some(sys::EINTR) => return Err(Stop::Interrupted),
                        Some(sys::EAGAIN) => must_wait = true,
                        _ => return Err(Stop::Failed(e)),
                    }
                }
            }
        }
    }

    fn give_back(&mut self) {
        if self.seekable && self.pos < self.buf.len() {
            let _ = sys::seek(self.fd, -((self.buf.len() - self.pos) as i64), 1);
        }
        self.buf.clear();
        self.pos = 0;
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.give_back();
    }
}

/// Terminal settings changed for the duration of a read (no echo, or character-at-a-time).
struct TtyGuard {
    fd: sys::Fd,
    saved: Option<sys::Termios>,
}

impl TtyGuard {
    fn new(fd: sys::Fd, no_echo: bool, per_char: bool) -> TtyGuard {
        let mut g = TtyGuard { fd, saved: None };
        if !(no_echo || per_char) || !sys::isatty_(fd) {
            return g;
        }
        if let Ok(t) = sys::tcgetattr_(fd) {
            let mut n = t;
            if no_echo {
                n.c_lflag &= !sys::ECHO;
            }
            if per_char {
                n.c_lflag &= !sys::ICANON;
                n.c_cc[sys::VMIN] = 1;
                n.c_cc[sys::VTIME] = 0;
            }
            if sys::tcsetattr_(fd, sys::TCSADRAIN, &n).is_ok() {
                g.saved = Some(t);
            }
        }
        g
    }
}

impl Drop for TtyGuard {
    fn drop(&mut self) {
        if let Some(t) = &self.saved {
            let _ = sys::tcsetattr_(self.fd, sys::TCSADRAIN, t);
        }
    }
}

/// The first caught signal that interrupted a wait (child-status and window-size changes do not
/// count: the wait just goes on).
fn pending_signal() -> Option<i32> {
    (1..sys::NSIG)
        .filter(|&s| s != sys::SIGCHLD && s != sys::SIGWINCH)
        .find(|&s| crate::shell::traps::is_pending(s))
}

/// Characters (with their "was escaped" flag) from bytes (with theirs).
fn decode_units(data: &[(u8, bool)]) -> Vec<(char, bool)> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let (b, q) = data[i];
        if b < 0x80 {
            out.push((b as char, q));
            i += 1;
            continue;
        }
        let n = match b {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 1,
        };
        if n > 1 && i + n <= data.len() {
            let bytes: Vec<u8> = data[i..i + n].iter().map(|x| x.0).collect();
            if let Ok(s) = std::str::from_utf8(&bytes) {
                if let Some(c) = s.chars().next() {
                    out.push((c, q));
                    i += n;
                    continue;
                }
            }
        }
        out.push((
            crate::bytes::decode(&[b])
                .chars()
                .next()
                .unwrap_or('\u{fffd}'),
            q,
        ));
        i += 1;
    }
    out
}

fn units_text(units: &[(char, bool)]) -> String {
    units.iter().map(|u| u.0).collect()
}

/// Splits a line into fields the way `read` does. With `count` names the last one gets what is
/// left of the line (minus trailing IFS white space); `usize::MAX` means "all the words" (`-a`).
fn split_words(units: &[(char, bool)], ifs: &str, count: usize) -> Vec<String> {
    let white: Vec<char> = ifs
        .chars()
        .filter(|c| matches!(c, ' ' | '\t' | '\n'))
        .collect();
    let is_sep = |u: &(char, bool)| !u.1 && ifs.contains(u.0);
    let is_white = |u: &(char, bool)| !u.1 && white.contains(&u.0);
    let n = units.len();
    let mut i = 0;
    let mut words: Vec<String> = Vec::new();
    while words.len() < count {
        while i < n && is_white(&units[i]) {
            i += 1;
        }
        if count != usize::MAX && words.len() + 1 == count {
            let mut end = n;
            while end > i && is_white(&units[end - 1]) {
                end -= 1;
            }
            words.push(units_text(&units[i..end]));
            break;
        }
        if i >= n {
            break;
        }
        let start = i;
        while i < n && !is_sep(&units[i]) {
            i += 1;
        }
        words.push(units_text(&units[start..i]));
        if i < n {
            if is_white(&units[i]) {
                while i < n && is_white(&units[i]) {
                    i += 1;
                }
                if i < n && is_sep(&units[i]) {
                    i += 1;
                    while i < n && is_white(&units[i]) {
                        i += 1;
                    }
                }
            } else {
                i += 1;
                while i < n && is_white(&units[i]) {
                    i += 1;
                }
            }
        }
    }
    if count != usize::MAX {
        words.resize(count, String::new());
    }
    words
}

/// `1`, `1.5`, `.5`, `2.`: seconds, never negative.
fn parse_timeout(s: &str) -> Option<Duration> {
    let t = s.trim();
    let (int, frac) = match t.find('.') {
        Some(i) => (&t[..i], &t[i + 1..]),
        None => (t, ""),
    };
    if (int.is_empty() && frac.is_empty())
        || !int.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let secs: u64 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let mut nanos: u32 = 0;
    for (k, b) in frac.bytes().take(9).enumerate() {
        nanos += (b - b'0') as u32 * 10u32.pow(8 - k as u32);
    }
    Some(Duration::new(secs, nanos))
}

fn single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl Shell {
    /// Checks a `-u` argument and returns the descriptor.
    fn read_fd_option(&mut self, cmd: &str, arg: Option<&str>) -> Result<sys::Fd, i32> {
        let fd = match arg {
            None => 0,
            Some(s) => match s.trim().parse::<i32>() {
                Ok(n) if n >= 0 => n,
                _ => {
                    self.builtin_msg(
                        cmd,
                        &format!("{}: invalid file descriptor specification", s),
                    );
                    return Err(1);
                }
            },
        };
        if !sys::fd_is_open(fd) {
            self.builtin_msg(
                cmd,
                &format!("{}: invalid file descriptor: Bad file descriptor", fd),
            );
            return Err(1);
        }
        Ok(fd)
    }

    pub fn bi_read(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("read", args, "ersa:d:i:n:N:p:t:u:", false) {
            Ok(p) => p,
            Err(rc) => return Ok(rc),
        };
        let names: Vec<String> = args[p.idx..].to_vec();
        let raw = p.has('r');
        let silent = p.has('s');
        let delim: Option<u8> = match p.arg('d') {
            Some(d) => Some(crate::bytes::encode(d).first().copied().unwrap_or(0)),
            None => Some(b'\n'),
        };
        let mut nchars: usize = 0;
        let mut exact = false;
        for f in &p.flags {
            if f.c == 'n' || f.c == 'N' {
                let s = f.arg.clone().unwrap_or_default();
                match s.trim().parse::<i64>() {
                    Ok(n) if n >= 0 => {
                        nchars = n as usize;
                        exact = f.c == 'N';
                    }
                    _ => {
                        self.builtin_msg("read", &format!("{}: invalid number", s));
                        return Ok(1);
                    }
                }
            }
        }
        let mut timeout: Option<Duration> = None;
        if let Some(t) = p.arg('t') {
            match parse_timeout(t) {
                Some(d) => timeout = Some(d),
                None => {
                    self.builtin_msg("read", &format!("{}: invalid timeout specification", t));
                    return Ok(1);
                }
            }
        } else if let Some(tm) = self.var_str("TMOUT") {
            if let Ok(n) = tm.trim().parse::<u64>() {
                if n > 0 {
                    timeout = Some(Duration::from_secs(n));
                }
            }
        }
        let fd = match self.read_fd_option("read", p.arg('u')) {
            Ok(fd) => fd,
            Err(rc) => return Ok(rc),
        };
        let arrayname = p.arg('a').map(|s| s.to_string());
        if let Some(a) = &arrayname {
            if !crate::parser::is_name(a) {
                self.builtin_msg("read", &format!("`{}': not a valid identifier", a));
                return Ok(1);
            }
        }
        for n in &names {
            let (base, sub) = split_subscript(n);
            if !crate::parser::is_name(&base) || (sub.is_none() && n.contains('[')) {
                self.builtin_msg("read", &format!("`{}': not a valid identifier", n));
                return Ok(1);
            }
        }
        if timeout == Some(Duration::ZERO) {
            // only asks whether input is waiting
            let ready = sys::wait_readable(&[fd], 0, None);
            return Ok(if matches!(ready, Ok(b) if b != 0) {
                0
            } else {
                1
            });
        }
        if let Some(prompt) = p.arg('p') {
            if sys::isatty_(fd) {
                self.err(prompt);
            }
        }

        // ---- read the data
        let deadline = timeout.map(|t| Instant::now() + t);
        let mut data: Vec<(u8, bool)> = Vec::new();
        let mut status = 0;
        {
            let _tty = TtyGuard::new(fd, silent, nchars > 0);
            let mut input = Input::new(fd);
            let utf8 = sys::utf8_locale();
            let mut pass_next = false;
            let mut count = 0usize;
            let mut cont = 0usize;
            if nchars == 0 && p.flags.iter().any(|f| f.c == 'n' || f.c == 'N') {
                // `-n 0`: nothing to read
            } else {
                loop {
                    let c = match input.getc(deadline) {
                        Ok(Some(c)) => c,
                        Ok(None) => {
                            status = 1;
                            break;
                        }
                        Err(Stop::Timeout) => {
                            status = 128 + sys::SIGALRM;
                            break;
                        }
                        Err(Stop::Interrupted) => {
                            let sig = pending_signal();
                            self.check_signals()?;
                            match sig {
                                None => continue,
                                Some(s) => {
                                    status = 128 + s;
                                    break;
                                }
                            }
                        }
                        Err(Stop::Failed(e)) => {
                            self.builtin_msg(
                                "read",
                                &format!("read error: {}: {}", fd, sys::io_message(&e)),
                            );
                            status = 1;
                            break;
                        }
                    };
                    let mut quoted = false;
                    if pass_next {
                        pass_next = false;
                        if c == b'\n' {
                            continue; // a backslash and a newline join lines
                        }
                        quoted = true;
                    } else if c == b'\\' && !raw {
                        pass_next = true;
                        continue;
                    } else if !exact && Some(c) == delim {
                        break;
                    } else if c == 0 {
                        continue;
                    }
                    data.push((c, quoted));
                    if nchars > 0 {
                        // count characters, not bytes, in a UTF-8 locale
                        if cont > 0 && utf8 && (c & 0xC0) == 0x80 {
                            cont -= 1;
                        } else {
                            cont = 0;
                            if utf8 {
                                cont = match c {
                                    0xC2..=0xDF => 1,
                                    0xE0..=0xEF => 2,
                                    0xF0..=0xF4 => 3,
                                    _ => 0,
                                };
                            }
                            count += 1;
                        }
                        if cont == 0 && count >= nchars {
                            break;
                        }
                    }
                }
            }
        }

        // ---- store it
        let units = decode_units(&data);
        let mut failed = false;
        if let Some(arr) = arrayname {
            let ifs = if exact { String::new() } else { self.ifs() };
            let words = split_words(&units, &ifs, usize::MAX);
            let elems: Vec<(Option<Key>, String)> = words.into_iter().map(|w| (None, w)).collect();
            if !self.assign_array(&arr, elems, false, false)? {
                failed = true;
            }
        } else if names.is_empty() {
            if !self.assign_var("REPLY", None, units_text(&units), false)? {
                failed = true;
            }
        } else {
            let ifs = if exact { String::new() } else { self.ifs() };
            let words = split_words(&units, &ifs, names.len());
            for (name, word) in names.iter().zip(words) {
                let (base, sub) = split_subscript(name);
                let key = match sub {
                    Some(s) => Some(self.subscript_key(&base, &s)?),
                    None => None,
                };
                if !self.assign_var(&base, key, word, false)? {
                    failed = true;
                }
            }
        }
        if failed && status == 0 {
            status = 1;
        }
        Ok(status)
    }

    pub fn bi_mapfile(&mut self, cmd: &str, args: &[String]) -> R<i32> {
        let p = match self.parse_opts(cmd, args, "d:n:O:s:tu:C:c:", false) {
            Ok(p) => p,
            Err(rc) => return Ok(rc),
        };
        let delim: u8 = match p.arg('d') {
            Some(d) => crate::bytes::encode(d).first().copied().unwrap_or(0),
            None => b'\n',
        };
        let chop = p.has('t');
        let num = |this: &mut Shell, c: char, what: &str| -> Result<Option<i64>, i32> {
            match p.arg(c) {
                None => Ok(None),
                Some(s) => match s.trim().parse::<i64>() {
                    Ok(n) if n >= 0 => Ok(Some(n)),
                    _ => {
                        this.builtin_msg(cmd, &format!("{}: {}", s, what));
                        Err(1)
                    }
                },
            }
        };
        let max_lines = match num(self, 'n', "invalid line count") {
            Ok(v) => v.unwrap_or(0),
            Err(rc) => return Ok(rc),
        };
        let origin = match num(self, 'O', "invalid array origin") {
            Ok(v) => v,
            Err(rc) => return Ok(rc),
        };
        let skip = match num(self, 's', "invalid line count") {
            Ok(v) => v.unwrap_or(0),
            Err(rc) => return Ok(rc),
        };
        let quantum = match p.arg('c') {
            None => 5000,
            Some(s) => match s.trim().parse::<i64>() {
                Ok(n) if n > 0 => n,
                _ => {
                    self.builtin_msg(cmd, &format!("{}: invalid callback quantum", s));
                    return Ok(1);
                }
            },
        };
        let callback = p.arg('C').map(|s| s.to_string());
        let fd = match self.read_fd_option(cmd, p.arg('u')) {
            Ok(fd) => fd,
            Err(rc) => return Ok(rc),
        };
        let operands = &args[p.idx..];
        let name = operands
            .first()
            .cloned()
            .unwrap_or_else(|| "MAPFILE".to_string());
        if !crate::parser::is_name(&name) {
            self.builtin_msg(cmd, &format!("`{}': not a valid identifier", name));
            return Ok(1);
        }
        if self.vars.get(&name).is_some_and(|v| v.is_assoc()) {
            self.builtin_msg(cmd, &format!("{}: not an indexed array", name));
            return Ok(1);
        }
        if self.vars.get(&name).is_some_and(|v| v.readonly()) {
            self.builtin_msg(&name, "readonly variable");
            return Ok(1);
        }

        let mut input = Input::new(fd);
        let start = origin.unwrap_or(0);
        if origin.is_none() {
            // the array starts out empty
            self.assign_array(&name, Vec::new(), false, false)?;
        }
        let mut skipped = 0;
        let mut line_count: i64 = 0;
        let mut batch: Vec<(Option<Key>, String)> = Vec::new();
        let status = 0;
        loop {
            let mut line: Vec<u8> = Vec::new();
            let mut got_delim = false;
            loop {
                match input.getc(None) {
                    Ok(Some(c)) => {
                        if c == delim {
                            got_delim = true;
                            break;
                        }
                        if c != 0 {
                            line.push(c);
                        }
                    }
                    Ok(None) => break,
                    Err(Stop::Interrupted) => {
                        self.check_signals()?;
                    }
                    Err(Stop::Timeout) => break,
                    // a descriptor that cannot be read counts as an empty one
                    Err(Stop::Failed(_)) => break,
                }
            }
            if !got_delim && line.is_empty() {
                break;
            }
            if skipped < skip {
                skipped += 1;
                if !got_delim {
                    break;
                }
                continue;
            }
            let mut text = crate::bytes::decode(&line);
            if got_delim && !chop && delim != 0 {
                text.push(delim as char);
            }
            let index = start + line_count;
            line_count += 1;
            if let Some(cb) = &callback {
                if line_count % quantum == 0 {
                    if !batch.is_empty() {
                        let elems = std::mem::take(&mut batch);
                        self.assign_array(&name, elems, true, false)?;
                    }
                    let call = format!("{} {} {}", cb, index, single_quote(&text));
                    self.run_text(&call, cmd, 1, SrcKind::Eval)?;
                }
            }
            batch.push((Some(Key::Idx(index)), text));
            if max_lines > 0 && line_count >= max_lines {
                break;
            }
            if !got_delim {
                break;
            }
        }
        drop(input);
        if !batch.is_empty() {
            self.assign_array(&name, batch, true, false)?;
        }
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<(char, bool)> {
        s.chars().map(|c| (c, false)).collect()
    }

    #[test]
    fn splitting_whitespace() {
        assert_eq!(
            split_words(&units("  a  b   c  "), " \t\n", 2),
            vec!["a", "b   c"]
        );
        assert_eq!(split_words(&units("a"), " \t\n", 3), vec!["a", "", ""]);
        assert_eq!(split_words(&units(" x y "), " \t\n", 1), vec!["x y"]);
        assert_eq!(
            split_words(&units(" x  y "), " \t\n", usize::MAX),
            vec!["x", "y"]
        );
    }

    #[test]
    fn splitting_other_separators() {
        assert_eq!(split_words(&units("a:b:c"), ":", 2), vec!["a", "b:c"]);
        assert_eq!(
            split_words(&units("a::c"), ":", usize::MAX),
            vec!["a", "", "c"]
        );
        assert_eq!(split_words(&units(":x"), ":", 2), vec!["", "x"]);
        assert_eq!(split_words(&units("a:b:"), ":", usize::MAX), vec!["a", "b"]);
        assert_eq!(split_words(&units("a b"), "", 2), vec!["a b", ""]);
    }

    #[test]
    fn escaped_separators_stay() {
        let mut u = units("a b");
        u[1].1 = true;
        assert_eq!(split_words(&u, " ", 2), vec!["a b", ""]);
    }

    #[test]
    fn timeouts() {
        assert_eq!(parse_timeout("1.5"), Some(Duration::new(1, 500_000_000)));
        assert_eq!(parse_timeout(".25"), Some(Duration::new(0, 250_000_000)));
        assert_eq!(parse_timeout("2."), Some(Duration::new(2, 0)));
        assert_eq!(parse_timeout("-1"), None);
        assert_eq!(parse_timeout("x"), None);
        assert_eq!(parse_timeout("."), None);
    }

    #[test]
    fn utf8_units() {
        let data: Vec<(u8, bool)> = "é\u{e9}"
            .bytes()
            .map(|b| (b, false))
            .chain(std::iter::once((0xffu8, false)))
            .collect();
        let u = decode_units(&data);
        assert_eq!(u.len(), 3);
        assert_eq!(u[0].0, 'é');
        assert!(crate::bytes::is_raw(u[2].0));
    }
}

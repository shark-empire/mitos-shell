//! File tests shared by `test`, `[` and `[[`, and the `test` builtin itself.

use super::*;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};

fn stat(path: &str) -> Option<fs::Metadata> {
    fs::metadata(bytes::path(path)).ok()
}

fn lstat(path: &str) -> Option<fs::Metadata> {
    fs::symlink_metadata(bytes::path(path)).ok()
}

pub fn is_file_unary(op: &str) -> bool {
    matches!(
        op,
        "-a" | "-b"
            | "-c"
            | "-d"
            | "-e"
            | "-f"
            | "-g"
            | "-h"
            | "-k"
            | "-p"
            | "-r"
            | "-s"
            | "-u"
            | "-w"
            | "-x"
            | "-G"
            | "-L"
            | "-N"
            | "-O"
            | "-S"
    )
}

/// Evaluates a file test. `None` when `op` is not one.
pub fn file_unary(op: &str, path: &str) -> Option<bool> {
    if !is_file_unary(op) {
        return None;
    }
    // /dev/fd/N refers to an open descriptor
    let c = bytes::cstring(path);
    Some(match op {
        "-a" | "-e" => stat(path).is_some(),
        "-b" => stat(path).is_some_and(|m| m.file_type().is_block_device()),
        "-c" => stat(path).is_some_and(|m| m.file_type().is_char_device()),
        "-d" => stat(path).is_some_and(|m| m.is_dir()),
        "-f" => stat(path).is_some_and(|m| m.is_file()),
        "-g" => stat(path).is_some_and(|m| m.mode() & 0o2000 != 0),
        "-h" | "-L" => lstat(path).is_some_and(|m| m.file_type().is_symlink()),
        "-k" => stat(path).is_some_and(|m| m.mode() & 0o1000 != 0),
        "-p" => stat(path).is_some_and(|m| m.file_type().is_fifo()),
        "-r" => sys::access(&c, sys::R_OK),
        "-s" => stat(path).is_some_and(|m| m.len() > 0),
        "-u" => stat(path).is_some_and(|m| m.mode() & 0o4000 != 0),
        "-w" => sys::access(&c, sys::W_OK),
        "-x" => sys::access(&c, sys::X_OK),
        "-G" => stat(path).is_some_and(|m| m.gid() == sys::getegid_()),
        "-O" => stat(path).is_some_and(|m| m.uid() == sys::geteuid_()),
        "-S" => stat(path).is_some_and(|m| m.file_type().is_socket()),
        "-N" => stat(path).is_some_and(|m| {
            m.mtime() > m.atime() || (m.mtime() == m.atime() && m.mtime_nsec() > m.atime_nsec())
        }),
        _ => return None,
    })
}

pub fn file_binary(op: &str, a: &str, b: &str) -> bool {
    match op {
        "-nt" => match (stat(a), stat(b)) {
            (Some(x), Some(y)) => (x.mtime(), x.mtime_nsec()) > (y.mtime(), y.mtime_nsec()),
            (Some(_), None) => true,
            _ => false,
        },
        "-ot" => match (stat(a), stat(b)) {
            (Some(x), Some(y)) => (x.mtime(), x.mtime_nsec()) < (y.mtime(), y.mtime_nsec()),
            (None, Some(_)) => true,
            _ => false,
        },
        "-ef" => match (stat(a), stat(b)) {
            (Some(x), Some(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        },
        _ => false,
    }
}

fn is_binop(s: &str) -> bool {
    matches!(
        s,
        "=" | "=="
            | "!="
            | "<"
            | ">"
            | "-eq"
            | "-ne"
            | "-lt"
            | "-le"
            | "-gt"
            | "-ge"
            | "-nt"
            | "-ot"
            | "-ef"
    )
}

fn is_unop(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2
        && b[0] == b'-'
        && matches!(
            b[1],
            b'a' | b'b'
                | b'c'
                | b'd'
                | b'e'
                | b'f'
                | b'g'
                | b'h'
                | b'k'
                | b'n'
                | b'o'
                | b'p'
                | b'r'
                | b's'
                | b't'
                | b'u'
                | b'v'
                | b'w'
                | b'x'
                | b'z'
                | b'G'
                | b'L'
                | b'N'
                | b'O'
                | b'R'
                | b'S'
        )
}

struct T<'a> {
    sh: &'a mut Shell,
    argv: Vec<String>,
    pos: usize,
    err: Option<String>,
}

type TR = Result<bool, ()>;

impl<'a> T<'a> {
    fn syntax(&mut self, msg: String) -> TR {
        if self.err.is_none() {
            self.err = Some(msg);
        }
        Err(())
    }

    fn arg(&self, i: usize) -> &str {
        self.argv.get(i).map(|s| s.as_str()).unwrap_or("")
    }

    fn one(&self, s: &str) -> bool {
        !s.is_empty()
    }

    fn unary(&mut self, op: &str, a: &str) -> TR {
        Ok(match op {
            "-z" => a.is_empty(),
            "-n" => !a.is_empty(),
            "-t" => match a.trim().parse::<i32>() {
                Ok(n) => sys::isatty_(n),
                Err(_) => {
                    return self.syntax(format!("{}: integer expression expected", a));
                }
            },
            "-o" => self.sh.opts.get(a).unwrap_or(false),
            "-v" => self.sh.test_var_set(a),
            "-R" => self
                .sh
                .vars
                .get(a)
                .is_some_and(|v| v.attrs & NAMEREF != 0 && v.is_set()),
            _ => file_unary(op, a).unwrap_or(false),
        })
    }

    fn binary(&mut self, l: &str, op: &str, r: &str) -> TR {
        Ok(match op {
            "=" | "==" => l == r,
            "!=" => l != r,
            "<" => l < r,
            ">" => l > r,
            "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
                let a = match parse_int(l) {
                    Some(v) => v,
                    None => return self.syntax(format!("{}: integer expression expected", l)),
                };
                let b = match parse_int(r) {
                    Some(v) => v,
                    None => return self.syntax(format!("{}: integer expression expected", r)),
                };
                match op {
                    "-eq" => a == b,
                    "-ne" => a != b,
                    "-lt" => a < b,
                    "-le" => a <= b,
                    "-gt" => a > b,
                    _ => a >= b,
                }
            }
            _ => file_binary(op, l, r),
        })
    }

    fn two(&mut self) -> TR {
        let a0 = self.arg(self.pos).to_string();
        let a1 = self.arg(self.pos + 1).to_string();
        if a0 == "!" {
            return Ok(a1.is_empty());
        }
        if a0.len() == 2 && a0.starts_with('-') && is_unop(&a0) {
            return self.unary(&a0, &a1);
        }
        self.syntax(format!("{}: unary operator expected", a0))
    }

    fn three(&mut self) -> TR {
        let a0 = self.arg(self.pos).to_string();
        let a1 = self.arg(self.pos + 1).to_string();
        let a2 = self.arg(self.pos + 2).to_string();
        if is_binop(&a1) {
            return self.binary(&a0, &a1, &a2);
        }
        if a0 == "!" {
            self.pos += 1;
            return Ok(!self.two()?);
        }
        if a0 == "(" && a2 == ")" {
            return Ok(self.one(&a1));
        }
        if a1 == "-a" {
            return Ok(self.one(&a0) && self.one(&a2));
        }
        if a1 == "-o" {
            return Ok(self.one(&a0) || self.one(&a2));
        }
        self.syntax(format!("{}: binary operator expected", a1))
    }

    fn expr(&mut self) -> TR {
        if self.pos >= self.argv.len() {
            return self.syntax("argument expected".to_string());
        }
        self.or()
    }

    fn or(&mut self) -> TR {
        let mut v = self.and()?;
        while self.pos < self.argv.len() && self.argv[self.pos] == "-o" {
            self.pos += 1;
            let r = self.and()?;
            v = v || r;
        }
        Ok(v)
    }

    fn and(&mut self) -> TR {
        let mut v = self.term()?;
        while self.pos < self.argv.len() && self.argv[self.pos] == "-a" {
            self.pos += 1;
            let r = self.term()?;
            v = v && r;
        }
        Ok(v)
    }

    fn term(&mut self) -> TR {
        if self.pos >= self.argv.len() {
            return self.syntax("argument expected".to_string());
        }
        if self.argv[self.pos] == "!" {
            let mut neg = false;
            while self.pos < self.argv.len() && self.argv[self.pos] == "!" {
                self.pos += 1;
                neg = !neg;
            }
            let v = self.term()?;
            return Ok(if neg { !v } else { v });
        }
        if self.argv[self.pos] == "(" {
            self.pos += 1;
            let v = self.expr()?;
            if self.pos >= self.argv.len() {
                return self.syntax("`)' expected".to_string());
            }
            if self.argv[self.pos] != ")" {
                let a = self.argv[self.pos].clone();
                return self.syntax(format!("`)' expected, found {}", a));
            }
            self.pos += 1;
            return Ok(v);
        }
        let cur = self.argv[self.pos].clone();
        if self.pos + 2 < self.argv.len() && is_binop(self.arg(self.pos + 1)) {
            let op = self.argv[self.pos + 1].clone();
            let r = self.argv[self.pos + 2].clone();
            self.pos += 3;
            return self.binary(&cur, &op, &r);
        }
        if self.pos + 1 < self.argv.len() && is_unop(&cur) {
            let a = self.argv[self.pos + 1].clone();
            self.pos += 2;
            return self.unary(&cur, &a);
        }
        self.pos += 1;
        Ok(self.one(&cur))
    }
}

fn parse_int(s: &str) -> Option<i64> {
    let t = s.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    if t.is_empty() {
        return None;
    }
    t.parse::<i64>().ok()
}

impl Shell {
    /// `test` and `[`.
    pub fn builtin_test(&mut self, args: &[String]) -> i32 {
        let name = args[0].clone();
        let mut argv: Vec<String> = args[1..].to_vec();
        if name == "[" {
            match argv.last() {
                Some(l) if l == "]" => {
                    argv.pop();
                }
                _ => {
                    self.builtin_msg("[", "missing `]'");
                    return 2;
                }
            }
        }
        if argv.is_empty() {
            return 1;
        }
        let n = argv.len();
        let mut t = T {
            sh: self,
            argv,
            pos: 0,
            err: None,
        };
        let r: TR = match n {
            1 => Ok(!t.argv[0].is_empty()),
            2 => t.two(),
            3 => t.three(),
            4 => {
                if t.argv[0] == "!" {
                    t.pos = 1;
                    t.three().map(|v| !v)
                } else if t.argv[0] == "(" && t.argv[3] == ")" {
                    t.pos = 1;
                    t.two()
                } else {
                    t.expr().and_then(|v| {
                        if t.pos != t.argv.len() {
                            let a = t.argv[t.pos].clone();
                            t.syntax(format!("{}: binary operator expected", a))
                        } else {
                            Ok(v)
                        }
                    })
                }
            }
            _ => t.expr().and_then(|v| {
                if t.pos != t.argv.len() {
                    let a = t.argv[t.pos].clone();
                    let _ = a;
                    t.syntax("too many arguments".to_string())
                } else {
                    Ok(v)
                }
            }),
        };
        let err = t.err.take();
        match r {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(()) => {
                if let Some(e) = err {
                    self.builtin_msg(&name, &e);
                }
                2
            }
        }
    }
}

//! echo, pwd, cd and the directory stack, exit/return/break/shift, eval/source/exec, let, umask, ulimit.

use super::super::procs::Lookup;
use super::super::*;
use std::os::unix::fs::MetadataExt;

fn parse_num(s: &str) -> Option<i64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<i64>().ok()
}

/// Backslash escapes of `echo -e`. Returns true when `\c` stopped the output.
pub fn echo_escapes(s: &str, out: &mut Vec<u8>) -> bool {
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    let push_char = |out: &mut Vec<u8>, c: char| {
        if crate::bytes::is_raw(c) {
            out.push(crate::bytes::raw_byte(c));
        } else {
            let mut b = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
        }
    };
    while i < cs.len() {
        let c = cs[i];
        if c != '\\' || i + 1 >= cs.len() {
            push_char(out, c);
            i += 1;
            continue;
        }
        i += 1;
        let e = cs[i];
        i += 1;
        match e {
            'a' => out.push(7),
            'b' => out.push(8),
            'c' => return true,
            'e' | 'E' => out.push(27),
            'f' => out.push(12),
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            'v' => out.push(11),
            '\\' => out.push(b'\\'),
            '0' => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 3 && i < cs.len() && ('0'..='7').contains(&cs[i]) {
                    v = v * 8 + cs[i] as u32 - '0' as u32;
                    i += 1;
                    n += 1;
                }
                out.push(v as u8);
            }
            '1'..='7' => {
                let mut v = e as u32 - '0' as u32;
                let mut n = 1;
                while n < 3 && i < cs.len() && ('0'..='7').contains(&cs[i]) {
                    v = v * 8 + cs[i] as u32 - '0' as u32;
                    i += 1;
                    n += 1;
                }
                out.push(v as u8);
            }
            'x' => {
                let mut v = 0u32;
                let mut n = 0;
                while n < 2 && i < cs.len() && cs[i].is_ascii_hexdigit() {
                    v = v * 16 + cs[i].to_digit(16).unwrap_or(0);
                    i += 1;
                    n += 1;
                }
                if n == 0 {
                    out.extend_from_slice(b"\\x");
                } else {
                    out.push(v as u8);
                }
            }
            'u' | 'U' => {
                let max = if e == 'u' { 4 } else { 8 };
                let mut v = 0u32;
                let mut n = 0;
                while n < max && i < cs.len() && cs[i].is_ascii_hexdigit() {
                    v = v * 16 + cs[i].to_digit(16).unwrap_or(0);
                    i += 1;
                    n += 1;
                }
                if n == 0 {
                    out.push(b'\\');
                    out.push(e as u8);
                } else if let Some(ch) = char::from_u32(v) {
                    push_char(out, ch);
                }
            }
            other => {
                out.push(b'\\');
                push_char(out, other);
            }
        }
    }
    false
}

impl Shell {
    pub fn out_bytes(&mut self, name: &str, data: &[u8]) -> i32 {
        match sys::write_all(1, data) {
            Ok(()) => 0,
            Err(e) => {
                if e.raw_os_error() != Some(sys::EPIPE) {
                    self.builtin_msg(name, &format!("write error: {}", sys::io_message(&e)));
                }
                1
            }
        }
    }

    pub fn bi_echo(&mut self, args: &[String]) -> R<i32> {
        let mut newline = true;
        let mut escapes = self.shopts.xpg_echo;
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if a.len() > 1
                && a.starts_with('-')
                && a[1..].chars().all(|c| matches!(c, 'n' | 'e' | 'E'))
            {
                for c in a[1..].chars() {
                    match c {
                        'n' => newline = false,
                        'e' => escapes = true,
                        _ => escapes = false,
                    }
                }
                i += 1;
            } else {
                break;
            }
        }
        let mut out: Vec<u8> = Vec::new();
        let mut stop = false;
        for (k, a) in args[i..].iter().enumerate() {
            if k > 0 {
                out.push(b' ');
            }
            if escapes {
                if echo_escapes(a, &mut out) {
                    stop = true;
                    break;
                }
            } else {
                bytes::encode_into(&mut out, a);
            }
        }
        if newline && !stop {
            out.push(b'\n');
        }
        Ok(self.out_bytes("echo", &out))
    }

    // ----- directories -----------------------------------------------------------------------

    fn physical_cwd(&mut self) -> Option<String> {
        std::env::current_dir()
            .ok()
            .map(|p| bytes::path_to_string(&p))
    }

    pub fn bi_pwd(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("pwd", args, "LP", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let mut physical = self.opts.physical;
        for f in &p.flags {
            match f.c {
                'L' => physical = false,
                'P' => physical = true,
                _ => {}
            }
        }
        let pwd = self.var_str("PWD");
        let text = if !physical {
            match pwd {
                Some(w) if self.same_dir(&w, ".") => Some(w),
                _ => self.physical_cwd(),
            }
        } else {
            self.physical_cwd()
        };
        match text {
            Some(t) => {
                if physical {
                    self.set_raw("PWD", &t);
                }
                let st = self.out_bytes("pwd", &bytes::encode(&format!("{}\n", t)));
                Ok(st)
            }
            None => {
                self.builtin_msg("pwd", "error retrieving current directory: getcwd: cannot access parent directories: No such file or directory");
                Ok(1)
            }
        }
    }

    fn same_dir(&self, a: &str, b: &str) -> bool {
        match (
            std::fs::metadata(bytes::path(a)),
            std::fs::metadata(bytes::path(b)),
        ) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }

    /// Joins `dir` to `cur` and removes `.` and `..` components without touching the file system.
    fn logical_path(cur: &str, dir: &str) -> String {
        let full = if dir.starts_with('/') {
            dir.to_string()
        } else {
            format!("{}/{}", cur, dir)
        };
        let mut parts: Vec<&str> = Vec::new();
        for c in full.split('/') {
            match c {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                x => parts.push(x),
            }
        }
        if parts.is_empty() {
            "/".to_string()
        } else {
            format!("/{}", parts.join("/"))
        }
    }

    /// Changes directory like `cd`. Returns the error text when it failed.
    pub fn change_dir(&mut self, dir: &str, physical: bool) -> Result<(), String> {
        let old = self.var_str("PWD").unwrap_or_default();
        let old_phys_ok = !old.is_empty();
        let (target, new_pwd): (String, Option<String>) = if physical {
            (dir.to_string(), None)
        } else {
            let base = if old_phys_ok {
                old.clone()
            } else {
                self.physical_cwd().unwrap_or_else(|| "/".to_string())
            };
            let l = Self::logical_path(&base, dir);
            (l.clone(), Some(l))
        };
        match std::env::set_current_dir(bytes::path(&target)) {
            Ok(()) => {}
            Err(e) => {
                // a logical path through a vanished symlink target: try the name as given
                if !physical && std::env::set_current_dir(bytes::path(dir)).is_ok() {
                    let p = self.physical_cwd().unwrap_or_else(|| target.clone());
                    self.finish_cd(&old, p);
                    return Ok(());
                }
                return Err(sys::io_message(&e));
            }
        }
        let new = match new_pwd {
            Some(p) => p,
            None => self.physical_cwd().unwrap_or(target),
        };
        self.finish_cd(&old, new);
        Ok(())
    }

    fn finish_cd(&mut self, old: &str, new: String) {
        match self.vars.get("OLDPWD") {
            Some(_) => self.set_raw("OLDPWD", old),
            None => self.vars.set_global("OLDPWD", Var::str(old)),
        }
        match self.vars.get("PWD") {
            Some(_) => self.set_raw("PWD", &new),
            None => self.vars.set_global("PWD", Var::str(&new)),
        }
    }

    pub fn bi_cd(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("cd", args, "LPe@", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let mut physical = self.opts.physical;
        for f in &p.flags {
            match f.c {
                'L' => physical = false,
                'P' => physical = true,
                _ => {}
            }
        }
        let ops = &args[p.idx..];
        if ops.len() > 1 {
            self.builtin_msg("cd", "too many arguments");
            return Ok(1);
        }
        let mut print = false;
        let mut dir: String = match ops.first() {
            None => match self.var_str("HOME") {
                Some(h) => h,
                None => {
                    self.builtin_msg("cd", "HOME not set");
                    return Ok(1);
                }
            },
            Some(d) if d == "-" => match self.var_str("OLDPWD") {
                Some(o) => {
                    print = true;
                    o
                }
                None => {
                    self.builtin_msg("cd", "OLDPWD not set");
                    return Ok(1);
                }
            },
            Some(d) => d.clone(),
        };
        if dir.is_empty() {
            // `cd ""` stays where it is
            return Ok(0);
        }
        let shown = ops.first().cloned().unwrap_or_else(|| dir.clone());
        if self.mode.restricted {
            self.builtin_msg("cd", "restricted");
            return Ok(1);
        }
        let mut via_cdpath = false;
        if !dir.starts_with('/')
            && !dir.starts_with("./")
            && !dir.starts_with("../")
            && dir != "."
            && dir != ".."
        {
            if let Some(cp) = self.var_str("CDPATH") {
                for ent in cp.split(':') {
                    let cand = if ent.is_empty() {
                        dir.clone()
                    } else if ent.ends_with('/') {
                        format!("{}{}", ent, dir)
                    } else {
                        format!("{}/{}", ent, dir)
                    };
                    if procs::is_directory(&cand) {
                        via_cdpath = !ent.is_empty() && ent != ".";
                        dir = cand;
                        break;
                    }
                }
            }
        }
        if !procs::is_directory(&dir) && self.shopts.cdable_vars {
            if let Some(v) = self.var_str(&shown) {
                if procs::is_directory(&v) {
                    dir = v;
                    print = true;
                }
            }
        }
        if !procs::is_directory(&dir) && self.shopts.cdspell && self.mode.interactive {
            if let Some(fixed) = self.spell_fix_dir(&dir) {
                dir = fixed;
                print = true;
            }
        }
        match self.change_dir(&dir, physical) {
            Ok(()) => {
                if print || via_cdpath {
                    let pwd = self.var_str("PWD").unwrap_or_default();
                    self.out(&format!("{}\n", pwd));
                }
                Ok(0)
            }
            Err(msg) => {
                self.builtin_msg("cd", &format!("{}: {}", shown, msg));
                Ok(1)
            }
        }
    }

    /// `cdspell`: one wrong, missing or swapped character per component.
    fn spell_fix_dir(&mut self, dir: &str) -> Option<String> {
        let (parent, base) = match dir.rfind('/') {
            Some(i) => (&dir[..=i], &dir[i + 1..]),
            None => ("", dir),
        };
        let rd =
            std::fs::read_dir(bytes::path(if parent.is_empty() { "." } else { parent })).ok()?;
        for e in rd.flatten() {
            let n = bytes::os_to_string(&e.file_name());
            if procs::edit_distance(base, &n, 1).is_some() && e.path().is_dir() {
                return Some(format!("{}{}", parent, n));
            }
        }
        None
    }

    fn dirs_list(&mut self, long: bool) -> Vec<String> {
        let mut v = vec![self.var_str("PWD").unwrap_or_default()];
        v.extend(self.dirstack.iter().cloned());
        if !long {
            if let Some(home) = self.var_str("HOME").filter(|h| !h.is_empty() && h != "/") {
                for d in v.iter_mut() {
                    if *d == home {
                        *d = "~".to_string();
                    } else if let Some(rest) = d.strip_prefix(&format!("{}/", home)) {
                        *d = format!("~/{}", rest);
                    }
                }
            }
        }
        v
    }

    pub fn bi_dirs(&mut self, args: &[String]) -> R<i32> {
        let (mut clear, mut long, mut per_line, mut verbose) = (false, false, false, false);
        let mut index: Option<String> = None;
        for a in args {
            if let Some(f) = a.strip_prefix('-') {
                if !f.is_empty() && f.chars().all(|c| c.is_ascii_digit()) {
                    index = Some(a.clone());
                    continue;
                }
                for c in f.chars() {
                    match c {
                        'c' => clear = true,
                        'l' => long = true,
                        'p' => per_line = true,
                        'v' => verbose = true,
                        _ => {
                            self.builtin_msg("dirs", &format!("-{}: invalid option", c));
                            self.print_usage("dirs");
                            return Ok(2);
                        }
                    }
                }
            } else if a.starts_with('+')
                && a.len() > 1
                && a[1..].chars().all(|c| c.is_ascii_digit())
            {
                index = Some(a.clone());
            } else {
                self.builtin_msg("dirs", &format!("{}: invalid argument", a));
                self.print_usage("dirs");
                return Ok(1);
            }
        }
        if clear {
            self.dirstack.clear();
            return Ok(0);
        }
        let list = self.dirs_list(long);
        if let Some(ix) = index {
            let n: usize = ix[1..].parse().unwrap_or(0);
            let idx = if ix.starts_with('-') {
                list.len().checked_sub(1 + n)
            } else {
                Some(n)
            };
            return match idx.and_then(|i| list.get(i)) {
                Some(d) => {
                    self.out(&format!("{}\n", d));
                    Ok(0)
                }
                None => {
                    self.builtin_msg(
                        "dirs",
                        &format!("{}: directory stack index out of range", ix),
                    );
                    Ok(1)
                }
            };
        }
        let mut out = String::new();
        if verbose {
            for (i, d) in list.iter().enumerate() {
                out.push_str(&format!("{:>2}  {}\n", i, d));
            }
        } else if per_line {
            for d in &list {
                out.push_str(d);
                out.push('\n');
            }
        } else {
            out.push_str(&list.join(" "));
            out.push('\n');
        }
        self.out(&out);
        Ok(0)
    }

    pub fn bi_pushd(&mut self, args: &[String]) -> R<i32> {
        let mut no_cd = false;
        let mut operand: Option<String> = None;
        for a in args {
            if a == "-n" {
                no_cd = true;
            } else if (a.starts_with('+') || a.starts_with('-'))
                && a.len() > 1
                && a[1..].chars().all(|c| c.is_ascii_digit())
            {
                operand = Some(a.clone());
            } else if a.starts_with('-') && a.len() > 1 {
                self.builtin_msg("pushd", &format!("{}: invalid option", a));
                self.print_usage("pushd");
                return Ok(2);
            } else if operand.is_some() {
                self.builtin_msg("pushd", "too many arguments");
                return Ok(1);
            } else {
                operand = Some(a.clone());
            }
        }
        let pwd = self.var_str("PWD").unwrap_or_default();
        match operand {
            None => {
                if self.dirstack.is_empty() {
                    self.builtin_msg("pushd", "no other directory");
                    return Ok(1);
                }
                if !no_cd {
                    let top = self.dirstack[0].clone();
                    if let Err(m) = self.change_dir(&top, self.opts.physical) {
                        self.builtin_msg("pushd", &format!("{}: {}", top, m));
                        return Ok(1);
                    }
                    self.dirstack[0] = pwd;
                } else {
                    let top = self.dirstack[0].clone();
                    self.dirstack[0] = pwd;
                    let _ = top;
                }
            }
            Some(o)
                if (o.starts_with('+') || o.starts_with('-'))
                    && o.len() > 1
                    && o[1..].chars().all(|c| c.is_ascii_digit()) =>
            {
                let n: usize = o[1..].parse().unwrap_or(0);
                let mut full = vec![pwd];
                full.extend(self.dirstack.iter().cloned());
                let idx = if o.starts_with('-') {
                    full.len().checked_sub(1 + n)
                } else {
                    Some(n)
                };
                let idx = match idx.filter(|i| *i < full.len()) {
                    Some(i) => i,
                    None => {
                        self.builtin_msg(
                            "pushd",
                            &format!("{}: directory stack index out of range", o),
                        );
                        return Ok(1);
                    }
                };
                full.rotate_left(idx);
                if !no_cd {
                    let top = full[0].clone();
                    if let Err(m) = self.change_dir(&top, self.opts.physical) {
                        self.builtin_msg("pushd", &format!("{}: {}", top, m));
                        return Ok(1);
                    }
                    full.remove(0);
                    self.dirstack = full;
                } else {
                    // rotate the rest only
                    let first = full.remove(0);
                    let _ = first;
                    self.dirstack = full;
                }
            }
            Some(d) => {
                if no_cd {
                    self.dirstack.insert(0, d);
                } else {
                    if let Err(m) = self.change_dir(&d, self.opts.physical) {
                        self.builtin_msg("pushd", &format!("{}: {}", d, m));
                        return Ok(1);
                    }
                    self.dirstack.insert(0, pwd);
                }
            }
        }
        self.bi_dirs(&[])
    }

    pub fn bi_popd(&mut self, args: &[String]) -> R<i32> {
        let mut no_cd = false;
        let mut operand: Option<String> = None;
        for a in args {
            if a == "-n" {
                no_cd = true;
            } else if (a.starts_with('+') || a.starts_with('-'))
                && a.len() > 1
                && a[1..].chars().all(|c| c.is_ascii_digit())
            {
                operand = Some(a.clone());
            } else if a.starts_with('-') {
                self.builtin_msg("popd", &format!("{}: invalid option", a));
                self.print_usage("popd");
                return Ok(2);
            } else {
                self.builtin_msg("popd", &format!("{}: invalid argument", a));
                self.print_usage("popd");
                return Ok(2);
            }
        }
        if self.dirstack.is_empty() {
            self.builtin_msg("popd", "directory stack empty");
            return Ok(1);
        }
        match operand {
            None => {
                let top = self.dirstack[0].clone();
                if !no_cd {
                    if let Err(m) = self.change_dir(&top, self.opts.physical) {
                        self.builtin_msg("popd", &format!("{}: {}", top, m));
                        return Ok(1);
                    }
                }
                self.dirstack.remove(0);
            }
            Some(o) => {
                let n: usize = o[1..].parse().unwrap_or(0);
                let total = self.dirstack.len() + 1;
                let idx = if o.starts_with('-') {
                    total.checked_sub(1 + n)
                } else {
                    Some(n)
                };
                match idx.filter(|i| *i < total) {
                    Some(0) => {
                        let top = self.dirstack[0].clone();
                        if !no_cd {
                            if let Err(m) = self.change_dir(&top, self.opts.physical) {
                                self.builtin_msg("popd", &format!("{}: {}", top, m));
                                return Ok(1);
                            }
                        }
                        self.dirstack.remove(0);
                    }
                    Some(i) => {
                        self.dirstack.remove(i - 1);
                    }
                    None => {
                        self.builtin_msg(
                            "popd",
                            &format!("{}: directory stack index out of range", o),
                        );
                        return Ok(1);
                    }
                }
            }
        }
        self.bi_dirs(&[])
    }

    // ----- control flow ----------------------------------------------------------------------

    pub fn bi_exit(&mut self, args: &[String]) -> R<i32> {
        let mut code = self.status;
        if self.mode.interactive && !self.forked && self.builtin_depth <= 1 {
            // an interactive shell says what it is doing
            self.err(if self.mode.login {
                "logout\n"
            } else {
                "exit\n"
            });
        }
        if let Some(a) = args.first() {
            match parse_num(a) {
                Some(n) => {
                    if args.len() > 1 {
                        self.builtin_msg("exit", "too many arguments");
                        return Ok(1);
                    }
                    code = (n & 0xff) as i32;
                }
                None => {
                    self.builtin_msg("exit", &format!("{}: numeric argument required", a));
                    return Err(Ctl::Exit(2));
                }
            }
        }
        if self.mode.interactive
            && self.builtin_depth <= 1
            && self.jobs.any_running_or_stopped()
            && !self.exit_warned
            && (self.jobs.any_stopped() || self.shopts.checkjobs)
        {
            self.exit_warned = true;
            self.err(if self.jobs.any_stopped() {
                "There are stopped jobs.\n"
            } else {
                "There are running jobs.\n"
            });
            return Ok(1);
        }
        Err(Ctl::Exit(code))
    }

    pub fn bi_logout(&mut self, args: &[String]) -> R<i32> {
        if !self.mode.login {
            self.builtin_msg("logout", "not login shell: use `exit'");
            return Ok(1);
        }
        self.bi_exit(args)
    }

    pub fn bi_return(&mut self, args: &[String]) -> R<i32> {
        let mut code = self.status;
        if let Some(a) = args.first() {
            match parse_num(a) {
                Some(n) => code = (n & 0xff) as i32,
                None => {
                    self.builtin_msg("return", &format!("{}: numeric argument required", a));
                    if self.func_depth() == 0 && self.source_depth == 0 {
                        return Ok(2);
                    }
                    return Err(Ctl::Return(2));
                }
            }
        }
        if self.func_depth() == 0 && self.source_depth == 0 && self.trap_depth == 0 {
            self.builtin_msg(
                "return",
                "can only `return' from a function or sourced script",
            );
            return Ok(1);
        }
        Err(Ctl::Return(code))
    }

    pub fn bi_break(&mut self, args: &[String], is_break: bool) -> R<i32> {
        let name = if is_break { "break" } else { "continue" };
        let mut n: i64 = 1;
        if let Some(a) = args.first() {
            match parse_num(a) {
                Some(v) => {
                    if v <= 0 {
                        self.builtin_msg(name, &format!("{}: loop count out of range", a));
                        return Ok(1);
                    }
                    n = v;
                }
                None => {
                    self.builtin_msg(name, &format!("{}: numeric argument required", a));
                    return Ok(1);
                }
            }
        }
        if self.loop_depth == 0 {
            self.builtin_msg(name, "only meaningful in a `for', `while', or `until' loop");
            return Ok(0);
        }
        let n = (n as u64).min(self.loop_depth as u64) as u32;
        Err(if is_break {
            Ctl::Break(n)
        } else {
            Ctl::Continue(n)
        })
    }

    pub fn bi_shift(&mut self, args: &[String]) -> R<i32> {
        let mut n: i64 = 1;
        if let Some(a) = args.first() {
            match parse_num(a) {
                Some(v) => n = v,
                None => {
                    self.builtin_msg("shift", &format!("{}: numeric argument required", a));
                    return Ok(1);
                }
            }
        }
        if args.len() > 1 {
            self.builtin_msg("shift", "too many arguments");
            return Ok(1);
        }
        if n < 0 || n as usize > self.args.len() {
            if self.shopts.shift_verbose {
                self.builtin_msg("shift", &format!("{}: shift count out of range", n));
            }
            return Ok(1);
        }
        self.args.drain(..n as usize);
        Ok(0)
    }

    pub fn bi_eval(&mut self, args: &[String]) -> R<i32> {
        let mut a = args;
        if a.first().map(|s| s.as_str()) == Some("--") {
            a = &a[1..];
        }
        if a.is_empty() {
            return Ok(0);
        }
        let text = a.join(" ");
        self.eval_string(&text)
    }

    pub fn bi_source(&mut self, name: &str, args: &[String]) -> R<i32> {
        let mut a = args;
        if a.first().map(|s| s.as_str()) == Some("--") {
            a = &a[1..];
        }
        if a.is_empty() {
            self.builtin_msg(name, "filename argument required");
            self.print_usage(name);
            return Ok(2);
        }
        let file = a[0].clone();
        let path = if file.contains('/') {
            file.clone()
        } else {
            let mut found = None;
            if self.shopts.sourcepath {
                for d in self.path_dirs() {
                    let cand = if d.ends_with('/') {
                        format!("{}{}", d, file)
                    } else {
                        format!("{}/{}", d, file)
                    };
                    if std::fs::metadata(bytes::path(&cand))
                        .map(|m| m.is_file())
                        .unwrap_or(false)
                    {
                        found = Some(cand);
                        break;
                    }
                }
            }
            match found {
                Some(p) => p,
                None => {
                    if !self.opts.posix
                        && std::fs::metadata(bytes::path(&file))
                            .map(|m| m.is_file())
                            .unwrap_or(false)
                    {
                        file.clone()
                    } else {
                        self.builtin_msg(name, &format!("{}: file not found", file));
                        return Ok(1);
                    }
                }
            }
        };
        if self.mode.restricted && path.contains('/') {
            self.builtin_msg(name, &format!("{}: restricted", path));
            return Ok(1);
        }
        let extra = if a.len() > 1 {
            Some(a[1..].to_vec())
        } else {
            None
        };
        self.source_file(&path, extra)
    }

    pub fn bi_exec(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("exec", args, "cla:", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let ops = &args[p.idx..];
        if ops.is_empty() {
            return Ok(0);
        }
        if self.mode.restricted {
            self.builtin_msg("exec", "restricted");
            return Ok(1);
        }
        let name = ops[0].clone();
        let path = if name.contains('/') {
            name.clone()
        } else {
            match self.search_path(&name, false).into_iter().next() {
                Some(pth) => pth,
                None => {
                    self.builtin_msg("exec", &format!("{}: not found", name));
                    return self.exec_failed(127);
                }
            }
        };
        let mut argv: Vec<String> = ops.to_vec();
        if let Some(a0) = p.arg('a') {
            argv[0] = a0.to_string();
        }
        if p.has('l') {
            argv[0] = format!("-{}", argv[0]);
        }
        let envp = if p.has('c') {
            Vec::new()
        } else {
            self.child_env()
        };
        if self.mode.interactive && self.term.job_control {
            // the new program takes over the terminal as it is
            if let Some(m) = self.term.modes {
                let _ = sys::tc_set(self.term.tty, sys::TCSADRAIN, &m);
            }
        }
        let st = self.exec_with(&path, &argv, envp);
        self.exec_failed(st)
    }

    fn exec_failed(&mut self, st: i32) -> R<i32> {
        if !self.mode.interactive && !self.shopts.execfail {
            return Err(Ctl::Exit(st));
        }
        // the shell keeps running: put its signal handling back
        let sigs: Vec<usize> = (1..=64).filter(|&s| self.traps.sigs[s].is_some()).collect();
        for s in sigs {
            let a = self.traps.sigs[s].clone();
            self.set_signal_trap(s as i32, a);
        }
        if self.mode.interactive {
            for s in [
                sys::SIGINT,
                sys::SIGTERM,
                sys::SIGQUIT,
                sys::SIGTSTP,
                sys::SIGTTIN,
                sys::SIGTTOU,
                sys::SIGCHLD,
                sys::SIGWINCH,
                sys::SIGHUP,
            ] {
                if self.traps.sigs[s as usize].is_none() {
                    self.restore_signal_default(s);
                }
            }
        }
        Ok(st)
    }

    pub fn bi_let(&mut self, args: &[String]) -> R<i32> {
        if args.is_empty() {
            self.builtin_msg("let", "expression expected");
            return Ok(1);
        }
        let mut last = 0;
        for a in args {
            match self.eval_arith_soft(a, "let") {
                Ok(v) => last = v,
                Err(()) => return Ok(1),
            }
        }
        Ok(if last != 0 { 0 } else { 1 })
    }

    pub fn bi_times(&mut self, _args: &[String]) -> R<i32> {
        let (t, tck) = sys::process_times();
        let tck = if tck > 0 { tck as f64 } else { 100.0 };
        let f = |ticks: i64| -> String {
            let secs = ticks as f64 / tck;
            let m = (secs / 60.0).floor();
            format!("{}m{:.3}s", m as i64, secs - m * 60.0)
        };
        let out = format!("{} {}\n{} {}\n", f(t[0]), f(t[1]), f(t[2]), f(t[3]));
        self.out(&out);
        Ok(0)
    }

    // ----- umask and ulimit ------------------------------------------------------------------

    pub fn bi_umask(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("umask", args, "pS", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let cur = sys::umask_(0);
        sys::umask_(cur);
        let symbolic = p.has('S');
        let ops = &args[p.idx..];
        let sym = |mask: u32| -> String {
            let perms = !mask & 0o777;
            let part = |sh: u32| -> String {
                let v = (perms >> sh) & 7;
                let mut s = String::new();
                if v & 4 != 0 {
                    s.push('r');
                }
                if v & 2 != 0 {
                    s.push('w');
                }
                if v & 1 != 0 {
                    s.push('x');
                }
                s
            };
            format!("u={},g={},o={}", part(6), part(3), part(0))
        };
        if ops.is_empty() {
            let text = if symbolic {
                sym(cur)
            } else {
                format!("{:04o}", cur)
            };
            let out = if p.has('p') {
                format!("umask {}{}\n", if symbolic { "-S " } else { "" }, text)
            } else {
                format!("{}\n", text)
            };
            self.out(&out);
            return Ok(0);
        }
        let m = &ops[0];
        if m.chars().all(|c| c.is_ascii_digit()) {
            match u32::from_str_radix(m, 8) {
                Ok(v) if v <= 0o777 && m.chars().all(|c| c < '8') => {
                    sys::umask_(v);
                    return Ok(0);
                }
                _ => {
                    self.builtin_msg("umask", &format!("{}: octal number out of range", m));
                    return Ok(1);
                }
            }
        }
        // symbolic: operate on the permission bits (the complement of the mask)
        let mut perms = !cur & 0o777;
        for clause in m.split(',') {
            let cs: Vec<char> = clause.chars().collect();
            let mut i = 0;
            let mut who = 0u32;
            while i < cs.len() && matches!(cs[i], 'u' | 'g' | 'o' | 'a') {
                who |= match cs[i] {
                    'u' => 0o700,
                    'g' => 0o070,
                    'o' => 0o007,
                    _ => 0o777,
                };
                i += 1;
            }
            if who == 0 {
                who = 0o777;
            }
            if i >= cs.len() || !matches!(cs[i], '+' | '-' | '=') {
                self.builtin_msg(
                    "umask",
                    &format!(
                        "`{}': invalid symbolic mode operator",
                        cs.get(i).copied().unwrap_or(' ')
                    ),
                );
                return Ok(1);
            }
            while i < cs.len() && matches!(cs[i], '+' | '-' | '=') {
                let op = cs[i];
                i += 1;
                let mut bits = 0u32;
                while i < cs.len() && !matches!(cs[i], '+' | '-' | '=') {
                    let b = match cs[i] {
                        'r' => 4,
                        'w' => 2,
                        'x' => 1,
                        c => {
                            self.builtin_msg(
                                "umask",
                                &format!("`{}': invalid symbolic mode character", c),
                            );
                            return Ok(1);
                        }
                    };
                    bits |= b;
                    i += 1;
                }
                let spread = (bits << 6 | bits << 3 | bits) & who;
                match op {
                    '+' => perms |= spread,
                    '-' => perms &= !spread,
                    _ => perms = (perms & !who) | spread,
                }
            }
        }
        sys::umask_(!perms & 0o777);
        Ok(0)
    }

    pub fn bi_ulimit(&mut self, args: &[String]) -> R<i32> {
        // (flag, resource, divisor, description, unit)
        const TABLE: &[(char, i32, u64, &str, &str)] = &[
            (
                'R',
                sys::RLIMIT_RTTIME,
                1,
                "real-time non-blocking time",
                "microseconds",
            ),
            ('c', sys::RLIMIT_CORE, 1024, "core file size", "blocks"),
            ('d', sys::RLIMIT_DATA, 1024, "data seg size", "kbytes"),
            ('e', sys::RLIMIT_NICE, 1, "scheduling priority", ""),
            ('f', sys::RLIMIT_FSIZE, 1024, "file size", "blocks"),
            ('i', sys::RLIMIT_SIGPENDING, 1, "pending signals", ""),
            (
                'l',
                sys::RLIMIT_MEMLOCK,
                1024,
                "max locked memory",
                "kbytes",
            ),
            ('m', sys::RLIMIT_RSS, 1024, "max memory size", "kbytes"),
            ('n', sys::RLIMIT_NOFILE, 1, "open files", ""),
            ('p', -1, 512, "pipe size", "512 bytes"),
            (
                'q',
                sys::RLIMIT_MSGQUEUE,
                1,
                "POSIX message queues",
                "bytes",
            ),
            ('r', sys::RLIMIT_RTPRIO, 1, "real-time priority", ""),
            ('s', sys::RLIMIT_STACK, 1024, "stack size", "kbytes"),
            ('t', sys::RLIMIT_CPU, 1, "cpu time", "seconds"),
            ('u', sys::RLIMIT_NPROC, 1, "max user processes", ""),
            ('v', sys::RLIMIT_AS, 1024, "virtual memory", "kbytes"),
            ('x', sys::RLIMIT_LOCKS, 1, "file locks", ""),
        ];
        let p = match self.parse_opts("ulimit", args, "SHabcdefiklmnpqrstuvxPRT", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let (mut soft, mut hard) = (p.has('S'), p.has('H'));
        let show_all = p.has('a');
        let mut selected: Vec<char> = p
            .flags
            .iter()
            .filter(|f| {
                TABLE.iter().any(|t| t.0 == f.c)
                    || f.c == 'k'
                    || f.c == 'b'
                    || f.c == 'P'
                    || f.c == 'T'
            })
            .map(|f| f.c)
            .collect();
        selected.retain(|c| TABLE.iter().any(|t| t.0 == *c));
        let ops = &args[p.idx..];
        let get = |res: i32, hard_limit: bool| -> Option<u64> {
            if res < 0 {
                return Some(8 * 512);
            }
            sys::get_rlimit(res)
                .ok()
                .map(|r| if hard_limit { r.max } else { r.cur })
        };
        let fmt = |v: u64, div: u64, res: i32| -> String {
            if v == sys::RLIM_INFINITY {
                "unlimited".to_string()
            } else if res == sys::RLIMIT_NICE {
                (20i64 - v as i64).to_string()
            } else {
                (v / div).to_string()
            }
        };
        if show_all {
            let mut out = String::new();
            for t in TABLE {
                let v = match get(t.1, hard && !soft) {
                    Some(v) => v,
                    None => continue,
                };
                let unit = if t.4.is_empty() {
                    format!("-{}", t.0)
                } else {
                    format!("{}, -{}", t.4, t.0)
                };
                out.push_str(&format!(
                    "{:<26}{:>16} {}\n",
                    t.3,
                    format!("({})", unit),
                    fmt(v, t.2, t.1)
                ));
            }
            // bash right-aligns the "(unit, -x)" column
            let mut aligned = String::new();
            for line in out.lines() {
                aligned.push_str(line);
                aligned.push('\n');
            }
            self.out(&aligned);
            return Ok(0);
        }
        let flag = selected.last().copied().unwrap_or('f');
        let t = TABLE
            .iter()
            .find(|t| t.0 == flag)
            .copied()
            .unwrap_or(TABLE[4]);
        if ops.is_empty() {
            let v = match get(t.1, hard && !soft) {
                Some(v) => v,
                None => {
                    self.builtin_msg(
                        "ulimit",
                        &format!(
                            "{}: cannot get limit: {}",
                            t.3,
                            sys::io_message(&std::io::Error::last_os_error())
                        ),
                    );
                    return Ok(1);
                }
            };
            self.out(&format!("{}\n", fmt(v, t.2, t.1)));
            return Ok(0);
        }
        if ops.len() > 1 {
            self.builtin_msg("ulimit", "too many arguments");
            return Ok(1);
        }
        let cur = sys::get_rlimit(t.1).unwrap_or_default();
        let val = match ops[0].as_str() {
            "unlimited" => sys::RLIM_INFINITY,
            "hard" => cur.max,
            "soft" => cur.cur,
            s => match s.parse::<u64>() {
                Ok(n) => {
                    if t.1 == sys::RLIMIT_NICE {
                        (20u64).saturating_sub(n)
                    } else {
                        n.saturating_mul(t.2)
                    }
                }
                Err(_) => {
                    self.builtin_msg("ulimit", &format!("{}: invalid number", s));
                    return Ok(1);
                }
            },
        };
        if !soft && !hard {
            soft = true;
            hard = true;
        }
        let new = sys::Rlimit {
            cur: if soft { val } else { cur.cur },
            max: if hard { val } else { cur.max },
        };
        if let Err(e) = sys::set_rlimit(t.1, new) {
            self.builtin_msg(
                "ulimit",
                &format!("{}: cannot modify limit: {}", t.3, sys::io_message(&e)),
            );
            return Ok(1);
        }
        Ok(0)
    }

    pub fn bi_caller(&mut self, args: &[String]) -> R<i32> {
        let n: usize = match args.first() {
            Some(a) => match a.parse() {
                Ok(n) => n,
                Err(_) => {
                    self.builtin_msg("caller", &format!("{}: invalid number", a));
                    self.print_usage("caller");
                    return Ok(2);
                }
            },
            None => 0,
        };
        let funcs: Vec<&Frame> = self.frames.iter().rev().collect();
        let Some(f) = funcs.get(n) else { return Ok(1) };
        let line = f.call_line;
        let file = f.caller_file.clone();
        let caller_name = funcs
            .get(n + 1)
            .map(|g| {
                if g.kind == FrameKind::Source {
                    "source".to_string()
                } else {
                    g.name.clone()
                }
            })
            .unwrap_or_else(|| "main".to_string());
        if args.is_empty() {
            self.out(&format!("{} {}\n", line, file));
        } else {
            self.out(&format!("{} {} {}\n", line, caller_name, file));
        }
        Ok(0)
    }

    /// Searches PATH or resolves the name for `command -v`, `type` and friends.
    pub fn resolve_for_type(&mut self, name: &str) -> Lookup {
        self.lookup_external(name)
    }
}

//! Prompt strings: backslash escapes, expansion, and the git status segment.

use super::*;

/// Begin/end of non-printing text (`\[` and `\]`), kept in the expanded prompt for the line editor.
pub const MARK_START: char = '\u{1}';
pub const MARK_END: char = '\u{2}';

/// What the prompt shows about a git work tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitInfo {
    pub branch: String,
    pub detached: bool,
    pub staged: bool,
    pub modified: bool,
    pub untracked: bool,
    pub conflicted: bool,
    pub ahead: u32,
    pub behind: u32,
    /// The status could be read (otherwise only the branch is known).
    pub status_known: bool,
}

impl GitInfo {
    pub fn dirty(&self) -> bool {
        self.staged || self.modified || self.untracked || self.conflicted
    }

    /// `branch` plus status letters: `+` staged, `*` modified, `?` untracked, `!` conflicts,
    /// `↑n` ahead and `↓n` behind. A detached head shows as `@hash`.
    pub fn summary(&self) -> String {
        let mut s = String::new();
        if self.detached {
            s.push('@');
        }
        s.push_str(&self.branch);
        if self.staged {
            s.push('+');
        }
        if self.modified {
            s.push('*');
        }
        if self.untracked {
            s.push('?');
        }
        if self.conflicted {
            s.push('!');
        }
        if self.ahead > 0 {
            s.push_str(&format!("↑{}", self.ahead));
        }
        if self.behind > 0 {
            s.push_str(&format!("↓{}", self.behind));
        }
        s
    }
}

/// The directory that holds `HEAD` for the work tree around `dir`.
fn find_git_dir(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut cur = dir.to_path_buf();
    loop {
        let dot = cur.join(".git");
        if let Ok(m) = std::fs::metadata(&dot) {
            if m.is_dir() {
                return Some(dot);
            }
            if m.is_file() {
                // a work tree or submodule: `gitdir: path`
                if let Ok(text) = std::fs::read_to_string(&dot) {
                    if let Some(rest) = text.trim().strip_prefix("gitdir:") {
                        let p = std::path::Path::new(rest.trim());
                        return Some(if p.is_absolute() {
                            p.to_path_buf()
                        } else {
                            cur.join(p)
                        });
                    }
                }
                return None;
            }
        }
        if !cur.pop() {
            return None;
        }
    }
}

/// Branch (or short hash) straight from `HEAD`, without starting a process.
fn read_head(git_dir: &std::path::Path) -> Option<GitInfo> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    let mut info = GitInfo::default();
    if let Some(r) = head.strip_prefix("ref:") {
        let r = r.trim();
        info.branch = r.strip_prefix("refs/heads/").unwrap_or(r).to_string();
    } else if head.len() >= 7 && head.bytes().all(|b| b.is_ascii_hexdigit()) {
        info.detached = true;
        info.branch = head[..7].to_string();
    } else {
        return None;
    }
    Some(info)
}

/// Runs `git status` with a deadline; None when git is missing, slow or fails.
fn git_status_output(cwd: &std::path::Path, timeout_ms: u64) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new("git")
        // never run a repository's own hooks or helpers just because the prompt looks at it
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-optional-locks",
        ])
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // read on a helper thread so that the deadline also covers a slow producer
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    match rx.recv_timeout(std::time::Duration::from_millis(timeout_ms)) {
        Ok(buf) => {
            let st = child.wait().ok()?;
            if st.success() {
                Some(String::from_utf8_lossy(&buf).into_owned())
            } else {
                None
            }
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// Parses `git status --porcelain=v2 --branch` output.
pub fn parse_porcelain_v2(text: &str) -> GitInfo {
    let mut info = GitInfo::default();
    let mut oid = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            oid = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("# branch.head ") {
            let b = rest.trim();
            if b == "(detached)" {
                info.detached = true;
            } else {
                info.branch = b.to_string();
            }
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for part in rest.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    info.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    info.behind = n.parse().unwrap_or(0);
                }
            }
        } else if line.starts_with("1 ") || line.starts_with("2 ") {
            let mut it = line.split(' ');
            it.next();
            if let Some(xy) = it.next() {
                let b = xy.as_bytes();
                if b.len() == 2 {
                    if b[0] != b'.' {
                        info.staged = true;
                    }
                    if b[1] != b'.' {
                        info.modified = true;
                    }
                }
            }
        } else if line.starts_with("u ") {
            info.conflicted = true;
        } else if line.starts_with("? ") {
            info.untracked = true;
        }
    }
    if info.detached {
        info.branch = oid.chars().take(7).collect();
    }
    info.status_known = true;
    info
}

/// Git information for the work tree around `cwd`, if there is one.
pub fn git_info(cwd: &str) -> Option<GitInfo> {
    let dir = crate::bytes::path(cwd);
    let git_dir = find_git_dir(&dir)?;
    let mut info = read_head(&git_dir)?;
    let enabled = std::env::var("MITOS_GIT_STATUS")
        .map(|v| v != "0")
        .unwrap_or(true);
    if enabled {
        let timeout = std::env::var("MITOS_GIT_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(400);
        if let Some(out) = git_status_output(&dir, timeout) {
            let full = parse_porcelain_v2(&out);
            if !full.branch.is_empty() || full.detached {
                return Some(full);
            }
        }
    }
    info.status_known = false;
    Some(info)
}

fn dirtrim(path: &str, n: usize) -> String {
    if n == 0 {
        return path.to_string();
    }
    let (prefix, rest) = if let Some(r) = path.strip_prefix("~/") {
        ("~/", r)
    } else if path == "~" {
        return path.to_string();
    } else {
        ("/", path.trim_start_matches('/'))
    };
    let comps: Vec<&str> = rest.split('/').filter(|c| !c.is_empty()).collect();
    if comps.len() <= n {
        return path.to_string();
    }
    let tail = comps[comps.len() - n..].join("/");
    format!("{}.../{}", if prefix == "/" { "" } else { prefix }, tail)
}

/// Protects text produced by an escape from being expanded a second time.
fn protect(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl Shell {
    /// `${var@P}` and friends: no markers for the line editor.
    pub fn expand_prompt(&mut self, text: &str) -> String {
        self.expand_prompt_with(text, false)
    }

    /// Expands the escapes of a prompt string and then, with `promptvars`, its `$` expansions.
    pub fn expand_prompt_with(&mut self, text: &str, markers: bool) -> String {
        let promptvars = self.shopts.promptvars;
        let decoded = self.decode_prompt(text, markers, promptvars);
        if !promptvars {
            return decoded;
        }
        let word = crate::parser::prompt_text(&decoded);
        // an error in a substitution must not leave the prompt in a half-run state
        let saved = (self.status, self.lineno);
        let r = self.expand_str(&word);
        self.status = saved.0;
        self.lineno = saved.1;
        match r {
            Ok(s) => s,
            Err(_) => decoded,
        }
    }

    fn decode_prompt(&mut self, text: &str, markers: bool, protect_out: bool) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        let mut git: Option<Option<GitInfo>> = None;
        while i < chars.len() {
            let c = chars[i];
            if c != '\\' || i + 1 >= chars.len() {
                out.push(c);
                i += 1;
                continue;
            }
            i += 1;
            let e = chars[i];
            i += 1;
            // text the escape produced; `raw` is inserted without protection
            let mut produced: Option<String> = None;
            let mut raw: Option<String> = None;
            match e {
                'a' => produced = Some("\u{7}".to_string()),
                'e' => produced = Some("\u{1b}".to_string()),
                'n' => produced = Some("\n".to_string()),
                'r' => produced = Some("\r".to_string()),
                '\\' => produced = Some("\\".to_string()),
                '[' => {
                    if markers {
                        raw = Some(MARK_START.to_string());
                    } else {
                        raw = Some(String::new());
                    }
                }
                ']' => {
                    if markers {
                        raw = Some(MARK_END.to_string());
                    } else {
                        raw = Some(String::new());
                    }
                }
                '0'..='7' => {
                    // up to three octal digits
                    let mut v = e.to_digit(8).unwrap();
                    let mut n = 1;
                    while n < 3 && i < chars.len() && chars[i].is_digit(8) {
                        v = v * 8 + chars[i].to_digit(8).unwrap();
                        i += 1;
                        n += 1;
                    }
                    let b = (v & 0xff) as u8;
                    produced = Some(crate::bytes::decode(&[b]));
                }
                'd' => produced = Some(sys::format_time("%a %b %d", sys::now_secs(), false)),
                'D' => {
                    let mut fmt = String::new();
                    if i < chars.len() && chars[i] == '{' {
                        if let Some(close) = chars[i + 1..].iter().position(|&x| x == '}') {
                            fmt = chars[i + 1..i + 1 + close].iter().collect();
                            i += close + 2;
                        }
                    }
                    let f = if fmt.is_empty() {
                        "%X".to_string()
                    } else {
                        fmt
                    };
                    produced = Some(sys::format_time(&f, sys::now_secs(), false));
                }
                'h' | 'H' => {
                    let h = self.var_str_plain("HOSTNAME").unwrap_or_else(sys::hostname);
                    produced = Some(if e == 'h' {
                        h.split('.').next().unwrap_or("").to_string()
                    } else {
                        h
                    });
                }
                'j' => produced = Some(self.jobs.list.len().to_string()),
                'l' => {
                    let name = sys::ttyname_(0)
                        .or_else(|| sys::ttyname_(2))
                        .unwrap_or_else(|| "tty".to_string());
                    produced = Some(basename(&name).to_string());
                }
                's' => produced = Some(self.shell_name.clone()),
                't' => produced = Some(sys::format_time("%H:%M:%S", sys::now_secs(), false)),
                'T' => produced = Some(sys::format_time("%I:%M:%S", sys::now_secs(), false)),
                '@' => produced = Some(sys::format_time("%I:%M %p", sys::now_secs(), false)),
                'A' => produced = Some(sys::format_time("%H:%M", sys::now_secs(), false)),
                'u' => {
                    let u = self
                        .var_str_plain("USER")
                        .or_else(|| self.var_str_plain("LOGNAME"))
                        .or_else(|| sys::getpw_by_uid(sys::geteuid_()).map(|p| p.name))
                        .unwrap_or_else(|| sys::geteuid_().to_string());
                    produced = Some(u);
                }
                'v' => {
                    produced = Some(
                        super::startup::VERSION
                            .rsplitn(2, '.')
                            .last()
                            .unwrap_or("")
                            .to_string(),
                    )
                }
                'V' => produced = Some(super::startup::VERSION.to_string()),
                'w' | 'W' => {
                    let pwd = self
                        .var_str_plain("PWD")
                        .filter(|p| !p.is_empty())
                        .unwrap_or_else(|| {
                            std::env::current_dir()
                                .map(|p| crate::bytes::path_to_string(&p))
                                .unwrap_or_default()
                        });
                    let home = self.var_str_plain("HOME").unwrap_or_default();
                    let abbreviated = |p: &str| -> String {
                        if !home.is_empty() && home != "/" {
                            if p == home {
                                return "~".to_string();
                            }
                            if let Some(rest) =
                                p.strip_prefix(&format!("{}/", home.trim_end_matches('/')))
                            {
                                return format!("~/{}", rest);
                            }
                        }
                        p.to_string()
                    };
                    if e == 'w' {
                        let mut p = abbreviated(&pwd);
                        let trim = self
                            .var_str_plain("PROMPT_DIRTRIM")
                            .and_then(|v| v.trim().parse::<i64>().ok())
                            .filter(|&n| n > 0)
                            .unwrap_or(0) as usize;
                        if trim > 0 {
                            p = dirtrim(&p, trim);
                        }
                        produced = Some(p);
                    } else {
                        let p = abbreviated(&pwd);
                        produced = Some(if p == "/" || p == "~" {
                            p
                        } else {
                            basename(&p).to_string()
                        });
                    }
                }
                '!' => produced = Some((self.hist_cmd_number + 1).to_string()),
                '#' => produced = Some((self.command_number + 1).to_string()),
                '$' => {
                    produced = Some(if sys::geteuid_() == 0 {
                        "#".to_string()
                    } else {
                        "$".to_string()
                    })
                }
                'g' | 'G' => {
                    if git.is_none() {
                        let cwd = self.var_str_plain("PWD").unwrap_or_default();
                        git = Some(git_info(&cwd));
                    }
                    if let Some(Some(info)) = &git {
                        if e == 'g' {
                            produced = Some(info.summary());
                        } else {
                            let mark = if info.dirty() { "*" } else { "" };
                            produced = Some(format!(
                                " ({}{}{})",
                                if info.detached { "@" } else { "" },
                                info.branch,
                                mark
                            ));
                        }
                    } else {
                        produced = Some(String::new());
                    }
                }
                other => {
                    // unknown escapes stay as they are
                    raw = Some(format!("\\{}", other));
                }
            }
            if let Some(r) = raw {
                out.push_str(&r);
            } else if let Some(p) = produced {
                if protect_out {
                    out.push_str(&protect(&p));
                } else {
                    out.push_str(&p);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_branch_and_status() {
        let t = "# branch.oid abcdef0123456789\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -1\n1 .M N... 100644 100644 100644 a b file\n? new.txt\n";
        let g = parse_porcelain_v2(t);
        assert_eq!(g.branch, "main");
        assert!(g.modified && g.untracked && !g.staged);
        assert_eq!((g.ahead, g.behind), (2, 1));
        assert_eq!(g.summary(), "main*?↑2↓1");
    }

    #[test]
    fn porcelain_detached_head() {
        let t = "# branch.oid abcdef0123456789\n# branch.head (detached)\n2 R. N... 100644 100644 100644 a b R100 new\told\n";
        let g = parse_porcelain_v2(t);
        assert!(g.detached && g.staged);
        assert_eq!(g.summary(), "@abcdef0+");
    }

    #[test]
    fn dirtrim_keeps_tail() {
        assert_eq!(dirtrim("~/a/b/c/d", 2), "~/.../c/d");
        assert_eq!(dirtrim("/a/b/c/d", 2), ".../c/d");
        assert_eq!(dirtrim("~/a", 2), "~/a");
    }

    #[test]
    fn protect_quotes_specials() {
        assert_eq!(protect("a$b\"c\\"), "a\\$b\\\"c\\\\");
    }
}

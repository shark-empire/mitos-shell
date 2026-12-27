//! Command history: the in-memory list, `HISTCONTROL`/`HISTIGNORE` filtering and the history file.

use super::*;
use std::io::Write as _;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub text: String,
    /// Seconds since the epoch when the command was entered (0: unknown).
    pub time: i64,
}

#[derive(Default)]
pub struct History {
    pub entries: Vec<Entry>,
    /// Number of the oldest entry (history numbers keep counting after old entries drop off).
    pub base: u64,
    /// Entries that are already in the history file (so `history -a` appends only the rest).
    pub synced: usize,
    /// Index of the first entry added by this session (for `history -a`/`-n` bookkeeping).
    pub session_start: usize,
    /// How many lines of the history file `history -n` has already read.
    pub file_lines_read: usize,
}

impl History {
    pub fn new() -> History {
        History {
            entries: Vec::new(),
            base: 1,
            synced: 0,
            session_start: 0,
            file_lines_read: 0,
        }
    }

    /// The number the next entry will get.
    pub fn next_number(&self) -> u64 {
        self.base + self.entries.len() as u64
    }

    /// The number of the newest entry (0 when empty).
    pub fn last_number(&self) -> u64 {
        if self.entries.is_empty() {
            0
        } else {
            self.base + self.entries.len() as u64 - 1
        }
    }

    pub fn get_number(&self, n: u64) -> Option<&Entry> {
        if n < self.base {
            return None;
        }
        self.entries.get((n - self.base) as usize)
    }

    /// Removes the entry with history number `n`.
    pub fn remove_number(&mut self, n: u64) -> bool {
        if n < self.base || (n - self.base) as usize >= self.entries.len() {
            return false;
        }
        let idx = (n - self.base) as usize;
        self.entries.remove(idx);
        if self.synced > idx {
            self.synced -= 1;
        }
        if self.session_start > idx {
            self.session_start -= 1;
        }
        true
    }

    pub fn clear(&mut self) {
        self.base += self.entries.len() as u64;
        self.entries.clear();
        self.synced = 0;
        self.session_start = 0;
        self.file_lines_read = 0;
    }

    /// Drops the oldest entries so that at most `max` remain.
    pub fn trim_to(&mut self, max: usize) {
        if self.entries.len() > max {
            let drop = self.entries.len() - max;
            self.entries.drain(..drop);
            self.base += drop as u64;
            self.synced = self.synced.saturating_sub(drop);
            self.session_start = self.session_start.saturating_sub(drop);
        }
    }
}

/// A limit taken from a variable: None for "unlimited" (negative), Some(n) otherwise.
fn limit_of(value: Option<String>, default: Option<usize>) -> Option<usize> {
    match value {
        None => default,
        Some(v) => match v.trim().parse::<i64>() {
            Ok(n) if n < 0 => None,
            Ok(n) => Some(n as usize),
            Err(_) => default,
        },
    }
}

/// Joins the lines of a multi-line command for a one-line history entry.
pub fn join_lines(lines: &[String], literal: bool) -> String {
    let mut out = String::new();
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim_end_matches('\n');
        if i == 0 {
            out.push_str(line);
            continue;
        }
        if literal {
            out.push('\n');
            out.push_str(line);
            continue;
        }
        let prev = out.trim_end();
        if let Some(stripped) = prev.strip_suffix('\\') {
            // a continued line: glue
            out.truncate(stripped.len());
            out.push_str(line);
            continue;
        }
        let last_word = prev
            .rsplit(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("");
        let no_semi = prev.is_empty()
            || prev.ends_with(';')
            || prev.ends_with('&')
            || prev.ends_with('|')
            || prev.ends_with('(')
            || prev.ends_with('{')
            || matches!(
                last_word,
                "then" | "do" | "else" | "elif" | "in" | "{" | "(" | "!" | "time" | "coproc"
            );
        // an open quote keeps the newline
        let quotes_open = prev.matches('\'').count() % 2 == 1 || prev.matches('"').count() % 2 == 1;
        if quotes_open {
            out.push('\n');
        } else if no_semi {
            out.push(' ');
        } else {
            out.push_str("; ");
        }
        out.push_str(line.trim_start());
    }
    out
}

impl Shell {
    pub fn hist_max(&mut self) -> Option<usize> {
        let v = self.var_str("HISTSIZE");
        limit_of(v, Some(500))
    }

    pub fn hist_file_max(&mut self) -> Option<usize> {
        let v = self.var_str("HISTFILESIZE");
        match v {
            Some(_) => limit_of(v, None),
            None => self.hist_max(),
        }
    }

    pub fn hist_file(&mut self) -> Option<String> {
        self.var_str("HISTFILE").filter(|f| !f.is_empty())
    }

    /// Whether `text` should be remembered according to `HISTCONTROL` and `HISTIGNORE`.
    pub fn hist_wanted(&mut self, text: &str) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let control = self.var_str("HISTCONTROL").unwrap_or_default();
        let kinds: Vec<&str> = control.split(':').map(|s| s.trim()).collect();
        let both = kinds.contains(&"ignoreboth");
        if (both || kinds.contains(&"ignorespace")) && text.starts_with(' ') {
            return false;
        }
        let last = self.history.entries.last().map(|e| e.text.clone());
        if (both || kinds.contains(&"ignoredups")) && last.as_deref() == Some(text) {
            return false;
        }
        if let Some(ignore) = self.var_str("HISTIGNORE").filter(|s| !s.is_empty()) {
            let extglob = self.shopts.extglob;
            for pat in ignore.split(':') {
                if pat.is_empty() {
                    continue;
                }
                if pat == "&" {
                    if last.as_deref() == Some(text) {
                        return false;
                    }
                    continue;
                }
                if crate::expansion::glob::matches(pat, text, extglob, false) {
                    return false;
                }
            }
        }
        true
    }

    /// Adds a command to the history if the settings allow it; returns whether it was kept.
    pub fn record_history(&mut self, text: &str) -> bool {
        if !self.opts.history {
            return false;
        }
        if !self.hist_wanted(text) {
            return false;
        }
        let control = self.var_str("HISTCONTROL").unwrap_or_default();
        if control.split(':').any(|k| k.trim() == "erasedups") {
            let before = self.history.entries.len();
            let mut kept: Vec<Entry> = Vec::with_capacity(before);
            let mut removed_synced = 0usize;
            for (i, e) in std::mem::take(&mut self.history.entries)
                .into_iter()
                .enumerate()
            {
                if e.text == text {
                    if i < self.history.synced {
                        removed_synced += 1;
                    }
                    continue;
                }
                kept.push(e);
            }
            self.history.synced -= removed_synced.min(self.history.synced);
            self.history.entries = kept;
        }
        let max = self.hist_max();
        if max == Some(0) {
            return false;
        }
        self.history.entries.push(Entry {
            text: text.to_string(),
            time: sys::now_secs(),
        });
        if let Some(m) = max {
            self.history.trim_to(m);
        }
        self.hist_cmd_number = self.history.last_number();
        true
    }

    // ----- the file ---------------------------------------------------------------------------

    fn parse_history_text(text: &str) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut time = 0i64;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix('#') {
                if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                    time = rest.parse().unwrap_or(0);
                    continue;
                }
            }
            if line.is_empty() {
                continue;
            }
            out.push(Entry {
                text: line.to_string(),
                time,
            });
            time = 0;
        }
        out
    }

    /// Reads the history file into the list (replacing it).
    pub fn load_history(&mut self) {
        let Some(file) = self.hist_file() else { return };
        let Ok(data) = std::fs::read(bytes::path(&file)) else {
            return;
        };
        let text = bytes::decode_vec(data);
        let mut entries = Self::parse_history_text(&text);
        let lines = text.lines().count();
        if let Some(max) = self.hist_max() {
            if entries.len() > max {
                let drop = entries.len() - max;
                entries.drain(..drop);
            }
        }
        self.history.entries = entries;
        self.history.base = 1;
        self.history.synced = self.history.entries.len();
        self.history.session_start = self.history.entries.len();
        self.history.file_lines_read = lines;
        self.hist_cmd_number = self.history.last_number();
    }

    /// Reads entries from `file` and appends them to the list (`history -r`).
    pub fn read_history_file(&mut self, file: &str, append_only_new: bool) -> std::io::Result<()> {
        let data = std::fs::read(bytes::path(file))?;
        let text = bytes::decode_vec(data);
        let lines: Vec<&str> = text.lines().collect();
        let total = lines.len();
        let from = if append_only_new {
            self.history.file_lines_read.min(total)
        } else {
            0
        };
        let chunk = lines[from..].join("\n");
        let entries = Self::parse_history_text(&chunk);
        let n = entries.len();
        self.history.entries.extend(entries);
        self.history.file_lines_read = total;
        if let Some(max) = self.hist_max() {
            self.history.trim_to(max);
        }
        let _ = n;
        self.history.synced = self.history.entries.len().min(self.history.entries.len());
        self.hist_cmd_number = self.history.last_number();
        Ok(())
    }

    fn history_file_text(entries: &[Entry], timestamps: bool) -> String {
        let mut s = String::new();
        for e in entries {
            if timestamps && e.time > 0 {
                s.push_str(&format!("#{}\n", e.time));
            }
            s.push_str(&e.text);
            s.push('\n');
        }
        s
    }

    /// Writes the history to `file` (`append`: only the entries not yet saved).
    pub fn write_history_file(&mut self, file: &str, append: bool) -> std::io::Result<()> {
        let timestamps = self.var_str("HISTTIMEFORMAT").is_some();
        let path = bytes::path(file);
        if append {
            let from = self.history.synced.min(self.history.entries.len());
            let text = Self::history_file_text(&self.history.entries[from..], timestamps);
            if text.is_empty() {
                return Ok(());
            }
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&path)?;
            f.write_all(&bytes::encode(&text))?;
            self.history.synced = self.history.entries.len();
            self.history.file_lines_read += text.lines().count();
        } else {
            let text = Self::history_file_text(&self.history.entries, timestamps);
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?;
            f.write_all(&bytes::encode(&text))?;
            self.history.synced = self.history.entries.len();
            self.history.file_lines_read = text.lines().count();
        }
        Ok(())
    }

    /// Keeps only the newest `max` entries of the history file.
    pub fn truncate_history_file(&mut self, file: &str, max: usize) {
        let Ok(data) = std::fs::read(bytes::path(file)) else {
            return;
        };
        let text = bytes::decode_vec(data);
        let mut entries = Self::parse_history_text(&text);
        if entries.len() <= max {
            return;
        }
        let drop = entries.len() - max;
        entries.drain(..drop);
        let timestamps = self.var_str("HISTTIMEFORMAT").is_some();
        let out = Self::history_file_text(&entries, timestamps);
        let _ = std::fs::write(bytes::path(file), bytes::encode(&out));
    }

    /// Saves the history when an interactive shell exits.
    pub fn save_history_on_exit(&mut self) {
        if !self.mode.interactive || !self.opts.history {
            return;
        }
        let Some(file) = self.hist_file() else { return };
        // a file that exists but is not a regular file (like /dev/null) is left alone
        if let Ok(m) = std::fs::metadata(bytes::path(&file)) {
            if !m.is_file() {
                return;
            }
        }
        let max = self.hist_file_max();
        let result = if self.shopts.histappend {
            let r = self.write_history_file(&file, true);
            if let Some(m) = max {
                self.truncate_history_file(&file, m);
            }
            r
        } else {
            if let Some(m) = max {
                if self.history.entries.len() > m {
                    let drop = self.history.entries.len() - m;
                    self.history.entries.drain(..drop);
                    self.history.base += drop as u64;
                }
            }
            self.write_history_file(&file, false)
        };
        let _ = result;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_multiline_commands() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            join_lines(&l(&["if true; then\n", "echo hi\n", "fi\n"]), false),
            "if true; then echo hi; fi"
        );
        assert_eq!(join_lines(&l(&["echo a \\\n", "b\n"]), false), "echo a b");
        assert_eq!(join_lines(&l(&["echo 'a\n", "b'\n"]), false), "echo 'a\nb'");
        assert_eq!(join_lines(&l(&["a\n", "b\n"]), true), "a\nb");
    }

    #[test]
    fn numbering_survives_trimming() {
        let mut h = History::new();
        for i in 0..5 {
            h.entries.push(Entry {
                text: format!("c{}", i),
                time: 0,
            });
        }
        h.trim_to(3);
        assert_eq!(h.base, 3);
        assert_eq!(h.next_number(), 6);
        assert_eq!(h.get_number(3).map(|e| e.text.as_str()), Some("c2"));
        assert!(h.get_number(2).is_none());
    }

    #[test]
    fn file_format_roundtrip() {
        let e = vec![
            Entry {
                text: "ls".into(),
                time: 100,
            },
            Entry {
                text: "pwd".into(),
                time: 0,
            },
        ];
        let t = Shell::history_file_text(&e, true);
        assert_eq!(t, "#100\nls\npwd\n");
        let back = Shell::parse_history_text(&t);
        assert_eq!(back, e);
    }
}

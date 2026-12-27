//! Variables the shell computes on demand.

use super::*;
use std::collections::BTreeMap;

impl Shell {
    pub fn next_random(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33
    }

    pub fn seed_random(&mut self, seed: u64) {
        self.rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        for _ in 0..4 {
            self.next_random();
        }
    }

    pub fn seconds(&self) -> i64 {
        let base = match self.vars.get("SECONDS") {
            Some(v) => v.scalar().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0),
            None => 0,
        };
        base + self.start_instant.elapsed().as_secs() as i64
    }

    pub fn shellopts(&self) -> String {
        let mut v: Vec<&str> = Opts::NAMES
            .iter()
            .copied()
            .filter(|n| self.opts.get(n) == Some(true))
            .collect();
        v.sort();
        v.join(":")
    }

    pub fn bashopts(&self) -> String {
        let mut v: Vec<&str> = options::ShOpts::NAMES
            .iter()
            .copied()
            .filter(|n| {
                self.shopts.get(n) == Some(true) && !matches!(*n, "highlight" | "autosuggest")
            })
            .collect();
        v.sort();
        v.join(":")
    }

    /// The flags in `$-`.
    pub fn flags_string(&self) -> String {
        let mut s = String::new();
        for c in "abefhikmnptuvx".chars() {
            let on = if c == 'i' {
                self.mode.interactive
            } else {
                self.opts.letter(c) == Some(true)
            };
            if on {
                s.push(c);
            }
        }
        for c in "BCEHPT".chars() {
            if self.opts.letter(c) == Some(true) {
                s.push(c);
            }
        }
        if self.mode.restricted {
            s.push('r');
        }
        if self.mode.command_string {
            s.push('c');
        }
        if self.mode.stdin_script {
            s.push('s');
        }
        s
    }

    /// Scalars the shell generates itself.
    pub fn special_scalar(&mut self, name: &str) -> Option<String> {
        let b = name.as_bytes();
        if b.is_empty() || !(b[0].is_ascii_uppercase()) {
            return None;
        }
        Some(match name {
            "RANDOM" => (self.next_random() & 0x7fff).to_string(),
            "SRANDOM" => {
                let mut x = self.srandom;
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                self.srandom = x;
                ((x >> 16) as u32).to_string()
            }
            "SECONDS" => self.seconds().to_string(),
            "LINENO" => self.lineno.to_string(),
            "BASHPID" => sys::getpid_().to_string(),
            "BASH_SUBSHELL" => self.subshell_level.to_string(),
            "BASH_COMMAND" => self.cmd_text.clone(),
            "EPOCHSECONDS" => sys::now_secs().to_string(),
            "EPOCHREALTIME" => {
                let d = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default();
                format!("{}.{:06}", d.as_secs(), d.subsec_micros())
            }
            "SHELLOPTS" => self.shellopts(),
            "BASHOPTS" => self.bashopts(),
            "HISTCMD" => (self.hist_cmd_number + 1).to_string(),
            _ => return None,
        })
    }

    /// Arrays the shell generates itself.
    pub fn dynamic_array(&self, name: &str) -> Option<BTreeMap<i64, String>> {
        let b = name.as_bytes();
        if b.is_empty() || !(b[0].is_ascii_uppercase()) {
            return None;
        }
        match name {
            "FUNCNAME" => {
                let mut m = BTreeMap::new();
                let mut i = 0;
                for f in self.frames.iter().rev() {
                    m.insert(
                        i,
                        if f.kind == FrameKind::Source {
                            "source".to_string()
                        } else {
                            f.name.clone()
                        },
                    );
                    i += 1;
                }
                if i > 0 && self.src_stack.len() > 1 {
                    m.insert(i, "main".to_string());
                }
                if m.is_empty() {
                    None
                } else {
                    Some(m)
                }
            }
            "BASH_SOURCE" => {
                let mut m = BTreeMap::new();
                let mut i = 0;
                // the file each frame is executing, then the script itself
                for k in (0..self.src_stack.len()).rev() {
                    m.insert(i, self.src_stack[k].clone());
                    i += 1;
                }
                if self.frames.is_empty() {
                    m.clear();
                    m.insert(0, self.current_file().to_string());
                }
                Some(m)
            }
            "BASH_LINENO" => {
                let mut m = BTreeMap::new();
                for (i, f) in self.frames.iter().rev().enumerate() {
                    m.insert(i as i64, f.call_line.to_string());
                }
                if !self.frames.is_empty() {
                    m.insert(self.frames.len() as i64, "0".to_string());
                }
                if m.is_empty() {
                    None
                } else {
                    Some(m)
                }
            }
            "GROUPS" => {
                let g = sys::groups();
                Some(
                    g.iter()
                        .enumerate()
                        .map(|(i, x)| (i as i64, x.to_string()))
                        .collect(),
                )
            }
            "DIRSTACK" => {
                let mut m = BTreeMap::new();
                m.insert(0, self.var_str_plain("PWD").unwrap_or_default());
                for (i, d) in self.dirstack.iter().enumerate() {
                    m.insert(i as i64 + 1, d.clone());
                }
                Some(m)
            }
            _ => None,
        }
    }
}

use options::Opts;

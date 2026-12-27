//! `type`, `command`, `builtin`, `hash`, `enable`, `alias`, `unalias` and `help`.

use std::rc::Rc;

use super::help::{HelpEntry, HELP};
use super::*;
use crate::shell::procs::{is_directory, is_executable, Lookup};
use crate::shell::{FuncDef, HashEntry};

/// Where `command -p` looks, whatever `PATH` says.
const STANDARD_PATH: &[&str] = &["/bin", "/usr/bin"];

/// One meaning a command name has.
enum Found {
    Alias(String),
    Keyword,
    Function(Rc<FuncDef>),
    Builtin,
    Hashed(String),
    File(String),
}

impl Found {
    fn kind(&self) -> &'static str {
        match self {
            Found::Alias(_) => "alias",
            Found::Keyword => "keyword",
            Found::Function(_) => "function",
            Found::Builtin => "builtin",
            Found::Hashed(_) | Found::File(_) => "file",
        }
    }
}

struct Search {
    all: bool,
    functions: bool,
    path_only: bool,
}

/// `'...'` as `alias` prints it.
fn alias_value(v: &str) -> String {
    if v == "'" {
        return "\\'".to_string();
    }
    format!("'{}'", v.replace('\'', "'\\''"))
}

fn valid_alias_name(n: &str) -> bool {
    !n.is_empty()
        && !n.chars().any(|c| {
            matches!(
                c,
                ' ' | '\t'
                    | '\n'
                    | ';'
                    | '&'
                    | '|'
                    | '('
                    | ')'
                    | '<'
                    | '>'
                    | '\\'
                    | '\''
                    | '"'
                    | '$'
                    | '`'
                    | '/'
                    | '='
            )
        })
}

/// The bucket bash's command hash table would use, so listings come out in the same order.
fn hash_bucket(name: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for b in crate::bytes::encode(name) {
        h = h.wrapping_mul(16777619);
        h ^= b as u32;
    }
    h & 255
}

impl Shell {
    fn describe_command(&mut self, name: &str, s: &Search) -> Vec<Found> {
        let mut out = Vec::new();
        if !s.path_only {
            if self.shopts.expand_aliases || self.opts.posix {
                if let Some(v) = self.aliases.get(name) {
                    out.push(Found::Alias(v.clone()));
                }
            }
            if (out.is_empty() || s.all) && KEYWORDS.contains(&name) {
                out.push(Found::Keyword);
            }
            if s.functions && (out.is_empty() || s.all) {
                if let Some(f) = self.funcs.get(name) {
                    out.push(Found::Function(f.clone()));
                }
            }
            if (out.is_empty() || s.all)
                && is_builtin(name)
                && !self.disabled_builtins.contains(name)
            {
                out.push(Found::Builtin);
            }
            if !out.is_empty() && !s.all {
                return out;
            }
        }
        if name.contains('/') {
            if is_executable(name) {
                out.push(Found::File(name.to_string()));
            }
            return out;
        }
        if name.is_empty() {
            return out;
        }
        if !s.all {
            if let Some(e) = self.cmd_hash.get_mut(name) {
                e.hits += 1;
                out.push(Found::Hashed(e.path.clone()));
                return out;
            }
        }
        for p in self.search_path(name, s.all) {
            out.push(Found::File(p));
        }
        out
    }

    fn print_description(&mut self, cmd: &str, name: &str, f: &Found) -> i32 {
        let text = match f {
            Found::Alias(v) => format!("{} is aliased to `{}'\n", name, v),
            Found::Keyword => format!("{} is a shell keyword\n", name),
            Found::Function(def) => format!(
                "{} is a function\n{}\n",
                name,
                crate::unparse::function_text(name, &def.body)
            ),
            Found::Builtin => {
                if self.opts.posix && is_special_builtin(name) {
                    format!("{} is a special shell builtin\n", name)
                } else {
                    format!("{} is a shell builtin\n", name)
                }
            }
            Found::Hashed(p) => format!("{} is hashed ({})\n", name, p),
            Found::File(p) => format!("{} is {}\n", name, p),
        };
        self.out_checked(cmd, &text)
    }

    pub fn bi_type(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("type", args, "afptP", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let force_path = p.has('P');
        let path_mode = p.has('p') || force_path;
        let kind_mode = p.has('t');
        let search = Search {
            all: p.has('a'),
            functions: !p.has('f'),
            path_only: force_path,
        };
        let mut status = 0;
        for name in &args[p.idx..] {
            let found = self.describe_command(name, &search);
            if found.is_empty() {
                if !kind_mode && !path_mode {
                    self.builtin_msg("type", &format!("{}: not found", name));
                }
                status = 1;
                continue;
            }
            for f in &found {
                let st = if kind_mode {
                    let line = format!("{}\n", f.kind());
                    self.out_checked("type", &line)
                } else if path_mode {
                    match f {
                        Found::Hashed(path) | Found::File(path) => {
                            let line = format!("{}\n", path);
                            self.out_checked("type", &line)
                        }
                        _ => 0,
                    }
                } else {
                    self.print_description("type", name, f)
                };
                if st != 0 {
                    status = st;
                }
            }
        }
        Ok(status)
    }

    pub fn bi_command(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("command", args, "pVv", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let rest = &args[p.idx..];
        let standard = p.has('p');
        if standard && self.mode.restricted {
            self.builtin_msg("command", "-p: restricted");
            return Ok(1);
        }
        let brief = p.has('v');
        if brief || p.has('V') {
            let search = Search {
                all: false,
                functions: true,
                path_only: false,
            };
            let mut any = false;
            for name in rest {
                let mut found = self.describe_command(name, &search);
                if standard
                    && matches!(
                        found.first(),
                        None | Some(Found::File(_)) | Some(Found::Hashed(_))
                    )
                {
                    found = self
                        .standard_search(name)
                        .map(Found::File)
                        .into_iter()
                        .collect();
                }
                let Some(f) = found.first() else {
                    if !brief {
                        self.builtin_msg("command", &format!("{}: not found", name));
                    }
                    continue;
                };
                any = true;
                if brief {
                    let line = match f {
                        Found::Alias(v) => format!("alias {}={}\n", name, alias_value(v)),
                        Found::Keyword | Found::Function(_) | Found::Builtin => {
                            format!("{}\n", name)
                        }
                        Found::Hashed(path) | Found::File(path) => format!("{}\n", path),
                    };
                    self.out_checked("command", &line);
                } else {
                    self.print_description("command", name, f);
                }
            }
            return Ok(if any || rest.is_empty() { 0 } else { 1 });
        }
        let Some(name) = rest.first().cloned() else {
            return Ok(0);
        };
        let argv = rest.to_vec();
        let lookup = if name.contains('/') {
            self.lookup(&name, false)
        } else if is_builtin(&name) && !self.disabled_builtins.contains(&name) {
            Lookup::Builtin
        } else if standard {
            match self.standard_search(&name) {
                Some(p) => Lookup::External(p),
                None => Lookup::NotFound,
            }
        } else {
            self.lookup_external(&name)
        };
        self.run_resolved(lookup, &argv)
    }

    fn standard_search(&mut self, name: &str) -> Option<String> {
        if name.is_empty() {
            return None;
        }
        STANDARD_PATH
            .iter()
            .map(|d| format!("{}/{}", d, name))
            .find(|f| is_executable(f))
    }

    pub fn bi_builtin(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("builtin", args, "", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let rest = &args[p.idx..];
        let Some(name) = rest.first() else {
            return Ok(0);
        };
        if !is_builtin(name) || self.disabled_builtins.contains(name) {
            self.builtin_msg("builtin", &format!("{}: not a shell builtin", name));
            return Ok(1);
        }
        let argv = rest.to_vec();
        self.run_resolved(Lookup::Builtin, &argv)
    }

    pub fn bi_hash(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("hash", args, "lrp:dt", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        if !self.opts.hashall {
            self.builtin_msg("hash", "hashing disabled");
            return Ok(1);
        }
        let names = &args[p.idx..];
        let (list, forget, delete, print) = (p.has('l'), p.has('r'), p.has('d'), p.has('t'));
        let target = p.arg('p').map(|s| s.to_string());
        if names.is_empty() && (delete || print) {
            self.builtin_msg(
                "hash",
                &format!(
                    "-{}: option requires an argument",
                    if delete { 'd' } else { 't' }
                ),
            );
            return Ok(1);
        }
        if forget {
            self.cmd_hash.clear();
        }
        if let Some(path) = target {
            if path.contains('/') && self.mode.restricted {
                self.builtin_msg("hash", &format!("{}: restricted", path));
                return Ok(1);
            }
            if is_directory(&path) {
                self.builtin_msg("hash", &format!("{}: Is a directory", path));
                return Ok(1);
            }
            for n in names {
                self.cmd_hash.insert(
                    n.clone(),
                    HashEntry {
                        path: path.clone(),
                        hits: 0,
                    },
                );
            }
            return Ok(0);
        }
        let mut status = 0;
        if names.is_empty() {
            if forget && !list {
                return Ok(0);
            }
            if self.cmd_hash.is_empty() {
                if !self.opts.posix && !list {
                    self.out_checked("hash", "hash: hash table empty\n");
                }
                return Ok(0);
            }
            let mut entries: Vec<(String, String, u32)> = self
                .cmd_hash
                .iter()
                .map(|(n, e)| (n.clone(), e.path.clone(), e.hits))
                .collect();
            entries.sort_by(|a, b| {
                hash_bucket(&a.0)
                    .cmp(&hash_bucket(&b.0))
                    .then_with(|| a.0.cmp(&b.0))
            });
            let mut text = String::new();
            if !list {
                text.push_str("hits\tcommand\n");
            }
            for (name, path, hits) in entries {
                if list {
                    text.push_str(&format!("builtin hash -p {} {}\n", path, name));
                } else {
                    text.push_str(&format!("{:4}\t{}\n", hits, path));
                }
            }
            return Ok(self.out_checked("hash", &text));
        }
        for n in names {
            if delete {
                if self.cmd_hash.remove(n.as_str()).is_none() {
                    self.builtin_msg("hash", &format!("{}: not found", n));
                    status = 1;
                }
            } else if print {
                let looked_up = self.cmd_hash.get_mut(n.as_str()).map(|e| {
                    e.hits += 1;
                    e.path.clone()
                });
                match looked_up {
                    Some(path) => {
                        let line = if list {
                            format!("builtin hash -p {} {}\n", path, n)
                        } else if names.len() > 1 {
                            format!("{}\t{}\n", n, path)
                        } else {
                            format!("{}\n", path)
                        };
                        self.out_checked("hash", &line);
                    }
                    None => {
                        self.builtin_msg("hash", &format!("{}: not found", n));
                        status = 1;
                    }
                }
            } else {
                if n.contains('/') || self.funcs.contains_key(n.as_str()) || is_builtin(n) {
                    continue;
                }
                self.cmd_hash.remove(n.as_str());
                match self.search_path(n, false).into_iter().next() {
                    Some(path) => {
                        self.cmd_hash.insert(n.clone(), HashEntry { path, hits: 0 });
                    }
                    None => {
                        self.builtin_msg("hash", &format!("{}: not found", n));
                        status = 1;
                    }
                }
            }
        }
        Ok(status)
    }

    pub fn bi_enable(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("enable", args, "adnpsf:", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        if p.has('f') || p.has('d') {
            self.builtin_msg("enable", "dynamic loading not available");
            return Ok(1);
        }
        let (all, off, special) = (p.has('a'), p.has('n'), p.has('s'));
        let names = &args[p.idx..];
        if names.is_empty() || p.has('p') {
            let mut text = String::new();
            for name in BUILTIN_NAMES {
                if special && !is_special_builtin(name) {
                    continue;
                }
                let disabled = self.disabled_builtins.contains(*name);
                if all || disabled == off {
                    text.push_str(if disabled { "enable -n " } else { "enable " });
                    text.push_str(name);
                    text.push('\n');
                }
            }
            return Ok(self.out_checked("enable", &text));
        }
        let mut status = 0;
        for name in names {
            if !is_builtin(name) {
                self.builtin_msg("enable", &format!("{}: not a shell builtin", name));
                status = 1;
            } else if off {
                self.disabled_builtins.insert(name.clone());
            } else {
                self.disabled_builtins.remove(name.as_str());
            }
        }
        Ok(status)
    }

    pub fn bi_alias(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("alias", args, "p", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let prefix = if self.opts.posix && !p.has('p') {
            ""
        } else {
            "alias "
        };
        let operands = &args[p.idx..];
        if p.has('p') || operands.is_empty() {
            let text: String = self
                .aliases
                .iter()
                .map(|(n, v)| format!("{}{}={}\n", prefix, n, alias_value(v)))
                .collect();
            let st = self.out_checked("alias", &text);
            if operands.is_empty() {
                return Ok(st);
            }
        }
        let mut status = 0;
        for a in operands {
            match a.char_indices().find(|&(i, c)| c == '=' && i > 0) {
                Some((i, _)) => {
                    let (name, value) = (&a[..i], &a[i + 1..]);
                    if !valid_alias_name(name) {
                        self.builtin_msg("alias", &format!("`{}': invalid alias name", name));
                        status = 1;
                        continue;
                    }
                    Rc::make_mut(&mut self.aliases).insert(name.to_string(), value.to_string());
                }
                None => match self.aliases.get(a) {
                    Some(v) => {
                        let line = format!("{}{}={}\n", prefix, a, alias_value(v));
                        self.out_checked("alias", &line);
                    }
                    None => {
                        self.builtin_msg("alias", &format!("{}: not found", a));
                        status = 1;
                    }
                },
            }
        }
        Ok(status)
    }

    pub fn bi_unalias(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("unalias", args, "a", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        if p.has('a') {
            Rc::make_mut(&mut self.aliases).clear();
            return Ok(0);
        }
        let names = &args[p.idx..];
        if names.is_empty() {
            self.print_usage("unalias");
            return Ok(2);
        }
        let mut status = 0;
        for n in names {
            if Rc::make_mut(&mut self.aliases).remove(n.as_str()).is_none() {
                self.builtin_msg("unalias", &format!("{}: not found", n));
                status = 1;
            }
        }
        Ok(status)
    }

    pub fn bi_help(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("help", args, "dms", false) {
            Ok(p) => p,
            Err(c) => return Ok(c),
        };
        let patterns = &args[p.idx..];
        if patterns.is_empty() {
            let mut text = format!(
                "MITOS shell, version {}\nThese are the built-in commands and keywords. `help name' says more about one.\n\n",
                crate::shell::startup::VERSION
            );
            for e in HELP {
                text.push_str(&format!(" {:<12} {}\n", e.name, e.summary));
            }
            return Ok(self.out_checked("help", &text));
        }
        let mut status = 0;
        for pat in patterns {
            let exact: Vec<&HelpEntry> = HELP.iter().filter(|e| e.name == pat).collect();
            let found = if !exact.is_empty() {
                exact
            } else {
                let prefix: Vec<&HelpEntry> = HELP
                    .iter()
                    .filter(|e| e.name.starts_with(pat.as_str()))
                    .collect();
                if !prefix.is_empty() {
                    prefix
                } else {
                    HELP.iter()
                        .filter(|e| crate::expansion::glob::matches(pat, e.name, false, false))
                        .collect()
                }
            };
            if found.is_empty() {
                self.builtin_msg(
                    "help",
                    &format!("no help topics match `{}'.  Try `help help'.", pat),
                );
                status = 1;
                continue;
            }
            for e in found {
                let usage_line = if e.usage.is_empty() {
                    usage(e.name)
                } else {
                    e.usage
                };
                let text = if p.has('d') {
                    format!("{} - {}\n", e.name, e.summary)
                } else if p.has('s') {
                    format!("{}: {}\n", e.name, usage_line)
                } else {
                    let mut t = format!("{}: {}\n    {}.\n", e.name, usage_line, e.summary);
                    for line in e.detail.lines() {
                        t.push_str(&format!("    {}\n", line));
                    }
                    t
                };
                self.out_checked("help", &text);
            }
        }
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_names_and_values() {
        assert!(valid_alias_name("ll"));
        assert!(valid_alias_name("g++"));
        assert!(!valid_alias_name("a b"));
        assert!(!valid_alias_name("a/b"));
        assert_eq!(alias_value("it's"), "'it'\\''s'");
        assert_eq!(alias_value("'"), "\\'");
    }

    #[test]
    fn every_builtin_has_help() {
        for name in BUILTIN_NAMES {
            assert!(HELP.iter().any(|e| e.name == *name), "no help for {}", name);
        }
    }
}

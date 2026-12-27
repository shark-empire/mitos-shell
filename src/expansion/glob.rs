//! Pattern matching (globs, extended globs) and pathname expansion.

use crate::bytes;
use std::fs;

#[derive(Debug, Clone)]
enum Item {
    Lit(char),
    Any,
    Star,
    Set(Box<SetSpec>),
    /// `?(..)`, `*(..)`, `+(..)`, `@(..)`, `!(..)`
    Ext(char, Vec<Vec<Item>>),
}

#[derive(Debug, Clone, Default)]
struct SetSpec {
    neg: bool,
    chars: Vec<char>,
    ranges: Vec<(char, char)>,
    classes: Vec<String>,
}

fn class_has(name: &str, c: char) -> bool {
    match name {
        "alpha" => c.is_alphabetic(),
        "digit" => c.is_ascii_digit(),
        "alnum" => c.is_alphanumeric(),
        "upper" => c.is_uppercase(),
        "lower" => c.is_lowercase(),
        "space" => c.is_whitespace(),
        "blank" => c == ' ' || c == '\t',
        "punct" => c.is_ascii_punctuation(),
        "print" => !c.is_control(),
        "graph" => !c.is_control() && !c.is_whitespace(),
        "cntrl" => c.is_control(),
        "xdigit" => c.is_ascii_hexdigit(),
        "word" => c.is_alphanumeric() || c == '_',
        "ascii" => c.is_ascii(),
        _ => false,
    }
}

fn fold(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

fn same(a: char, b: char, nc: bool) -> bool {
    a == b || (nc && fold(a) == fold(b))
}

impl SetSpec {
    fn matches(&self, c: char, nc: bool) -> bool {
        let mut hit = self.chars.iter().any(|&x| same(x, c, nc))
            || self.ranges.iter().any(|&(a, b)| {
                (a <= c && c <= b)
                    || (nc
                        && ((a <= fold(c) && fold(c) <= b)
                            || (c.to_ascii_uppercase() >= a && c.to_ascii_uppercase() <= b)))
            })
            || self.classes.iter().any(|n| {
                class_has(n, c) || (nc && (n == "upper" || n == "lower") && c.is_alphabetic())
            });
        if self.neg {
            hit = !hit;
        }
        hit
    }
}

/// Characters that make a word a pattern.
pub fn has_glob_chars(p: &str, extglob: bool) -> bool {
    let mut it = p.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                it.next();
            }
            '*' | '?' => {
                if extglob && it.peek() == Some(&'(') {
                    return true;
                }
                return true;
            }
            '[' => {
                // a bracket expression needs a closing bracket
                let rest: String = it.clone().collect();
                if rest.contains(']') {
                    return true;
                }
            }
            '+' | '@' | '!' if extglob && it.peek() == Some(&'(') => return true,
            _ => {}
        }
    }
    false
}

/// Removes the backslashes of a pattern: the literal text it stands for.
pub fn unescape(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    let mut it = p.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some(n) => out.push(n),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Escapes text so that it matches itself literally.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '*'
                | '?'
                | '['
                | ']'
                | '('
                | ')'
                | '|'
                | '!'
                | '@'
                | '+'
                | '{'
                | '}'
                | '^'
                | '-'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[derive(Debug, Clone)]
pub struct Pattern {
    items: Vec<Item>,
    nocase: bool,
    literal: Option<String>,
}

fn parse_bracket(chars: &[char], mut i: usize) -> Option<(SetSpec, usize)> {
    // chars[i] is the first character after '['
    let mut spec = SetSpec::default();
    if i < chars.len() && (chars[i] == '!' || chars[i] == '^') {
        spec.neg = true;
        i += 1;
    }
    let mut first = true;
    loop {
        if i >= chars.len() {
            return None;
        }
        let c = chars[i];
        if c == ']' && !first {
            return Some((spec, i + 1));
        }
        first = false;
        if c == '[' && i + 1 < chars.len() && matches!(chars[i + 1], ':' | '=' | '.') {
            let kind = chars[i + 1];
            let mut j = i + 2;
            let mut name = String::new();
            let mut closed = false;
            while j + 1 < chars.len() {
                if chars[j] == kind && chars[j + 1] == ']' {
                    closed = true;
                    break;
                }
                name.push(chars[j]);
                j += 1;
            }
            if closed {
                if kind == ':' {
                    spec.classes.push(name);
                } else {
                    for ch in name.chars() {
                        spec.chars.push(ch);
                    }
                }
                i = j + 2;
                continue;
            }
        }
        let mut lo = c;
        if c == '\\' && i + 1 < chars.len() {
            i += 1;
            lo = chars[i];
        }
        i += 1;
        if i + 1 < chars.len() && chars[i] == '-' && chars[i + 1] != ']' {
            let mut hi = chars[i + 1];
            let mut adv = 2;
            if hi == '\\' && i + 2 < chars.len() {
                hi = chars[i + 2];
                adv = 3;
            }
            i += adv;
            spec.ranges.push((lo, hi));
        } else {
            spec.chars.push(lo);
        }
    }
}

fn parse_items(chars: &[char], extglob: bool) -> Vec<Item> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                if i + 1 < chars.len() {
                    items.push(Item::Lit(chars[i + 1]));
                    i += 2;
                } else {
                    items.push(Item::Lit('\\'));
                    i += 1;
                }
            }
            '*' | '?' | '+' | '@' | '!'
                if extglob && i + 1 < chars.len() && chars[i + 1] == '(' =>
            {
                // find the matching parenthesis
                let mut depth = 0;
                let mut j = i + 1;
                let mut alts: Vec<Vec<char>> = vec![Vec::new()];
                let mut closed = false;
                while j < chars.len() {
                    let d = chars[j];
                    if d == '\\' && j + 1 < chars.len() {
                        alts.last_mut().unwrap().push(d);
                        alts.last_mut().unwrap().push(chars[j + 1]);
                        j += 2;
                        continue;
                    }
                    if d == '[' {
                        // copy a bracket expression whole
                        if let Some((_, end)) = parse_bracket(chars, j + 1) {
                            alts.last_mut().unwrap().extend_from_slice(&chars[j..end]);
                            j = end;
                            continue;
                        }
                    }
                    if d == '(' {
                        depth += 1;
                        if depth > 1 {
                            alts.last_mut().unwrap().push(d);
                        }
                    } else if d == ')' {
                        depth -= 1;
                        if depth == 0 {
                            closed = true;
                            break;
                        }
                        alts.last_mut().unwrap().push(d);
                    } else if d == '|' && depth == 1 {
                        alts.push(Vec::new());
                    } else {
                        alts.last_mut().unwrap().push(d);
                    }
                    j += 1;
                }
                if closed {
                    let parsed: Vec<Vec<Item>> =
                        alts.iter().map(|a| parse_items(a, extglob)).collect();
                    items.push(Item::Ext(c, parsed));
                    i = j + 1;
                } else {
                    items.push(if c == '*' {
                        Item::Star
                    } else if c == '?' {
                        Item::Any
                    } else {
                        Item::Lit(c)
                    });
                    i += 1;
                }
            }
            '*' => {
                if !matches!(items.last(), Some(Item::Star)) {
                    items.push(Item::Star);
                }
                i += 1;
            }
            '?' => {
                items.push(Item::Any);
                i += 1;
            }
            '[' => match parse_bracket(chars, i + 1) {
                Some((spec, end)) => {
                    items.push(Item::Set(Box::new(spec)));
                    i = end;
                }
                None => {
                    items.push(Item::Lit('['));
                    i += 1;
                }
            },
            _ => {
                items.push(Item::Lit(c));
                i += 1;
            }
        }
    }
    items
}

fn m(items: &[Item], t: &[char], nc: bool) -> bool {
    let mut items = items;
    let mut t = t;
    loop {
        match items.first() {
            None => return t.is_empty(),
            Some(Item::Lit(c)) => {
                if t.is_empty() || !same(*c, t[0], nc) {
                    return false;
                }
                items = &items[1..];
                t = &t[1..];
            }
            Some(Item::Any) => {
                if t.is_empty() {
                    return false;
                }
                items = &items[1..];
                t = &t[1..];
            }
            Some(Item::Set(s)) => {
                if t.is_empty() || !s.matches(t[0], nc) {
                    return false;
                }
                items = &items[1..];
                t = &t[1..];
            }
            Some(Item::Star) => {
                let rest = &items[1..];
                if rest.is_empty() {
                    return true;
                }
                if let Item::Lit(c) = rest[0] {
                    for k in 0..=t.len() {
                        if k < t.len() && same(c, t[k], nc) && m(rest, &t[k..], nc) {
                            return true;
                        }
                    }
                    return false;
                }
                for k in 0..=t.len() {
                    if m(rest, &t[k..], nc) {
                        return true;
                    }
                }
                return false;
            }
            Some(Item::Ext(kind, alts)) => {
                let rest = &items[1..];
                return ext(*kind, alts, rest, t, nc);
            }
        }
    }
}

fn any_alt(alts: &[Vec<Item>], t: &[char], nc: bool) -> bool {
    alts.iter().any(|a| m(a, t, nc))
}

fn ext_rep(alts: &[Vec<Item>], rest: &[Item], t: &[char], need_one: bool, nc: bool) -> bool {
    if !need_one && m(rest, t, nc) {
        return true;
    }
    for k in 1..=t.len() {
        if any_alt(alts, &t[..k], nc) && ext_rep(alts, rest, &t[k..], false, nc) {
            return true;
        }
    }
    false
}

fn ext(kind: char, alts: &[Vec<Item>], rest: &[Item], t: &[char], nc: bool) -> bool {
    match kind {
        '@' => (0..=t.len()).any(|k| any_alt(alts, &t[..k], nc) && m(rest, &t[k..], nc)),
        '?' => {
            m(rest, t, nc)
                || (0..=t.len()).any(|k| any_alt(alts, &t[..k], nc) && m(rest, &t[k..], nc))
        }
        '*' => ext_rep(alts, rest, t, false, nc),
        '+' => ext_rep(alts, rest, t, true, nc),
        '!' => (0..=t.len()).any(|k| !any_alt(alts, &t[..k], nc) && m(rest, &t[k..], nc)),
        _ => false,
    }
}

impl Pattern {
    pub fn new(pat: &str, extglob: bool, nocase: bool) -> Pattern {
        let chars: Vec<char> = pat.chars().collect();
        let plain = !pat
            .chars()
            .any(|c| matches!(c, '\\' | '*' | '?' | '[' | '+' | '@' | '!'))
            || (!has_glob_chars(pat, extglob) && !pat.contains('\\'));
        let literal = if plain && !nocase {
            Some(pat.to_string())
        } else {
            None
        };
        Pattern {
            items: if literal.is_some() {
                Vec::new()
            } else {
                parse_items(&chars, extglob)
            },
            nocase,
            literal,
        }
    }

    pub fn is_match(&self, text: &str) -> bool {
        if let Some(l) = &self.literal {
            return l == text;
        }
        let t: Vec<char> = text.chars().collect();
        m(&self.items, &t, self.nocase)
    }

    pub fn is_match_chars(&self, t: &[char]) -> bool {
        if let Some(l) = &self.literal {
            return l.chars().eq(t.iter().copied());
        }
        m(&self.items, t, self.nocase)
    }

    /// Length in characters of the prefix of `t` removed by `#` (shortest) or `##` (longest).
    pub fn prefix_len(&self, t: &[char], longest: bool) -> Option<usize> {
        if longest {
            (0..=t.len()).rev().find(|&k| self.is_match_chars(&t[..k]))
        } else {
            (0..=t.len()).find(|&k| self.is_match_chars(&t[..k]))
        }
    }

    /// Start (in characters) of the suffix of `t` removed by `%` (shortest) or `%%` (longest).
    pub fn suffix_start(&self, t: &[char], longest: bool) -> Option<usize> {
        if longest {
            (0..=t.len()).find(|&k| self.is_match_chars(&t[k..]))
        } else {
            (0..=t.len()).rev().find(|&k| self.is_match_chars(&t[k..]))
        }
    }

    /// The leftmost, longest match starting at or after `from`: `(start, end)` in characters.
    pub fn find(&self, t: &[char], from: usize) -> Option<(usize, usize)> {
        for s in from..=t.len() {
            if let Some(e) = (s..=t.len()).rev().find(|&e| self.is_match_chars(&t[s..e])) {
                return Some((s, e));
            }
        }
        None
    }
}

/// One-shot match of `text` against `pattern`.
pub fn matches(pattern: &str, text: &str, extglob: bool, nocase: bool) -> bool {
    Pattern::new(pattern, extglob, nocase).is_match(text)
}

// -------------------------------------------------------------------------------------------------
// pathname expansion
// -------------------------------------------------------------------------------------------------

#[derive(Clone, Default)]
pub struct GlobOpts {
    pub extglob: bool,
    pub nocase: bool,
    pub dotglob: bool,
    pub globstar: bool,
    pub skipdots: bool,
    /// Patterns from GLOBIGNORE: matching names are dropped.
    pub ignore: Vec<String>,
}

fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else if base.ends_with('/') {
        format!("{}{}", base, name)
    } else {
        format!("{}/{}", base, name)
    }
}

fn dir_entries(dir: &str) -> Vec<String> {
    let path = if dir.is_empty() {
        bytes::path(".")
    } else {
        bytes::path(dir)
    };
    let Ok(rd) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut v: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| bytes::os_to_string(&e.file_name()))
        .collect();
    v.sort();
    v
}

fn is_dir(path: &str) -> bool {
    fs::metadata(bytes::path(if path.is_empty() { "." } else { path }))
        .map(|m| m.is_dir())
        .unwrap_or(false)
}

fn exists(path: &str) -> bool {
    fs::symlink_metadata(bytes::path(path)).is_ok()
}

fn split_components(p: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut it = p.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                cur.push('\\');
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            }
            '/' => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    parts
}

fn all_subdirs(base: &str, o: &GlobOpts, out: &mut Vec<String>) {
    for name in dir_entries(base) {
        if name.starts_with('.') && !o.dotglob {
            continue;
        }
        let p = join(base, &name);
        let is_link = fs::symlink_metadata(bytes::path(&p))
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if !is_link && is_dir(&p) {
            out.push(p.clone());
            all_subdirs(&p, o, out);
        }
    }
}

/// Expands a pattern against the file system. Results are sorted per directory, as in other shells.
pub fn expand(pattern: &str, o: &GlobOpts) -> Vec<String> {
    let comps = split_components(pattern);
    let trailing_slash = comps.len() > 1 && comps.last().is_some_and(|c| c.is_empty());
    let mut results: Vec<String> = Vec::new();
    let mut start = 0;
    if comps.first().is_some_and(|c| c.is_empty()) && comps.len() > 1 {
        results.push("/".to_string());
        start = 1;
    } else {
        results.push(String::new());
    }
    let last = if trailing_slash {
        comps.len() - 2
    } else {
        comps.len() - 1
    };
    for k in start..=last.max(start) {
        if k > last {
            break;
        }
        let comp = &comps[k];
        let is_last = k == last;
        if comp.is_empty() {
            continue;
        }
        let mut next: Vec<String> = Vec::new();
        if o.globstar && comp == "**" {
            for base in &results {
                if is_last {
                    // every file and directory below
                    let mut dirs = Vec::new();
                    all_subdirs(base, o, &mut dirs);
                    let mut bases = vec![base.clone()];
                    bases.extend(dirs);
                    for b in bases {
                        for name in dir_entries(&b) {
                            if name.starts_with('.') && !o.dotglob {
                                continue;
                            }
                            next.push(join(&b, &name));
                        }
                    }
                } else {
                    next.push(base.clone());
                    all_subdirs(base, o, &mut next);
                }
            }
            results = next;
            continue;
        }
        if !has_glob_chars(comp, o.extglob) {
            let lit = unescape(comp);
            for base in &results {
                let p = join(base, &lit);
                if is_last {
                    if exists(&p) {
                        next.push(p);
                    }
                } else {
                    next.push(p);
                }
            }
            results = next;
            continue;
        }
        let pat = Pattern::new(comp, o.extglob, o.nocase);
        let dot_ok = o.dotglob || comp.starts_with('.') || comp.starts_with("\\.");
        for base in &results {
            for name in dir_entries(base) {
                if name.starts_with('.') {
                    if !dot_ok {
                        continue;
                    }
                    if o.skipdots && (name == "." || name == "..") {
                        continue;
                    }
                }
                if !pat.is_match(&name) {
                    continue;
                }
                let p = join(base, &name);
                if !is_last && !is_dir(&p) {
                    continue;
                }
                next.push(p);
            }
        }
        results = next;
        if results.is_empty() {
            return results;
        }
    }
    if trailing_slash {
        results = results
            .into_iter()
            .filter(|p| is_dir(p))
            .map(|p| {
                if p.ends_with('/') {
                    p
                } else {
                    format!("{}/", p)
                }
            })
            .collect();
    }
    if !o.ignore.is_empty() {
        let pats: Vec<Pattern> = o
            .ignore
            .iter()
            .map(|p| Pattern::new(p, o.extglob, o.nocase))
            .collect();
        results.retain(|r| {
            let base = r.rsplit('/').next().unwrap_or(r);
            !pats.iter().any(|p| p.is_match(r) || p.is_match(base)) && base != "." && base != ".."
        });
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mt(p: &str, t: &str) -> bool {
        matches(p, t, true, false)
    }

    #[test]
    fn basic() {
        assert!(mt("a*c", "abbbc"));
        assert!(mt("a?c", "abc"));
        assert!(!mt("a?c", "ac"));
        assert!(mt("*", ""));
        assert!(mt("[a-c]x", "bx"));
        assert!(!mt("[!a-c]x", "bx"));
        assert!(mt("[[:digit:]]*", "9z"));
        assert!(mt("a\\*b", "a*b"));
        assert!(!mt("a\\*b", "aXb"));
        assert!(mt("[]]", "]"));
    }

    #[test]
    fn extglob() {
        assert!(mt("@(a|b)c", "bc"));
        assert!(mt("*(ab)", "ababab"));
        assert!(mt("+(ab)", "ab"));
        assert!(!mt("+(ab)", ""));
        assert!(mt("?(x)y", "y"));
        assert!(mt("!(a*)", "bcd"));
        assert!(!mt("!(a*)", "abc"));
        assert!(mt("file.!(txt)", "file.rs"));
    }

    #[test]
    fn trimming() {
        let p = Pattern::new("*/", false, false);
        let t: Vec<char> = "a/b/c".chars().collect();
        assert_eq!(p.prefix_len(&t, false), Some(2));
        assert_eq!(p.prefix_len(&t, true), Some(4));
        let p = Pattern::new(".*", false, false);
        let t: Vec<char> = "a.b.c".chars().collect();
        assert_eq!(p.suffix_start(&t, false), Some(3));
        assert_eq!(p.suffix_start(&t, true), Some(1));
    }
}

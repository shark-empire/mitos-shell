//! Brace expansion: `{a,b}` and `{1..5}`.

use crate::parser::ast::{Seg, Word};

#[derive(Clone)]
enum Tok {
    Ch(char),
    Atom(Seg),
}

fn flatten(w: &Word) -> Vec<Tok> {
    let mut out = Vec::new();
    for s in &w.segs {
        match s {
            Seg::Lit(t) => out.extend(t.chars().map(Tok::Ch)),
            other => out.push(Tok::Atom(other.clone())),
        }
    }
    out
}

fn rebuild(toks: Vec<Tok>) -> Word {
    let mut segs: Vec<Seg> = Vec::new();
    let mut lit = String::new();
    for t in toks {
        match t {
            Tok::Ch(c) => lit.push(c),
            Tok::Atom(a) => {
                if !lit.is_empty() {
                    segs.push(Seg::Lit(std::mem::take(&mut lit)));
                }
                segs.push(a);
            }
        }
    }
    if !lit.is_empty() {
        segs.push(Seg::Lit(lit));
    }
    Word { segs }
}

/// Whether the word could contain a brace expression at all.
pub fn may_expand(w: &Word) -> bool {
    w.segs
        .iter()
        .any(|s| matches!(s, Seg::Lit(t) if t.contains('{') && t.contains('}')))
}

fn find_close(toks: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, t) in toks.iter().enumerate().skip(open) {
        if let Tok::Ch(c) = t {
            if *c == '{' {
                depth += 1;
            } else if *c == '}' {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

fn split_commas(inner: &[Tok]) -> Vec<Vec<Tok>> {
    let mut parts = vec![Vec::new()];
    let mut depth = 0;
    for t in inner {
        match t {
            Tok::Ch('{') => {
                depth += 1;
                parts.last_mut().unwrap().push(t.clone());
            }
            Tok::Ch('}') => {
                depth -= 1;
                parts.last_mut().unwrap().push(t.clone());
            }
            Tok::Ch(',') if depth == 0 => parts.push(Vec::new()),
            _ => parts.last_mut().unwrap().push(t.clone()),
        }
    }
    parts
}

fn sequence(inner: &[Tok]) -> Option<Vec<Vec<Tok>>> {
    let mut s = String::new();
    for t in inner {
        match t {
            Tok::Ch(c) => s.push(*c),
            Tok::Atom(_) => return None,
        }
    }
    let parts: Vec<&str> = s.split("..").collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let step: i64 = if parts.len() == 3 {
        parts[2].parse().ok()?
    } else {
        1
    };
    let step = if step == 0 { 1 } else { step.abs() };
    let is_int = |x: &str| {
        let y = x
            .strip_prefix('-')
            .or_else(|| x.strip_prefix('+'))
            .unwrap_or(x);
        !y.is_empty() && y.chars().all(|c| c.is_ascii_digit())
    };
    let mk = |t: String| -> Vec<Tok> { t.chars().map(Tok::Ch).collect() };
    if is_int(parts[0]) && is_int(parts[1]) {
        let a: i64 = parts[0].parse().ok()?;
        let b: i64 = parts[1].parse().ok()?;
        let width = |x: &str| {
            let y = x.trim_start_matches(['-', '+']);
            if y.len() > 1 && y.starts_with('0') {
                y.len()
            } else {
                0
            }
        };
        let w = width(parts[0]).max(width(parts[1]));
        let mut out = Vec::new();
        let mut v = a;
        let n = (a - b).abs() / step + 1;
        if n > 1_000_000 {
            return None;
        }
        loop {
            let text = if w > 0 {
                if v < 0 {
                    format!("-{:0w$}", -v, w = w)
                } else {
                    format!("{:0w$}", v, w = w)
                }
            } else {
                v.to_string()
            };
            out.push(mk(text));
            if a <= b {
                v += step;
                if v > b {
                    break;
                }
            } else {
                v -= step;
                if v < b {
                    break;
                }
            }
        }
        return Some(out);
    }
    let single = |x: &str| {
        let mut c = x.chars();
        match (c.next(), c.next()) {
            (Some(ch), None) if ch.is_ascii_alphabetic() => Some(ch),
            _ => None,
        }
    };
    if let (Some(a), Some(b)) = (single(parts[0]), single(parts[1])) {
        let (a, b) = (a as i64, b as i64);
        let mut out = Vec::new();
        let mut v = a;
        loop {
            out.push(mk((v as u8 as char).to_string()));
            if a <= b {
                v += step;
                if v > b {
                    break;
                }
            } else {
                v -= step;
                if v < b {
                    break;
                }
            }
        }
        return Some(out);
    }
    None
}

fn expand_toks(toks: Vec<Tok>, out: &mut Vec<Vec<Tok>>, depth: u32) {
    if depth > 64 {
        out.push(toks);
        return;
    }
    let mut i = 0;
    while i < toks.len() {
        if matches!(toks[i], Tok::Ch('{')) {
            if let Some(j) = find_close(&toks, i) {
                let inner = &toks[i + 1..j];
                let alts: Option<Vec<Vec<Tok>>> = {
                    let parts = split_commas(inner);
                    if parts.len() > 1 {
                        Some(parts)
                    } else {
                        sequence(inner)
                    }
                };
                if let Some(alts) = alts {
                    let pre = &toks[..i];
                    let post = &toks[j + 1..];
                    for a in alts {
                        let mut combined: Vec<Tok> =
                            Vec::with_capacity(pre.len() + a.len() + post.len());
                        combined.extend_from_slice(pre);
                        combined.extend(a);
                        combined.extend_from_slice(post);
                        expand_toks(combined, out, depth + 1);
                    }
                    return;
                }
            }
        }
        i += 1;
    }
    out.push(toks);
}

/// The words a word with braces stands for (the word itself when it has none).
pub fn expand(w: &Word) -> Vec<Word> {
    if !may_expand(w) {
        return vec![w.clone()];
    }
    let mut out = Vec::new();
    expand_toks(flatten(w), &mut out, 0);
    out.into_iter().map(rebuild).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &str) -> Vec<String> {
        let w = Word {
            segs: vec![Seg::Lit(s.to_string())],
        };
        expand(&w)
            .into_iter()
            .map(|w| {
                w.segs
                    .iter()
                    .map(|s| {
                        if let Seg::Lit(t) = s {
                            t.clone()
                        } else {
                            String::new()
                        }
                    })
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn lists() {
        assert_eq!(run("a{b,c}d"), ["abd", "acd"]);
        assert_eq!(run("{a,b}{1,2}"), ["a1", "a2", "b1", "b2"]);
        assert_eq!(run("x{,y}"), ["x", "xy"]);
        assert_eq!(run("{a}"), ["{a}"]);
        assert_eq!(run("{a,{b,c}}"), ["a", "b", "c"]);
    }

    #[test]
    fn sequences() {
        assert_eq!(run("{1..4}"), ["1", "2", "3", "4"]);
        assert_eq!(run("{4..1}"), ["4", "3", "2", "1"]);
        assert_eq!(run("{01..03}"), ["01", "02", "03"]);
        assert_eq!(run("{a..d}"), ["a", "b", "c", "d"]);
        assert_eq!(run("{1..10..3}"), ["1", "4", "7", "10"]);
    }
}

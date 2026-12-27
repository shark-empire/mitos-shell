//! Parameter expansion: `$x`, `${x:-y}`, `${x#p}`, `${a[@]}`, ...

use super::*;
use crate::parser::ast::{Anchor, POp, Param, Subscript};
use crate::shell::vars::{
    Key, Value, ARRAY, ASSOC, CAPITAL, EXPORT, INTEGER, LOWER, NAMEREF, READONLY, TRACE, UPPER,
};

pub(super) enum PVal {
    Unset,
    Str(String),
    List { items: Vec<String>, star: bool },
}

fn is_special(name: &str) -> bool {
    matches!(name, "@" | "*" | "#" | "?" | "-" | "$" | "!" | "0" | "_")
}

impl Shell {
    pub(super) fn expand_param(&mut self, p: &Param, quoted: bool, fb: &mut Fb) -> R<()> {
        if let POp::Bad(text) = &p.op {
            self.msg(&format!("{}: bad substitution", text));
            self.status = 1;
            return Err(Ctl::Abort);
        }
        if let POp::Prefix { star } = &p.op {
            let mut names: Vec<String> = self
                .vars
                .visible()
                .iter()
                .filter(|(k, v)| k.starts_with(p.name.as_str()) && v.is_set())
                .map(|(k, _)| k.to_string())
                .collect();
            names.sort();
            self.emit(
                PVal::List {
                    items: names,
                    star: *star,
                },
                quoted,
                fb,
            );
            return Ok(());
        }
        if p.length {
            let n = self.param_length(p)?;
            fb.push(&n.to_string(), if quoted { K::Quoted } else { K::Exp });
            return Ok(());
        }
        let val = self.param_value(p)?;
        let is_unset = matches!(val, PVal::Unset);
        match &p.op {
            POp::None => {
                if is_unset && self.opts.nounset && !matches!(p.name.as_str(), "@" | "*") {
                    return self.unbound(p);
                }
                self.emit(val, quoted, fb);
            }
            POp::Default { colon, word }
            | POp::Assign { colon, word }
            | POp::Alt { colon, word }
            | POp::Error { colon, word } => {
                let null = match &val {
                    PVal::Unset => true,
                    PVal::Str(s) => *colon && s.is_empty(),
                    PVal::List { items, .. } => {
                        items.is_empty()
                            || (*colon && items.iter().all(|s| s.is_empty()) && items.len() == 1)
                    }
                };
                match &p.op {
                    POp::Default { .. } => {
                        if null {
                            for s in &word.segs {
                                self.expand_seg(s, quoted, fb)?;
                            }
                        } else {
                            self.emit(val, quoted, fb);
                        }
                    }
                    POp::Alt { .. } => {
                        if !null {
                            for s in &word.segs {
                                self.expand_seg(s, quoted, fb)?;
                            }
                        } else if quoted && false {
                            fb.push("", K::Quoted);
                        }
                    }
                    POp::Assign { .. } => {
                        if null {
                            let v = self.expand_str(word)?;
                            if !self.assign_param(p, &v)? {
                                self.status = 1;
                                return Err(Ctl::Abort);
                            }
                            fb.push(&v, if quoted { K::Quoted } else { K::Exp });
                        } else {
                            self.emit(val, quoted, fb);
                        }
                    }
                    _ => {
                        if null {
                            let msg = if word.is_empty() {
                                None
                            } else {
                                Some(self.expand_str(word)?)
                            };
                            let text = match msg {
                                Some(m) if !m.is_empty() => m,
                                _ => {
                                    if is_unset {
                                        "parameter not set".to_string()
                                    } else {
                                        "parameter null or not set".to_string()
                                    }
                                }
                            };
                            let shown = self.param_display_name(p);
                            self.msg(&format!("{}: {}", shown, text));
                            self.status = 1;
                            return Err(if self.mode.interactive {
                                Ctl::Abort
                            } else {
                                Ctl::Exit(1)
                            });
                        }
                        self.emit(val, quoted, fb);
                    }
                }
            }
            POp::Trim { suffix, long, pat } => {
                if is_unset && self.opts.nounset {
                    return self.unbound(p);
                }
                let pstr = self.expand_pattern(pat, quoted)?;
                let pattern = glob::Pattern::new(
                    &pstr,
                    self.shopts.extglob,
                    self.shopts.nocasematch && false,
                );
                let (suffix, long) = (*suffix, *long);
                let f = |s: &str| -> String {
                    let t: Vec<char> = s.chars().collect();
                    if suffix {
                        match pattern.suffix_start(&t, long) {
                            Some(k) => t[..k].iter().collect(),
                            None => s.to_string(),
                        }
                    } else {
                        match pattern.prefix_len(&t, long) {
                            Some(k) => t[k..].iter().collect(),
                            None => s.to_string(),
                        }
                    }
                };
                self.emit(map_val(val, f), quoted, fb);
            }
            POp::Replace {
                all,
                anchor,
                pat,
                rep,
            } => {
                if is_unset && self.opts.nounset {
                    return self.unbound(p);
                }
                let pstr = self.expand_pattern(pat, quoted)?;
                let rep_pieces = match rep {
                    Some(w) => self.expand_pieces(w, quoted)?,
                    None => Vec::new(),
                };
                let pattern = glob::Pattern::new(&pstr, self.shopts.extglob, false);
                let amp = self.shopts.patsub_replacement;
                let (all, anchor) = (*all, anchor.clone());
                let f =
                    |s: &str| -> String { replace_in(s, &pattern, &rep_pieces, all, &anchor, amp) };
                self.emit(map_val(val, f), quoted, fb);
            }
            POp::Case { upper, all, pat } => {
                if is_unset && self.opts.nounset {
                    return self.unbound(p);
                }
                let pstr = match pat {
                    Some(w) => Some(glob::Pattern::new(
                        &self.expand_pattern(w, quoted)?,
                        self.shopts.extglob,
                        false,
                    )),
                    None => None,
                };
                let (upper, all) = (*upper, *all);
                let f = |s: &str| -> String { case_convert(s, upper, all, pstr.as_ref(), false) };
                self.emit(map_val(val, f), quoted, fb);
            }
            POp::Toggle { all } => {
                let all = *all;
                let f = |s: &str| -> String { case_convert(s, false, all, None, true) };
                self.emit(map_val(val, f), quoted, fb);
            }
            POp::Substr { off, len } => {
                if is_unset && self.opts.nounset {
                    return self.unbound(p);
                }
                let offs = self.expand_str(off)?;
                let o = self.eval_arith(&offs)?;
                let l = match len {
                    Some(w) => {
                        let ls = self.expand_str(w)?;
                        Some(self.eval_arith(&ls)?)
                    }
                    None => None,
                };
                let v = self.substring(p, val, o, l)?;
                self.emit(v, quoted, fb);
            }
            POp::Transform(c) => {
                let v = self.transform(p, val, *c)?;
                self.emit(v, quoted, fb);
            }
            POp::Prefix { .. } | POp::Bad(_) => {}
        }
        Ok(())
    }

    fn unbound(&mut self, p: &Param) -> R<()> {
        let name = self.param_display_name(p);
        self.msg(&format!("{}: unbound variable", name));
        self.status = 1;
        Err(if self.mode.interactive {
            Ctl::Abort
        } else {
            Ctl::Exit(1)
        })
    }

    fn param_display_name(&mut self, p: &Param) -> String {
        match &p.sub {
            Some(Subscript::All) => format!("{}[@]", p.name),
            Some(Subscript::Star) => format!("{}[*]", p.name),
            Some(Subscript::Index(_)) => p.name.clone(),
            None => p.name.clone(),
        }
    }

    /// Words of an operand with their quoting, flattened.
    pub(super) fn expand_pieces(&mut self, w: &Word, quoted: bool) -> R<Vec<(String, K)>> {
        let mut fb = Fb::new(true);
        for s in &w.segs {
            self.expand_seg(s, quoted, &mut fb)?;
        }
        let mut out = Vec::new();
        for f in fb.finish() {
            out.extend(f.pieces);
        }
        Ok(out)
    }

    fn assign_param(&mut self, p: &Param, v: &str) -> R<bool> {
        if !crate::parser::is_name(&p.name) {
            self.msg(&format!("${}: cannot assign in this way", p.name));
            return Ok(false);
        }
        let key = match &p.sub {
            Some(Subscript::Index(w)) => {
                let raw = self.expand_str(w)?;
                Some(self.subscript_key(&p.name, &raw)?)
            }
            _ => None,
        };
        self.assign_var(&p.name, key, v.to_string(), false)
    }

    fn param_length(&mut self, p: &Param) -> R<usize> {
        let val = self.param_value(&Param {
            length: false,
            op: POp::None,
            name: p.name.clone(),
            sub: p.sub.clone(),
            indirect: p.indirect,
        })?;
        match (&p.name[..], &p.sub) {
            ("@" | "*", _) => return Ok(self.args.len()),
            (_, Some(Subscript::All | Subscript::Star)) => {
                return Ok(match val {
                    PVal::Unset => {
                        if self.opts.nounset {
                            self.unbound(p)?;
                        }
                        0
                    }
                    PVal::List { items, .. } => items.len(),
                    PVal::Str(_) => 1,
                })
            }
            _ => {}
        }
        match val {
            PVal::Unset => {
                if self.opts.nounset {
                    self.unbound(p)?;
                }
                Ok(0)
            }
            PVal::Str(s) => Ok(s.chars().count()),
            PVal::List { items, .. } => Ok(items.first().map(|s| s.chars().count()).unwrap_or(0)),
        }
    }

    pub(super) fn param_value(&mut self, p: &Param) -> R<PVal> {
        let name = p.name.as_str();
        if p.indirect {
            if let Some(sub @ (Subscript::All | Subscript::Star)) = &p.sub {
                let keys = self.array_keys(name);
                return Ok(PVal::List {
                    items: keys,
                    star: matches!(sub, Subscript::Star),
                });
            }
            // nameref: `${!ref}` is the name it refers to
            if p.sub.is_none() && self.vars.get(name).is_some_and(|v| v.attrs & NAMEREF != 0) {
                return Ok(match self.vars.get(name).and_then(|v| v.scalar()) {
                    Some(s) => PVal::Str(s.to_string()),
                    None => PVal::Unset,
                });
            }
            let ptr = self.param_value_direct(name, &p.sub)?;
            let target = match ptr {
                PVal::Str(s) => s,
                PVal::List { items, .. } => items.join(" "),
                PVal::Unset => {
                    if self.opts.nounset {
                        self.unbound(p)?;
                    }
                    return Ok(PVal::Unset);
                }
            };
            if target.is_empty() {
                self.msg(&format!("{}: invalid indirect expansion", p.name));
                self.status = 1;
                return Err(Ctl::Abort);
            }
            return self.param_value_by_text(&target);
        }
        self.param_value_direct(name, &p.sub)
    }

    fn array_keys(&mut self, name: &str) -> Vec<String> {
        match self.value_of(name) {
            Some(v) => match &*v {
                Value::Arr(m) => m.keys().map(|k| k.to_string()).collect(),
                Value::Assoc(m) => crate::shell::vars::assoc_order(m)
                    .into_iter()
                    .map(|(k, _)| k.clone())
                    .collect(),
                Value::Str(_) => vec!["0".to_string()],
                Value::Unset => Vec::new(),
            },
            None => Vec::new(),
        }
    }

    fn param_value_by_text(&mut self, target: &str) -> R<PVal> {
        if let (Some(i), true) = (target.find('['), target.ends_with(']')) {
            let name = &target[..i];
            let sub = &target[i + 1..target.len() - 1];
            return match sub {
                "@" => self.param_value_direct(name, &Some(Subscript::All)),
                "*" => self.param_value_direct(name, &Some(Subscript::Star)),
                _ => {
                    let key = self.subscript_key(name, sub)?;
                    Ok(match self.read_elem(name, &key) {
                        Some(s) => PVal::Str(s),
                        None => PVal::Unset,
                    })
                }
            };
        }
        self.param_value_direct(target, &None)
    }

    fn param_value_direct(&mut self, name: &str, sub: &Option<Subscript>) -> R<PVal> {
        match name {
            "@" => {
                return Ok(PVal::List {
                    items: self.args.clone(),
                    star: false,
                })
            }
            "*" => {
                return Ok(PVal::List {
                    items: self.args.clone(),
                    star: true,
                })
            }
            "#" => return Ok(PVal::Str(self.args.len().to_string())),
            "?" => return Ok(PVal::Str(self.status.to_string())),
            "-" => return Ok(PVal::Str(self.flags_string())),
            "$" => return Ok(PVal::Str(self.shell_pid.to_string())),
            "!" => {
                return Ok(if self.last_bg > 0 {
                    PVal::Str(self.last_bg.to_string())
                } else {
                    PVal::Unset
                })
            }
            "0" => return Ok(PVal::Str(self.arg0.clone())),
            "_" => return Ok(PVal::Str(self.last_arg.clone())),
            _ => {}
        }
        if let Some(c) = name.chars().next() {
            if c.is_ascii_digit() {
                return Ok(match name.parse::<usize>() {
                    Ok(n) if n >= 1 && n <= self.args.len() => PVal::Str(self.args[n - 1].clone()),
                    _ => PVal::Unset,
                });
            }
        }
        match sub {
            None => Ok(match self.var_str(name) {
                Some(s) => PVal::Str(s),
                None => PVal::Unset,
            }),
            Some(Subscript::All) | Some(Subscript::Star) => {
                let star = matches!(sub, Some(Subscript::Star));
                Ok(match self.value_of(name) {
                    None => PVal::Unset,
                    Some(v) => match &*v {
                        Value::Str(s) => PVal::List {
                            items: vec![s.clone()],
                            star,
                        },
                        Value::Arr(m) => PVal::List {
                            items: m.values().cloned().collect(),
                            star,
                        },
                        Value::Assoc(m) => PVal::List {
                            items: crate::shell::vars::assoc_order(m)
                                .into_iter()
                                .map(|(_, v)| v.clone())
                                .collect(),
                            star,
                        },
                        Value::Unset => PVal::Unset,
                    },
                })
            }
            Some(Subscript::Index(w)) => {
                let raw = self.expand_str(w)?;
                let (resolved, _) = self.resolve_ref(name);
                let key = self.subscript_key(&resolved, &raw)?;
                Ok(match self.read_elem(&resolved, &key) {
                    Some(s) => PVal::Str(s),
                    None => PVal::Unset,
                })
            }
        }
    }

    fn ifs_first(&mut self) -> String {
        match self.vars.get("IFS") {
            Some(v) => match v.scalar() {
                Some(s) => s.chars().next().map(|c| c.to_string()).unwrap_or_default(),
                None => " ".to_string(),
            },
            None => " ".to_string(),
        }
    }

    pub(super) fn emit(&mut self, val: PVal, quoted: bool, fb: &mut Fb) {
        match val {
            PVal::Unset => {
                if quoted {
                    fb.push("", K::Quoted);
                }
            }
            PVal::Str(s) => fb.push(&s, if quoted { K::Quoted } else { K::Exp }),
            PVal::List { items, star } => {
                if fb.string_mode {
                    let sep = if star {
                        self.ifs_first()
                    } else {
                        " ".to_string()
                    };
                    let joined = items.join(&sep);
                    fb.push(&joined, if quoted { K::Quoted } else { K::Exp });
                } else if quoted && star {
                    let sep = self.ifs_first();
                    let joined = items.join(&sep);
                    fb.push(&joined, K::Quoted);
                } else {
                    let k = if quoted { K::Quoted } else { K::Exp };
                    for (i, it) in items.iter().enumerate() {
                        if i > 0 {
                            fb.brk();
                        }
                        fb.push(it, k);
                    }
                }
            }
        }
    }

    fn substring(&mut self, p: &Param, val: PVal, off: i64, len: Option<i64>) -> R<PVal> {
        match val {
            PVal::Unset => Ok(PVal::Unset),
            PVal::Str(s) => {
                let chars: Vec<char> = s.chars().collect();
                let n = chars.len() as i64;
                let start = if off < 0 { n + off } else { off };
                if start < 0 || start > n {
                    return Ok(PVal::Str(String::new()));
                }
                let end = match len {
                    None => n,
                    Some(l) if l < 0 => {
                        let e = n + l;
                        if e < start {
                            self.msg(&format!("{}: substring expression < 0", l));
                            self.status = 1;
                            return Err(Ctl::Abort);
                        }
                        e
                    }
                    Some(l) => (start + l).min(n),
                };
                Ok(PVal::Str(
                    chars[start as usize..end as usize].iter().collect(),
                ))
            }
            PVal::List { items, star } => {
                let is_pos = matches!(p.name.as_str(), "@" | "*") && p.sub.is_none();
                let is_arr = !is_pos;
                let selected: Vec<String> = if is_pos {
                    // `$0` counts as element zero
                    let mut full = vec![self.arg0.clone()];
                    full.extend(items.iter().cloned());
                    let n = full.len() as i64;
                    let start = if off < 0 { n + off } else { off };
                    if start < 0 || start > n {
                        Vec::new()
                    } else {
                        let start = if off == 0 { 0 } else { start };
                        let end = match len {
                            None => n,
                            Some(l) if l < 0 => n + l,
                            Some(l) => (start + l).min(n),
                        };
                        if end < start {
                            Vec::new()
                        } else {
                            full[start as usize..end as usize].to_vec()
                        }
                    }
                } else {
                    // arrays: elements whose index is at least the offset
                    let (name, _) = self.resolve_ref(&p.name);
                    let pairs: Vec<(i64, String)> = match self.value_of(&name).as_deref() {
                        Some(Value::Arr(m)) => m.iter().map(|(k, v)| (*k, v.clone())).collect(),
                        _ => items
                            .iter()
                            .cloned()
                            .enumerate()
                            .map(|(i, v)| (i as i64, v))
                            .collect(),
                    };
                    let max = pairs.last().map(|(k, _)| *k + 1).unwrap_or(0);
                    let start = if off < 0 { max + off } else { off };
                    let mut v: Vec<String> = pairs
                        .into_iter()
                        .filter(|(k, _)| *k >= start)
                        .map(|(_, v)| v)
                        .collect();
                    match len {
                        None => {}
                        Some(l) if l < 0 => {
                            self.msg(&format!("{}: substring expression < 0", l));
                            self.status = 1;
                            return Err(Ctl::Abort);
                        }
                        Some(l) => v.truncate(l as usize),
                    }
                    v
                };
                let _ = is_arr;
                Ok(PVal::List {
                    items: selected,
                    star,
                })
            }
        }
    }

    fn transform(&mut self, p: &Param, val: PVal, op: char) -> R<PVal> {
        let attrs_of = |sh: &mut Shell, name: &str| -> String {
            let (n, _) = sh.resolve_ref(name);
            let mut s = String::new();
            if let Some(v) = sh.vars.get(&n) {
                let a = v.attrs;
                if v.is_array() || a & ARRAY != 0 {
                    s.push('a');
                }
                if v.is_assoc() || a & ASSOC != 0 {
                    s.push('A');
                }
                if a & INTEGER != 0 {
                    s.push('i');
                }
                if a & LOWER != 0 {
                    s.push('l');
                }
                if a & NAMEREF != 0 {
                    s.push('n');
                }
                if a & READONLY != 0 {
                    s.push('r');
                }
                if a & TRACE != 0 {
                    s.push('t');
                }
                if a & UPPER != 0 {
                    s.push('u');
                }
                if a & EXPORT != 0 {
                    s.push('x');
                }
                if a & CAPITAL != 0 {
                    s.push('c');
                }
            }
            s
        };
        match op {
            'Q' => Ok(map_val(val, crate::quote::single)),
            'E' => Ok(map_val(val, |s| {
                let chars: Vec<char> = s.chars().collect();
                crate::parser::unescape_ansi(&chars)
            })),
            'U' => Ok(map_val(val, |s| s.to_uppercase())),
            'L' => Ok(map_val(val, |s| s.to_lowercase())),
            'u' => Ok(map_val(val, |s| {
                let mut c = s.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                    None => String::new(),
                }
            })),
            'P' => {
                let items: Vec<String> = match val {
                    PVal::Str(s) => vec![s],
                    PVal::List { items, .. } => items,
                    PVal::Unset => return Ok(PVal::Unset),
                };
                let mut out = Vec::new();
                for s in items {
                    out.push(self.expand_prompt(&s));
                }
                Ok(if out.len() == 1 {
                    PVal::Str(out.remove(0))
                } else {
                    PVal::List {
                        items: out,
                        star: false,
                    }
                })
            }
            'a' => {
                let a = attrs_of(self, &p.name);
                Ok(match val {
                    PVal::Unset => PVal::Unset,
                    PVal::Str(_) => PVal::Str(a),
                    PVal::List { items, star } => PVal::List {
                        items: items.iter().map(|_| a.clone()).collect(),
                        star,
                    },
                })
            }
            'A' => {
                if matches!(val, PVal::Unset) {
                    return Ok(PVal::Unset);
                }
                let (n, _) = self.resolve_ref(&p.name);
                Ok(match self.declare_statement(&n) {
                    Some(s) => PVal::Str(s),
                    None => PVal::Str(String::new()),
                })
            }
            'K' | 'k' => {
                let (n, _) = self.resolve_ref(&p.name);
                match (self.value_of(&n).map(|v| v.into_owned()), &p.sub) {
                    (Some(Value::Arr(m)), Some(Subscript::All | Subscript::Star)) => {
                        let mut items = Vec::new();
                        for (k, v) in m {
                            if op == 'K' {
                                items.push(format!("{} {}", k, crate::quote::double(&v)));
                            } else {
                                items.push(k.to_string());
                                items.push(v);
                            }
                        }
                        Ok(PVal::List { items, star: false })
                    }
                    (Some(Value::Assoc(m)), Some(Subscript::All | Subscript::Star)) => {
                        let mut items = Vec::new();
                        for (k, v) in crate::shell::vars::assoc_order(&m) {
                            if op == 'K' {
                                items.push(format!(
                                    "{} {}",
                                    crate::quote::single(k),
                                    crate::quote::double(v)
                                ));
                            } else {
                                items.push(k.clone());
                                items.push(v.clone());
                            }
                        }
                        Ok(PVal::List { items, star: false })
                    }
                    _ => Ok(map_val(val, crate::quote::single)),
                }
            }
            _ => {
                self.msg(&format!("${{{}@{}}}: bad substitution", p.name, op));
                self.status = 1;
                Err(Ctl::Abort)
            }
        }
    }
}

fn map_val(val: PVal, f: impl Fn(&str) -> String) -> PVal {
    match val {
        PVal::Unset => PVal::Unset,
        PVal::Str(s) => PVal::Str(f(&s)),
        PVal::List { items, star } => PVal::List {
            items: items.iter().map(|s| f(s)).collect(),
            star,
        },
    }
}

fn case_convert(
    s: &str,
    upper: bool,
    all: bool,
    pat: Option<&glob::Pattern>,
    toggle: bool,
) -> String {
    let mut out = String::with_capacity(s.len());
    let mut first = true;
    for c in s.chars() {
        let eligible = (all || first) && pat.is_none_or(|p| p.is_match(&c.to_string()));
        first = false;
        if !eligible {
            out.push(c);
            continue;
        }
        if toggle {
            if c.is_uppercase() {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
        } else if upper {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

fn build_replacement(pieces: &[(String, K)], matched: &str, amp: bool) -> String {
    let mut out = String::new();
    for (t, k) in pieces {
        if *k == K::Quoted || !amp {
            out.push_str(t);
            continue;
        }
        let mut it = t.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\\' && it.peek() == Some(&'&') {
                it.next();
                out.push('&');
            } else if c == '&' {
                out.push_str(matched);
            } else {
                out.push(c);
            }
        }
    }
    out
}

fn replace_in(
    s: &str,
    pat: &glob::Pattern,
    rep: &[(String, K)],
    all: bool,
    anchor: &Anchor,
    amp: bool,
) -> String {
    let t: Vec<char> = s.chars().collect();
    match anchor {
        Anchor::Start => {
            if let Some(e) = (0..=t.len()).rev().find(|&e| pat.is_match_chars(&t[..e])) {
                let m: String = t[..e].iter().collect();
                let mut out = build_replacement(rep, &m, amp);
                out.extend(t[e..].iter());
                return out;
            }
            s.to_string()
        }
        Anchor::End => {
            if let Some(b) = (0..=t.len()).find(|&b| pat.is_match_chars(&t[b..])) {
                let m: String = t[b..].iter().collect();
                let mut out: String = t[..b].iter().collect();
                out.push_str(&build_replacement(rep, &m, amp));
                return out;
            }
            s.to_string()
        }
        Anchor::None => {
            let mut out = String::new();
            let mut i = 0;
            let mut replaced = false;
            while i <= t.len() {
                if replaced && !all {
                    break;
                }
                match pat.find(&t, i) {
                    Some((b, e)) => {
                        out.extend(t[i..b].iter());
                        let m: String = t[b..e].iter().collect();
                        out.push_str(&build_replacement(rep, &m, amp));
                        replaced = true;
                        if e == b {
                            // an empty match: copy one character and move on
                            if b < t.len() {
                                out.push(t[b]);
                            }
                            i = b + 1;
                        } else {
                            i = e;
                        }
                    }
                    None => break,
                }
            }
            if i <= t.len() {
                out.extend(t[i.min(t.len())..].iter());
            }
            out
        }
    }
}

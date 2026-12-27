//! Reading and writing variables, with attributes.

use super::*;
use std::borrow::Cow;
use std::collections::BTreeMap;

fn apply_case(attrs: u32, s: String) -> String {
    if attrs & LOWER != 0 {
        s.to_lowercase()
    } else if attrs & UPPER != 0 {
        s.to_uppercase()
    } else if attrs & CAPITAL != 0 {
        let mut c = s.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
            None => s,
        }
    } else {
        s
    }
}

impl Shell {
    /// Follows name references: the final name and an element subscript the reference carries.
    pub fn resolve_ref(&self, name: &str) -> (String, Option<String>) {
        let mut n = name.to_string();
        let mut sub = None;
        for _ in 0..8 {
            match self.vars.get(&n) {
                Some(v) if v.attrs & NAMEREF != 0 => {
                    if let Value::Str(t) = &v.value {
                        if let (Some(i), true) = (t.find('['), t.ends_with(']')) {
                            sub = Some(t[i + 1..t.len() - 1].to_string());
                            n = t[..i].to_string();
                        } else {
                            n = t.clone();
                        }
                        continue;
                    }
                    break;
                }
                _ => break,
            }
        }
        (n, sub)
    }

    pub fn var_str_plain(&self, name: &str) -> Option<String> {
        self.vars
            .get(name)
            .and_then(|v| v.scalar())
            .map(|s| s.to_string())
    }

    /// The value of `$name`.
    pub fn var_str(&mut self, name: &str) -> Option<String> {
        if let Some(v) = self.vars.get(name) {
            if v.attrs & NAMEREF == 0 {
                return v.scalar().map(|s| s.to_string());
            }
            let (n, sub) = self.resolve_ref(name);
            return match sub {
                Some(s) => {
                    let key = self.subscript_key(&n, &s).ok()?;
                    self.read_elem(&n, &key)
                }
                None => self.var_str(&n),
            };
        }
        if let Some(a) = self.dynamic_array(name) {
            return a.get(&0).cloned();
        }
        self.special_scalar(name)
    }

    /// The value as the expansion code needs it (`None` when unset).
    pub fn value_of(&mut self, name: &str) -> Option<Cow<'_, Value>> {
        let (n, _) = if self.vars.get(name).is_some_and(|v| v.attrs & NAMEREF != 0) {
            self.resolve_ref(name)
        } else {
            (name.to_string(), None)
        };
        if self.vars.get(&n).is_some() {
            let v = self.vars.get(&n).unwrap();
            return if v.is_set() {
                Some(Cow::Borrowed(&v.value))
            } else {
                None
            };
        }
        if let Some(a) = self.dynamic_array(&n) {
            return Some(Cow::Owned(Value::Arr(a)));
        }
        self.special_scalar(&n).map(|s| Cow::Owned(Value::Str(s)))
    }

    pub fn is_set(&mut self, name: &str) -> bool {
        self.value_of(name).is_some()
    }

    pub fn read_elem(&mut self, name: &str, key: &Key) -> Option<String> {
        let v = self.value_of(name)?;
        match (&*v, key) {
            (Value::Arr(m), Key::Idx(i)) => {
                let idx = if *i < 0 {
                    m.keys().next_back().map(|k| k + 1 + i)?
                } else {
                    *i
                };
                m.get(&idx).cloned()
            }
            (Value::Assoc(m), Key::Str(k)) => m.get(k).cloned(),
            (Value::Assoc(m), Key::Idx(i)) => m.get(&i.to_string()).cloned(),
            (Value::Str(s), Key::Idx(0)) => Some(s.clone()),
            (Value::Str(s), Key::Str(k)) if k == "0" => Some(s.clone()),
            _ => None,
        }
    }

    /// The key for a subscript, evaluated as arithmetic unless the variable is associative.
    pub fn subscript_key(&mut self, name: &str, raw: &str) -> R<Key> {
        let assoc = self.vars.get(name).is_some_and(|v| v.is_assoc());
        if assoc {
            return Ok(Key::Str(raw.to_string()));
        }
        Ok(Key::Idx(self.eval_arith(raw)?))
    }

    fn readonly_error(&mut self, name: &str) {
        self.readonly_hit = true;
        self.builtin_msg(name, "readonly variable");
    }

    /// Whether `name` may be assigned (reports readonly variables).
    pub fn check_writable(&mut self, name: &str) -> bool {
        if self.vars.get(name).is_some_and(|v| v.readonly()) {
            self.readonly_error(name);
            return false;
        }
        true
    }

    fn after_assign(&mut self, name: &str) {
        match name {
            "PATH" => self.cmd_hash.clear(),
            "OPTIND" => self.getopts_pos = 0,
            _ => {}
        }
    }

    /// `name=value` (or `+=`), element `key` when given. Returns false if the assignment was refused.
    pub fn assign_var(
        &mut self,
        name: &str,
        key: Option<Key>,
        value: String,
        append: bool,
    ) -> R<bool> {
        let (name, ref_sub) = self.resolve_ref(name);
        let name = name.as_str();
        let mut key = key;
        if key.is_none() {
            if let Some(s) = ref_sub {
                key = Some(self.subscript_key(name, &s)?);
            }
        }
        // specials that are not stored as variables
        match name {
            "RANDOM" => {
                self.seed_random(value.trim().parse::<i64>().unwrap_or(0) as u64);
                return Ok(true);
            }
            "SRANDOM" | "EPOCHSECONDS" | "EPOCHREALTIME" | "BASHPID" | "BASH_SUBSHELL"
            | "BASH_COMMAND" | "HISTCMD" | "FUNCNAME" | "BASH_SOURCE" | "BASH_LINENO"
            | "GROUPS" | "DIRSTACK"
                if self.vars.get(name).is_none() =>
            {
                return Ok(true);
            }
            "LINENO" => {
                self.lineno = value.trim().parse::<u32>().unwrap_or(0);
                return Ok(true);
            }
            "SECONDS" => {
                let v = self.eval_arith(&value).unwrap_or(0);
                let base = v - self.start_instant.elapsed().as_secs() as i64;
                self.vars.set_global("SECONDS", Var::str(&base.to_string()));
                return Ok(true);
            }
            _ => {}
        }
        if !self.check_writable(name) {
            return Ok(false);
        }
        let attrs = self.vars.get(name).map(|v| v.attrs).unwrap_or(0)
            | if self.opts.allexport { EXPORT } else { 0 };
        let integer = attrs & INTEGER != 0;
        // convert the value according to the attributes
        let conv = |sh: &mut Shell, s: String| -> R<String> {
            if integer {
                let n = sh.eval_arith(&s)?;
                Ok(n.to_string())
            } else {
                Ok(apply_case(attrs, s))
            }
        };
        match key {
            None => {
                let existing = self.vars.get(name).cloned();
                match existing {
                    Some(Var {
                        value: Value::Arr(mut m),
                        attrs: a,
                    }) => {
                        let nv = if append && integer {
                            let old = m.get(&0).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
                            (old + self.eval_arith(&value)?).to_string()
                        } else {
                            let c = conv(self, value)?;
                            if append {
                                format!("{}{}", m.get(&0).cloned().unwrap_or_default(), c)
                            } else {
                                c
                            }
                        };
                        m.insert(0, nv);
                        self.vars.store(
                            name,
                            Var {
                                value: Value::Arr(m),
                                attrs: a | (attrs & EXPORT),
                            },
                        );
                    }
                    Some(Var {
                        value: Value::Assoc(mut m),
                        attrs: a,
                    }) => {
                        let c = conv(self, value)?;
                        let nv = if append {
                            format!("{}{}", m.get("0").cloned().unwrap_or_default(), c)
                        } else {
                            c
                        };
                        m.insert("0".to_string(), nv);
                        self.vars.store(
                            name,
                            Var {
                                value: Value::Assoc(m),
                                attrs: a,
                            },
                        );
                    }
                    other => {
                        let old = other
                            .as_ref()
                            .and_then(|v| v.scalar().map(|s| s.to_string()))
                            .unwrap_or_default();
                        let nv = if append && integer {
                            (old.parse::<i64>().unwrap_or(0) + self.eval_arith(&value)?).to_string()
                        } else {
                            let c = conv(self, value)?;
                            if append {
                                format!("{}{}", old, c)
                            } else {
                                c
                            }
                        };
                        let a = other.map(|v| v.attrs).unwrap_or(0) | (attrs & EXPORT);
                        self.vars.store(
                            name,
                            Var {
                                value: Value::Str(nv),
                                attrs: a,
                            },
                        );
                    }
                }
            }
            Some(k) => {
                let existing = self.vars.get(name).cloned();
                let (mut val, a) = match existing {
                    Some(v) => (v.value, v.attrs),
                    None => (Value::Unset, 0),
                };
                match (&mut val, &k) {
                    (Value::Unset, Key::Idx(_)) => val = Value::Arr(BTreeMap::new()),
                    (Value::Unset, Key::Str(_)) => val = Value::Assoc(BTreeMap::new()),
                    (Value::Str(s), Key::Idx(_)) => {
                        let mut m = BTreeMap::new();
                        m.insert(0, std::mem::take(s));
                        val = Value::Arr(m);
                    }
                    (Value::Str(s), Key::Str(_)) => {
                        let mut m = BTreeMap::new();
                        m.insert("0".to_string(), std::mem::take(s));
                        val = Value::Assoc(m);
                    }
                    _ => {}
                }
                let new_attrs =
                    a | if matches!(val, Value::Arr(_)) {
                        ARRAY
                    } else {
                        ASSOC
                    } | (attrs & EXPORT);
                match (&mut val, k) {
                    (Value::Arr(m), Key::Idx(i)) => {
                        let idx = if i < 0 {
                            match m.keys().next_back() {
                                Some(mx) if mx + 1 + i >= 0 => mx + 1 + i,
                                _ => {
                                    self.builtin_msg(
                                        name,
                                        &format!("[{}]: bad array subscript", i),
                                    );
                                    self.status = 1;
                                    return Ok(false);
                                }
                            }
                        } else {
                            i
                        };
                        let nv = if append && integer {
                            (m.get(&idx).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0)
                                + self.eval_arith(&value)?)
                            .to_string()
                        } else {
                            let c = conv(self, value)?;
                            if append {
                                format!("{}{}", m.get(&idx).cloned().unwrap_or_default(), c)
                            } else {
                                c
                            }
                        };
                        m.insert(idx, nv);
                    }
                    (Value::Assoc(m), Key::Str(s)) => {
                        let c = conv(self, value)?;
                        let nv = if append {
                            format!("{}{}", m.get(&s).cloned().unwrap_or_default(), c)
                        } else {
                            c
                        };
                        m.insert(s, nv);
                    }
                    (Value::Assoc(m), Key::Idx(i)) => {
                        let s = i.to_string();
                        let c = conv(self, value)?;
                        let nv = if append {
                            format!("{}{}", m.get(&s).cloned().unwrap_or_default(), c)
                        } else {
                            c
                        };
                        m.insert(s, nv);
                    }
                    (Value::Arr(_), Key::Str(_)) => {}
                    _ => {}
                }
                self.vars.store(
                    name,
                    Var {
                        value: val,
                        attrs: new_attrs,
                    },
                );
            }
        }
        self.after_assign(name);
        Ok(true)
    }

    /// Plain `name=value`.
    pub fn set_var(&mut self, name: &str, value: &str) -> bool {
        matches!(
            self.assign_var(name, None, value.to_string(), false),
            Ok(true)
        )
    }

    /// Sets a variable without attribute processing (used for the shell's own variables).
    pub fn set_raw(&mut self, name: &str, value: &str) {
        match self.vars.get_mut(name) {
            Some(v) => v.value = Value::Str(value.to_string()),
            None => self.vars.set_global(name, Var::str(value)),
        }
    }

    pub fn set_raw_exported(&mut self, name: &str, value: &str) {
        match self.vars.get_mut(name) {
            Some(v) => {
                v.value = Value::Str(value.to_string());
                v.attrs |= EXPORT;
            }
            None => self
                .vars
                .set_global(name, Var::new(Value::Str(value.to_string()), EXPORT)),
        }
    }

    /// Replaces a whole array: `name=(...)`.
    pub fn assign_array(
        &mut self,
        name: &str,
        elems: Vec<(Option<Key>, String)>,
        append: bool,
        assoc: bool,
    ) -> R<bool> {
        let (name, _) = self.resolve_ref(name);
        let name = name.as_str();
        if !self.check_writable(name) {
            return Ok(false);
        }
        let existing = self.vars.get(name).cloned();
        let attrs = existing.as_ref().map(|v| v.attrs).unwrap_or(0)
            | if self.opts.allexport { EXPORT } else { 0 };
        let is_assoc = assoc
            || attrs & ASSOC != 0
            || matches!(existing.as_ref().map(|v| &v.value), Some(Value::Assoc(_)));
        let integer = attrs & INTEGER != 0;
        let conv = |sh: &mut Shell, s: String| -> R<String> {
            if integer {
                Ok(sh.eval_arith(&s)?.to_string())
            } else {
                Ok(apply_case(attrs, s))
            }
        };
        if is_assoc {
            let mut m: BTreeMap<String, String> = match (&existing, append) {
                (
                    Some(Var {
                        value: Value::Assoc(m),
                        ..
                    }),
                    true,
                ) => m.clone(),
                _ => BTreeMap::new(),
            };
            let mut next_pending: Option<String> = None;
            for (k, v) in elems {
                match k {
                    Some(Key::Str(s)) => {
                        let c = conv(self, v)?;
                        m.insert(s, c);
                    }
                    Some(Key::Idx(i)) => {
                        let c = conv(self, v)?;
                        m.insert(i.to_string(), c);
                    }
                    None => {
                        // `a=(k1 v1 k2 v2)` pairs up bare words
                        match next_pending.take() {
                            Some(key) => {
                                let c = conv(self, v)?;
                                m.insert(key, c);
                            }
                            None => next_pending = Some(v),
                        }
                    }
                }
            }
            if let Some(key) = next_pending {
                m.insert(key, String::new());
            }
            self.vars.store(
                name,
                Var {
                    value: Value::Assoc(m),
                    attrs: (attrs | ASSOC) & !ARRAY,
                },
            );
        } else {
            let mut m: BTreeMap<i64, String> = match (&existing, append) {
                (
                    Some(Var {
                        value: Value::Arr(m),
                        ..
                    }),
                    true,
                ) => m.clone(),
                (
                    Some(Var {
                        value: Value::Str(s),
                        ..
                    }),
                    true,
                ) => {
                    let mut m = BTreeMap::new();
                    m.insert(0, s.clone());
                    m
                }
                _ => BTreeMap::new(),
            };
            let mut next = m.keys().next_back().map(|k| k + 1).unwrap_or(0);
            for (k, v) in elems {
                let idx = match k {
                    Some(Key::Idx(i)) => {
                        if i < 0 {
                            let mx = m.keys().next_back().map(|x| x + 1).unwrap_or(0);
                            mx + i
                        } else {
                            i
                        }
                    }
                    Some(Key::Str(s)) => s.parse::<i64>().unwrap_or(0),
                    None => next,
                };
                let c = conv(self, v)?;
                m.insert(idx, c);
                next = idx + 1;
            }
            self.vars.store(
                name,
                Var {
                    value: Value::Arr(m),
                    attrs: (attrs | ARRAY) & !ASSOC,
                },
            );
        }
        self.after_assign(name);
        Ok(true)
    }

    /// `unset name` or `unset name[key]`. Returns false for readonly variables.
    pub fn unset_var(&mut self, name: &str, key: Option<Key>) -> bool {
        let (name, ref_sub) = {
            // `unset ref` unsets the referenced variable
            let (n, s) = self.resolve_ref(name);
            (n, s)
        };
        let name = name.as_str();
        let _ = ref_sub;
        if self.vars.get(name).is_some_and(|v| v.readonly()) {
            return false;
        }
        match key {
            None => {
                self.vars.unset(name);
                if name == "PATH" {
                    self.cmd_hash.clear();
                }
            }
            Some(k) => {
                if let Some(v) = self.vars.get_mut(name) {
                    match (&mut v.value, k) {
                        (Value::Arr(m), Key::Idx(i)) => {
                            let idx = if i < 0 {
                                m.keys().next_back().map(|mx| mx + 1 + i).unwrap_or(-1)
                            } else {
                                i
                            };
                            m.remove(&idx);
                        }
                        (Value::Assoc(m), Key::Str(s)) => {
                            m.remove(&s);
                        }
                        (Value::Assoc(m), Key::Idx(i)) => {
                            m.remove(&i.to_string());
                        }
                        (Value::Str(_), Key::Idx(0)) => {
                            self.vars.unset(name);
                        }
                        _ => {}
                    }
                }
            }
        }
        true
    }

    pub fn mark_exported(&mut self, name: &str) {
        match self.vars.get_mut(name) {
            Some(v) => v.attrs |= EXPORT,
            None => self.vars.set_global(name, Var::new(Value::Unset, EXPORT)),
        }
    }

    /// The environment for a child process: exported variables, `NAME=value`.
    pub fn child_env(&self) -> Vec<std::ffi::CString> {
        let mut out = Vec::new();
        for (k, v) in self.vars.exported() {
            let mut b = bytes::encode(&k);
            b.push(b'=');
            bytes::encode_into(&mut b, &v);
            b.retain(|&c| c != 0);
            if let Ok(c) = std::ffi::CString::new(b) {
                out.push(c);
            }
        }
        out
    }
}

//! Variable storage: dynamic scopes, attributes, arrays.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

/// FNV-1a: small and fast for short names.
#[derive(Default)]
pub struct Fnv(u64);

impl Hasher for Fnv {
    fn write(&mut self, bytes: &[u8]) {
        let mut h = if self.0 == 0 {
            0xcbf2_9ce4_8422_2325
        } else {
            self.0
        };
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        self.0 = h;
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<Fnv>>;

pub const EXPORT: u32 = 1;
pub const READONLY: u32 = 2;
pub const INTEGER: u32 = 4;
pub const ARRAY: u32 = 8;
pub const ASSOC: u32 = 16;
pub const NAMEREF: u32 = 32;
pub const LOWER: u32 = 64;
pub const UPPER: u32 = 128;
pub const CAPITAL: u32 = 256;
pub const TRACE: u32 = 512;
/// Declared in a function scope (so an `unset` keeps hiding outer values).
pub const LOCAL: u32 = 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Unset,
    Str(String),
    Arr(BTreeMap<i64, String>),
    Assoc(BTreeMap<String, String>),
}

#[derive(Clone, Debug)]
pub struct Var {
    pub value: Value,
    pub attrs: u32,
}

impl Var {
    pub fn new(value: Value, attrs: u32) -> Var {
        Var { value, attrs }
    }
    pub fn str(s: &str) -> Var {
        Var {
            value: Value::Str(s.to_string()),
            attrs: 0,
        }
    }
    pub fn is_set(&self) -> bool {
        !matches!(self.value, Value::Unset)
    }
    pub fn exported(&self) -> bool {
        self.attrs & EXPORT != 0
    }
    pub fn readonly(&self) -> bool {
        self.attrs & READONLY != 0
    }
    pub fn is_array(&self) -> bool {
        matches!(self.value, Value::Arr(_)) || self.attrs & ARRAY != 0
    }
    pub fn is_assoc(&self) -> bool {
        matches!(self.value, Value::Assoc(_)) || self.attrs & ASSOC != 0
    }
    /// Attributes as `declare -p` sees them (array kinds come from the value too).
    pub fn effective_attrs(&self) -> u32 {
        let mut a = self.attrs & !LOCAL;
        if matches!(self.value, Value::Arr(_)) {
            a |= ARRAY;
        }
        if matches!(self.value, Value::Assoc(_)) {
            a |= ASSOC;
        }
        a
    }
    /// The value seen by `$name`: the string, or element 0 of an array.
    pub fn scalar(&self) -> Option<&str> {
        match &self.value {
            Value::Unset => None,
            Value::Str(s) => Some(s),
            Value::Arr(m) => m.get(&0).map(|s| s.as_str()),
            Value::Assoc(m) => m.get("0").map(|s| s.as_str()),
        }
    }
}

#[derive(Default)]
struct Scope {
    map: FastMap<String, Var>,
    func: bool,
}

pub struct Vars {
    scopes: Vec<Scope>,
}

impl Vars {
    pub fn new() -> Vars {
        Vars {
            scopes: vec![Scope::default()],
        }
    }

    pub fn depth(&self) -> usize {
        self.scopes.len()
    }

    pub fn push_scope(&mut self, func: bool) {
        self.scopes.push(Scope {
            map: FastMap::default(),
            func,
        });
    }

    /// Drops the innermost scope.
    pub fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    /// Number of function scopes currently active.
    pub fn function_depth(&self) -> usize {
        self.scopes.iter().filter(|s| s.func).count()
    }

    pub fn get(&self, name: &str) -> Option<&Var> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.map.get(name) {
                return Some(v);
            }
        }
        None
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Var> {
        for s in self.scopes.iter_mut().rev() {
            if let Some(v) = s.map.get_mut(name) {
                return Some(v);
            }
        }
        None
    }

    /// The variable declared in the innermost function scope, if any.
    pub fn get_local(&self, name: &str) -> Option<&Var> {
        self.scopes
            .iter()
            .rev()
            .find(|s| s.func)
            .and_then(|s| s.map.get(name))
    }

    pub fn get_global(&self, name: &str) -> Option<&Var> {
        self.scopes[0].map.get(name)
    }

    pub fn get_global_mut(&mut self, name: &str) -> Option<&mut Var> {
        self.scopes[0].map.get_mut(name)
    }

    /// Stores in the global scope.
    pub fn set_global(&mut self, name: &str, var: Var) {
        self.scopes[0].map.insert(name.to_string(), var);
    }

    /// Stores in the innermost scope (a temporary environment or function scope).
    pub fn set_here(&mut self, name: &str, var: Var) {
        let last = self.scopes.len() - 1;
        self.scopes[last].map.insert(name.to_string(), var);
    }

    /// Stores in the innermost function scope; false when not inside a function.
    pub fn set_local(&mut self, name: &str, var: Var) -> bool {
        match self.scopes.iter_mut().rev().find(|s| s.func) {
            Some(s) => {
                s.map.insert(name.to_string(), var);
                true
            }
            None => false,
        }
    }

    /// Stores into the scope that currently holds `name`, or the global scope.
    pub fn store(&mut self, name: &str, var: Var) {
        for s in self.scopes.iter_mut().rev() {
            if let Some(slot) = s.map.get_mut(name) {
                *slot = var;
                return;
            }
        }
        self.scopes[0].map.insert(name.to_string(), var);
    }

    /// Removes the innermost binding. In a function scope a `LOCAL` placeholder is kept so that
    /// the outer value stays hidden until the function returns.
    pub fn unset(&mut self, name: &str) {
        let n = self.scopes.len();
        for i in (0..n).rev() {
            if self.scopes[i].map.contains_key(name) {
                if self.scopes[i].func {
                    let attrs = self.scopes[i]
                        .map
                        .get(name)
                        .map(|v| v.attrs & !(EXPORT))
                        .unwrap_or(0);
                    self.scopes[i].map.insert(
                        name.to_string(),
                        Var {
                            value: Value::Unset,
                            attrs: attrs | LOCAL,
                        },
                    );
                } else {
                    self.scopes[i].map.remove(name);
                }
                return;
            }
        }
    }

    /// Every visible variable, innermost binding winning.
    pub fn visible(&self) -> Vec<(&str, &Var)> {
        let mut seen: FastMap<&str, &Var> = FastMap::default();
        for s in &self.scopes {
            for (k, v) in &s.map {
                seen.insert(k.as_str(), v);
            }
        }
        let mut out: Vec<(&str, &Var)> = seen.into_iter().collect();
        out.sort_by(|a, b| a.0.cmp(b.0));
        out
    }

    /// Exported scalars (arrays are not exported), as `(name, value)`.
    pub fn exported(&self) -> Vec<(String, String)> {
        self.visible()
            .into_iter()
            .filter(|(_, v)| v.exported() && v.is_set())
            .filter_map(|(k, v)| match &v.value {
                Value::Str(s) => Some((k.to_string(), s.clone())),
                _ => None,
            })
            .collect()
    }

    /// Variables declared (not just visible) in the innermost scope.
    pub fn local_names(&self) -> Vec<String> {
        self.scopes
            .iter()
            .rev()
            .find(|s| s.func)
            .map(|s| s.map.keys().cloned().collect())
            .unwrap_or_default()
    }
}

/// The element key of an array access.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Idx(i64),
    Str(String),
}

/// Bucket of `key` in bash's 1024-bucket table (32-bit FNV-1).
fn assoc_bucket(key: &str) -> u32 {
    let mut h: u32 = 2_166_136_261;
    for b in crate::bytes::encode(key) {
        h = h.wrapping_mul(16_777_619);
        h ^= b as u32;
    }
    h & 1023
}

/// Associative array entries in the order bash enumerates them (hash-bucket order), so that
/// listings and `${m[@]}` expansions match scripts written against bash.
pub fn assoc_order(m: &BTreeMap<String, String>) -> Vec<(&String, &String)> {
    let mut v: Vec<(u32, &String, &String)> =
        m.iter().map(|(k, x)| (assoc_bucket(k), k, x)).collect();
    // within one bucket bash lists the newest entry first; insertion order is not kept here
    v.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(a.1)));
    v.into_iter().map(|(_, k, x)| (k, x)).collect()
}

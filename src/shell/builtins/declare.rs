//! Variable built-ins: declare/typeset/local/export/readonly, unset, set, shopt, getopts.

use super::*;
use crate::parser::is_name;
use crate::quote;
use crate::unparse;
use std::collections::BTreeMap;

#[derive(Default, Clone)]
struct DOpts {
    add: u32,
    remove: u32,
    func: bool,
    fnames: bool,
    global: bool,
    print: bool,
    inherit: bool,
    /// `export -n`: remove the export attribute.
    un_export: bool,
    /// Some attribute option was given (listings then use the `declare -p` format).
    any: bool,
}

/// `a A f i n r t x c l u`, the order bash prints attribute letters in.
pub fn attr_letters(attrs: u32) -> String {
    let mut s = String::new();
    for (bit, c) in [
        (ARRAY, 'a'),
        (ASSOC, 'A'),
        (INTEGER, 'i'),
        (NAMEREF, 'n'),
        (READONLY, 'r'),
        (TRACE, 't'),
        (EXPORT, 'x'),
        (CAPITAL, 'c'),
        (LOWER, 'l'),
        (UPPER, 'u'),
    ] {
        if attrs & bit != 0 {
            s.push(c);
        }
    }
    s
}

pub fn array_body(m: &BTreeMap<i64, String>) -> String {
    let parts: Vec<String> = m
        .iter()
        .map(|(k, v)| format!("[{}]={}", k, quote::declare_val(v)))
        .collect();
    format!("({})", parts.join(" "))
}

pub fn assoc_body(m: &BTreeMap<String, String>) -> String {
    let mut s = String::from("(");
    for (k, v) in assoc_order(m) {
        s.push_str(&format!(
            "[{}]={} ",
            quote::assoc_key(k),
            quote::declare_val(v)
        ));
    }
    s.push(')');
    s
}

/// `declare -- name="value"` as `declare -p` prints a variable.
pub fn declare_line(name: &str, var: &Var, posix_cmd: Option<&str>) -> String {
    let attrs = var.effective_attrs();
    let letters = attr_letters(attrs);
    let head = match posix_cmd {
        Some(c) => format!("{} ", c),
        None if letters.is_empty() => "declare -- ".to_string(),
        None => format!("declare -{} ", letters),
    };
    match &var.value {
        Value::Unset => format!("{}{}", head, name),
        Value::Str(s) => format!("{}{}={}", head, name, quote::declare_val(s)),
        Value::Arr(m) => format!("{}{}={}", head, name, array_body(m)),
        Value::Assoc(m) => format!("{}{}={}", head, name, assoc_body(m)),
    }
}

/// `name=value` as `set` lists variables; unset variables are skipped.
pub fn set_line(name: &str, var: &Var) -> Option<String> {
    match &var.value {
        Value::Unset => None,
        Value::Str(s) => Some(format!("{}={}", name, quote::reusable(s))),
        Value::Arr(m) => Some(format!("{}={}", name, array_body(m))),
        Value::Assoc(m) => Some(format!("{}={}", name, assoc_body(m))),
    }
}

/// `name[sub]` split into its parts.
pub fn split_subscript(s: &str) -> (String, Option<String>) {
    match s.find('[') {
        Some(i) if s.ends_with(']') && i > 0 => {
            (s[..i].to_string(), Some(s[i + 1..s.len() - 1].to_string()))
        }
        _ => (s.to_string(), None),
    }
}

fn unquote_key(s: &str) -> String {
    let b = s.as_bytes();
    if b.len() >= 2
        && ((b[0] == b'"' && b[b.len() - 1] == b'"') || (b[0] == b'\'' && b[b.len() - 1] == b'\''))
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

fn func_letters(f: &FuncDef) -> String {
    let mut s = String::from("f");
    if f.readonly {
        s.push('r');
    }
    if f.trace {
        s.push('t');
    }
    if f.export {
        s.push('x');
    }
    s
}

impl Shell {
    /// The text `${name@A}` expands to: an assignment (or `declare` command) that recreates it.
    pub fn declare_statement(&mut self, name: &str) -> Option<String> {
        let var = self.vars.get(name)?.clone();
        let attrs = var.effective_attrs();
        match &var.value {
            Value::Str(s) => {
                let letters = attr_letters(attrs);
                if letters.is_empty() {
                    Some(format!("{}={}", name, quote::single(s)))
                } else {
                    Some(format!(
                        "declare -{} {}={}",
                        letters,
                        name,
                        quote::single(s)
                    ))
                }
            }
            _ => Some(declare_line(name, &var, None)),
        }
    }

    // ----- listings -----------------------------------------------------------------------------

    /// Every visible variable, sorted, without unset-local placeholders.
    pub fn visible_vars(&self) -> Vec<(String, Var)> {
        self.vars
            .visible()
            .into_iter()
            .filter(|(_, v)| {
                !(matches!(v.value, Value::Unset)
                    && v.attrs & LOCAL != 0
                    && v.effective_attrs() == 0)
            })
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    /// What `set` with no arguments prints: variables, then function definitions.
    pub fn set_listing(&mut self) -> String {
        let mut out = String::new();
        for (name, var) in self.visible_vars() {
            if let Some(l) = set_line(&name, &var) {
                out.push_str(&l);
                out.push('\n');
            }
        }
        if !self.opts.posix {
            let mut names: Vec<String> = self.funcs.keys().cloned().collect();
            names.sort();
            for n in names {
                let f = self.funcs[&n].clone();
                out.push_str(&unparse::function_text(&n, &f.body));
                out.push('\n');
            }
        }
        out
    }

    fn declare_list(&mut self, cmd: &str, o: &DOpts) -> R<i32> {
        let mut out = String::new();
        if o.func || o.fnames {
            let mut names: Vec<String> = self.funcs.keys().cloned().collect();
            names.sort();
            for n in names {
                let f = self.funcs[&n].clone();
                if o.add & EXPORT != 0 && !f.export
                    || o.add & READONLY != 0 && !f.readonly
                    || o.add & TRACE != 0 && !f.trace
                {
                    continue;
                }
                if o.fnames {
                    if self.shopts.extdebug {
                        out.push_str(&format!("{} {} {}\n", n, f.line, f.file));
                    } else {
                        out.push_str(&format!("declare -{} {}\n", func_letters(&f), n));
                    }
                } else {
                    out.push_str(&unparse::function_text(&n, &f.body));
                    out.push('\n');
                }
            }
            return Ok(self.out_checked(cmd, &out));
        }
        let listing_style = o.print || o.any || matches!(cmd, "export" | "readonly" | "local");
        if !listing_style {
            let s = self.set_listing();
            return Ok(self.out_checked(cmd, &s));
        }
        let mask = o.add
            & !(if cmd == "export" && o.un_export {
                EXPORT
            } else {
                0
            });
        let local_names: Option<Vec<String>> = if cmd == "local" {
            Some(self.vars.local_names())
        } else {
            None
        };
        let posix_cmd = if self.opts.posix && matches!(cmd, "export" | "readonly") {
            Some(cmd.to_string())
        } else {
            None
        };
        for (name, var) in self.visible_vars() {
            if let Some(l) = &local_names {
                if !l.contains(&name) {
                    continue;
                }
            }
            if mask != 0 && var.effective_attrs() & mask != mask {
                continue;
            }
            // `export -n` lists the variables that are not exported
            if cmd == "export" && o.un_export && var.exported() {
                continue;
            }
            out.push_str(&declare_line(&name, &var, posix_cmd.as_deref()));
            out.push('\n');
        }
        Ok(self.out_checked(cmd, &out))
    }

    // ----- declare and friends --------------------------------------------------------------------

    fn declare_options(&mut self, cmd: &str, dargs: &[DArg]) -> Result<(DOpts, usize), i32> {
        let allowed = match cmd {
            "declare" | "typeset" => "aAfFgiIlnprtuxc",
            "local" => "aAiIlnprtuxc",
            "export" => "fnp",
            "readonly" => "aAfp",
            _ => "",
        };
        let mut o = DOpts::default();
        let mut idx = 0;
        while idx < dargs.len() {
            let w = match &dargs[idx] {
                DArg::Word(w) => w.as_str(),
                _ => break,
            };
            if w == "--" {
                idx += 1;
                break;
            }
            let plus = w.starts_with('+');
            if !(w.starts_with('-') || plus) || w.chars().count() < 2 {
                break;
            }
            for c in w.chars().skip(1) {
                if !allowed.contains(c) {
                    self.builtin_msg(
                        cmd,
                        &format!("{}{}: invalid option", if plus { '+' } else { '-' }, c),
                    );
                    self.print_usage(cmd);
                    return Err(2);
                }
                let on = !plus;
                if cmd == "export" && c == 'n' {
                    o.un_export = on;
                    o.any = true;
                    continue;
                }
                let bit = match c {
                    'a' => ARRAY,
                    'A' => ASSOC,
                    'i' => INTEGER,
                    'l' => LOWER,
                    'u' => UPPER,
                    'c' => CAPITAL,
                    'n' => NAMEREF,
                    'r' => READONLY,
                    't' => TRACE,
                    'x' => EXPORT,
                    _ => 0,
                };
                if bit != 0 {
                    o.any = true;
                    if on {
                        o.add |= bit;
                        o.remove &= !bit;
                        let others = (LOWER | UPPER | CAPITAL) & !bit;
                        if bit & (LOWER | UPPER | CAPITAL) != 0 {
                            o.add &= !others;
                            o.remove |= others;
                        }
                    } else {
                        o.remove |= bit;
                        o.add &= !bit;
                    }
                    continue;
                }
                match c {
                    'f' => o.func = on,
                    'F' => o.fnames = on,
                    'g' => o.global = on,
                    'p' => o.print = true,
                    'I' => o.inherit = true,
                    _ => {}
                }
            }
            idx += 1;
        }
        match cmd {
            "export" if !o.un_export => o.add |= EXPORT,
            "readonly" => o.add |= READONLY,
            _ => {}
        }
        Ok((o, idx))
    }

    fn readonly_msg(&mut self, cmd: &str, name: &str) {
        if matches!(cmd, "export" | "readonly") {
            self.builtin_msg(name, "readonly variable");
        } else {
            self.builtin_msg(cmd, &format!("{}: readonly variable", name));
        }
    }

    pub fn bi_declare(&mut self, cmd: &str, dargs: Vec<DArg>) -> R<i32> {
        let (o, idx) = match self.declare_options(cmd, &dargs) {
            Ok(x) => x,
            Err(rc) => return Ok(rc),
        };
        if cmd == "local" && self.vars.function_depth() == 0 {
            self.builtin_msg(cmd, "can only be used in a function");
            return Ok(1);
        }
        let operands = &dargs[idx..];
        if operands.is_empty() {
            return self.declare_list(cmd, &o);
        }
        let mut status = 0;
        let mut out = String::new();
        for a in operands {
            // what earlier operands printed comes before any message about this one
            if !out.is_empty() {
                if self.out_checked(cmd, &out) != 0 {
                    return Ok(1);
                }
                out.clear();
            }
            let (text, name, asg): (String, String, Option<EvAssign>) = match a {
                DArg::Assign(ea) => (a.text(), ea.name.clone(), Some(ea.clone())),
                DArg::Word(w) => match parse_assign_text(w) {
                    Some(ea) => (w.clone(), ea.name.clone(), Some(ea)),
                    None => (w.clone(), w.clone(), None),
                },
            };
            // functions
            if o.func || o.fnames {
                let rc = self.declare_function(cmd, &o, &name, asg.is_some(), &mut out);
                if rc != 0 {
                    status = 1;
                }
                continue;
            }
            if cmd == "local" && name == "-" {
                continue;
            }
            if o.print {
                match self.vars.get(&name).cloned() {
                    Some(v) => {
                        out.push_str(&declare_line(&name, &v, None));
                        out.push('\n');
                    }
                    None => {
                        self.builtin_msg(cmd, &format!("{}: not found", text));
                        status = 1;
                    }
                }
                continue;
            }
            if !is_name(&name) {
                self.builtin_msg(cmd, &format!("`{}': not a valid identifier", text));
                status = 1;
                continue;
            }
            if self.declare_one(cmd, &o, &text, &name, asg)? != 0 {
                status = 1;
            }
        }
        if !out.is_empty() && self.out_checked(cmd, &out) != 0 {
            return Ok(1);
        }
        Ok(status)
    }

    /// `declare -f`/`-F` on one name; output is collected in `out`.
    fn declare_function(
        &mut self,
        cmd: &str,
        o: &DOpts,
        name: &str,
        is_assign: bool,
        out: &mut String,
    ) -> i32 {
        if is_assign {
            self.builtin_msg(cmd, &format!("`{}': not a valid identifier", name));
            return 1;
        }
        let f = match self.funcs.get(name) {
            Some(f) => f.clone(),
            None => {
                if cmd == "export" || cmd == "readonly" {
                    self.builtin_msg(cmd, &format!("{}: not a function", name));
                } else if o.add != 0 || o.remove != 0 {
                    self.builtin_msg(cmd, &format!("{}: not found", name));
                }
                return 1;
            }
        };
        let attr_op = (o.add | o.remove) != 0 || o.un_export;
        if attr_op {
            if f.readonly && (o.remove & READONLY != 0 || (o.add & !READONLY & !EXPORT) != 0) {
                self.builtin_msg(cmd, &format!("{}: readonly function", name));
                return 1;
            }
            let mut nf = FuncDef {
                body: f.body.clone(),
                file: f.file.clone(),
                line: f.line,
                export: f.export,
                readonly: f.readonly,
                trace: f.trace,
            };
            if o.add & EXPORT != 0 {
                nf.export = true;
            }
            if o.remove & EXPORT != 0 || o.un_export {
                nf.export = false;
            }
            if o.add & READONLY != 0 {
                nf.readonly = true;
            }
            if o.add & TRACE != 0 {
                nf.trace = true;
            }
            if o.remove & TRACE != 0 {
                nf.trace = false;
            }
            self.funcs.insert(name.to_string(), Rc::new(nf));
            return 0;
        }
        if o.fnames {
            if self.shopts.extdebug {
                out.push_str(&format!("{} {} {}\n", name, f.line, f.file));
            } else {
                out.push_str(name);
                out.push('\n');
            }
        } else {
            out.push_str(&unparse::function_text(name, &f.body));
            out.push('\n');
        }
        0
    }

    fn store_declared(&mut self, name: &str, var: Var, local: bool, global: bool) {
        if local {
            if !self.vars.set_local(name, var.clone()) {
                self.vars.set_here(name, var);
            }
        } else if global {
            self.vars.set_global(name, var);
        } else {
            self.vars.store(name, var);
        }
    }

    fn modify_var<F: FnOnce(&mut Var)>(&mut self, name: &str, global: bool, f: F) {
        let slot = if global {
            self.vars.get_global_mut(name)
        } else {
            self.vars.get_mut(name)
        };
        if let Some(v) = slot {
            f(v);
        }
    }

    /// One `declare name[=value]` operand.
    fn declare_one(
        &mut self,
        cmd: &str,
        o: &DOpts,
        text: &str,
        name: &str,
        asg: Option<EvAssign>,
    ) -> R<i32> {
        let in_func = self.vars.function_depth() > 0;
        let make_local =
            cmd == "local" || (matches!(cmd, "declare" | "typeset") && in_func && !o.global);
        let changing_ref = (o.add | o.remove) & NAMEREF != 0;
        let target: String = if changing_ref || make_local {
            name.to_string()
        } else {
            self.resolve_ref(name).0
        };
        let existing: Option<Var> = if o.global {
            self.vars.get_global(&target).cloned()
        } else if make_local {
            self.vars.get_local(&target).cloned()
        } else {
            self.vars.get(&target).cloned()
        };
        // readonly variables refuse value and attribute changes
        let guard: Option<Var> = if make_local {
            self.vars.get(&target).cloned()
        } else {
            existing.clone()
        };
        if let Some(g) = &guard {
            if g.readonly() {
                let attr_change = (o.add & !EXPORT & !READONLY) != 0 || o.remove != 0;
                if asg.is_some() || attr_change || (make_local && cmd == "local") {
                    self.readonly_msg(cmd, name);
                    return Ok(1);
                }
            }
        }
        let mut var = existing
            .clone()
            .unwrap_or_else(|| Var::new(Value::Unset, 0));
        if existing.is_none() && make_local && (o.inherit || self.shopts.localvar_inherit) {
            if let Some(src) = self.vars.get(&target) {
                var = src.clone();
                var.attrs &= !READONLY;
            }
        }
        let is_arr = var.is_array();
        let is_assoc = var.is_assoc();
        if o.add & ARRAY != 0 && is_assoc {
            self.builtin_msg(
                cmd,
                &format!("{}: cannot convert associative to indexed array", name),
            );
            return Ok(1);
        }
        if o.add & ASSOC != 0 && is_arr {
            self.builtin_msg(
                cmd,
                &format!("{}: cannot convert indexed to associative array", name),
            );
            return Ok(1);
        }
        if (o.remove & ARRAY != 0 && is_arr) || (o.remove & ASSOC != 0 && is_assoc) {
            self.builtin_msg(
                cmd,
                &format!("{}: cannot destroy array variables in this way", name),
            );
            return Ok(1);
        }
        if o.add & ARRAY != 0 {
            if let Value::Str(s) = &var.value {
                let mut m = BTreeMap::new();
                m.insert(0, s.clone());
                var.value = Value::Arr(m);
            }
        }
        if o.add & ASSOC != 0 {
            if let Value::Str(s) = &var.value {
                let mut m = BTreeMap::new();
                m.insert("0".to_string(), s.clone());
                var.value = Value::Assoc(m);
            }
        }
        // a name reference holds the name of another variable
        let mut nameref_value: Option<String> = None;
        if o.add & NAMEREF != 0 {
            let v = match &asg {
                Some(EvAssign {
                    val: DVal::Scalar(v),
                    sub: None,
                    ..
                }) => Some(v.clone()),
                _ => var.scalar().map(|s| s.to_string()),
            };
            if let Some(v) = &v {
                if !v.is_empty() {
                    let (b, _) = split_subscript(v);
                    if !is_name(&b) {
                        self.builtin_msg(
                            cmd,
                            &format!("`{}': invalid variable name for name reference", v),
                        );
                        return Ok(1);
                    }
                    if *v == target {
                        self.builtin_msg(
                            cmd,
                            &format!("{}: nameref variable self references not allowed", name),
                        );
                        return Ok(1);
                    }
                }
            }
            if is_arr || is_assoc {
                self.builtin_msg(
                    cmd,
                    &format!("{}: reference variable cannot be an array", name),
                );
                return Ok(1);
            }
            nameref_value = v;
        }
        let was_ro = var.attrs & READONLY != 0;
        let mut attrs = (var.attrs | o.add) & !o.remove;
        if o.un_export {
            attrs &= !EXPORT;
        }
        var.attrs = attrs & !READONLY;
        if asg.is_some() {
            if attrs & ARRAY != 0 && matches!(var.value, Value::Unset) {
                var.value = Value::Arr(BTreeMap::new());
            }
            if attrs & ASSOC != 0 && matches!(var.value, Value::Unset) {
                var.value = Value::Assoc(BTreeMap::new());
            }
        }
        if o.add & NAMEREF != 0 {
            if let Some(v) = nameref_value {
                var.value = Value::Str(v);
            }
        }
        self.store_declared(&target, var, make_local, o.global);
        let mut status = 0;
        if let Some(mut ea) = asg {
            if o.add & NAMEREF == 0 {
                ea.name = target.clone();
                match self.store_assign(&ea)? {
                    true => {}
                    false => status = 1,
                }
            }
        }
        if (attrs & READONLY != 0 && (o.add & READONLY != 0 || was_ro)) || (o.add & READONLY != 0) {
            self.modify_var(&target, o.global, |v| v.attrs |= READONLY);
        }
        let _ = text;
        Ok(status)
    }

    // ----- unset ----------------------------------------------------------------------------------

    pub fn bi_unset(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("unset", args, "fvn", false) {
            Ok(p) => p,
            Err(rc) => return Ok(rc),
        };
        let (f, v, n) = (p.has('f'), p.has('v'), p.has('n'));
        if f && v {
            self.builtin_msg(
                "unset",
                "cannot simultaneously unset a function and a variable",
            );
            return Ok(1);
        }
        let mut status = 0;
        for a in &args[p.idx..] {
            if f {
                if self.funcs.get(a.as_str()).is_some_and(|x| x.readonly) {
                    self.builtin_msg("unset", &format!("{}: cannot unset: readonly function", a));
                    status = 1;
                    continue;
                }
                self.funcs.remove(a.as_str());
                continue;
            }
            let (name, sub) = split_subscript(a);
            if !is_name(&name) {
                continue;
            }
            let target = if n {
                name.clone()
            } else {
                self.resolve_ref(&name).0
            };
            if self.vars.get(&target).is_some_and(|x| x.readonly()) {
                self.builtin_msg(
                    "unset",
                    &format!("{}: cannot unset: readonly variable", target),
                );
                status = 1;
                continue;
            }
            match sub {
                None => {
                    if n {
                        self.vars.unset(&name);
                    } else {
                        self.unset_var(&name, None);
                    }
                }
                Some(s) => {
                    if s == "@" || s == "*" {
                        if let Some(var) = self.vars.get_mut(&target) {
                            match &mut var.value {
                                Value::Arr(m) => m.clear(),
                                Value::Assoc(m) => m.clear(),
                                _ => {}
                            }
                        }
                        continue;
                    }
                    let raw = unquote_key(&s);
                    let key = self.subscript_key(&target, &raw)?;
                    self.unset_var(&target, Some(key));
                }
            }
        }
        Ok(status)
    }

    // ----- set ------------------------------------------------------------------------------------

    pub fn set_option(&mut self, name: &str, on: bool) -> bool {
        match name {
            "vi" => {
                if on {
                    self.opts.emacs = false;
                }
                self.opts.vi = on;
                true
            }
            "emacs" => {
                if on {
                    self.opts.vi = false;
                }
                self.opts.emacs = on;
                true
            }
            "monitor" => {
                self.opts.monitor = on;
                if on {
                    if !self.term.job_control {
                        self.init_job_control();
                    }
                } else {
                    self.term.job_control = false;
                }
                true
            }
            "privileged" => {
                if !on && self.opts.privileged {
                    self.drop_privileges();
                }
                self.opts.privileged = on;
                true
            }
            "posix" => {
                self.opts.posix = on;
                true
            }
            _ => self.opts.set(name, on),
        }
    }

    /// `set +p`: the effective ids become the real ones.
    pub fn drop_privileges(&mut self) {
        let (u, g) = (sys::getuid_(), sys::getgid_());
        if sys::geteuid_() != u || sys::getegid_() != g {
            let _ = sys::setresgid_(g, g, g);
            let _ = sys::setresuid_(u, u, u);
        }
    }

    fn set_listing_options(&mut self, reusable: bool) -> String {
        let mut out = String::new();
        for name in Opts::NAMES {
            let on = self.opts.get(name).unwrap_or(false);
            if reusable {
                out.push_str(&format!("set {}o {}\n", if on { '-' } else { '+' }, name));
            } else {
                out.push_str(&format!(
                    "{:<15}\t{}\n",
                    name,
                    if on { "on" } else { "off" }
                ));
            }
        }
        out
    }

    pub fn bi_set(&mut self, args: &[String]) -> R<i32> {
        if args.is_empty() {
            let s = self.set_listing();
            return Ok(self.out_checked("set", &s));
        }
        let mut positional: Option<Vec<String>> = None;
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if a == "--" {
                positional = Some(args[i + 1..].to_vec());
                break;
            }
            if a == "-" {
                self.opts.xtrace = false;
                self.opts.verbose = false;
                positional = Some(args[i + 1..].to_vec());
                break;
            }
            if (a.starts_with('-') || a.starts_with('+')) && a.chars().count() >= 2 {
                let plus = a.starts_with('+');
                for c in a.chars().skip(1) {
                    if c == 'o' {
                        if i + 1 < args.len() {
                            i += 1;
                            let name = args[i].clone();
                            if !self.set_option(&name, !plus) {
                                self.builtin_msg("set", &format!("{}: invalid option name", name));
                                return Ok(2);
                            }
                        } else {
                            let s = self.set_listing_options(plus);
                            self.out(&s);
                        }
                        continue;
                    }
                    if c == 'r' {
                        if plus {
                            if self.mode.restricted {
                                self.builtin_msg("set", "+r: invalid option");
                                self.print_usage("set");
                                return Ok(2);
                            }
                        } else {
                            self.mode.restricted = true;
                        }
                        continue;
                    }
                    let name = Opts::letters()
                        .into_iter()
                        .find(|(l, _)| *l == c)
                        .map(|(_, n)| n);
                    match name {
                        Some(n) => {
                            self.set_option(n, !plus);
                        }
                        None => {
                            self.builtin_msg(
                                "set",
                                &format!("{}{}: invalid option", if plus { '+' } else { '-' }, c),
                            );
                            self.print_usage("set");
                            return Ok(2);
                        }
                    }
                }
                i += 1;
                continue;
            }
            positional = Some(args[i..].to_vec());
            break;
        }
        if let Some(p) = positional {
            self.args = p;
        }
        Ok(0)
    }

    // ----- shopt ----------------------------------------------------------------------------------

    pub fn bi_shopt(&mut self, args: &[String]) -> R<i32> {
        let p = match self.parse_opts("shopt", args, "pqsuo", false) {
            Ok(p) => p,
            Err(rc) => return Ok(rc),
        };
        let (print, quiet, set, unset, oflag) =
            (p.has('p'), p.has('q'), p.has('s'), p.has('u'), p.has('o'));
        if set && unset {
            self.builtin_msg("shopt", "cannot set and unset shell options simultaneously");
            return Ok(1);
        }
        let names: Vec<String> = args[p.idx..].to_vec();
        let all: Vec<&str> = if oflag {
            Opts::NAMES.to_vec()
        } else {
            let mut v = ShOpts::NAMES.to_vec();
            v.sort();
            v
        };
        let get = |sh: &Shell, n: &str| -> Option<bool> {
            if oflag {
                sh.opts.get(n)
            } else {
                sh.shopts.get(n)
            }
        };
        let mut out = String::new();
        let mut status = 0;
        if names.is_empty() {
            for n in all {
                let on = get(self, n).unwrap_or(false);
                if (set && !on) || (unset && on) {
                    continue;
                }
                if quiet {
                    continue;
                }
                if print {
                    if oflag {
                        out.push_str(&format!("set {}o {}\n", if on { '-' } else { '+' }, n));
                    } else {
                        out.push_str(&format!("shopt {} {}\n", if on { "-s" } else { "-u" }, n));
                    }
                } else {
                    out.push_str(&format!("{:<15}\t{}\n", n, if on { "on" } else { "off" }));
                }
            }
            self.out(&out);
            return Ok(0);
        }
        for n in &names {
            let cur = get(self, n);
            let cur = match cur {
                Some(c) => c,
                None => {
                    if oflag {
                        self.builtin_msg("shopt", &format!("{}: invalid option name", n));
                    } else {
                        self.builtin_msg("shopt", &format!("{}: invalid shell option name", n));
                    }
                    status = 1;
                    continue;
                }
            };
            if set || unset {
                if oflag {
                    self.set_option(n, set);
                } else {
                    if matches!(n.as_str(), "login_shell" | "restricted_shell") {
                        continue;
                    }
                    self.shopts.set(n, set);
                    if set && n.starts_with("compat") {
                        for other in [
                            "compat31", "compat32", "compat40", "compat41", "compat42", "compat43",
                            "compat44",
                        ] {
                            if other != n {
                                self.shopts.set(other, false);
                            }
                        }
                    }
                }
                continue;
            }
            if !cur {
                status = 1;
            }
            if quiet {
                continue;
            }
            if print {
                if oflag {
                    out.push_str(&format!("set {}o {}\n", if cur { '-' } else { '+' }, n));
                } else {
                    out.push_str(&format!("shopt {} {}\n", if cur { "-s" } else { "-u" }, n));
                }
            } else {
                out.push_str(&format!("{:<15}\t{}\n", n, if cur { "on" } else { "off" }));
            }
        }
        if !out.is_empty() {
            self.out(&out);
        }
        Ok(status)
    }

    // ----- getopts --------------------------------------------------------------------------------

    pub fn bi_getopts(&mut self, args: &[String]) -> R<i32> {
        if args.len() < 2 {
            self.print_usage("getopts");
            return Ok(2);
        }
        let optstring: Vec<char> = args[0].chars().collect();
        let name = args[1].clone();
        if !is_name(&name) {
            self.builtin_msg("getopts", &format!("`{}': not a valid identifier", name));
            return Ok(1);
        }
        let list: Vec<String> = if args.len() > 2 {
            args[2..].to_vec()
        } else {
            self.args.clone()
        };
        let silent = optstring.first() == Some(&':');
        let opterr = self.var_str_plain("OPTERR").is_none_or(|v| v.trim() != "0");
        let optind: usize = self
            .var_str_plain("OPTIND")
            .and_then(|s| s.trim().parse::<i64>().ok())
            .filter(|n| *n >= 1)
            .unwrap_or(1) as usize;
        let mut pos = self.getopts_pos;
        let end = |sh: &mut Shell, optind: usize| -> R<i32> {
            sh.set_raw("OPTIND", &optind.to_string());
            sh.getopts_pos = 0;
            sh.assign_var(&name, None, "?".to_string(), false)?;
            Ok(1)
        };
        if optind > list.len() {
            return end(self, optind);
        }
        let arg: Vec<char> = list[optind - 1].chars().collect();
        if pos == 0 || pos >= arg.len() {
            if list[optind - 1] == "--" {
                return end(self, optind + 1);
            }
            if arg.len() < 2 || arg[0] != '-' {
                return end(self, optind);
            }
            pos = 1;
        }
        let c = arg[pos];
        pos += 1;
        let last = pos >= arg.len();
        let mut next_ind = optind;
        let spec_pos = if c == ':' {
            None
        } else {
            optstring
                .iter()
                .skip(if silent { 1 } else { 0 })
                .position(|x| *x == c)
        };
        let mut result_name = c.to_string();
        let mut optarg: Option<String> = None;
        match spec_pos {
            None => {
                if last {
                    next_ind = optind + 1;
                    pos = 0;
                }
                result_name = "?".to_string();
                if silent {
                    optarg = Some(c.to_string());
                } else if opterr {
                    let m = format!("{}: illegal option -- {}\n", self.arg0, c);
                    self.err(&m);
                }
            }
            Some(k) => {
                let takes = optstring.get(k + 1 + if silent { 1 } else { 0 }) == Some(&':');
                if takes {
                    if !last {
                        optarg = Some(arg[pos..].iter().collect());
                        next_ind = optind + 1;
                        pos = 0;
                    } else if optind < list.len() {
                        optarg = Some(list[optind].clone());
                        next_ind = optind + 2;
                        pos = 0;
                    } else {
                        next_ind = optind + 1;
                        pos = 0;
                        if silent {
                            result_name = ":".to_string();
                            optarg = Some(c.to_string());
                        } else {
                            result_name = "?".to_string();
                            if opterr {
                                let m = format!(
                                    "{}: option requires an argument -- {}\n",
                                    self.arg0, c
                                );
                                self.err(&m);
                            }
                        }
                    }
                } else if last {
                    next_ind = optind + 1;
                    pos = 0;
                }
            }
        }
        self.getopts_pos = pos;
        self.set_raw("OPTIND", &next_ind.to_string());
        match optarg {
            Some(v) => self.set_raw("OPTARG", &v),
            None => {
                self.vars.unset("OPTARG");
            }
        }
        self.assign_var(&name, None, result_name, false)?;
        Ok(0)
    }
}

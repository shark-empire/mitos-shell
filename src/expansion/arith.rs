//! Arithmetic evaluation: `$((...))`, `((...))`, `let`, array subscripts.

use crate::shell::vars::Key;
use crate::shell::{Ctl, Shell, R};

type AR<T> = Result<T, (String, usize)>;

struct Ev<'a> {
    sh: &'a mut Shell,
    c: Vec<char>,
    p: usize,
    /// Evaluation is skipped (the unselected side of `&&`, `||`, `?:`).
    skip: u32,
    depth: u32,
}

fn digit_val(c: char) -> Option<u32> {
    match c {
        '0'..='9' => Some(c as u32 - '0' as u32),
        'a'..='z' => Some(c as u32 - 'a' as u32 + 10),
        'A'..='Z' => Some(c as u32 - 'A' as u32 + 36),
        '@' => Some(62),
        '_' => Some(63),
        _ => None,
    }
}

impl<'a> Ev<'a> {
    fn ws(&mut self) {
        while self.p < self.c.len() && self.c[self.p].is_whitespace() {
            self.p += 1;
        }
    }
    fn peek(&self) -> Option<char> {
        self.c.get(self.p).copied()
    }
    fn at(&self, s: &str) -> bool {
        let n = s.chars().count();
        self.c.len() >= self.p + n && self.c[self.p..self.p + n].iter().copied().eq(s.chars())
    }
    fn eat(&mut self, s: &str) -> bool {
        self.ws();
        if self.at(s) {
            self.p += s.chars().count();
            true
        } else {
            false
        }
    }
    /// An operator that is not the prefix of a longer one.
    fn eat_op(&mut self, s: &str, not_followed: &[char]) -> bool {
        self.ws();
        if !self.at(s) {
            return false;
        }
        let after = self.c.get(self.p + s.chars().count()).copied();
        if let Some(a) = after {
            if not_followed.contains(&a) {
                return false;
            }
        }
        self.p += s.chars().count();
        true
    }
    fn rest(&self, from: usize) -> String {
        let mut i = from;
        while i < self.c.len() && self.c[i].is_whitespace() {
            i += 1;
        }
        self.c[i.min(self.c.len())..].iter().collect()
    }
    fn err<T>(&self, msg: &str, at: usize) -> AR<T> {
        Err((msg.to_string(), at))
    }

    fn comma(&mut self) -> AR<i64> {
        let mut v = self.assign()?;
        while self.eat(",") {
            v = self.assign()?;
        }
        Ok(v)
    }

    fn parse_lvalue(&mut self) -> Option<(String, Option<String>)> {
        self.ws();
        let start = self.p;
        let c = self.peek()?;
        if !(c == '_' || c.is_ascii_alphabetic()) {
            return None;
        }
        let mut name = String::new();
        while let Some(ch) = self.peek() {
            if ch == '_' || ch.is_ascii_alphanumeric() {
                name.push(ch);
                self.p += 1;
            } else {
                break;
            }
        }
        if self.peek() == Some('[') {
            let mut depth = 0;
            let mut sub = String::new();
            let mut i = self.p;
            while i < self.c.len() {
                let ch = self.c[i];
                if ch == '[' {
                    depth += 1;
                    if depth > 1 {
                        sub.push(ch);
                    }
                } else if ch == ']' {
                    depth -= 1;
                    if depth == 0 {
                        self.p = i + 1;
                        return Some((name, Some(sub)));
                    }
                    sub.push(ch);
                } else {
                    sub.push(ch);
                }
                i += 1;
            }
            self.p = start;
            return None;
        }
        Some((name, None))
    }

    fn lvalue_key(&mut self, name: &str, sub: &Option<String>) -> AR<Option<Key>> {
        match sub {
            None => Ok(None),
            Some(s) => {
                let assoc = self.sh.vars.get(name).is_some_and(|v| v.is_assoc());
                if assoc {
                    Ok(Some(Key::Str(s.clone())))
                } else {
                    let v = self.sub_eval(s)?;
                    Ok(Some(Key::Idx(v)))
                }
            }
        }
    }

    fn sub_eval(&mut self, text: &str) -> AR<i64> {
        if self.depth > 64 {
            return Err(("expression recursion level exceeded".to_string(), self.p));
        }
        let mut sub = Ev {
            sh: &mut *self.sh,
            c: text.chars().collect(),
            p: 0,
            skip: self.skip,
            depth: self.depth + 1,
        };
        sub.ws();
        if sub.p >= sub.c.len() {
            return Ok(0);
        }
        let v = sub.comma();
        match v {
            Ok(v) => {
                sub.ws();
                if sub.p < sub.c.len() {
                    let tok = sub.rest(sub.p);
                    return Err((
                        format!("syntax error in expression (error token is \"{}\")", tok),
                        usize::MAX,
                    ));
                }
                Ok(v)
            }
            Err((m, at)) => {
                if at == usize::MAX {
                    Err((m, at))
                } else {
                    let tok = sub.rest(at);
                    Err((format!("{} (error token is \"{}\")", m, tok), usize::MAX))
                }
            }
        }
    }

    fn get(&mut self, name: &str, key: &Option<Key>) -> AR<i64> {
        let text = match key {
            None => self.sh.var_str(name),
            Some(k) => {
                let n = name.to_string();
                self.sh.read_elem(&n, k)
            }
        };
        match text {
            None => {
                if self.sh.opts.nounset && self.skip == 0 {
                    return Err((format!("{}: unbound variable", name), usize::MAX));
                }
                Ok(0)
            }
            Some(t) => {
                let t = t.trim();
                if t.is_empty() {
                    return Ok(0);
                }
                if let Ok(n) = t.parse::<i64>() {
                    return Ok(n);
                }
                self.sub_eval(t)
            }
        }
    }

    fn set(&mut self, name: &str, key: Option<Key>, v: i64) -> AR<()> {
        if self.skip > 0 {
            return Ok(());
        }
        match self.sh.assign_var(name, key, v.to_string(), false) {
            Ok(true) => Ok(()),
            Ok(false) => Err((String::new(), usize::MAX)),
            Err(_) => Err((String::new(), usize::MAX)),
        }
    }

    fn assign(&mut self) -> AR<i64> {
        let save = self.p;
        if let Some((name, sub)) = self.parse_lvalue() {
            self.ws();
            const OPS: &[&str] = &[
                "<<=", ">>=", "+=", "-=", "*=", "/=", "%=", "&=", "^=", "|=", "=",
            ];
            for op in OPS {
                if self.at(op) {
                    // `==` is a comparison
                    if *op == "=" && self.c.get(self.p + 1) == Some(&'=') {
                        break;
                    }
                    self.p += op.chars().count();
                    let key = self.lvalue_key(&name, &sub)?;
                    let rhs_at = self.p;
                    let rhs = self.assign()?;
                    let v = if *op == "=" {
                        rhs
                    } else {
                        let cur = self.get(&name, &key)?;
                        self.binop(&op[..op.len() - 1], cur, rhs, rhs_at)?
                    };
                    self.set(&name, key, v)?;
                    return Ok(v);
                }
            }
        }
        self.p = save;
        self.ternary()
    }

    fn binop(&mut self, op: &str, a: i64, b: i64, at: usize) -> AR<i64> {
        Ok(match op {
            "+" => a.wrapping_add(b),
            "-" => a.wrapping_sub(b),
            "*" => a.wrapping_mul(b),
            "/" | "%" => {
                if b == 0 {
                    if self.skip > 0 {
                        return Ok(0);
                    }
                    return self.err("division by 0", at);
                }
                if op == "/" {
                    a.wrapping_div(b)
                } else {
                    a.wrapping_rem(b)
                }
            }
            "<<" => a.wrapping_shl((b & 63) as u32),
            ">>" => a.wrapping_shr((b & 63) as u32),
            "&" => a & b,
            "^" => a ^ b,
            "|" => a | b,
            _ => return self.err("syntax error: operand expected", at),
        })
    }

    fn ternary(&mut self) -> AR<i64> {
        let cond = self.lor()?;
        if self.eat_op("?", &[]) {
            let take_first = cond != 0;
            if !take_first {
                self.skip += 1;
            }
            let a = self.assign()?;
            if !take_first {
                self.skip -= 1;
            }
            self.ws();
            if !self.eat(":") {
                return self.err("expression expected", self.p);
            }
            if take_first {
                self.skip += 1;
            }
            let b = self.assign()?;
            if take_first {
                self.skip -= 1;
            }
            return Ok(if take_first { a } else { b });
        }
        Ok(cond)
    }

    fn lor(&mut self) -> AR<i64> {
        let mut v = self.land()?;
        while self.eat("||") {
            if v != 0 {
                self.skip += 1;
            }
            let r = self.land();
            if v != 0 {
                self.skip -= 1;
            }
            let r = r?;
            v = ((v != 0) || (r != 0)) as i64;
        }
        Ok(v)
    }

    fn land(&mut self) -> AR<i64> {
        let mut v = self.bor()?;
        while self.eat("&&") {
            if v == 0 {
                self.skip += 1;
            }
            let r = self.bor();
            if v == 0 {
                self.skip -= 1;
            }
            let r = r?;
            v = ((v != 0) && (r != 0)) as i64;
        }
        Ok(v)
    }

    fn bor(&mut self) -> AR<i64> {
        let mut v = self.bxor()?;
        while self.eat_op("|", &['|', '=']) {
            let r = self.bxor()?;
            v |= r;
        }
        Ok(v)
    }

    fn bxor(&mut self) -> AR<i64> {
        let mut v = self.band()?;
        while self.eat_op("^", &['=']) {
            let r = self.band()?;
            v ^= r;
        }
        Ok(v)
    }

    fn band(&mut self) -> AR<i64> {
        let mut v = self.equality()?;
        while self.eat_op("&", &['&', '=']) {
            let r = self.equality()?;
            v &= r;
        }
        Ok(v)
    }

    fn equality(&mut self) -> AR<i64> {
        let mut v = self.relational()?;
        loop {
            if self.eat("==") {
                let r = self.relational()?;
                v = (v == r) as i64;
            } else if self.eat("!=") {
                let r = self.relational()?;
                v = (v != r) as i64;
            } else {
                return Ok(v);
            }
        }
    }

    fn relational(&mut self) -> AR<i64> {
        let mut v = self.shift()?;
        loop {
            self.ws();
            if self.at("<=") {
                self.p += 2;
                let r = self.shift()?;
                v = (v <= r) as i64;
            } else if self.at(">=") {
                self.p += 2;
                let r = self.shift()?;
                v = (v >= r) as i64;
            } else if self.at("<") && !self.at("<<") {
                self.p += 1;
                let r = self.shift()?;
                v = (v < r) as i64;
            } else if self.at(">") && !self.at(">>") {
                self.p += 1;
                let r = self.shift()?;
                v = (v > r) as i64;
            } else {
                return Ok(v);
            }
        }
    }

    fn shift(&mut self) -> AR<i64> {
        let mut v = self.additive()?;
        loop {
            self.ws();
            if self.at("<<") && self.c.get(self.p + 2) != Some(&'=') {
                self.p += 2;
                let at = self.p;
                let r = self.additive()?;
                v = self.binop("<<", v, r, at)?;
            } else if self.at(">>") && self.c.get(self.p + 2) != Some(&'=') {
                self.p += 2;
                let at = self.p;
                let r = self.additive()?;
                v = self.binop(">>", v, r, at)?;
            } else {
                return Ok(v);
            }
        }
    }

    fn additive(&mut self) -> AR<i64> {
        let mut v = self.multiplicative()?;
        loop {
            self.ws();
            if self.at("+") && !self.at("++") && self.c.get(self.p + 1) != Some(&'=') {
                self.p += 1;
                let r = self.multiplicative()?;
                v = v.wrapping_add(r);
            } else if self.at("-") && !self.at("--") && self.c.get(self.p + 1) != Some(&'=') {
                self.p += 1;
                let r = self.multiplicative()?;
                v = v.wrapping_sub(r);
            } else if (self.at("++") || self.at("--")) && false {
                unreachable!()
            } else {
                return Ok(v);
            }
        }
    }

    fn multiplicative(&mut self) -> AR<i64> {
        let mut v = self.power()?;
        loop {
            self.ws();
            let op = if self.at("*") && !self.at("**") && self.c.get(self.p + 1) != Some(&'=') {
                "*"
            } else if self.at("/") && self.c.get(self.p + 1) != Some(&'=') {
                "/"
            } else if self.at("%") && self.c.get(self.p + 1) != Some(&'=') {
                "%"
            } else {
                return Ok(v);
            };
            self.p += 1;
            self.ws();
            let at = self.p;
            let r = self.power()?;
            v = self.binop(op, v, r, at)?;
        }
    }

    fn power(&mut self) -> AR<i64> {
        let base = self.unary()?;
        self.ws();
        if self.at("**") && self.c.get(self.p + 2) != Some(&'=') {
            self.p += 2;
            let at = self.p;
            let exp = self.power()?;
            if exp < 0 {
                if self.skip > 0 {
                    return Ok(0);
                }
                return self.err("exponent less than 0", at);
            }
            let mut r: i64 = 1;
            let mut b = base;
            let mut e = exp as u64;
            while e > 0 {
                if e & 1 == 1 {
                    r = r.wrapping_mul(b);
                }
                b = b.wrapping_mul(b);
                e >>= 1;
            }
            return Ok(r);
        }
        Ok(base)
    }

    fn unary(&mut self) -> AR<i64> {
        self.ws();
        if self.at("++") || self.at("--") {
            let inc = self.at("++");
            let save = self.p;
            self.p += 2;
            if let Some((name, sub)) = self.parse_lvalue() {
                let key = self.lvalue_key(&name, &sub)?;
                let cur = self.get(&name, &key)?;
                let v = if inc {
                    cur.wrapping_add(1)
                } else {
                    cur.wrapping_sub(1)
                };
                self.set(&name, key, v)?;
                return Ok(v);
            }
            self.p = save;
            return self.err("syntax error: operand expected", save);
        }
        match self.peek() {
            Some('!') if !self.at("!=") => {
                self.p += 1;
                let v = self.unary()?;
                Ok((v == 0) as i64)
            }
            Some('~') => {
                self.p += 1;
                let v = self.unary()?;
                Ok(!v)
            }
            Some('-') => {
                self.p += 1;
                let v = self.unary()?;
                Ok(v.wrapping_neg())
            }
            Some('+') => {
                self.p += 1;
                self.unary()
            }
            _ => self.postfix(),
        }
    }

    fn postfix(&mut self) -> AR<i64> {
        self.ws();
        let save = self.p;
        if let Some((name, sub)) = self.parse_lvalue() {
            self.ws();
            if self.at("++") || self.at("--") {
                let inc = self.at("++");
                self.p += 2;
                let key = self.lvalue_key(&name, &sub)?;
                let cur = self.get(&name, &key)?;
                let v = if inc {
                    cur.wrapping_add(1)
                } else {
                    cur.wrapping_sub(1)
                };
                self.set(&name, key, v)?;
                return Ok(cur);
            }
            let key = self.lvalue_key(&name, &sub)?;
            return self.get(&name, &key);
        }
        self.p = save;
        self.primary()
    }

    fn primary(&mut self) -> AR<i64> {
        self.ws();
        let start = self.p;
        let Some(c) = self.peek() else {
            return self.err("syntax error: operand expected", start);
        };
        if c == '(' {
            self.p += 1;
            let v = self.comma()?;
            self.ws();
            if !self.eat(")") {
                return self.err("missing `)'", self.p);
            }
            return Ok(v);
        }
        if c.is_ascii_digit() {
            return self.number();
        }
        self.err("syntax error: operand expected", start)
    }

    fn number(&mut self) -> AR<i64> {
        let start = self.p;
        let mut tok = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '@' || ch == '#' {
                tok.push(ch);
                self.p += 1;
            } else {
                break;
            }
        }
        let bad = |this: &Self, msg: &str| -> AR<i64> { this.err(msg, start) };
        let (base, digits): (u32, &str) =
            if let Some(h) = tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
                (16, h)
            } else if let Some(i) = tok.find('#') {
                match tok[..i].parse::<u32>() {
                    Ok(b) if (2..=64).contains(&b) => (b, &tok[i + 1..]),
                    _ => return bad(self, "invalid arithmetic base"),
                }
            } else if tok.len() > 1 && tok.starts_with('0') {
                (8, &tok[1..])
            } else {
                (10, &tok[..])
            };
        if digits.is_empty() {
            return bad(self, "invalid number");
        }
        let mut v: i64 = 0;
        for ch in digits.chars() {
            let d = match digit_val(ch) {
                Some(d) if base <= 36 && (ch.is_ascii_alphabetic() || ch.is_ascii_digit()) => {
                    // for bases up to 36 letters are case-insensitive
                    if ch.is_ascii_uppercase() {
                        d - 26
                    } else {
                        d
                    }
                }
                Some(d) if base > 36 => d,
                _ => return bad(self, "value too great for base"),
            };
            if d >= base {
                return bad(self, "value too great for base");
            }
            v = v.wrapping_mul(base as i64).wrapping_add(d as i64);
        }
        Ok(v)
    }
}

impl Shell {
    /// Evaluates an expression; errors are reported and `Err` is returned only for those.
    pub fn eval_arith_soft(&mut self, expr: &str, label: &str) -> Result<i64, ()> {
        let text = expr.trim();
        if text.is_empty() {
            return Ok(0);
        }
        let chars: Vec<char> = text.chars().collect();
        let mut ev = Ev {
            sh: self,
            c: chars,
            p: 0,
            skip: 0,
            depth: 0,
        };
        let res = ev.comma().and_then(|v| {
            ev.ws();
            if ev.p < ev.c.len() {
                let tok = ev.rest(ev.p);
                Err((
                    format!("syntax error in expression (error token is \"{}\")", tok),
                    usize::MAX,
                ))
            } else {
                Ok(v)
            }
        });
        match res {
            Ok(v) => Ok(v),
            Err((msg, at)) => {
                let full = if at == usize::MAX {
                    msg
                } else {
                    let tok = ev.rest(at);
                    format!("{} (error token is \"{}\")", msg, tok)
                };
                if !full.is_empty() {
                    let line = if label.is_empty() {
                        format!("{}: {}", text, full)
                    } else {
                        format!("{}: {}: {}", label, text, full)
                    };
                    self.msg(&line);
                }
                Err(())
            }
        }
    }

    /// Evaluates an expression for an expansion; an error aborts the command.
    pub fn eval_arith(&mut self, expr: &str) -> R<i64> {
        match self.eval_arith_soft(expr, "") {
            Ok(v) => Ok(v),
            Err(()) => {
                self.status = 1;
                Err(Ctl::Abort)
            }
        }
    }
}

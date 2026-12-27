//! The `printf` built-in, formatting numbers with the precision of the C library bash uses
//! (`long double` for floating point) and sizing fields in bytes, as bash does.

use super::declare::split_subscript;
use super::*;
use crate::ldouble::{Kind, Ld, Range};

/// Flags, width and precision of one conversion.
#[derive(Clone, Copy, Default)]
struct Spec {
    minus: bool,
    plus: bool,
    space: bool,
    alt: bool,
    zero: bool,
    width: usize,
    prec: Option<usize>,
}

/// What reading a numeric argument found.
#[derive(Clone, Copy, PartialEq, Debug)]
enum NumErr {
    None,
    /// Not (entirely) a number; the text says which kind of complaint to make.
    Invalid,
    /// The value did not fit and was clamped.
    Range,
}

/// `strtoimax`-like scan with base detection (`0x`, `0b`, leading `0` for octal).
/// Returns the magnitude with its sign, whether it overflowed, and the number of bytes used.
fn scan_int(s: &[u8]) -> (bool, u128, bool, usize) {
    let mut i = 0;
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let mut neg = false;
    if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        neg = s[i] == b'-';
        i += 1;
    }
    let mut base = 10u32;
    let digit_start;
    if i + 1 < s.len()
        && s[i] == b'0'
        && (s[i + 1] == b'x' || s[i + 1] == b'X')
        && s.get(i + 2)
            .is_some_and(|c| (*c as char).is_ascii_hexdigit())
    {
        base = 16;
        digit_start = i + 2;
    } else if i + 1 < s.len()
        && s[i] == b'0'
        && (s[i + 1] == b'b' || s[i + 1] == b'B')
        && s.get(i + 2).is_some_and(|c| *c == b'0' || *c == b'1')
    {
        base = 2;
        digit_start = i + 2;
    } else if i < s.len() && s[i] == b'0' {
        base = 8;
        digit_start = i;
    } else {
        digit_start = i;
    }
    let mut j = digit_start;
    let mut val: u128 = 0;
    let mut over = false;
    while j < s.len() {
        let d = match (s[j] as char).to_digit(base) {
            Some(d) => d as u128,
            None => break,
        };
        if !over {
            val = val * base as u128 + d;
            if val > u64::MAX as u128 {
                over = true;
            }
        }
        j += 1;
    }
    if j == digit_start && !(base == 8 && digit_start < s.len() && s[digit_start] == b'0') {
        // nothing converted: the whole string is unused
        if base == 8 || j == digit_start {
            return (false, 0, false, 0);
        }
    }
    (neg, val, over, j)
}

fn invalid_number_text(arg: &str) -> &'static str {
    let b = arg.as_bytes();
    if b.len() >= 2 && b[0] == b'0' && (b[1] == b'x' || b[1] == b'X') {
        "invalid hex number"
    } else if b.len() >= 2 && b[0] == b'0' && b[1].is_ascii_digit() {
        "invalid octal number"
    } else {
        "invalid number"
    }
}

/// Pads `body` to the field width. `zero_at` is the number of leading bytes (sign, `0x`) that stay
/// in front of zero padding.
fn pad_field(out: &mut Vec<u8>, body: &[u8], spec: &Spec, zero_ok: bool, zero_at: usize) {
    if body.len() >= spec.width {
        out.extend_from_slice(body);
        return;
    }
    let fill = spec.width - body.len();
    if spec.minus {
        out.extend_from_slice(body);
        out.extend(std::iter::repeat_n(b' ', fill));
    } else if spec.zero && zero_ok {
        out.extend_from_slice(&body[..zero_at]);
        out.extend(std::iter::repeat_n(b'0', fill));
        out.extend_from_slice(&body[zero_at..]);
    } else {
        out.extend(std::iter::repeat_n(b' ', fill));
        out.extend_from_slice(body);
    }
}

/// An integer conversion. `digits` is the magnitude in the conversion's base.
fn fmt_integer(neg: bool, digits: String, conv: char, spec: &Spec, is_zero: bool) -> Vec<u8> {
    let signed = matches!(conv, 'd' | 'i');
    let mut digits = digits;
    if spec.prec == Some(0) && is_zero {
        digits.clear();
    }
    if let Some(p) = spec.prec {
        while digits.len() < p {
            digits.insert(0, '0');
        }
    }
    let mut prefix = String::new();
    if signed {
        if neg {
            prefix.push('-');
        } else if spec.plus {
            prefix.push('+');
        } else if spec.space {
            prefix.push(' ');
        }
    }
    if spec.alt {
        match conv {
            'x' if !is_zero => prefix.push_str("0x"),
            'X' if !is_zero => prefix.push_str("0X"),
            'o' if !digits.starts_with('0') => {
                digits.insert(0, '0');
            }
            _ => {}
        }
    }
    let mut body = Vec::new();
    body.extend_from_slice(prefix.as_bytes());
    body.extend_from_slice(digits.as_bytes());
    let mut out = Vec::new();
    pad_field(&mut out, &body, spec, spec.prec.is_none(), prefix.len());
    out
}

fn sign_prefix(neg: bool, spec: &Spec) -> &'static str {
    if neg {
        "-"
    } else if spec.plus {
        "+"
    } else if spec.space {
        " "
    } else {
        ""
    }
}

fn strip_zeros(s: &str) -> String {
    if s.contains('.') {
        let t = s.trim_end_matches('0');
        t.trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

/// `d.ddd` plus a two-digit-or-more exponent.
fn exp_style(v: &Ld, prec: usize, upper: bool, alt: bool) -> String {
    let (digits, e) = v.significant(prec + 1);
    let mut s = String::new();
    s.push_str(&digits[..1]);
    if prec > 0 || alt {
        s.push('.');
    }
    s.push_str(&digits[1..]);
    s.push(if upper { 'E' } else { 'e' });
    s.push(if e < 0 { '-' } else { '+' });
    s.push_str(&format!("{:02}", e.abs()));
    s
}

/// `%a` of an extended-precision value (x87 layout: the first hex digit is 8..f).
fn hex_float(v: &Ld, prec: Option<usize>, upper: bool, alt: bool) -> String {
    let (mut lead, frac_bits, mut e2): (u64, u64, i64);
    if v.kind == Kind::Zero {
        lead = 0;
        frac_bits = 0;
        e2 = 0;
    } else {
        lead = v.mant >> 60;
        frac_bits = v.mant & ((1u64 << 60) - 1);
        e2 = v.exp as i64 + 63 - 3;
    }
    let mut digits: String;
    match prec {
        Some(p) if p < 15 => {
            // round the 60 fraction bits to p hex digits (ties to even)
            let drop = 60 - 4 * p as u32;
            let kept = if p == 0 { 0 } else { frac_bits >> drop };
            let rem_mask = if drop >= 64 {
                u64::MAX
            } else {
                (1u64 << drop) - 1
            };
            let rem = frac_bits & rem_mask;
            let half = 1u64 << (drop - 1);
            let mut kept = kept;
            let last_odd = if p == 0 { lead & 1 == 1 } else { kept & 1 == 1 };
            if rem > half || (rem == half && last_odd) {
                kept += 1;
                if p == 0 || kept >> (4 * p as u32) != 0 {
                    // carry into the leading digit
                    kept &= if p == 0 {
                        0
                    } else {
                        (1u64 << (4 * p as u32)) - 1
                    };
                    lead += 1;
                    if lead >= 16 {
                        lead = 1;
                        e2 += 4;
                    }
                }
            }
            digits = if p == 0 {
                String::new()
            } else {
                format!("{:0width$x}", kept, width = p)
            };
        }
        Some(p) => {
            digits = format!("{:015x}", frac_bits);
            while digits.len() < p {
                digits.push('0');
            }
        }
        None => {
            digits = format!("{:015x}", frac_bits)
                .trim_end_matches('0')
                .to_string();
        }
    }
    let mut s = format!("0x{:x}", lead);
    if !digits.is_empty() || alt {
        s.push('.');
    }
    s.push_str(&digits);
    s.push('p');
    s.push(if e2 < 0 { '-' } else { '+' });
    s.push_str(&e2.abs().to_string());
    if upper {
        s = s.to_uppercase();
    }
    s
}

/// A floating-point conversion of `v` (`conv` is one of `fFeEgGaA`).
fn fmt_float(v: &Ld, conv: char, spec: &Spec) -> Vec<u8> {
    let upper = conv.is_ascii_uppercase();
    let neg = v.neg;
    let mut body = String::new();
    let mut zero_ok = true;
    match v.kind {
        Kind::Inf | Kind::Nan => {
            zero_ok = false;
            let t = if v.kind == Kind::Inf { "inf" } else { "nan" };
            body.push_str(sign_prefix(neg, spec));
            body.push_str(&if upper {
                t.to_uppercase()
            } else {
                t.to_string()
            });
        }
        _ => {
            body.push_str(sign_prefix(neg, spec));
            let text = match conv.to_ascii_lowercase() {
                'f' => {
                    let mut t = v.fixed(spec.prec.unwrap_or(6));
                    if spec.alt && spec.prec == Some(0) {
                        t.push('.');
                    }
                    t
                }
                'e' => exp_style(v, spec.prec.unwrap_or(6), upper, spec.alt),
                'g' => {
                    let p = match spec.prec {
                        Some(0) => 1,
                        Some(p) => p,
                        None => 6,
                    };
                    let (digits, x) = v.significant(p);
                    // glibc quirk: with `#`, a value that rounds up from the fixed style to a
                    // power of ten with `p` digits comes out as `1.e+NN`, without the zeros
                    let carried = spec.alt
                        && x as i64 == p as i64
                        && digits.as_bytes()[0] == b'1'
                        && digits[1..].bytes().all(|b| b == b'0')
                        && v.significant(80).1 < x;
                    let mut t = if carried {
                        format!("1.{}{:02}", if upper { "E+" } else { "e+" }, x)
                    } else if (x as i64) < p as i64 && x >= -4 {
                        let mut t = v.fixed((p as i64 - 1 - x as i64) as usize);
                        if spec.alt && !t.contains('.') {
                            t.push('.');
                        }
                        t
                    } else {
                        exp_style(v, p - 1, upper, spec.alt)
                    };
                    if !spec.alt {
                        if let Some(epos) = t.find(['e', 'E']) {
                            let (m, e) = t.split_at(epos);
                            t = format!("{}{}", strip_zeros(m), e);
                        } else {
                            t = strip_zeros(&t);
                        }
                    }
                    t
                }
                _ => hex_float(v, spec.prec, upper, spec.alt),
            };
            body.push_str(&text);
        }
    }
    let zero_at = if conv.eq_ignore_ascii_case(&'a') && v.kind != Kind::Inf && v.kind != Kind::Nan {
        sign_prefix(neg, spec).len() + 2
    } else {
        sign_prefix(neg, spec).len()
    };
    let mut out = Vec::new();
    pad_field(&mut out, body.as_bytes(), spec, zero_ok, zero_at);
    out
}

/// What `tescape` gave for one escape: the bytes and how many input bytes it used.
struct Esc {
    bytes: Vec<u8>,
    used: usize,
    /// `\c` in a `%b` argument.
    stop: bool,
}

/// Decodes the escape that starts right after a backslash (`s[0]` is the character after it).
/// `in_b` is true for `%b` arguments, where `\0` takes up to three more octal digits and `\c`
/// ends the output.
fn escape(sh: &mut Shell, s: &[u8], in_b: bool) -> Esc {
    let Some(&c) = s.first() else {
        return Esc {
            bytes: vec![b'\\'],
            used: 0,
            stop: false,
        };
    };
    let one = |b: u8| Esc {
        bytes: vec![b],
        used: 1,
        stop: false,
    };
    match c {
        b'\\' => one(b'\\'),
        b'a' => one(7),
        b'b' => one(8),
        b'e' | b'E' => one(27),
        b'f' => one(12),
        b'n' => one(b'\n'),
        b'r' => one(b'\r'),
        b't' => one(b'\t'),
        b'v' => one(11),
        b'c' if in_b => Esc {
            bytes: Vec::new(),
            used: 1,
            stop: true,
        },
        b'0'..=b'7' => {
            let mut v = (c - b'0') as u32;
            let mut i = 1;
            let max = 2 + if c == b'0' && in_b { 1 } else { 0 };
            let mut n = 0;
            while n < max && i < s.len() && (b'0'..=b'7').contains(&s[i]) {
                v = v * 8 + (s[i] - b'0') as u32;
                i += 1;
                n += 1;
            }
            Esc {
                bytes: vec![(v & 0xff) as u8],
                used: i,
                stop: false,
            }
        }
        b'x' => {
            let mut v = 0u32;
            let mut i = 1;
            while i < s.len() && i <= 2 && (s[i] as char).is_ascii_hexdigit() {
                v = v * 16 + (s[i] as char).to_digit(16).unwrap();
                i += 1;
            }
            if i == 1 {
                sh.builtin_msg("printf", "missing hex digit for \\x");
                return Esc {
                    bytes: vec![b'\\'],
                    used: 0,
                    stop: false,
                };
            }
            Esc {
                bytes: vec![(v & 0xff) as u8],
                used: i,
                stop: false,
            }
        }
        b'u' | b'U' => {
            let max = if c == b'u' { 4 } else { 8 };
            let mut v = 0u32;
            let mut i = 1;
            while i < s.len() && i <= max && (s[i] as char).is_ascii_hexdigit() {
                v = v
                    .wrapping_mul(16)
                    .wrapping_add((s[i] as char).to_digit(16).unwrap());
                i += 1;
            }
            if i == 1 {
                sh.builtin_msg(
                    "printf",
                    &format!("missing unicode digit for \\{}", c as char),
                );
                return Esc {
                    bytes: vec![b'\\'],
                    used: 0,
                    stop: false,
                };
            }
            if v <= 0x7f {
                return Esc {
                    bytes: vec![v as u8],
                    used: i,
                    stop: false,
                };
            }
            match char::from_u32(v) {
                Some(ch) if sys::utf8_locale() => {
                    let mut buf = [0u8; 4];
                    Esc {
                        bytes: ch.encode_utf8(&mut buf).as_bytes().to_vec(),
                        used: i,
                        stop: false,
                    }
                }
                _ => {
                    // no way to write it in this locale: keep the text
                    let mut t = vec![b'\\', c];
                    t.extend_from_slice(&s[1..i]);
                    Esc {
                        bytes: t,
                        used: i,
                        stop: false,
                    }
                }
            }
        }
        _ => Esc {
            bytes: vec![b'\\'],
            used: 0,
            stop: false,
        },
    }
}

/// `%b`: the argument with backslash escapes expanded; the flag says `\c` was seen.
fn expand_b(sh: &mut Shell, s: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && i + 1 < s.len() {
            let e = escape(sh, &s[i + 1..], true);
            if e.stop {
                return (out, true);
            }
            if e.used == 0 {
                // not an escape: both characters stay
                out.push(b'\\');
                i += 1;
                continue;
            }
            out.extend_from_slice(&e.bytes);
            i += 1 + e.used;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    (out, false)
}

/// The state of one `printf` call.
struct Run<'a> {
    sh: &'a mut Shell,
    args: &'a [String],
    next: usize,
    out: Vec<u8>,
    status: i32,
    /// Output ends here (`\c` in `%b`, or an error in the format).
    stopped: bool,
}

impl<'a> Run<'a> {
    fn take_arg(&mut self) -> Option<&'a str> {
        let a = self.args.get(self.next)?;
        self.next += 1;
        Some(a.as_str())
    }

    fn complain(&mut self, text: &str) {
        self.sh.builtin_msg("printf", text);
    }

    fn invalid(&mut self, arg: &str) {
        let msg = format!("{}: {}", arg, invalid_number_text(arg));
        self.complain(&msg);
        self.status = 1;
    }

    fn range_warning(&mut self, arg: &str) {
        self.complain(&format!("warning: {}: Numerical result out of range", arg));
    }

    /// A character constant (`'a`): the code of the character after the quote.
    fn char_code(arg: &str) -> Option<i128> {
        let b = arg.as_bytes();
        if !b.is_empty() && (b[0] == b'\'' || b[0] == b'"') {
            let rest = &arg[1..];
            let code = match rest.chars().next() {
                None => 0,
                Some(c) if crate::bytes::is_raw(c) => crate::bytes::raw_byte(c) as i128,
                Some(c) if sys::utf8_locale() => c as i128,
                Some(c) => {
                    let mut buf = [0u8; 4];
                    c.encode_utf8(&mut buf).as_bytes()[0] as i128
                }
            };
            return Some(code);
        }
        None
    }

    /// A signed integer argument (0 when there is none).
    fn get_int(&mut self) -> i64 {
        let Some(arg) = self.take_arg() else { return 0 };
        if arg.is_empty() {
            return 0;
        }
        if let Some(c) = Self::char_code(arg) {
            return c as i64;
        }
        let (neg, mag, over, used) = scan_int(&crate::bytes::encode(arg));
        let enc_len = crate::bytes::encode(arg).len();
        let mut err = NumErr::None;
        if used != enc_len || (used == 0) {
            err = NumErr::Invalid;
        }
        let v: i64 = if neg {
            if over || mag > (i64::MAX as u128 + 1) {
                if err == NumErr::None {
                    err = NumErr::Range;
                }
                i64::MIN
            } else {
                (mag as i128).wrapping_neg() as i64
            }
        } else if over || mag > i64::MAX as u128 {
            if err == NumErr::None {
                err = NumErr::Range;
            }
            i64::MAX
        } else {
            mag as i64
        };
        match err {
            NumErr::Invalid => self.invalid(arg),
            NumErr::Range => self.range_warning(arg),
            NumErr::None => {}
        }
        v
    }

    /// An unsigned argument (`%u %o %x %X`).
    fn get_uint(&mut self) -> u64 {
        let Some(arg) = self.take_arg() else { return 0 };
        if arg.is_empty() {
            return 0;
        }
        if let Some(c) = Self::char_code(arg) {
            return c as u64;
        }
        let enc = crate::bytes::encode(arg);
        let (neg, mag, over, used) = scan_int(&enc);
        let mut err = NumErr::None;
        if used != enc.len() || used == 0 {
            err = NumErr::Invalid;
        }
        let v = if over || mag > u64::MAX as u128 {
            if err == NumErr::None {
                err = NumErr::Range;
            }
            u64::MAX
        } else if neg {
            (mag as u64).wrapping_neg()
        } else {
            mag as u64
        };
        match err {
            NumErr::Invalid => self.invalid(arg),
            NumErr::Range => self.range_warning(arg),
            NumErr::None => {}
        }
        v
    }

    fn get_float(&mut self) -> Ld {
        let Some(arg) = self.take_arg() else {
            return Ld::zero(false);
        };
        if arg.is_empty() {
            return Ld::zero(false);
        }
        if let Some(c) = Self::char_code(arg) {
            return Ld::from_i64(c as i64);
        }
        let (v, range, used) = crate::ldouble::parse(arg);
        if used != arg.len() || used == 0 {
            let msg = format!("{}: {}", arg, invalid_number_text(arg));
            self.complain(&msg);
            self.status = 1;
        } else if range != Range::Ok {
            self.range_warning(arg);
        }
        v
    }

    fn text_arg(&mut self) -> Vec<u8> {
        match self.take_arg() {
            Some(a) => crate::bytes::encode(a),
            None => Vec::new(),
        }
    }

    fn field(&mut self, body: &[u8], spec: &Spec, honour_prec: bool) {
        let body = match (honour_prec, spec.prec) {
            (true, Some(p)) if p < body.len() => &body[..p],
            _ => body,
        };
        let mut s = *spec;
        s.zero = false;
        pad_field(&mut self.out, body, &s, false, 0);
    }

    /// One pass over the format.
    fn pass(&mut self, fmt: &[u8]) {
        let mut i = 0;
        while i < fmt.len() && !self.stopped {
            let c = fmt[i];
            if c == b'\\' {
                let e = escape(self.sh, &fmt[i + 1..], false);
                if e.used == 0 {
                    self.out.push(b'\\');
                    i += 1;
                } else {
                    self.out.extend_from_slice(&e.bytes);
                    i += 1 + e.used;
                }
                continue;
            }
            if c != b'%' {
                self.out.push(c);
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            if i >= fmt.len() {
                self.missing_format(&fmt[start..]);
                return;
            }
            if fmt[i] == b'%' {
                self.out.push(b'%');
                i += 1;
                continue;
            }
            let mut spec = Spec::default();
            while i < fmt.len() {
                match fmt[i] {
                    b'-' => spec.minus = true,
                    b'+' => spec.plus = true,
                    b' ' => spec.space = true,
                    b'#' => spec.alt = true,
                    b'0' => spec.zero = true,
                    b'\'' => {}
                    _ => break,
                }
                i += 1;
            }
            if i < fmt.len() && fmt[i] == b'*' {
                let w = self.get_int();
                if w < 0 {
                    spec.minus = true;
                }
                spec.width = w.unsigned_abs() as usize;
                i += 1;
            } else {
                while i < fmt.len() && fmt[i].is_ascii_digit() {
                    spec.width = spec
                        .width
                        .saturating_mul(10)
                        .saturating_add((fmt[i] - b'0') as usize);
                    i += 1;
                }
            }
            if i < fmt.len() && fmt[i] == b'.' {
                i += 1;
                if i < fmt.len() && fmt[i] == b'*' {
                    let p = self.get_int();
                    spec.prec = if p < 0 { None } else { Some(p as usize) };
                    i += 1;
                } else {
                    let mut p = 0usize;
                    while i < fmt.len() && fmt[i].is_ascii_digit() {
                        p = p
                            .saturating_mul(10)
                            .saturating_add((fmt[i] - b'0') as usize);
                        i += 1;
                    }
                    spec.prec = Some(p);
                }
            }
            while i < fmt.len() && matches!(fmt[i], b'h' | b'l' | b'L' | b'j' | b'z' | b't') {
                i += 1;
            }
            if i >= fmt.len() {
                self.missing_format(&fmt[start..]);
                return;
            }
            let conv = fmt[i];
            i += 1;
            match conv {
                b'd' | b'i' => {
                    let v = self.get_int();
                    let digits = v.unsigned_abs().to_string();
                    let out = fmt_integer(v < 0, digits, 'd', &spec, v == 0);
                    self.out.extend_from_slice(&out);
                }
                b'o' | b'u' | b'x' | b'X' => {
                    let v = self.get_uint();
                    let digits = match conv {
                        b'o' => format!("{:o}", v),
                        b'u' => v.to_string(),
                        b'x' => format!("{:x}", v),
                        _ => format!("{:X}", v),
                    };
                    let out = fmt_integer(false, digits, conv as char, &spec, v == 0);
                    self.out.extend_from_slice(&out);
                }
                b'e' | b'E' | b'f' | b'F' | b'g' | b'G' | b'a' | b'A' => {
                    let v = self.get_float();
                    let out = fmt_float(&v, conv as char, &spec);
                    self.out.extend_from_slice(&out);
                }
                b's' => {
                    let t = self.text_arg();
                    self.field(&t, &spec, true);
                }
                b'c' => {
                    let t = self.text_arg();
                    let b = t.first().copied().unwrap_or(0);
                    self.field(&[b], &spec, false);
                }
                b'b' => {
                    let t = self.text_arg();
                    let text = String::from_utf8_lossy(&t).into_owned();
                    let raw = if t.is_empty() { Vec::new() } else { t.clone() };
                    let _ = text;
                    let (expanded, stop) = expand_b(self.sh, &raw);
                    self.field(&expanded, &spec, true);
                    if stop {
                        self.stopped = true;
                    }
                }
                b'q' => {
                    let arg = self.take_arg().unwrap_or("");
                    let q = crate::quote::backslash(arg);
                    let t = crate::bytes::encode(&q);
                    self.field(&t, &spec, true);
                }
                b'n' => {
                    let name = self.take_arg().unwrap_or("").to_string();
                    let count = self.out.len().to_string();
                    if name.is_empty() {
                        // nothing to store into
                    } else if !crate::parser::is_name(&name) {
                        self.complain(&format!("`{}': not a valid identifier", name));
                        self.status = 1;
                        self.stopped = true;
                        return;
                    } else {
                        let _ = self.sh.assign_var(&name, None, count, false);
                    }
                }
                b'(' => {
                    // %(format)T
                    let mut depth = 1;
                    let mut j = i;
                    let mut tf = Vec::new();
                    while j < fmt.len() {
                        if fmt[j] == b'(' {
                            depth += 1;
                        } else if fmt[j] == b')' {
                            depth -= 1;
                        }
                        if depth == 0 {
                            break;
                        }
                        tf.push(fmt[j]);
                        j += 1;
                    }
                    if j >= fmt.len() || fmt.get(j + 1) != Some(&b'T') {
                        let ch = fmt.get(j + 1).map(|&b| b as char).unwrap_or('\0');
                        self.sh.builtin_msg(
                            "printf",
                            &format!("warning: `{}': invalid time format specification", ch),
                        );
                        // the `%` is printed and scanning goes on right after it
                        self.out.push(b'%');
                        i = start + 1;
                        continue;
                    }
                    i = j + 2;
                    let secs = match self.args.get(self.next) {
                        None => sys::now_secs(),
                        Some(_) => {
                            let v = self.get_int();
                            match v {
                                -1 => sys::now_secs(),
                                -2 => self.sh.start_secs,
                                n => n,
                            }
                        }
                    };
                    let tfmt = crate::bytes::decode(&tf);
                    let tz = self.sh.var_str("TZ");
                    sys::set_timezone(tz.as_deref());
                    let text = sys::format_time(&tfmt, secs, false);
                    let t = crate::bytes::encode(&text);
                    self.field(&t, &spec, true);
                }
                other => {
                    let ch = if other < 0x80 {
                        (other as char).to_string()
                    } else {
                        crate::bytes::decode(&[other])
                    };
                    self.complain(&format!("`{}': invalid format character", ch));
                    self.status = 1;
                    self.stopped = true;
                    return;
                }
            }
        }
    }

    fn missing_format(&mut self, directive: &[u8]) {
        let text = crate::bytes::decode(directive);
        self.complain(&format!("`{}': missing format character", text));
        self.status = 1;
        self.stopped = true;
    }
}

impl Shell {
    pub fn bi_printf(&mut self, args: &[String]) -> R<i32> {
        let parsed = match self.parse_opts("printf", args, "v:", false) {
            Ok(p) => p,
            Err(code) => return Ok(code),
        };
        let rest = &args[parsed.idx..];
        let var = parsed.arg('v').map(|s| s.to_string());
        // the target of -v must be a usable name before anything else is looked at
        let target = match &var {
            Some(v) => {
                let (base, sub) = split_subscript(v);
                if !crate::parser::is_name(&base) {
                    self.builtin_msg("printf", &format!("`{}': not a valid identifier", v));
                    return Ok(2);
                }
                Some((base, sub))
            }
            None => None,
        };
        if rest.is_empty() {
            self.print_usage("printf");
            return Ok(2);
        }
        let fmt = crate::bytes::encode(&rest[0]);
        let operands = &rest[1..];
        let mut run = Run {
            sh: self,
            args: operands,
            next: 0,
            out: Vec::new(),
            status: 0,
            stopped: false,
        };
        loop {
            let before = run.next;
            run.pass(&fmt);
            if run.stopped || run.next >= operands.len() || run.next == before {
                break;
            }
        }
        let status = run.status;
        let out = std::mem::take(&mut run.out);
        match target {
            Some((base, sub)) => {
                // a value with a NUL ends there, as a C string would
                let cut = out.iter().position(|&b| b == 0).unwrap_or(out.len());
                let value = crate::bytes::decode(&out[..cut]);
                let key = match sub {
                    Some(s) => {
                        let k = self.subscript_key(&base, &s)?;
                        Some(k)
                    }
                    None => None,
                };
                match self.assign_var(&base, key, value, false) {
                    Ok(true) => Ok(status),
                    Ok(false) => Ok(1),
                    Err(e) => Err(e),
                }
            }
            None => {
                if out.is_empty() {
                    return Ok(status);
                }
                match sys::write_all(1, &out) {
                    Ok(()) => Ok(status),
                    Err(e) => {
                        if e.raw_os_error() != Some(sys::EPIPE) {
                            self.builtin_msg(
                                "printf",
                                &format!("write error: {}", sys::io_message(&e)),
                            );
                        }
                        Ok(1)
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec::default()
    }

    #[test]
    fn integer_scan_rules() {
        assert_eq!(scan_int(b"42"), (false, 42, false, 2));
        assert_eq!(scan_int(b"0x1f"), (false, 31, false, 4));
        assert_eq!(scan_int(b"010"), (false, 8, false, 3));
        assert_eq!(scan_int(b"0b101"), (false, 5, false, 5));
        assert_eq!(scan_int(b"-7"), (true, 7, false, 2));
        assert_eq!(scan_int(b"09").3, 1);
        assert_eq!(scan_int(b"abc").3, 0);
        assert_eq!(scan_int(b"0x").3, 1);
        assert_eq!(scan_int(b"  5 ").3, 3);
    }

    #[test]
    fn complaints() {
        assert_eq!(invalid_number_text("0x"), "invalid hex number");
        assert_eq!(invalid_number_text("09"), "invalid octal number");
        assert_eq!(invalid_number_text("-09"), "invalid number");
        assert_eq!(invalid_number_text("1.5"), "invalid number");
    }

    #[test]
    fn integers() {
        let mut s = spec();
        s.width = 5;
        assert_eq!(fmt_integer(false, "42".into(), 'd', &s, false), b"   42");
        s.minus = true;
        assert_eq!(fmt_integer(false, "42".into(), 'd', &s, false), b"42   ");
        let mut s = spec();
        s.prec = Some(3);
        assert_eq!(fmt_integer(true, "5".into(), 'd', &s, false), b"-005");
        s.prec = Some(0);
        assert_eq!(fmt_integer(false, "0".into(), 'd', &s, true), b"");
        let mut s = spec();
        s.alt = true;
        assert_eq!(fmt_integer(false, "ff".into(), 'x', &s, false), b"0xff");
        assert_eq!(fmt_integer(false, "10".into(), 'o', &s, false), b"010");
        let mut s = spec();
        s.zero = true;
        s.width = 6;
        s.plus = true;
        assert_eq!(fmt_integer(false, "42".into(), 'd', &s, false), b"+00042");
    }

    #[test]
    fn floats() {
        let (v, _, _) = crate::ldouble::parse("3.14159");
        let mut s = spec();
        s.prec = Some(2);
        s.width = 6;
        assert_eq!(fmt_float(&v, 'f', &s), b"  3.14");
        let (v, _, _) = crate::ldouble::parse("31415.9");
        assert_eq!(fmt_float(&v, 'e', &spec()), b"3.141590e+04");
        let (v, _, _) = crate::ldouble::parse("100000");
        assert_eq!(fmt_float(&v, 'g', &spec()), b"100000");
        let (v, _, _) = crate::ldouble::parse("1000000");
        assert_eq!(fmt_float(&v, 'g', &spec()), b"1e+06");
        let (v, _, _) = crate::ldouble::parse("0.0001");
        assert_eq!(fmt_float(&v, 'g', &spec()), b"0.0001");
        let (v, _, _) = crate::ldouble::parse("1");
        assert_eq!(fmt_float(&v, 'a', &spec()), b"0x8p-3");
        let (v, _, _) = crate::ldouble::parse("255.5");
        assert_eq!(fmt_float(&v, 'A', &spec()), b"0XF.F8P+4");
        let (v, _, _) = crate::ldouble::parse("15.9");
        let mut s = spec();
        s.prec = Some(0);
        assert_eq!(fmt_float(&v, 'a', &s), b"0x1p+4");
        let (v, _, _) = crate::ldouble::parse("0.1");
        assert_eq!(fmt_float(&v, 'a', &spec()), b"0xc.ccccccccccccccdp-7");
    }

    #[test]
    fn nonfinite_values_ignore_zero_padding() {
        let (v, _, _) = crate::ldouble::parse("inf");
        let mut s = spec();
        s.zero = true;
        s.width = 6;
        assert_eq!(fmt_float(&v, 'f', &s), b"   inf");
        assert_eq!(fmt_float(&v, 'F', &spec()), b"INF");
    }
}

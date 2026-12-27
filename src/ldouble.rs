//! Extended-precision (x87 `long double`) numbers for `printf`: parsing decimal and hexadecimal
//! text to a 64-bit mantissa with correct rounding, and exact decimal output with
//! round-half-even, so that results match the C library bash uses.

use std::cmp::Ordering;

// ----- unsigned big integers --------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Big(Vec<u32>);

impl Big {
    pub fn zero() -> Big {
        Big(Vec::new())
    }

    pub fn from_u64(v: u64) -> Big {
        let mut b = Big(vec![v as u32, (v >> 32) as u32]);
        b.trim();
        b
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    pub fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    pub fn bit_len(&self) -> usize {
        match self.0.last() {
            None => 0,
            Some(&top) => (self.0.len() - 1) * 32 + (32 - top.leading_zeros() as usize),
        }
    }

    pub fn bit(&self, i: usize) -> bool {
        self.0.get(i / 32).is_some_and(|w| (w >> (i % 32)) & 1 == 1)
    }

    fn set_bit(&mut self, i: usize) {
        while self.0.len() <= i / 32 {
            self.0.push(0);
        }
        self.0[i / 32] |= 1 << (i % 32);
    }

    /// Whether any of the lowest `n` bits is set.
    pub fn low_bits_nonzero(&self, n: usize) -> bool {
        let full = n / 32;
        for i in 0..full.min(self.0.len()) {
            if self.0[i] != 0 {
                return true;
            }
        }
        let rem = n % 32;
        rem > 0 && full < self.0.len() && self.0[full] & ((1u32 << rem) - 1) != 0
    }

    pub fn mul_small(&mut self, m: u32) {
        let mut carry: u64 = 0;
        for w in self.0.iter_mut() {
            let v = *w as u64 * m as u64 + carry;
            *w = v as u32;
            carry = v >> 32;
        }
        if carry > 0 {
            self.0.push(carry as u32);
        }
        self.trim();
    }

    pub fn add_small(&mut self, a: u32) {
        let mut carry = a as u64;
        for w in self.0.iter_mut() {
            if carry == 0 {
                break;
            }
            let v = *w as u64 + carry;
            *w = v as u32;
            carry = v >> 32;
        }
        if carry > 0 {
            self.0.push(carry as u32);
        }
    }

    pub fn shl(&mut self, n: usize) {
        if self.is_zero() || n == 0 {
            return;
        }
        let words = n / 32;
        let bits = n % 32;
        if bits > 0 {
            let mut carry = 0u32;
            for w in self.0.iter_mut() {
                let v = (*w as u64) << bits | carry as u64;
                *w = v as u32;
                carry = (v >> 32) as u32;
            }
            if carry > 0 {
                self.0.push(carry);
            }
        }
        if words > 0 {
            let mut v = vec![0u32; words];
            v.extend_from_slice(&self.0);
            self.0 = v;
        }
    }

    pub fn shr(&self, n: usize) -> Big {
        let words = n / 32;
        let bits = n % 32;
        if words >= self.0.len() {
            return Big::zero();
        }
        let mut out: Vec<u32> = self.0[words..].to_vec();
        if bits > 0 {
            let mut carry = 0u32;
            for w in out.iter_mut().rev() {
                let v = *w;
                *w = (v >> bits) | carry;
                carry = v << (32 - bits);
            }
        }
        let mut b = Big(out);
        b.trim();
        b
    }

    pub fn cmp(&self, o: &Big) -> Ordering {
        if self.0.len() != o.0.len() {
            return self.0.len().cmp(&o.0.len());
        }
        for i in (0..self.0.len()).rev() {
            if self.0[i] != o.0[i] {
                return self.0[i].cmp(&o.0[i]);
            }
        }
        Ordering::Equal
    }

    /// `self -= o`; requires `self >= o`.
    pub fn sub_assign(&mut self, o: &Big) {
        let mut borrow = 0i64;
        for i in 0..self.0.len() {
            let a = self.0[i] as i64;
            let b = o.0.get(i).copied().unwrap_or(0) as i64;
            let mut v = a - b - borrow;
            if v < 0 {
                v += 1 << 32;
                borrow = 1;
            } else {
                borrow = 0;
            }
            self.0[i] = v as u32;
        }
        self.trim();
    }

    /// Divides in place by `d`, returning the remainder.
    pub fn divmod_small(&mut self, d: u32) -> u32 {
        let mut rem: u64 = 0;
        for w in self.0.iter_mut().rev() {
            let cur = (rem << 32) | *w as u64;
            *w = (cur / d as u64) as u32;
            rem = cur % d as u64;
        }
        self.trim();
        rem as u32
    }

    pub fn to_u64(&self) -> u64 {
        let lo = self.0.first().copied().unwrap_or(0) as u64;
        let hi = self.0.get(1).copied().unwrap_or(0) as u64;
        lo | hi << 32
    }

    pub fn to_decimal(&self) -> String {
        if self.is_zero() {
            return "0".to_string();
        }
        let mut t = self.clone();
        let mut chunks: Vec<u32> = Vec::new();
        while !t.is_zero() {
            chunks.push(t.divmod_small(1_000_000_000));
        }
        let mut s = chunks.pop().unwrap().to_string();
        for c in chunks.iter().rev() {
            s.push_str(&format!("{:09}", c));
        }
        s
    }

    pub fn from_decimal(digits: &str) -> Big {
        let mut b = Big::zero();
        for chunk in digits.as_bytes().chunks(9) {
            let mut v = 0u32;
            for &d in chunk {
                v = v * 10 + (d - b'0') as u32;
            }
            b.mul_small(10u32.pow(chunk.len() as u32));
            b.add_small(v);
        }
        b.trim();
        b
    }
}

pub fn pow5(n: u32) -> Big {
    let mut b = Big::from_u64(1);
    let mut left = n;
    while left >= 13 {
        b.mul_small(1_220_703_125); // 5^13
        left -= 13;
    }
    for _ in 0..left {
        b.mul_small(5);
    }
    b
}

/// Quotient and remainder by binary long division.
pub fn divmod(a: &Big, b: &Big) -> (Big, Big) {
    if a.cmp(b) == Ordering::Less {
        return (Big::zero(), a.clone());
    }
    let shift = a.bit_len() - b.bit_len();
    let mut rem = a.clone();
    let mut d = b.clone();
    d.shl(shift);
    let mut q = Big::zero();
    for i in (0..=shift).rev() {
        if rem.cmp(&d) != Ordering::Less {
            rem.sub_assign(&d);
            q.set_bit(i);
        }
        d = d.shr(1);
    }
    q.trim();
    (q, rem)
}

// ----- extended-precision values ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Zero,
    /// `mant * 2^exp`, with bit 63 of `mant` set unless the value is subnormal.
    Finite,
    Inf,
    Nan,
}

#[derive(Clone, Copy, Debug)]
pub struct Ld {
    pub neg: bool,
    pub kind: Kind,
    pub mant: u64,
    pub exp: i32,
}

const MIN_EXP: i32 = -16445; // the smallest subnormal is 2^-16445
const MAX_E: i32 = 16383; // largest unbiased exponent

/// How a conversion ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Range {
    Ok,
    Overflow,
    Underflow,
}

impl Ld {
    pub fn zero(neg: bool) -> Ld {
        Ld {
            neg,
            kind: Kind::Zero,
            mant: 0,
            exp: 0,
        }
    }
    pub fn inf(neg: bool) -> Ld {
        Ld {
            neg,
            kind: Kind::Inf,
            mant: 0,
            exp: 0,
        }
    }
    pub fn nan() -> Ld {
        Ld {
            neg: false,
            kind: Kind::Nan,
            mant: 0,
            exp: 0,
        }
    }

    pub fn from_i64(v: i64) -> Ld {
        Ld::from_u64(v.unsigned_abs(), v < 0)
    }

    pub fn from_u64(v: u64, neg: bool) -> Ld {
        if v == 0 {
            return Ld::zero(neg);
        }
        let lz = v.leading_zeros();
        Ld {
            neg,
            kind: Kind::Finite,
            mant: v << lz,
            exp: -(lz as i32),
        }
    }

    /// An exact conversion of a double.
    pub fn from_f64(x: f64) -> Ld {
        if x.is_nan() {
            return Ld::nan();
        }
        let neg = x.is_sign_negative();
        if x.is_infinite() {
            return Ld::inf(neg);
        }
        if x == 0.0 {
            return Ld::zero(neg);
        }
        let bits = x.to_bits();
        let ex = ((bits >> 52) & 0x7ff) as i32;
        let frac = bits & ((1u64 << 52) - 1);
        let (m, e) = if ex == 0 {
            (frac, -1074)
        } else {
            (frac | (1u64 << 52), ex - 1075)
        };
        let mut r = Ld::from_u64(m, neg);
        r.exp += e;
        r
    }

    /// Builds a value from an integer significand (`big`) and a power of two, rounding to 64
    /// bits (ties to even); `sticky` says that the true value is a little above `big`.
    pub fn from_big(neg: bool, big: &Big, exp2: i64, sticky: bool) -> (Ld, Range) {
        if big.is_zero() {
            return (Ld::zero(neg), Range::Ok);
        }
        let bl = big.bit_len();
        let (mut mant, exp): (u64, i64);
        if bl <= 64 {
            let lz = 64 - bl;
            mant = big.to_u64() << lz;
            exp = exp2 - lz as i64;
        } else {
            let shift = bl - 64;
            let top = big.shr(shift);
            mant = top.to_u64();
            let half = big.bit(shift - 1);
            let below = big.low_bits_nonzero(shift - 1) || sticky;
            if half && (below || mant & 1 == 1) {
                let (m, o) = mant.overflowing_add(1);
                mant = m;
                if o {
                    mant = 1u64 << 63;
                    exp = exp2 + shift as i64 + 1;
                } else {
                    exp = exp2 + shift as i64;
                }
            } else {
                exp = exp2 + shift as i64;
            }
        }
        // range
        let e = exp + 63; // unbiased exponent of the leading bit
        if e > MAX_E as i64 {
            return (Ld::inf(neg), Range::Overflow);
        }
        if exp < MIN_EXP as i64 {
            // subnormal: fewer bits are kept
            let drop = (MIN_EXP as i64 - exp) as u32;
            if drop >= 65 {
                return (Ld::zero(neg), Range::Underflow);
            }
            let kept = if drop >= 64 { 0 } else { mant >> drop };
            let rem_half = drop >= 1 && (mant >> (drop - 1)) & 1 == 1;
            let rem_below = drop >= 2 && mant & ((1u64 << (drop - 1)) - 1) != 0;
            let mut k = kept;
            if rem_half && (rem_below || k & 1 == 1) {
                k += 1;
            }
            if k == 0 {
                return (Ld::zero(neg), Range::Underflow);
            }
            return (
                Ld {
                    neg,
                    kind: Kind::Finite,
                    mant: k,
                    exp: MIN_EXP,
                },
                Range::Underflow,
            );
        }
        (
            Ld {
                neg,
                kind: Kind::Finite,
                mant,
                exp: exp as i32,
            },
            Range::Ok,
        )
    }

    /// Parses decimal digits (no sign, no point) with a decimal exponent.
    pub fn from_decimal(neg: bool, digits: &str, exp10: i64) -> (Ld, Range) {
        let digits = digits.trim_start_matches('0');
        if digits.is_empty() {
            return (Ld::zero(neg), Range::Ok);
        }
        // far outside the range: no need to compute
        let magnitude = digits.len() as i64 + exp10;
        if magnitude > 5000 {
            return (Ld::inf(neg), Range::Overflow);
        }
        if magnitude < -5000 {
            return (Ld::zero(neg), Range::Underflow);
        }
        let n = Big::from_decimal(digits);
        if exp10 >= 0 {
            let mut m = n;
            let p = pow5(exp10 as u32);
            let mut prod = Big::zero();
            // m * 5^exp10 by schoolbook multiplication through repeated small multiplies
            prod = mul_big(&m, &p, prod);
            m = prod;
            Ld::from_big(neg, &m, exp10, false)
        } else {
            let k = (-exp10) as u32;
            let d = pow5(k);
            // scale so the quotient has at least 66 significant bits
            let want = 66 + d.bit_len();
            let have = n.bit_len();
            let s = want.saturating_sub(have);
            let mut num = n;
            num.shl(s);
            let (q, r) = divmod(&num, &d);
            Ld::from_big(neg, &q, -(k as i64) - s as i64, !r.is_zero())
        }
    }

    /// Exact decimal digits: the integer part and the fractional part (which has exactly as many
    /// digits as the value needs).
    pub fn decimal_parts(&self) -> (String, String) {
        match self.kind {
            Kind::Zero => ("0".to_string(), String::new()),
            Kind::Finite => {
                if self.exp >= 0 {
                    let mut b = Big::from_u64(self.mant);
                    b.shl(self.exp as usize);
                    (b.to_decimal(), String::new())
                } else {
                    let k = (-self.exp) as usize;
                    let m = Big::from_u64(self.mant);
                    let int = m.shr(k);
                    // fraction = (mant mod 2^k) / 2^k = (mant mod 2^k) * 5^k / 10^k
                    let mut frac = m.clone();
                    if k < 64 {
                        frac = Big::from_u64(self.mant & ((1u64 << k) - 1));
                    }
                    let mut num = frac;
                    let p = pow5(k as u32);
                    let prod = mul_big(&num, &p, Big::zero());
                    num = prod;
                    let mut s = num.to_decimal();
                    if s == "0" {
                        s.clear();
                    }
                    while s.len() < k {
                        s.insert(0, '0');
                    }
                    let s = s.trim_end_matches('0').to_string();
                    (int.to_decimal(), s)
                }
            }
            _ => ("0".to_string(), String::new()),
        }
    }
}

/// `a * b` (schoolbook).
pub fn mul_big(a: &Big, b: &Big, _scratch: Big) -> Big {
    if a.is_zero() || b.is_zero() {
        return Big::zero();
    }
    let mut out = vec![0u32; a.0.len() + b.0.len() + 1];
    for (i, &x) in a.0.iter().enumerate() {
        let mut carry: u64 = 0;
        for (j, &y) in b.0.iter().enumerate() {
            let cur = out[i + j] as u64 + x as u64 * y as u64 + carry;
            out[i + j] = cur as u32;
            carry = cur >> 32;
        }
        let mut k = i + b.0.len();
        while carry > 0 {
            let cur = out[k] as u64 + carry;
            out[k] = cur as u32;
            carry = cur >> 32;
            k += 1;
        }
    }
    let mut r = Big(out);
    r.trim();
    r
}

// ----- decimal rounding ----------------------------------------------------------------------------

/// Rounds the decimal digit string `digits` (an integer) after `keep` digits, ties to even.
/// Returns the kept digits (possibly one longer after a carry out of the top) and whether the
/// carry happened.
fn round_digits(digits: &str, keep: usize) -> (String, bool) {
    let d = digits.as_bytes();
    if d.len() <= keep {
        let mut s = digits.to_string();
        s.push_str(&"0".repeat(keep - d.len()));
        return (s, false);
    }
    let mut kept: Vec<u8> = d[..keep].to_vec();
    let next = d[keep];
    let rest_nonzero = d[keep + 1..].iter().any(|&c| c != b'0');
    let round_up = if next > b'5' {
        true
    } else if next < b'5' {
        false
    } else if rest_nonzero {
        true
    } else {
        // exactly half: to even
        kept.last().is_some_and(|&c| (c - b'0') % 2 == 1)
    };
    if round_up {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                return (String::from_utf8(kept).unwrap(), true);
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    (String::from_utf8(kept).unwrap(), false)
}

impl Ld {
    /// `%.{prec}f` of the magnitude.
    pub fn fixed(&self, prec: usize) -> String {
        let (int, frac) = self.decimal_parts();
        let all = format!("{}{}", int, frac);
        let keep = int.len() + prec;
        let (digits, carry) = if frac.len() <= prec {
            let mut s = all.clone();
            s.push_str(&"0".repeat(prec - frac.len()));
            (s, false)
        } else {
            round_digits(&all, keep)
        };
        let int_len = int.len() + if carry { 1 } else { 0 };
        let (i, f) = digits.split_at(int_len);
        if prec == 0 {
            i.to_string()
        } else {
            format!("{}.{}", i, f)
        }
    }

    /// The first `sig` significant decimal digits (rounded, ties to even) and the decimal
    /// exponent of the first one.
    pub fn significant(&self, sig: usize) -> (String, i32) {
        if self.kind == Kind::Zero {
            return ("0".repeat(sig.max(1)), 0);
        }
        let (int, frac) = self.decimal_parts();
        let (digits, exp10) = if int != "0" {
            (format!("{}{}", int, frac), int.len() as i32 - 1)
        } else {
            let lead = frac.bytes().take_while(|&c| c == b'0').count();
            (frac[lead..].to_string(), -(lead as i32) - 1)
        };
        let (mut r, carry) = round_digits(&digits, sig);
        let mut e = exp10;
        if carry {
            r.truncate(sig);
            e += 1;
        }
        (r, e)
    }
}

// ----- parsing text ----------------------------------------------------------------------------------

/// Reads the longest prefix of `s` that `strtold` accepts: returns the value, how it fared with
/// the range, and the number of bytes used (0: nothing could be converted).
pub fn parse(s: &str) -> (Ld, Range, usize) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let lower: String = s[i..]
        .chars()
        .take(9)
        .collect::<String>()
        .to_ascii_lowercase();
    if lower.starts_with("infinity") {
        return (Ld::inf(neg), Range::Ok, i + 8);
    }
    if lower.starts_with("inf") {
        return (Ld::inf(neg), Range::Ok, i + 3);
    }
    if lower.starts_with("nan") {
        let mut end = i + 3;
        if b.get(end) == Some(&b'(') {
            if let Some(close) = s[end..].find(')') {
                end += close + 1;
            }
        }
        let mut v = Ld::nan();
        v.neg = neg;
        return (v, Range::Ok, end);
    }
    if lower.starts_with("0x") {
        return parse_hex(s, i, neg);
    }
    let mut j = i;
    let mut digits = String::new();
    let mut seen = false;
    let mut exp10: i64 = 0;
    while j < b.len() && b[j].is_ascii_digit() {
        digits.push(b[j] as char);
        j += 1;
        seen = true;
    }
    if j < b.len() && b[j] == b'.' {
        let mut k = j + 1;
        let mut frac_seen = false;
        let mut frac_digits = String::new();
        while k < b.len() && b[k].is_ascii_digit() {
            frac_digits.push(b[k] as char);
            k += 1;
            frac_seen = true;
        }
        if seen || frac_seen {
            seen = true;
            exp10 -= frac_digits.len() as i64;
            digits.push_str(&frac_digits);
            j = k;
        }
    }
    if !seen {
        return (Ld::zero(false), Range::Ok, 0);
    }
    if j < b.len() && (b[j] == b'e' || b[j] == b'E') {
        let mut k = j + 1;
        let mut eneg = false;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            eneg = b[k] == b'-';
            k += 1;
        }
        let ds = k;
        let mut e: i64 = 0;
        while k < b.len() && b[k].is_ascii_digit() {
            e = (e * 10 + (b[k] - b'0') as i64).min(1_000_000_000);
            k += 1;
        }
        if k > ds {
            exp10 += if eneg { -e } else { e };
            j = k;
        }
    }
    let (v, r) = Ld::from_decimal(neg, &digits, exp10);
    (v, r, j)
}

fn parse_hex(s: &str, start: usize, neg: bool) -> (Ld, Range, usize) {
    let b = s.as_bytes();
    let mut j = start + 2;
    let mut mant = Big::zero();
    let mut any = false;
    let mut exp2: i64 = 0;
    while j < b.len() && (b[j] as char).is_ascii_hexdigit() {
        mant.mul_small(16);
        mant.add_small((b[j] as char).to_digit(16).unwrap());
        any = true;
        j += 1;
    }
    if j < b.len() && b[j] == b'.' {
        let mut k = j + 1;
        let mut frac_any = false;
        let mut m2 = mant.clone();
        let mut e2 = exp2;
        while k < b.len() && (b[k] as char).is_ascii_hexdigit() {
            m2.mul_small(16);
            m2.add_small((b[k] as char).to_digit(16).unwrap());
            e2 -= 4;
            frac_any = true;
            k += 1;
        }
        if any || frac_any {
            any = true;
            mant = m2;
            exp2 = e2;
            j = k;
        }
    }
    if !any {
        // just the leading "0"
        return (Ld::zero(neg), Range::Ok, start + 1);
    }
    if j < b.len() && (b[j] == b'p' || b[j] == b'P') {
        let mut k = j + 1;
        let mut eneg = false;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            eneg = b[k] == b'-';
            k += 1;
        }
        let ds = k;
        let mut e: i64 = 0;
        while k < b.len() && b[k].is_ascii_digit() {
            e = (e * 10 + (b[k] - b'0') as i64).min(1_000_000);
            k += 1;
        }
        if k > ds {
            exp2 += if eneg { -e } else { e };
            j = k;
        }
    }
    let (v, r) = Ld::from_big(neg, &mant, exp2, false);
    (v, r, j)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(s: &str, prec: usize) -> String {
        let (v, _, _) = parse(s);
        v.fixed(prec)
    }

    #[test]
    fn rounding_matches_long_double() {
        assert_eq!(fixed("1.0005", 3), "1.001");
        assert_eq!(fixed("2.675", 2), "2.67");
        assert_eq!(fixed("1.005", 2), "1.00");
        assert_eq!(fixed("0.125", 2), "0.12");
        assert_eq!(fixed("0.375", 2), "0.38");
        assert_eq!(fixed("0.5", 0), "0");
        assert_eq!(fixed("1.5", 0), "2");
        assert_eq!(fixed("2.5", 0), "2");
        assert_eq!(fixed("8.325", 2), "8.32");
    }

    #[test]
    fn long_precision() {
        assert_eq!(fixed("0.1", 20), "0.10000000000000000000");
        assert_eq!(fixed("0.3", 20), "0.30000000000000000001");
        assert_eq!(fixed("1e23", 0), "100000000000000000000000");
        assert_eq!(fixed("9007199254740993", 0), "9007199254740993");
        assert_eq!(
            fixed("123456789.123456789", 20),
            "123456789.12345678899873746559"
        );
    }

    #[test]
    fn significant_digits() {
        let (v, _, _) = parse("31415.9");
        assert_eq!(v.significant(7), ("3141590".to_string(), 4));
        let (v, _, _) = parse("9.9996");
        assert_eq!(v.significant(4), ("1000".to_string(), 1));
    }

    #[test]
    fn ranges() {
        assert_eq!(parse("1e5000").1, Range::Overflow);
        assert_eq!(parse("1e-5000").1, Range::Underflow);
        assert_eq!(parse("12abc").2, 2);
        assert_eq!(parse("abc").2, 0);
        let (v, _, n) = parse("0x1p3");
        assert_eq!(n, 5);
        assert_eq!(v.fixed(0), "8");
    }

    #[test]
    fn big_arithmetic() {
        let a = pow5(30);
        assert_eq!(a.to_decimal(), "931322574615478515625");
        let (q, r) = divmod(
            &Big::from_decimal("1000000000000000000000"),
            &Big::from_u64(7),
        );
        assert_eq!(q.to_decimal(), "142857142857142857142");
        assert_eq!(r.to_u64(), 6);
    }
}

//! Quoting text so the shell reads it back unchanged.

/// Whether `c` can be shown as it is: the C library's `isprint`/`iswprint` for the active locale.
fn printable(c: char) -> bool {
    if crate::bytes::is_raw(c) {
        return false;
    }
    if (c as u32) < 0x80 {
        return !c.is_ascii_control();
    }
    crate::sys::utf8_locale() && !c.is_control() && c != '\u{2028}' && c != '\u{2029}'
}

fn needs_ansi(s: &str) -> bool {
    s.chars().any(|c| !printable(c))
}

/// `$'...'` form with C escapes.
pub fn ansi_c(s: &str) -> String {
    let mut out = String::from("$'");
    for c in s.chars() {
        match c {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\u{b}' => out.push_str("\\v"),
            '\u{1b}' => out.push_str("\\E"),
            c if crate::bytes::is_raw(c) => {
                out.push_str(&format!("\\{:03o}", crate::bytes::raw_byte(c)))
            }
            c if printable(c) => out.push(c),
            c => {
                // each byte of the character's encoding on its own
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("\\{:03o}", b));
                }
            }
        }
    }
    out.push('\'');
    out
}

/// Single-quoted form (as `${x@Q}` prints it).
pub fn single(s: &str) -> String {
    if needs_ansi(s) {
        return ansi_c(s);
    }
    let mut out = String::from("'");
    for c in s.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

/// Backslash form (as `printf %q` prints it).
pub fn backslash(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    if needs_ansi(s) {
        return ansi_c(s);
    }
    let mut out = String::new();
    let mut prev = None;
    for (i, c) in s.chars().enumerate() {
        let special = matches!(
            c,
            ' ' | '\t'
                | '\n'
                | '!'
                | '"'
                | '$'
                | '&'
                | '\''
                | '('
                | ')'
                | '*'
                | ','
                | ';'
                | '<'
                | '>'
                | '?'
                | '['
                | '\\'
                | ']'
                | '^'
                | '`'
                | '{'
                | '|'
                | '}'
        ) || (c == '#' && i == 0)
            || (c == '~' && (i == 0 || prev == Some(':') || prev == Some('=')));
        if special {
            out.push('\\');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// bash's `sh_contains_shell_metas`: characters that need quoting to be read back unchanged.
pub fn has_shell_metas(s: &str) -> bool {
    let cs: Vec<char> = s.chars().collect();
    for (i, &c) in cs.iter().enumerate() {
        match c {
            ' ' | '\t' | '\n' | '\'' | '"' | '\\' | '|' | '&' | ';' | '(' | ')' | '<' | '>'
            | '!' | '{' | '}' | '*' | '[' | '?' | ']' | '^' | '$' | '`' => return true,
            '~' if i == 0 || cs[i - 1] == '=' || cs[i - 1] == ':' => return true,
            '#' if i == 0 => return true,
            _ => {}
        }
    }
    false
}

/// The form `set` prints values in: bare when safe, otherwise quoted.
pub fn reusable(s: &str) -> String {
    if needs_ansi(s) {
        ansi_c(s)
    } else if has_shell_metas(s) {
        single(s)
    } else {
        s.to_string()
    }
}

/// Quoting used when printing commands for `set -x`: only when needed.
pub fn xtrace(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    reusable(s)
}

/// An array or `declare -p` value: `"..."`, or `$'...'` when it holds control characters.
pub fn declare_val(s: &str) -> String {
    if needs_ansi(s) {
        ansi_c(s)
    } else {
        double(s)
    }
}

/// An associative array key inside `[...]`.
pub fn assoc_key(k: &str) -> String {
    if needs_ansi(k) {
        ansi_c(k)
    } else if has_shell_metas(k) || k == "@" || k == "*" {
        double(k)
    } else {
        k.to_string()
    }
}

/// Double-quoted form used by `declare -p` for values.
pub fn double(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

//! Signal names, numbers and descriptions.

pub const NAMES: &[(&str, i32)] = &[
    ("HUP", 1),
    ("INT", 2),
    ("QUIT", 3),
    ("ILL", 4),
    ("TRAP", 5),
    ("ABRT", 6),
    ("BUS", 7),
    ("FPE", 8),
    ("KILL", 9),
    ("USR1", 10),
    ("SEGV", 11),
    ("USR2", 12),
    ("PIPE", 13),
    ("ALRM", 14),
    ("TERM", 15),
    ("STKFLT", 16),
    ("CHLD", 17),
    ("CONT", 18),
    ("STOP", 19),
    ("TSTP", 20),
    ("TTIN", 21),
    ("TTOU", 22),
    ("URG", 23),
    ("XCPU", 24),
    ("XFSZ", 25),
    ("VTALRM", 26),
    ("PROF", 27),
    ("WINCH", 28),
    ("IO", 29),
    ("PWR", 30),
    ("SYS", 31),
];

pub const MAX: i32 = 64;

/// The name without the `SIG` prefix.
pub fn name(sig: i32) -> String {
    if let Some((n, _)) = NAMES.iter().find(|(_, s)| *s == sig) {
        return n.to_string();
    }
    match sig {
        34 => "RTMIN".to_string(),
        35..=49 => format!("RTMIN+{}", sig - 34),
        50..=63 => format!("RTMAX-{}", 64 - sig),
        64 => "RTMAX".to_string(),
        _ => sig.to_string(),
    }
}

/// A signal given by number or by name (with or without `SIG`, any case).
pub fn number(s: &str) -> Option<i32> {
    if let Ok(n) = s.parse::<i32>() {
        return if (0..=MAX).contains(&n) {
            Some(n)
        } else {
            None
        };
    }
    let up = s.to_ascii_uppercase();
    let t = up.strip_prefix("SIG").unwrap_or(&up);
    if let Some((_, n)) = NAMES.iter().find(|(nm, _)| *nm == t) {
        return Some(*n);
    }
    if t == "POLL" {
        return Some(29);
    }
    if t == "CLD" {
        return Some(17);
    }
    if t == "RTMIN" {
        return Some(34);
    }
    if t == "RTMAX" {
        return Some(64);
    }
    if let Some(r) = t.strip_prefix("RTMIN+") {
        return r
            .parse::<i32>()
            .ok()
            .filter(|n| (1..=15).contains(n))
            .map(|n| 34 + n);
    }
    if let Some(r) = t.strip_prefix("RTMAX-") {
        return r
            .parse::<i32>()
            .ok()
            .filter(|n| (1..=14).contains(n))
            .map(|n| 64 - n);
    }
    None
}

/// The text the C library gives for the signal.
pub fn description(sig: i32) -> String {
    let d = match sig {
        1 => "Hangup",
        2 => "Interrupt",
        3 => "Quit",
        4 => "Illegal instruction",
        5 => "Trace/breakpoint trap",
        6 => "Aborted",
        7 => "Bus error",
        8 => "Floating point exception",
        9 => "Killed",
        10 => "User defined signal 1",
        11 => "Segmentation fault",
        12 => "User defined signal 2",
        13 => "Broken pipe",
        14 => "Alarm clock",
        15 => "Terminated",
        16 => "Stack fault",
        17 => "Child exited",
        18 => "Continued",
        19 => "Stopped (signal)",
        20 => "Stopped",
        21 => "Stopped (tty input)",
        22 => "Stopped (tty output)",
        23 => "Urgent I/O condition",
        24 => "CPU time limit exceeded",
        25 => "File size limit exceeded",
        26 => "Virtual timer expired",
        27 => "Profiling timer expired",
        28 => "Window changed",
        29 => "I/O possible",
        30 => "Power failure",
        31 => "Bad system call",
        _ => return format!("Real-time signal {}", sig - 34),
    };
    d.to_string()
}

/// `SIGINT`, `SIGTTIN`, ... as shown in job messages.
pub fn name_with_prefix(sig: i32) -> String {
    format!("SIG{}", name(sig))
}

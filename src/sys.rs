//! Thin, hand-written bindings to the C library.
//!
//! The shell depends only on `std`; everything that needs a system call `std` does not offer
//! (fork, process groups, signals, terminals, resource limits, POSIX regular expressions) is
//! declared here. Layouts are those of Linux with glibc on 64-bit targets.

#![allow(dead_code)]

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io;

pub type Fd = i32;
pub type Pid = i32;

// ---------------------------------------------------------------------------------------------
// constants
// ---------------------------------------------------------------------------------------------

pub const O_RDONLY: i32 = 0;
pub const O_WRONLY: i32 = 1;
pub const O_RDWR: i32 = 2;
pub const O_CREAT: i32 = 0o100;
pub const O_EXCL: i32 = 0o200;
pub const O_NOCTTY: i32 = 0o400;
pub const O_TRUNC: i32 = 0o1000;
pub const O_APPEND: i32 = 0o2000;
pub const O_NONBLOCK: i32 = 0o4000;
pub const O_DIRECTORY: i32 = 0o200000;
pub const O_CLOEXEC: i32 = 0o2000000;

pub const F_DUPFD: i32 = 0;
pub const F_GETFD: i32 = 1;
pub const F_SETFD: i32 = 2;
pub const F_GETFL: i32 = 3;
pub const F_SETFL: i32 = 4;
pub const F_DUPFD_CLOEXEC: i32 = 1030;
pub const FD_CLOEXEC: i32 = 1;

pub const WNOHANG: i32 = 1;
pub const WUNTRACED: i32 = 2;
pub const WCONTINUED: i32 = 8;

pub const SIGHUP: i32 = 1;
pub const SIGINT: i32 = 2;
pub const SIGQUIT: i32 = 3;
pub const SIGILL: i32 = 4;
pub const SIGTRAP: i32 = 5;
pub const SIGABRT: i32 = 6;
pub const SIGBUS: i32 = 7;
pub const SIGFPE: i32 = 8;
pub const SIGKILL: i32 = 9;
pub const SIGUSR1: i32 = 10;
pub const SIGSEGV: i32 = 11;
pub const SIGUSR2: i32 = 12;
pub const SIGPIPE: i32 = 13;
pub const SIGALRM: i32 = 14;
pub const SIGTERM: i32 = 15;
pub const SIGCHLD: i32 = 17;
pub const SIGCONT: i32 = 18;
pub const SIGSTOP: i32 = 19;
pub const SIGTSTP: i32 = 20;
pub const SIGTTIN: i32 = 21;
pub const SIGTTOU: i32 = 22;
pub const SIGWINCH: i32 = 28;
pub const NSIG: i32 = 65;

pub const SA_RESTART: i32 = 0x1000_0000;
pub const SIG_BLOCK: i32 = 0;
pub const SIG_UNBLOCK: i32 = 1;
pub const SIG_SETMASK: i32 = 2;

pub const EPERM: i32 = 1;
pub const ENOENT: i32 = 2;
pub const ESRCH: i32 = 3;
pub const EINTR: i32 = 4;
pub const E2BIG: i32 = 7;
pub const ENOEXEC: i32 = 8;
pub const EBADF: i32 = 9;
pub const ECHILD: i32 = 10;
pub const EAGAIN: i32 = 11;
pub const EACCES: i32 = 13;
pub const EEXIST: i32 = 17;
pub const ENOTDIR: i32 = 20;
pub const EISDIR: i32 = 21;
pub const EINVAL: i32 = 22;
pub const EMFILE: i32 = 24;
pub const ENOTTY: i32 = 25;
pub const EPIPE: i32 = 32;
pub const ENAMETOOLONG: i32 = 36;
pub const ELOOP: i32 = 40;

pub const POLLIN: i16 = 1;
pub const POLLOUT: i16 = 4;
pub const POLLERR: i16 = 8;
pub const POLLHUP: i16 = 0x10;
pub const POLLNVAL: i16 = 0x20;

pub const R_OK: i32 = 4;
pub const W_OK: i32 = 2;
pub const X_OK: i32 = 1;
pub const F_OK: i32 = 0;

pub const TIOCGWINSZ: u64 = 0x5413;
pub const TCSANOW: i32 = 0;
pub const TCSADRAIN: i32 = 1;
pub const TCSAFLUSH: i32 = 2;

// termios flags
pub const IGNBRK: u32 = 0o1;
pub const BRKINT: u32 = 0o2;
pub const IGNPAR: u32 = 0o4;
pub const PARMRK: u32 = 0o10;
pub const INPCK: u32 = 0o20;
pub const ISTRIP: u32 = 0o40;
pub const INLCR: u32 = 0o100;
pub const IGNCR: u32 = 0o200;
pub const ICRNL: u32 = 0o400;
pub const IXON: u32 = 0o2000;
pub const IXANY: u32 = 0o4000;
pub const IXOFF: u32 = 0o10000;
pub const OPOST: u32 = 0o1;
pub const CSIZE: u32 = 0o60;
pub const CS8: u32 = 0o60;
pub const PARENB: u32 = 0o400;
pub const ISIG: u32 = 0o1;
pub const ICANON: u32 = 0o2;
pub const ECHO: u32 = 0o10;
pub const ECHOE: u32 = 0o20;
pub const ECHOK: u32 = 0o40;
pub const ECHONL: u32 = 0o100;
pub const IEXTEN: u32 = 0o100000;
pub const VINTR: usize = 0;
pub const VQUIT: usize = 1;
pub const VERASE: usize = 2;
pub const VKILL: usize = 3;
pub const VEOF: usize = 4;
pub const VTIME: usize = 5;
pub const VMIN: usize = 6;
pub const VWERASE: usize = 14;
pub const VLNEXT: usize = 15;

pub const RLIMIT_CPU: i32 = 0;
pub const RLIMIT_FSIZE: i32 = 1;
pub const RLIMIT_DATA: i32 = 2;
pub const RLIMIT_STACK: i32 = 3;
pub const RLIMIT_CORE: i32 = 4;
pub const RLIMIT_RSS: i32 = 5;
pub const RLIMIT_NPROC: i32 = 6;
pub const RLIMIT_NOFILE: i32 = 7;
pub const RLIMIT_MEMLOCK: i32 = 8;
pub const RLIMIT_AS: i32 = 9;
pub const RLIMIT_LOCKS: i32 = 10;
pub const RLIMIT_SIGPENDING: i32 = 11;
pub const RLIMIT_MSGQUEUE: i32 = 12;
pub const RLIMIT_NICE: i32 = 13;
pub const RLIMIT_RTPRIO: i32 = 14;
pub const RLIMIT_RTTIME: i32 = 15;
pub const RLIM_INFINITY: u64 = u64::MAX;

pub const REG_EXTENDED: i32 = 1;
pub const REG_ICASE: i32 = 2;

// ---------------------------------------------------------------------------------------------
// structures
// ---------------------------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SigMask(pub [u64; 16]);

#[repr(C)]
pub struct SigAction {
    sa_handler: usize,
    sa_mask: SigMask,
    sa_flags: i32,
    sa_restorer: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Termios {
    pub c_iflag: u32,
    pub c_oflag: u32,
    pub c_cflag: u32,
    pub c_lflag: u32,
    pub c_line: u8,
    pub c_cc: [u8; 32],
    pub c_ispeed: u32,
    pub c_ospeed: u32,
}

#[repr(C)]
struct Winsize {
    row: u16,
    col: u16,
    xpixel: u16,
    ypixel: u16,
}

#[repr(C)]
pub struct Pollfd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

#[repr(C)]
pub struct Timespec {
    pub sec: i64,
    pub nsec: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Rlimit {
    pub cur: u64,
    pub max: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Timeval {
    pub sec: i64,
    pub usec: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Rusage {
    pub utime: Timeval,
    pub stime: Timeval,
    rest: [i64; 14],
}

#[repr(C)]
struct Tm {
    sec: i32,
    min: i32,
    hour: i32,
    mday: i32,
    mon: i32,
    year: i32,
    wday: i32,
    yday: i32,
    isdst: i32,
    gmtoff: i64,
    zone: *const c_char,
}

#[repr(C)]
struct Passwd {
    name: *const c_char,
    passwd: *const c_char,
    uid: u32,
    gid: u32,
    gecos: *const c_char,
    dir: *const c_char,
    shell: *const c_char,
}

#[repr(C)]
struct Utsname {
    fields: [[c_char; 65]; 6],
}

#[repr(C)]
struct RegexT([u64; 8]);

#[repr(C)]
#[derive(Clone, Copy)]
struct RegMatch {
    so: i32,
    eo: i32,
}

#[repr(C)]
#[derive(Default)]
struct Tms {
    utime: i64,
    stime: i64,
    cutime: i64,
    cstime: i64,
}

const _: () = assert!(std::mem::size_of::<SigAction>() == 152);
const _: () = assert!(std::mem::size_of::<Termios>() == 60);
const _: () = assert!(std::mem::size_of::<Tm>() == 56);
const _: () = assert!(std::mem::size_of::<Passwd>() == 48);
const _: () = assert!(std::mem::size_of::<Rusage>() == 144);
const _: () = assert!(std::mem::size_of::<RegexT>() == 64);

extern "C" {
    fn fork() -> c_int;
    fn execve(path: *const c_char, argv: *const *const c_char, envp: *const *const c_char)
        -> c_int;
    fn _exit(status: c_int) -> !;
    fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
    fn getpid() -> c_int;
    fn getppid() -> c_int;
    fn getpgid(pid: c_int) -> c_int;
    fn setpgid(pid: c_int, pgid: c_int) -> c_int;
    fn setsid() -> c_int;
    fn tcgetpgrp(fd: c_int) -> c_int;
    fn tcsetpgrp(fd: c_int, pgrp: c_int) -> c_int;
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn getgid() -> u32;
    fn getegid() -> u32;
    fn getgroups(n: c_int, list: *mut u32) -> c_int;
    fn umask(mask: u32) -> u32;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, n: usize) -> isize;
    fn dup(fd: c_int) -> c_int;
    fn dup2(a: c_int, b: c_int) -> c_int;
    fn pipe2(fds: *mut c_int, flags: c_int) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn ioctl(fd: c_int, req: u64, ...) -> c_int;
    fn lseek(fd: c_int, off: i64, whence: c_int) -> i64;
    fn isatty(fd: c_int) -> c_int;
    fn ttyname(fd: c_int) -> *const c_char;
    fn faccessat(dirfd: c_int, path: *const c_char, mode: c_int, flags: c_int) -> c_int;
    fn sigaction(sig: c_int, act: *const SigAction, old: *mut SigAction) -> c_int;
    fn sigprocmask(how: c_int, set: *const SigMask, old: *mut SigMask) -> c_int;
    fn sigemptyset(set: *mut SigMask) -> c_int;
    fn sigfillset(set: *mut SigMask) -> c_int;
    fn sigaddset(set: *mut SigMask, sig: c_int) -> c_int;
    fn sigdelset(set: *mut SigMask, sig: c_int) -> c_int;
    fn sigsuspend(set: *const SigMask) -> c_int;
    fn ppoll(fds: *mut Pollfd, n: u64, ts: *const Timespec, mask: *const SigMask) -> c_int;
    fn tcgetattr(fd: c_int, t: *mut Termios) -> c_int;
    fn tcsetattr(fd: c_int, act: c_int, t: *const Termios) -> c_int;
    fn getrlimit(res: c_int, r: *mut Rlimit) -> c_int;
    fn setrlimit(res: c_int, r: *const Rlimit) -> c_int;
    fn getrusage(who: c_int, r: *mut Rusage) -> c_int;
    fn gethostname(buf: *mut c_char, n: usize) -> c_int;
    fn getpwnam(name: *const c_char) -> *const Passwd;
    fn getpwuid(uid: u32) -> *const Passwd;
    fn localtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm;
    fn tzset();
    fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    fn unsetenv(name: *const c_char) -> c_int;
    fn gmtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm;
    fn strftime(buf: *mut c_char, max: usize, fmt: *const c_char, tm: *const Tm) -> usize;
    fn sysconf(name: c_int) -> i64;
    fn times(buf: *mut Tms) -> i64;
    fn uname(buf: *mut Utsname) -> c_int;
    fn setlocale(cat: c_int, locale: *const c_char) -> *const c_char;
    fn regcomp(re: *mut RegexT, pat: *const c_char, flags: c_int) -> c_int;
    fn regexec(
        re: *const RegexT,
        s: *const c_char,
        n: usize,
        m: *mut RegMatch,
        flags: c_int,
    ) -> c_int;
    fn regerror(code: c_int, re: *const RegexT, buf: *mut c_char, size: usize) -> usize;
    fn regfree(re: *mut RegexT);
    fn mkfifo(path: *const c_char, mode: u32) -> c_int;
    fn alarm(seconds: u32) -> u32;
    fn setresuid(r: u32, e: u32, s: u32) -> c_int;
    fn setresgid(r: u32, e: u32, s: u32) -> c_int;
    fn nl_langinfo(item: c_int) -> *const c_char;
}

// ---------------------------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------------------------

pub fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn cvt(r: c_int) -> io::Result<c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

/// The text of an `errno` value in the style of `strerror`, without the capitalisation Rust adds
/// and without the " (os error N)" suffix.
pub fn strerror(code: i32) -> String {
    let s = io::Error::from_raw_os_error(code).to_string();
    match s.find(" (os error") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

pub fn io_message(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(c) => strerror(c),
        None => e.to_string(),
    }
}

// ---------------------------------------------------------------------------------------------
// processes
// ---------------------------------------------------------------------------------------------

pub fn getpid_() -> Pid {
    unsafe { getpid() }
}
pub fn getppid_() -> Pid {
    unsafe { getppid() }
}
pub fn getpgid_(pid: Pid) -> Pid {
    unsafe { getpgid(pid) }
}
pub fn setpgid_(pid: Pid, pgid: Pid) -> io::Result<()> {
    cvt(unsafe { setpgid(pid, pgid) }).map(|_| ())
}
pub fn setsid_() -> io::Result<Pid> {
    cvt(unsafe { setsid() })
}
pub fn tcgetpgrp_(fd: Fd) -> io::Result<Pid> {
    cvt(unsafe { tcgetpgrp(fd) })
}
pub fn tcsetpgrp_(fd: Fd, pgrp: Pid) -> io::Result<()> {
    cvt(unsafe { tcsetpgrp(fd, pgrp) }).map(|_| ())
}
pub fn kill_(pid: Pid, sig: i32) -> io::Result<()> {
    cvt(unsafe { kill(pid, sig) }).map(|_| ())
}
pub fn getuid_() -> u32 {
    unsafe { getuid() }
}
pub fn geteuid_() -> u32 {
    unsafe { geteuid() }
}
pub fn getgid_() -> u32 {
    unsafe { getgid() }
}
pub fn getegid_() -> u32 {
    unsafe { getegid() }
}
pub fn groups() -> Vec<u32> {
    unsafe {
        let n = getgroups(0, std::ptr::null_mut());
        if n <= 0 {
            return Vec::new();
        }
        let mut v = vec![0u32; n as usize];
        let m = getgroups(n, v.as_mut_ptr());
        v.truncate(m.max(0) as usize);
        v
    }
}
pub fn setresuid_(r: u32, e: u32, s: u32) -> io::Result<()> {
    cvt(unsafe { setresuid(r, e, s) }).map(|_| ())
}
pub fn setresgid_(r: u32, e: u32, s: u32) -> io::Result<()> {
    cvt(unsafe { setresgid(r, e, s) }).map(|_| ())
}
pub fn umask_(mask: u32) -> u32 {
    unsafe { umask(mask) }
}
pub fn alarm_(secs: u32) -> u32 {
    unsafe { alarm(secs) }
}

/// Forks. Returns 0 in the child and the child's pid in the parent.
pub fn fork_() -> io::Result<Pid> {
    cvt(unsafe { fork() })
}

pub fn exit_now(code: i32) -> ! {
    unsafe { _exit(code) }
}

/// Replaces the process image. Only returns on failure.
pub fn exec(path: &CStr, argv: &[CString], envp: &[CString]) -> io::Error {
    let mut a: Vec<*const c_char> = argv.iter().map(|s| s.as_ptr()).collect();
    a.push(std::ptr::null());
    let mut e: Vec<*const c_char> = envp.iter().map(|s| s.as_ptr()).collect();
    e.push(std::ptr::null());
    unsafe {
        execve(path.as_ptr(), a.as_ptr(), e.as_ptr());
    }
    io::Error::last_os_error()
}

/// `waitpid`; `None` when `WNOHANG` was given and nothing changed.
pub fn waitpid_(pid: Pid, flags: i32) -> io::Result<Option<(Pid, i32)>> {
    let mut status: c_int = 0;
    let r = unsafe { waitpid(pid, &mut status, flags) };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else if r == 0 {
        Ok(None)
    } else {
        Ok(Some((r, status)))
    }
}

pub fn wifexited(s: i32) -> bool {
    s & 0x7f == 0
}
pub fn wexitstatus(s: i32) -> i32 {
    (s >> 8) & 0xff
}
pub fn wifsignaled(s: i32) -> bool {
    ((s & 0x7f) + 1) as i8 >> 1 > 0
}
pub fn wtermsig(s: i32) -> i32 {
    s & 0x7f
}
pub fn wifstopped(s: i32) -> bool {
    s & 0xff == 0x7f
}
pub fn wstopsig(s: i32) -> i32 {
    (s >> 8) & 0xff
}
pub fn wifcontinued(s: i32) -> bool {
    s == 0xffff
}
pub fn wcoredump(s: i32) -> bool {
    s & 0x80 != 0
}

// ---------------------------------------------------------------------------------------------
// files and descriptors
// ---------------------------------------------------------------------------------------------

pub fn open_(path: &CStr, flags: i32, mode: u32) -> io::Result<Fd> {
    loop {
        let r = unsafe { open(path.as_ptr(), flags, mode) };
        if r < 0 && errno() == EINTR {
            continue;
        }
        return cvt(r);
    }
}
pub fn close_(fd: Fd) {
    unsafe {
        close(fd);
    }
}
pub fn dup_(fd: Fd) -> io::Result<Fd> {
    cvt(unsafe { dup(fd) })
}
pub fn dup2_(a: Fd, b: Fd) -> io::Result<Fd> {
    loop {
        let r = unsafe { dup2(a, b) };
        if r < 0 && errno() == EINTR {
            continue;
        }
        return cvt(r);
    }
}
/// A pipe whose ends close on exec.
pub fn pipe_() -> io::Result<(Fd, Fd)> {
    let mut fds = [0 as c_int; 2];
    cvt(unsafe { pipe2(fds.as_mut_ptr(), O_CLOEXEC) })?;
    Ok((fds[0], fds[1]))
}
/// Duplicates `fd` onto the lowest free descriptor `>= min`.
pub fn dup_min(fd: Fd, min: Fd, cloexec: bool) -> io::Result<Fd> {
    cvt(unsafe { fcntl(fd, if cloexec { F_DUPFD_CLOEXEC } else { F_DUPFD }, min) })
}
pub fn set_cloexec(fd: Fd, on: bool) {
    unsafe {
        let f = fcntl(fd, F_GETFD);
        if f >= 0 {
            let n = if on { f | FD_CLOEXEC } else { f & !FD_CLOEXEC };
            if n != f {
                fcntl(fd, F_SETFD, n);
            }
        }
    }
}
pub fn fd_is_open(fd: Fd) -> bool {
    unsafe { fcntl(fd, F_GETFD) >= 0 }
}
pub fn set_nonblock(fd: Fd, on: bool) {
    unsafe {
        let f = fcntl(fd, F_GETFL);
        if f >= 0 {
            fcntl(
                fd,
                F_SETFL,
                if on { f | O_NONBLOCK } else { f & !O_NONBLOCK },
            );
        }
    }
}
pub fn fd_flags(fd: Fd) -> i32 {
    unsafe { fcntl(fd, F_GETFL) }
}
pub fn read_(fd: Fd, buf: &mut [u8]) -> io::Result<usize> {
    let r = unsafe { read(fd, buf.as_mut_ptr() as *mut c_void, buf.len()) };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r as usize)
    }
}
/// Reads, retrying when a signal arrives unless `stop` says the caller wants to see it.
pub fn read_retry(fd: Fd, buf: &mut [u8], stop: &dyn Fn() -> bool) -> io::Result<usize> {
    loop {
        match read_(fd, buf) {
            Err(e) if e.raw_os_error() == Some(EINTR) => {
                if stop() {
                    return Err(e);
                }
            }
            other => return other,
        }
    }
}
pub fn write_(fd: Fd, buf: &[u8]) -> io::Result<usize> {
    let r = unsafe { write(fd, buf.as_ptr() as *const c_void, buf.len()) };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r as usize)
    }
}
/// Writes everything, retrying on interruption, partial writes and full non-blocking pipes.
pub fn write_all(fd: Fd, mut buf: &[u8]) -> io::Result<()> {
    while !buf.is_empty() {
        match write_(fd, buf) {
            Ok(0) => return Err(io::Error::from_raw_os_error(EIO_)),
            Ok(n) => buf = &buf[n..],
            Err(e) => match e.raw_os_error() {
                Some(EINTR) => continue,
                Some(EAGAIN) => {
                    let mut p = [Pollfd {
                        fd,
                        events: POLLOUT,
                        revents: 0,
                    }];
                    unsafe {
                        ppoll(p.as_mut_ptr(), 1, std::ptr::null(), std::ptr::null());
                    }
                }
                _ => return Err(e),
            },
        }
    }
    Ok(())
}
const EIO_: i32 = 5;

pub fn seek(fd: Fd, off: i64, whence: i32) -> io::Result<i64> {
    let r = unsafe { lseek(fd, off, whence) };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}
pub fn isatty_(fd: Fd) -> bool {
    unsafe { isatty(fd) == 1 }
}
/// The terminal attributes of `fd`.
pub fn tcgetattr_(fd: Fd) -> io::Result<Termios> {
    unsafe {
        let mut t: Termios = std::mem::zeroed();
        if tcgetattr(fd, &mut t) < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(t)
        }
    }
}

pub fn tcsetattr_(fd: Fd, action: i32, t: &Termios) -> io::Result<()> {
    unsafe {
        if tcsetattr(fd, action, t) < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

pub fn ttyname_(fd: Fd) -> Option<String> {
    unsafe {
        let p = ttyname(fd);
        if p.is_null() {
            None
        } else {
            Some(crate::bytes::decode(CStr::from_ptr(p).to_bytes()))
        }
    }
}
/// Access check with the effective user and group, like `test -r`.
pub fn access(path: &CStr, mode: i32) -> bool {
    unsafe { faccessat(-100, path.as_ptr(), mode, 0x200) == 0 }
}
pub fn mkfifo_(path: &CStr, mode: u32) -> io::Result<()> {
    cvt(unsafe { mkfifo(path.as_ptr(), mode) }).map(|_| ())
}

/// Waits until one of `fds` is readable (or hung up), `timeout_ms` passes (negative: forever)
/// or a signal arrives. Signals in `unblocked`'s complement stay blocked for the wait.
/// Returns a bit mask of ready descriptors (bit `i` for `fds[i]`); `Err(Interrupted)` on a signal.
pub fn wait_readable(fds: &[Fd], timeout_ms: i32, unblocked: Option<&SigMask>) -> io::Result<u32> {
    let mut p: Vec<Pollfd> = fds
        .iter()
        .map(|&fd| Pollfd {
            fd,
            events: POLLIN,
            revents: 0,
        })
        .collect();
    let ts = Timespec {
        sec: (timeout_ms / 1000) as i64,
        nsec: ((timeout_ms % 1000) as i64) * 1_000_000,
    };
    let tsp = if timeout_ms < 0 {
        std::ptr::null()
    } else {
        &ts as *const Timespec
    };
    let mask = unblocked
        .map(|m| m as *const SigMask)
        .unwrap_or(std::ptr::null());
    let r = unsafe { ppoll(p.as_mut_ptr(), p.len() as u64, tsp, mask) };
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut bits = 0u32;
    for (i, e) in p.iter().enumerate() {
        if e.revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL) != 0 {
            bits |= 1 << i;
        }
    }
    Ok(bits)
}

// ---------------------------------------------------------------------------------------------
// signals
// ---------------------------------------------------------------------------------------------

impl SigMask {
    pub fn empty() -> SigMask {
        let mut m = SigMask([0; 16]);
        unsafe {
            sigemptyset(&mut m);
        }
        m
    }
    pub fn full() -> SigMask {
        let mut m = SigMask([0; 16]);
        unsafe {
            sigfillset(&mut m);
        }
        m
    }
    pub fn add(&mut self, sig: i32) {
        unsafe {
            sigaddset(self, sig);
        }
    }
    pub fn remove(&mut self, sig: i32) {
        unsafe {
            sigdelset(self, sig);
        }
    }
}

#[derive(Clone, Copy)]
pub enum Disposition {
    Default,
    Ignore,
    Catch(extern "C" fn(c_int)),
}

impl PartialEq for Disposition {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Default, Self::Default) | (Self::Ignore, Self::Ignore) => true,
            (Self::Catch(a), Self::Catch(b)) => std::ptr::fn_addr_eq(*a, *b),
            _ => false,
        }
    }
}

impl Eq for Disposition {}

pub fn set_disposition(sig: i32, d: Disposition) -> io::Result<()> {
    let handler = match d {
        Disposition::Default => 0usize,
        Disposition::Ignore => 1usize,
        Disposition::Catch(f) => f as usize,
    };
    let act = SigAction {
        sa_handler: handler,
        sa_mask: SigMask::empty(),
        sa_flags: 0,
        sa_restorer: 0,
    };
    cvt(unsafe { sigaction(sig, &act, std::ptr::null_mut()) }).map(|_| ())
}

/// The current disposition of `sig` (catching handlers other than ours are reported as `Default`).
pub fn get_disposition(sig: i32) -> Disposition {
    let mut old = SigAction {
        sa_handler: 0,
        sa_mask: SigMask::empty(),
        sa_flags: 0,
        sa_restorer: 0,
    };
    unsafe {
        sigaction(sig, std::ptr::null(), &mut old);
    }
    match old.sa_handler {
        0 => Disposition::Default,
        1 => Disposition::Ignore,
        f => Disposition::Catch(unsafe { std::mem::transmute::<usize, extern "C" fn(c_int)>(f) }),
    }
}

pub fn sigmask(how: i32, set: &SigMask) -> SigMask {
    let mut old = SigMask::empty();
    unsafe {
        sigprocmask(how, set, &mut old);
    }
    old
}

pub fn current_mask() -> SigMask {
    let mut old = SigMask::empty();
    unsafe {
        sigprocmask(SIG_BLOCK, std::ptr::null(), &mut old);
    }
    old
}

pub fn block_all_signals() -> SigMask {
    sigmask(SIG_SETMASK, &SigMask::full())
}

pub fn sigsuspend_(mask: &SigMask) {
    unsafe {
        sigsuspend(mask);
    }
}

// ---------------------------------------------------------------------------------------------
// terminals
// ---------------------------------------------------------------------------------------------

pub fn tc_get(fd: Fd) -> io::Result<Termios> {
    let mut t = unsafe { std::mem::zeroed::<Termios>() };
    cvt(unsafe { tcgetattr(fd, &mut t) })?;
    Ok(t)
}
pub fn tc_set(fd: Fd, action: i32, t: &Termios) -> io::Result<()> {
    loop {
        let r = unsafe { tcsetattr(fd, action, t) };
        if r < 0 && errno() == EINTR {
            continue;
        }
        return cvt(r).map(|_| ());
    }
}
/// (rows, columns) of the terminal on `fd`.
pub fn winsize(fd: Fd) -> Option<(u16, u16)> {
    let mut w = Winsize {
        row: 0,
        col: 0,
        xpixel: 0,
        ypixel: 0,
    };
    let r = unsafe { ioctl(fd, TIOCGWINSZ, &mut w as *mut Winsize) };
    if r == 0 && w.col > 0 && w.row > 0 {
        Some((w.row, w.col))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------------------------
// resource limits, times, identity
// ---------------------------------------------------------------------------------------------

pub fn get_rlimit(res: i32) -> io::Result<Rlimit> {
    let mut r = Rlimit::default();
    cvt(unsafe { getrlimit(res, &mut r) })?;
    Ok(r)
}
pub fn set_rlimit(res: i32, r: Rlimit) -> io::Result<()> {
    cvt(unsafe { setrlimit(res, &r) }).map(|_| ())
}
/// Resource usage of `self_` (true) or of waited-for children (false).
pub fn rusage(self_: bool) -> Rusage {
    let mut r = Rusage::default();
    unsafe {
        getrusage(if self_ { 0 } else { -1 }, &mut r);
    }
    r
}
/// (user, system, children user, children system) in clock ticks, and the ticks per second.
pub fn process_times() -> ([i64; 4], i64) {
    let mut t = Tms::default();
    unsafe {
        times(&mut t);
        ([t.utime, t.stime, t.cutime, t.cstime], sysconf(2).max(1))
    }
}

pub fn hostname() -> String {
    let mut buf = [0 as c_char; 256];
    unsafe {
        if gethostname(buf.as_mut_ptr(), buf.len() - 1) == 0 {
            return crate::bytes::decode(CStr::from_ptr(buf.as_ptr()).to_bytes());
        }
    }
    String::from("localhost")
}

/// (sysname, nodename, release, version, machine)
pub fn uname_() -> [String; 5] {
    let mut u = Utsname {
        fields: [[0; 65]; 6],
    };
    let mut out: [String; 5] = Default::default();
    unsafe {
        if uname(&mut u) == 0 {
            for (i, slot) in out.iter_mut().enumerate() {
                *slot = crate::bytes::decode(CStr::from_ptr(u.fields[i].as_ptr()).to_bytes());
            }
        }
    }
    out
}

pub struct Pw {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub dir: String,
    pub shell: String,
}

unsafe fn pw_from(p: *const Passwd) -> Option<Pw> {
    if p.is_null() {
        return None;
    }
    let s = |q: *const c_char| {
        if q.is_null() {
            String::new()
        } else {
            crate::bytes::decode(CStr::from_ptr(q).to_bytes())
        }
    };
    let p = &*p;
    Some(Pw {
        name: s(p.name),
        uid: p.uid,
        gid: p.gid,
        gecos: s(p.gecos),
        dir: s(p.dir),
        shell: s(p.shell),
    })
}

pub fn getpw_by_name(name: &str) -> Option<Pw> {
    let c = crate::bytes::cstring(name);
    unsafe { pw_from(getpwnam(c.as_ptr())) }
}
pub fn getpw_by_uid(uid: u32) -> Option<Pw> {
    unsafe { pw_from(getpwuid(uid)) }
}

static UTF8_LOCALE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Switches the C library to the locale named by the environment.
pub fn init_locale() {
    unsafe {
        setlocale(6, b"\0".as_ptr() as *const c_char);
    }
    detect_utf8();
}

/// Re-reads the locale after `LC_*` or `LANG` changed in the shell.
pub fn reload_locale() {
    init_locale();
}

fn detect_utf8() {
    // CODESET is nl_langinfo item 14
    let name = unsafe {
        let p = nl_langinfo(14);
        if p.is_null() {
            String::new()
        } else {
            CStr::from_ptr(p).to_string_lossy().to_ascii_uppercase()
        }
    };
    UTF8_LOCALE.store(
        name == "UTF-8" || name == "UTF8",
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Whether the active locale's character set is UTF-8.
pub fn utf8_locale() -> bool {
    UTF8_LOCALE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Makes the C library's idea of the time zone follow the shell's `TZ` (`None`: unset).
/// The shell keeps its variables apart from the process environment, so this is the one place
/// where `TZ` is copied over, and only when it changed.
pub fn set_timezone(tz: Option<&str>) {
    use std::sync::Mutex;
    static CURRENT: Mutex<Option<Option<String>>> = Mutex::new(None);
    let mut cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    let want = tz.map(|s| s.to_string());
    if cur.as_ref() == Some(&want) {
        return;
    }
    unsafe {
        let name = crate::bytes::cstring("TZ");
        match &want {
            Some(v) => {
                let val = crate::bytes::cstring(v);
                setenv(name.as_ptr(), val.as_ptr(), 1);
            }
            None => {
                unsetenv(name.as_ptr());
            }
        }
        tzset();
    }
    *cur = Some(want);
}

/// Broken-down local (or UTC) time formatted by `strftime`.
pub fn format_time(fmt: &str, secs: i64, utc: bool) -> String {
    if fmt.is_empty() {
        return String::new();
    }
    let cfmt = crate::bytes::cstring(fmt);
    unsafe {
        let mut tm: Tm = std::mem::zeroed();
        let ok = if utc {
            gmtime_r(&secs, &mut tm)
        } else {
            localtime_r(&secs, &mut tm)
        };
        if ok.is_null() {
            return String::new();
        }
        let mut size = 256usize;
        loop {
            let mut buf = vec![0u8; size];
            let n = strftime(buf.as_mut_ptr() as *mut c_char, size, cfmt.as_ptr(), &tm);
            if n > 0 || size > 8192 {
                buf.truncate(n);
                return crate::bytes::decode(&buf);
            }
            size *= 4;
        }
    }
}

/// Seconds east of UTC at `secs` and whether daylight saving applies.
pub fn local_offset(secs: i64) -> (i64, bool) {
    unsafe {
        let mut tm: Tm = std::mem::zeroed();
        if localtime_r(&secs, &mut tm).is_null() {
            return (0, false);
        }
        (tm.gmtoff, tm.isdst > 0)
    }
}

/// (year, month 1-12, day, hour, minute, second, weekday 0=Sunday, yearday) in local time.
pub fn local_time(secs: i64) -> [i32; 8] {
    unsafe {
        let mut tm: Tm = std::mem::zeroed();
        if localtime_r(&secs, &mut tm).is_null() {
            return [1970, 1, 1, 0, 0, 0, 4, 0];
        }
        [
            tm.year + 1900,
            tm.mon + 1,
            tm.mday,
            tm.hour,
            tm.min,
            tm.sec,
            tm.wday,
            tm.yday,
        ]
    }
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// POSIX regular expressions
// ---------------------------------------------------------------------------------------------

pub struct Regex {
    re: Box<RegexT>,
    groups: usize,
}

impl Regex {
    pub fn new(pattern: &str, icase: bool) -> Result<Regex, String> {
        let c = crate::bytes::cstring(pattern);
        let mut re = Box::new(RegexT([0; 8]));
        let code = unsafe {
            regcomp(
                &mut *re,
                c.as_ptr(),
                REG_EXTENDED | if icase { REG_ICASE } else { 0 },
            )
        };
        if code != 0 {
            let mut buf = [0 as c_char; 256];
            let n = unsafe { regerror(code, &*re, buf.as_mut_ptr(), buf.len()) };
            let _ = n;
            let msg = unsafe { CStr::from_ptr(buf.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            return Err(msg);
        }
        // `re_nsub` follows the six leading words of glibc's `struct re_pattern_buffer`
        let groups = re.0[6] as usize;
        Ok(Regex { re, groups })
    }

    /// Byte offsets of the whole match and of every group (`None` for groups that did not take part).
    pub fn find(&self, text: &str) -> Option<Vec<Option<(usize, usize)>>> {
        let bytes = crate::bytes::encode(text);
        let mut c = bytes;
        c.retain(|&b| b != 0);
        c.push(0);
        let n = self.groups + 1;
        let mut m = vec![RegMatch { so: -1, eo: -1 }; n];
        let r = unsafe { regexec(&*self.re, c.as_ptr() as *const c_char, n, m.as_mut_ptr(), 0) };
        if r != 0 {
            return None;
        }
        Some(
            m.iter()
                .map(|x| {
                    if x.so < 0 {
                        None
                    } else {
                        Some((x.so as usize, x.eo as usize))
                    }
                })
                .collect(),
        )
    }

    pub fn group_count(&self) -> usize {
        self.groups
    }
}

impl Drop for Regex {
    fn drop(&mut self) {
        unsafe {
            regfree(&mut *self.re);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regex_groups() {
        let r = Regex::new("(a+)(b)?c", false).unwrap();
        assert_eq!(r.group_count(), 2);
        let m = r.find("xaaac").unwrap();
        assert_eq!(m[0], Some((1, 5)));
        assert_eq!(m[1], Some((1, 4)));
        assert_eq!(m[2], None);
    }

    #[test]
    fn pipe_round_trip() {
        let (r, w) = pipe_().unwrap();
        write_all(w, b"hi").unwrap();
        let mut b = [0u8; 8];
        assert_eq!(read_(r, &mut b).unwrap(), 2);
        close_(r);
        close_(w);
    }
}

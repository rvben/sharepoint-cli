//! The browser runs the terminal in raw mode; a termination signal must still
//! hand the terminal back in its normal state, and a terminal that goes away
//! must end the browser.
#![cfg(unix)]

use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const ENTER_ALTERNATE_SCREEN: &[u8] = b"\x1b[?1049h";
const LEAVE_ALTERNATE_SCREEN: &[u8] = b"\x1b[?1049l";

fn open_pty() -> (OwnedFd, OwnedFd) {
    let (mut master, mut slave) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: 30,
        ws_col: 100,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            // A raw pointer: the size is `*mut` on macOS and `*const` on Linux.
            &raw mut size,
        )
    };
    assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
    // Kept out of the browser, which otherwise holds the master open itself
    // and never sees its terminal close.
    for fd in [master, slave] {
        let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        assert_eq!(rc, 0, "fcntl: {}", std::io::Error::last_os_error());
    }
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn local_modes(fd: &OwnedFd) -> libc::tcflag_t {
    let mut termios = unsafe { std::mem::zeroed::<libc::termios>() };
    let rc = unsafe { libc::tcgetattr(fd.as_raw_fd(), &mut termios) };
    assert_eq!(rc, 0, "tcgetattr: {}", std::io::Error::last_os_error());
    termios.c_lflag
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// A browser running in a pty, with the pty's output collected on a thread.
struct Browser {
    child: Child,
    _home: tempfile::TempDir,
    master: Option<OwnedFd>,
    slave: Option<OwnedFd>,
    /// The pty's modes before the browser took it over.
    cooked: libc::tcflag_t,
    /// The status flags of the pty's handle, which the browser shares, as
    /// they were before the browser started.
    flags: libc::c_int,
    output: Vec<u8>,
    chunks: mpsc::Receiver<Vec<u8>>,
    stop_reading: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

impl Browser {
    /// Starts the browser and waits until it has taken over the terminal.
    /// As the pty's controlling process, it gets the SIGHUP a real terminal
    /// sends when it closes.
    fn start(controlling: bool) -> Self {
        let home = tempfile::tempdir().unwrap();
        let (master, slave) = open_pty();
        let cooked = local_modes(&slave);
        let flags = status_flags(&slave);
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("sharepoint"));
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if name.starts_with("SHAREPOINT_") || name.starts_with("MICROSOFT_") {
                cmd.env_remove(key);
            }
        }
        cmd.arg("tui")
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path())
            .env("XDG_CACHE_HOME", home.path())
            .env("TERM", "xterm-256color")
            // An unroutable endpoint: the site list fails in the UI, which
            // is enough to have the browser running.
            .env("MICROSOFT_GRAPH_ENDPOINT", "http://127.0.0.1:9")
            .env("MICROSOFT_LOGIN_ENDPOINT", "http://127.0.0.1:9")
            .env("SHAREPOINT_ACCESS_TOKEN", "test-token")
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave.try_clone().unwrap()));
        if controlling {
            // SAFETY: setsid and ioctl are async-signal-safe.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() < 0
                        || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) < 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let child = cmd.spawn().unwrap();

        // The reader polls, so that it can let go of the master on request.
        let (tx, chunks) = mpsc::channel::<Vec<u8>>();
        let stop_reading = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stop_reading);
        let mut file = File::from(master.try_clone().unwrap());
        let reader = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while !stop.load(Ordering::Relaxed) {
                let mut fds = libc::pollfd {
                    fd: file.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                if unsafe { libc::poll(&mut fds, 1, 20) } <= 0 {
                    continue;
                }
                match file.read(&mut buf) {
                    Ok(n) if n > 0 && tx.send(buf[..n].to_vec()).is_ok() => {}
                    _ => break,
                }
            }
        });
        let mut browser = Self {
            child,
            _home: home,
            master: Some(master),
            slave: Some(slave),
            cooked,
            flags,
            output: Vec::new(),
            chunks,
            stop_reading,
            reader: Some(reader),
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while !contains(&browser.output, ENTER_ALTERNATE_SCREEN) {
            let left = deadline.saturating_duration_since(Instant::now());
            match browser.chunks.recv_timeout(left) {
                Ok(chunk) => browser.output.extend(chunk),
                Err(_) => panic!(
                    "the browser never started: {}",
                    String::from_utf8_lossy(&browser.output)
                ),
            }
        }
        // Let the first frames draw, as a user would see them.
        std::thread::sleep(Duration::from_millis(300));
        browser
    }

    fn slave(&self) -> &OwnedFd {
        self.slave.as_ref().expect("the terminal is still open")
    }

    /// Closes the terminal: every copy of the pty outside the browser.
    fn hang_up(mut self) -> (ExitStatus, Duration) {
        self.stop_reading.store(true, Ordering::Relaxed);
        self.reader.take().unwrap().join().unwrap();
        self.slave = None;
        self.master = None;
        let started = Instant::now();
        (wait(&mut self.child), started.elapsed())
    }

    fn type_bytes(&self, bytes: &[u8]) {
        let mut master = File::from(self.master.as_ref().unwrap().try_clone().unwrap());
        std::io::Write::write_all(&mut master, bytes).unwrap();
    }

    /// Collects output until it shows `text`, failing after a few seconds.
    fn wait_for(&mut self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !contains(&self.output, text.as_bytes()) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.chunks.recv_timeout(left) {
                Ok(chunk) => self.output.extend(chunk),
                Err(_) => panic!("{text:?} never appeared"),
            }
        }
    }

    fn collect_output(&mut self) {
        while let Ok(chunk) = self.chunks.recv_timeout(Duration::from_millis(200)) {
            self.output.extend(chunk);
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stop_reading.store(true, Ordering::Relaxed);
    }
}

/// The browser's exit status, failing the test if it keeps running.
fn wait(child: &mut Child) -> ExitStatus {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the browser kept running"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stop_with(signal: libc::c_int) {
    let mut browser = Browser::start(false);
    let cooked = browser.cooked;
    assert_ne!(
        cooked & libc::ICANON,
        0,
        "a new pty starts in canonical mode"
    );
    assert_eq!(
        local_modes(browser.slave()) & libc::ICANON,
        0,
        "the browser runs in raw mode"
    );

    unsafe { libc::kill(browser.child.id() as libc::pid_t, signal) };
    let status = wait(&mut browser.child);
    browser.collect_output();

    let modes = local_modes(browser.slave());
    assert_eq!(
        modes & (libc::ICANON | libc::ECHO),
        cooked & (libc::ICANON | libc::ECHO),
        "the terminal is left in raw mode"
    );
    assert!(
        contains(&browser.output, LEAVE_ALTERNATE_SCREEN),
        "the alternate screen is never left"
    );
    assert!(
        !status.success(),
        "a signalled browser does not report success"
    );
}

#[test]
fn sigterm_restores_the_terminal() {
    stop_with(libc::SIGTERM);
}

#[test]
fn sighup_restores_the_terminal() {
    stop_with(libc::SIGHUP);
}

/// Sent by another process; Ctrl+C typed in the browser is a key press.
#[test]
fn sigint_restores_the_terminal() {
    stop_with(libc::SIGINT);
}

fn ends_when_the_terminal_closes(controlling: bool) {
    let browser = Browser::start(controlling);
    let (status, took) = browser.hang_up();
    assert!(
        took < Duration::from_secs(1),
        "the browser took {took:?} to notice the closed terminal"
    );
    assert_eq!(
        status.code(),
        Some(1),
        "a closed terminal ends the browser with an error"
    );
}

/// A terminal window closed under the browser's shell: nothing signals the
/// browser, and reads from the terminal return end-of-file at once.
#[test]
fn a_closed_terminal_ends_the_browser() {
    ends_when_the_terminal_closes(false);
}

/// A terminal closed under the browser itself, which also gets SIGHUP.
#[test]
fn a_hung_up_controlling_terminal_ends_the_browser() {
    ends_when_the_terminal_closes(true);
}

/// CPU time a process has used so far, from `/proc`: Linux's `ps` prints it
/// in whole seconds only.
#[cfg(target_os = "linux")]
fn cpu_time(pid: u32) -> Duration {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    // The command name in parentheses may contain spaces; the fields after it
    // start with the state (field 3), so utime and stime (14 and 15) follow
    // at 11 and 12.
    let after_name = &stat[stat.rfind(')').expect("stat names the command") + 1..];
    let fields: Vec<&str> = after_name.split_whitespace().collect();
    let ticks: u64 = fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap();
    let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    assert!(per_second > 0, "sysconf(_SC_CLK_TCK) failed");
    Duration::from_secs_f64(ticks as f64 / per_second as f64)
}

/// CPU time a process has used so far, from the kernel: `ps` may not be on
/// `PATH`, and a `ps` without Apple's entitlement (a Nix build's) cannot read
/// it.
#[cfg(target_os = "macos")]
fn cpu_time(pid: u32) -> Duration {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v0>::zeroed();
    let status = unsafe {
        libc::proc_pid_rusage(
            pid.try_into().unwrap(),
            libc::RUSAGE_INFO_V0,
            usage.as_mut_ptr().cast(),
        )
    };
    assert_eq!(
        status,
        0,
        "proc_pid_rusage: {}",
        std::io::Error::last_os_error()
    );
    let usage = unsafe { usage.assume_init() };
    // The times count ticks of the kernel's time base. The kernel's own
    // frequency converts them: the Mach timebase a process sees under
    // Rosetta is not the one the ticks were counted in.
    let mut per_second: u64 = 0;
    let mut size = size_of::<u64>();
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.tbfrequency".as_ptr(),
            (&raw mut per_second).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    assert!(
        status == 0 && per_second > 0,
        "hw.tbfrequency: {}",
        std::io::Error::last_os_error()
    );
    let ticks = u128::from(usage.ri_user_time + usage.ri_system_time);
    let nanos = ticks * 1_000_000_000 / u128::from(per_second);
    Duration::from_nanos(nanos.try_into().unwrap())
}

/// This process's CPU time by its own clock, which `cpu_time` must agree
/// with.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn own_cpu_clock() -> Duration {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let status = unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut now) };
    assert_eq!(
        status,
        0,
        "clock_gettime: {}",
        std::io::Error::last_os_error()
    );
    Duration::new(
        now.tv_sec.try_into().unwrap(),
        now.tv_nsec.try_into().unwrap(),
    )
}

/// The CPU time the idle check reads is the time a process really used, so
/// a low reading there means the browser slept: spinning for a second of
/// this process's own CPU clock reads as that second, within a tolerance
/// for clock ticks and the moments between the two readings.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn cpu_time_reads_the_time_a_process_used() {
    let pid = std::process::id();
    let measured_before = cpu_time(pid);
    let own_before = own_cpu_clock();
    let mut own_used = Duration::ZERO;
    while own_used < Duration::from_secs(1) {
        own_used = own_cpu_clock() - own_before;
    }
    let measured = cpu_time(pid) - measured_before;
    let tolerance = Duration::from_millis(100);
    assert!(
        measured + tolerance >= own_used && measured <= own_used + tolerance,
        "used {own_used:?} by its own clock, measured {measured:?}"
    );
}

/// Waiting for a key sleeps: the browser does not spin while nothing happens.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn an_idle_browser_sleeps() {
    let browser = Browser::start(false);
    let pid = browser.child.id();
    let before = cpu_time(pid);
    std::thread::sleep(Duration::from_secs(2));
    let used = cpu_time(pid) - before;
    assert!(
        used < Duration::from_millis(400),
        "idle for 2s used {used:?}"
    );
}

fn status_flags(fd: &OwnedFd) -> libc::c_int {
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    assert!(flags >= 0, "fcntl: {}", std::io::Error::last_os_error());
    flags
}

/// A paste that arrives in pieces lands whole, and the browser waits for the
/// rest without holding up anything else: it keeps its terminal handle, shared
/// with the shell, blocking as it found it.
#[test]
fn a_paste_in_pieces_lands_whole() {
    let mut browser = Browser::start(false);
    assert_eq!(browser.flags & libc::O_NONBLOCK, 0, "a new pty blocks");
    browser.type_bytes(b"f");
    browser.type_bytes(b"\x1b[200~first-");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        status_flags(browser.slave()) & libc::O_NONBLOCK,
        browser.flags & libc::O_NONBLOCK,
        "the browser changed the shell's terminal handle"
    );
    browser.type_bytes(b"second\x1b[201~");
    browser.wait_for("first-second");
}

/// A paste the terminal has only begun to send leaves the browser waiting
/// for the rest; a termination signal still ends it at once.
#[test]
fn a_signal_ends_the_browser_during_an_unfinished_paste() {
    let mut browser = Browser::start(false);
    browser.type_bytes(b"\x1b[200~half a paste");
    std::thread::sleep(Duration::from_millis(300));
    let cooked = browser.cooked;

    unsafe { libc::kill(browser.child.id() as libc::pid_t, libc::SIGTERM) };
    let started = Instant::now();
    let status = wait(&mut browser.child);
    let took = started.elapsed();
    browser.collect_output();

    assert!(
        took < Duration::from_secs(1),
        "the browser took {took:?} to stop mid-paste"
    );
    assert_eq!(
        local_modes(browser.slave()) & (libc::ICANON | libc::ECHO),
        cooked & (libc::ICANON | libc::ECHO),
        "the terminal is left in raw mode"
    );
    assert!(!status.success());
}

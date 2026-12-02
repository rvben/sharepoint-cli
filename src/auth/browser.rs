//! Interactive browser sign-in for the SharePoint REST backend.
//!
//! Launches a Chromium-family browser with a throwaway profile (or the one
//! kept in `SHAREPOINT_BROWSER_PROFILE`), waits for the user to finish SSO,
//! then reads the `FedAuth`/`rtFa` cookies via `Storage.getCookies`. On Unix
//! the DevTools protocol runs over a pipe only the browser inherits
//! (`--remote-debugging-pipe`); on Windows over a port bound to 127.0.0.1,
//! which other local processes can reach while sign-in runs. The cookie
//! values are secrets: never print or log them.

use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(not(unix))]
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
#[cfg(not(unix))]
use tokio_tungstenite::tungstenite::{self, Message};

use crate::config::ENV_BROWSER_PROFILE;
use crate::error::{CliError, Result};

pub(crate) const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const BROWSER_START_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(750);
/// How long a browser gets to exit once sign-in ends, before it is killed.
const BROWSER_CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// The same for a browser asked to close a kept profile, which it saves first.
const KEPT_PROFILE_CLOSE_TIMEOUT: Duration = Duration::from_secs(30);
const SESSION_COOKIES: [&str; 2] = ["FedAuth", "rtFa"];
#[cfg(not(unix))]
const DEVTOOLS_ACTIVE_PORT: &str = "DevToolsActivePort";
const LOGIN_CANCELLED: &str = "login cancelled: the browser was closed before sign-in completed";

const CANDIDATES: &[&str] = &[
    "microsoft-edge",
    "microsoft-edge-stable",
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "brave-browser",
];

#[cfg(target_os = "macos")]
const MAC_APPS: &[&str] = &[
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
];

/// Find the first candidate executable on `path_var` (a `PATH`-style list).
fn find_in_path(path_var: &str, names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| {
        std::env::split_paths(path_var)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
    })
}

/// Browser to launch: explicit override, else first known browser found.
pub(crate) fn find_browser(override_path: Option<&str>) -> Result<PathBuf> {
    if let Some(p) = override_path {
        return Ok(PathBuf::from(p));
    }
    let path_var = std::env::var("PATH").unwrap_or_default();
    if let Some(p) = find_in_path(&path_var, CANDIDATES) {
        return Ok(p);
    }
    #[cfg(target_os = "macos")]
    if let Some(p) = MAC_APPS.iter().map(PathBuf::from).find(|p| p.is_file()) {
        return Ok(p);
    }
    Err(CliError::Input(
        "no Chromium-based browser found (Edge, Chrome, Chromium, Brave); \
         set SHAREPOINT_BROWSER to its executable"
            .into(),
    ))
}

fn launch_args(user_data_dir: &Path, start_url: &str) -> Vec<String> {
    let mut args: Vec<String> = if cfg!(unix) {
        vec!["--remote-debugging-pipe".into()]
    } else {
        vec![
            "--remote-debugging-port=0".into(),
            "--remote-debugging-address=127.0.0.1".into(),
        ]
    };
    args.extend([
        format!("--user-data-dir={}", user_data_dir.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-sync".into(),
        "--new-window".into(),
        start_url.into(),
    ]);
    args
}

/// The browser profile directory used for one sign-in.
pub(crate) enum ProfileDir {
    /// Fresh profile, removed when sign-in ends.
    Throwaway(tempfile::TempDir),
    /// Directory kept between sign-ins, so an identity-provider session (for
    /// example a Microsoft Entra "stay signed in" cookie) carries over and
    /// later sign-ins can finish without a password or MFA prompt.
    Persistent(PathBuf),
}

impl ProfileDir {
    pub(crate) fn throwaway() -> Result<Self> {
        tempfile::Builder::new()
            .prefix("sharepoint-login-")
            .tempdir()
            .map(Self::Throwaway)
            .map_err(|e| CliError::Other(format!("create browser profile dir: {e}")))
    }

    /// Use `dir` as a persistent profile: create it (mode 0700 on Unix) when
    /// missing, and refuse it when another user owns it or can reach it, since
    /// it holds sign-in cookies, or while a running browser holds it. A
    /// `DevToolsActivePort` already in it is left alone: it may belong to
    /// another tool's browser that is still running.
    pub(crate) fn persistent(dir: &Path) -> Result<Self> {
        if dir.to_str().is_none() {
            return Err(CliError::Input(format!(
                "{ENV_BROWSER_PROFILE}={} is not valid UTF-8; choose a path made of UTF-8 \
                 characters",
                dir.display()
            )));
        }
        match std::fs::metadata(dir) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => create_private_dir(dir)?,
            Err(e) => {
                return Err(CliError::Other(format!(
                    "read browser profile dir {}: {e}",
                    dir.display()
                )));
            }
        }
        // Check what is there now, including a directory just created: the
        // name may have been taken by someone else in between.
        let meta = std::fs::metadata(dir).map_err(|e| {
            CliError::Other(format!("read browser profile dir {}: {e}", dir.display()))
        })?;
        if !meta.is_dir() {
            return Err(CliError::Input(format!(
                "{ENV_BROWSER_PROFILE}={} is not a directory",
                dir.display()
            )));
        }
        check_private(dir, &meta)?;
        // A browser started on a profile another one holds hands its window
        // over to that browser and exits; refuse before launching one, so the
        // sign-in page does not open in someone else's window.
        if profile_lock_held(dir) {
            return Err(profile_in_use(dir));
        }
        Ok(Self::Persistent(dir.to_path_buf()))
    }

    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Throwaway(dir) => dir.path(),
            Self::Persistent(dir) => dir,
        }
    }

    /// True when a running browser holds this profile; a second browser
    /// started on it hands its window to the first and exits without opening
    /// DevTools.
    fn held(&self) -> bool {
        matches!(self, Self::Persistent(_)) && profile_lock_held(self.path())
    }
}

/// Chromium marks a profile in use with a `SingletonLock` symlink and listens
/// on `SingletonSocket` (a symlink to a socket in a temporary directory) while
/// it runs; a second browser started on the profile connects there and hands
/// its window over. A lock whose socket does not answer is left by a browser
/// that crashed, and Chromium clears it on start. The process id and host the
/// lock names are not consulted: the process id may have been reused, and a
/// renamed host would strand the profile.
#[cfg(unix)]
fn profile_lock_held(dir: &Path) -> bool {
    if std::fs::symlink_metadata(dir.join("SingletonLock")).is_err() {
        return false;
    }
    let socket = dir.join("SingletonSocket");
    // The link's target is short; the path through the profile directory may
    // exceed the length a socket address allows.
    let socket = std::fs::read_link(&socket).unwrap_or(socket);
    socket_answers(&socket)
}

/// Whether a listener accepts connections at `path`. The connect does not
/// block: a browser that stopped accepting lets the socket's backlog fill up,
/// and on Linux a blocking connect then waits for a free slot forever. Linux
/// reports the full backlog as "would block", which still means a live
/// listener holds the socket.
#[cfg(unix)]
fn socket_answers(path: &Path) -> bool {
    use socket2::{Domain, SockAddr, Socket, Type};
    let Ok(address) = SockAddr::unix(path) else {
        return false;
    };
    let Ok(socket) = Socket::new(Domain::UNIX, Type::STREAM, None) else {
        return false;
    };
    if socket.set_nonblocking(true).is_err() {
        return false;
    }
    match socket.connect(&address) {
        Ok(()) => true,
        Err(error) => error.kind() == std::io::ErrorKind::WouldBlock,
    }
}

/// Chromium on Windows holds `lockfile` open with delete-on-close, so it
/// exists only while a browser runs on the profile.
#[cfg(not(unix))]
fn profile_lock_held(dir: &Path) -> bool {
    dir.join("lockfile").exists()
}

#[cfg(unix)]
fn check_private(dir: &Path, meta: &std::fs::Metadata) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me {
        return Err(CliError::Input(format!(
            "{ENV_BROWSER_PROFILE}={} is owned by another user and would expose sign-in \
             cookies to them; choose a directory of your own",
            dir.display()
        )));
    }
    let mode = meta.mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(CliError::Input(format!(
            "{ENV_BROWSER_PROFILE}={} is accessible to other users (mode {mode:o}) and would \
             expose sign-in cookies; run `chmod 700 {}`",
            dir.display(),
            dir.display()
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_private(_dir: &Path, _meta: &std::fs::Metadata) -> Result<()> {
    Ok(())
}

fn create_private_dir(dir: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .map_err(|e| CliError::Other(format!("create browser profile dir {}: {e}", dir.display())))
}

/// Parse `DevToolsActivePort`: line 1 is the port, line 2 the browser ws path.
#[cfg(not(unix))]
fn parse_devtools_active_port(text: &str) -> Option<(u16, String)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    path.starts_with('/').then(|| (port, path.to_string()))
}

fn cookie_domain_matches(domain: &str, host: &str) -> bool {
    let d = domain.trim_start_matches('.').to_ascii_lowercase();
    let h = host.to_ascii_lowercase();
    h == d || h.ends_with(&format!(".{d}"))
}

/// `FedAuth=…; rtFa=…` when both session cookies for `host` are present.
fn session_cookie_header(cookies: &[Value], host: &str) -> Option<String> {
    let parts: Vec<String> = SESSION_COOKIES
        .iter()
        .map(|name| {
            cookies
                .iter()
                .find(|c| {
                    c["name"].as_str() == Some(name)
                        && c["domain"]
                            .as_str()
                            .is_some_and(|d| cookie_domain_matches(d, host))
                })
                .and_then(|c| c["value"].as_str())
                .filter(|v| !v.is_empty())
                .map(|v| format!("{name}={v}"))
        })
        .collect::<Option<_>>()?;
    Some(parts.join("; "))
}

/// Map a DevTools websocket error. Closing the browser window tears the
/// socket down, often without a close handshake; that is the user cancelling
/// the login, not a protocol failure.
#[cfg(not(unix))]
fn ws_error(context: &str, err: tungstenite::Error) -> CliError {
    match err {
        tungstenite::Error::ConnectionClosed
        | tungstenite::Error::AlreadyClosed
        | tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        ) => CliError::Auth(LOGIN_CANCELLED.into()),
        tungstenite::Error::Io(ref io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
            ) =>
        {
            CliError::Auth(LOGIN_CANCELLED.into())
        }
        other => CliError::Auth(format!("browser DevTools {context}: {other}")),
    }
}

/// Chromium's `--remote-debugging-pipe` transport: NUL-terminated JSON
/// messages over two pipes the browser inherits as fd 3 (it reads commands)
/// and fd 4 (it writes responses and events). No socket is opened, so no
/// other local process can reach the session.
#[cfg(unix)]
struct Channel {
    sender: tokio::net::unix::pipe::Sender,
    receiver: tokio::net::unix::pipe::Receiver,
    buffer: Vec<u8>,
}

#[cfg(unix)]
impl Channel {
    fn new(writer: std::io::PipeWriter, reader: std::io::PipeReader) -> Result<Self> {
        let open_error = |e: std::io::Error| CliError::Other(format!("open DevTools pipe: {e}"));
        let writer: std::os::fd::OwnedFd = writer.into();
        let reader: std::os::fd::OwnedFd = reader.into();
        Ok(Self {
            sender: tokio::net::unix::pipe::Sender::from_owned_fd(writer).map_err(open_error)?,
            receiver: tokio::net::unix::pipe::Receiver::from_owned_fd(reader)
                .map_err(open_error)?,
            buffer: Vec::new(),
        })
    }

    /// Send one message; false when the browser has closed its end.
    async fn send(&mut self, text: String) -> Result<bool> {
        use tokio::io::AsyncWriteExt as _;
        let mut framed = text.into_bytes();
        framed.push(0);
        match self.sender.write_all(&framed).await {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(false),
            Err(e) => Err(CliError::Auth(format!("browser DevTools send: {e}"))),
        }
    }

    /// The next message; `None` once the browser has closed its end.
    async fn recv(&mut self) -> Result<Option<String>> {
        use tokio::io::AsyncReadExt as _;
        loop {
            if let Some(end) = self.buffer.iter().position(|&b| b == 0) {
                let mut message: Vec<u8> = self.buffer.drain(..=end).collect();
                message.pop();
                return String::from_utf8(message).map(Some).map_err(|e| {
                    CliError::Auth(format!("browser DevTools sent invalid UTF-8: {e}"))
                });
            }
            let mut chunk = [0_u8; 4096];
            let read = self
                .receiver
                .read(&mut chunk)
                .await
                .map_err(|e| CliError::Auth(format!("browser DevTools read: {e}")))?;
            if read == 0 {
                return Ok(None);
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }
}

/// The DevTools websocket on Windows, where Chromium has no pipe transport
/// the CLI can hand it.
#[cfg(not(unix))]
struct Channel {
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
}

#[cfg(not(unix))]
impl Channel {
    async fn connect(port: u16, path: &str) -> Result<Self> {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}{path}"))
            .await
            .map_err(|e| CliError::Auth(format!("connect to browser DevTools: {e}")))?;
        Ok(Self { ws })
    }

    async fn send(&mut self, text: String) -> Result<bool> {
        self.ws
            .send(Message::Text(text.into()))
            .await
            .map_err(|e| ws_error("send", e))?;
        Ok(true)
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        while let Some(frame) = self.ws.next().await {
            if let Message::Text(text) = frame.map_err(|e| ws_error("read", e))? {
                return Ok(Some(text.to_string()));
            }
        }
        Ok(None)
    }
}

struct Cdp {
    channel: Channel,
    next_id: u64,
}

impl Cdp {
    fn new(channel: Channel) -> Self {
        Self {
            channel,
            next_id: 1,
        }
    }

    /// Send one command and wait for its response, skipping events; `None`
    /// when the browser closes the channel first.
    async fn request(&mut self, method: &str, params: Value) -> Result<Option<Value>> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"id": id, "method": method, "params": params}).to_string();
        if !self.channel.send(msg).await? {
            return Ok(None);
        }
        while let Some(text) = self.channel.recv().await? {
            let v: Value = serde_json::from_str(&text)?;
            if v["id"].as_u64() == Some(id) {
                if let Some(err) = v.get("error") {
                    return Err(CliError::Auth(format!("browser DevTools {method}: {err}")));
                }
                return Ok(Some(v["result"].clone()));
            }
        }
        Ok(None)
    }

    /// `request`, with a closed channel read as the user closing the browser.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.request(method, params)
            .await?
            .ok_or_else(|| CliError::Auth(LOGIN_CANCELLED.into()))
    }
}

/// What the browser launch hands to `start_devtools`: the pipe on Unix; on
/// Windows what `DevToolsActivePort` held before the launch.
#[cfg(unix)]
type Launched = Channel;
#[cfg(not(unix))]
type Launched = Option<String>;

fn browser_command(
    browser: &Path,
    profile: &ProfileDir,
    start_url: &str,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(browser);
    command
        .args(launch_args(profile.path(), start_url))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    command
}

fn launch_error(browser: &Path, e: std::io::Error) -> CliError {
    CliError::Input(format!("launch {}: {e}", browser.display()))
}

/// Start the browser with fds 3 and 4 wired to a fresh pair of pipes.
#[cfg(unix)]
fn launch(
    browser: &Path,
    profile: &ProfileDir,
    start_url: &str,
) -> Result<(tokio::process::Child, Launched)> {
    use std::os::fd::AsRawFd as _;
    let pipe_error = |e: std::io::Error| CliError::Other(format!("create DevTools pipe: {e}"));
    let (command_read, command_write) = std::io::pipe().map_err(pipe_error)?;
    let (event_read, event_write) = std::io::pipe().map_err(pipe_error)?;
    let (command_fd, event_fd) = (command_read.as_raw_fd(), event_write.as_raw_fd());
    let mut command = browser_command(browser, profile, start_url);
    // SAFETY: the closure runs in the child between fork and exec and calls
    // only fcntl, dup2 and close, which are async-signal-safe, on descriptors
    // this process owns.
    unsafe {
        command.pre_exec(move || {
            // Copy both ends above fd 4 first, so neither dup2 overwrites the
            // other's source; the copies also lack the close-on-exec flag the
            // pipes were created with, which a dup2 onto the descriptor a
            // source already occupies would keep.
            let command_copy = libc::fcntl(command_fd, libc::F_DUPFD, 5);
            let event_copy = libc::fcntl(event_fd, libc::F_DUPFD, 5);
            if command_copy < 0
                || event_copy < 0
                || libc::dup2(command_copy, 3) < 0
                || libc::dup2(event_copy, 4) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(command_copy);
            libc::close(event_copy);
            Ok(())
        });
    }
    let child = command.spawn().map_err(|e| launch_error(browser, e))?;
    // The browser has its own copies; with ours closed, its exit ends the
    // stream the CLI reads.
    drop((command_read, event_write));
    Ok((child, Channel::new(command_write, event_read)?))
}

#[cfg(not(unix))]
fn launch(
    browser: &Path,
    profile: &ProfileDir,
    start_url: &str,
) -> Result<(tokio::process::Child, Launched)> {
    let previous = std::fs::read_to_string(profile.path().join(DEVTOOLS_ACTIVE_PORT)).ok();
    let child = browser_command(browser, profile, start_url)
        .spawn()
        .map_err(|e| launch_error(browser, e))?;
    Ok((child, previous))
}

/// Wait for the browser to answer on its pipe. A browser that exits first,
/// or closes the pipe, has usually handed its window to another browser
/// holding the profile.
#[cfg(unix)]
async fn start_devtools(
    channel: Launched,
    profile: &ProfileDir,
    child: &mut tokio::process::Child,
) -> Result<Cdp> {
    let mut cdp = Cdp::new(channel);
    let answer = tokio::select! {
        answer = tokio::time::timeout(
            BROWSER_START_TIMEOUT,
            cdp.request("Browser.getVersion", json!({})),
        ) => answer,
        status = child.wait() => return Err(exited_early(profile, status.ok())),
    };
    match answer {
        Ok(Ok(Some(_))) => Ok(cdp),
        Ok(Ok(None)) => {
            let status = tokio::time::timeout(BROWSER_CLOSE_TIMEOUT, child.wait()).await;
            Err(exited_early(profile, status.ok().and_then(|s| s.ok())))
        }
        Ok(Err(e)) => Err(e),
        Err(_) => Err(CliError::Auth(
            "browser did not answer on its DevTools pipe in time; set SHAREPOINT_BROWSER to \
             Edge, Chrome, Chromium or Brave"
                .into(),
        )),
    }
}

#[cfg(not(unix))]
async fn start_devtools(
    previous: Launched,
    profile: &ProfileDir,
    child: &mut tokio::process::Child,
) -> Result<Cdp> {
    let (port, path) = wait_for_devtools(profile, child, previous.as_deref()).await?;
    Ok(Cdp::new(Channel::connect(port, &path).await?))
}

/// The browser exited (with `status`, when known) or closed DevTools before
/// it answered.
fn exited_early(profile: &ProfileDir, status: Option<std::process::ExitStatus>) -> CliError {
    if profile.held() {
        return profile_in_use(profile.path());
    }
    CliError::Auth(match status {
        Some(status) => format!("browser exited ({status}) before its DevTools endpoint started"),
        None => "browser closed DevTools before its DevTools endpoint started".into(),
    })
}

/// Wait for the browser to write its own `DevToolsActivePort`. `previous` is
/// what the file held before the launch: a file left by an earlier run, or by
/// another browser still running on a kept profile, names that browser's
/// endpoint, and connecting to it would drive and finally close that browser.
/// Every browser start writes a new endpoint path, so the file is ours once
/// its contents differ. File times would not do: they come from a clock that
/// can trail the one the launch is timed with.
#[cfg(not(unix))]
async fn wait_for_devtools(
    profile: &ProfileDir,
    child: &mut tokio::process::Child,
    previous: Option<&str>,
) -> Result<(u16, String)> {
    let file = profile.path().join(DEVTOOLS_ACTIVE_PORT);
    let deadline = tokio::time::Instant::now() + BROWSER_START_TIMEOUT;
    loop {
        // Exit is checked first: once the browser has handed its window to a
        // holder of the profile, a changed port file is the holder's.
        if let Ok(Some(status)) = child.try_wait() {
            return Err(exited_early(profile, Some(status)));
        }
        if let Ok(text) = tokio::fs::read_to_string(&file).await
            && previous != Some(text.as_str())
            && let Some(found) = parse_devtools_active_port(&text)
        {
            return Ok(found);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(CliError::Auth(
                "browser did not start its DevTools endpoint in time".into(),
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn profile_in_use(dir: &Path) -> CliError {
    CliError::Auth(format!(
        "browser profile {} is in use by another browser window; close it and run \
         `sharepoint auth login` again",
        dir.display()
    ))
}

/// Result of checking one candidate cookie header.
pub(crate) enum Probe {
    Accepted,
    /// Not (yet) accepted; the reason must not contain cookie values.
    Rejected(String),
}

fn timeout_error(last_rejection: Option<&str>) -> CliError {
    match last_rejection {
        Some(reason) => {
            // The user is already running `auth login`; telling them to run it
            // again is noise, so drop the re-login hint from the probe reason.
            let reason = reason
                .strip_suffix(crate::rest::RELOGIN_HINT)
                .unwrap_or(reason);
            CliError::Auth(format!(
                "timed out waiting for browser sign-in (last check: {reason})"
            ))
        }
        None => CliError::Auth("timed out waiting for browser sign-in".into()),
    }
}

/// Poll the browser's cookies until `probe` accepts a session header for `host`.
async fn poll_for_session<F, Fut>(
    cdp: &mut Cdp,
    host: &str,
    probe: &mut F,
    last_rejection: &mut Option<String>,
) -> Result<String>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<Probe>>,
{
    let mut last_tried: Option<String> = None;
    loop {
        let cookies = cdp.call("Storage.getCookies", json!({})).await?;
        let list = cookies["cookies"].as_array().cloned().unwrap_or_default();
        if let Some(header) = session_cookie_header(&list, host)
            && last_tried.as_deref() != Some(header.as_str())
        {
            last_tried = Some(header.clone());
            match probe(header.clone()).await? {
                Probe::Accepted => return Ok(header),
                Probe::Rejected(reason) => *last_rejection = Some(reason),
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Launch the browser on `profile` at `start_url`, wait for SSO and return a
/// cookie header for `host` that `probe` accepts. `probe` is called with each
/// new candidate (cookies can appear before the session is fully established).
///
/// The whole wait is bounded by `LOGIN_TIMEOUT` and interruptible with Ctrl-C;
/// either way the browser is shut down, which also writes a persistent
/// profile's cookies to disk, and a throwaway profile is removed on drop.
pub(crate) async fn capture_session<F, Fut>(
    browser: &Path,
    profile: ProfileDir,
    start_url: &str,
    host: &str,
    mut probe: F,
) -> Result<String>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<Probe>>,
{
    let (mut child, launched) = launch(browser, &profile, start_url)?;

    let deadline = tokio::time::Instant::now() + LOGIN_TIMEOUT;
    let mut cdp: Option<Cdp> = None;
    let mut last_rejection: Option<String> = None;
    let session = async {
        let cdp = cdp.insert(start_devtools(launched, &profile, &mut child).await?);
        // A browser whose helpers keep DevTools open after it exits would
        // otherwise leave the CLI polling until the timeout.
        tokio::select! {
            session = poll_for_session(cdp, host, &mut probe, &mut last_rejection) => session,
            _ = child.wait() => Err(CliError::Auth(LOGIN_CANCELLED.into())),
        }
    };
    let result = tokio::select! {
        r = tokio::time::timeout_at(deadline, session) => {
            r.unwrap_or_else(|_| Err(timeout_error(last_rejection.as_deref())))
        }
        Ok(()) = tokio::signal::ctrl_c() => Err(CliError::Auth(LOGIN_CANCELLED.into())),
    };

    // Best effort: ask the browser to close, so it saves a persistent
    // profile's cookies, then make sure it is gone before a throwaway profile
    // directory is removed. A browser closing a kept profile can take several
    // seconds to write it, and killing it part-way loses what it had not yet
    // saved, so it gets longer; a second Ctrl-C stops waiting.
    let grace = match cdp.as_mut() {
        Some(cdp) => {
            let _ =
                tokio::time::timeout(Duration::from_secs(2), cdp.call("Browser.close", json!({})))
                    .await;
            if matches!(profile, ProfileDir::Persistent(_)) {
                KEPT_PROFILE_CLOSE_TIMEOUT
            } else {
                BROWSER_CLOSE_TIMEOUT
            }
        }
        None => BROWSER_CLOSE_TIMEOUT,
    };
    tokio::select! {
        _ = tokio::time::timeout(grace, child.wait()) => {}
        Ok(()) = tokio::signal::ctrl_c() => {}
    }
    let _ = child.kill().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(unix))]
    #[test]
    fn parses_devtools_active_port() {
        assert_eq!(
            parse_devtools_active_port("41234\n/devtools/browser/abc-def\n"),
            Some((41234, "/devtools/browser/abc-def".into()))
        );
        assert_eq!(parse_devtools_active_port("garbage"), None);
        assert_eq!(parse_devtools_active_port("41234\n"), None);
    }

    #[test]
    fn builds_header_only_when_both_cookies_for_host() {
        let cookies = vec![
            json!({"name": "FedAuth", "value": "F", "domain": "contoso.sharepoint.com"}),
            json!({"name": "rtFa", "value": "R", "domain": ".sharepoint.com"}),
            json!({"name": "FedAuth", "value": "X", "domain": "fabrikam.sharepoint.com"}),
        ];
        assert_eq!(
            session_cookie_header(&cookies, "contoso.sharepoint.com").as_deref(),
            Some("FedAuth=F; rtFa=R")
        );
        assert_eq!(
            session_cookie_header(&cookies[..1], "contoso.sharepoint.com"),
            None
        );
        assert_eq!(
            session_cookie_header(&cookies, "other.sharepoint.com"),
            None
        );
    }

    #[test]
    fn cookie_domain_match_requires_label_boundary() {
        assert!(cookie_domain_matches(
            ".sharepoint.com",
            "contoso.sharepoint.com"
        ));
        assert!(cookie_domain_matches(
            "Contoso.SharePoint.com",
            "contoso.sharepoint.com"
        ));
        assert!(!cookie_domain_matches(
            "point.com",
            "contoso.sharepoint.com.evil"
        ));
        assert!(!cookie_domain_matches(
            "harepoint.com",
            "contoso.sharepoint.com"
        ));
    }

    #[test]
    fn launch_args_keep_devtools_private_and_isolate_profile() {
        let args = launch_args(Path::new("/tmp/p"), "https://contoso.sharepoint.com/");
        if cfg!(unix) {
            assert!(args.contains(&"--remote-debugging-pipe".to_string()));
            assert!(
                !args
                    .iter()
                    .any(|a| a.starts_with("--remote-debugging-port"))
            );
        } else {
            assert!(args.contains(&"--remote-debugging-address=127.0.0.1".to_string()));
        }
        assert!(args.contains(&"--user-data-dir=/tmp/p".to_string()));
        assert_eq!(args.last().unwrap(), "https://contoso.sharepoint.com/");
    }

    #[test]
    fn find_in_path_picks_first_existing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("chromium"), "").unwrap();
        let found = find_in_path(dir.path().to_str().unwrap(), CANDIDATES).unwrap();
        assert_eq!(found, dir.path().join("chromium"));
    }

    #[test]
    fn explicit_browser_override_wins() {
        assert_eq!(
            find_browser(Some("/opt/edge")).unwrap(),
            PathBuf::from("/opt/edge")
        );
    }

    #[test]
    fn timeout_error_names_last_rejection() {
        let msg = |e: CliError| match e {
            CliError::Auth(m) => m,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(
            msg(timeout_error(None)),
            "timed out waiting for browser sign-in"
        );
        assert_eq!(
            msg(timeout_error(Some("SharePoint 403: Access denied"))),
            "timed out waiting for browser sign-in (last check: SharePoint 403: Access denied)"
        );
        let with_hint = format!(
            "SharePoint 302: redirected to sign-in{}",
            crate::rest::RELOGIN_HINT
        );
        assert_eq!(
            msg(timeout_error(Some(&with_hint))),
            "timed out waiting for browser sign-in (last check: SharePoint 302: redirected to sign-in)"
        );
    }

    #[cfg(not(unix))]
    #[test]
    fn other_io_errors_are_not_cancellation() {
        let err = tungstenite::Error::Io(std::io::ErrorKind::PermissionDenied.into());
        match ws_error("read", err) {
            CliError::Auth(m) => assert!(m.starts_with("browser DevTools read"), "{m}"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[cfg(not(unix))]
    #[test]
    fn abrupt_socket_close_is_login_cancelled() {
        let reset = tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        );
        for err in [
            reset,
            tungstenite::Error::ConnectionClosed,
            tungstenite::Error::Io(std::io::ErrorKind::ConnectionReset.into()),
            tungstenite::Error::Io(std::io::ErrorKind::UnexpectedEof.into()),
        ] {
            match ws_error("read", err) {
                CliError::Auth(m) => assert!(m.starts_with("login cancelled"), "{m}"),
                other => panic!("unexpected {other:?}"),
            }
        }
    }
}

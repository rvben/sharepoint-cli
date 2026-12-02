mod support;

use assert_cmd::Command;
use predicates::prelude::*;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const HOST: &str = "contoso.sharepoint.com";

fn sharepoint(server: &MockServer, cache: &std::path::Path) -> Command {
    let mut cmd = support::isolated_command(cache);
    cmd.env("SHAREPOINT_BACKEND", "rest")
        .env("SHAREPOINT_HOST", HOST)
        .env("SHAREPOINT_REST_ENDPOINT", server.uri())
        .env_remove("SHAREPOINT_COOKIE")
        .env_remove("SHAREPOINT_BROWSER")
        .env_remove("SHAREPOINT_BROWSER_PROFILE")
        .env_remove("SHAREPOINT_TENANT_ID")
        .env_remove("SHAREPOINT_CLIENT_ID");
    cmd
}

fn session_path(cache: &std::path::Path) -> std::path::PathBuf {
    cache.join("sharepoint").join("sessions.json")
}

fn seed_session(cache: &std::path::Path) {
    sharepoint_cli::auth::session_store::upsert(
        &session_path(cache),
        HOST,
        sharepoint_cli::auth::session_store::Session {
            cookie: "FedAuth=F; rtFa=R".into(),
            captured_at: chrono::Utc::now(),
            username: Some("ada@contoso.com".into()),
        },
    )
    .unwrap();
}

#[tokio::test]
async fn status_verifies_stored_session() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_api/web/currentuser"))
        .and(header("cookie", "FedAuth=F; rtFa=R"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "Title": "Ada",
            "Email": "ada@contoso.com",
            "LoginName": "i:0#.f|membership|ada@contoso.com"
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    seed_session(dir.path());
    let out = sharepoint(&server, dir.path())
        .args(["--output", "json", "auth", "status"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["backend"], "rest");
    assert_eq!(v["total"], 1);
    assert_eq!(v["items"][0]["host"], HOST);
    assert_eq!(v["items"][0]["username"], "ada@contoso.com");
    assert_eq!(v["verified"], true);
    assert_eq!(v["identity"]["email"], "ada@contoso.com");
    assert!(
        !String::from_utf8_lossy(&out).contains("FedAuth=F"),
        "cookie must not be printed"
    );
}

#[tokio::test]
async fn status_with_rejected_session_is_auth_exit_3() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_api/web/currentuser"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "https://login.example/"),
        )
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    seed_session(dir.path());
    sharepoint(&server, dir.path())
        .args(["--output", "json", "auth", "status"])
        .assert()
        .code(3)
        .stderr(predicates::str::contains("sharepoint auth login"));
}

#[tokio::test]
async fn status_offline_without_session_reports_zero() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = sharepoint(&server, dir.path())
        .args(["--output", "json", "auth", "status", "--offline"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["total"], 0);
    assert_eq!(v["verified"], false);
    assert!(v["identity"].is_null());
}

#[tokio::test]
async fn status_verifies_cookie_from_env_without_stored_session() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_api/web/currentuser"))
        .and(header("cookie", "FedAuth=E; rtFa=E"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "Title": "Ada", "Email": "ada@contoso.com", "LoginName": "ada"
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = sharepoint(&server, dir.path())
        .env("SHAREPOINT_COOKIE", "FedAuth=E; rtFa=E")
        .args(["--output", "json", "auth", "status"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["total"], 0);
    assert_eq!(v["verified"], true);
}

#[tokio::test]
async fn status_text_reports_env_cookie_and_identity() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_api/web/currentuser"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "Title": "Ada", "Email": "ada@contoso.com", "LoginName": "ada"
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_COOKIE", "FedAuth=E; rtFa=E")
        .args(["--output", "text", "auth", "status"])
        .assert()
        .success()
        .stderr(predicates::str::contains("SHAREPOINT_COOKIE"))
        .stderr(predicates::str::contains("Verified as ada@contoso.com"))
        .stderr(predicates::str::contains("No browser session").not());
}

#[tokio::test]
async fn logout_removes_session() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    seed_session(dir.path());
    let out = sharepoint(&server, dir.path())
        .args(["--output", "json", "auth", "logout"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["removed"], 1);
    assert_eq!(v["backend"], "rest");
    assert_eq!(v["host"], HOST);
    assert!(
        sharepoint_cli::auth::session_store::get(&session_path(dir.path()), HOST)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn login_with_missing_browser_is_input_error() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", dir.path().join("missing-browser"))
        .args(["--output", "json", "auth", "login"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("launch"))
        .stderr(predicates::str::contains("missing-browser"));
}

/// Writes `script` as an executable stand-in browser in `dir`.
#[cfg(unix)]
fn fake_browser(dir: &std::path::Path, script: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let browser = dir.join("fake-browser");
    std::fs::write(&browser, script).unwrap();
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).unwrap();
    browser
}

/// The bash on `PATH`, for scripts that need it: a Nix build sandbox has only
/// `/bin/sh`.
#[cfg(unix)]
fn bash() -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("bash"))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| "/bin/bash".into())
        .display()
        .to_string()
}

/// A stand-in browser that exits at once without opening DevTools, as a
/// Chromium does when another instance already holds its profile.
#[cfg(unix)]
fn exiting_browser(dir: &std::path::Path) -> std::path::PathBuf {
    fake_browser(dir, "#!/bin/sh\nexit 0\n")
}

/// A stand-in browser speaking DevTools over `--remote-debugging-pipe`: it
/// reads NUL-terminated commands on fd 3 and answers each on fd 4, after an
/// unrelated event the CLI must skip. `Storage.getCookies` is answered with
/// `cookies` (a JSON array), and `on_close` runs once `Browser.close` is
/// answered; `$d` is the profile directory.
#[cfg(unix)]
fn pipe_browser(dir: &std::path::Path, cookies: &str, on_close: &str) -> std::path::PathBuf {
    let bash = bash();
    fake_browser(
        dir,
        &format!(
            r#"#!{bash}
for a; do case $a in --user-data-dir=*) d=${{a#--user-data-dir=}};; --remote-debugging-pipe) pipe=1;; esac; done
[ "$pipe" = 1 ] || exit 9
re='"id":([0-9]+)'
while IFS= read -r -d '' msg <&3; do
  [[ $msg =~ $re ]] || exit 8
  id=${{BASH_REMATCH[1]}}
  printf '{{"method":"Target.targetCreated","params":{{}}}}\0' >&4
  case $msg in
    *'"Storage.getCookies"'*) printf '{{"id":%s,"result":{{"cookies":%s}}}}\0' "$id" '{cookies}' >&4 ;;
    *'"Browser.close"'*) printf '{{"id":%s,"result":{{}}}}\0' "$id" >&4; {on_close}; exit 0 ;;
    *) printf '{{"id":%s,"result":{{}}}}\0' "$id" >&4 ;;
  esac
done
"#
        ),
    )
}

#[cfg(unix)]
const SESSION_COOKIES: &str = r#"[{"name":"FedAuth","value":"F","domain":"contoso.sharepoint.com"},{"name":"rtFa","value":"R","domain":".sharepoint.com"}]"#;

#[cfg(unix)]
async fn mount_current_user(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/_api/web/currentuser"))
        .and(header("cookie", "FedAuth=F; rtFa=R"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "Title": "Ada",
            "Email": "ada@contoso.com",
            "LoginName": "i:0#.f|membership|ada@contoso.com"
        })))
        .mount(server)
        .await;
}

/// Sign-in runs over the pipe the browser inherits: no DevTools port is
/// opened, and the session the browser reports is stored.
#[cfg(unix)]
#[tokio::test]
async fn login_signs_in_over_devtools_pipe() {
    let server = MockServer::start().await;
    mount_current_user(&server).await;
    let dir = tempfile::tempdir().unwrap();
    sharepoint(&server, dir.path())
        .env(
            "SHAREPOINT_BROWSER",
            pipe_browser(dir.path(), SESSION_COOKIES, ":"),
        )
        .args(["--output", "json", "auth", "login"])
        .timeout(std::time::Duration::from_secs(30))
        .assert()
        .success();
    let sessions = std::fs::read_to_string(session_path(dir.path())).unwrap();
    assert!(sessions.contains("FedAuth=F; rtFa=R"), "{sessions}");
}

/// Closing the browser before sign-in finishes ends the login at once, also
/// when a process it started keeps DevTools open.
#[cfg(unix)]
#[tokio::test]
async fn login_reports_browser_closed_during_sign_in_as_cancelled() {
    let bash = bash();
    for before_exit in ["", "sleep 30 &"] {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let browser = fake_browser(
            dir.path(),
            &format!(
                r#"#!{bash}
re='"id":([0-9]+)'
IFS= read -r -d '' msg <&3
[[ $msg =~ $re ]] || exit 8
printf '{{"id":%s,"result":{{}}}}\0' "${{BASH_REMATCH[1]}}" >&4
IFS= read -r -d '' msg <&3
{before_exit}
"#
            ),
        );
        sharepoint(&server, dir.path())
            .env("SHAREPOINT_BROWSER", &browser)
            .args(["--output", "json", "auth", "login"])
            .timeout(std::time::Duration::from_secs(15))
            .assert()
            .code(3)
            .stderr(
                predicates::str::contains("login cancelled")
                    .and(predicates::str::contains("before its DevTools").not()),
            );
    }
}

/// A browser that exits while a process it started keeps DevTools open is
/// reported at once, not after the start timeout.
#[cfg(unix)]
#[tokio::test]
async fn login_reports_browser_exit_while_its_helper_holds_devtools() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let browser = fake_browser(dir.path(), "#!/bin/sh\nsleep 30 &\nexit 3\n");
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", &browser)
        .args(["--output", "json", "auth", "login"])
        .timeout(std::time::Duration::from_secs(10))
        .assert()
        .code(3)
        .stderr(predicates::str::contains(
            "before its DevTools endpoint started",
        ));
}

#[cfg(unix)]
fn private_dir(parent: &std::path::Path, name: &str) -> std::path::PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    let dir = parent.join(name);
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    dir
}

#[cfg(unix)]
fn local_hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for its whole length.
    assert_eq!(
        unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) },
        0
    );
    let end = buf.iter().position(|&b| b == 0).unwrap();
    String::from_utf8(buf[..end].to_vec()).unwrap()
}

/// A socket that answers, as a running browser's `SingletonSocket` does, in a
/// directory of its own under the temporary directory, where Chromium also
/// puts it.
#[cfg(unix)]
struct AnsweringSocket {
    path: std::path::PathBuf,
    _listener: std::os::unix::net::UnixListener,
    _dir: tempfile::TempDir,
}

#[cfg(unix)]
fn answering_socket() -> AnsweringSocket {
    let dir = tempfile::Builder::new().prefix("sock").tempdir().unwrap();
    let path = dir.path().join("SingletonSocket");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    AnsweringSocket {
        path,
        _listener: listener,
        _dir: dir,
    }
}

/// Runs `auth login` on a kept profile whose `SingletonLock` names `lock` and
/// whose `SingletonSocket` links to `socket`.
#[cfg(unix)]
async fn login_with_profile_lock(
    lock: &str,
    socket: &std::path::Path,
) -> assert_cmd::assert::Assert {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let profile = private_dir(dir.path(), "sso-profile");
    std::os::unix::fs::symlink(lock, profile.join("SingletonLock")).unwrap();
    std::os::unix::fs::symlink(socket, profile.join("SingletonSocket")).unwrap();
    let assert = sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", exiting_browser(dir.path()))
        .env("SHAREPOINT_BROWSER_PROFILE", &profile)
        .args(["--output", "json", "auth", "login"])
        .assert();
    assert!(profile.is_dir(), "a persistent profile is never removed");
    assert
}

/// A browser started on a profile another one holds hands its window over to
/// that browser and exits; the CLI refuses before launching one.
#[cfg(unix)]
#[tokio::test]
async fn login_refuses_profile_held_by_running_browser() {
    let socket = answering_socket();
    let assert = login_with_profile_lock("somehost-4242", &socket.path).await;
    // No "Opening ..." prompt: the browser is never started.
    assert.code(3).stderr(
        predicates::str::contains("is in use by another browser window")
            .and(predicates::str::contains("Opening").not()),
    );
}

/// A browser that stops accepting connections on its socket lets the socket's
/// backlog fill up, and on Linux a blocking connect then waits for a free slot
/// forever. Login checks the profile without waiting, and on Linux, which
/// reports the full backlog, refuses it as held.
#[cfg(unix)]
#[tokio::test]
async fn login_checks_profile_with_full_socket_backlog_without_waiting() {
    use socket2::{Domain, SockAddr, Socket, Type};
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let profile = private_dir(dir.path(), "sso-profile");
    let sockets = tempfile::Builder::new().prefix("sock").tempdir().unwrap();
    let path = sockets.path().join("SingletonSocket");
    let address = SockAddr::unix(&path).unwrap();
    let listener = Socket::new(Domain::UNIX, Type::STREAM, None).unwrap();
    listener.bind(&address).unwrap();
    listener.listen(1).unwrap();
    let mut queued = Vec::new();
    loop {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None).unwrap();
        socket.set_nonblocking(true).unwrap();
        if socket.connect(&address).is_err() {
            break;
        }
        queued.push(socket);
        assert!(queued.len() < 100, "the backlog never filled");
    }
    std::os::unix::fs::symlink(&path, profile.join("SingletonSocket")).unwrap();
    std::os::unix::fs::symlink("somehost-4242", profile.join("SingletonLock")).unwrap();
    let assert = sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", exiting_browser(dir.path()))
        .env("SHAREPOINT_BROWSER_PROFILE", &profile)
        .args(["--output", "json", "auth", "login"])
        .timeout(std::time::Duration::from_secs(10))
        .assert()
        .code(3);
    if cfg!(target_os = "linux") {
        assert.stderr(
            predicates::str::contains("is in use by another browser window")
                .and(predicates::str::contains("Opening").not()),
        );
    }
    drop(listener);
}

/// A lock whose socket does not answer is left by a browser that crashed,
/// whatever process and host it names: the process id may since belong to
/// another program, and the host may have been renamed. Chromium clears such
/// a lock, so login goes ahead.
#[cfg(unix)]
#[tokio::test]
async fn login_ignores_stale_profile_lock() {
    // A live process on this host: the test itself.
    let this_process = format!("{}-{}", local_hostname(), std::process::id());
    let gone = tempfile::tempdir().unwrap();
    for lock in [this_process.as_str(), "renamed-host-4242"] {
        let assert = login_with_profile_lock(lock, &gone.path().join("SingletonSocket")).await;
        assert.code(3).stderr(
            predicates::str::contains("Opening")
                .and(predicates::str::contains(
                    "before its DevTools endpoint started",
                ))
                .and(predicates::str::contains("in use").not()),
        );
    }
}

/// A profile taken by another browser while ours starts: ours hands its window
/// over and exits, and the CLI reports the profile in use.
#[cfg(unix)]
#[tokio::test]
async fn login_reports_profile_taken_while_its_browser_starts() {
    use std::os::unix::fs::PermissionsExt;
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let profile = private_dir(dir.path(), "sso-profile");
    let socket = answering_socket();
    let browser = dir.path().join("fake-browser");
    std::fs::write(
        &browser,
        format!(
            "#!/bin/sh\n\
             for a; do case $a in --user-data-dir=*) d=${{a#--user-data-dir=}};; esac; done\n\
             ln -s '{}' \"$d/SingletonSocket\"\n\
             ln -s somehost-4242 \"$d/SingletonLock\"\n",
            socket.path.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).unwrap();
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", &browser)
        .env("SHAREPOINT_BROWSER_PROFILE", &profile)
        .args(["--output", "json", "auth", "login"])
        .assert()
        .code(3)
        .stderr(predicates::str::contains(
            "is in use by another browser window",
        ));
}

/// A browser asked to close a kept profile is given time to finish saving it:
/// Chrome can take several seconds, and killing it part-way loses the cookies
/// the profile is kept for.
#[cfg(unix)]
#[tokio::test]
async fn login_lets_browser_finish_closing_a_kept_profile() {
    let server = MockServer::start().await;
    mount_current_user(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let profile = private_dir(dir.path(), "sso-profile");
    let browser = pipe_browser(
        dir.path(),
        SESSION_COOKIES,
        r#"sleep 6; : > "$d/closed-cleanly""#,
    );
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", &browser)
        .env("SHAREPOINT_BROWSER_PROFILE", &profile)
        .args(["--output", "json", "auth", "login"])
        .assert()
        .success();
    assert!(
        profile.join("closed-cleanly").exists(),
        "the browser was killed before it finished closing"
    );
}

/// A `DevToolsActivePort` already in the profile belongs to another browser
/// (an earlier run's, or a live one in another tool): it is left alone.
#[cfg(unix)]
#[tokio::test]
async fn login_ignores_devtools_port_left_by_previous_run() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let profile = private_dir(dir.path(), "sso-profile");
    let port_file = profile.join("DevToolsActivePort");
    std::fs::write(&port_file, "1\n/devtools/browser/gone\n").unwrap();
    std::fs::write(profile.join("Cookies"), "kept").unwrap();
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", exiting_browser(dir.path()))
        .env("SHAREPOINT_BROWSER_PROFILE", &profile)
        .args(["--output", "json", "auth", "login"])
        .assert()
        .code(3)
        .stderr(predicates::str::contains(
            "before its DevTools endpoint started",
        ))
        .stderr(predicates::str::contains("in use").not());
    assert_eq!(
        std::fs::read_to_string(&port_file).unwrap(),
        "1\n/devtools/browser/gone\n"
    );
    assert_eq!(
        std::fs::read_to_string(profile.join("Cookies")).unwrap(),
        "kept"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn login_creates_missing_persistent_profile_private() {
    use std::os::unix::fs::PermissionsExt;
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("share").join("sso-profile");
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", exiting_browser(dir.path()))
        .env("SHAREPOINT_BROWSER_PROFILE", &profile)
        .args(["--output", "json", "auth", "login"])
        .assert()
        .code(3);
    let mode = std::fs::metadata(&profile).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[cfg(unix)]
#[tokio::test]
async fn login_refuses_persistent_profile_other_users_can_read() {
    use std::os::unix::fs::PermissionsExt;
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("sso-profile");
    std::fs::create_dir(&profile).unwrap();
    std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o750)).unwrap();
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", exiting_browser(dir.path()))
        .env("SHAREPOINT_BROWSER_PROFILE", &profile)
        .args(["--output", "json", "auth", "login"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains(
            "accessible to other users (mode 750)",
        ))
        .stderr(predicates::str::contains("chmod 700"));
}

#[cfg(unix)]
#[tokio::test]
async fn login_refuses_persistent_profile_owned_by_another_user() {
    use std::os::unix::fs::MetadataExt;
    // `/` belongs to root: the check cannot fire when the tests run as root.
    let me = std::fs::metadata(std::env::temp_dir()).unwrap().uid();
    if std::fs::metadata("/").unwrap().uid() == me {
        return;
    }
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", exiting_browser(dir.path()))
        .env("SHAREPOINT_BROWSER_PROFILE", "/")
        .args(["--output", "json", "auth", "login"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("is owned by another user"));
}

#[cfg(unix)]
#[tokio::test]
async fn login_refuses_persistent_profile_path_that_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mut profile = dir.path().as_os_str().to_os_string();
    profile.push(std::ffi::OsStr::from_bytes(b"/sso-\xff"));
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", exiting_browser(dir.path()))
        .env("SHAREPOINT_BROWSER_PROFILE", &profile)
        .args(["--output", "json", "auth", "login"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("is not valid UTF-8"));
}

#[tokio::test]
async fn login_refuses_persistent_profile_that_is_a_file() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("not-a-dir");
    std::fs::write(&profile, "").unwrap();
    sharepoint(&server, dir.path())
        .env("SHAREPOINT_BROWSER", dir.path().join("missing-browser"))
        .env("SHAREPOINT_BROWSER_PROFILE", &profile)
        .args(["--output", "json", "auth", "login"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("is not a directory"));
}

#[tokio::test]
async fn doctor_checks_rest_session() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_api/web/currentuser"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "Title": "Ada", "Email": "ada@contoso.com", "LoginName": "x"
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    seed_session(dir.path());
    let out = sharepoint(&server, dir.path())
        .args(["--output", "json", "doctor"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let checks = v["checks"].as_array().unwrap();
    let rest = checks
        .iter()
        .find(|c| c["name"] == "sharepoint_rest")
        .unwrap();
    assert_eq!(rest["status"], "pass");
    assert_eq!(rest["detail"], "ada@contoso.com");
    let names: Vec<&str> = checks.iter().filter_map(|c| c["name"].as_str()).collect();
    for graph_only in ["profile", "credential_cache", "microsoft_graph"] {
        assert!(!names.contains(&graph_only), "{graph_only} in {names:?}");
    }
    assert!(
        !String::from_utf8_lossy(&out).contains("FedAuth=F"),
        "cookie must not be printed"
    );
}

#[tokio::test]
async fn doctor_offline_without_session_fails_browser_session() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = sharepoint(&server, dir.path())
        .args(["--output", "json", "doctor", "--offline"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["healthy"], false);
    let checks = v["checks"].as_array().unwrap();
    let find = |name: &str| checks.iter().find(|c| c["name"] == name).unwrap();
    assert_eq!(find("sharepoint_host")["status"], "pass");
    assert_eq!(find("browser_session")["status"], "fail");
    assert_eq!(find("sharepoint_rest")["status"], "skip");
}

#[tokio::test]
async fn doctor_reports_corrupt_session_store() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = session_path(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "not valid json").unwrap();
    let out = sharepoint(&server, dir.path())
        .args(["--output", "json", "doctor", "--offline"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["healthy"], false);
    let checks = v["checks"].as_array().unwrap();
    let find = |name: &str| checks.iter().find(|c| c["name"] == name).unwrap();
    let browser_session = find("browser_session");
    assert_eq!(browser_session["status"], "fail");
    assert!(
        browser_session["detail"]
            .as_str()
            .unwrap()
            .contains("sessions.json is corrupt"),
        "{browser_session:?}"
    );
}

#[tokio::test]
async fn config_show_reports_rest_settings_without_cookie() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = sharepoint(&server, dir.path())
        .env("SHAREPOINT_COOKIE", "FedAuth=E; rtFa=E")
        .args(["--output", "json", "config", "show"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["backend"], "rest");
    assert_eq!(v["sharepoint_host"], HOST);
    assert_eq!(v["rest_endpoint"], server.uri());
    assert!(
        v["session_path"]
            .as_str()
            .unwrap()
            .ends_with("sessions.json")
    );
    assert!(
        !String::from_utf8_lossy(&out).contains("FedAuth=E"),
        "cookie must not be printed"
    );
}

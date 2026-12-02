use assert_cmd::Command;

#[test]
fn clap_error_renders_structured_error_on_stderr() {
    let output = Command::cargo_bin("sharepoint")
        .unwrap()
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .args(["--bogus-flag"])
        .assert()
        .code(2)
        .get_output()
        .stderr
        .clone();

    // The last non-empty line of stderr must be the JSON error envelope.
    let stderr_text = String::from_utf8_lossy(&output);
    let last_json_line = stderr_text
        .lines()
        .rfind(|l| l.trim_start().starts_with('{'))
        .expect("stderr must contain a JSON line");
    let v: serde_json::Value =
        serde_json::from_str(last_json_line).expect("last stderr JSON line must be valid JSON");

    assert_eq!(v["error"]["kind"], "invalid_input");
    assert_eq!(v["error"]["exit_code"], 2);
    let message = v["error"]["message"]
        .as_str()
        .expect("error.message must be a string");
    assert!(
        !message.starts_with("error: "),
        "should strip clap's leading 'error: ' prefix; got: {message}"
    );
    assert!(
        message.contains("--bogus-flag"),
        "message should name the offending flag; got: {message}"
    );
}

fn json_error(args: &[&str]) -> serde_json::Value {
    let output = Command::cargo_bin("sharepoint")
        .unwrap()
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .args(args)
        .assert()
        .code(2)
        .get_output()
        .stderr
        .clone();
    let stderr_text = String::from_utf8_lossy(&output);
    let line = stderr_text
        .lines()
        .rfind(|l| l.trim_start().starts_with('{'))
        .expect("stderr must contain a JSON line");
    serde_json::from_str(line).expect("valid JSON error")
}

#[test]
fn missing_argument_error_names_the_argument() {
    let v = json_error(&["--json", "drives", "list"]);
    assert_eq!(v["error"]["kind"], "invalid_input");
    assert_eq!(
        v["error"]["message"],
        "the following required arguments were not provided: <SITE>"
    );
}

#[test]
fn unexpected_argument_error_omits_tips_and_usage() {
    let v = json_error(&["--json", "sites", "list", "--bogus"]);
    let message = v["error"]["message"].as_str().unwrap();
    assert_eq!(message, "unexpected argument '--bogus' found");
}

/// An error that cannot be written still ends with its own exit code, not a
/// panic: stderr here is a pipe nobody reads any more.
#[test]
fn unwritable_stderr_keeps_the_error_exit_code() {
    for format in ["json", "text"] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let status = std::process::Command::new(assert_cmd::cargo::cargo_bin("sharepoint"))
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .args(["--output", format, "--bogus-flag"])
            .stdout(std::process::Stdio::null())
            .stderr(writer)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(2), "{format}");
    }
}

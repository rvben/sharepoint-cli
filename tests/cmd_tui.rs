mod support;

/// Without a terminal the browser refuses before touching config, auth or the
/// network, with the usual JSON error contract. A configuration that would
/// not load proves the refusal comes first.
#[test]
fn tui_without_a_terminal_is_an_input_error() {
    let dir = tempfile::tempdir().unwrap();
    let output = support::isolated_command(dir.path())
        .env("SHAREPOINT_BACKEND", "invalid")
        .args(["tui", "Marketing:Documents"])
        .write_stdin("")
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty(), "stdout must stay data-only");
    let error: serde_json::Value =
        serde_json::from_slice(&output.stderr).expect("JSON error on stderr");
    assert_eq!(error["error"]["exit_code"], 2);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("interactive terminal"),
        "{error}"
    );
}

/// The browser has no JSON form: asking for one is refused rather than
/// answered with terminal drawing and a success exit.
#[test]
fn tui_refuses_json_output() {
    for flags in [&["--json"][..], &["-o", "json"], &["--output=json"]] {
        let dir = tempfile::tempdir().unwrap();
        let output = support::isolated_command(dir.path())
            .arg("tui")
            .args(flags)
            .write_stdin("")
            .assert()
            .code(2)
            .get_output()
            .clone();
        assert!(
            output.stdout.is_empty(),
            "{flags:?}: stdout must stay empty"
        );
        let error: serde_json::Value =
            serde_json::from_slice(&output.stderr).expect("JSON error on stderr");
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("no JSON output"), "{flags:?}: {message}");
    }
}

#[test]
fn schema_describes_tui_as_an_interactive_command() {
    let dir = tempfile::tempdir().unwrap();
    let output = support::isolated_command(dir.path())
        .args(["schema", "--command", "tui"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let schema: serde_json::Value = serde_json::from_slice(&output).unwrap();
    let tui = schema["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "tui")
        .expect("tui command");
    assert_eq!(tui["output_kind"], "opaque");
    assert_eq!(tui["media_type"], "text/x-terminal");
    assert_eq!(tui["mutating"], true);
    assert_eq!(tui["effects"], "idempotent");
    assert!(tui.get("cardinality").is_none());
    assert_eq!(tui["args"][0]["name"], "REF");
}

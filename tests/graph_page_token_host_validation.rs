mod support;

use predicates::str::contains;
use sharepoint_cli::graph::{Cursor, encode_cursor, sites_scope};

#[test]
fn page_token_pointing_at_attacker_host_is_rejected() {
    let cursor = Cursor {
        scope: sites_scope(None),
        next: Some("https://attacker.example/v1.0/sites?$skiptoken=evil".to_string()),
        skip: 0,
    };
    let token = encode_cursor(&cursor);

    let dir = tempfile::tempdir().unwrap();

    support::isolated_command(dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CACHE_HOME", dir.path())
        .env(
            "MICROSOFT_GRAPH_ENDPOINT",
            "https://graph.microsoft.com/v1.0",
        )
        .env(
            "SHAREPOINT_TENANT_ID",
            "11111111-1111-1111-1111-111111111111",
        )
        .env("SHAREPOINT_CLIENT_ID", "client-1")
        .args(["--output", "json", "sites", "list", "--page", &token])
        .assert()
        .code(2)
        // Per the spec, errors go to stderr; the JSON envelope is the last line.
        .stderr(contains("host"));
}

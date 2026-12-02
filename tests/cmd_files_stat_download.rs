mod support;

use chrono::{Duration, Utc};
use predicates::str::contains;
use sharepoint_cli::auth::token_cache::{Account, CacheEntry, cache_key, upsert};
use wiremock::matchers::{method, path, query_param, query_param_contains};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn seed_cache(dir: &std::path::Path) {
    let cache_dir = dir.join("sharepoint");
    std::fs::create_dir_all(&cache_dir).unwrap();
    upsert(
        &cache_dir.join("tokens.json"),
        &cache_key("contoso", "client-1", "OID"),
        CacheEntry {
            account: Account {
                username: "u".into(),
                name: Some("n".to_string()),
                tenant_id: "contoso".into(),
                oid: "OID".into(),
            },
            access_token: "AT".into(),
            access_token_expires_at: Utc::now() + Duration::minutes(30),
            refresh_token: Some("RT".to_string()),
            scopes: vec![],
        },
    )
    .unwrap();
}

async fn baseline_mocks(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/sites/contoso.sharepoint.com:/sites/Marketing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "S1", "displayName": "Marketing",
            "webUrl": "https://contoso.sharepoint.com/sites/Marketing"
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sites/S1/drives"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "value": [{"id": "D1", "name": "Documents", "driveType": "documentLibrary"}]
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn files_stat_includes_download_url() {
    let server = MockServer::start().await;
    baseline_mocks(&server).await;
    // wiremock's path() matcher ignores the $select query string the binary sends.
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/Q4-plan.pptx"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "I1", "name": "Q4-plan.pptx", "size": 100,
            "lastModifiedDateTime": "2025-11-04T16:22:01Z",
            "parentReference": {"driveId": "D1", "path": "/drives/D1/root:"},
            "file": {"hashes": {"quickXorHash": "QX"}},
            "@microsoft.graph.downloadUrl": "https://short.example/download?token=abc"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    seed_cache(dir.path());

    support::isolated_command(dir.path())
        .env("XDG_CACHE_HOME", dir.path())
        .env("SHAREPOINT_TENANT_ID", "contoso")
        .env("SHAREPOINT_CLIENT_ID", "client-1")
        .env("SHAREPOINT_ACCESS_TOKEN", "FAKE")
        .env("MICROSOFT_GRAPH_ENDPOINT", server.uri())
        .args([
            "--output",
            "json",
            "files",
            "stat",
            "https://contoso.sharepoint.com/sites/Marketing/Documents/Q4-plan.pptx",
        ])
        .assert()
        .success()
        .stdout(contains("\"download_url\""))
        .stdout(contains("short.example/download"))
        .stdout(contains("Q4-plan.pptx"));
}

#[tokio::test]
async fn files_download_writes_stdout_with_dash() {
    let server = MockServer::start().await;
    baseline_mocks(&server).await;
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/hello.txt:/content"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"hello world".to_vec()))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    seed_cache(dir.path());

    support::isolated_command(dir.path())
        .env("XDG_CACHE_HOME", dir.path())
        .env("SHAREPOINT_TENANT_ID", "contoso")
        .env("SHAREPOINT_CLIENT_ID", "client-1")
        .env("SHAREPOINT_ACCESS_TOKEN", "FAKE")
        .env("MICROSOFT_GRAPH_ENDPOINT", server.uri())
        .args([
            "--quiet",
            "files",
            "download",
            "https://contoso.sharepoint.com/sites/Marketing/Documents/hello.txt",
            "--output",
            "-",
        ])
        .assert()
        .success()
        .stdout(predicates::ord::eq(b"hello world".as_ref()));
}

/// Graph metadata can leave out `parentReference.path`. The item's place is
/// still known from the request: `stat` names the item it was asked for and
/// `ls` lists the folder it was asked for.
#[tokio::test]
async fn paths_come_from_the_request_when_graph_omits_the_parent() {
    let server = MockServer::start().await;
    baseline_mocks(&server).await;
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/Plans/Q4%20plan.pptx"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "I1", "name": "Q4 plan.pptx", "size": 100,
            "parentReference": {"driveId": "D1"},
            "file": {}
        })))
        .mount(&server)
        .await;
    // SharePoint accepts any case; the parent Graph reports is the real one.
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/plans/q4%20plan.pptx"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "I1", "name": "Q4 plan.pptx", "size": 100,
            "parentReference": {"driveId": "D1", "path": "/drives/D1/root:/Plans"},
            "file": {}
        })))
        .mount(&server)
        .await;
    // The library root names itself "root"; Graph marks it only when asked.
    Mock::given(method("GET"))
        .and(path("/drives/D1/root"))
        .and(query_param_contains("$select", ",root,"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "R", "name": "root", "root": {}, "folder": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/drives/D1/root/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "value": [
                {"id": "F1", "name": "Plans", "folder": {}},
                {"id": "I0", "name": "top.txt", "size": 1, "file": {}}
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/Plans:/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "value": [{"id": "I1", "name": "Q4 plan.pptx", "size": 100, "file": {}}]
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    seed_cache(dir.path());
    let run = |args: &[&str]| -> serde_json::Value {
        let out = support::isolated_command(dir.path())
            .env("XDG_CACHE_HOME", dir.path())
            .env("SHAREPOINT_TENANT_ID", "contoso")
            .env("SHAREPOINT_CLIENT_ID", "client-1")
            .env("SHAREPOINT_ACCESS_TOKEN", "FAKE")
            .env("MICROSOFT_GRAPH_ENDPOINT", server.uri())
            .args(["--output", "json", "files"])
            .args(args)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice(&out).unwrap()
    };
    const LIBRARY: &str = "https://contoso.sharepoint.com/sites/Marketing/Documents";

    let stat = run(&["stat", &format!("{LIBRARY}/Plans/Q4%20plan.pptx")]);
    assert_eq!(stat["path"], "/Plans/Q4 plan.pptx", "{stat}");
    let stat = run(&["stat", &format!("{LIBRARY}/plans/q4%20plan.pptx")]);
    assert_eq!(stat["path"], "/Plans/Q4 plan.pptx", "{stat}");

    let stat = run(&["stat", LIBRARY]);
    assert_eq!(stat["path"], "/", "{stat}");

    let ls = run(&["ls", &format!("{LIBRARY}/Plans")]);
    assert_eq!(ls["items"][0]["path"], "/Plans/Q4 plan.pptx", "{ls}");

    let root = run(&["ls", LIBRARY]);
    assert_eq!(root["items"][0]["path"], "/Plans", "{root}");
    assert_eq!(root["items"][1]["path"], "/top.txt", "{root}");

    let tree = run(&["ls", "--recursive", LIBRARY]);
    let paths: Vec<&str> = tree["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].as_str().unwrap_or("null"))
        .collect();
    assert_eq!(
        paths,
        ["/Plans", "/top.txt", "/Plans/Q4 plan.pptx"],
        "{tree}"
    );
}

/// A browser URL names the library by its URL segment (`Shared Documents`),
/// which Graph reports in the drive's `webUrl`; its title is `Documents`.
#[tokio::test]
async fn a_browser_url_finds_the_library_by_its_url_name() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/sites/contoso.sharepoint.com:/sites/Marketing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "S1", "displayName": "Marketing",
            "webUrl": "https://contoso.sharepoint.com/sites/Marketing"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sites/S1/drives"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "value": [
                {"id": "D0", "name": "Site Assets", "driveType": "documentLibrary",
                 "webUrl": "https://contoso.sharepoint.com/sites/Marketing/SiteAssets"},
                {"id": "D1", "name": "Documents", "driveType": "documentLibrary",
                 "webUrl": "https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents"}
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/Q4-plan.pptx"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "I1", "name": "Q4-plan.pptx", "size": 100,
            "parentReference": {"driveId": "D1", "path": "/drives/D1/root:"},
            "file": {}
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    seed_cache(dir.path());
    let out = support::isolated_command(dir.path())
        .env("XDG_CACHE_HOME", dir.path())
        .env("SHAREPOINT_TENANT_ID", "contoso")
        .env("SHAREPOINT_CLIENT_ID", "client-1")
        .env("SHAREPOINT_ACCESS_TOKEN", "FAKE")
        .env("MICROSOFT_GRAPH_ENDPOINT", server.uri())
        .args([
            "--output",
            "json",
            "files",
            "stat",
            "https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/Q4-plan.pptx",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "I1", "{v}");
    assert_eq!(v["path"], "/Q4-plan.pptx", "{v}");
}

/// When one library's URL segment is another library's title, a browser URL
/// means the library at that URL and the `Site:Library` form means the title.
#[tokio::test]
async fn a_url_and_a_shorthand_reference_can_name_different_libraries() {
    let server = MockServer::start().await;
    baseline_mocks_with_drives(
        &server,
        serde_json::json!([
            {"id": "D1", "name": "Documents", "driveType": "documentLibrary",
             "webUrl": "https://contoso.sharepoint.com/sites/Marketing/Reports"},
            {"id": "D2", "name": "Reports", "driveType": "documentLibrary",
             "webUrl": "https://contoso.sharepoint.com/sites/Marketing/Reports2"}
        ]),
    )
    .await;
    for drive in ["D1", "D2"] {
        Mock::given(method("GET"))
            .and(path(format!("/drives/{drive}/root:/a.txt")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": format!("{drive}-a"), "name": "a.txt", "size": 1,
                "parentReference": {"driveId": drive, "path": format!("/drives/{drive}/root:")},
                "file": {}
            })))
            .mount(&server)
            .await;
    }

    let dir = tempfile::tempdir().unwrap();
    seed_cache(dir.path());
    let stat = |reference: &str| -> serde_json::Value {
        let out = support::isolated_command(dir.path())
            .env("XDG_CACHE_HOME", dir.path())
            .env("SHAREPOINT_TENANT_ID", "contoso")
            .env("SHAREPOINT_CLIENT_ID", "client-1")
            .env("SHAREPOINT_ACCESS_TOKEN", "FAKE")
            .env("MICROSOFT_GRAPH_ENDPOINT", server.uri())
            .args(["--output", "json", "files", "stat", reference])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice(&out).unwrap()
    };
    let v = stat("https://contoso.sharepoint.com/sites/Marketing/Reports/a.txt");
    assert_eq!(v["id"], "D1-a", "{v}");
    let v = stat("Marketing:Reports/a.txt");
    assert_eq!(v["id"], "D2-a", "{v}");
}

async fn baseline_mocks_with_drives(server: &MockServer, drives: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path("/sites/contoso.sharepoint.com:/sites/Marketing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "S1", "displayName": "Marketing",
            "webUrl": "https://contoso.sharepoint.com/sites/Marketing"
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sites"))
        .and(query_param("search", "Marketing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "value": [{
                "id": "S1", "displayName": "Marketing",
                "webUrl": "https://contoso.sharepoint.com/sites/Marketing"
            }]
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sites/S1/drives"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "value": drives })),
        )
        .mount(server)
        .await;
}

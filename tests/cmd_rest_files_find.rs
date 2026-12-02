mod support;

use assert_cmd::Command;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const COOKIE: &str = "FedAuth=F; rtFa=R";

fn sharepoint(server: &MockServer, cache: &std::path::Path) -> Command {
    let mut cmd = support::isolated_command(cache);
    cmd.env("SHAREPOINT_BACKEND", "rest")
        .env("SHAREPOINT_HOST", "contoso.sharepoint.com")
        .env("SHAREPOINT_REST_ENDPOINT", server.uri())
        .env("SHAREPOINT_COOKIE", COOKIE)
        .env_remove("SHAREPOINT_TENANT_ID")
        .env_remove("SHAREPOINT_CLIENT_ID");
    cmd
}

async fn mount_web(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/sites/Marketing/_api/web"))
        .and(header("cookie", COOKIE))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "Id": "W1", "Title": "Marketing", "Url": "https://contoso.sharepoint.com/sites/Marketing"
        })))
        .mount(server)
        .await;
}

async fn mount_lists(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/sites/Marketing/_api/web/lists"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "value": [
                {"Id": "L1", "Title": "Documents", "BaseTemplate": 101, "RootFolder": {"ServerRelativeUrl": "/sites/Marketing/Shared Documents"}}
            ]
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn find_searches_within_library() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path("/_api/search/query"))
        .and(query_param("startrow", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "PrimaryQueryResult": {"RelevantResults": {"TotalRows": 2, "RowCount": 2, "Table": {"Rows": [
                {"Cells": [
                    {"Key": "FileName", "Value": "budget.xlsx"},
                    {"Key": "Path", "Value": "https://contoso.sharepoint.com/sites/Marketing/Shared Documents/Fin/budget.xlsx"},
                    {"Key": "Size", "Value": "2048"},
                    {"Key": "UniqueId", "Value": "{B1}"}
                ]},
                {"Cells": [
                    {"Key": "FileName", "Value": "budget #2.xlsx"},
                    {"Key": "Path", "Value": "https://contoso.sharepoint.com/sites/Marketing/Shared Documents/Fin/budget #2.xlsx"},
                    {"Key": "UniqueId", "Value": "{B2}"}
                ]}
            ]}}}
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = sharepoint(&server, dir.path())
        .args([
            "--output",
            "json",
            "files",
            "find",
            "https://contoso.sharepoint.com/sites/Marketing/Documents",
            "--query",
            "budget",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["total"], 2);
    assert_eq!(v["items"][0]["name"], "budget.xlsx");
    assert_eq!(v["items"][0]["path"], "/Fin/budget.xlsx");
    assert_eq!(v["items"][0]["size"], 2048);
    assert_eq!(v["items"][0]["id"], "B1");
    // Search reports paths decoded; the links are encoded, so a `#` in a
    // name is not taken for a fragment.
    assert_eq!(
        v["items"][0]["web_url"],
        "https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/Fin/budget.xlsx"
    );
    assert_eq!(v["items"][1]["path"], "/Fin/budget #2.xlsx");
    assert_eq!(
        v["items"][1]["web_url"],
        "https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/Fin/budget%20%232.xlsx"
    );
}

const LIBRARY_REF: &str = "https://contoso.sharepoint.com/sites/Marketing/Documents";
const LIBRARY_URL: &str = "https://contoso.sharepoint.com/sites/Marketing/Shared Documents";

fn search_body(total: u64, rows: &[(&str, &str)]) -> serde_json::Value {
    let rows: Vec<_> = rows
        .iter()
        .map(|(name, path)| {
            serde_json::json!({"Cells": [
                {"Key": "FileName", "Value": name},
                {"Key": "Path", "Value": path}
            ]})
        })
        .collect();
    serde_json::json!({
        "PrimaryQueryResult": {"RelevantResults": {
            "TotalRows": total, "RowCount": rows.len(), "Table": {"Rows": rows}
        }}
    })
}

fn find(server: &MockServer, cache: &std::path::Path, extra: &[&str]) -> serde_json::Value {
    let mut args = vec!["--output", "json", "files", "find", LIBRARY_REF];
    args.extend_from_slice(extra);
    let out = sharepoint(server, cache)
        .args(&args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    serde_json::from_slice(&out).unwrap()
}

#[tokio::test]
async fn find_parenthesises_query_so_or_stays_in_library() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    let expected = format!("'(a OR b) path:\"{LIBRARY_URL}\" IsDocument:1'");
    Mock::given(method("GET"))
        .and(path("/_api/search/query"))
        .and(query_param("querytext", expected.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_body(
            1,
            &[("a.txt", &format!("{LIBRARY_URL}/a.txt"))],
        )))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let v = find(&server, dir.path(), &["--query", "a OR b"]);
    assert_eq!(v["total"], 1);
    assert_eq!(v["items"][0]["path"], "/a.txt");
    // The result carries no Size: unknown, not zero bytes.
    assert!(v["items"][0]["size"].is_null(), "{v}");
}

#[tokio::test]
async fn find_escapes_single_quotes_in_query() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    let expected = format!("'(O''Brien) path:\"{LIBRARY_URL}\" IsDocument:1'");
    Mock::given(method("GET"))
        .and(path("/_api/search/query"))
        .and(query_param("querytext", expected.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_body(
            1,
            &[("obrien.docx", &format!("{LIBRARY_URL}/obrien.docx"))],
        )))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let v = find(&server, dir.path(), &["--query", "O'Brien"]);
    assert_eq!(v["items"][0]["name"], "obrien.docx");
}

#[tokio::test]
async fn find_drops_rows_outside_the_library() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path("/_api/search/query"))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_body(
            3,
            &[
                ("in.txt", &format!("{LIBRARY_URL}/in.txt")),
                (
                    "other.txt",
                    "https://contoso.sharepoint.com/sites/Marketing/Shared Documents2/other.txt",
                ),
                (
                    "case.txt",
                    "https://contoso.sharepoint.com/sites/marketing/shared documents/Sub/case.txt",
                ),
            ],
        )))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let v = find(&server, dir.path(), &["--query", "txt", "--all"]);
    let names: Vec<_> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["in.txt", "case.txt"]);
    assert_eq!(v["items"][1]["path"], "/Sub/case.txt");
}

#[tokio::test]
async fn find_pages_with_startrow() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path("/_api/search/query"))
        .and(query_param("startrow", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_body(
            2,
            &[("one.txt", &format!("{LIBRARY_URL}/one.txt"))],
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/_api/search/query"))
        .and(query_param("startrow", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_body(
            2,
            &[("two.txt", &format!("{LIBRARY_URL}/two.txt"))],
        )))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let first = find(&server, dir.path(), &["--query", "txt", "--limit", "1"]);
    assert_eq!(first["items"][0]["name"], "one.txt");
    assert!(first["total"].is_null(), "more results remain: {first}");
    let token = first["next"].as_str().expect("next token").to_string();
    let second = find(
        &server,
        dir.path(),
        &["--query", "txt", "--limit", "1", "--page", &token],
    );
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_eq!(second["items"][0]["name"], "two.txt");
    assert!(second["next"].is_null());
    assert!(
        second["total"].is_null(),
        "a resumed response has not seen the earlier pages: {second}"
    );
}

#[tokio::test]
async fn find_name_reads_past_pages_without_matches() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path("/_api/search/query"))
        .and(query_param("startrow", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_body(
            3,
            &[
                ("a.txt", &format!("{LIBRARY_URL}/a.txt")),
                ("b.txt", &format!("{LIBRARY_URL}/b.txt")),
            ],
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/_api/search/query"))
        .and(query_param("startrow", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_body(
            3,
            &[("report.pdf", &format!("{LIBRARY_URL}/report.pdf"))],
        )))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let v = find(&server, dir.path(), &["--name", "*.pdf"]);
    let names: Vec<_> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["report.pdf"]);
    assert!(v["next"].is_null());
    assert_eq!(v["total"], 1);
}

#[tokio::test]
async fn find_is_scoped_to_the_referenced_folder() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    let expected = format!("'(*) path:\"{LIBRARY_URL}/Projects\" IsDocument:1'");
    // KQL `path:` is a URL prefix match, so the service also returns the
    // sibling folder `Projects 2024`; those rows must not be reported.
    Mock::given(method("GET"))
        .and(path("/_api/search/query"))
        .and(query_param("querytext", expected.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_body(
            3,
            &[
                ("plan.docx", &format!("{LIBRARY_URL}/Projects/plan.docx")),
                ("deep.txt", &format!("{LIBRARY_URL}/projects/Sub/deep.txt")),
                ("old.docx", &format!("{LIBRARY_URL}/Projects 2024/old.docx")),
            ],
        )))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = sharepoint(&server, dir.path())
        .args([
            "--output",
            "json",
            "files",
            "find",
            &format!("{LIBRARY_REF}/Projects/"),
            "--name",
            "*",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let paths: Vec<_> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["/Projects/plan.docx", "/projects/Sub/deep.txt"]);
    assert_eq!(v["total"], 2);
}

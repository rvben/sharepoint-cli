mod support;

use assert_cmd::Command;
use wiremock::matchers::{header, method, path};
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

const FILE_API: &str = "/sites/Marketing/_api/web/GetFileByServerRelativePath(decodedurl='/sites/Marketing/Shared%20Documents/Plans/q1.txt')";
const FILE_REF: &str = "https://contoso.sharepoint.com/sites/Marketing/Documents/Plans/q1.txt";

#[tokio::test]
async fn stat_returns_canonical_file() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path(FILE_API))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "UniqueId": "I9", "Name": "q1.txt",
            "ServerRelativeUrl": "/sites/Marketing/Shared Documents/Plans/q1.txt", "Length": "11"
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = sharepoint(&server, dir.path())
        .args(["--output", "json", "files", "stat", FILE_REF])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "I9");
    assert_eq!(v["path"], "/Plans/q1.txt");
    assert_eq!(v["size"], 11);
    assert!(v.get("download_url").is_none());
}

/// A browser URL names the library by its URL segment (`Shared Documents`),
/// not by its title (`Documents`); both reach the same library, so a web URL
/// the tool prints can be passed back to it.
#[tokio::test]
async fn a_browser_url_finds_the_library_by_its_url_name() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path(FILE_API))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "UniqueId": "I9", "Name": "q1.txt",
            "ServerRelativeUrl": "/sites/Marketing/Shared Documents/Plans/q1.txt", "Length": "11"
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let stat = |reference: &str| -> serde_json::Value {
        let out = sharepoint(&server, dir.path())
            .args(["--output", "json", "files", "stat", reference])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice(&out).unwrap()
    };
    let v = stat("https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/Plans/q1.txt");
    assert_eq!(v["id"], "I9", "{v}");
    assert_eq!(v["path"], "/Plans/q1.txt", "{v}");
    let again = stat(v["web_url"].as_str().unwrap());
    assert_eq!(again["id"], "I9", "{again}");
}

#[tokio::test]
async fn download_to_stdout_streams_value() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path(format!("{FILE_API}/$value")))
        .and(header("cookie", COOKIE))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"hello world".to_vec()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    sharepoint(&server, dir.path())
        .args(["files", "download", FILE_REF, "--path", "-"])
        .assert()
        .success()
        .stdout("hello world");
}

#[tokio::test]
async fn download_treats_api_named_library_folders_as_regular_paths() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path("/sites/Marketing/_api/web/GetFileByServerRelativePath(decodedurl='/sites/Marketing/Shared%20Documents/_api/v2.1/notes.txt')/$value"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ordinary text"))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    sharepoint(&server, dir.path())
        .args([
            "files",
            "download",
            "https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/_api/v2.1/notes.txt",
            "--path",
            "-",
        ])
        .assert()
        .success()
        .stdout("ordinary text");
}

#[tokio::test]
async fn stat_falls_back_to_folder_when_file_is_missing() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path(
            "/sites/Marketing/_api/web/GetFileByServerRelativePath(decodedurl='/sites/Marketing/Shared%20Documents/Plans')",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "error": {"code": "-2130575338", "message": {"value": "File Not Found."}}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/sites/Marketing/_api/web/GetFolderByServerRelativePath(decodedurl='/sites/Marketing/Shared%20Documents/Plans')",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "UniqueId": "F1", "Name": "Plans",
            "ServerRelativeUrl": "/sites/Marketing/Shared Documents/Plans"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = sharepoint(&server, dir.path())
        .args([
            "--output",
            "json",
            "files",
            "stat",
            "https://contoso.sharepoint.com/sites/Marketing/Documents/Plans",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "F1");
    assert_eq!(v["kind"], "folder");
    assert_eq!(v["path"], "/Plans");
}

/// A library view link names its folder with `id`, or with `RootFolder` in a
/// classic view; both open that folder, not the library root, and an empty
/// `id` leaves `RootFolder` to name it.
#[tokio::test]
async fn a_library_view_link_opens_the_folder_it_names() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path(
            "/sites/Marketing/_api/web/GetFileByServerRelativePath(decodedurl='/sites/Marketing/Shared%20Documents/Plans')",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "error": {"code": "-2130575338", "message": {"value": "File Not Found."}}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/sites/Marketing/_api/web/GetFolderByServerRelativePath(decodedurl='/sites/Marketing/Shared%20Documents/Plans')",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "UniqueId": "F1", "Name": "Plans",
            "ServerRelativeUrl": "/sites/Marketing/Shared Documents/Plans"
        })))
        .expect(3)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let view =
        "https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/Forms/AllItems.aspx";
    for query in [
        "id=%2Fsites%2FMarketing%2FShared%20Documents%2FPlans",
        "RootFolder=%2Fsites%2FMarketing%2FShared%20Documents%2FPlans&FolderCTID=0x0120",
        "id=&RootFolder=%2Fsites%2FMarketing%2FShared%20Documents%2FPlans",
    ] {
        let out = sharepoint(&server, dir.path())
            .args([
                "--output",
                "json",
                "files",
                "stat",
                &format!("{view}?{query}"),
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["id"], "F1", "{query}: {v}");
        assert_eq!(v["path"], "/Plans", "{query}: {v}");
    }
}

/// The library root is at `/` in the library, not at a folder named after
/// the root folder's URL.
#[tokio::test]
async fn stat_of_the_library_root_reports_its_path_as_slash() {
    let server = MockServer::start().await;
    mount_web(&server).await;
    mount_lists(&server).await;
    Mock::given(method("GET"))
        .and(path(
            "/sites/Marketing/_api/web/GetFileByServerRelativePath(decodedurl='/sites/Marketing/Shared%20Documents')",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "error": {"code": "-2130575338", "message": {"value": "File Not Found."}}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/sites/Marketing/_api/web/GetFolderByServerRelativePath(decodedurl='/sites/Marketing/Shared%20Documents')",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "UniqueId": "R1", "Name": "Shared Documents",
            "ServerRelativeUrl": "/sites/Marketing/Shared Documents"
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = sharepoint(&server, dir.path())
        .args([
            "--output",
            "json",
            "files",
            "stat",
            "https://contoso.sharepoint.com/sites/Marketing/Documents",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["kind"], "folder", "{v}");
    assert_eq!(v["path"], "/", "{v}");
}

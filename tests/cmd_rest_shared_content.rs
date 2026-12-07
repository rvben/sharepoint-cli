mod support;

use assert_cmd::Command;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const HOST: &str = "contoso-my.sharepoint.com";
const COOKIE: &str = "FedAuth=F; rtFa=R";
const LINK: &str =
    "https://contoso-my.sharepoint.com/:v:/g/personal/example/opaque-secret?e=example";
const TRANSCRIPT_PATH: &str = "/personal/example/_api/v2.1/drives/b!drive/items/item/versions/current/media/transcripts/track/content";
const WEBVTT: &str = "WEBVTT\r\n\r\n00:00:00.000 --> 00:00:01.000\r\nHello\r\n";
const REQUEST_ID: &str = "01234567-89ab-cdef-0123-456789abcdef";

fn command(server: &MockServer, cache: &std::path::Path) -> Command {
    let mut cmd = support::isolated_command(cache);
    cmd.env("SHAREPOINT_BACKEND", "rest")
        .env("SHAREPOINT_HOST", HOST)
        .env("SHAREPOINT_REST_ENDPOINT", server.uri())
        .env("SHAREPOINT_COOKIE", COOKIE)
        .env("SHAREPOINT_READ_ONLY", "true");
    cmd
}

fn item_path(link: &str) -> String {
    format!(
        "/_api/v2.0/shares/u!{}/driveItem",
        URL_SAFE_NO_PAD.encode(link)
    )
}

async fn mount_item(server: &MockServer, link: &str, name: &str, count: u64) {
    Mock::given(method("GET"))
        .and(path(item_path(link)))
        .and(header("cookie", COOKIE))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "item",
            "name": name,
            "size": 6,
            "file": {},
            "webUrl": "https://contoso-my.sharepoint.com/%3Av%3A/g/personal/example/opaque-secret?e=example",
            "@microsoft.graph.downloadUrl": "https://contoso-my.sharepoint.com/_layouts/15/download.aspx?tempauth=signed",
            "parentReference": { "driveId": "b!drive", "path": "/drives/b!drive/root:/Recordings" },
            "sharepointIds": {
                "siteId": "site",
                "webId": "web",
                "siteUrl": "https://contoso-my.sharepoint.com/personal/example"
            }
        })))
        .expect(count)
        .mount(server)
        .await;
}

#[tokio::test]
async fn sharing_link_resolves_to_item_and_downloads_with_the_existing_session() {
    let server = MockServer::start().await;
    mount_item(&server, LINK, "Meeting recording.mp4", 2).await;
    Mock::given(method("GET"))
        .and(path(format!("{}/content", item_path(LINK))))
        .and(header("cookie", COOKIE))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"record".to_vec()))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let stat = command(&server, dir.path())
        .args(["files", "stat", LINK])
        .assert()
        .success();
    let value: serde_json::Value = serde_json::from_slice(&stat.get_output().stdout).unwrap();
    assert_eq!(value["id"], "item");
    assert_eq!(value["path"], "/Recordings/Meeting recording.mp4");
    assert!(value["web_url"].is_null());
    assert!(value.get("download_url").is_none());
    assert_eq!(value["drive"], json!({ "id": "b!drive", "name": null }));
    assert_eq!(
        value["site"]["url"],
        "https://contoso-my.sharepoint.com/personal/example"
    );
    command(&server, dir.path())
        .current_dir(dir.path())
        .args(["files", "download", LINK])
        .assert()
        .success();
    assert_eq!(
        std::fs::read(dir.path().join("Meeting recording.mp4")).unwrap(),
        b"record"
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|request| !request.headers.contains_key("prefer"))
    );
}

#[tokio::test]
async fn transcript_download_uses_the_exact_media_route_and_can_stream_vtt() {
    let server = MockServer::start().await;
    let reference = format!("https://{HOST}{TRANSCRIPT_PATH}");
    Mock::given(method("GET"))
        .and(path(TRANSCRIPT_PATH))
        .and(header("cookie", COOKIE))
        .and(header("accept", "text/vtt"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(WEBVTT, "text/vtt"))
        .expect(2)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args(["files", "download", &reference, "--path", "-"])
        .assert()
        .success()
        .stdout(WEBVTT);
    command(&server, dir.path())
        .current_dir(dir.path())
        .args(["files", "download", &reference])
        .assert()
        .success();
    assert_eq!(
        std::fs::read(dir.path().join("transcript.vtt")).unwrap(),
        WEBVTT.as_bytes()
    );
    command(&server, dir.path())
        .current_dir(dir.path())
        .args(["files", "download", &reference])
        .assert()
        .code(2)
        .stdout("");
}

#[tokio::test]
async fn sharing_download_follows_one_same_origin_storage_redirect_without_cookies() {
    let server = MockServer::start().await;
    let link = "https://contoso-my.sharepoint.com/:x:/g/personal/example/opaque-secret";
    let content = format!("{}/content", item_path(link));
    let redirect = "/personal/example/_layouts/15/download.aspx?tempauth=signed";
    Mock::given(method("GET"))
        .and(path(content))
        .and(header("cookie", COOKIE))
        .respond_with(ResponseTemplate::new(302).insert_header("location", redirect))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/personal/example/_layouts/15/download.aspx"))
        .and(wiremock::matchers::query_param("tempauth", "signed"))
        .and(|request: &wiremock::Request| !request.headers.contains_key("cookie"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"spreadsheet".to_vec()))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args(["files", "download", link, "--path", "-"])
        .assert()
        .success()
        .stdout("spreadsheet");
}

#[tokio::test]
async fn sharing_download_refuses_cross_origin_redirect_without_exposing_its_url() {
    use predicates::prelude::*;
    let server = MockServer::start().await;
    let other = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{}/content", item_path(LINK))))
        .respond_with(ResponseTemplate::new(302).insert_header(
            "location",
            format!(
                "{}/_layouts/15/download.aspx?tempauth=redirect-secret",
                other.uri()
            ),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args(["files", "download", LINK, "--path", "-"])
        .assert()
        .code(3)
        .stdout("")
        .stderr(
            predicate::str::contains("redirected")
                .and(predicate::str::contains("redirect-secret").not()),
        );
    assert!(other.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn access_denied_has_no_payload_or_partial_file_and_redacts_a_reflected_link() {
    use predicates::prelude::*;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_api/web/currentuser"))
        .and(header("cookie", COOKIE))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Title": "Fixture User",
            "Email": "fixture@contoso.com",
            "LoginName": "fixture"
        })))
        .expect(2)
        .mount(&server)
        .await;
    for (route, envelope, code, id_header) in [
        (item_path(LINK), "error", "accessDenied", "SPRequestGuid"),
        (
            format!("{}/content", item_path(LINK)),
            "odata.error",
            "accessDenied",
            "SPRequestGuid",
        ),
        (TRANSCRIPT_PATH.into(), "error", "notAllowed", "request-id"),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .and(header("cookie", COOKIE))
            .respond_with(
                ResponseTemplate::new(403)
                    .insert_header(id_header, REQUEST_ID)
                    .set_body_json(json!({
                        (envelope): {
                            "code": code,
                            "message": format!("{LINK} {} {COOKIE}", item_path(LINK))
                        }
                    })),
            )
            .expect(1)
            .mount(&server)
            .await;
    }
    let dir = tempfile::tempdir().unwrap();
    let assert_verified = || {
        let out = command(&server, dir.path())
            .args(["auth", "status"])
            .assert()
            .success();
        let value: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        assert_eq!(value["verified"], true);
    };
    assert_verified();
    let output = dir.path().join("new/meeting.vtt");
    let reference = format!("https://{HOST}{TRANSCRIPT_PATH}");
    for (args, code) in [
        (vec!["files", "stat", LINK], "accessDenied"),
        (
            vec!["files", "download", LINK, "--path", "-"],
            "accessDenied",
        ),
        (
            vec![
                "files",
                "download",
                &reference,
                "--path",
                output.to_str().unwrap(),
            ],
            "notAllowed",
        ),
    ] {
        command(&server, dir.path())
            .args(args)
            .assert()
            .code(3)
            .stdout("")
            .stderr(
                predicate::str::contains(r#""kind":"permission_denied""#)
                    .and(predicate::str::contains("403"))
                    .and(predicate::str::contains(format!("service code {code}")))
                    .and(predicate::str::contains(format!("request ID {REQUEST_ID}")))
                    .and(predicate::str::contains("No app token could be obtained"))
                    .and(predicate::str::contains("Check this account's access"))
                    .and(predicate::str::contains("auth login").not())
                    .and(predicate::str::contains(COOKIE).not())
                    .and(predicate::str::contains("opaque-secret").not())
                    .and(predicate::str::contains(item_path(LINK)).not()),
            );
    }
    assert!(!output.parent().unwrap().exists());
    assert_verified();
    // Each refused request is followed by one attempt to get an app token.
    assert_eq!(server.received_requests().await.unwrap().len(), 8);
}

#[tokio::test]
async fn unrecognized_error_details_are_omitted_and_large_bodies_keep_the_request_id() {
    use predicates::prelude::*;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(item_path(LINK)))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("SPRequestGuid", "invalid-header-secret")
                .insert_header("request-id", "invalid-request-secret")
                .set_body_json(json!({"error": {"code": "unrecognizedSecret"}})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(TRANSCRIPT_PATH))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("SPRequestGuid", "invalid-header-secret")
                .insert_header("request-id", REQUEST_ID)
                .set_body_json(json!({
                    "error": {"code": "notAllowed", "message": "large".repeat(20_000)}
                })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args(["files", "stat", LINK])
        .assert()
        .code(3)
        .stdout("")
        .stderr(
            predicate::str::contains("SharePoint 403 (Access denied)")
                .and(predicate::str::contains("unrecognizedSecret").not())
                .and(predicate::str::contains("invalid-header-secret").not())
                .and(predicate::str::contains("invalid-request-secret").not()),
        );
    command(&server, dir.path())
        .args([
            "files",
            "download",
            &format!("https://{HOST}{TRANSCRIPT_PATH}"),
            "--path",
            "-",
        ])
        .assert()
        .code(3)
        .stdout("")
        .stderr(
            predicate::str::contains("SharePoint 403")
                .and(predicate::str::contains(format!("request ID {REQUEST_ID}")))
                .and(predicate::str::contains("invalid-header-secret").not())
                .and(predicate::str::contains("notAllowed").not()),
        );
    // Each refused request is followed by one attempt to get an app token.
    assert_eq!(server.received_requests().await.unwrap().len(), 4);
}

#[tokio::test]
async fn expired_transcript_session_still_suggests_signing_in() {
    use predicates::prelude::*;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(TRANSCRIPT_PATH))
        .and(header("cookie", COOKIE))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args([
            "files",
            "download",
            &format!("https://{HOST}{TRANSCRIPT_PATH}"),
            "--path",
            "-",
        ])
        .assert()
        .code(3)
        .stdout("")
        .stderr(
            predicate::str::contains(r#""kind":"auth""#)
                .and(predicate::str::contains("401"))
                .and(predicate::str::contains("sharepoint auth login")),
        );
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn transcript_rejects_html_before_stdout_or_overwriting_files() {
    use predicates::prelude::*;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(TRANSCRIPT_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>sign in</html>"))
        .expect(2)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let reference = format!("https://{HOST}{TRANSCRIPT_PATH}");
    command(&server, dir.path())
        .args(["files", "download", &reference, "--path", "-"])
        .assert()
        .code(5)
        .stdout("")
        .stderr(predicate::str::contains("did not return WebVTT"));
    let target = dir.path().join("saved.vtt");
    std::fs::write(&target, b"existing").unwrap();
    command(&server, dir.path())
        .args([
            "files",
            "download",
            &reference,
            "--path",
            target.to_str().unwrap(),
            "--overwrite",
        ])
        .assert()
        .code(5);
    assert_eq!(std::fs::read(&target).unwrap(), b"existing");
}

#[tokio::test]
async fn transcript_rejects_partial_content_even_with_a_webvtt_header() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(TRANSCRIPT_PATH))
        .respond_with(
            ResponseTemplate::new(206)
                .insert_header("content-range", "bytes 0-7/200")
                .set_body_raw("WEBVTT\n\n", "text/vtt"),
        )
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args([
            "files",
            "download",
            &format!("https://{HOST}{TRANSCRIPT_PATH}"),
            "--path",
            "-",
        ])
        .assert()
        .code(5)
        .stdout("")
        .stderr(predicates::str::contains("206 Partial Content"));
}

#[tokio::test]
async fn unsupported_links_and_wrong_profile_fail_before_http() {
    use predicates::prelude::*;
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let external = LINK.replace(HOST, "other.sharepoint.com");
    let insecure = LINK.replacen("https:", "http:", 1);
    let malformed = LINK.replace(HOST, &format!("{HOST}:bad"));
    let injected = format!(
        "https://{HOST}{}",
        TRANSCRIPT_PATH.replace("/track/", "/bad%2Ftrack/")
    );
    let unrelated = format!("https://{HOST}/personal/example/_api/v2.1/me");
    for reference in [&external, &insecure, &malformed, &injected, &unrelated] {
        command(&server, dir.path())
            .args(["files", "download", reference, "--path", "-"])
            .assert()
            .code(2)
            .stdout("")
            .stderr(predicate::str::contains("opaque-secret").not());
    }
    command(&server, dir.path())
        .env("SHAREPOINT_BACKEND", "graph")
        .args(["files", "stat", LINK])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "require a SharePoint REST profile",
        ));
    command(&server, dir.path())
        .args(["files", "ls", LINK])
        .assert()
        .code(2)
        .stderr(
            predicate::str::contains("files stat or files download")
                .and(predicate::str::contains("opaque-secret").not()),
        );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn sharing_download_does_not_use_a_path_from_the_remote_filename() {
    use predicates::prelude::*;
    let server = MockServer::start().await;
    let link = "https://contoso-my.sharepoint.com/:w:/g/personal/example/opaque-secret";
    mount_item(&server, link, "../unsafe.docx", 1).await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .current_dir(dir.path())
        .args(["files", "download", link])
        .assert()
        .code(5)
        .stderr(predicate::str::contains("specify --path"));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// A tenant that refuses the cookie session on media routes: `routes` answer
/// 403 unless the request carries the app token that `web` issues.
async fn app_only_server(web: &str, routes: &[&str]) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{web}/_api/contextinfo")))
        .and(header("cookie", COOKIE))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "FormDigestValue": "digest" })),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{web}/_api/SP.OAuth.Token/Acquire()")))
        .and(header("cookie", COOKIE))
        .and(header("x-requestdigest", "digest"))
        .and(wiremock::matchers::body_json(json!({
            "resource": format!("https://{HOST}"),
            "tokenType": "SPO"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "access_token": "tok" })))
        .expect(1)
        .mount(&server)
        .await;
    for route in routes {
        Mock::given(method("GET"))
            .and(path(*route))
            .and(|request: &wiremock::Request| !request.headers.contains_key("authorization"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": { "code": "accessDenied" }
            })))
            .expect(0..=1)
            .mount(&server)
            .await;
    }
    server
}

fn with_token() -> impl wiremock::Match {
    |request: &wiremock::Request| {
        let sent = |name: &str| request.headers.get(name).and_then(|v| v.to_str().ok());
        sent("cookie") == Some(COOKIE) && sent("authorization") == Some("Bearer tok")
    }
}

#[tokio::test]
async fn a_refused_session_gets_one_app_token_for_the_whole_download() {
    let item = item_path(LINK);
    let content = format!("{item}/content");
    let server = app_only_server("/personal/example", &[&item, &content]).await;
    Mock::given(method("GET"))
        .and(path(item.clone()))
        .and(with_token())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "item", "name": "Meeting recording.mp4", "size": 6, "file": {}
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(content))
        .and(with_token())
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"record".to_vec()))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .current_dir(dir.path())
        .args(["files", "download", LINK])
        .assert()
        .success();
    assert_eq!(
        std::fs::read(dir.path().join("Meeting recording.mp4")).unwrap(),
        b"record"
    );
    // Refused item, two token requests, then item and content with the token.
    assert_eq!(server.received_requests().await.unwrap().len(), 5);
}

#[tokio::test]
async fn a_root_site_link_asks_the_root_web_for_the_app_token() {
    let link = "https://contoso-my.sharepoint.com/:v:/g/opaque-secret";
    let item = item_path(link);
    let server = app_only_server("", &[&item]).await;
    Mock::given(method("GET"))
        .and(path(item))
        .and(with_token())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "item", "name": "Meeting recording.mp4", "size": 6, "file": {}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args(["files", "stat", link])
        .assert()
        .success();
}

#[tokio::test]
async fn transcript_follows_its_stream_redirect_without_credentials() {
    // The site name contains "/content", which is also the route's last segment.
    let content = TRANSCRIPT_PATH.replace("/personal/example", "/sites/content-hub");
    let stream = format!(
        "{}/streamContent",
        content.strip_suffix("/content").unwrap()
    );
    let server = app_only_server("/sites/content-hub", &[&content]).await;
    Mock::given(method("GET"))
        .and(path(content.clone()))
        .and(with_token())
        .and(header("accept", "text/vtt"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{stream}?tempauth=signed")),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(stream))
        .and(wiremock::matchers::query_param("tempauth", "signed"))
        .and(|request: &wiremock::Request| {
            !request.headers.contains_key("cookie")
                && !request.headers.contains_key("authorization")
        })
        .respond_with(ResponseTemplate::new(200).set_body_raw(WEBVTT, "text/vtt"))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args([
            "files",
            "download",
            &format!("https://{HOST}{content}"),
            "--path",
            "-",
        ])
        .assert()
        .success()
        .stdout(WEBVTT);
}

#[tokio::test]
async fn transcript_refuses_a_redirect_to_anything_but_its_own_stream() {
    use predicates::prelude::*;
    let other_track = TRANSCRIPT_PATH.replace("/track/content", "/other/streamContent");
    let own_stream = TRANSCRIPT_PATH.replace("/track/content", "/track/streamContent");
    for location in [
        format!("{other_track}?tempauth=redirect-secret"),
        format!("{own_stream}?other=redirect-secret"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(TRANSCRIPT_PATH))
            .respond_with(ResponseTemplate::new(302).insert_header("location", location))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        command(&server, dir.path())
            .args([
                "files",
                "download",
                &format!("https://{HOST}{TRANSCRIPT_PATH}"),
                "--path",
                "-",
            ])
            .assert()
            .code(3)
            .stdout("")
            .stderr(
                predicate::str::contains("redirected")
                    .and(predicate::str::contains("redirect-secret").not()),
            );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn token_requests_and_requests_with_the_token_retry_a_transient_503() {
    let item = item_path(LINK);
    let server = MockServer::start().await;
    let busy_once = |verb: &'static str, route: String| {
        Mock::given(method(verb))
            .and(path(route))
            .and(|request: &wiremock::Request| {
                request.method.as_str() == "POST" || request.headers.contains_key("authorization")
            })
            .respond_with(ResponseTemplate::new(503).insert_header("retry-after", "0"))
            .up_to_n_times(1)
            .expect(1)
            .with_priority(1)
    };
    busy_once("POST", "/personal/example/_api/contextinfo".into())
        .mount(&server)
        .await;
    busy_once(
        "POST",
        "/personal/example/_api/SP.OAuth.Token/Acquire()".into(),
    )
    .mount(&server)
    .await;
    busy_once("GET", item.clone()).mount(&server).await;
    Mock::given(method("POST"))
        .and(path("/personal/example/_api/contextinfo"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "FormDigestValue": "digest" })),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/personal/example/_api/SP.OAuth.Token/Acquire()"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "access_token": "tok" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(item.clone()))
        .and(with_token())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "item", "name": "Meeting recording.mp4", "size": 6, "file": {}
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(item))
        .respond_with(ResponseTemplate::new(403))
        .expect(1)
        .with_priority(9)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args(["files", "stat", LINK])
        .assert()
        .success();
}

#[tokio::test]
async fn a_denial_that_survives_the_app_token_names_what_blocked_it() {
    use predicates::prelude::*;
    let item = item_path(LINK);
    let content = format!("{item}/content");
    let denied =
        || ResponseTemplate::new(403).set_body_json(json!({ "error": { "code": "accessDenied" } }));
    // The item is refused with the token too.
    let server = app_only_server("/personal/example", &[&item]).await;
    Mock::given(method("GET"))
        .and(path(item.clone()))
        .and(with_token())
        .respond_with(denied())
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args(["files", "stat", LINK])
        .assert()
        .code(3)
        .stderr(
            predicate::str::contains("service code accessDenied")
                .and(predicate::str::contains("app token").not())
                .and(predicate::str::contains("view-only").not()),
        );

    // The content redirects to storage, which refuses the download.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(content))
        .respond_with(ResponseTemplate::new(302).insert_header(
            "location",
            "/personal/example/_layouts/15/download.aspx?tempauth=signed",
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/personal/example/_layouts/15/download.aspx"))
        .respond_with(denied())
        .expect(1)
        .mount(&server)
        .await;
    command(&server, dir.path())
        .args(["files", "download", LINK, "--path", "-"])
        .assert()
        .code(3)
        .stdout("")
        .stderr(
            predicate::str::contains("service code accessDenied")
                .and(predicate::str::contains("may be view-only"))
                .and(predicate::str::contains("app token").not()),
        );
}

// Whitespace and key order differ from what a serializer would write, so an
// identical copy proves the body was passed through.
const TRANSCRIPT_JSON: &str = "{ \"events\":[],\r\n  \"entries\": [ {\"speakerDisplayName\":\"Alex Example\",\"text\":\"Hello\",\"startOffset\":\"00:00:00.0000000\"} ] }\n";

#[tokio::test]
async fn transcript_json_asks_for_the_json_form_and_writes_the_document_unchanged() {
    use wiremock::matchers::{query_param, query_param_is_missing};
    let server = MockServer::start().await;
    let reference = format!("https://{HOST}{TRANSCRIPT_PATH}");
    Mock::given(method("GET"))
        .and(path(TRANSCRIPT_PATH))
        .and(query_param("format", "json"))
        .and(header("cookie", COOKIE))
        .and(header("accept", "application/json"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(TRANSCRIPT_JSON, "application/json"))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(TRANSCRIPT_PATH))
        .and(query_param_is_missing("format"))
        .and(header("accept", "text/vtt"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(WEBVTT, "text/vtt"))
        .expect(2)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args([
            "files", "download", &reference, "--format", "json", "--path", "-",
        ])
        .assert()
        .success()
        .stdout(TRANSCRIPT_JSON);
    command(&server, dir.path())
        .current_dir(dir.path())
        .args(["files", "download", &reference, "--format", "json"])
        .assert()
        .success();
    assert_eq!(
        std::fs::read(dir.path().join("transcript.json")).unwrap(),
        TRANSCRIPT_JSON.as_bytes()
    );
    for explicit in [&["--format", "vtt"][..], &[]] {
        command(&server, dir.path())
            .args(["files", "download", &reference, "--path", "-"])
            .args(explicit)
            .assert()
            .success()
            .stdout(WEBVTT);
    }
}

#[tokio::test]
async fn transcript_json_follows_its_stream_redirect_without_credentials() {
    let stream = TRANSCRIPT_PATH.replace("/track/content", "/track/streamContent");
    let server = app_only_server("/personal/example", &[TRANSCRIPT_PATH]).await;
    Mock::given(method("GET"))
        .and(path(TRANSCRIPT_PATH))
        .and(wiremock::matchers::query_param("format", "json"))
        .and(with_token())
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{stream}?tempauth=signed")),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(stream))
        .and(wiremock::matchers::query_param("tempauth", "signed"))
        .and(header("accept", "application/json"))
        .and(|request: &wiremock::Request| {
            !request.headers.contains_key("cookie")
                && !request.headers.contains_key("authorization")
        })
        .respond_with(ResponseTemplate::new(200).set_body_raw(TRANSCRIPT_JSON, "application/json"))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    command(&server, dir.path())
        .args([
            "files",
            "download",
            &format!("https://{HOST}{TRANSCRIPT_PATH}"),
            "--format",
            "json",
            "--path",
            "-",
        ])
        .assert()
        .success()
        .stdout(TRANSCRIPT_JSON);
}

#[tokio::test]
async fn transcript_json_rejects_other_bodies_before_stdout_or_overwriting_files() {
    use predicates::prelude::*;
    let reference = format!("https://{HOST}{TRANSCRIPT_PATH}");
    for body in [
        "<html>sign in</html>",
        // Valid up to the point where the connection would have been cut.
        "{\"entries\":[{\"text\":\"Hello\"}",
        "{\"entries\":[]} trailing",
        "[]",
        "",
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(TRANSCRIPT_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .expect(2)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        command(&server, dir.path())
            .args([
                "files", "download", &reference, "--format", "json", "--path", "-",
            ])
            .assert()
            .code(5)
            .stdout("")
            .stderr(predicate::str::contains(
                "did not return a JSON transcript document",
            ));
        let target = dir.path().join("saved.json");
        std::fs::write(&target, b"existing").unwrap();
        command(&server, dir.path())
            .args([
                "files",
                "download",
                &reference,
                "--format",
                "json",
                "--overwrite",
                "--path",
            ])
            .arg(&target)
            .assert()
            .code(5);
        assert_eq!(std::fs::read(&target).unwrap(), b"existing", "{body}");
    }
}

#[tokio::test]
async fn format_is_refused_for_anything_but_a_transcript_before_http() {
    use predicates::prelude::*;
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    for reference in [LINK, "Marketing:Shared Documents/report.docx"] {
        command(&server, dir.path())
            .args([
                "files", "download", reference, "--format", "json", "--path", "-",
            ])
            .assert()
            .code(2)
            .stdout("")
            .stderr(
                predicate::str::contains("--format applies only to a Teams transcript")
                    .and(predicate::str::contains("opaque-secret").not()),
            );
    }
    // The form is an option: a query on the URL stays refused, with a pointer.
    command(&server, dir.path())
        .args([
            "files",
            "download",
            &format!("https://{HOST}{TRANSCRIPT_PATH}?format=json"),
            "--path",
            "-",
        ])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::contains("--format json"));
    assert!(server.received_requests().await.unwrap().is_empty());
}

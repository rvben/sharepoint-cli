mod support;

use serde_json::json;
use sharepoint_cli::graph::{Cursor, encode_cursor, sites_scope};
use support::backend::{BACKENDS, Backend, LIBRARY_REF};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn page_tokens_cannot_send_credentials_to_another_port_on_the_same_host() {
    for backend in BACKENDS {
        let origin = backend.server().await;
        let foreign = MockServer::start().await;
        let token = encode_cursor(&Cursor {
            scope: sites_scope(None),
            next: Some(format!("{}/steal", foreign.uri())),
            skip: 0,
        });
        let root = tempfile::tempdir().unwrap();
        backend
            .command(&origin.uri(), root.path())
            .args(["sites", "list", "--page", &token])
            .assert()
            .code(2);
        assert!(
            foreign.received_requests().await.unwrap().is_empty(),
            "{backend:?}"
        );
    }
}

#[tokio::test]
async fn graph_server_continuations_cannot_send_bearer_tokens_to_another_origin() {
    for command in [
        vec!["sites", "list", "--all"],
        vec![
            "drives",
            "list",
            "https://contoso.sharepoint.com/sites/Marketing",
            "--all",
        ],
        vec!["files", "ls", LIBRARY_REF, "--all"],
        vec!["files", "find", LIBRARY_REF, "--all"],
    ] {
        let backend = Backend::Graph;
        let server = backend.server().await;
        let foreign = MockServer::start().await;
        let route = match command.as_slice() {
            ["sites", ..] => "/me/followedSites",
            ["drives", ..] => "/sites/S1/drives",
            ["files", "find", ..] => "/drives/D1/root/search(q='%2A')",
            _ => "/drives/D1/root/children",
        };
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "value": [], "@odata.nextLink": format!("{}/steal", foreign.uri())
            })))
            .with_priority(1)
            .mount(&server)
            .await;
        let root = tempfile::tempdir().unwrap();
        backend
            .command(&server.uri(), root.path())
            .args(command)
            .assert()
            .code(5);
        assert!(foreign.received_requests().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn graph_cyclic_continuations_fail_instead_of_looping() {
    for command in [
        vec!["sites", "list", "--all"],
        vec![
            "drives",
            "list",
            "https://contoso.sharepoint.com/sites/Marketing",
            "--all",
        ],
        vec!["files", "ls", LIBRARY_REF, "--all"],
        vec!["files", "ls", LIBRARY_REF, "--recursive"],
        vec!["files", "find", LIBRARY_REF, "--all"],
    ] {
        let backend = Backend::Graph;
        let server = backend.server().await;
        // Keep resolution working, then introduce a cycle only in the selected collection.
        let route = match command.as_slice() {
            ["sites", ..] => "/me/followedSites",
            ["drives", ..] => "/sites/S1/drives",
            ["files", "find", ..] => "/drives/D1/root/search(q='%2A')",
            _ => "/drives/D1/root/children",
        };
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "value": [], "@odata.nextLink": format!("{}{route}", server.uri())
            })))
            .with_priority(1)
            .mount(&server)
            .await;
        let root = tempfile::tempdir().unwrap();
        let out = backend
            .command(&server.uri(), root.path())
            .timeout(std::time::Duration::from_secs(5))
            .args(command)
            .assert()
            .code(5)
            .get_output()
            .clone();
        assert!(out.stdout.is_empty());
        let error: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("repeated a continuation")
        );
    }
}

/// A page token resumes only the listing it came from. Its continuation URL
/// names what it lists, so resumed with another folder, query or filter it
/// would list that under the wrong heading: the listing would misreport where
/// its items are.
#[tokio::test]
async fn page_tokens_resume_only_the_listing_they_came_from() {
    struct Listing<'a> {
        route: &'a str,
        first: Vec<&'a str>,
        others: Vec<Vec<&'a str>>,
    }
    let finance = format!("{LIBRARY_REF}/Finance");
    let hr = format!("{LIBRARY_REF}/HR");
    let find = |reference, query| vec!["files", "find", reference, "--query", query];
    let listings = [
        Listing {
            route: "/drives/D1/root:/Finance:/children",
            first: vec!["files", "ls", &finance],
            others: vec![vec!["files", "ls", &hr], vec!["files", "ls", LIBRARY_REF]],
        },
        Listing {
            route: "/drives/D1/root/search(q='budget')",
            first: find(LIBRARY_REF, "budget"),
            others: vec![
                find(LIBRARY_REF, "salary"),
                [find(LIBRARY_REF, "budget"), vec!["--name", "*.pdf"]].concat(),
                find(&finance, "budget"),
            ],
        },
        Listing {
            route: "/me/followedSites",
            first: vec!["sites", "list"],
            others: vec![vec!["sites", "list", "--query", "Marketing"]],
        },
    ];
    for Listing {
        route,
        first,
        others,
    } in listings
    {
        let backend = Backend::Graph;
        let server = backend.server().await;
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "value": [
                    {"id": "A", "name": "a.pdf", "displayName": "A", "webUrl": "https://contoso.sharepoint.com/a", "file": {}},
                    {"id": "B", "name": "b.pdf", "displayName": "B", "webUrl": "https://contoso.sharepoint.com/b", "file": {}}
                ]
            })))
            .mount(&server)
            .await;
        let root = tempfile::tempdir().unwrap();
        let run = |args: &[&str], page: Option<&str>| {
            let mut command = backend.command(&server.uri(), root.path());
            command
                .args(args)
                .args(["--output", "json", "--limit", "1"]);
            if let Some(token) = page {
                command.args(["--page", token]);
            }
            command.assert()
        };
        let out = run(&first, None).success().get_output().stdout.clone();
        let page: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let token = page["next"].as_str().expect("a mid-page token").to_owned();
        let listed = || async {
            let requests = server.received_requests().await.unwrap();
            requests.iter().filter(|r| r.url.path() == route).count()
        };

        for other in &others {
            let before = listed().await;
            let out = run(other, Some(&token)).code(2).get_output().clone();
            let error: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
            assert!(
                error["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("invalid page token"),
                "{other:?}: {error}"
            );
            assert_eq!(listed().await, before, "{other:?} followed the token");
        }
        // The listing it came from resumes where it stopped.
        let out = run(&first, Some(&token))
            .success()
            .get_output()
            .stdout
            .clone();
        let page: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(page["items"][0]["id"], "B", "{first:?}: {page}");
    }
}

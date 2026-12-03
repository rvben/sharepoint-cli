//! URL references into subsites and the tenant root site, on both backends.
//!
//! A URL's path does not show where a subsite ends and its library starts,
//! so the lookup walks the segments after the site the path starts at: they
//! begin with the address of a library on the site reached so far, or the
//! next one is a subsite.

mod support;

use serde_json::{Value, json};
use support::backend::{BACKENDS, Backend};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const HOST: &str = "https://contoso.sharepoint.com";

/// A site at server-relative `site_path` (`""` for the root site) with one
/// library titled `Documents` at `<site_path>/Shared Documents`.
struct Site {
    id: &'static str,
    path: &'static str,
}

const MARKETING: Site = Site {
    id: "S1",
    path: "/sites/Marketing",
};
const REGIONAL: Site = Site {
    id: "S2",
    path: "/sites/Marketing/Regional",
};
const EMEA: Site = Site {
    id: "S3",
    path: "/sites/Marketing/Regional/Emea",
};
const ROOT: Site = Site { id: "R", path: "" };

fn drive_id(site: &Site) -> String {
    format!("D-{}", site.id)
}

async fn get(server: &MockServer, api: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(api))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

/// The lookup by URL that answers with `answer`'s site: the site itself, or
/// for a probe below a site, the site the service falls back to.
fn site_lookup(backend: Backend, asked: &str, answer: &Site) -> (String, Value) {
    match backend {
        Backend::Graph => (
            if asked.is_empty() {
                "/sites/contoso.sharepoint.com".to_string()
            } else {
                format!("/sites/contoso.sharepoint.com:{asked}")
            },
            json!({"id": answer.id, "displayName": answer.id,
                   "webUrl": format!("{HOST}{}", answer.path)}),
        ),
        Backend::Rest => (
            format!("{asked}/_api/web"),
            json!({"Id": answer.id, "Title": answer.id,
                   "Url": format!("{HOST}{}", answer.path)}),
        ),
    }
}

/// Mounts `site`: its lookup by URL and its one library.
async fn mount_site(backend: Backend, server: &MockServer, site: &Site) {
    let (api, body) = site_lookup(backend, site.path, site);
    get(server, &api, body).await;
    match backend {
        Backend::Graph => {
            get(
                server,
                &format!("/sites/{}/drives", site.id),
                json!({"value": [{
                    "id": drive_id(site), "name": "Documents", "driveType": "documentLibrary",
                    "webUrl": format!("{HOST}{}/Shared%20Documents", site.path)
                }]}),
            )
            .await
        }
        Backend::Rest => {
            get(
                server,
                &format!("{}/_api/web/lists", site.path),
                json!({"value": [{
                    "Id": drive_id(site), "Title": "Documents", "BaseTemplate": 101,
                    "RootFolder": {"ServerRelativeUrl": format!("{}/Shared Documents", site.path)}
                }]}),
            )
            .await
        }
    }
}

/// Mounts one file, `name`, in folder `folder` (library-relative, `""` for
/// the root) of `site`'s library.
async fn mount_folder(
    backend: Backend,
    server: &MockServer,
    site: &Site,
    folder: &str,
    name: &str,
) {
    match backend {
        Backend::Graph => {
            let api = if folder.is_empty() {
                format!("/drives/{}/root/children", drive_id(site))
            } else {
                format!("/drives/{}/root:{folder}:/children", drive_id(site))
            };
            get(
                server,
                &api,
                json!({"value": [{"id": name, "name": name, "size": 1, "file": {}}]}),
            )
            .await;
        }
        Backend::Rest => {
            let folder_url = format!("{}/Shared Documents{folder}", site.path);
            let api = format!(
                "{}/_api/web/GetFolderByServerRelativePath(decodedurl='{}')",
                site.path,
                folder_url.replace(' ', "%20")
            );
            get(
                server,
                &format!("{api}/Files"),
                json!({"value": [{"UniqueId": name, "Name": name, "Length": "1",
                                  "ServerRelativeUrl": format!("{folder_url}/{name}")}]}),
            )
            .await;
            get(server, &format!("{api}/Folders"), json!({"value": []})).await;
        }
    }
}

fn ls(backend: Backend, server: &MockServer, reference: &str) -> assert_cmd::assert::Assert {
    let root = tempfile::tempdir().unwrap();
    backend
        .command(&server.uri(), root.path())
        .args(["--json", "files", "ls", reference, "--fields", "name"])
        .assert()
}

fn names(assert: assert_cmd::assert::Assert) -> Vec<String> {
    let out = assert.success().get_output().clone();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    report["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn subsite_urls_reach_the_subsites_libraries() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        for site in [&MARKETING, &REGIONAL, &EMEA] {
            mount_site(backend, &server, site).await;
        }
        mount_folder(backend, &server, &REGIONAL, "", "root.txt").await;
        mount_folder(backend, &server, &REGIONAL, "/Plans", "q1.txt").await;
        mount_folder(backend, &server, &EMEA, "/Plans", "emea.txt").await;
        mount_folder(backend, &server, &MARKETING, "/Plans", "marketing.txt").await;
        // A library's URL segment is never tried as a subsite.
        for library in [&MARKETING, &REGIONAL, &EMEA] {
            let asked = format!("{}/Shared%20Documents", library.path);
            let (api, _) = site_lookup(backend, &asked, library);
            Mock::given(method("GET"))
                .and(path(api))
                .respond_with(ResponseTemplate::new(404))
                .expect(0)
                .mount(&server)
                .await;
        }

        let regional = format!("{HOST}/sites/Marketing/Regional/Shared%20Documents");
        for (reference, expected) in [
            (format!("{regional}/Plans"), "q1.txt"),
            (format!("{regional}/Forms/AllItems.aspx"), "root.txt"),
            (regional.clone(), "root.txt"),
            (
                format!(
                    "{regional}/Forms/AllItems.aspx?id=%2Fsites%2FMarketing%2FRegional%2FShared%20Documents%2FPlans"
                ),
                "q1.txt",
            ),
            (
                format!(
                    "{regional}/Forms/AllItems.aspx?RootFolder=%2Fsites%2FMarketing%2FRegional%2FShared%20Documents%2FPlans"
                ),
                "q1.txt",
            ),
            (
                format!("{HOST}/sites/Marketing/Regional/Emea/Shared%20Documents/Plans"),
                "emea.txt",
            ),
            // The site's own library is found before any subsite is tried.
            (
                format!("{HOST}/sites/Marketing/Shared%20Documents/Plans"),
                "marketing.txt",
            ),
        ] {
            assert_eq!(
                names(ls(backend, &server, &reference)),
                [expected],
                "{backend:?} {reference}"
            );
        }
    }
}

/// The service can answer a path below a site with that site; such an answer
/// is not a subsite, so the segment stays an unknown library.
#[tokio::test]
async fn a_service_answer_for_the_parent_site_is_not_a_subsite() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        let (api, body) = site_lookup(backend, "/sites/Marketing/Elsewhere", &MARKETING);
        Mock::given(method("GET"))
            .and(path(api))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
        let out = ls(
            backend,
            &server,
            &format!("{HOST}/sites/Marketing/Elsewhere/Plans"),
        )
        .code(4)
        .get_output()
        .clone();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("'Elsewhere' not found"),
            "{backend:?}: {stderr}"
        );
        assert!(
            stderr.contains("no subsite of https://contoso.sharepoint.com/sites/Marketing"),
            "{backend:?}: {stderr}"
        );
        assert!(out.stdout.is_empty(), "{backend:?}");
    }
}

/// A hand-typed URL can name a library by its title. When no subsite has
/// that name either, the title still finds the library.
#[tokio::test]
async fn a_library_title_in_a_url_finds_the_library_when_no_subsite_has_it() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        mount_folder(backend, &server, &MARKETING, "/Plans", "marketing.txt").await;
        // No mock answers the subsite probe: the service reports not found.
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Documents/Plans")
            )),
            ["marketing.txt"],
            "{backend:?}"
        );
    }
}

/// Only a not-found answer means there is no subsite; any other failure of
/// the probe is reported, not read as an absent subsite.
#[tokio::test]
async fn a_failed_subsite_probe_is_reported() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        let (api, _) = site_lookup(backend, "/sites/Marketing/Locked", &MARKETING);
        Mock::given(method("GET"))
            .and(path(api))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        ls(
            backend,
            &server,
            &format!("{HOST}/sites/Marketing/Locked/Shared%20Documents"),
        )
        .code(3);
    }
}

#[tokio::test]
async fn tenant_root_urls_reach_the_root_sites_libraries_and_subsites() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        let archive = Site {
            id: "A",
            path: "/Archive",
        };
        mount_site(backend, &server, &ROOT).await;
        mount_site(backend, &server, &archive).await;
        mount_folder(backend, &server, &ROOT, "/Plans", "root-plan.txt").await;
        mount_folder(backend, &server, &archive, "", "old.txt").await;
        for (reference, expected) in [
            (format!("{HOST}/Shared%20Documents/Plans"), "root-plan.txt"),
            (format!("{HOST}/Archive/Shared%20Documents"), "old.txt"),
        ] {
            assert_eq!(
                names(ls(backend, &server, &reference)),
                [expected],
                "{backend:?} {reference}"
            );
        }
    }
}

/// A view page below a library's root is an item, not the library's view,
/// so a `RootFolder` in its URL does not redirect it.
#[tokio::test]
async fn root_folder_redirects_only_a_library_view_page() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        mount_folder(backend, &server, &MARKETING, "/Plans", "marketing.txt").await;
        // Listing stands in for any command on the item the URL's path names.
        mount_folder(
            backend,
            &server,
            &MARKETING,
            "/Plans/Forms/View.aspx",
            "view-page.txt",
        )
        .await;
        let plans = "%2Fsites%2FMarketing%2FShared%20Documents%2FPlans";
        let library = format!("{HOST}/sites/Marketing/Shared%20Documents");
        for (reference, expected) in [
            (
                format!("{library}/Plans/Forms/View.aspx?RootFolder={plans}"),
                "view-page.txt",
            ),
            (
                format!("{library}/Forms/AllItems.aspx?RootFolder={plans}"),
                "marketing.txt",
            ),
        ] {
            assert_eq!(
                names(ls(backend, &server, &reference)),
                [expected],
                "{backend:?} {reference}"
            );
        }
    }
}

/// Mounts a 403 answer for `site`'s lookup, or with `lookup_readable` for
/// its list of libraries only.
async fn mount_unreadable(
    backend: Backend,
    server: &MockServer,
    site: &Site,
    lookup_readable: bool,
) {
    let (lookup, body) = site_lookup(backend, site.path, site);
    let api = match (lookup_readable, backend) {
        (false, _) => lookup,
        (true, Backend::Graph) => {
            get(server, &lookup, body).await;
            format!("/sites/{}/drives", site.id)
        }
        (true, Backend::Rest) => {
            get(server, &lookup, body).await;
            format!("{}/_api/web/lists", site.path)
        }
    };
    Mock::given(method("GET"))
        .and(path(api))
        .respond_with(ResponseTemplate::new(403))
        .mount(server)
        .await;
}

/// A subsite with permissions of its own can be readable when the site
/// above it is not, so the walk tries the next segment as a subsite before
/// it reports the parent's error.
#[tokio::test]
async fn a_readable_subsite_of_an_unreadable_site_is_reached() {
    for backend in BACKENDS {
        for lookup_readable in [false, true] {
            let server = MockServer::start().await;
            mount_unreadable(backend, &server, &MARKETING, lookup_readable).await;
            mount_site(backend, &server, &REGIONAL).await;
            mount_folder(backend, &server, &REGIONAL, "/Plans", "q1.txt").await;
            assert_eq!(
                names(ls(
                    backend,
                    &server,
                    &format!("{HOST}/sites/Marketing/Regional/Shared%20Documents/Plans")
                )),
                ["q1.txt"],
                "{backend:?} lookup readable: {lookup_readable}"
            );
            // Without such a subsite the parent's error stands.
            let out = ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Shared%20Documents/Plans"),
            )
            .code(3)
            .get_output()
            .clone();
            assert!(
                out.stdout.is_empty(),
                "{backend:?} lookup readable: {lookup_readable}"
            );
        }
    }
}

/// SharePoint matches managed paths such as `/sites/` in any case.
#[tokio::test]
async fn a_managed_path_in_another_case_starts_at_its_site() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        for site in [&MARKETING, &REGIONAL] {
            mount_site(backend, &server, site).await;
        }
        let (api, body) = site_lookup(backend, "/Sites/Marketing", &MARKETING);
        get(&server, &api, body).await;
        mount_folder(backend, &server, &REGIONAL, "/Plans", "q1.txt").await;
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/Sites/Marketing/Regional/Shared%20Documents/Plans")
            )),
            ["q1.txt"],
            "{backend:?}"
        );
    }
}

/// Unreadable subsites between the URL's site and a readable one do not
/// stop the walk; without a readable one the deepest site's error stands.
#[tokio::test]
async fn a_readable_subsite_below_unreadable_ones_is_reached() {
    for backend in BACKENDS {
        for parent_readable in [false, true] {
            let server = MockServer::start().await;
            if parent_readable {
                mount_site(backend, &server, &MARKETING).await;
            } else {
                mount_unreadable(backend, &server, &MARKETING, false).await;
            }
            mount_unreadable(backend, &server, &REGIONAL, false).await;
            mount_site(backend, &server, &EMEA).await;
            mount_folder(backend, &server, &EMEA, "/Plans", "emea.txt").await;
            let case = format!("{backend:?} parent readable: {parent_readable}");
            assert_eq!(
                names(ls(
                    backend,
                    &server,
                    &format!("{HOST}/sites/Marketing/Regional/Emea/Shared%20Documents/Plans")
                )),
                ["emea.txt"],
                "{case}"
            );
            let out = ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Regional/Shared%20Documents/Plans"),
            )
            .code(3)
            .get_output()
            .clone();
            assert!(out.stdout.is_empty(), "{case}");
        }
    }
}

/// A `RootFolder` in the library whose view page the URL shows needs no
/// second lookup: each site is looked up and listed once.
#[tokio::test]
async fn a_root_folder_in_the_viewed_library_reuses_the_lookup() {
    // The folder's segments can match the URL's in another case, as a
    // hand-edited link can have them.
    for folder in [
        "%2Fsites%2FMarketing%2FRegional%2FShared%20Documents%2FPlans",
        "%2Fsites%2Fmarketing%2FREGIONAL%2Fshared%20documents%2FPlans",
    ] {
        for backend in BACKENDS {
            let server = MockServer::start().await;
            for site in [&MARKETING, &REGIONAL] {
                mount_site(backend, &server, site).await;
            }
            mount_folder(backend, &server, &REGIONAL, "/Plans", "q1.txt").await;
            assert_eq!(
                names(ls(
                    backend,
                    &server,
                    &format!(
                        "{HOST}/sites/Marketing/Regional/Shared%20Documents/Forms/AllItems.aspx?RootFolder={folder}"
                    )
                )),
                ["q1.txt"],
                "{backend:?} {folder}"
            );
            let requests = server.received_requests().await.unwrap();
            for site in [&MARKETING, &REGIONAL] {
                let (lookup, _) = site_lookup(backend, site.path, site);
                let lists = match backend {
                    Backend::Graph => format!("/sites/{}/drives", site.id),
                    Backend::Rest => format!("{}/_api/web/lists", site.path),
                };
                for api in [lookup, lists] {
                    assert_eq!(
                        requests.iter().filter(|r| r.url.path() == api).count(),
                        1,
                        "{backend:?} {folder} {api}"
                    );
                }
            }
        }
    }
}

/// While the viewed library cannot be reached, nothing shows that the path
/// is a view page rather than an ordinary item, so its lookup error is
/// reported and `RootFolder` is not followed.
#[tokio::test]
async fn a_root_folder_is_not_followed_when_the_viewed_library_is_unreachable() {
    let plans = "%2Fsites%2FMarketing%2FShared%20Documents%2FPlans";
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        mount_unreadable(backend, &server, &REGIONAL, false).await;
        mount_folder(backend, &server, &MARKETING, "/Plans", "marketing.txt").await;
        for (view, code) in [
            ("Moved/Forms/AllItems.aspx", 4),
            ("Regional/Shared%20Documents/Forms/AllItems.aspx", 3),
        ] {
            let out = ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/{view}?RootFolder={plans}"),
            )
            .code(code)
            .get_output()
            .clone();
            assert!(out.stdout.is_empty(), "{backend:?} {view}");
        }
        // The control: the folder itself is readable.
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Shared%20Documents/Plans")
            )),
            ["marketing.txt"],
            "{backend:?}"
        );
    }
}

/// A probe below an unreadable site that fails for another reason reports
/// that failure, not the parent's.
#[tokio::test]
async fn a_throttled_probe_below_an_unreadable_site_is_reported() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_unreadable(backend, &server, &MARKETING, false).await;
        let (api, _) = site_lookup(backend, REGIONAL.path, &REGIONAL);
        Mock::given(method("GET"))
            .and(path(api))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
            .mount(&server)
            .await;
        ls(
            backend,
            &server,
            &format!("{HOST}/sites/Marketing/Regional/Shared%20Documents"),
        )
        .code(6);
    }
}

/// A path the service rejects as no site address (400) is no subsite, so
/// a library title still finds the library.
#[tokio::test]
async fn a_library_title_is_used_when_the_probe_is_rejected_as_no_site() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        mount_folder(backend, &server, &MARKETING, "/Plans", "marketing.txt").await;
        let (api, _) = site_lookup(backend, "/sites/Marketing/Documents", &MARKETING);
        Mock::given(method("GET"))
            .and(path(api))
            .respond_with(ResponseTemplate::new(400))
            .mount(&server)
            .await;
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Documents/Plans")
            )),
            ["marketing.txt"],
            "{backend:?}"
        );
    }
}

/// The service answers with `https` URLs, so an `http` reference reaches a
/// readable subsite below an unreadable site all the same.
#[tokio::test]
async fn an_http_reference_reaches_a_subsite_below_an_unreadable_site() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_unreadable(backend, &server, &MARKETING, false).await;
        mount_site(backend, &server, &REGIONAL).await;
        mount_folder(backend, &server, &REGIONAL, "/Plans", "q1.txt").await;
        assert_eq!(
            names(ls(
                backend,
                &server,
                "http://contoso.sharepoint.com/sites/Marketing/Regional/Shared%20Documents/Plans"
            )),
            ["q1.txt"],
            "{backend:?}"
        );
    }
}

/// A view link whose lookup is throttled reports the throttling: it does
/// not open the folder its `RootFolder` names, which the path may not be a
/// view of.
#[tokio::test]
async fn a_throttled_view_lookup_is_reported_not_redirected() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &ROOT).await;
        mount_folder(backend, &server, &ROOT, "/Plans", "root.txt").await;
        let (api, _) = site_lookup(backend, MARKETING.path, &MARKETING);
        Mock::given(method("GET"))
            .and(path(api))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
            .mount(&server)
            .await;
        let view = "Plans/Forms/View.aspx?RootFolder=%2FShared%20Documents%2FPlans";
        ls(backend, &server, &format!("{HOST}/sites/Marketing/{view}")).code(6);
        // The control: the same folder through the root site is readable.
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/Shared%20Documents/Plans")
            )),
            ["root.txt"],
            "{backend:?}"
        );
    }
}

/// A segment that is both a library's title and a subsite the service
/// denies leads into the subsite, as the URL's path says: to a readable
/// subsite below it, or to the denied subsite's error, never to the
/// library, which could be a different location.
#[tokio::test]
async fn a_denied_subsite_wins_over_a_library_title() {
    const DOCUMENTS: Site = Site {
        id: "S4",
        path: "/sites/Marketing/Documents",
    };
    const BELOW: Site = Site {
        id: "S5",
        path: "/sites/Marketing/Documents/Regional",
    };
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        mount_unreadable(backend, &server, &DOCUMENTS, false).await;
        mount_site(backend, &server, &BELOW).await;
        mount_folder(backend, &server, &BELOW, "", "below.txt").await;
        mount_folder(backend, &server, &MARKETING, "/Archive", "archived.txt").await;
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Documents/Regional/Shared%20Documents")
            )),
            ["below.txt"],
            "{backend:?}"
        );
        let out = ls(
            backend,
            &server,
            &format!("{HOST}/sites/Marketing/Documents/Archive"),
        )
        .code(3)
        .get_output()
        .clone();
        assert!(out.stdout.is_empty(), "{backend:?}");
        // The control: the library by its URL segment is readable.
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Shared%20Documents/Archive")
            )),
            ["archived.txt"],
            "{backend:?}"
        );
    }
}

/// A 401 rejects the session itself, not one site, so the walk reports it
/// without probing the URL's deeper segments as subsites.
#[tokio::test]
async fn a_rejected_session_is_reported_without_subsite_probes() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        let (api, _) = site_lookup(backend, MARKETING.path, &MARKETING);
        Mock::given(method("GET"))
            .and(path(api))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .with_priority(10)
            .expect(0)
            .mount(&server)
            .await;
        ls(
            backend,
            &server,
            &format!("{HOST}/sites/Marketing/Documents/2025/Q4"),
        )
        .code(3);
        server.verify().await;
    }
}

/// A sign-in that fails is tried once: the walk does not repeat it for
/// each deeper segment of the URL.
#[tokio::test]
async fn a_failed_sign_in_is_tried_once() {
    let login = MockServer::start().await;
    let graph = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/contoso/oauth2/v2.0/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "invalid_grant",
            "error_description": "Refresh token has expired"
        })))
        .expect(1)
        .mount(&login)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404))
        .expect(0)
        .mount(&graph)
        .await;
    let root = tempfile::tempdir().unwrap();
    support::isolated_command(root.path())
        .env("SHAREPOINT_BACKEND", "graph")
        .env("SHAREPOINT_TENANT_ID", "contoso")
        .env("SHAREPOINT_CLIENT_ID", "client-1")
        .env("SHAREPOINT_REFRESH_TOKEN", "REVOKED-RT")
        .env("MICROSOFT_LOGIN_ENDPOINT", login.uri())
        .env("MICROSOFT_GRAPH_ENDPOINT", graph.uri())
        .args([
            "--json",
            "files",
            "ls",
            &format!("{HOST}/sites/Marketing/Documents/2025/Q4"),
        ])
        .assert()
        .code(3);
    login.verify().await;
    graph.verify().await;
}

/// A library's address can take more than one segment below its site. The
/// whole address has to match: a library at `Archive/Regional` is not the
/// subsite `Regional`, and its address leads to it, also through a view of
/// a library rooted above it.
#[tokio::test]
async fn a_library_matches_by_its_whole_address() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &REGIONAL).await;
        mount_folder(backend, &server, &REGIONAL, "", "regional.txt").await;
        let (api, body) = site_lookup(backend, MARKETING.path, &MARKETING);
        get(&server, &api, body).await;
        match backend {
            Backend::Graph => {
                get(
                    &server,
                    "/sites/S1/drives",
                    json!({"value": [
                        {"id": "D-S1", "name": "Documents", "driveType": "documentLibrary",
                         "webUrl": format!("{HOST}/sites/Marketing/Shared%20Documents")},
                        {"id": "D-deep", "name": "Regional archive", "driveType": "documentLibrary",
                         "webUrl": format!("{HOST}/sites/Marketing/Archive/Regional")},
                        {"id": "D-arch", "name": "Archive", "driveType": "documentLibrary",
                         "webUrl": format!("{HOST}/sites/Marketing/Archive")}
                    ]}),
                )
                .await;
                get(
                    &server,
                    "/drives/D-arch/root:/Regional/Plans:/children",
                    json!({"value": [{"id": "w", "name": "wrong.txt", "size": 1, "file": {}}]}),
                )
                .await;
                get(
                    &server,
                    "/drives/D-deep/root:/Plans:/children",
                    json!({"value": [{"id": "a", "name": "archived.txt", "size": 1, "file": {}}]}),
                )
                .await;
            }
            Backend::Rest => {
                get(
                    &server,
                    "/sites/Marketing/_api/web/lists",
                    json!({"value": [
                        {"Id": "D-S1", "Title": "Documents", "BaseTemplate": 101,
                         "RootFolder": {"ServerRelativeUrl": "/sites/Marketing/Shared Documents"}},
                        {"Id": "D-deep", "Title": "Regional archive", "BaseTemplate": 101,
                         "RootFolder": {"ServerRelativeUrl": "/sites/Marketing/Archive/Regional"}},
                        {"Id": "D-arch", "Title": "Archive", "BaseTemplate": 101,
                         "RootFolder": {"ServerRelativeUrl": "/sites/Marketing/Archive"}}
                    ]}),
                )
                .await;
                let api = "/sites/Marketing/_api/web/GetFolderByServerRelativePath(decodedurl='/sites/Marketing/Archive/Regional/Plans')";
                get(
                    &server,
                    &format!("{api}/Files"),
                    json!({"value": [{"UniqueId": "a", "Name": "archived.txt", "Length": "1",
                        "ServerRelativeUrl": "/sites/Marketing/Archive/Regional/Plans/archived.txt"}]}),
                )
                .await;
                get(&server, &format!("{api}/Folders"), json!({"value": []})).await;
            }
        }
        for (reference, expected) in [
            (
                format!("{HOST}/sites/Marketing/Regional/Shared%20Documents"),
                "regional.txt",
            ),
            (
                format!("{HOST}/sites/Marketing/archive/regional/Plans"),
                "archived.txt",
            ),
            // A view of the library rooted above names the same folder.
            (
                format!(
                    "{HOST}/sites/Marketing/Archive/Forms/AllItems.aspx?RootFolder=%2Fsites%2FMarketing%2FArchive%2FRegional%2FPlans"
                ),
                "archived.txt",
            ),
        ] {
            assert_eq!(
                names(ls(backend, &server, &reference)),
                [expected],
                "{backend:?} {reference}"
            );
        }
    }
}

/// A library title in a URL is a guess, so a deeper subsite on the URL's
/// path wins over it, even when the subsite named like the library is not
/// shown (404): the title would read another location.
#[tokio::test]
async fn a_deeper_subsite_wins_over_a_library_title() {
    const BELOW: Site = Site {
        id: "S5",
        path: "/sites/Marketing/Documents/Regional",
    };
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        mount_site(backend, &server, &BELOW).await;
        mount_folder(backend, &server, &BELOW, "", "below.txt").await;
        mount_folder(backend, &server, &MARKETING, "/Plans", "marketing.txt").await;
        mount_folder(
            backend,
            &server,
            &MARKETING,
            "/Regional/Shared Documents",
            "wrong.txt",
        )
        .await;
        // No mock answers `/sites/Marketing/Documents`: not found.
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Documents/Regional/Shared%20Documents")
            )),
            ["below.txt"],
            "{backend:?}"
        );
        // The control: with no subsite on the path, the title is used.
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Documents/Plans")
            )),
            ["marketing.txt"],
            "{backend:?}"
        );
    }
}

/// A subsite the service does not show (404) can have a readable subsite
/// below it, whether or not the site above can be read.
#[tokio::test]
async fn a_readable_subsite_below_a_hidden_one_is_reached() {
    for parent_readable in [true, false] {
        for backend in BACKENDS {
            let server = MockServer::start().await;
            if parent_readable {
                mount_site(backend, &server, &MARKETING).await;
            } else {
                mount_unreadable(backend, &server, &MARKETING, false).await;
            }
            // No mock answers `/sites/Marketing/Regional`: not found.
            mount_site(backend, &server, &EMEA).await;
            mount_folder(backend, &server, &EMEA, "/Plans", "emea.txt").await;
            assert_eq!(
                names(ls(
                    backend,
                    &server,
                    &format!("{HOST}/sites/Marketing/Regional/Emea/Shared%20Documents/Plans")
                )),
                ["emea.txt"],
                "{backend:?} parent readable: {parent_readable}"
            );
        }
    }
}

/// The service can answer a site URL with a site above it. That is no site
/// at the URL: its libraries are not looked for there, and the walk goes on
/// to a subsite below the URL.
#[tokio::test]
async fn a_site_lookup_answered_by_an_ancestor_is_no_site() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        let (api, body) = site_lookup(backend, MARKETING.path, &ROOT);
        get(&server, &api, body).await;
        mount_site(backend, &server, &ROOT).await;
        mount_folder(backend, &server, &ROOT, "/Plans", "root.txt").await;
        mount_site(backend, &server, &REGIONAL).await;
        mount_folder(backend, &server, &REGIONAL, "/Plans", "q1.txt").await;
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Regional/Shared%20Documents/Plans")
            )),
            ["q1.txt"],
            "{backend:?}"
        );
        let out = ls(
            backend,
            &server,
            &format!("{HOST}/sites/Marketing/Shared%20Documents/Plans"),
        )
        .code(4)
        .get_output()
        .clone();
        assert!(out.stdout.is_empty(), "{backend:?}");
        // The control: the root site's own library is readable.
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/Shared%20Documents/Plans")
            )),
            ["root.txt"],
            "{backend:?}"
        );
    }
}

/// When the viewed library was found by its title, a `RootFolder` that
/// starts with the same segments can still be in another location, so the
/// folder is looked up on its own, as a direct link to it would be.
#[tokio::test]
async fn a_root_folder_outside_the_viewed_librarys_root_is_looked_up() {
    const PLANS: Site = Site {
        id: "S6",
        path: "/sites/Marketing/Documents/Plans",
    };
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        mount_site(backend, &server, &PLANS).await;
        mount_folder(backend, &server, &PLANS, "", "plans.txt").await;
        mount_folder(backend, &server, &MARKETING, "", "marketing.txt").await;
        let folder = "%2Fsites%2FMarketing%2FDocuments%2FPlans%2FShared%20Documents";
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!(
                    "{HOST}/sites/Marketing/Documents/Forms/AllItems.aspx?RootFolder={folder}"
                )
            )),
            ["plans.txt"],
            "{backend:?}"
        );
        // The control: without `RootFolder` the view shows its library.
        assert_eq!(
            names(ls(
                backend,
                &server,
                &format!("{HOST}/sites/Marketing/Documents/Forms/AllItems.aspx")
            )),
            ["marketing.txt"],
            "{backend:?}"
        );
    }
}

/// A URL's `id` names the item itself: a view page it names is that file,
/// not the library root it stands for on a URL's own path.
#[tokio::test]
async fn an_id_naming_a_view_page_is_that_file() {
    for backend in BACKENDS {
        let server = MockServer::start().await;
        mount_site(backend, &server, &MARKETING).await;
        let (api, body) = match backend {
            Backend::Graph => (
                "/drives/D-S1/root:/Forms/AllItems.aspx".to_string(),
                json!({"id": "V", "name": "AllItems.aspx", "size": 1, "file": {},
                       "parentReference": {"driveId": "D-S1", "path": "/drives/D-S1/root:/Forms"}}),
            ),
            Backend::Rest => (
                "/sites/Marketing/_api/web/GetFileByServerRelativePath(decodedurl='/sites/Marketing/Shared%20Documents/Forms/AllItems.aspx')".to_string(),
                json!({"UniqueId": "V", "Name": "AllItems.aspx", "Length": "1",
                       "ServerRelativeUrl": "/sites/Marketing/Shared Documents/Forms/AllItems.aspx"}),
            ),
        };
        get(&server, &api, body).await;
        let root = tempfile::tempdir().unwrap();
        let out = backend
            .command(&server.uri(), root.path())
            .args([
                "--json",
                "files",
                "stat",
                &format!(
                    "{HOST}/sites/Marketing/_layouts/15/Doc.aspx?id=%2Fsites%2FMarketing%2FShared%20Documents%2FForms%2FAllItems.aspx"
                ),
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let item: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(item["id"], "V", "{backend:?}: {item}");
    }
}

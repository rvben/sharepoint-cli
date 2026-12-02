use sharepoint_cli::auth::AuthContext;
use sharepoint_cli::config::ResolvedConfig;
use sharepoint_cli::graph::{GraphClient, download};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn download_streams_body_to_writer() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/folder/file.txt:/content"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"hello world".to_vec()))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let cfg = ResolvedConfig {
        profile_name: "default".into(),
        tenant_id: Some("t".into()),
        client_id: Some("c".into()),
        default_site: None,
        read_only: false,
        site_aliases: Default::default(),
        graph_endpoint: server.uri(),
        login_endpoint: "https://login.example".into(),
        debug_http: false,
        access_token_override: Some("FAKE".into()),
        refresh_token_seed: None,
        backend: sharepoint_cli::config::BackendKind::Graph,
        rest: sharepoint_cli::config::RestConfig::default(),
    };
    let auth = AuthContext::new(cfg, dir.path().join("tokens.json"));
    let graph = GraphClient::new(auth);

    let mut buf = Vec::new();
    let n = download::download_to_writer(&graph, "D1", "/folder/file.txt", &mut buf)
        .await
        .unwrap();
    assert_eq!(n, 11);
    assert_eq!(buf, b"hello world");
}

fn graph_for(endpoint: String, dir: &std::path::Path) -> GraphClient {
    let cfg = ResolvedConfig {
        profile_name: "default".into(),
        tenant_id: Some("t".into()),
        client_id: Some("c".into()),
        default_site: None,
        read_only: false,
        site_aliases: Default::default(),
        graph_endpoint: endpoint,
        login_endpoint: "https://login.example".into(),
        debug_http: false,
        access_token_override: Some("FAKE".into()),
        refresh_token_seed: None,
        backend: sharepoint_cli::config::BackendKind::Graph,
        rest: sharepoint_cli::config::RestConfig::default(),
    };
    GraphClient::new(AuthContext::new(cfg, dir.join("tokens.json")))
}

/// A port with nothing listening on it.
fn closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Graph redirects downloads to a pre-authenticated storage URL; anyone with
/// that URL can read the file, so a failed connection to it must not print it.
#[tokio::test]
async fn a_failed_storage_connection_does_not_print_the_pre_authenticated_url() {
    let server = MockServer::start().await;
    let storage = format!(
        "http://127.0.0.1:{}/file.txt?tempauth=SECRET-TOKEN",
        closed_port()
    );
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/file.txt:/content"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", storage.as_str()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let graph = graph_for(server.uri(), dir.path());

    let err = download::download_to_writer(&graph, "D1", "/file.txt", &mut Vec::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(!err.contains("SECRET-TOKEN"), "{err}");
    assert!(!err.contains("tempauth"), "{err}");
}

/// A body that ends early fails mid-stream, after the redirect was followed.
#[tokio::test]
async fn a_broken_storage_stream_does_not_print_the_pre_authenticated_url() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let storage = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let storage_url = format!(
        "http://{}/file.txt?tempauth=SECRET-TOKEN",
        storage.local_addr().unwrap()
    );
    tokio::spawn(async move {
        let (mut socket, _) = storage.accept().await.unwrap();
        let mut request = [0u8; 4096];
        let _ = socket.read(&mut request).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhello")
            .await
            .unwrap();
        // Dropping the socket cuts the body 95 bytes short.
    });
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/file.txt:/content"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", storage_url.as_str()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let graph = graph_for(server.uri(), dir.path());

    let err = download::download_to_writer(&graph, "D1", "/file.txt", &mut Vec::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("download stream"), "{err}");
    assert!(!err.contains("SECRET-TOKEN"), "{err}");
    assert!(!err.contains("tempauth"), "{err}");
}

/// A storage host that keeps redirecting ends in reqwest's redirect error,
/// which names the last URL it was sent to.
#[tokio::test]
async fn a_storage_redirect_loop_does_not_print_the_pre_authenticated_url() {
    let server = MockServer::start().await;
    let storage = format!("{}/storage/file.txt?tempauth=SECRET-TOKEN", server.uri());
    Mock::given(method("GET"))
        .and(path("/drives/D1/root:/file.txt:/content"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", storage.as_str()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/storage/file.txt"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", storage.as_str()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let graph = graph_for(server.uri(), dir.path());

    let err = download::download_to_writer(&graph, "D1", "/file.txt", &mut Vec::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(!err.contains("SECRET-TOKEN"), "{err}");
    assert!(!err.contains("tempauth"), "{err}");
}

//! Verifies that concurrent access_token() calls with an expired cache
//! result in exactly one network refresh, not N races.

use std::sync::Arc;

use chrono::{Duration, Utc};
use sharepoint_cli::auth::AuthContext;
use sharepoint_cli::auth::token_cache::{Account, CacheEntry, cache_key, upsert};
use sharepoint_cli::config::ResolvedConfig;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn concurrent_access_token_calls_trigger_exactly_one_refresh() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/contoso/oauth2/v2.0/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "AT-FRESH",
            "refresh_token": "RT-NEW",
            "expires_in": 3600,
            "scope": "User.Read"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("tokens.json");

    // Seed an already-expired token so all callers will attempt to refresh.
    let key = cache_key("contoso", "client-1", "OID-1");
    upsert(
        &cache_path,
        &key,
        CacheEntry {
            account: Account {
                username: "alice@contoso.com".into(),
                name: None,
                tenant_id: "contoso".into(),
                oid: "OID-1".into(),
            },
            access_token: "AT-OLD".into(),
            // Expired well before the refresh margin.
            access_token_expires_at: Utc::now() - Duration::seconds(120),
            refresh_token: Some("RT-OLD".to_string()),
            scopes: vec![],
        },
    )
    .unwrap();

    let cfg = ResolvedConfig {
        profile_name: "default".into(),
        tenant_id: Some("contoso".into()),
        client_id: Some("client-1".into()),
        default_site: None,
        read_only: false,
        site_aliases: Default::default(),
        graph_endpoint: "https://graph.example".into(),
        login_endpoint: server.uri(),
        debug_http: false,
        access_token_override: None,
        refresh_token_seed: None,
        backend: sharepoint_cli::config::BackendKind::Graph,
        rest: sharepoint_cli::config::RestConfig::default(),
    };
    let ctx = Arc::new(AuthContext::new(cfg, cache_path));

    // Spawn 10 concurrent tasks all calling access_token() on the same context.
    let tasks: Vec<_> = (0..10)
        .map(|_| {
            let ctx = ctx.clone();
            tokio::spawn(async move { ctx.access_token().await.unwrap() })
        })
        .collect();

    let results: Vec<String> = futures_util::future::join_all(tasks)
        .await
        .into_iter()
        .map(|r| r.expect("task panicked"))
        .collect();

    // All callers must get the fresh token.
    for tok in &results {
        assert_eq!(
            tok, "AT-FRESH",
            "all callers should receive the refreshed token"
        );
    }

    // The mock server must have received exactly one POST (single-flight refresh).
    let received = server.received_requests().await.unwrap();
    assert_eq!(
        received.len(),
        1,
        "expected exactly 1 refresh request; got {}: concurrent callers should coalesce",
        received.len()
    );
}

/// A caller cancelled while it is the designated refresher (a TUI abandoning
/// a listing, say) must not leave later callers waiting forever: the refresh
/// it started still completes, is persisted, and serves the next caller.
#[tokio::test]
async fn a_cancelled_refresher_does_not_stall_later_callers() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/contoso/oauth2/v2.0/token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(std::time::Duration::from_millis(400))
                .set_body_json(serde_json::json!({
                    "access_token": "AT-FRESH",
                    "refresh_token": "RT-NEW",
                    "expires_in": 3600,
                    "scope": "User.Read"
                })),
        )
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("tokens.json");
    let key = cache_key("contoso", "client-1", "OID-1");
    upsert(
        &cache_path,
        &key,
        CacheEntry {
            account: Account {
                username: "alice@contoso.com".into(),
                name: None,
                tenant_id: "contoso".into(),
                oid: "OID-1".into(),
            },
            access_token: "AT-OLD".into(),
            access_token_expires_at: Utc::now() - Duration::seconds(120),
            refresh_token: Some("RT-OLD".to_string()),
            scopes: vec![],
        },
    )
    .unwrap();
    let cfg = ResolvedConfig {
        profile_name: "default".into(),
        tenant_id: Some("contoso".into()),
        client_id: Some("client-1".into()),
        default_site: None,
        read_only: false,
        site_aliases: Default::default(),
        graph_endpoint: "https://graph.example".into(),
        login_endpoint: server.uri(),
        debug_http: false,
        access_token_override: None,
        refresh_token_seed: None,
        backend: sharepoint_cli::config::BackendKind::Graph,
        rest: sharepoint_cli::config::RestConfig::default(),
    };
    let ctx = AuthContext::new(cfg, cache_path.clone());

    let first = tokio::spawn({
        let ctx = ctx.clone();
        async move { ctx.access_token().await }
    });
    // Abort once the refresh request is in flight.
    for _ in 0..200 {
        if !server.received_requests().await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());

    let token = tokio::time::timeout(std::time::Duration::from_secs(5), ctx.access_token())
        .await
        .expect("a later caller must not wait forever")
        .unwrap();
    assert_eq!(token, "AT-FRESH");
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        1,
        "the cancelled refresh should still serve later callers"
    );
    let cached = sharepoint_cli::auth::token_cache::load(&cache_path).unwrap();
    assert_eq!(
        cached.entries[&key].refresh_token.as_deref(),
        Some("RT-NEW")
    );
}

/// A refresh that fails on a malformed response must still release the
/// single-flight slot: the next caller tries again instead of waiting forever.
#[tokio::test]
async fn a_failed_refresh_releases_the_slot() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/contoso/oauth2/v2.0/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "AT-FRESH",
            "refresh_token": "RT-NEW",
            // Representable as seconds, but past the last instant a timestamp
            // can hold.
            "expires_in": 9_000_000_000_000_u64,
            "scope": "User.Read"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("tokens.json");
    upsert(
        &cache_path,
        &cache_key("contoso", "client-1", "OID-1"),
        CacheEntry {
            account: Account {
                username: "alice@contoso.com".into(),
                name: None,
                tenant_id: "contoso".into(),
                oid: "OID-1".into(),
            },
            access_token: "AT-OLD".into(),
            access_token_expires_at: Utc::now() - Duration::seconds(120),
            refresh_token: Some("RT-OLD".to_string()),
            scopes: vec![],
        },
    )
    .unwrap();
    let cfg = ResolvedConfig {
        profile_name: "default".into(),
        tenant_id: Some("contoso".into()),
        client_id: Some("client-1".into()),
        default_site: None,
        read_only: false,
        site_aliases: Default::default(),
        graph_endpoint: "https://graph.example".into(),
        login_endpoint: server.uri(),
        debug_http: false,
        access_token_override: None,
        refresh_token_seed: None,
        backend: sharepoint_cli::config::BackendKind::Graph,
        rest: sharepoint_cli::config::RestConfig::default(),
    };
    let ctx = AuthContext::new(cfg, cache_path);

    for attempt in 1..=2 {
        let err = tokio::time::timeout(std::time::Duration::from_secs(5), ctx.access_token())
            .await
            .unwrap_or_else(|_| panic!("attempt {attempt} waited on a slot nobody released"))
            .expect_err("a malformed lifetime fails the refresh");
        assert!(
            matches!(err, sharepoint_cli::error::CliError::Auth(_)),
            "attempt {attempt}: {err:?}"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), attempt);
    }
}

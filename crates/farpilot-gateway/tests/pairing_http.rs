use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, SystemTime};

use axum::body::{Body, to_bytes};
use axum::extract::connect_info::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode, header};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use farpilot_core::pairing::PairingToken;
use farpilot_gateway::config::GatewayConfig;
use farpilot_gateway::pairing_http::{GatewayHttpState, build_router};
use farpilot_gateway::store::GatewayStore;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn test_app() -> (axum::Router, GatewayStore, std::path::PathBuf) {
    let store = GatewayStore::connect("sqlite::memory:").await.unwrap();
    let authorized_keys_path =
        std::env::temp_dir().join(format!("farpilot-authorized-keys-{}", uuid::Uuid::new_v4()));
    let state = GatewayHttpState::new(
        store.clone(),
        GatewayConfig {
            public_ssh_host: "gateway.example.com".into(),
            public_ssh_port: 22,
            ssh_host_fingerprint: "SHA256:gateway-test".into(),
            authorized_keys_path: authorized_keys_path.clone(),
            pairing_failure_limit: 5,
            pairing_failure_window: Duration::from_secs(60),
        },
    );
    (build_router(state), store, authorized_keys_path)
}

fn request(method: &str, uri: &str, body: Body) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .extension(ConnectInfo(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            50_000,
        )))
        .body(body)
        .unwrap()
}

fn proxied_request(method: &str, uri: &str, client_ip: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .header("x-real-ip", client_ip)
        .extension(ConnectInfo(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            50_000,
        )))
        .body(Body::empty())
        .unwrap()
}

async fn response_json(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn response_text(response: axum::response::Response) -> String {
    let bytes = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn assert_browser_security_headers(headers: &HeaderMap) -> String {
    assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers["referrer-policy"], "no-referrer");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(headers["x-frame-options"], "DENY");
    let csp = headers["content-security-policy"].to_str().unwrap();
    for directive in [
        "default-src 'none'",
        "connect-src 'self'",
        "form-action 'self'",
        "frame-ancestors 'none'",
        "base-uri 'none'",
    ] {
        assert!(csp.contains(directive), "missing CSP directive {directive}");
    }
    let nonce = csp
        .split("style-src 'nonce-")
        .nth(1)
        .and_then(|value| value.split('\'').next())
        .expect("style nonce")
        .to_owned();
    assert!(csp.contains(&format!("script-src 'nonce-{nonce}'")));
    nonce
}

fn normalize_nonce(body: &str, nonce: &str) -> String {
    body.replace(nonce, "NORMALIZED_NONCE")
}

fn host_public_key_b64() -> String {
    STANDARD.encode([9_u8; 32])
}

fn ssh_ed25519_key(comment: &str) -> String {
    fixture_key(7, comment)
}

fn fixture_key(seed: u8, comment: &str) -> String {
    let mut blob = Vec::new();
    blob.extend_from_slice(&(11_u32.to_be_bytes()));
    blob.extend_from_slice(b"ssh-ed25519");
    blob.extend_from_slice(&(32_u32.to_be_bytes()));
    blob.extend_from_slice(&[seed; 32]);
    format!("ssh-ed25519 {} {comment}", STANDARD.encode(blob))
}

#[tokio::test]
async fn host_enrollment_token_is_single_use() {
    let (app, store, _authorized_keys) = test_app().await;
    let now = SystemTime::now();
    let token = PairingToken::generate("operator", now, Duration::from_secs(300));
    store
        .insert_host_enrollment_token(token.record())
        .await
        .unwrap();
    let payload = json!({
        "enrollment_token": token.secret(),
        "display_name": "Lab DevBox",
        "public_key_b64": host_public_key_b64()
    });

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/hosts/enroll",
            Body::from(payload.to_string()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = response_json(response).await;
    assert!(response["host_id"].as_str().unwrap().starts_with("host_"));

    let replay = app
        .oneshot(request(
            "POST",
            "/v1/hosts/enroll",
            Body::from(payload.to_string()),
        ))
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn independent_native_devices_survive_revocation_and_replacement() {
    let (app, store, path) = test_app().await;
    let host = store.enroll_host("Lab", b"lab").await.unwrap();
    let claim = async |seed| {
        let token = PairingToken::generate(&host.id, SystemTime::now(), Duration::from_secs(60));
        store
            .insert_native_pairing_token(token.record())
            .await
            .unwrap();
        let body = json!({
            "device_name": "Lab client",
            "native": true,
            "ssh_public_key": fixture_key(seed, "lab")
        });
        app.clone()
            .oneshot(request(
                "POST",
                &format!("/v1/pair/{}/claim", token.secret()),
                Body::from(body.to_string()),
            ))
            .await
            .unwrap()
    };
    let first = response_json(claim(7).await).await;
    let second = response_json(claim(8).await).await;
    let removed = first["device_id"].as_str().unwrap();
    let kept = second["device_id"].as_str().unwrap();
    assert_ne!(removed, kept);
    let before = std::fs::read_to_string(&path).unwrap();
    let preserved_line = before.lines().find(|line| line.contains(kept)).unwrap();
    store.revoke_device(removed).await.unwrap();
    assert_eq!(claim(7).await.status(), StatusCode::FORBIDDEN);
    assert!(!store.device_can_access(removed, &host.id).await.unwrap());
    assert!(store.device_can_access(kept, &host.id).await.unwrap());
    let replacement = response_json(claim(9).await).await;
    let new_id = replacement["device_id"].as_str().unwrap();
    assert_ne!(new_id, removed);
    assert!(store.device_can_access(new_id, &host.id).await.unwrap());
    let after = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after.lines().count(), 2);
    assert!(after.lines().any(|line| line == preserved_line));
    assert!(!after.contains(removed) && after.contains(new_id));
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn native_invitation_pins_one_host_and_never_converts_a_terminal_key() {
    let (app, store, path) = test_app().await;
    let a = store.enroll_host("A", b"a").await.unwrap();
    let b = store.enroll_host("B", b"b").await.unwrap();
    let issue =
        |host: &str| PairingToken::generate(host, SystemTime::now(), Duration::from_secs(60));
    let token = issue(&a.id);
    store
        .insert_native_pairing_token(token.record())
        .await
        .unwrap();
    let claim = |token: &PairingToken, native| {
        app.clone().oneshot(request(
        "POST", &format!("/v1/pair/{}/claim", token.secret()),
        Body::from(json!({"device_name":"lab", "native":native, "ssh_public_key":ssh_ed25519_key("test")}).to_string()),
    ))
    };
    assert_eq!(
        claim(&token, false).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let response = claim(&token, true).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = response_json(response).await;
    let id = body["device_id"].as_str().unwrap();
    let keys = std::fs::read_to_string(&path).unwrap();
    assert!(keys.starts_with(&format!("restrict,command=\"/usr/local/bin/farpilot gateway native-ssh --device-id {id} --host-id {}\" ", a.id)));
    assert_eq!(
        claim(&token, true).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    let other = issue(&b.id);
    store
        .insert_native_pairing_token(other.record())
        .await
        .unwrap();
    assert_eq!(
        claim(&other, true).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let normal = issue(&a.id);
    store.insert_pairing_token(normal.record()).await.unwrap();
    assert_eq!(
        claim(&normal, false).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert!(!store.device_can_access(id, &b.id).await.unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), keys);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn valid_pairing_page_and_claim_normalize_the_ssh_key() {
    let (app, store, authorized_keys) = test_app().await;
    let host = store
        .enroll_host("Lab DevBox", b"host-public-key")
        .await
        .unwrap();
    let now = SystemTime::now();
    let token = PairingToken::generate(&host.id, now, Duration::from_secs(300));
    store.insert_pairing_token(token.record()).await.unwrap();

    let page = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/pair/{}", token.secret()),
            Body::empty(),
        ))
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    let nonce = assert_browser_security_headers(page.headers());
    let page_body = response_text(page).await;
    assert_eq!(page_body.matches(&format!("nonce=\"{nonce}\"")).count(), 2);
    assert!(page_body.contains("FARPILOT // SECURE RELAY"));
    assert!(page_body.contains("Lab DevBox"));
    assert!(page_body.contains("gateway.example.com"));
    assert!(page_body.contains("id=\"port-value\">22</span>"));
    assert!(page_body.contains("SHA256:gateway-test"));
    assert!(page_body.contains("data-expires-at-ms=\""));
    assert!(page_body.contains(&format!("/v1/pair/{}/claim", token.secret())));
    assert!(!page_body.contains("{{FARPILOT_"));

    let payload = json!({
        "device_name": "Lab phone",
        "ssh_public_key": ssh_ed25519_key("comment-is-discarded")
    });
    let claim = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/v1/pair/{}/claim", token.secret()),
            Body::from(payload.to_string()),
        ))
        .await
        .unwrap();
    assert_eq!(claim.status(), StatusCode::CREATED);
    assert_eq!(claim.headers()[header::CONTENT_TYPE], "application/json");
    let claim = response_json(claim).await;
    assert_eq!(claim["host_id"], host.id);
    assert_eq!(claim["ssh_host"], "gateway.example.com");
    assert_eq!(claim["ssh_username"], "farpilot");

    let paired_key = store
        .device_ssh_key(claim["device_id"].as_str().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(!paired_key.contains("comment-is-discarded"));
    assert_eq!(paired_key.split_whitespace().count(), 2);
    let authorized = std::fs::read_to_string(&authorized_keys).unwrap();
    assert!(authorized.contains(claim["device_id"].as_str().unwrap()));
    assert!(authorized.contains(&paired_key));
    assert!(authorized.contains("restrict,pty,command=\"/usr/local/bin/farpilot gateway attach"));
    let _ = std::fs::remove_file(authorized_keys);

    let consumed = app
        .oneshot(request(
            "GET",
            &format!("/pair/{}", token.secret()),
            Body::empty(),
        ))
        .await
        .unwrap();
    assert_eq!(consumed.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn pairing_page_escapes_host_metadata_in_themed_html() {
    let (app, store, _authorized_keys) = test_app().await;
    let host = store
        .enroll_host(
            "<script>alert(1)</script> & \" onmouseover=\"steal()",
            b"host-public-key",
        )
        .await
        .unwrap();
    let token = PairingToken::generate(&host.id, SystemTime::now(), Duration::from_secs(300));
    store.insert_pairing_token(token.record()).await.unwrap();

    let response = app
        .oneshot(request(
            "GET",
            &format!("/pair/{}", token.secret()),
            Body::empty(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_browser_security_headers(response.headers());
    let body = response_text(response).await;
    assert!(body.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(body.contains("&amp; &quot; onmouseover=&quot;steal()"));
    assert!(!body.contains("<script>alert(1)</script>"));
}

#[tokio::test]
async fn invalid_expired_and_consumed_pairing_links_share_generic_html() {
    let (app, store, _authorized_keys) = test_app().await;
    let host = store
        .enroll_host("Lab DevBox", b"host-public-key")
        .await
        .unwrap();
    let now = SystemTime::now();
    let expired = PairingToken::generate(
        &host.id,
        now - Duration::from_secs(600),
        Duration::from_secs(300),
    );
    store.insert_pairing_token(expired.record()).await.unwrap();
    let consumed = PairingToken::generate(&host.id, now, Duration::from_secs(300));
    store.insert_pairing_token(consumed.record()).await.unwrap();
    store
        .consume_pairing_token_and_add_device(
            consumed.secret(),
            "Consumed fixture",
            "ssh-ed25519 AAAACONSUMED",
            now,
        )
        .await
        .unwrap();

    let mut normalized_body = None;
    for secret in ["unknown-token", expired.secret(), consumed.secret()] {
        let response = app
            .clone()
            .oneshot(request("GET", &format!("/pair/{secret}"), Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let nonce = assert_browser_security_headers(response.headers());
        let body = response_text(response).await;
        assert!(body.contains("SESSION INVALID"));
        assert!(!body.contains("Lab DevBox"));
        assert!(!body.contains("gateway.example.com"));
        assert!(!body.contains("SHA256:gateway-test"));
        assert!(!body.contains(secret));
        let body = normalize_nonce(&body, &nonce);
        if let Some(expected) = &normalized_body {
            assert_eq!(&body, expected);
        } else {
            normalized_body = Some(body);
        }
    }
}

#[tokio::test]
async fn pairing_rejects_large_bodies_unknown_fields_and_control_characters() {
    let (app, _store, _authorized_keys) = test_app().await;
    let too_large = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/pair/unknown/claim",
            Body::from(vec![b'x'; 16 * 1024 + 1]),
        ))
        .await
        .unwrap();
    assert_eq!(too_large.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let unknown_field = json!({
        "device_name": "Phone",
        "ssh_public_key": ssh_ed25519_key("phone"),
        "admin": true
    });
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/pair/unknown/claim",
            Body::from(unknown_field.to_string()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let control_name = json!({
        "device_name": "Phone\nAdmin",
        "ssh_public_key": ssh_ed25519_key("phone")
    });
    let response = app
        .oneshot(request(
            "POST",
            "/v1/pair/unknown/claim",
            Body::from(control_name.to_string()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn failed_pairing_lookups_are_rate_limited_per_address() {
    let (app, _store, _authorized_keys) = test_app().await;

    for attempt in 0..6 {
        let response = app
            .clone()
            .oneshot(request(
                "GET",
                &format!("/pair/{}", URL_SAFE_NO_PAD.encode([attempt; 32])),
                Body::empty(),
            ))
            .await
            .unwrap();
        let expected = if attempt < 5 {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::TOO_MANY_REQUESTS
        };
        assert_eq!(response.status(), expected);
        if expected == StatusCode::TOO_MANY_REQUESTS {
            assert_browser_security_headers(response.headers());
            let body = response_text(response).await;
            assert!(body.contains("TOO MANY ATTEMPTS"));
            assert!(!body.contains("gateway.example.com"));
            assert!(!body.contains("SHA256:gateway-test"));
        }
    }
}

#[tokio::test]
async fn trusted_proxy_clients_have_independent_rate_limit_buckets() {
    let (app, _store, _authorized_keys) = test_app().await;

    for attempt in 0..5 {
        let response = app
            .clone()
            .oneshot(proxied_request(
                "GET",
                &format!("/pair/{}", URL_SAFE_NO_PAD.encode([attempt; 32])),
                "198.51.100.10",
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    let other_client = app
        .oneshot(proxied_request(
            "GET",
            &format!("/pair/{}", URL_SAFE_NO_PAD.encode([99; 32])),
            "198.51.100.11",
        ))
        .await
        .unwrap();
    assert_eq!(other_client.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn health_endpoints_do_not_expose_registry_data() {
    let (app, _store, _authorized_keys) = test_app().await;

    for uri in ["/health/live", "/health/ready"] {
        let response = app
            .clone()
            .oneshot(request("GET", uri, Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response_json(response).await;
        assert_eq!(body, json!({"status": "ok"}));
    }
}

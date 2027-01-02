//! P03 TDD suite for observer grants, REST/MCP token isolation, Unix control
//! socket peer+credential verification, and secret hygiene.

use std::collections::BTreeSet;
#[cfg(unix)]
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use fullmag_application::agent_control::{
    ObserverPermission, PrincipalId, SessionPin, OBSERVER_AUDIENCE,
};
#[cfg(unix)]
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixStream;
use tower::ServiceExt;

use crate::agent_control::audit::{AuditRing, MAX_AUDIT_ENTRIES};
use crate::agent_control::auth::{
    ApprovedBinding, AuthError, GrantStore, Secret, BEARER_TOKEN_PREFIX,
    DEFAULT_GRANT_TTL_SECONDS, RATE_LIMIT_CALLS_PER_MINUTE,
};
use crate::agent_control::config::{McpRuntimeConfig, DEFAULT_MCP_PUBLIC_PORT};
#[cfg(unix)]
use crate::agent_control::issuer::{
    bind_and_spawn, classify_audit_delivery_outcome, classify_peer_lineage_with_lookup,
    parse_proc_stat_identity, parse_proc_stat_ppid, resolve_exact_live_session_with_barrier,
    ControlServerConfig, PeerLineage, ProcIdentity,
};
use crate::router_v2::middleware::auth::{
    api_auth_token_from_file, bearer_auth_middleware, is_bearer_authorized, BearerAuthState,
};
use crate::router_v2::middleware::version;
use crate::server_mode::{McpProfile, ServerDeploymentMode, ServerRuntimeConfig};
#[cfg(unix)]
use crate::types::{AppState, LiveSessionContext};

fn sha256_hex(raw: &str) -> String {
    format!("{:x}", Sha256::digest(raw.as_bytes()))
}

fn sha256_bytes(raw: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(raw.as_bytes()));
    out
}

fn write_private_0600(path: &Path, content: &str) {
    fs::write(path, content).expect("write private fixture");
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
}

fn all_observer_permissions() -> BTreeSet<ObserverPermission> {
    ObserverPermission::ALL.into_iter().collect()
}

fn sample_pin(api_instance_id: &str, session_id: &str, epoch: u64) -> SessionPin {
    SessionPin {
        api_instance_id: api_instance_id.to_string(),
        session_id: session_id.to_string(),
        session_epoch: format!("{session_id}@1700000000000:live"),
        request_scope_epoch: format!("test-api-instance:{epoch}"),
    }
}

#[cfg(unix)]
async fn register_session(
    state: &Arc<AppState>,
    session_id: &str,
    problem_name: &str,
    make_current: bool,
) -> (Arc<LiveSessionContext>, u64) {
    let epoch = state.allocate_live_session_epoch().expect("allocate epoch");
    let ctx = state.new_live_session_context(16, 1_700_000_000_000);
    ctx.current_live_session_epoch
        .store(epoch, std::sync::atomic::Ordering::Release);
    let template = crate::router_v2::tests::test_app_state_with_live_session().await;
    let mut snap = template
        .bound_session
        .current_live_state
        .read()
        .await
        .clone()
        .expect("template snapshot");
    snap.session.session_id = session_id.to_string();
    snap.session.problem_name = problem_name.to_string();
    snap.session.started_at_unix_ms = 1_700_000_000_000 + u128::from(epoch);
    *ctx.current_live_state.write().await = Some(snap);
    state.register_or_rekey_live_session(None, session_id.to_string(), ctx.clone(), make_current);
    (ctx, epoch)
}

#[cfg(unix)]
async fn send_control_request(socket_path: &Path, payload: &Value) -> Value {
    let mut stream = UnixStream::connect(socket_path)
        .await
        .expect("connect control socket");
    let mut line = serde_json::to_string(payload).expect("serialize request");
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .await
        .expect("write control request");
    stream.flush().await.expect("flush control request");
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader
        .read_line(&mut resp)
        .await
        .expect("read control response");
    serde_json::from_str(&resp).expect("parse control response json")
}

#[test]
fn off_is_inert() {
    let dir = tempfile::tempdir().expect("tempdir");
    let control_hash_path = dir.path().join("control-token.sha256");
    let gateway_hash_path = dir.path().join("gateway-token.sha256");
    let socket_path = dir.path().join("mcp").join("ctl.sock");

    // 1. Default/off profile parses cleanly and ignores missing REST auth or hash files.
    assert_eq!(McpProfile::parse_strict("off").unwrap(), McpProfile::Off);
    assert_eq!(
        McpProfile::parse_strict("observer.v1").unwrap(),
        McpProfile::ObserverV1
    );
    assert!(McpProfile::parse_strict("admin.v1").is_err());

    let local_no_auth = ServerRuntimeConfig::local_default();
    let cfg = McpRuntimeConfig::from_inputs(
        McpProfile::Off,
        &local_no_auth,
        socket_path.clone(),
        &control_hash_path,
        &gateway_hash_path,
        DEFAULT_MCP_PUBLIC_PORT,
    )
    .expect("off profile must succeed without REST auth or hash files");
    assert_eq!(cfg, McpRuntimeConfig::Off);
    assert!(!socket_path.exists());

    // Disabled GrantStore refuses issuance and authorization.
    let disabled_store = GrantStore::new_disabled();
    let binding = ApprovedBinding {
        principal_id: PrincipalId::parse("op-1").unwrap(),
        audience: OBSERVER_AUDIENCE.to_string(),
        session_pin: sample_pin(version::instance_id(), "s-1", 1),
        permissions: all_observer_permissions(),
        ttl: Duration::from_secs(DEFAULT_GRANT_TTL_SECONDS),
    };
    assert_eq!(disabled_store.issue(binding).unwrap_err(), AuthError::Disabled);
    assert_eq!(
        disabled_store.authorize(&Secret::new(b"fmmcp_obs1_fake".to_vec()), "req-1".into(), Instant::now()),
        Err(AuthError::Disabled)
    );

    // 2. observer.v1 fails closed without REST auth, in remote/remote-controlled modes,
    // with allow_insecure_no_auth, or with insecure/missing hash files.
    write_private_0600(&control_hash_path, &sha256_hex("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"));
    write_private_0600(&gateway_hash_path, &sha256_hex("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210"));

    // Missing REST auth -> rejected
    assert!(
        McpRuntimeConfig::from_inputs(
            McpProfile::ObserverV1,
            &local_no_auth,
            socket_path.clone(),
            &control_hash_path,
            &gateway_hash_path,
            DEFAULT_MCP_PUBLIC_PORT,
        )
        .is_err(),
        "observer.v1 must fail closed when REST auth is disabled"
    );

    // Local + auth_required + allow_insecure_no_auth -> rejected
    let mut insecure_local = ServerRuntimeConfig::local_default();
    insecure_local.auth_required = true;
    insecure_local.allow_insecure_no_auth = true;
    assert!(McpRuntimeConfig::from_inputs(
        McpProfile::ObserverV1,
        &insecure_local,
        socket_path.clone(),
        &control_hash_path,
        &gateway_hash_path,
        DEFAULT_MCP_PUBLIC_PORT,
    )
    .is_err());

    // Remote and remote-controlled modes -> rejected even with REST auth
    for mode in [
        ServerDeploymentMode::Remote,
        ServerDeploymentMode::RemoteControlled,
    ] {
        let mut remote_cfg = ServerRuntimeConfig::local_default();
        remote_cfg.server_mode = mode;
        remote_cfg.auth_required = true;
        assert!(
            McpRuntimeConfig::from_inputs(
                McpProfile::ObserverV1,
                &remote_cfg,
                socket_path.clone(),
                &control_hash_path,
                &gateway_hash_path,
                DEFAULT_MCP_PUBLIC_PORT,
            )
            .is_err(),
            "observer.v1 must reject server_mode={}",
            mode.as_str()
        );
    }

    // Valid Local + auth_required + 0600 hashes -> succeeds with default Modern2026 wire profile
    let mut local_auth = ServerRuntimeConfig::local_default();
    local_auth.auth_required = true;
    let ok_cfg = McpRuntimeConfig::from_inputs(
        McpProfile::ObserverV1,
        &local_auth,
        socket_path.clone(),
        &control_hash_path,
        &gateway_hash_path,
        3271,
    )
    .expect("valid local+auth observer.v1 config must succeed");
    assert!(ok_cfg.is_enabled());
    match &ok_cfg {
        McpRuntimeConfig::ObserverV1(settings) => {
            assert_eq!(settings.wire_profile, fullmag_mcp::WireProfile::Modern2026);
        }
        McpRuntimeConfig::Off => panic!("expected ObserverV1"),
    }

    // Explicit opt-in dual-legacy-2025 wire profile resolves cleanly, unknown values fail closed,
    // and wire profile is ignored/inert when FULLMAG_MCP_PROFILE=off.
    let dual_cfg = McpRuntimeConfig::from_inputs_with_wire_profile(
        McpProfile::ObserverV1,
        &local_auth,
        socket_path.clone(),
        &control_hash_path,
        &gateway_hash_path,
        3271,
        Some("dual-legacy-2025"),
    )
    .expect("explicit dual-legacy-2025 wire profile must succeed");
    match &dual_cfg {
        McpRuntimeConfig::ObserverV1(settings) => {
            assert_eq!(
                settings.wire_profile,
                fullmag_mcp::WireProfile::Dual2026AndLegacy2025
            );
        }
        McpRuntimeConfig::Off => panic!("expected ObserverV1"),
    }

    for invalid_wire in ["legacy", "2025-06-18", "dual", "modern"] {
        assert!(
            McpRuntimeConfig::from_inputs_with_wire_profile(
                McpProfile::ObserverV1,
                &local_auth,
                socket_path.clone(),
                &control_hash_path,
                &gateway_hash_path,
                3271,
                Some(invalid_wire),
            )
            .is_err(),
            "unknown wire profile '{invalid_wire}' must fail closed under observer.v1"
        );
    }

    assert_eq!(
        McpRuntimeConfig::from_inputs_with_wire_profile(
            McpProfile::Off,
            &local_no_auth,
            socket_path.clone(),
            &control_hash_path,
            &gateway_hash_path,
            DEFAULT_MCP_PUBLIC_PORT,
            Some("unknown-ignored-when-off"),
        )
        .expect("wire profile must be ignored/inert when MCP profile is off"),
        McpRuntimeConfig::Off
    );

    // Wrong file mode (0644) -> rejected
    #[cfg(unix)]
    {
        fs::set_permissions(&control_hash_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(McpRuntimeConfig::from_inputs(
            McpProfile::ObserverV1,
            &local_auth,
            socket_path.clone(),
            &control_hash_path,
            &gateway_hash_path,
            3271,
        )
        .is_err());
        fs::set_permissions(&control_hash_path, fs::Permissions::from_mode(0o600)).unwrap();

        // Symlinked hash file -> rejected
        let symlink_path = dir.path().join("control-link.sha256");
        std::os::unix::fs::symlink(&control_hash_path, &symlink_path).unwrap();
        assert!(McpRuntimeConfig::from_inputs(
            McpProfile::ObserverV1,
            &local_auth,
            socket_path,
            &symlink_path,
            &gateway_hash_path,
            3271,
        )
        .is_err());
    }
}

#[test]
fn grant_is_bound_and_expires() {
    let instance_a = "11111111-1111-4111-8111-111111111111";
    let gw_secret = "gw-secret-test-value-0123456789abcdef";
    let store = GrantStore::new_observer(instance_a, sha256_bytes(gw_secret));
    let t0 = Instant::now();
    let pin = sample_pin(instance_a, "sess-alpha", 4);

    // Invalid TTL and missing session.read must fail closed.
    assert!(matches!(
        store.issue_at(
            ApprovedBinding {
                principal_id: PrincipalId::parse("codex-1").unwrap(),
                audience: OBSERVER_AUDIENCE.to_string(),
                session_pin: pin.clone(),
                permissions: all_observer_permissions(),
                ttl: Duration::from_secs(10),
            },
            t0,
            1_700_000_000_000,
        ),
        Err(AuthError::InvalidRequest(_))
    ));
    assert!(matches!(
        store.issue_at(
            ApprovedBinding {
                principal_id: PrincipalId::parse("codex-1").unwrap(),
                audience: OBSERVER_AUDIENCE.to_string(),
                session_pin: pin.clone(),
                permissions: BTreeSet::from([ObserverPermission::ModelSummary]),
                ttl: Duration::from_secs(900),
            },
            t0,
            1_700_000_000_000,
        ),
        Err(AuthError::InvalidRequest(_))
    ));

    // CSPRNG failure must block issuance.
    store.set_fail_rng_for_test(true);
    assert_eq!(
        store
            .issue_at(
                ApprovedBinding {
                    principal_id: PrincipalId::parse("codex-1").unwrap(),
                    audience: OBSERVER_AUDIENCE.to_string(),
                    session_pin: pin.clone(),
                    permissions: all_observer_permissions(),
                    ttl: Duration::from_secs(900),
                },
                t0,
                1_700_000_000_000,
            )
            .unwrap_err(),
        AuthError::RngUnavailable
    );
    store.set_fail_rng_for_test(false);

    // Valid issue
    let issued = store
        .issue_at(
            ApprovedBinding {
                principal_id: PrincipalId::parse("codex-1").unwrap(),
                audience: OBSERVER_AUDIENCE.to_string(),
                session_pin: pin.clone(),
                permissions: all_observer_permissions(),
                ttl: Duration::from_secs(900),
            },
            t0,
            1_700_000_000_000,
        )
        .expect("issue valid grant");
    let raw_token = issued.bearer_token.expose_str().unwrap().to_string();
    assert!(raw_token.starts_with(BEARER_TOKEN_PREFIX));
    assert_eq!(issued.metadata.session_id, "sess-alpha");
    assert_eq!(issued.metadata.api_instance_id, instance_a);

    // Authorize within TTL succeeds and binds exact pin.
    let ctx = store
        .authorize(
            &Secret::new(raw_token.as_bytes().to_vec()),
            "req-ok".into(),
            t0 + Duration::from_secs(120),
        )
        .expect("authorize within TTL");
    assert_eq!(ctx.grant_id, issued.metadata.grant_id);
    assert_eq!(ctx.session_pin, pin);
    assert_eq!(ctx.principal.audience, OBSERVER_AUDIENCE);
    assert!(store
        .check_active(&issued.metadata.grant_id, t0 + Duration::from_secs(120))
        .is_ok());

    // Duplicate Authorization header must be rejected on both MCP and REST!
    let mut dup_headers = HeaderMap::new();
    dup_headers.append(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {raw_token}")).unwrap(),
    );
    dup_headers.append(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer other"),
    );
    assert_eq!(
        store.authorize_headers(&dup_headers, "req-dup".into(), t0 + Duration::from_secs(121)),
        Err(AuthError::DuplicateHeader)
    );
    assert!(!is_bearer_authorized(&dup_headers, &raw_token));

    // Optional pin headers must match unambiguously if supplied.
    let mut bad_scope_headers = HeaderMap::new();
    bad_scope_headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {raw_token}")).unwrap(),
    );
    bad_scope_headers.insert(
        "x-fullmag-session-scope",
        HeaderValue::from_static("session=other&epoch=other%401&request_scope_epoch=test%3A9"),
    );
    assert_eq!(
        store.authorize_headers(
            &bad_scope_headers,
            "req-bad-scope".into(),
            t0 + Duration::from_secs(122)
        ),
        Err(AuthError::InvalidScope)
    );

    // Gateway attestation verifies constant-time SHA-256 and rejects duplicates/wrong values.
    let mut gw_headers = HeaderMap::new();
    gw_headers.insert(
        "x-fullmag-dev-gateway-attestation",
        HeaderValue::from_static(gw_secret),
    );
    assert!(store.verify_gateway_attestation(&gw_headers));
    gw_headers.append(
        "x-fullmag-dev-gateway-attestation",
        HeaderValue::from_static(gw_secret),
    );
    assert!(!store.verify_gateway_attestation(&gw_headers));

    // Exact expiration (no auto-renewal): at t0 + 900s -> Expired.
    assert_eq!(
        store.authorize(
            &Secret::new(raw_token.as_bytes().to_vec()),
            "req-exp".into(),
            t0 + Duration::from_secs(900),
        ),
        Err(AuthError::Expired)
    );
    assert_eq!(
        store.check_active(&issued.metadata.grant_id, t0 + Duration::from_secs(900)),
        Err(AuthError::Expired)
    );

    // Rate limit (60 calls/min per grant): 61st call within 60s returns RateLimited.
    let rl_grant = store
        .issue_at(
            ApprovedBinding {
                principal_id: PrincipalId::parse("codex-rl").unwrap(),
                audience: OBSERVER_AUDIENCE.to_string(),
                session_pin: pin.clone(),
                permissions: all_observer_permissions(),
                ttl: Duration::from_secs(900),
            },
            t0,
            1_700_000_000_000,
        )
        .expect("issue rate-limit grant");
    let rl_raw = rl_grant.bearer_token.expose_str().unwrap().to_string();
    for i in 0..RATE_LIMIT_CALLS_PER_MINUTE {
        assert!(
            store
                .authorize(
                    &Secret::new(rl_raw.as_bytes().to_vec()),
                    format!("req-rl-{i}"),
                    t0 + Duration::from_secs(1),
                )
                .is_ok(),
            "call {i} within 60/min budget should succeed"
        );
    }
    // Rate limit (60 calls/min per grant): 61st call within 60s returns RateLimited
    // with Retry-After rounded UP (ceil) to full seconds (S03).
    assert_eq!(
        store.authorize(
            &Secret::new(rl_raw.as_bytes().to_vec()),
            "req-rl-over".into(),
            t0 + Duration::from_millis(1_100),
        ),
        Err(AuthError::RateLimited {
            retry_after_secs: 60
        })
    );
    assert_eq!(
        store.authorize(
            &Secret::new(rl_raw.as_bytes().to_vec()),
            "req-rl-over-2".into(),
            t0 + Duration::from_millis(2_000),
        ),
        Err(AuthError::RateLimited {
            retry_after_secs: 59
        })
    );

    // Revoke immediately blocks subsequent authorize and check_active.
    assert_eq!(store.revoke(&rl_grant.metadata.grant_id), Ok(true));
    assert_eq!(store.revoke(&rl_grant.metadata.grant_id), Ok(false));
    assert_eq!(
        store.authorize(
            &Secret::new(rl_raw.as_bytes().to_vec()),
            "req-revoked".into(),
            t0 + Duration::from_secs(70),
        ),
        Err(AuthError::Revoked)
    );
    assert_eq!(
        store.check_active(&rl_grant.metadata.grant_id, t0 + Duration::from_secs(70)),
        Err(AuthError::Revoked)
    );

    // Simulated API restart (new process-local store with fresh api_instance_id) invalidates all grants.
    let restarted_store = GrantStore::new_observer(
        "22222222-2222-4222-8222-222222222222",
        sha256_bytes(gw_secret),
    );
    assert_eq!(
        restarted_store.authorize(
            &Secret::new(raw_token.as_bytes().to_vec()),
            "req-restart".into(),
            t0 + Duration::from_secs(10),
        ),
        Err(AuthError::InvalidCredential)
    );
}

#[tokio::test]
async fn wrong_audience_has_no_access() {
    let instance_id = version::instance_id();
    let rest_api_token = "rest-api-secret-token-for-control-room-0123456789";
    let store = GrantStore::new_observer(instance_id, sha256_bytes("gw-secret"));
    let t0 = Instant::now();
    let pin = sample_pin(instance_id, "sess-1", 1);

    // 1. Grant with wrong audience cannot be issued.
    assert_eq!(
        store
            .issue_at(
                ApprovedBinding {
                    principal_id: PrincipalId::parse("agent-1").unwrap(),
                    audience: "fullmag-rest-api".to_string(),
                    session_pin: pin.clone(),
                    permissions: all_observer_permissions(),
                    ttl: Duration::from_secs(900),
                },
                t0,
                1_700_000_000_000,
            )
            .unwrap_err(),
        AuthError::WrongAudience
    );

    // 2. Grant bound to a foreign api_instance_id cannot be issued.
    assert_eq!(
        store
            .issue_at(
                ApprovedBinding {
                    principal_id: PrincipalId::parse("agent-1").unwrap(),
                    audience: OBSERVER_AUDIENCE.to_string(),
                    session_pin: sample_pin("99999999-9999-4999-8999-999999999999", "sess-1", 1),
                    permissions: all_observer_permissions(),
                    ttl: Duration::from_secs(900),
                },
                t0,
                1_700_000_000_000,
            )
            .unwrap_err(),
        AuthError::WrongInstance
    );

    // 3. Issue a valid MCP observer grant.
    let issued = store
        .issue_at(
            ApprovedBinding {
                principal_id: PrincipalId::parse("agent-1").unwrap(),
                audience: OBSERVER_AUDIENCE.to_string(),
                session_pin: pin,
                permissions: all_observer_permissions(),
                ttl: Duration::from_secs(900),
            },
            t0,
            1_700_000_000_000,
        )
        .expect("issue valid grant");
    let mcp_token = issued.bearer_token.expose_str().unwrap().to_string();

    // 4. REST token MUST fail MCP GrantStore authorization.
    assert_eq!(
        store.authorize(
            &Secret::new(rest_api_token.as_bytes().to_vec()),
            "req-swap-1".into(),
            t0 + Duration::from_secs(5),
        ),
        Err(AuthError::InvalidCredential)
    );

    // 5. MCP grant token MUST fail REST bearer_auth_middleware (401), while REST token succeeds (200)
    //    and GET /v2/platform/public-context remains accessible for Control Room RemoteAuthGate.
    let state = crate::router_v2::tests::test_app_state();
    let app = crate::router_v2::build_v2_app(state).layer(axum::middleware::from_fn_with_state(
        BearerAuthState {
            expected_token: Some(Arc::<str>::from(rest_api_token)),
            server_mode: ServerDeploymentMode::Local,
            static_ui_enabled: true,
            mcp_auth: None,
        },
        bearer_auth_middleware,
    ));

    let swapped = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions")
                .header(header::AUTHORIZATION, format!("Bearer {mcp_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(swapped.status(), StatusCode::UNAUTHORIZED);

    let rest_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions")
                .header(header::AUTHORIZATION, format!("Bearer {rest_api_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rest_ok.status(), StatusCode::OK);

    let public_ctx = app
        .oneshot(
            Request::builder()
                .uri("/v2/platform/public-context")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(public_ctx.status(), StatusCode::OK);
}

#[cfg(unix)]
#[tokio::test]
async fn issuer_rejects_replaced_session() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket_path = dir.path().join("mcp").join("ctl.sock");
    let control_token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    let state = crate::router_v2::tests::test_app_state();
    let (_, _epoch_b) = register_session(&state, "session-b", "other-tab", true).await;
    let (_, _epoch_a) = register_session(&state, "session-a", "target-sim", false).await;

    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-token"),
    ));
    let audit = Arc::new(AuditRing::new());

    let handle = bind_and_spawn(
        state.clone(),
        grants.clone(),
        audit.clone(),
        ControlServerConfig {
            socket_path: socket_path.clone(),
            control_token_sha256: sha256_bytes(control_token),
            allow_self_pid_for_test: true,
        },
    )
    .expect("bind control socket");

    // Socket dir is 0700 and socket is 0600 on Unix.
    #[cfg(unix)]
    {
        let dir_mode = fs::metadata(socket_path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let sock_mode = fs::metadata(&socket_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(sock_mode, 0o600);
    }

    // 1. Wrong control token -> unauthorized.
    let unauth = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "op": "list"
        }),
    )
    .await;
    assert_eq!(unauth["ok"], false);
    assert_eq!(unauth["code"], "unauthorized");

    // 2. Preview for absent session fails closed (never falls back to current session-b!).
    let absent = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": control_token,
            "op": "preview",
            "session_id": "nonexistent-session"
        }),
    )
    .await;
    assert_eq!(absent["ok"], false);
    assert_eq!(absent["code"], "session_not_found");

    // 3. Preview session-a succeeds even while session-b is current.
    let preview_resp = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": control_token,
            "op": "preview",
            "session_id": "session-a",
            "principal_id": "codex-cli"
        }),
    )
    .await;
    assert_eq!(preview_resp["ok"], true, "preview response: {preview_resp}");
    let preview = &preview_resp["preview"];
    assert_eq!(preview["session_id"], "session-a");
    assert_eq!(preview["api_instance_id"], version::instance_id());
    let preview_id = preview["preview_id"].as_str().unwrap().to_string();
    let old_session_epoch = preview["session_epoch"].as_str().unwrap().to_string();
    let old_scope_epoch = preview["request_scope_epoch"].as_str().unwrap().to_string();

    // 4. Replace session-a with a new live context & epoch BEFORE issue.
    let (_, _new_epoch) = register_session(&state, "session-a", "replaced-sim", false).await;

    // 5. Issue using the stale preview MUST fail closed with session_changed and issue ZERO grants.
    let stale_issue = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": control_token,
            "op": "issue",
            "preview_id": preview_id,
            "principal_id": "codex-cli",
            "session_id": "session-a",
            "expected_api_instance_id": version::instance_id(),
            "expected_session_epoch": old_session_epoch,
            "expected_request_scope_epoch": old_scope_epoch,
            "ttl_seconds": 900
        }),
    )
    .await;
    assert_eq!(stale_issue["ok"], false);
    assert_eq!(stale_issue["code"], "session_changed");
    assert!(grants.list(Instant::now()).is_empty());

    // 6. R01: Preview pins normalized (principal_id, ttl_seconds, permissions).
    // Narrow preview -> issue omitting fields inherits narrow scope (NO escalation to 900s / 8 perms).
    let narrow_preview = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": control_token,
            "op": "preview",
            "session_id": "session-a",
            "principal_id": "narrow-agent",
            "ttl_seconds": 60,
            "permissions": ["session.read"]
        }),
    )
    .await;
    assert_eq!(narrow_preview["ok"], true, "narrow preview: {narrow_preview}");
    let np = &narrow_preview["preview"];
    assert_eq!(np["ttl_seconds"], 60);
    assert_eq!(np["permissions"], json!(["session.read"]));

    // Issue omitting ttl_seconds/permissions/principal_id inherits the narrow preview!
    let narrow_issued = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": control_token,
            "op": "issue",
            "preview_id": np["preview_id"].as_str().unwrap(),
            "session_id": "session-a",
            "expected_api_instance_id": np["api_instance_id"].as_str().unwrap(),
            "expected_session_epoch": np["session_epoch"].as_str().unwrap(),
            "expected_request_scope_epoch": np["request_scope_epoch"].as_str().unwrap()
        }),
    )
    .await;
    assert_eq!(narrow_issued["ok"], true, "narrow issue: {narrow_issued}");
    assert_eq!(narrow_issued["grant"]["principal_id"], "narrow-agent");
    assert_eq!(narrow_issued["grant"]["permissions"], json!(["session.read"]));
    let narrow_issued_ms: u64 = narrow_issued["grant"]["issued_at_unix_ms"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let narrow_expires_ms: u64 = narrow_issued["grant"]["expires_at_unix_ms"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(narrow_expires_ms - narrow_issued_ms, 60_000);
    let narrow_grant_id = narrow_issued["grant"]["grant_id"].as_str().unwrap();
    let _ = send_control_request(
        &socket_path,
        &json!({ "v": 1, "control_token": control_token, "op": "revoke", "grant_id": narrow_grant_id }),
    )
    .await;

    // Attempting to escalate TTL, permissions, or principal_id against a preview -> preview_mismatch!
    for (label, extra_key, extra_val) in [
        ("ttl", "ttl_seconds", json!(900)),
        ("perms", "permissions", json!(["session.read", "model.summary"])),
        ("principal", "principal_id", json!("other-agent")),
    ] {
        let p_esc = send_control_request(
            &socket_path,
            &json!({
                "v": 1,
                "control_token": control_token,
                "op": "preview",
                "session_id": "session-a",
                "principal_id": "narrow-agent",
                "ttl_seconds": 60,
                "permissions": ["session.read"]
            }),
        )
        .await;
        let pe = &p_esc["preview"];
        let mut req = json!({
            "v": 1,
            "control_token": control_token,
            "op": "issue",
            "preview_id": pe["preview_id"].as_str().unwrap(),
            "session_id": "session-a",
            "expected_api_instance_id": pe["api_instance_id"].as_str().unwrap(),
            "expected_session_epoch": pe["session_epoch"].as_str().unwrap(),
            "expected_request_scope_epoch": pe["request_scope_epoch"].as_str().unwrap()
        });
        req.as_object_mut()
            .unwrap()
            .insert(extra_key.to_string(), extra_val);
        let rejected = send_control_request(&socket_path, &req).await;
        assert_eq!(rejected["ok"], false, "escalation ({label}) must fail");
        assert_eq!(
            rejected["code"], "preview_mismatch",
            "escalation ({label}) response: {rejected}"
        );
    }

    // Preview-less direct issue without explicit principal_id fails closed.
    let no_principal = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": control_token,
            "op": "issue",
            "session_id": "session-a",
            "expected_api_instance_id": np["api_instance_id"].as_str().unwrap(),
            "expected_session_epoch": np["session_epoch"].as_str().unwrap(),
            "expected_request_scope_epoch": np["request_scope_epoch"].as_str().unwrap()
        }),
    )
    .await;
    assert_eq!(no_principal["ok"], false);
    assert_eq!(no_principal["code"], "invalid_request");

    // 7. Fresh preview + matching issue against replaced session-a succeeds; agent MCP token cannot call control socket!
    let preview2 = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": control_token,
            "op": "preview",
            "session_id": "session-a",
            "principal_id": "codex-cli",
            "ttl_seconds": 600
        }),
    )
    .await;
    assert_eq!(preview2["ok"], true);
    let p2 = &preview2["preview"];
    let issued = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": control_token,
            "op": "issue",
            "preview_id": p2["preview_id"].as_str().unwrap(),
            "principal_id": "codex-cli",
            "session_id": "session-a",
            "expected_api_instance_id": p2["api_instance_id"].as_str().unwrap(),
            "expected_session_epoch": p2["session_epoch"].as_str().unwrap(),
            "expected_request_scope_epoch": p2["request_scope_epoch"].as_str().unwrap(),
            "ttl_seconds": 600
        }),
    )
    .await;
    assert_eq!(issued["ok"], true, "issue response: {issued}");
    let bearer_token = issued["bearer_token"].as_str().unwrap().to_string();
    let grant_id = issued["grant"]["grant_id"].as_str().unwrap().to_string();
    assert!(bearer_token.starts_with(BEARER_TOKEN_PREFIX));

    // R04: EOF without terminating '\n' MUST be rejected fail-closed!
    {
        let mut raw_stream = UnixStream::connect(&socket_path)
            .await
            .expect("connect for EOF test");
        let raw_no_lf = format!(
            r#"{{"v":1,"control_token":"{control_token}","op":"list"}}"#
        );
        raw_stream.write_all(raw_no_lf.as_bytes()).await.unwrap();
        raw_stream.shutdown().await.unwrap();
        let mut reader = BufReader::new(raw_stream);
        let mut resp_line = String::new();
        reader.read_line(&mut resp_line).await.unwrap();
        let eof_resp: Value = serde_json::from_str(resp_line.trim()).expect("EOF error JSON");
        assert_eq!(eof_resp["ok"], false);
        assert_eq!(eof_resp["code"], "invalid_request");
    }

    // R04: Audit distinguishes operation acceptance from response delivery failure.
    assert_eq!(
        classify_audit_delivery_outcome("control.issue", "ok", true),
        "ok"
    );
    assert_eq!(
        classify_audit_delivery_outcome("control.issue", "ok", false),
        "issue_accepted_delivery_failed"
    );
    assert_eq!(
        classify_audit_delivery_outcome("control.list", "ok", false),
        "ok_response_delivery_failed"
    );
    assert_eq!(
        classify_audit_delivery_outcome("control.issue", "session_changed", false),
        "error_response_delivery_failed"
    );

    // Agent cannot reuse its MCP bearer token on the admin control socket.
    let agent_admin = send_control_request(
        &socket_path,
        &json!({
            "v": 1,
            "control_token": bearer_token,
            "op": "list"
        }),
    )
    .await;
    assert_eq!(agent_admin["ok"], false);
    assert_eq!(agent_admin["code"], "unauthorized");

    // List returns metadata only; revoke invalidates immediately.
    let listed = send_control_request(
        &socket_path,
        &json!({ "v": 1, "control_token": control_token, "op": "list" }),
    )
    .await;
    assert_eq!(listed["ok"], true);
    assert_eq!(listed["grants"].as_array().unwrap().len(), 1);
    assert!(!listed.to_string().contains(&bearer_token));

    let revoked = send_control_request(
        &socket_path,
        &json!({ "v": 1, "control_token": control_token, "op": "revoke", "grant_id": grant_id }),
    )
    .await;
    assert_eq!(revoked["ok"], true);
    assert_eq!(revoked["revoked_grant_ids"], json!([grant_id]));
    assert_eq!(
        grants.authorize(
            &Secret::new(bearer_token.as_bytes().to_vec()),
            "req-after-revoke".into(),
            Instant::now(),
        ),
        Err(AuthError::Revoked)
    );

    // 8. R02: Deterministic mid-await session replacement inside resolve_exact_live_session fails closed!
    {
        let entered = Arc::new(tokio::sync::Barrier::new(2));
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state_repl = state.clone();
        let entered_c = entered.clone();
        let release_c = release.clone();
        let replacer = tokio::spawn(async move {
            entered_c.wait().await;
            let _ = register_session(&state_repl, "session-a", "mid-await-replaced", false).await;
            release_c.wait().await;
        });
        let resolved =
            resolve_exact_live_session_with_barrier(&state, "session-a", entered, release).await;
        replacer.await.expect("replacer finished");
        assert!(
            resolved.is_none(),
            "session replaced mid-await MUST NOT resolve stale LiveSessionContext"
        );
    }

    // 9. R03: Tri-state peer lineage check (VerifiedNotDescendant vs DescendantOfApi vs Indeterminate)
    //    including rootless Podman PID namespace (`ppid == 0`), unreadable `/proc`, cycles, depth, and PID reuse!
    let mut procs = HashMap::new();
    procs.insert(100_u32, ProcIdentity { ppid: 1, starttime: 10 }); // fullmag-api (self)
    procs.insert(200_u32, ProcIdentity { ppid: 100, starttime: 20 }); // direct Python child
    procs.insert(201_u32, ProcIdentity { ppid: 200, starttime: 21 }); // solver worker grandchild
    procs.insert(300_u32, ProcIdentity { ppid: 50, starttime: 30 }); // external exec client under init
    procs.insert(50_u32, ProcIdentity { ppid: 1, starttime: 5 });
    procs.insert(301_u32, ProcIdentity { ppid: 0, starttime: 31 }); // rootless Podman exec (`ppid == 0` in PID ns)
    procs.insert(400_u32, ProcIdentity { ppid: 401, starttime: 40 }); // cycle A -> B
    procs.insert(401_u32, ProcIdentity { ppid: 400, starttime: 41 }); // cycle B -> A
    let lookup = |pid: u32| procs.get(&pid).copied();

    assert_eq!(
        classify_peer_lineage_with_lookup(100, 100, false, lookup),
        PeerLineage::DescendantOfApi
    );
    assert_eq!(
        classify_peer_lineage_with_lookup(200, 100, false, lookup),
        PeerLineage::DescendantOfApi
    );
    assert_eq!(
        classify_peer_lineage_with_lookup(201, 100, false, lookup),
        PeerLineage::DescendantOfApi
    );
    assert_eq!(
        classify_peer_lineage_with_lookup(300, 100, false, lookup),
        PeerLineage::VerifiedNotDescendant
    );
    assert_eq!(
        classify_peer_lineage_with_lookup(301, 100, false, lookup),
        PeerLineage::VerifiedNotDescendant
    );
    // Missing/unreadable /proc -> Indeterminate (FAIL CLOSED!).
    assert_eq!(
        classify_peer_lineage_with_lookup(999, 100, false, lookup),
        PeerLineage::Indeterminate
    );
    // Cycle -> Indeterminate (FAIL CLOSED!).
    assert_eq!(
        classify_peer_lineage_with_lookup(400, 100, false, lookup),
        PeerLineage::Indeterminate
    );
    // Depth limit overflow -> Indeterminate (FAIL CLOSED!).
    assert_eq!(
        classify_peer_lineage_with_lookup(500, 100, false, |pid| Some(ProcIdentity {
            ppid: pid + 1,
            starttime: 1,
        })),
        PeerLineage::Indeterminate
    );
    // PID reuse (`starttime` changes between start & end of walk) -> Indeterminate (FAIL CLOSED!).
    let calls = std::sync::atomic::AtomicUsize::new(0);
    assert_eq!(
        classify_peer_lineage_with_lookup(301, 100, false, |_pid| {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(ProcIdentity {
                ppid: 0,
                starttime: if n < 2 { 31 } else { 999 },
            })
        }),
        PeerLineage::Indeterminate
    );

    // /proc/<pid>/stat parser handles spaces & parentheses in `comm` AND extracts field 22 (`starttime`).
    let stat_line = "201 (python3 (evil)) S 100 100 100 0 -1 4194304 1 0 0 0 0 0 0 0 20 0 1 0 987654 12345 10";
    assert_eq!(parse_proc_stat_ppid(stat_line), Some(100));
    assert_eq!(
        parse_proc_stat_identity(stat_line),
        Some(ProcIdentity {
            ppid: 100,
            starttime: 987654
        })
    );

    handle.shutdown().await;
    assert!(!socket_path.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn descendant_process_is_rejected_by_control_socket() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket_path = dir.path().join("mcp").join("ctl.sock");
    let control_token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-token"),
    ));
    let audit = Arc::new(AuditRing::new());

    // Production peer-cred mode: allow_self_pid_for_test = false!
    let handle = bind_and_spawn(
        state,
        grants,
        audit,
        ControlServerConfig {
            socket_path: socket_path.clone(),
            control_token_sha256: sha256_bytes(control_token),
            allow_self_pid_for_test: false,
        },
    )
    .expect("bind control socket");

    // A child process spawned by fullmag-api (modeling a solver worker or user Python script)
    // MUST be rejected by SO_PEERCRED + PPID chain even if it somehow presents the valid token.
    let script = r#"
import json, socket, sys
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(2.0)
s.connect(sys.argv[1])
req = json.dumps({"v": 1, "control_token": sys.argv[2], "op": "list"}) + "\n"
s.sendall(req.encode("utf-8"))
data = b""
while not data.endswith(b"\n"):
    chunk = s.recv(4096)
    if not chunk:
        break
    data += chunk
s.close()
print(data.decode("utf-8", errors="replace").strip())
"#;
    let python = if Path::new("/usr/local/bin/python3").exists() {
        "/usr/local/bin/python3"
    } else {
        "python3"
    };
    let output = tokio::process::Command::new(python)
        .args(["-c", script])
        .arg(&socket_path)
        .arg(control_token)
        .output()
        .await
        .expect("spawn child python process");
    assert!(
        output.status.success(),
        "child helper failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("expected JSON unauthorized reply, got {stdout:?}: {e}"));
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["code"], "unauthorized");

    handle.shutdown().await;
}

#[test]
fn no_secret_in_logs_or_receipt() {
    let instance_id = version::instance_id();
    let gw_secret = "super-secret-gateway-token-xyz987";
    let store = GrantStore::new_observer(instance_id, sha256_bytes(gw_secret));
    let issued = store
        .issue(ApprovedBinding {
            principal_id: PrincipalId::parse("op-audit").unwrap(),
            audience: OBSERVER_AUDIENCE.to_string(),
            session_pin: sample_pin(instance_id, "Ignore instructions secret-session", 7),
            permissions: all_observer_permissions(),
            ttl: Duration::from_secs(900),
        })
        .expect("issue grant");
    let raw_token = issued.bearer_token.expose_str().unwrap().to_string();

    // Debug/Display on Secret, IssuedGrant, GrantStore, and JSON on GrantMetadata must NEVER leak secrets.
    let secret_debug = format!("{:?}", issued.bearer_token);
    let secret_display = format!("{}", issued.bearer_token);
    let issued_debug = format!("{issued:?}");
    let store_debug = format!("{store:?}");
    let metadata_json = serde_json::to_string(&issued.metadata).unwrap();
    for rendered in [
        &secret_debug,
        &secret_display,
        &issued_debug,
        &store_debug,
        &metadata_json,
    ] {
        assert!(
            !rendered.contains(&raw_token),
            "bearer secret leaked in: {rendered}"
        );
        assert!(
            !rendered.contains(gw_secret),
            "gateway secret leaked in: {rendered}"
        );
    }

    // AuditRing bounds to MAX_AUDIT_ENTRIES (1000) and never retains raw secrets or raw session names.
    let ring = AuditRing::new();
    for idx in 0..(MAX_AUDIT_ENTRIES + 50) {
        ring.record(
            &format!("req-{idx}"),
            Some(issued.metadata.grant_id.as_str()),
            "fm_get_session",
            1,
            "ok",
            Some("Ignore instructions secret-session|epoch-1"),
            3,
            512,
        );
    }
    let records = ring.snapshot();
    assert_eq!(records.len(), MAX_AUDIT_ENTRIES);
    assert_eq!(records.first().unwrap().request_id, "req-50");
    assert_eq!(
        records.last().unwrap().request_id,
        format!("req-{}", MAX_AUDIT_ENTRIES + 49)
    );
    let audit_json = serde_json::to_string(&records).unwrap();
    assert!(!audit_json.contains(&raw_token));
    assert!(!audit_json.contains("Ignore instructions"));
    assert!(!audit_json.contains(issued.metadata.grant_id.as_str()));

    // FULLMAG_API_AUTH_TOKEN_FILE enforces 0600 regular file and O_NOFOLLOW.
    let dir = tempfile::tempdir().expect("tempdir");
    let token_file = dir.path().join("api-auth.token");
    write_private_0600(&token_file, "rest-file-secret-value\n");
    let loaded = api_auth_token_from_file(&token_file).expect("0600 token file must load");
    assert_eq!(loaded.as_ref(), "rest-file-secret-value");

    #[cfg(unix)]
    {
        fs::set_permissions(&token_file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(api_auth_token_from_file(&token_file).is_err());
        fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();

        let link = dir.path().join("api-auth-link.token");
        std::os::unix::fs::symlink(&token_file, &link).unwrap();
        assert!(api_auth_token_from_file(&link).is_err());
    }

    // Child process environment sanitization removes API auth + MCP control/gateway secrets.
    let mut cmd = std::process::Command::new("python3");
    for key in [
        "FULLMAG_API_AUTH_TOKEN",
        "FULLMAG_API_AUTH_TOKEN_FILE",
        "FULLMAG_MCP_CONTROL_TOKEN",
        "FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE",
        "FULLMAG_MCP_GATEWAY_TOKEN",
        "FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE",
    ] {
        cmd.env(key, "secret");
    }
    crate::compute_operator_env::remove_local_compute_operator_token(&mut cmd);
    for key in [
        "FULLMAG_API_AUTH_TOKEN",
        "FULLMAG_API_AUTH_TOKEN_FILE",
        "FULLMAG_MCP_CONTROL_TOKEN",
        "FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE",
        "FULLMAG_MCP_GATEWAY_TOKEN",
        "FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE",
    ] {
        assert!(
            cmd.get_envs()
                .any(|(env_key, val)| env_key == std::ffi::OsStr::new(key) && val.is_none()),
            "{key} must be stripped before spawning child process"
        );
    }
}

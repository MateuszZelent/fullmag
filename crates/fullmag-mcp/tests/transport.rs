use bytes::Bytes;
use fullmag_mcp::{
    build_transport, decode_percent_utf8, ToolCallContext, ToolCallReply, ToolDescriptor,
    ToolListPage, ToolService, ToolServiceError, ToolServiceFuture, WireProfile,
    JSONRPC_HEADER_MISMATCH_CODE, JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE,
    MAX_REQUEST_BODY_BYTES, MAX_RESPONSE_WIRE_BYTES, MCP_PROTOCOL_VERSION_2025_06_18,
    MCP_PROTOCOL_VERSION_2025_11_25, MCP_PROTOCOL_VERSION_2026_07_28,
};
use http::{header, Method, Request, StatusCode};
use http_body::{Body, Frame};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Map, Value};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::sync::Notify;
use tower::ServiceExt;

#[derive(Default)]
struct CountingFakeToolService {
    list_calls: AtomicUsize,
    tool_calls: AtomicUsize,
    block_call_until: Option<Arc<Notify>>,
    call_started: Option<Arc<Notify>>,
    call_dropped: Option<Arc<AtomicUsize>>,
    call_dropped_notify: Option<Arc<Notify>>,
}

struct DropCounter {
    count: Arc<AtomicUsize>,
    notify: Option<Arc<Notify>>,
}

impl Drop for DropCounter {
    fn drop(&mut self) {
        self.count.fetch_add(1, Ordering::SeqCst);
        if let Some(ref notify) = self.notify {
            notify.notify_one();
        }
    }
}

impl CountingFakeToolService {
    fn total_calls(&self) -> usize {
        self.list_calls.load(Ordering::SeqCst) + self.tool_calls.load(Ordering::SeqCst)
    }
}

impl ToolService for CountingFakeToolService {
    fn list_tools<'a>(
        &'a self,
        _ctx: ToolCallContext,
        _cursor: Option<String>,
    ) -> ToolServiceFuture<'a, ToolListPage> {
        self.list_calls.fetch_add(1, Ordering::SeqCst);
        let mut input_schema = Map::new();
        input_schema.insert("type".into(), json!("object"));
        input_schema.insert("properties".into(), json!({}));
        input_schema.insert("additionalProperties".into(), json!(false));

        let mut output_schema = Map::new();
        output_schema.insert("type".into(), json!("object"));
        output_schema.insert(
            "properties".into(),
            json!({
                "ok": { "type": "boolean" }
            }),
        );
        output_schema.insert("required".into(), json!(["ok"]));
        output_schema.insert("additionalProperties".into(), json!(false));

        let tool = ToolDescriptor {
            name: "fm_synthetic_ping".into(),
            title: Some("Synthetic Ping".into()),
            description: "Synthetic P01 transport verification tool.".into(),
            input_schema,
            output_schema: Some(output_schema),
            read_only_hint: true,
            destructive_hint: false,
            idempotent_hint: true,
            open_world_hint: false,
        };

        Box::pin(async move {
            Ok(ToolListPage {
                tools: vec![tool],
                next_cursor: None,
            })
        })
    }

    fn call_tool<'a>(
        &'a self,
        _ctx: ToolCallContext,
        name: String,
        _arguments: Map<String, Value>,
    ) -> ToolServiceFuture<'a, ToolCallReply> {
        self.tool_calls.fetch_add(1, Ordering::SeqCst);
        let blocker = self.block_call_until.clone();
        let started = self.call_started.clone();
        let drop_counter = self.call_dropped.clone();
        let drop_notify = self.call_dropped_notify.clone();

        Box::pin(async move {
            let _guard = drop_counter.map(|count| DropCounter {
                count,
                notify: drop_notify,
            });
            if let Some(notify) = started {
                notify.notify_one();
            }
            if let Some(gate) = blocker {
                gate.notified().await;
            }
            if name != "fm_synthetic_ping" {
                return Err(ToolServiceError::ToolNotFound(name));
            }
            let structured = json!({ "ok": true });
            Ok(ToolCallReply {
                text_json: serde_json::to_string(&structured).expect("json serialize"),
                structured_content: structured,
                is_error: false,
            })
        })
    }
}

fn post_json_request(headers: &[(&str, &str)], body: &Value) -> Request<Full<Bytes>> {
    let raw = serde_json::to_vec(body).expect("serialize JSON-RPC body");
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::HOST, "127.0.0.1:3271")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    builder
        .body(Full::new(Bytes::from(raw)))
        .expect("build HTTP request")
}

async fn read_json_body(resp: http::Response<fullmag_mcp::McpBody>) -> (StatusCode, http::HeaderMap, Value) {
    let status = resp.status();
    let headers = resp.headers().clone();
    let collected = resp
        .into_body()
        .collect()
        .await
        .expect("collect response body")
        .to_bytes();
    let parsed: Value = serde_json::from_slice(&collected).unwrap_or_else(|err| {
        panic!(
            "expected application/json body for status {status}, err={err}, raw={}",
            String::from_utf8_lossy(&collected)
        )
    });
    (status, headers, parsed)
}

/// Parses either direct `application/json` or Streamable HTTP `text/event-stream`
/// (`data: <json>`) payloads emitted by legacy `2025-11-25` stateful sessions.
async fn read_streamable_json_body(
    resp: http::Response<fullmag_mcp::McpBody>,
) -> (StatusCode, http::HeaderMap, Value) {
    let status = resp.status();
    let headers = resp.headers().clone();
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let collected = resp
        .into_body()
        .collect()
        .await
        .expect("collect response body")
        .to_bytes();
    if content_type.starts_with("text/event-stream") {
        let text = String::from_utf8_lossy(&collected);
        let data_payload = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_else(|| {
                panic!("expected SSE data event for status {status}, raw={text}")
            });
        let parsed: Value = serde_json::from_str(data_payload).unwrap_or_else(|err| {
            panic!("invalid JSON in SSE data frame: err={err}, raw={data_payload}")
        });
        return (status, headers, parsed);
    }
    let parsed: Value = serde_json::from_slice(&collected).unwrap_or_else(|err| {
        panic!(
            "expected JSON body for status {status}, err={err}, raw={}",
            String::from_utf8_lossy(&collected)
        )
    });
    (status, headers, parsed)
}

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MCP_PROTOCOL_VERSION_2026_07_28,
        "io.modelcontextprotocol/clientInfo": {
            "name": "p01-test-client",
            "version": "1.0.0"
        },
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

/// Chunked/streaming body with unknown `size_hint` (`upper == None`) to verify
/// the 32 KiB limit is enforced while streaming, not just via Content-Length.
struct UnknownLengthStreamBody {
    chunks: Vec<Bytes>,
}

impl Body for UnknownLengthStreamBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if self.chunks.is_empty() {
            Poll::Ready(None)
        } else {
            let chunk = self.chunks.remove(0);
            Poll::Ready(Some(Ok(Frame::data(chunk))))
        }
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::SizeHint::default()
    }
}

#[tokio::test]
async fn discover_and_direct_list() {
    let fake = Arc::new(CountingFakeToolService::default());
    let svc = build_transport(WireProfile::Modern2026, fake.clone());

    // 1. server/discover succeeds statelessly without initialize or session header.
    let discover_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "server/discover"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": "disc-1",
            "method": "server/discover",
            "params": {
                "_meta": modern_meta()
            }
        }),
    );
    let (status, headers, discover_json) = read_json_body(
        svc.clone()
            .oneshot(discover_req)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "discover response: {discover_json}");
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert!(
        headers.get("mcp-session-id").is_none(),
        "2026-07-28 profile must not emit stateful Mcp-Session-Id"
    );
    assert_eq!(discover_json["jsonrpc"], "2.0");
    assert_eq!(discover_json["id"], "disc-1");
    let supported = discover_json["result"]["supportedVersions"]
        .as_array()
        .expect("discover must list supportedVersions");
    assert!(
        supported
            .iter()
            .any(|v| v.as_str() == Some(MCP_PROTOCOL_VERSION_2026_07_28)),
        "supportedVersions must include 2026-07-28: {discover_json}"
    );
    assert!(
        !supported
            .iter()
            .any(|v| v.as_str() == Some(MCP_PROTOCOL_VERSION_2025_11_25)),
        "Modern2026 profile must NOT advertise 2025-11-25: {discover_json}"
    );
    assert!(
        discover_json["result"]["capabilities"]["tools"].is_object(),
        "tools capability must be advertised"
    );
    assert!(
        discover_json["result"]["capabilities"].get("prompts").is_none(),
        "prompts must not be advertised"
    );
    assert!(
        discover_json["result"]["capabilities"].get("resources").is_none(),
        "resources must not be advertised"
    );

    // 2. Direct tools/list works WITHOUT prior initialize or session ID.
    let list_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {
                "_meta": modern_meta()
            }
        }),
    );
    let (status, headers, list_json) = read_json_body(
        svc.clone()
            .oneshot(list_req)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "tools/list response: {list_json}");
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert!(headers.get("mcp-session-id").is_none());
    assert_eq!(fake.list_calls.load(Ordering::SeqCst), 1);
    let tools = list_json["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "fm_synthetic_ping");

    // 3. Direct tools/call works with matching Mcp-Method and Mcp-Name headers.
    let call_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "fm_synthetic_ping"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "fm_synthetic_ping",
                "arguments": {},
                "_meta": modern_meta()
            }
        }),
    );
    let (status, _headers, call_json) = read_json_body(
        svc.oneshot(call_req)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "tools/call response: {call_json}");
    assert_eq!(fake.tool_calls.load(Ordering::SeqCst), 1);
    assert_eq!(call_json["result"]["structuredContent"], json!({ "ok": true }));
    assert_eq!(call_json["result"]["isError"], json!(false));
}

#[tokio::test]
async fn reject_header_mismatch_before_dispatch() {
    let fake = Arc::new(CountingFakeToolService::default());
    let svc = build_transport(WireProfile::Modern2026, fake.clone());

    // Case A: Mcp-Method disagrees with JSON-RPC body method.
    let bad_method = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "fm_synthetic_ping",
                "arguments": {},
                "_meta": modern_meta()
            }
        }),
    );
    let (status, headers, body) = read_json_body(
        svc.clone()
            .oneshot(bad_method)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(body["error"]["code"], JSONRPC_HEADER_MISMATCH_CODE);
    assert_eq!(fake.total_calls(), 0, "mismatched Mcp-Method must not dispatch");

    // Case B: Mcp-Name disagrees with tools/call params.name.
    let bad_name = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "wrong_tool_name"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "fm_synthetic_ping",
                "arguments": {},
                "_meta": modern_meta()
            }
        }),
    );
    let (status, _headers, body) = read_json_body(
        svc.clone()
            .oneshot(bad_name)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], JSONRPC_HEADER_MISMATCH_CODE);
    assert_eq!(fake.total_calls(), 0, "mismatched Mcp-Name must not dispatch");

    // Case C: Missing Mcp-Name on tools/call.
    let missing_name = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/call"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "fm_synthetic_ping",
                "arguments": {},
                "_meta": modern_meta()
            }
        }),
    );
    let (status, _headers, body) = read_json_body(
        svc.clone()
            .oneshot(missing_name)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], JSONRPC_HEADER_MISMATCH_CODE);
    assert_eq!(fake.total_calls(), 0, "missing Mcp-Name must not dispatch");

    // Case D: MCP-Protocol-Version header disagrees with _meta protocolVersion.
    let bad_version_header = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/list",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": MCP_PROTOCOL_VERSION_2025_11_25
                }
            }
        }),
    );
    let (status, _headers, body) = read_json_body(
        svc.clone()
            .oneshot(bad_version_header)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], JSONRPC_HEADER_MISMATCH_CODE);
    assert_eq!(
        fake.total_calls(),
        0,
        "mismatched MCP-Protocol-Version must not dispatch"
    );

    // Case E (R07): Missing _meta["io.modelcontextprotocol/protocolVersion"] in strict 2026 profile.
    let missing_meta_ver = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/list",
            "params": {}
        }),
    );
    let (status, _headers, body) = read_json_body(
        svc.clone()
            .oneshot(missing_meta_ver)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
    assert_eq!(body["error"]["code"], JSONRPC_HEADER_MISMATCH_CODE);
    assert_eq!(
        fake.total_calls(),
        0,
        "missing _meta protocolVersion must not dispatch in Modern2026"
    );

    // Case F (R07): Malformed percent-encoding in Mcp-Name rejected with -32020.
    for bad_pct in ["fm%ZZping", "fm_synthetic_ping%2"] {
        let bad_pct_req = post_json_request(
            &[
                ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
                ("Mcp-Method", "tools/call"),
                ("Mcp-Name", bad_pct),
            ],
            &json!({
                "jsonrpc": "2.0",
                "id": 15,
                "method": "tools/call",
                "params": {
                    "name": "fm_synthetic_ping",
                    "arguments": {},
                    "_meta": modern_meta()
                }
            }),
        );
        let (status, _headers, body) = read_json_body(
            svc.clone()
                .oneshot(bad_pct_req)
                .await
                .expect("infallible service"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "bad pct {bad_pct}: {body}");
        assert_eq!(body["error"]["code"], JSONRPC_HEADER_MISMATCH_CODE);
    }
    assert_eq!(fake.total_calls(), 0);

    // Case G (R07): Valid percent-encoded Mcp-Name is accepted per 2026-07-28 Streamable HTTP.
    assert_eq!(
        decode_percent_utf8("narz%C4%99dzie").expect("utf8 percent decode"),
        "narzędzie"
    );
    let encoded_name_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "fm%5Fsynthetic%5Fping"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 16,
            "method": "tools/call",
            "params": {
                "name": "fm_synthetic_ping",
                "arguments": {},
                "_meta": modern_meta()
            }
        }),
    );
    let (status, _headers, ok_body) = read_json_body(
        svc.oneshot(encoded_name_req)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "valid percent-encoded Mcp-Name must succeed: {ok_body}"
    );
    assert_eq!(ok_body["result"]["structuredContent"], json!({ "ok": true }));
    assert_eq!(fake.tool_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn legacy_handshake_is_explicit() {
    // 1. Modern2026 rejects legacy 2025-11-25 initialize & version requests with no silent downgrade.
    let modern_fake = Arc::new(CountingFakeToolService::default());
    let modern_svc = build_transport(WireProfile::Modern2026, modern_fake.clone());

    let unsupported_ver_req = post_json_request(
        &[
            ("MCP-Protocol-Version", "1999-01-01"),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/list",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "1999-01-01"
                }
            }
        }),
    );
    let (_status, _headers, body) = read_json_body(
        modern_svc
            .clone()
            .oneshot(unsupported_ver_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(
        body["error"]["code"], JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE,
        "unsupported version must return -32022: {body}"
    );
    let supported = body["error"]["data"]["supported"]
        .as_array()
        .expect("error.data.supported list required");
    assert_eq!(
        supported,
        &vec![json!(MCP_PROTOCOL_VERSION_2026_07_28)],
        "Modern2026 must advertise only 2026-07-28"
    );

    let legacy_init_0618 = post_json_request(
        &[],
        &json!({
            "jsonrpc": "2.0",
            "id": 22,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION_2025_06_18,
                "capabilities": {},
                "clientInfo": { "name": "codex-cli", "version": "0.180.0" }
            }
        }),
    );
    let (status_0618, _headers, body_0618) = read_json_body(
        modern_svc
            .clone()
            .oneshot(legacy_init_0618)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status_0618, StatusCode::BAD_REQUEST, "body: {body_0618}");
    assert_eq!(
        body_0618["error"]["code"],
        JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE
    );
    assert_eq!(
        body_0618["error"]["data"]["supported"],
        json!([MCP_PROTOCOL_VERSION_2026_07_28])
    );

    let legacy_init = post_json_request(
        &[],
        &json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION_2025_11_25,
                "capabilities": {},
                "clientInfo": { "name": "legacy-client", "version": "0.1.0" }
            }
        }),
    );
    let (status, _headers, body) = read_json_body(
        modern_svc
            .oneshot(legacy_init)
            .await
            .expect("infallible"),
    )
    .await;
    assert!(
        status.is_client_error() || body.get("error").is_some(),
        "Modern2026 must reject legacy 2025-11-25 initialize: status={status} body={body}"
    );
    assert_eq!(
        modern_fake.total_calls(),
        0,
        "rejected legacy handshake must never dispatch"
    );

    // 2. Dual2026AndLegacy2025 explicitly allows 2025-11-25 initialize + notifications/initialized + tools/list
    //    WITHOUT imposing 2026 routing header requirements on legacy requests.
    let dual_fake = Arc::new(CountingFakeToolService::default());
    let dual_svc = build_transport(WireProfile::Dual2026AndLegacy2025, dual_fake.clone());

    let init_req = post_json_request(
        &[],
        &json!({
            "jsonrpc": "2.0",
            "id": 30,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION_2025_11_25,
                "capabilities": {},
                "clientInfo": { "name": "legacy-client", "version": "0.1.0" }
            }
        }),
    );
    let (status, init_headers, init_body) = read_streamable_json_body(
        dual_svc
            .clone()
            .oneshot(init_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "dual initialize body: {init_body}");
    assert_eq!(
        init_body["result"]["protocolVersion"],
        MCP_PROTOCOL_VERSION_2025_11_25
    );
    let session_id = init_headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let mut notif_headers: Vec<(&str, &str)> =
        vec![("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2025_11_25)];
    if let Some(ref sid) = session_id {
        notif_headers.push(("Mcp-Session-Id", sid.as_str()));
    }
    let notif_req = post_json_request(
        &notif_headers,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    );
    let notif_resp = dual_svc
        .clone()
        .oneshot(notif_req)
        .await
        .expect("infallible");
    assert!(
        notif_resp.status() == StatusCode::ACCEPTED || notif_resp.status() == StatusCode::OK,
        "notifications/initialized should return 202/200, got {}",
        notif_resp.status()
    );

    let legacy_list_req = post_json_request(
        &notif_headers,
        &json!({
            "jsonrpc": "2.0",
            "id": 31,
            "method": "tools/list",
            "params": {}
        }),
    );
    let (status, _headers, list_body) = read_streamable_json_body(
        dual_svc
            .clone()
            .oneshot(legacy_list_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "legacy tools/list: {list_body}");
    assert_eq!(dual_fake.list_calls.load(Ordering::SeqCst), 1);
    assert_eq!(list_body["result"]["tools"][0]["name"], "fm_synthetic_ping");

    // 3. Even under Dual2026AndLegacy2025, a 2026-07-28 header mismatch still fails with -32020 (no downgrade).
    let bad_2026 = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "server/discover"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 32,
            "method": "tools/list",
            "params": {
                "_meta": modern_meta()
            }
        }),
    );
    let (status, _headers, bad_body) = read_json_body(
        dual_svc
            .clone()
            .oneshot(bad_2026)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {bad_body}");
    assert_eq!(bad_body["error"]["code"], JSONRPC_HEADER_MISMATCH_CODE);
    assert_eq!(dual_fake.list_calls.load(Ordering::SeqCst), 1);

    // 4. R07: Conflicting version declarations on `initialize` in dual mode fail with exact -32020,
    //    while consistent unsupported versions fail with exact -32022.
    let init_header_conflict = post_json_request(
        &[("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28)],
        &json!({
            "jsonrpc": "2.0",
            "id": 33,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION_2025_11_25,
                "capabilities": {},
                "clientInfo": { "name": "conflicting-client", "version": "0.1.0" }
            }
        }),
    );
    let (status, _headers, conflict_body) = read_json_body(
        dual_svc
            .clone()
            .oneshot(init_header_conflict)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {conflict_body}");
    assert_eq!(conflict_body["error"]["code"], JSONRPC_HEADER_MISMATCH_CODE);

    let init_meta_conflict = post_json_request(
        &[],
        &json!({
            "jsonrpc": "2.0",
            "id": 34,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION_2025_11_25,
                "capabilities": {},
                "clientInfo": { "name": "conflicting-client", "version": "0.1.0" },
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": MCP_PROTOCOL_VERSION_2026_07_28
                }
            }
        }),
    );
    let (status, _headers, meta_conflict_body) = read_json_body(
        dual_svc
            .clone()
            .oneshot(init_meta_conflict)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {meta_conflict_body}");
    assert_eq!(
        meta_conflict_body["error"]["code"],
        JSONRPC_HEADER_MISMATCH_CODE
    );

    let init_unsupported = post_json_request(
        &[],
        &json!({
            "jsonrpc": "2.0",
            "id": 35,
            "method": "initialize",
            "params": {
                "protocolVersion": "1999-01-01",
                "capabilities": {},
                "clientInfo": { "name": "old-client", "version": "0.1.0" }
            }
        }),
    );
    let (status, _headers, unsupported_body) = read_json_body(
        dual_svc
            .oneshot(init_unsupported)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {unsupported_body}");
    assert_eq!(
        unsupported_body["error"]["code"],
        JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE
    );
    assert_eq!(
        unsupported_body["error"]["data"]["supported"],
        json!([
            MCP_PROTOCOL_VERSION_2026_07_28,
            MCP_PROTOCOL_VERSION_2025_11_25,
            MCP_PROTOCOL_VERSION_2025_06_18
        ])
    );

    // 5. Dual2026AndLegacy2025 explicitly negotiates 2025-06-18 (codex-cli 0.180.0):
    //    initialize -> notifications/initialized -> tools/list -> tools/call.
    let dual_0618_fake = Arc::new(CountingFakeToolService::default());
    let dual_0618_svc = build_transport(WireProfile::Dual2026AndLegacy2025, dual_0618_fake.clone());
    let init_0618_req = post_json_request(
        &[],
        &json!({
            "jsonrpc": "2.0",
            "id": 40,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION_2025_06_18,
                "capabilities": {},
                "clientInfo": { "name": "codex-cli", "version": "0.180.0" }
            }
        }),
    );
    let (status, init_headers, init_body) = read_streamable_json_body(
        dual_0618_svc
            .clone()
            .oneshot(init_0618_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "2025-06-18 init: {init_body}");
    assert_eq!(
        init_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        init_body["result"]["protocolVersion"],
        MCP_PROTOCOL_VERSION_2025_06_18
    );
    let sid_0618 = init_headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let mut hdrs_0618: Vec<(&str, &str)> =
        vec![("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2025_06_18)];
    if let Some(ref sid) = sid_0618 {
        hdrs_0618.push(("Mcp-Session-Id", sid.as_str()));
    }
    let notif_0618 = post_json_request(
        &hdrs_0618,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    );
    let notif_0618_resp = dual_0618_svc
        .clone()
        .oneshot(notif_0618)
        .await
        .expect("infallible");
    assert!(
        notif_0618_resp.status() == StatusCode::ACCEPTED
            || notif_0618_resp.status() == StatusCode::OK
    );

    let list_0618 = post_json_request(
        &hdrs_0618,
        &json!({
            "jsonrpc": "2.0",
            "id": 41,
            "method": "tools/list",
            "params": {}
        }),
    );
    let (status, _h, list_0618_body) = read_streamable_json_body(
        dual_0618_svc
            .clone()
            .oneshot(list_0618)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "2025-06-18 tools/list: {list_0618_body}");
    assert_eq!(
        list_0618_body["result"]["tools"][0]["name"],
        "fm_synthetic_ping"
    );

    let call_0618 = post_json_request(
        &hdrs_0618,
        &json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "tools/call",
            "params": {
                "name": "fm_synthetic_ping",
                "arguments": {}
            }
        }),
    );
    let (status, _h, call_0618_body) = read_streamable_json_body(
        dual_0618_svc
            .oneshot(call_0618)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "2025-06-18 tools/call: {call_0618_body}");
    assert_eq!(
        call_0618_body["result"]["structuredContent"],
        json!({ "ok": true })
    );
    assert_eq!(dual_0618_fake.list_calls.load(Ordering::SeqCst), 1);
    assert_eq!(dual_0618_fake.tool_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn enforces_body_size_compression_method_and_single_rpc() {
    let fake = Arc::new(CountingFakeToolService::default());
    let svc = build_transport(WireProfile::Modern2026, fake.clone());

    // 1. Authenticated GET -> 405 Method Not Allowed with Allow: POST.
    let get_req = Request::builder()
        .method(Method::GET)
        .uri("/v2/mcp")
        .header(header::ACCEPT, "text/event-stream")
        .body(Full::new(Bytes::new()))
        .expect("build GET");
    let get_resp = svc.clone().oneshot(get_req).await.expect("infallible");
    assert_eq!(get_resp.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        get_resp
            .headers()
            .get(header::ALLOW)
            .and_then(|v| v.to_str().ok()),
        Some("POST")
    );
    assert_eq!(
        get_resp
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // 2. Compressed request body -> 415 Unsupported Media Type.
    let gzip_req = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::CONTENT_ENCODING, "gzip")
        .body(Full::new(Bytes::from_static(b"{}")))
        .expect("build gzip POST");
    let gzip_resp = svc.clone().oneshot(gzip_req).await.expect("infallible");
    assert_eq!(gzip_resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // 3. Streaming body with unknown Content-Length exceeding 32 KiB -> 413 Payload Too Large.
    let stream_body = UnknownLengthStreamBody {
        chunks: vec![
            Bytes::from(vec![b'a'; MAX_REQUEST_BODY_BYTES / 2]),
            Bytes::from(vec![b'b'; (MAX_REQUEST_BODY_BYTES / 2) + 1]),
        ],
    };
    let huge_req = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28)
        .header("Mcp-Method", "tools/list")
        .body(stream_body)
        .expect("build streaming POST");
    let huge_resp = svc.clone().oneshot(huge_req).await.expect("infallible");
    assert_eq!(huge_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 4. JSON-RPC batch array rejected (single JSON-RPC message only).
    let batch_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!([
            { "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": modern_meta() } }
        ]),
    );
    let (status, _headers, batch_body) = read_json_body(
        svc.clone()
            .oneshot(batch_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "batch body: {batch_body}");
    assert!(batch_body.get("error").is_some());

    // 5. Malformed JSON -> JSON-RPC parse error (-32700).
    let bad_json_req = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28)
        .header("Mcp-Method", "tools/list")
        .body(Full::new(Bytes::from_static(b"{not-valid-json")))
        .expect("build bad json");
    let (status, _headers, parse_body) = read_json_body(
        svc.clone().oneshot(bad_json_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "parse body: {parse_body}");
    assert_eq!(parse_body["error"]["code"], -32700);

    // 6. Foreign Host rejected before dispatch (DNS rebinding defense in depth).
    let foreign_host_req = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::HOST, "evil.example:3271")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28)
        .header("Mcp-Method", "tools/list")
        .body(Full::new(Bytes::from(
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": "evil-host-1",
                "method": "tools/list",
                "params": { "_meta": modern_meta() }
            }))
            .expect("serialize"),
        )))
        .expect("build foreign host request");
    let foreign_host_resp = svc.oneshot(foreign_host_req).await.expect("infallible");
    assert!(
        foreign_host_resp.status().is_client_error(),
        "foreign Host must be rejected, got {}",
        foreign_host_resp.status()
    );
    assert_eq!(fake.total_calls(), 0);
}

#[tokio::test]
async fn client_disconnect_drops_inflight_future_cleanly() {
    let gate = Arc::new(Notify::new());
    let started = Arc::new(Notify::new());
    let dropped = Arc::new(AtomicUsize::new(0));
    let dropped_notify = Arc::new(Notify::new());
    let fake = Arc::new(CountingFakeToolService {
        list_calls: AtomicUsize::new(0),
        tool_calls: AtomicUsize::new(0),
        block_call_until: Some(gate),
        call_started: Some(started.clone()),
        call_dropped: Some(dropped.clone()),
        call_dropped_notify: Some(dropped_notify.clone()),
    });
    let svc = build_transport(WireProfile::Modern2026, fake.clone());

    let req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "fm_synthetic_ping"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": "cancel-1",
            "method": "tools/call",
            "params": {
                "name": "fm_synthetic_ping",
                "arguments": {},
                "_meta": modern_meta()
            }
        }),
    );

    let handle = tokio::spawn(async move {
        let _ = svc.oneshot(req).await;
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
        .await
        .expect("tool call must start before disconnect");
    handle.abort();
    let _ = handle.await;

    if dropped.load(Ordering::SeqCst) == 0 {
        tokio::time::timeout(std::time::Duration::from_secs(2), dropped_notify.notified())
            .await
            .expect("in-flight tool future must drop cleanly on client disconnect");
    }
    assert_eq!(fake.tool_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        1,
        "in-flight tool future must drop cleanly on client disconnect"
    );
}

#[tokio::test]
async fn mounts_cleanly_on_axum_07_exact_route_service() {
    let fake = Arc::new(CountingFakeToolService::default());
    let mcp = build_transport(WireProfile::Modern2026, fake.clone());
    let router: axum::Router = axum::Router::new().route_service("/v2/mcp", mcp);

    let req = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::HOST, "127.0.0.1:3271")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28)
        .header("Mcp-Method", "tools/list")
        .body(axum::body::Body::from(
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": "axum-1",
                "method": "tools/list",
                "params": { "_meta": modern_meta() }
            }))
            .expect("serialize"),
        ))
        .expect("build axum request");

    let resp = router.clone().oneshot(req).await.expect("infallible router");
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(fake.list_calls.load(Ordering::SeqCst), 1);

    // Exact route check: /v2/mcp/extra must NOT match route_service("/v2/mcp", ...).
    let sub_req = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp/extra")
        .body(axum::body::Body::empty())
        .expect("build sub-path request");
    let sub_resp = router.oneshot(sub_req).await.expect("infallible router");
    assert_eq!(sub_resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn accepts_exact_32768_byte_request_and_rejects_32769() {
    let fake = Arc::new(CountingFakeToolService::default());
    let svc = build_transport(WireProfile::Modern2026, fake.clone());

    let base = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "exact-32k",
        "method": "tools/list",
        "params": { "_meta": modern_meta() }
    }))
    .expect("serialize");
    assert!(base.len() < MAX_REQUEST_BODY_BYTES);

    let mut exact_32768 = base.clone();
    exact_32768.resize(MAX_REQUEST_BODY_BYTES, b' ');
    assert_eq!(exact_32768.len(), 32_768);

    let ok_req = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::HOST, "127.0.0.1:3271")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28)
        .header("Mcp-Method", "tools/list")
        .body(Full::new(Bytes::from(exact_32768)))
        .expect("build exact 32768 request");
    let (status, _headers, ok_body) = read_json_body(
        svc.clone()
            .oneshot(ok_req)
            .await
            .expect("infallible service"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "exact 32 768 B request must be accepted: {ok_body}"
    );
    assert_eq!(fake.list_calls.load(Ordering::SeqCst), 1);

    let mut over_32769 = base;
    over_32769.resize(MAX_REQUEST_BODY_BYTES + 1, b' ');
    assert_eq!(over_32769.len(), 32_769);

    let too_big_req = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::HOST, "127.0.0.1:3271")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28)
        .header("Mcp-Method", "tools/list")
        .body(Full::new(Bytes::from(over_32769)))
        .expect("build 32769 request");
    let too_big_resp = svc.oneshot(too_big_req).await.expect("infallible service");
    assert_eq!(too_big_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(fake.list_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn maps_unauthorized_and_forbidden_to_http_401_and_403() {
    struct RejectingToolService {
        error: ToolServiceError,
    }

    impl ToolService for RejectingToolService {
        fn list_tools<'a>(
            &'a self,
            _ctx: ToolCallContext,
            _cursor: Option<String>,
        ) -> ToolServiceFuture<'a, ToolListPage> {
            let err = self.error.clone();
            Box::pin(async move { Err(err) })
        }

        fn call_tool<'a>(
            &'a self,
            _ctx: ToolCallContext,
            _name: String,
            _arguments: Map<String, Value>,
        ) -> ToolServiceFuture<'a, ToolCallReply> {
            let err = self.error.clone();
            Box::pin(async move { Err(err) })
        }
    }

    let unauth_svc = build_transport(
        WireProfile::Modern2026,
        Arc::new(RejectingToolService {
            error: ToolServiceError::Unauthorized("grant revoked".into()),
        }),
    );
    let list_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": "u-1",
            "method": "tools/list",
            "params": { "_meta": modern_meta() }
        }),
    );
    let (status, headers, body) = read_json_body(
        unauth_svc
            .clone()
            .oneshot(list_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");
    assert!(headers.get(header::WWW_AUTHENTICATE).is_some());
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(body, json!({ "error": "unauthorized" }));

    let call_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "fm_get_session"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": "u-2",
            "method": "tools/call",
            "params": {
                "name": "fm_get_session",
                "arguments": {},
                "_meta": modern_meta()
            }
        }),
    );
    let (status, _headers, body) = read_json_body(
        unauth_svc.oneshot(call_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");
    assert_eq!(body, json!({ "error": "unauthorized" }));

    let forbid_svc = build_transport(
        WireProfile::Modern2026,
        Arc::new(RejectingToolService {
            error: ToolServiceError::Forbidden("missing permission".into()),
        }),
    );
    let forbid_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "fm_get_model"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": "f-1",
            "method": "tools/call",
            "params": {
                "name": "fm_get_model",
                "arguments": {},
                "_meta": modern_meta()
            }
        }),
    );
    let (status, headers, body) = read_json_body(
        forbid_svc.oneshot(forbid_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(body, json!({ "error": "forbidden" }));
}

#[tokio::test]
async fn enforces_actual_http_response_64kib_cap() {
    struct OversizedRawToolService;

    impl ToolService for OversizedRawToolService {
        fn list_tools<'a>(
            &'a self,
            _ctx: ToolCallContext,
            _cursor: Option<String>,
        ) -> ToolServiceFuture<'a, ToolListPage> {
            let mut input_schema = Map::new();
            input_schema.insert("type".into(), json!("object"));
            input_schema.insert("additionalProperties".into(), json!(false));
            let huge_tool = ToolDescriptor {
                name: "fm_huge".into(),
                title: Some("Huge".into()),
                description: "d".repeat(MAX_RESPONSE_WIRE_BYTES + 1024),
                input_schema,
                output_schema: None,
                read_only_hint: true,
                destructive_hint: false,
                idempotent_hint: true,
                open_world_hint: false,
            };
            Box::pin(async move {
                Ok(ToolListPage {
                    tools: vec![huge_tool],
                    next_cursor: None,
                })
            })
        }

        fn call_tool<'a>(
            &'a self,
            _ctx: ToolCallContext,
            _name: String,
            _arguments: Map<String, Value>,
        ) -> ToolServiceFuture<'a, ToolCallReply> {
            let huge = json!({ "blob": "x".repeat(MAX_RESPONSE_WIRE_BYTES) });
            let text_json = serde_json::to_string(&huge).expect("serialize");
            Box::pin(async move {
                Ok(ToolCallReply {
                    text_json,
                    structured_content: huge,
                    is_error: false,
                })
            })
        }
    }

    let svc = build_transport(WireProfile::Modern2026, Arc::new(OversizedRawToolService));

    // Oversized tools/call response from rmcp must be blocked before emitting a single byte
    // and converted into a valid bounded JSON-RPC error response <= 65 536 B.
    let call_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "fm_huge"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": "cap-call-1",
            "method": "tools/call",
            "params": {
                "name": "fm_huge",
                "arguments": {},
                "_meta": modern_meta()
            }
        }),
    );
    let resp = svc.clone().oneshot(call_req).await.expect("infallible");
    let raw = resp
        .into_body()
        .collect()
        .await
        .expect("collect")
        .to_bytes();
    assert!(
        raw.len() <= MAX_RESPONSE_WIRE_BYTES,
        "actual HTTP body {} exceeded 64 KiB cap",
        raw.len()
    );
    let parsed: Value = serde_json::from_slice(&raw).expect("overflow response must be valid JSON");
    assert_eq!(parsed["id"], "cap-call-1");
    assert_eq!(parsed["error"]["data"]["code"], "result_too_large");

    // Oversized tools/list response from rmcp must likewise never exceed 65 536 B.
    let list_req = post_json_request(
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": "cap-list-1",
            "method": "tools/list",
            "params": { "_meta": modern_meta() }
        }),
    );
    let list_resp = svc.oneshot(list_req).await.expect("infallible");
    let list_raw = list_resp
        .into_body()
        .collect()
        .await
        .expect("collect")
        .to_bytes();
    assert!(
        list_raw.len() <= MAX_RESPONSE_WIRE_BYTES,
        "actual HTTP tools/list body {} exceeded 64 KiB cap",
        list_raw.len()
    );
    let list_parsed: Value =
        serde_json::from_slice(&list_raw).expect("overflow tools/list must be valid JSON");
    assert_eq!(list_parsed["id"], "cap-list-1");
    assert_eq!(list_parsed["error"]["data"]["code"], "result_too_large");
}

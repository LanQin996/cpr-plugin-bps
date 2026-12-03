//! 受管 BPS 出站，HTTP/SSE 与 WebSocket 共用响应转换和连接回收

use crate::{
    Config, MAX_EVENT_BYTES, auth,
    config::{RESPONSES_PATH, Transport, invalid},
    events::{Events, failure_event},
    protocol::{self, Prepared, ReplayCache},
    sse::SseStream,
};
use gateway_plugin_sdk::{
    ErrorCode, PluginFault,
    call::{
        model::facts::ResponseObservation,
        upstream_adapter::{
            BuiltinProvider, UpstreamAdapterEvent, UpstreamAdapterRequest, UpstreamHttpRequest,
            UpstreamWebSocketRequest, WebSocketMessageKind,
        },
    },
    client::{
        Empty, HostClient, HostHttpBody, PullResponseFuture, PullResponseStream, ResponseStream,
        TypedCall, TypedReply, UpstreamWebSocket, UpstreamWebSocketUpgrade,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

pub async fn execute(
    config: &Config,
    replay: Arc<Mutex<ReplayCache>>,
    call: TypedCall<UpstreamAdapterRequest>,
) -> Result<TypedReply<Empty>, PluginFault> {
    let declaration = config
        .registration()
        .adapters
        .into_iter()
        .find(|adapter| adapter.id == call.request.adapter_id)
        .ok_or_else(|| invalid("Unknown BPS adapter."))?;
    let account = config
        .accounts
        .iter()
        .find(|account| account.account_id == call.request.account_id)
        .ok_or_else(|| invalid("Unknown BPS adapter."))?;
    if !declaration.account_ids.contains(&call.request.account_id)
        || call.request.provider != BuiltinProvider::OpenAi
        || call.request.protocol != "openai"
        || !account.models.contains(&call.request.upstream_model)
    {
        return Err(invalid(
            "BPS account, provider or model does not match the adapter configuration.",
        ));
    }
    if call.request.continuation.is_some() {
        return Err(invalid(
            "BPS requires expanded history instead of native continuation.",
        ));
    }
    let (credentials, version) =
        if account.credential_source == crate::config::CredentialSource::Host {
            auth::host_credentials(
                &call.host,
                &account.account_id,
                call.request.credential_revision,
            )
            .await?
        } else {
            auth::credentials(&call.host, &account.account_id).await?
        };
    let session = call
        .request
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("session_id"))
        .and_then(|(_, value)| std::str::from_utf8(value).ok())
        .unwrap_or("");
    // 状态删除后版本可能从头计数，另绑定 Token 摘要避免跨重新登录复用历史
    let token_identity = Sha256::digest(credentials.access_token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let scope = json!([
        call.request.client_key_id,
        account.account_id,
        call.request.credential_revision,
        version,
        token_identity,
        session
    ])
    .to_string();
    let prepared = protocol::prepare(&call.payload, &call.request.upstream_model, &scope, replay)?;
    let profile = client_profile();
    let headers = bps_headers(&credentials, &profile);
    match config.transport {
        Transport::WebSocket => open_websocket(&call.host, prepared, headers, profile).await,
        Transport::HttpSse => open_http_sse(&call.host, prepared, headers).await,
    }
}

pub(crate) fn bps_headers(
    credentials: &auth::Credentials,
    profile: &Value,
) -> Vec<(String, Vec<u8>)> {
    let mut headers = vec![
        (
            "authorization".into(),
            format!("Bearer {}", credentials.access_token).into_bytes(),
        ),
        (
            "chatgpt-account-id".into(),
            credentials.account_id.as_bytes().to_vec(),
        ),
        (
            "x-openai-account-id".into(),
            credentials.account_id.as_bytes().to_vec(),
        ),
        ("x-basispoints-auth-mode".into(), b"chatgpt".to_vec()),
        ("origin".into(), b"https://bps.openai.com".to_vec()),
        ("user-agent".into(), b"Mozilla/5.0".to_vec()),
    ];
    headers.extend(
        profile
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.clone(), value.as_str().unwrap().as_bytes().to_vec())),
    );
    headers
}

async fn open_websocket(
    host: &HostClient,
    mut prepared: Prepared,
    mut headers: Vec<(String, Vec<u8>)>,
    profile: Value,
) -> Result<TypedReply<Empty>, PluginFault> {
    let request_id = Uuid::new_v4().to_string();
    prepared.body["type"] = json!("response.create");
    prepared.body["basispoints_request_id"] = json!(request_id);
    prepared.body["basispoints_resume_token"] =
        json!(format!("resume_{}", Uuid::new_v4().simple()));
    let body = encode_request(&prepared)?;
    // 宿主生成并校验 Sec-WebSocket-* 握手头。
    headers.push(("accept".into(), b"*/*".to_vec()));
    let upgrade = host
        .upstream_websocket(UpstreamWebSocketRequest {
            path: RESPONSES_PATH.into(),
            headers,
            query: vec![
                ("bps_client_info".into(), profile.to_string()),
                ("bps_auth_mode".into(), "chatgpt".into()),
                ("bps_ws_affinity".into(), request_id),
                (
                    "bps_control_frames".into(),
                    "upstream_sent,heartbeat".into(),
                ),
            ],
        })
        .await?;
    let (connection, http_version, headers) = match upgrade {
        UpstreamWebSocketUpgrade::Connected {
            connection,
            http_version,
            headers,
        } => (connection, http_version, headers),
        UpstreamWebSocketUpgrade::Rejected {
            status,
            http_version,
            headers,
            body,
            ..
        } => return rejected("websocket", http_version, status, &headers, &body),
    };
    if let Err(error) = connection.send(WebSocketMessageKind::Text, body).await {
        let _ = connection.close().await;
        return Err(error);
    }
    Ok(stream(
        Connection::WebSocket(connection),
        prepared,
        observation("websocket", http_version, 101, &headers),
    ))
}

async fn open_http_sse(
    host: &HostClient,
    prepared: Prepared,
    mut headers: Vec<(String, Vec<u8>)>,
) -> Result<TypedReply<Empty>, PluginFault> {
    headers.push(("content-type".into(), b"application/json".to_vec()));
    headers.push(("accept".into(), b"text/event-stream".to_vec()));
    let mut response = host
        .upstream_http(
            UpstreamHttpRequest {
                method: "POST".into(),
                path: RESPONSES_PATH.into(),
                headers,
                query: vec![],
            },
            encode_request(&prepared)?,
        )
        .await?;
    if !(200..300).contains(&response.status) {
        let body = read_rejection(&mut response.body).await;
        return rejected(
            "http_sse",
            response.http_version,
            response.status,
            &response.headers,
            &body,
        );
    }
    let observation = observation(
        "http_sse",
        response.http_version,
        response.status,
        &response.headers,
    );
    if !header(&response.headers, "content-type")
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream"))
    {
        let _ = response.body.close().await;
        return single_failure(
            failure_event(
                &json!({"code":"basispoints_protocol_error","message":"BPS HTTP did not return text/event-stream."}),
                None,
                None,
                None,
            ),
            observation,
        );
    }
    Ok(stream(
        Connection::HttpSse(SseStream::new(response.body)),
        prepared,
        observation,
    ))
}

pub(crate) async fn read_rejection(body: &mut HostHttpBody) -> Vec<u8> {
    let collected = tokio::time::timeout(Duration::from_secs(5), async {
        let mut bytes = Vec::new();
        while let Some(chunk) = body.read().await? {
            if bytes.len() + chunk.len() > 64 * 1024 {
                return Ok::<_, PluginFault>(vec![]);
            }
            bytes.extend(chunk);
        }
        Ok(bytes)
    })
    .await;
    let _ = body.close().await;
    collected.ok().and_then(Result::ok).unwrap_or_default()
}

fn rejected(
    transport: &str,
    version: String,
    status: u16,
    headers: &[(String, Vec<u8>)],
    body: &[u8],
) -> Result<TypedReply<Empty>, PluginFault> {
    let doc: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let mut error = doc
        .get("error")
        .or_else(|| doc.get("detail"))
        .unwrap_or(&doc)
        .clone();
    if let Some(message) = error.as_str() {
        error = json!({"message":message});
    }
    let retry = header(headers, "retry-after")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|v| v.saturating_mul(1000).min(86_400_000));
    single_failure(
        failure_event(&error, Some(status), retry, None),
        observation(transport, version, status, headers),
    )
}

fn single_failure(
    mut event: UpstreamAdapterEvent,
    observation: ResponseObservation,
) -> Result<TypedReply<Empty>, PluginFault> {
    event.observation = Some(observation);
    Ok(TypedReply::new(Empty {}).with_stream(ResponseStream::from_chunks(vec![encode(event)?])))
}

fn stream(
    connection: Connection,
    prepared: Prepared,
    observation: ResponseObservation,
) -> TypedReply<Empty> {
    // 先返回冷流，长推理不占用初始 RPC 的建立预算。
    let events = Events::new(prepared.streaming);
    TypedReply::new(Empty {}).with_stream(ResponseStream::pull(Box::new(NativeStream {
        connection,
        prepared,
        events,
        pending: VecDeque::new(),
        observation: Some(observation),
        ended: false,
    })))
}

fn encode_request(prepared: &Prepared) -> Result<Vec<u8>, PluginFault> {
    serde_json::to_vec(&prepared.body).map_err(|_| invalid("Could not encode BPS request."))
}

fn header<'a>(headers: &'a [(String, Vec<u8>)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| std::str::from_utf8(value).ok())
}
fn observation(
    transport: &str,
    version: String,
    status: u16,
    headers: &[(String, Vec<u8>)],
) -> ResponseObservation {
    let mut value = ResponseObservation::new(transport);
    value.http_version = Some(version);
    value.status_code = Some(status);
    value.request_id = header(headers, "x-request-id").map(str::to_owned);
    value
}

pub fn client_profile() -> Value {
    let platform = if cfg!(target_os = "macos") {
        "Mac"
    } else {
        "PC"
    };
    json!({
        "X-Openai-Internal-Basispoints-Client-Product":"basispoints-excel-plugin",
        "X-Openai-Internal-Basispoints-Client-Platform":"excel",
        "X-Openai-Internal-Basispoints-Client-Agent-Profile":"excel",
        "X-Openai-Internal-Basispoints-Client-Editor":"excel",
        "X-Openai-Internal-Basispoints-Client-Host":"office",
        "X-Openai-Internal-Basispoints-Client-Runtime":"desktop",
        "X-Openai-Internal-Basispoints-Client-Platform-Class":platform,
        "X-Openai-Internal-Basispoints-Office-Host":"Excel",
        "X-Openai-Internal-Basispoints-Office-Platform":platform,
        "X-Openai-Internal-Basispoints-Browser-Name":"unknown"
    })
}

enum Connection {
    WebSocket(UpstreamWebSocket),
    HttpSse(SseStream),
}

impl Connection {
    async fn read(&mut self) -> Result<Value, PluginFault> {
        match self {
            Self::HttpSse(stream) => stream.read().await?.ok_or_else(|| {
                PluginFault::new(
                    ErrorCode::Upstream,
                    "BPS HTTP/SSE closed without a terminal event.",
                )
            }),
            Self::WebSocket(socket) => {
                let message = tokio::time::timeout(Duration::from_secs(120), socket.read())
                    .await
                    .map_err(|_| {
                        PluginFault::new(
                            ErrorCode::Timeout,
                            "BPS WebSocket was idle for 120 seconds.",
                        )
                    })??;
                let (kind, raw) = message.ok_or_else(|| {
                    invalid("BPS WebSocket closed without a terminal event. The request was not replayed.")
                })?;
                if kind != WebSocketMessageKind::Text || raw.len() > MAX_EVENT_BYTES {
                    return Err(invalid(
                        "BPS WebSocket event is invalid or exceeds its size limit.",
                    ));
                }
                serde_json::from_slice(&raw)
                    .map_err(|_| invalid("BPS sent invalid WebSocket JSON."))
            }
        }
    }

    async fn close(&mut self) -> Result<(), PluginFault> {
        match self {
            Self::WebSocket(socket) => socket.close().await,
            Self::HttpSse(stream) => stream.close().await,
        }
    }
}

struct NativeStream {
    connection: Connection,
    prepared: Prepared,
    events: Events,
    pending: VecDeque<Value>,
    observation: Option<ResponseObservation>,
    ended: bool,
}
impl NativeStream {
    async fn pull(&mut self) -> Result<Option<Vec<u8>>, PluginFault> {
        if self.ended {
            return Ok(None);
        }
        loop {
            if let Some(data) = self.pending.pop_front() {
                if let Some(mut event) = self.events.convert(data)? {
                    event.observation = self.observation.take();
                    if self.events.terminal() {
                        self.connection.close().await?;
                        self.ended = true;
                    }
                    return Ok(Some(encode(event)?));
                }
            } else {
                let data = self.connection.read().await?;
                // 先检查响应身份，再释放由终态重建的客户端工具事件
                self.events.check_identity(&data)?;
                self.pending.extend(self.prepared.transform(data)?);
            }
        }
    }
}
impl PullResponseStream for NativeStream {
    fn next(&mut self) -> PullResponseFuture<'_> {
        Box::pin(async move {
            match self.pull().await {
                Ok(value) => value.map(Ok),
                Err(error) => {
                    self.ended = true;
                    let _ = self.connection.close().await;
                    Some(Err(error))
                }
            }
        })
    }
}
fn encode(event: UpstreamAdapterEvent) -> Result<Vec<u8>, PluginFault> {
    event
        .encode()
        .map_err(|_| invalid("BPS event exceeds the host event budget."))
}

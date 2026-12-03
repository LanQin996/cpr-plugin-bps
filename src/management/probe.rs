//! 单账号管理诊断。使用账号绑定的 HTTP 出口，不经过 Key 选号、不回退或重试。
use super::{Config, publication};
use crate::{
    adapter::{bps_headers, client_profile, read_rejection},
    auth,
    config::{Account, BPS_BASE, CredentialSource, RESPONSES_PATH, invalid},
    events::Events,
    protocol::{self, Prepared},
    sse::SseStream,
};
use gateway_plugin_sdk::{
    ErrorCode, PluginFault,
    call::{
        host::{self, AccountHttpRequest, AuthGetRequest, AuthRuntimeAccount, HttpRequest},
        management::ManagementRequest,
    },
    client::TypedCall,
};
use serde_json::{Value, json};

fn prepare(account: &Account, body: &Value) -> Result<Prepared, PluginFault> {
    let model = body["model"]
        .as_str()
        .filter(|m| account.models.iter().any(|allowed| allowed == m))
        .ok_or_else(|| invalid("请选择该账号已配置的模型"))?;
    let input = body["input"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 2000)
        .ok_or_else(|| invalid("测试消息须为 1 到 2000 个字符"))?;
    let mut source = json!({"model":model,"input":input,"stream":false});
    if let Some(effort) = body.get("effort") {
        let value = effort.as_str().ok_or_else(|| invalid("推理强度无效"))?;
        if !(matches!(value, "low" | "medium" | "high" | "xhigh")
            || value == "max" && protocol::supports_max_effort(model))
        {
            return Err(invalid("该模型不支持所选推理强度"));
        }
        source["reasoning"] = json!({"effort":value});
    }
    let mut prepared = protocol::prepare(
        source.to_string().as_bytes(),
        model,
        &uuid::Uuid::new_v4().to_string(),
        Default::default(),
    )?;
    if body.get("effort").is_none() {
        prepared
            .body
            .as_object_mut()
            .unwrap()
            .remove("reasoning_effort");
    }
    Ok(prepared)
}

pub(super) async fn run(
    config: &Config,
    call: &TypedCall<ManagementRequest>,
    body: &Value,
) -> Result<Value, PluginFault> {
    publication::require_admin(call)?;
    let account = config
        .accounts
        .iter()
        .find(|a| Some(a.account_id.as_str()) == body["accountId"].as_str())
        .ok_or_else(|| invalid("该账号不属于当前 BPS 配置"))?;
    let mut prepared = prepare(account, body)?;
    let runtime: AuthRuntimeAccount = auth::payload(
        &call.host,
        host::AUTH_GET_RUNTIME,
        AuthGetRequest {
            account_id: account.account_id.clone(),
        },
    )
    .await?;
    let kind = if account.credential_source == CredentialSource::Host {
        "oauth"
    } else {
        "api_key"
    };
    if !runtime.enabled
        || runtime.account_id != account.account_id
        || runtime.provider_id != "openai"
        || runtime.authentication_kind != kind
    {
        return Err(invalid("宿主账号不可用或认证方式已改变"));
    }
    let (credentials, _) = if account.credential_source == CredentialSource::Host {
        auth::host_credentials(&call.host, &account.account_id, runtime.credential_revision).await?
    } else {
        auth::credentials(&call.host, &account.account_id).await?
    };
    let mut headers = bps_headers(&credentials, &client_profile());
    headers.push(("accept".into(), b"text/event-stream".to_vec()));
    headers.push(("content-type".into(), b"application/json".to_vec()));
    let mut response = call
        .host
        .account_http(
            AccountHttpRequest {
                account_id: account.account_id.clone(),
                credential_revision: runtime.credential_revision,
                request: HttpRequest {
                    method: "POST".into(),
                    url: format!("{BPS_BASE}{RESPONSES_PATH}"),
                    headers,
                },
            },
            prepared.body.to_string().into_bytes(),
        )
        .await?;
    if !(200..300).contains(&response.status) {
        let bytes = read_rejection(&mut response.body).await;
        let doc: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        let detail = doc
            .pointer("/error/message")
            .or(doc.get("detail"))
            .or(doc.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("上游拒绝了请求");
        return Err(upstream(format!(
            "BPS HTTP {}：{}",
            response.status,
            safe(detail, &credentials.access_token)
        )));
    }
    if !response.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type")
            && std::str::from_utf8(value)
                .ok()
                .and_then(|s| s.split(';').next())
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("text/event-stream"))
    }) {
        let _ = response.body.close().await;
        return Err(upstream("BPS 未返回 SSE 响应"));
    }
    let mut stream = SseStream::new(response.body);
    let result = read_reply(&mut prepared, &mut stream, &credentials.access_token).await;
    let _ = stream.close().await;
    result
}

fn upstream(message: impl Into<String>) -> PluginFault {
    PluginFault::new(ErrorCode::Upstream, message)
}
fn safe(message: &str, token: &str) -> String {
    message
        .replace(token, "[已隐藏]")
        .chars()
        .take(8192)
        .collect()
}

async fn read_reply(
    prepared: &mut Prepared,
    stream: &mut SseStream,
    token: &str,
) -> Result<Value, PluginFault> {
    let mut events = Events::new(false);
    while let Some(data) = stream.read().await? {
        events.check_identity(&data)?;
        for data in prepared.transform(data)? {
            let kind = data["type"].as_str().unwrap_or_default();
            if let Some(event) = events.convert(data.clone())?
                && let Some(failure) = event.failure
            {
                return Err(upstream(safe(&failure.message, token)));
            }
            if kind == "response.incomplete" {
                return Err(upstream(format!(
                    "BPS 回复未完成：{}",
                    safe(
                        data.pointer("/response/incomplete_details/reason")
                            .and_then(Value::as_str)
                            .unwrap_or("原因未知"),
                        token
                    )
                )));
            }
            if kind == "response.completed" {
                let response = &data["response"];
                if response.get("status").is_some_and(|s| s != "completed") {
                    return Err(upstream("BPS 终态不一致"));
                }
                let parts: Vec<_> = response["output"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| item["type"] == "message")
                    .flat_map(|item| item["content"].as_array().into_iter().flatten())
                    .filter_map(|p| match p["type"].as_str() {
                        Some("output_text") => p["text"].as_str(),
                        Some("refusal") => p["refusal"].as_str(),
                        _ => None,
                    })
                    .collect();
                let text = parts.join("");
                if text.trim().is_empty() {
                    return Err(upstream("BPS 已完成，但没有返回文本"));
                }
                let truncated = text.chars().count() > 8192;
                return Ok(json!({"text":safe(&text, token),"truncated":truncated}));
            }
        }
    }
    Err(upstream("BPS 在返回终态之前断开了连接"))
}

//! 经真实插件子进程和公开 SDK 帧验证两种上游传输、流控、错误与取消

use cpr_plugin_bps::{PLUGIN_ID, manifest};
use gateway_plugin_sdk::{
    CallContext, Frame, Handshake, Message, PROTOCOL_VERSION, Stage,
    call::{
        model::{CanonicalEvent, WirePayload},
        upstream_adapter::{BuiltinProvider, UpstreamAdapterEvent, UpstreamAdapterRequest},
    },
    client::{read_frame, write_frame},
};
use serde_json::{Value, json};
use std::{collections::VecDeque, process::Stdio, time::Duration};
use tokio::{io::AsyncWrite, process::Command};

async fn send(writer: &mut (impl AsyncWrite + Unpin), message: Message, payload: Vec<u8>) {
    write_frame(writer, &Frame { message, payload })
        .await
        .unwrap();
}
fn context(id: u64, stage: Stage) -> CallContext {
    CallContext {
        request: None,
        call_id: id,
        instance_id: "test-instance".into(),
        generation: 1,
        incarnation: "test-process".into(),
        stage,
        timeout_ms: 5000,
        resource_stream: true,
        resource_scope_id: format!("scope-{id}"),
        request_id: Some("request1".into()),
        attempt_id: Some("attempt1".into()),
        account_id: Some("acct1".into()),
        credential_revision: Some(1),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    Text,
    Json,
    Tool,
    Search,
    SearchJson,
    Failure,
    Disconnected,
    Rejected,
    Cancelled,
    Host,
    HostChanged,
    HostMany,
    Http(HttpScenario),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum HttpScenario {
    Search,
    SearchJson,
    Rejected,
    FailedEvent,
    MissingTerminal,
    DoneOnly,
    Malformed,
    WrongMime,
    Cancelled,
}

fn sse_chunks(events: &VecDeque<Value>) -> VecDeque<Vec<u8>> {
    let mut bytes = b"\xef\xbb\xbf: keepalive\r\n\r\n".to_vec();
    for (index, event) in events.iter().enumerate() {
        let mut event = event.clone();
        let kind = event.as_object_mut().unwrap().remove("type").unwrap();
        let ending = ["\r\n", "\n", "\r"][index % 3];
        let payload = event.to_string();
        bytes.extend(
            format!(
                "event: {}{ending}data: {{{ending}data: {}{ending}{ending}",
                kind.as_str().unwrap(),
                payload.strip_prefix('{').unwrap()
            )
            .into_bytes(),
        );
    }
    let split = bytes.iter().position(|byte| *byte == b'\r').unwrap() + 1;
    let mut chunks = VecDeque::from([bytes[..split].to_vec()]);
    // 前几帧跨任意边界，最后一块覆盖同一 HTTP 读取中有多个事件。
    let (fragmented, rest) = bytes[split..].split_at((bytes.len() - split).min(140));
    chunks.extend(fragmented.chunks(19).map(<[u8]>::to_vec));
    if let Some(index) = rest.windows(3).position(|bytes| bytes == "你".as_bytes()) {
        chunks.push_back(rest[..index + 1].to_vec());
        chunks.push_back(rest[index + 1..].to_vec());
    } else if !rest.is_empty() {
        chunks.push_back(rest.to_vec());
    }
    chunks
}

async fn run(scenario: Scenario) -> Vec<UpstreamAdapterEvent> {
    tokio::time::timeout(Duration::from_secs(10),async move {
        let mut child=Command::new(env!("CARGO_BIN_EXE_cpr-plugin-bps")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut writer=child.stdin.take().unwrap(); let mut reader=child.stdout.take().unwrap();
        let http = if let Scenario::Http(mode) = scenario { Some(mode) } else { None };
        let host_mode=matches!(scenario,Scenario::Host|Scenario::HostChanged|Scenario::HostMany|Scenario::Http(HttpScenario::SearchJson));
        let model = match scenario {
            Scenario::Search | Scenario::Http(HttpScenario::Search) => "gpt-6.2-astra",
            Scenario::SearchJson | Scenario::Http(HttpScenario::SearchJson) => "gpt-6.2-sol",
            _ => "m",
        };
        let search_enabled = matches!(
            scenario,
            Scenario::Search | Scenario::SearchJson | Scenario::Http(HttpScenario::Search | HttpScenario::SearchJson)
        );
        let mut config=if scenario==Scenario::HostMany {
            json!({"accounts":(0..32).map(|i|json!({"accountId":format!("acct{i}"),"models":["m"],"credentialSource":"host"})).collect::<Vec<_>>()})
        }else{json!({"accounts":[{"accountId":"acct1","models":[model],"credentialSource":if host_mode{"host"}else{"independent"}}]})};
        if http.is_some() { config["transport"] = json!("http_sse"); }
        if scenario == Scenario::Search { config["transport"] = json!("websocket"); }
        send(&mut writer,Message::Hello{handshake:Handshake{protocol_version:PROTOCOL_VERSION,artifact_sha256:"a".repeat(64),plugin_id:PLUGIN_ID.into(),instance_id:"test-instance".into(),generation:1,incarnation:"test-process".into(),configuration:config,contributes:manifest().unwrap().contributes}},vec![]).await;
        assert!(matches!(read_frame(&mut reader).await.unwrap().message,Message::Ready{..}));
        let upstream=UpstreamAdapterRequest{adapter_id:"bps-0".into(),provider:BuiltinProvider::OpenAi,upstream_model:model.into(),client_key_id:"key1".into(),account_id:"acct1".into(),credential_revision:1,protocol:"openai".into(),client_transport:"http_sse".into(),fast_mode:"default".into(),request_elapsed_ms:0,headers:vec![],continuation:None};
        let mut request=json!({"model":"public","input":"hello","stream":!matches!(scenario, Scenario::Json | Scenario::SearchJson | Scenario::Http(HttpScenario::SearchJson | HttpScenario::FailedEvent)),"tools":[{"type":"function","name":"safe","parameters":{"type":"object"}}]});
        if search_enabled {
            request["reasoning"] = json!({"effort":"max"});
            request["tools"].as_array_mut().unwrap().push(json!({"type":"web_search","external_web_access":true,"search_content_types":["text"]}));
            request["parallel_tool_calls"] = json!(true);
        }
        send(&mut writer,Message::Call{id:1,method:"upstream_adapter.execute".into(),context:context(1,Stage::Upstream),params:json!({})},upstream.encode(request.to_string().into_bytes()).unwrap()).await;
        send(&mut writer,Message::Credit{id:1,bytes:1024*1024,frames:64},vec![]).await;
        let tool=json!({"type":"function_call","id":"fc1","call_id":"c1","name":"run_officejs","arguments":json!({"code":json!({"name":"safe","arguments":{"x":1}}).to_string()}).to_string(),"status":"completed"});
        let mut input=VecDeque::from([
            json!({"type":"basispoints.response.heartbeat","private":"hidden"}),
            json!({"type":"response.created","response":{"id":"r1","model":"m","output":[]}}),
            json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":"OK"}),
            json!({"type":"response.completed","response":{"id":"r1","model":"m","output":[{"type":"message","id":"msg1","role":"assistant","content":[{"type":"output_text","text":"OK"}]}],"usage":{"input_tokens":5,"output_tokens":1}}}),
        ]);
        if scenario==Scenario::Failure || http == Some(HttpScenario::FailedEvent) { input=VecDeque::from([json!({"type":"error","error":{"code":"request_rejected","message":"Fixture rejection"}})]); }
        if scenario==Scenario::Disconnected || http == Some(HttpScenario::MissingTerminal) { input=VecDeque::from([json!({"type":"response.created","response":{"id":"r1","output":[]}})]); }
        if scenario==Scenario::Tool { input=VecDeque::from([json!({"type":"response.created","response":{"id":"r1","model":"m","output":[]}}),json!({"type":"response.output_item.done","output_index":0,"item":tool}),json!({"type":"response.completed","response":{"id":"r1","model":"m","output":[tool]}})]); }
        if search_enabled {
            let url = "https://example.test/source";
            let search = json!({"type":"web_search_call","id":"ws1","status":"completed","action":{"type":"search","query":"fixture","sources":[{"type":"url","url":url}]}});
            let message = json!({"type":"message","id":"msg1","role":"assistant","content":[{"type":"output_text","text":"你好","annotations":[{"type":"url_citation","url":url,"title":"Fixture","start_index":0,"end_index":2}]}]});
            input = VecDeque::from([
                json!({"type":"basispoints.response.heartbeat","private":"hidden"}),
                json!({"type":"response.created","response":{"id":"r1","model":model,"output":[]}}),
                json!({"type":"response.web_search_call.searching","item_id":"ws1","output_index":0}),
                json!({"type":"response.output_item.done","item":search,"output_index":0}),
                json!({"type":"response.completed","response":{"id":"r1","model":model,"output":[search,message,tool],"usage":{"input_tokens":5,"output_tokens":1}}})
            ]);
        }
        let mut chunks = match http {
            None => VecDeque::new(),
            Some(HttpScenario::Rejected) => VecDeque::from([br#"{"detail":{"code":"rate_limit_exceeded","message":"Limited"}}"#.to_vec()]),
            Some(HttpScenario::DoneOnly) => VecDeque::from([b"data: [DONE]\n\n".to_vec()]),
            Some(HttpScenario::Malformed) => VecDeque::from([b"data: {bad json}\n\n".to_vec()]),
            Some(_) => sse_chunks(&input),
        };
        let mut events=vec![]; let mut sent=0; let mut closed=0; let mut reads=0;
        loop {
            let frame=read_frame(&mut reader).await.unwrap();
            match frame.message {
                Message::Suspend{..}|Message::CallbackConsumed{..}=>{},
                Message::Resume{id,epoch}=>send(&mut writer,Message::Resumed{id,epoch},vec![]).await,
                Message::Result{id:1,..}=>{},
                Message::Callback{id,method,params,..}=>{
                    let (result,payload)=match method.as_str() {
                        "host.state.get"=>{assert!(!host_mode,"Host credentials must not read independent OAuth state");(json!({"record":{"version":3,"schema_version":1,"value":{"access_token":"fixture-bps-token","account_id":"bps-account"}}}),vec![])},
                        "host.auth.get"=>{
                            assert!(host_mode);assert_eq!(params,json!({}));let request:Value=serde_json::from_slice(&frame.payload).unwrap();assert_eq!(request["account_id"],"acct1");
                            (json!({}),json!({"account_id":"acct1","provider_id":"openai","credential_revision":if scenario==Scenario::HostChanged{2}else{1},"facts":{"name":"Existing","authentication_kind":"oauth","material":{"schema_version":1,"access_token":"native-host-fixture","refresh_token":"must-not-be-used-by-plugin"},"email":null,"upstream_user_id":null,"upstream_account_id":"native-account","plan_type":null,"has_refresh_token":true,"access_token_expires_at_ms":(cpr_plugin_bps::auth::now()+3600)*1000,"next_refresh_at_ms":null}}).to_string().into_bytes())
                        }
                        "host.upstream.websocket.open"=>{
                            assert!(http.is_none());
                            assert_eq!(params["path"],"basispoints/api/responses");
                            let query=params["query"].to_string(); assert!(!query.contains("fixture-bps-token"));
                            assert!(params["headers"].as_array().unwrap().iter().all(|header|!header[0].as_str().unwrap().to_ascii_lowercase().starts_with("sec-websocket-")),"Managed WebSocket owns handshake headers");
                            let authorization=params["headers"].as_array().unwrap().iter().find(|header|header[0]=="authorization").expect("BPS authentication must use Authorization");
                            let authorization:Vec<u8>=serde_json::from_value(authorization[1].clone()).unwrap();assert!(authorization.starts_with(b"Bearer "));
                            if host_mode {
                                let header=params["headers"].as_array().unwrap().iter().find(|header|header[0]=="authorization").unwrap();
                                let bytes:Vec<u8>=serde_json::from_value(header[1].clone()).unwrap();assert_eq!(bytes,b"Bearer native-host-fixture");
                            }
                            if scenario==Scenario::Rejected {(json!({"status":429,"http_version":"HTTP/1.1","headers":[],"stream":null,"trailers":[]}),json!({"error":{"code":"rate_limit_exceeded","message":"Limited"}}).to_string().into_bytes())}
                            else {(json!({"status":101,"http_version":"HTTP/1.1","headers":[],"stream":null,"trailers":[]}),vec![])}
                        }
                        "host.upstream.websocket.send"=>{
                            let body:Value=serde_json::from_slice(&frame.payload).unwrap();
                            assert_eq!(body["type"],"response.create"); assert_eq!(body["model"],model); assert_eq!(body["model_selection"],"explicit");
                            if search_enabled {
                                assert_eq!(body["reasoning_effort"], "max");
                                assert!(body["input"][0]["content"][0]["text"].as_str().unwrap().contains("Live web search is enabled"));
                            }
                            assert!(body.get("tools").is_none()); assert!(body["basispoints_resume_token"].as_str().unwrap().starts_with("resume_"));
                            sent+=1; (json!({}),vec![])
                        }
                        "host.upstream.websocket.read"=>{
                            reads+=1;
                            if scenario==Scenario::Cancelled {
                                send(&mut writer,Message::Cancel{id:1},vec![]).await;
                                continue;
                            }
                            match input.pop_front() {Some(event)=>(json!({"kind":"text","eof":false}),event.to_string().into_bytes()),None=>(json!({"kind":null,"eof":true}),vec![])}
                        }
                        "host.upstream.websocket.close"=>{closed+=1;(json!({}),vec![])},
                        "host.upstream.http.do_stream"=>{
                            let mode=http.expect("WebSocket configuration must not open HTTP");
                            assert_eq!(params["method"],"POST");
                            assert_eq!(params["path"],"basispoints/api/responses");
                            assert_eq!(params["query"], json!([]));
                            let headers=params["headers"].as_array().unwrap();
                            let header = |name: &str| -> Vec<u8> {
                                let item=headers.iter().find(|item| item[0]==name).unwrap();
                                serde_json::from_value(item[1].clone()).unwrap()
                            };
                            assert_eq!(header("content-type"),b"application/json");
                            assert_eq!(header("accept"),b"text/event-stream");
                            if host_mode {
                                assert_eq!(header("authorization"), b"Bearer native-host-fixture");
                                assert_eq!(header("chatgpt-account-id"), b"native-account");
                            } else {
                                assert_eq!(header("authorization"), b"Bearer fixture-bps-token");
                                assert_eq!(header("chatgpt-account-id"), b"bps-account");
                            }
                            let body:Value=serde_json::from_slice(&frame.payload).unwrap();
                            assert_eq!(body["model"],model);
                            assert_eq!(body["model_selection"],"explicit");
                            assert_eq!(body["stream"],true);
                            for field in ["type","basispoints_request_id","basispoints_resume_token","tools"] {
                                assert!(body.get(field).is_none(), "unexpected HTTP body field {field}");
                            }
                            if search_enabled {
                                assert_eq!(body["reasoning_effort"], "max");
                                assert!(body["input"][0]["content"][0]["text"].as_str().unwrap().contains("Live web search is enabled"));
                            }
                            let (status, mime) = match mode {
                                HttpScenario::Rejected => (429, b"application/json".to_vec()),
                                HttpScenario::WrongMime => (200, b"text/html".to_vec()),
                                _ => (200, b"text/event-stream; charset=utf-8".to_vec()),
                            };
                            let headers = vec![("content-type", mime), ("x-request-id", b"fixture-http".to_vec()), ("retry-after", b"3".to_vec())];
                            sent+=1;
                            (json!({"status":status,"http_version":"HTTP/2","headers":headers,"stream":"bps-http","trailers":[]}),vec![])
                        }
                        "host.upstream.http.stream_read"=>{
                            reads+=1;
                            assert_eq!(params["stream"],"bps-http");
                            assert_ne!(http, Some(HttpScenario::WrongMime));
                            if http==Some(HttpScenario::Cancelled) {
                                send(&mut writer,Message::Cancel{id:1},vec![]).await;
                                continue;
                            }
                            match chunks.pop_front() {
                                Some(bytes) => (json!({"eof":false}),bytes),
                                None => (json!({"eof":true}),vec![]),
                            }
                        }
                        "host.upstream.http.stream_close"=>{
                            assert_eq!(params["stream"],"bps-http");
                            closed+=1;
                            (json!({}),vec![])
                        }
                        _=>panic!("Unexpected host callback: {method}"),
                    };
                    send(&mut writer,Message::Result{id,result},payload).await;
                }
                Message::Stream{id:1,..}=>{
                    events.push(UpstreamAdapterEvent::decode(&frame.payload).unwrap());
                    send(&mut writer,Message::Credit{id:1,bytes:frame.payload.len() as u32,frames:1},vec![]).await;
                }
                Message::End{id:1,error}=>{
                    assert_eq!(error.is_some(),scenario==Scenario::Disconnected || matches!(http, Some(HttpScenario::MissingTerminal | HttpScenario::DoneOnly | HttpScenario::Malformed)));
                    break;
                }
                Message::Cancelled{id:1} if scenario==Scenario::Cancelled || http==Some(HttpScenario::Cancelled)=>break,
                Message::Error{error,..} if scenario==Scenario::HostChanged=>{assert_eq!(error.code,gateway_plugin_sdk::ErrorCode::Conflict);break;},
                Message::Error{error,..}=>panic!("Plugin fault: {}",error.message),
                message=>panic!("Unexpected plugin frame: {message:?}"),
            }
        }
        if matches!(scenario,Scenario::Rejected|Scenario::HostChanged) {assert_eq!(sent,0);} else {assert_eq!(sent,1);}
        if matches!(http, Some(HttpScenario::Rejected | HttpScenario::MissingTerminal)) {
            assert_eq!(closed,0,"HTTP EOF already retired the body");
        } else if !matches!(scenario,Scenario::Rejected|Scenario::Cancelled|Scenario::Disconnected|Scenario::HostChanged|Scenario::Http(HttpScenario::Cancelled)) {
            assert_eq!(closed,1);
        }
        if scenario==Scenario::Cancelled || http==Some(HttpScenario::Cancelled) {assert_eq!(reads,1);}
        send(&mut writer,Message::Shutdown,vec![]).await;
        assert!(child.wait().await.unwrap().success());
        events
    }).await.expect("Plugin session timed out")
}

#[tokio::test]
async fn native_ws_text_and_nonstream_json_use_managed_callbacks() {
    for scenario in [Scenario::Text, Scenario::Json] {
        let events = run(scenario).await;
        assert_eq!(
            events
                .iter()
                .flat_map(|e| &e.event.facts)
                .filter(|f| matches!(f, CanonicalEvent::Completed { .. }))
                .count(),
            1
        );
        assert!(events.iter().any(|e| {
            e.event
                .facts
                .iter()
                .any(|f| matches!(f,CanonicalEvent::Usage{usage} if usage.input_tokens==Some(5)))
        }));
        if scenario == Scenario::Json {
            assert!(events.iter().any(|e| {
                e.event
                    .wire
                    .as_ref()
                    .is_some_and(|w| matches!(w.payload, WirePayload::RawJson { .. }))
            }));
        }
    }
}
#[tokio::test]
async fn native_ws_tool_transport_becomes_client_function() {
    let events = run(Scenario::Tool).await;
    assert!(
        events
            .iter()
            .flat_map(|e| &e.event.facts)
            .any(|f| matches!(f,CanonicalEvent::ToolCallDelta{name:Some(name),..} if name=="safe"))
    );
    for event in events {
        if let Some(wire) = event.event.wire
            && let WirePayload::Json { data, .. } = wire.payload
        {
            assert!(!data.to_string().contains("run_officejs"));
        }
    }
}

#[tokio::test]
async fn both_transports_preserve_models_search_citations_tools_and_usage() {
    for (scenario, model, streaming) in [
        (Scenario::Search, "gpt-6.2-astra", true),
        (Scenario::SearchJson, "gpt-6.2-sol", false),
        (Scenario::Http(HttpScenario::Search), "gpt-6.2-astra", true),
        (
            Scenario::Http(HttpScenario::SearchJson),
            "gpt-6.2-sol",
            false,
        ),
    ] {
        let events = run(scenario).await;
        let observation = events[0].observation.as_ref().unwrap();
        if matches!(scenario, Scenario::Http(_)) {
            assert_eq!(observation.transport, "http_sse");
            assert_eq!(observation.http_version.as_deref(), Some("HTTP/2"));
            assert_eq!(observation.status_code, Some(200));
            assert_eq!(observation.request_id.as_deref(), Some("fixture-http"));
        } else {
            assert_eq!(observation.transport, "websocket");
            assert_eq!(observation.status_code, Some(101));
        }
        let facts: Vec<_> = events.iter().flat_map(|event| &event.event.facts).collect();
        assert_eq!(
            facts
                .iter()
                .filter(|fact| matches!(fact, CanonicalEvent::Completed { .. }))
                .count(),
            1
        );
        assert!(facts.iter().any(
            |fact| matches!(fact, CanonicalEvent::Usage { usage } if usage.input_tokens == Some(5))
        ));
        let mut saw_searching = false;
        let response = events
            .iter()
            .filter_map(|event| event.event.wire.as_ref())
            .find_map(|wire| match &wire.payload {
                WirePayload::Json { data, .. }
                    if data["type"] == "response.web_search_call.searching" =>
                {
                    saw_searching = true;
                    None
                }
                WirePayload::Json { data, .. } if data["type"] == "response.completed" => {
                    Some(data["response"].clone())
                }
                WirePayload::RawJson { body } => Some(serde_json::from_slice(body).unwrap()),
                _ => None,
            })
            .unwrap();
        assert_eq!(saw_searching, streaming);
        assert_eq!(response["model"], model);
        assert_eq!(response["parallel_tool_calls"], true);
        assert_eq!(response["output"][0]["type"], "web_search_call");
        assert_eq!(
            response["output"][0]["action"]["sources"][0]["url"],
            "https://example.test/source"
        );
        assert_eq!(
            response["output"][1]["content"][0]["annotations"][0]["type"],
            "url_citation"
        );
        assert_eq!(response["output"][1]["content"][0]["text"], "你好");
        assert_eq!(response["output"][2]["name"], "safe");
    }
}

#[tokio::test]
async fn http_failures_preserve_status_or_stream_failure_and_never_complete() {
    for scenario in [
        HttpScenario::Rejected,
        HttpScenario::FailedEvent,
        HttpScenario::MissingTerminal,
        HttpScenario::DoneOnly,
        HttpScenario::Malformed,
        HttpScenario::WrongMime,
        HttpScenario::Cancelled,
    ] {
        let events = run(Scenario::Http(scenario)).await;
        assert!(
            !events
                .iter()
                .flat_map(|event| &event.event.facts)
                .any(|fact| matches!(fact, CanonicalEvent::Completed { .. }))
        );
        match scenario {
            HttpScenario::Rejected => {
                let failure = events[0].failure.as_ref().unwrap();
                assert_eq!(failure.status, Some(429));
                assert_eq!(failure.retry_after_ms, Some(3000));
                assert_eq!(failure.code.as_deref(), Some("rate_limit_exceeded"));
                assert_eq!(
                    events[0].observation.as_ref().unwrap().status_code,
                    Some(429)
                );
            }
            HttpScenario::FailedEvent => {
                let failure = events[0].failure.as_ref().unwrap();
                assert_eq!(failure.status, None);
                assert_eq!(failure.code.as_deref(), Some("request_rejected"));
                assert_eq!(
                    events[0].observation.as_ref().unwrap().status_code,
                    Some(200)
                );
            }
            HttpScenario::WrongMime => {
                assert_eq!(
                    events[0].failure.as_ref().unwrap().code.as_deref(),
                    Some("basispoints_protocol_error")
                );
            }
            _ => assert!(events.iter().all(|event| event.failure.is_none())),
        }
    }
}

#[tokio::test]
async fn native_ws_failure_disconnect_and_rejection_never_complete() {
    for scenario in [
        Scenario::Failure,
        Scenario::Disconnected,
        Scenario::Rejected,
    ] {
        let events = run(scenario).await;
        assert!(
            !events
                .iter()
                .flat_map(|e| &e.event.facts)
                .any(|f| matches!(f, CanonicalEvent::Completed { .. }))
        );
        if scenario == Scenario::Rejected {
            assert_eq!(events[0].failure.as_ref().unwrap().status, Some(429));
            assert!(events[0].event.wire.is_some());
        }
    }
}
#[tokio::test]
async fn cancellation_stops_pending_ws_read_without_replay() {
    run(Scenario::Cancelled).await;
}

#[tokio::test]
async fn host_oauth_is_read_per_attempt_and_never_copied_or_refreshed_by_plugin() {
    let events = run(Scenario::Host).await;
    assert!(
        events
            .iter()
            .flat_map(|event| &event.event.facts)
            .any(|fact| matches!(fact, CanonicalEvent::Completed { .. }))
    );
    assert!(run(Scenario::HostChanged).await.is_empty());
    let events = run(Scenario::HostMany).await;
    assert!(
        events
            .iter()
            .flat_map(|event| &event.event.facts)
            .any(|fact| matches!(fact, CanonicalEvent::Completed { .. }))
    );
}

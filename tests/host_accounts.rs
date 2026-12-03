//! 验证宿主账号目录、无登录接管与取消接入只更新插件配置

use cpr_plugin_bps::{PLUGIN_ID, manifest};
use gateway_plugin_sdk::{
    CallContext, Frame, Handshake, Message, PROTOCOL_VERSION, Stage,
    call::management::{ManagementRequest, ManagementResponse},
    client::{read_frame, write_frame},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, process::Stdio, time::Duration};
use tokio::{io::AsyncWrite, process::Command};

async fn send(writer: &mut (impl AsyncWrite + Unpin), message: Message, payload: Vec<u8>) {
    write_frame(writer, &Frame { message, payload })
        .await
        .unwrap();
}
fn account() -> Value {
    json!({"account_id":"native-account","provider_id":"openai","credential_revision":7,"name":"","email":"fixture@example.test","upstream_user_id":null,"upstream_account_id":null,"plan_type":null,"authentication_kind":"oauth","enabled":true,"credential_state":"ready","has_refresh_token":true,"access_token_expires_at_ms":null,"next_refresh_at_ms":null})
}

async fn run(detach: bool, group_mode: bool, noop: bool, conflict: bool, transport: Option<&str>) {
    tokio::time::timeout(Duration::from_secs(10),async move {
        let mut child=Command::new(env!("CARGO_BIN_EXE_cpr-plugin-bps")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut writer=child.stdin.take().unwrap();let mut reader=child.stdout.take().unwrap();
        let native=json!({"accountId":"native-account","models":["m"],"credentialSource":"host"});
        let mut config=if detach || noop || transport.is_some(){json!({"accounts":[native]})}else{json!({})};
        if transport.is_some() {
            config["hostSelection"] = json!({"groupIds":[],"accountIds":["native-account"]});
        }
        if transport == Some("websocket") {config["transport"] = json!("http_sse");}
        send(&mut writer,Message::Hello{handshake:Handshake{protocol_version:PROTOCOL_VERSION,artifact_sha256:"a".repeat(64),plugin_id:PLUGIN_ID.into(),instance_id:"host-mode".into(),generation:1,incarnation:"host-mode-process".into(),configuration:config.clone(),contributes:manifest().unwrap().contributes}},vec![]).await;
        assert!(matches!(read_frame(&mut reader).await.unwrap().message,Message::Ready{..}));
        let mut bodies:BTreeMap<String,Option<Vec<u8>>>=BTreeMap::new();let mut updates=0;
        let (path,choice)=if let Some(transport)=transport{("api/transport",json!({"transport":transport}))}else if noop{("api/models",json!({"accountId":"native-account","models":["m"]}))}else if group_mode{("api/accounts/selection",json!({"groupIds":["group-a"],"accountIds":["b1","overlap"]}))}else if detach{("api/accounts/detach",json!({"accountId":"native-account"}))}else{("api/accounts/selection",json!({"groupIds":[],"accountIds":["native-account"]}))};
        for (id,method,path,body) in [(1,"GET","api/snapshot",None),(3,"POST",path,Some(choice))] {
            let headers=vec![gateway_plugin_sdk::call::middleware::MiddlewareHeader{name:"authorization".into(),value:b"Bearer fixture-admin".to_vec()}];
            let request=ManagementRequest{method:method.into(),path:path.into(),query:String::new(),content_type:body.as_ref().map(|_|"application/json".into()),headers};
            let context=CallContext{request:None,call_id:id,instance_id:"host-mode".into(),generation:1,incarnation:"host-mode-process".into(),stage:Stage::Management,timeout_ms:5000,resource_stream:false,resource_scope_id:format!("scope-{id}"),request_id:None,attempt_id:None,account_id:None,credential_revision:None};
            send(&mut writer,Message::Call{id,method:"management.handle".into(),context,params:serde_json::to_value(request).unwrap()},body.map(|body|body.to_string().into_bytes()).unwrap_or_default()).await;
            loop {
                let frame=read_frame(&mut reader).await.unwrap();
                match frame.message {
                    Message::Suspend{..}|Message::CallbackConsumed{..}=>{},
                    Message::Resume{id,epoch}=>send(&mut writer,Message::Resumed{id,epoch},vec![]).await,
                    Message::Callback{id,method,params,..}=>{
                        let (result,payload)=match method.as_str(){
                            "host.auth.list"=>{assert_eq!(params,json!({}));let mut accounts=vec![account()];if group_mode{for id in ["overlap","b1","b2"]{let mut item=account();item["account_id"]=json!(id);accounts.push(item);}}(json!({}),json!({"accounts":accounts,"next_cursor":null}).to_string().into_bytes())},
                            "host.auth.get_runtime"=>{assert_eq!(params,json!({}));let data:Value=serde_json::from_slice(&frame.payload).unwrap();assert_eq!(data["account_id"],"native-account");(json!({}),account().to_string().into_bytes())},
                            "host.state.get"=>(json!({"record":null}),vec![]),
                            "host.http.dispatch"=>{
                                assert_eq!(updates,0,"No management reads after publishing a new revision");
                                let uri=params["uri"].as_str().unwrap();let data=if uri=="/api/admin/plugins/instances" {
                                    let mut current=config.clone();if conflict{current["accounts"][0]["models"]=json!(["changed-elsewhere"]);}
                                    json!([{"id":"host-mode","name":"BPS","artifactSha256":"artifact","enabled":true,"configuration":current,"revision":1,"bindings":[]}])
                                }else if uri.starts_with("/api/admin/accounts?") {
                                    let mut items=vec![json!({"id":"native-account","name":"","email":"fixture@example.test","groups":if group_mode{json!([{"id":"group-a","name":"A","enabled":true}])}else{json!([])}})];
                                    if group_mode {for (id,groups) in [("overlap",vec!["group-a","group-b"]),("b1",vec!["group-b"]),("b2",vec!["group-b"])]{items.push(json!({"id":id,"name":id,"email":null,"groups":groups.into_iter().map(|id|json!({"id":id,"name":id,"enabled":true})).collect::<Vec<_>>()}));}}
                                    json!({"items":items,"page":{"totalPages":1}})
                                }else if uri.starts_with("/api/admin/account-groups/options?") {
                                    json!({"items":[{"id":"group-a","name":"A","enabled":true},{"id":"group-b","name":"B","enabled":true}],"page":{"totalPages":1}})
                                }else{
                                    assert_eq!(uri,"/api/admin/plugins/instances/update");let request:Value=serde_json::from_slice(&frame.payload).unwrap();assert_eq!(request["id"],"host-mode");assert_eq!(request["instance"]["expectedRevision"],1);
                                    let accounts=request["instance"]["configuration"]["accounts"].as_array().unwrap();
                                     if let Some(transport) = transport {
                                         let published=&request["instance"]["configuration"];
                                         assert_eq!(published["transport"],transport);
                                         assert_eq!(published["accounts"],config["accounts"]);
                                         assert_eq!(published["hostSelection"],config["hostSelection"]);
                                     }else if group_mode {
                                        let ids:std::collections::BTreeSet<_>=accounts.iter().map(|account|account["accountId"].as_str().unwrap()).collect();assert_eq!(ids,std::collections::BTreeSet::from(["native-account","overlap","b1"]));
                                        assert_eq!(request["instance"]["configuration"]["hostSelection"]["groupIds"],json!(["group-a"]));
                                        assert_eq!(request["instance"]["configuration"]["hostSelection"]["accountIds"],json!(["b1","overlap"]));
                                    }else if detach {assert!(accounts.is_empty());}else{assert_eq!(accounts.len(),1);assert_eq!(accounts[0]["accountId"],"native-account");assert_eq!(accounts[0]["credentialSource"],"host");assert_eq!(accounts[0]["models"],json!(["gpt-6-astra"]));}
                                    updates+=1;json!({"id":"host-mode","configRevision":2})
                                };
                                let handle=format!("body-{id}");bodies.insert(handle.clone(),Some(json!({"code":200,"data":data}).to_string().into_bytes()));
                                (json!({"status":200,"version":"HTTP/1.1","headers":[],"body":{"kind":"handle","handle":handle},"response":null,"session":false}),vec![])
                            }
                            "host.http.body_read"=>{let bytes=bodies.get_mut(params["handle"].as_str().unwrap()).unwrap().take();match bytes {Some(bytes)=>(json!({"eof":false,"trailers":null}),bytes),None=>(json!({"eof":true,"trailers":null}),vec![])}},
                            // 不允许 auth.get/save、OAuth 网络或私有状态写入，接入本身无需凭据明文
                            method=>panic!("Unexpected callback while reusing host account: {method}"),
                        };
                        send(&mut writer,Message::Result{id,result},payload).await;
                    }
                    Message::Result{result,..}=>{
                        let response:ManagementResponse=serde_json::from_value(result).unwrap();let data:Value=serde_json::from_slice(&frame.payload).unwrap();
                        if method=="POST" && conflict {assert_eq!(response.status,409);assert!(data.get("snapshot").is_none());break;}
                        assert_eq!(response.status,200,"{}",data);
                        if method=="GET" {
                             if detach || noop || transport.is_some() {assert_eq!(data["accounts"][0]["credentialSource"],"host");assert_eq!(data["accounts"][0]["auth"]["status"],"host_managed");assert_eq!(data["hostAccounts"][0]["id"],"native-account");}
                            else {assert_eq!(data["hostAccounts"][0]["label"],"fixture@example.test");assert_eq!(data["accounts"],json!([]));}
                             assert_eq!(data["transport"],config["transport"].as_str().unwrap_or("websocket"));
                            assert_eq!(data["hostAccounts"][0]["groupIds"],if group_mode{json!(["group-a"])}else{json!([])});
                         }else{assert_eq!(data["reloadRequired"],!noop);assert!(data["snapshot"]["accounts"].is_array());if let Some(transport)=transport{assert_eq!(data["snapshot"]["transport"],transport);assert_eq!(data["snapshot"]["accounts"][0]["models"],json!(["m"]));}else if noop{assert_eq!(data["snapshot"]["accounts"][0]["models"],json!(["m"]));}else if detach{assert_eq!(data["snapshot"]["accounts"],json!([]));}else{assert_eq!(data["snapshot"]["accounts"].as_array().unwrap().len(),if group_mode{3}else{1});}}
                        break;
                    }
                    Message::Error{error,..}=>panic!("Host account management failed: {}",error.message),
                    message=>panic!("Unexpected frame: {message:?}"),
                }
            }
        }
        assert_eq!(updates,if noop{0}else{1});send(&mut writer,Message::Shutdown,vec![]).await;assert!(child.wait().await.unwrap().success());
    }).await.expect("Host account fixture timed out");
}

#[tokio::test]
async fn host_account_can_be_attached_without_login_or_copying_tokens() {
    run(false, false, false, false, None).await;
}
#[tokio::test]
async fn detaching_restores_native_execution_without_logging_out_host_account() {
    run(true, false, false, false, None).await;
}

#[tokio::test]
async fn group_and_individual_union_is_recomputed_by_backend_before_saving() {
    run(false, true, false, false, None).await;
}

#[tokio::test]
async fn saving_unchanged_models_does_not_publish_a_new_revision() {
    run(false, false, true, false, None).await;
}

#[tokio::test]
async fn unchanged_models_still_check_for_concurrent_configuration_changes() {
    run(false, false, true, true, None).await;
}

#[tokio::test]
async fn transport_switch_publishes_only_the_transport_change() {
    for transport in ["http_sse", "websocket"] {
        run(false, false, false, false, Some(transport)).await;
    }
}

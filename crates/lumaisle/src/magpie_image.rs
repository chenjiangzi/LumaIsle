//! Talk only to Magpie's local, user-configured image MCP. No account or
//! API credentials are read. Pin a provider and never fall back to paid APIs.
use base64::{prelude::BASE64_STANDARD, Engine};
use lumacore::studio::exchange::{self,Task};
use serde_json::{json,Value};
use std::{path::PathBuf,sync::atomic::{AtomicBool,Ordering},time::{Duration,Instant}};

const SERVER:&str="http://127.0.0.1:3425/mcp/magpie/image";
const MODEL:&str="codex/gpt-image-2";
const MAX_REPLY:u64=64*1024*1024;

struct Client {
    http:ureq::Agent,
    session:Option<String>,
    seq:u32,
}

impl Client {
    fn connect()->Result<Self,String> {
        let http=ureq::Agent::config_builder()
            .proxy(None).max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(3)))
            .timeout_global(Some(Duration::from_secs(85)))
            .build().new_agent();
        let mut client=Self{http,session:None,seq:0};
        let hello=client.post("initialize",json!({"protocolVersion":"2025-06-18","capabilities":{},
            "clientInfo":{"name":"LumaIsle","version":env!("CARGO_PKG_VERSION")}}))?;
        if hello.pointer("/serverInfo/name").and_then(Value::as_str)!=Some("magpie-image") {
            return Err("本机 3425 端口没有返回 Magpie Image 服务".into());
        }
        client.post("notifications/initialized",json!({}))?;
        let catalog=client.post("tools/list",json!({}))?;
        supported(&catalog)?;
        Ok(client)
    }

    fn post(&mut self,method:&str,params:Value)->Result<Value,String> {
        self.seq+=1;
        let notice=method.starts_with("notifications/");
        let mut body=json!({"jsonrpc":"2.0","method":method,"params":params});
        if !notice {body["id"]=json!(self.seq);}
        let mut request=self.http.post(SERVER)
            .header("Accept","application/json, text/event-stream")
            .header("Content-Type","application/json");
        if let Some(id)=&self.session {
            request=request.header("Mcp-Session-Id",id.as_str())
                .header("MCP-Protocol-Version","2025-06-18");
        }
        let mut response=request.send(body.to_string()).map_err(|e|
            format!("Magpie 请求失败，请检查本机服务和账号。{e}"))?;
        if !response.status().is_success() {
            return Err(format!("本机 Magpie 响应异常 ({})",response.status()));
        }
        if method=="initialize" {
            self.session=response.headers().get("Mcp-Session-Id").and_then(|s|s.to_str().ok()).map(str::to_owned);
        }
        if notice {return Ok(Value::Null);}
        let bytes=response.body_mut().with_config().limit(MAX_REPLY).read_to_vec()
            .map_err(|_|"Magpie 响应过大或读取中断")?;
        let mut envelope:Value=serde_json::from_slice(&bytes).map_err(|_|"Magpie 响应不是有效 JSON")?;
        if envelope["id"].as_u64()!=Some(self.seq as u64) || envelope.get("error").is_some() {
            return Err("Magpie 未能执行请求，请检查生图模型和登录状态".into());
        }
        Ok(envelope["result"].take())
    }
}

fn supported(catalog:&Value)->Result<(),String> {
    let tools=catalog["tools"].as_array().ok_or("Magpie 未列出生图工具")?;
    let available=tools.iter().find(|t|t["name"]=="generate_image")
        .and_then(|t|t.pointer("/inputSchema/properties/model/enum"))
        .and_then(Value::as_array).is_some_and(|a|a.iter().any(|m|m==MODEL));
    if !available {return Err("Magpie 没有列出 codex/gpt-image-2，请在 Magpie 中连接 ChatGPT 订阅".into());}
    if !tools.iter().any(|t|t["name"]=="generation_result") {
        return Err("Magpie 缺少异步结果工具，请更新 Magpie".into());
    }
    Ok(())
}

pub fn check()->Result<String,String>{
    Client::connect()?;
    Ok(format!("Magpie 已连接 · {MODEL} · 支持参考图与异步取回，未提交生成"))
}

enum Reply { Wait(String), Image(Vec<u8>, &'static str) }

fn valid_id(id:&str)->bool {
    id.starts_with("img_") && (5..=128).contains(&id.len())
        && id.bytes().all(|c|c.is_ascii_alphanumeric() || matches!(c,b'_'|b'-'))
}

fn parse(result:&Value)->Result<Reply,String>{
    let items=result["content"].as_array().ok_or("Magpie 没有返回图像内容")?;
    let text=items.iter().filter_map(|c|c["text"].as_str()).collect::<Vec<_>>().join(" ");
    if result["isError"]==true {
        let lower=text.to_lowercase();
        let reason=if lower.contains("quota") || lower.contains("rate limit") || lower.contains("429")
            || lower.contains("insufficient") || text.contains("额度") || text.contains("用量上限") {
            "额度或频率受限，请检查 ChatGPT 用量"
        }else if text.contains("no image is being made") {
            "任务已过期，或 Magpie 已重启"
        }else if lower.contains("401") || lower.contains("login") || lower.contains("auth") || text.contains("登录") {
            "请在 Magpie 中重新登录 ChatGPT 并检查路由"
        }else if lower.contains("timeout") || lower.contains("deadline") || text.contains("超时") {
            "等待服务超时，请先检查 Magpie 任务记录"
        }else if lower.contains("size") || lower.contains("ratio") {
            "服务拒绝了图片尺寸，请调整选区宽高比"
        }else if lower.contains("502") || lower.contains("503") || lower.contains("504") || lower.contains("bad gateway") {
            "生图服务暂时不可用，请先核对 Magpie 原任务状态"
        }else if lower.contains("connection") || lower.contains("network") || lower.contains("eof") || text.contains("网络") {
            "生图连接中断，请先核对 Magpie 原任务状态"
        }else if lower.contains("policy") || lower.contains("safety") || text.contains("内容安全") {
            "服务未接受图片或指令，请检查提交内容"
        }else {"Magpie 未给出可识别的原因，请查看原任务记录。光屿不会自动重发"};
        return Err(format!("生成失败，{reason}"));
    }
    if let Some(s)=items.iter().find(|c| c["type"]=="image").and_then(|c|c["data"].as_str()){
        let bytes=BASE64_STANDARD.decode(s).map_err(|_|"Magpie 图像数据损坏")?;
        let ext=if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {"png"}
            else if bytes.starts_with(&[255,216,255]) {"jpg"}
            else if bytes.starts_with(b"RIFF") && bytes.get(8..12)==Some(b"WEBP") {"webp"}
            else {return Err("Magpie 返回了不支持的图片格式".into())};
        return Ok(Reply::Image(bytes,ext));
    }
    if let Some(id)=text.split(|c:char|!(c.is_ascii_alphanumeric() || c=='_' || c=='-')).find(|s|valid_id(s)) {
        return Ok(Reply::Wait(id.into()));
    }
    Err("Magpie 未返回可用图片，请检查任务记录。不会自动重复生成".into())
}

fn request(prompt:&str,images:&[Vec<u8>])->Value{
    let refs:Vec<_>=images.iter().map(|p|format!("data:image/png;base64,{}",BASE64_STANDARD.encode(p))).collect();
    let mut args=json!({"model":MODEL,"n":1,"reference_images":refs,"prompt":prompt,"resolution":"1K"});
    if let Some(b)=images.first().filter(|b|b.len()>=24) {
        let dim=|i|u32::from_be_bytes([b[i],b[i+1],b[i+2],b[i+3]]);
        let (w,h)=(dim(16),dim(20));
        if w>0 && h>0 {
            let (mut a,mut b)=(w,h);
            while b>0 {(a,b)=(b,a%b);}
            if w==h {args["size"]=json!("1024x1024");}
            else if w/a<=32 && h/a<=32 {args["size"]=json!(format!("{}:{}",w/a,h/a));}
        }
    }
    json!({"name":"generate_image","arguments":args})
}

pub fn generate(task:&Task,images:&[Vec<u8>],resume:Option<&str>,cancel:&AtomicBool)->Result<PathBuf,String>{
    if !(1..=2).contains(&images.len()) || resume.is_some_and(|s|!valid_id(s)) {
        return Err("输入图片或任务编号无效".into());
    }
    if exchange::load(&task.dir)? != *task {return Err("生成任务已改变，请重新打开并确认".into());}
    let mut client=Client::connect()?;
    let mut poll=resume.map(str::to_owned);
    let start=Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {return Err("已停止等待，已提交的在线任务可能继续执行".into());}
        if start.elapsed()>Duration::from_secs(600){return Err("等待超时，可取回已有结果，请勿重复生成".into());}
        let call=match &poll {
            Some(id)=>json!({"name":"generation_result","arguments":{"id":id}}),
            None=>request(&task.prompt,images),
        };
        if cancel.load(Ordering::Relaxed) {return Err("已取消请求".into());}
        match parse(&client.post("tools/call",call)?)? {
            Reply::Image(bytes,ext)=>{
                exchange::load(&task.dir)?;
                return lumacore::batch::write_new_output(&task.dir.join(format!("chatgpt.{ext}")),&bytes);
            },
            Reply::Wait(id)=>{
                if let Some(old)=poll.as_ref(){
                    if old!=&id {return Err("Magpie 返回了不同的任务编号，已停止等待".into());}
                }else{
                    lumacore::batch::write_new_output(&task.dir.join("private/magpie-id.txt"),id.as_bytes())?;
                    eprintln!("Magpie 任务号 {id}");
                    poll=Some(id);
                }
                std::thread::sleep(Duration::from_millis(850));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_subscription_and_orders_images() {
        let req=request("编辑",&[vec![1],vec![2]]);
        assert_eq!(req["arguments"]["model"],MODEL);
        assert_eq!(req["arguments"]["n"],1);
        assert_eq!(req["arguments"]["reference_images"],json!(["data:image/png;base64,AQ==","data:image/png;base64,Ag=="]));
        assert!(supported(&json!({"tools":[{"name":"generate_image","inputSchema":{"properties":{"model":{"enum":["paid/gpt"]}}}}]})).is_err());
    }
    #[test]
    fn handles_live_magpie_reply_shapes_and_rejects_unknown_data() {
        let reply=json!({"content":[{"type":"text","text":"call generation_result with id \"img_aa3\" to wait"}]});
        assert!(matches!(parse(&reply),Ok(Reply::Wait(id)) if id=="img_aa3"));
        assert!(matches!(parse(&json!({"content":[{"type":"image","data":"iVBORw0KGgo="}]})),Ok(Reply::Image(_,"png"))));
        assert!(parse(&json!({"content":[{"type":"text","text":"https://example.invalid/p.png"}]})).is_err());
        assert!(!valid_id("../img_fake"));
    }
    #[test]
    fn generation_errors_do_not_echo_remote_private_text() {
        for (message, expected) in [("502 bad gateway","服务暂时"),("网络中断","连接中断"),
            ("额度不足","额度"),("unknown","不会自动重发")] {
            let mock=json!({"isError":true,"content":[{"type":"text","text":format!("{message} user-private-data")} ]});
            let Err(e)=parse(&mock) else {panic!("failure must not return an image")};
            assert!(e.contains(expected) && !e.contains("user-private-data"),"{e}");
        }
    }
}

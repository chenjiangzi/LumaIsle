//! 本地 HTTP 接口：把同一套引擎给脚本、网页和别的程序用。
//!
//! 借 magpie 的做法（一个本地网关 + 多个前端），但只做图片这一件事：
//!
//! | 路径 | 方法 | 作用 |
//! |---|---|---|
//! | `/api/hello` | GET | 确认对面是 lumaisle |
//! | `/v1/params` | GET | 当前参数表 |
//! | `/v1/skills` | GET | 内置技能 + 扩展包 |
//! | `/v1/packs` | GET | 扩展包与问题 |
//! | `/v1/render` | POST | `{params?, long_edge?, format?}` → 图片字节 |
//! | `/v1/ai` | POST | `{prompt, skill?, params?}` → 改动方案 |
//!
//! 只监听 `127.0.0.1`（`--host` 可改），一次处理一个请求：渲染是重活，
//! 排队比并发更可预测。`--token` 给非回环地址用。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, TryLockError};
use std::time::Duration;

use lumacore::{
    batch::BatchOptions,
    io::{self, Format},
    params::Params,
};

pub struct ServeArgs {
    pub host: String,
    pub port: u16,
    pub token: Option<String>,
    pub input: Option<PathBuf>,
    pub options: BatchOptions,
}

/// 一个解析好的请求。
#[derive(Debug, PartialEq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
    pub authorization: String,
}

pub fn run(args: ServeArgs) -> Result<String, String> {
    let addr = format!("{}:{}", args.host, args.port);
    let listener = TcpListener::bind(&addr).map_err(|e| format!("监听 {addr}：{e}"))?;
    let bound = listener
        .local_addr()
        .map_err(|e| format!("无法确认监听地址。{e}"))?;
    if !bound.ip().is_loopback() && args.token.as_deref().is_none_or(|s| s.trim().is_empty()) {
        return Err("非本机监听需要显式提供 --token".into());
    }
    let local = bound.to_string();
    println!("LumaIsle {} 在 http://{local}", env!("CARGO_PKG_VERSION"));
    println!("  GET  /api/hello  /v1/params  /v1/skills  /v1/packs  /v1/ai/tools");
    println!(
        "  POST /v1/render  /v1/ai{}",
        if args.input.is_some() {
            ""
        } else {
            "（未给 -i，/v1/render 会返回 400）"
        }
    );
    let source = match &args.input {
        Some(path) => Some(io::load_edit(path,&args.options.raw).map_err(|e| format!("{}：{e}", path.display()))?),
        None => None,
    };
    let state = Arc::new(State {
        source,
        options: args.options,
        token: args.token,
        render: Mutex::new(()),
    });
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                // 一个连接一个线程：查询类请求（hello/params/skills）不会被渲染卡住。
                let state = state.clone();
                std::thread::spawn(move || {
                    if let Err(reason) = handle(stream, &state) {
                        eprintln!("请求失败：{reason}");
                    }
                });
            }
            Err(reason) => eprintln!("连接失败：{reason}"),
        }
    }
    Ok(String::new())
}

struct State {
    source: Option<io::Source>,
    options: BatchOptions,
    token: Option<String>,
    /// 渲染一次一个：排队等 30 秒，等不到就 503。
    render: Mutex<()>,
}

fn handle(mut stream: TcpStream, state: &State) -> Result<(), String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let request = read_with_origin_policy(&mut stream, true)?;
    let reply = route(&request, state);
    write_response(&mut stream, reply)
}

struct Reply {
    status: &'static str,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Reply {
    fn json(value: serde_json::Value) -> Reply {
        Reply {
            status: "200 OK",
            content_type: "application/json; charset=utf-8",
            body: value.to_string().into_bytes(),
        }
    }
    fn status_err(status: &'static str, reason: impl Into<String>) -> Reply {
        Reply {
            status,
            content_type: "application/json; charset=utf-8",
            body: serde_json::json!({ "error": reason.into() })
                .to_string()
                .into_bytes(),
        }
    }
    fn bad(reason: impl Into<String>) -> Reply {
        Self::status_err("400 Bad Request", reason)
    }
    fn error(reason: impl Into<String>) -> Reply {
        Self::status_err("500 Internal Server Error", reason)
    }
}

fn route(request: &Request, state: &State) -> Reply {
    if let Some(expected) = &state.token {
        let auth = request.authorization.trim();
        let ok = auth
            .split_once(' ')
            .map(|(scheme, tok)| {
                scheme.eq_ignore_ascii_case("Bearer") && tok.trim() == expected.as_str()
            })
            .unwrap_or(false);
        if !ok {
            return Reply::status_err("401 Unauthorized", "missing or wrong token");
        }
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/hello") => Reply::json(serde_json::json!({
            "name": "lumaisle",
            "version": env!("CARGO_PKG_VERSION"),
            "has_image": state.source.is_some(),
        })),
        ("GET", "/v1/params") => match serde_json::to_value(&state.options.params) {
            Ok(value) => Reply::json(value),
            Err(reason) => Reply::error(format!("序列化参数：{reason}")),
        },
        ("GET", "/v1/ai/tools") => Reply::json(lumacore::ai::tools::manifest()),
        ("GET", "/v1/skills") => {
            let catalog = lumacore::pack::load();
            let list: Vec<serde_json::Value> = catalog
                .skills
                .iter()
                .map(|skill| {
                    serde_json::json!({
                        "id": skill.id,
                        "title": skill.title,
                        "description": skill.description,
                        "groups": skill.groups,
                        "pack": catalog.source_of(&skill.id).map(|p| p.id.clone()),
                    })
                })
                .collect();
            Reply::json(serde_json::json!({ "skills": list, "problems": catalog.problems }))
        }
        ("GET", "/v1/packs") => {
            let catalog = lumacore::pack::load();
            let packs: Vec<serde_json::Value> = catalog
                .packs
                .iter()
                .map(|pack| {
                    serde_json::json!({
                        "id": pack.id,
                        "name": pack.name,
                        "version": pack.version,
                        "enabled": pack.enabled,
                        "skills": pack.skills.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
                        "presets": pack.presets.iter().map(|p| p.id.clone()).collect::<Vec<_>>(),
                    })
                })
                .collect();
            Reply::json(
                serde_json::json!({ "packs": packs, "overridden": catalog.overridden, "conflicts": catalog.conflicts, "problems": catalog.problems }),
            )
        }
        ("GET", "/v1/queue") => Reply::json(serde_json::json!({
            "rendering": state.render.try_lock().is_err(),
        })),
        ("POST", "/v1/render") => render(request, state),
        ("POST", "/v1/ai") => ai(request, state),
        _ => Reply::status_err("404 Not Found", "no such path"),
    }
}

fn render(request: &Request, state: &State) -> Reply {
    let Some(source) = &state.source else {
        return Reply::bad("no image loaded；用 -i/--input 启动 serve");
    };
    let body: serde_json::Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(reason) => return Reply::bad(format!("body 不是 JSON：{reason}")),
    };
    let mut options = state.options.clone();
    if let Some(params) = body.get("params") {
        match serde_json::from_value::<Params>(params.clone()) {
            Ok(params)
                if !params.image_layers.is_empty()
                    || params.local_layers.iter().any(|l| l.backdrop.is_some()) =>
            {
                return Reply::bad("图片图层和换景素材只支持在本地工程中指定")
            }
            Ok(params) => options.params = params,
            Err(reason) => return Reply::bad(format!("params：{reason}")),
        }
    }
    if let Some(edge) = body.get("long_edge").and_then(|v| v.as_u64()) {
        options.export.long_edge = Some(edge.min(u32::MAX as u64) as u32);
    }
    if let Some(name) = body.get("format").and_then(|v| v.as_str()) {
        options.export.format = match Format::from_name(name) {
            Some(format) => format,
            None => return Reply::bad(format!("不支持的 format {name}")),
        };
    }
    // 排队：渲染是 CPU 密集的，一次只跑一个；等太久就告诉调用方重试。
    let mut waited = 0;
    let _guard = loop {
        match state.render.try_lock() {
            Ok(guard) => break guard,
            Err(TryLockError::Poisoned(poisoned)) => break poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                if waited >= 300 {
                    return Reply::status_err(
                        "503 Service Unavailable",
                        "render queue is busy, retry later",
                    );
                }
                waited += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    match crate::runtime::render_one(source, &options) {
        Ok(out) => Reply {
            status: "200 OK",
            content_type: match options.export.format {
                Format::Jpg => "image/jpeg",
                Format::Png => "image/png",
                Format::Tiff => "image/tiff",
                Format::Psd => "image/vnd.adobe.photoshop",
            },
            body: out.bytes,
        },
        Err(reason) => Reply::error(reason),
    }
}

fn ai(request: &Request, state: &State) -> Reply {
    let body: serde_json::Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(reason) => return Reply::bad(format!("body 不是 JSON：{reason}")),
    };
    let Some(prompt) = body.get("prompt").and_then(|v| v.as_str()) else {
        return Reply::bad("缺少 prompt");
    };
    let catalog = lumacore::pack::load();
    let skill = match body.get("skill").and_then(|v| v.as_str()) {
        Some(id) => match catalog.skill(id) {
            Some(skill) => skill.clone(),
            None => return Reply::bad(format!("没有技能 {id}")),
        },
        None => catalog
            .skill(lumacore::ai::DEFAULT_SKILL)
            .or_else(|| catalog.skills.first())
            .cloned()
            .unwrap_or_else(|| lumacore::ai::default_skill().clone()),
    };
    let params = match body.get("params") {
        Some(value) => match serde_json::from_value::<Params>(value.clone()) {
            Ok(params)
                if !params.image_layers.is_empty()
                    || params.local_layers.iter().any(|l| l.backdrop.is_some()) =>
            {
                return Reply::bad("图片图层和换景素材只支持在本地工程中指定")
            }
            Ok(params) => params,
            Err(reason) => return Reply::bad(format!("params：{reason}")),
        },
        None => state.options.params.clone(),
    };
    let Ok(_slot) = state.render.try_lock() else {
        return Reply::status_err("503 Service Unavailable", "当前任务尚未完成");
    };
    let mut options = state.options.clone();
    options.params = params;
    let session = match lumacore::ai::guided::Session::prepare(
        options,
        state.source.as_ref().map(|s| &s.img),
        &catalog,
    ) {
        Ok(v) => v,
        Err(reason) => return Reply::error(reason),
    };
    let mut cfg = lumacore::ai::Config::load();
    cfg.with_image &= !body
        .get("no_image")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let settings = lumacore::ai::guided::Settings {
        review: body
            .get("review")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        json_only: body
            .get("json_only")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    };
    let client = lumacore::ai::Client::new(cfg);
    let plan = match session.run(
        &client,
        &skill,
        prompt,
        None,
        false,
        settings,
        &std::sync::atomic::AtomicBool::new(false),
    ) {
        Ok(v) => v,
        Err(reason) => return Reply::error(reason),
    };
    let list:Vec<_>=plan.changes.iter().map(|c|serde_json::json!({"name":c.name,"before":c.before,"after":c.after,"group":c.group})).collect();
    Reply::json(serde_json::json!({
        "summary":plan.summary, "model":plan.model, "skill":skill.id, "changes":list,
        "params":plan.edits.params, "report":plan.report(),
    }))
}

/// 读一个完整的 HTTP/1.1 请求（只支持 Content-Length，不接 chunked）。
/// The Chrome bridge authenticates its own extension via per-task and
/// installation pairing. Extension fetches include an Origin header.
pub fn read_request(stream: &mut TcpStream) -> Result<Request, String> {
    read_with_origin_policy(stream, false)
}

fn read_with_origin_policy(stream: &mut TcpStream, script_api: bool) -> Result<Request, String> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end;
    loop {
        if let Some(pos) = find(&buffer, b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        let n = stream
            .read(&mut chunk)
            .map_err(|e| format!("读请求：{e}"))?;
        if n == 0 {
            return Err("连接提前关闭".into());
        }
        buffer.extend_from_slice(&chunk[..n]);
        if buffer.len() > 64 * 1024 {
            return Err("请求头太大".into());
        }
    }
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or("").split_whitespace();
    let method = first.next().unwrap_or("").to_string();
    let path = first
        .next()
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/")
        .to_string();
    if method.is_empty() || !path.starts_with('/') {
        return Err("请求行无法解析".into());
    }
    let mut length = 0usize;
    let mut authorization = String::new();
    for line in lines {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if script_api && key.eq_ignore_ascii_case("origin") && method == "POST" {
            return Err("本机处理接口不接受浏览器跨站提交".into());
        }
        if key.eq_ignore_ascii_case("content-length") {
            length = value.parse().unwrap_or(0);
        } else if key.eq_ignore_ascii_case("authorization") {
            authorization = value.to_string();
        }
    }
    if length > 32 * 1024 * 1024 {
        return Err("请求体太大".into());
    }
    let mut body = buffer[header_end..].to_vec();
    while body.len() < length {
        let n = stream
            .read(&mut chunk)
            .map_err(|e| format!("读请求体：{e}"))?;
        if n == 0 {
            return Err("请求体未完整接收".into());
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    Ok(Request {
        method,
        path,
        body,
        authorization,
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn write_response(stream: &mut TcpStream, reply: Reply) -> Result<(), String> {
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        reply.content_type,
        reply.body.len()
    );
    stream
        .write_all(head.as_bytes())
        .map_err(|e| format!("写响应：{e}"))?;
    stream
        .write_all(&reply.body)
        .map_err(|e| format!("写响应体：{e}"))?;
    let _ = stream.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_requests_cannot_attach_external_images() {
        let state = State {
            source: None,
            options: BatchOptions::default(),
            token: None,
            render: Mutex::new(()),
        };
        let request = Request {
            method: "POST".into(),
            path: "/v1/ai".into(),
            authorization: String::new(),
            body: br#"{"prompt":"test","params":{"image_layers":[{"path":"untrusted.png"}]}}"#
                .to_vec(),
        };
        assert_eq!(ai(&request, &state).status, "400 Bad Request");
    }

    #[test]
    fn browser_origin_is_rejected_only_on_the_script_api() {
        let read = |script_api| {
            let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let mut client = TcpStream::connect(server.local_addr().unwrap()).unwrap();
            client.write_all(b"POST /lumaisle/check HTTP/1.1\r\nOrigin: chrome-extension://sample\r\nContent-Length: 2\r\n\r\n{}").unwrap();
            let (mut inbound, _) = server.accept().unwrap();
            if script_api {
                read_with_origin_policy(&mut inbound, true)
            } else {
                read_request(&mut inbound)
            }
        };
        assert_eq!(read(false).unwrap().body, b"{}");
        assert!(read(true).is_err());
    }

    #[test]
    fn find_positions_the_header_end() {
        assert_eq!(find(b"abc\r\n\r\nxyz", b"\r\n\r\n"), Some(3));
        assert_eq!(find(b"abc", b"\r\n\r\n"), None);
    }
}

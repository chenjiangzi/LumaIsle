//! One user-initiated Gemini App tab. The local handoff exists only for this
//! job. No API key, browser profile access or fallback to a different service.
use crate::serve::{read_request, Request};
use base64::{prelude::BASE64_STANDARD, Engine};
use lumacore::studio::exchange::{self,Task};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{Read,Write},
    net::{TcpListener,TcpStream},
    path::{Path,PathBuf},
    process::{Command,Stdio},
    sync::atomic::{AtomicBool,Ordering},
    thread,
    time::{Duration,Instant},
};

const INSTALL:&str="未连接 Chrome 助手。请在日常 Chrome 的扩展管理页加载 LumaIsleChrome 文件夹，并允许访问 Gemini 和本机任务页。";
const CANCEL:&str="已停止等待。若网页已发送，请先查看 Gemini 对话，避免重复生成。";
const LIMIT:u64=64*1024*1024;

#[cfg(windows)]
fn random_id()->Result<String,String>{
    #[link(name="bcrypt")]
    extern "system" {
        fn BCryptGenRandom(handle:*mut std::ffi::c_void,buf:*mut u8,n:u32,flags:u32)->i32;
    }
    let mut bytes=[0u8;24];
    // SAFETY: BCRYPT_USE_SYSTEM_PREFERRED_RNG accepts a null algorithm handle.
    let code=unsafe{BCryptGenRandom(std::ptr::null_mut(),bytes.as_mut_ptr(),bytes.len() as u32,2)};
    if code!=0 {return Err("无法创建本机修图任务编号".into());}
    Ok(bytes.iter().map(|b|format!("{b:02x}")).collect())
}

#[cfg(not(windows))]
fn random_id()->Result<String,String>{Err("一键修图目前支持 Windows 桌面版".into())}

fn chrome()->Result<Command,String>{
    for base in ["ProgramW6432","ProgramFiles","ProgramFiles(x86)","LOCALAPPDATA"] {
        if let Some(folder)=std::env::var_os(base){
            let path=PathBuf::from(folder).join("Google/Chrome/Application/chrome.exe");
            if path.is_absolute() && path.is_file(){
                // A newly started browser can outlive this CLI invocation.
                // Do not let its diagnostics keep the caller's pipes open.
                let mut cmd=Command::new(path);
                cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                return Ok(cmd);
            }
        }
    }
    Err("未找到 Chrome，请使用下方的手动方式。".into())
}

fn extension()->Result<(PathBuf,String),String>{
    let folder=std::env::current_exe().map_err(|e|e.to_string())?
        .parent().ok_or(INSTALL)?.join("LumaIsleChrome");
    if !["manifest.json","worker.js","operate.js"].iter().all(|f|folder.join(f).is_file()) {
        return Err("缺少 Chrome 助手。请将更新包中的 LumaIsleChrome 文件夹与程序放在一起。".into());
    }
    let pair=folder.join("pair.js");
    if !pair.exists(){
        let data=format!("const LUMA_INSTALL='{}';",random_id()?);
        File::create_new(&pair).and_then(|mut f|f.write_all(data.as_bytes()))
            .map_err(|e|format!("无法初始化扩展，请把光屿放在可写目录。{e}"))?;
    }
    let data=fs::read_to_string(pair).map_err(|e|e.to_string())?;
    let key=data.trim().strip_prefix("const LUMA_INSTALL='").and_then(|v|v.strip_suffix("';"))
        .filter(|s|s.len()==48 && s.bytes().all(|b|b.is_ascii_hexdigit())).ok_or(INSTALL)?;
    Ok((folder,key.into()))
}

pub fn setup()->Result<PathBuf,String>{
    let (folder,_)=extension()?;
    chrome()?.arg("chrome://extensions/").spawn().map_err(|e|e.to_string())?;
    Ok(folder)
}

fn feedback(code:&str)->&'static str{
    match code {
        "login"=>"Gemini 显示登录入口。请在加载助手的 Chrome 账号下登录 Gemini App。",
        "loading"=>"Gemini 页面加载超时。请检查网页是否可用，未发起新生成。",
        "editor_timeout"=>"Gemini 尚未显示可用的帐号标记和输入框。请检查页面是否加载完成，未发起新生成。",
        "navigation"=>"网页发生跳转或已关闭。请检查 Chrome 中的 Gemini 对话。",
        "occupied"=>"网页中已有对话、附件或草稿，光屿已停止，未覆盖原内容。",
        "dialog"=>"网页需要确认。请先在 Gemini 完成提示操作。",
        "attachment"=>"未确认所有附件就绪，未点击发送。请检查网站是否支持上传参考图。",
        "draft"=>"网页输入内容与预览不同，未点击发送。",
        "ambiguous"=>"无法唯一匹配本次回复或图片，已停止自动回贴。",
        "no_image"=>"未找到本次回复的成片。请检查 Gemini 网页中的结果。",
        "download"|"name"=>"未确认本次原图下载。请检查 Chrome 的下载设置和 Gemini 网页。",
        "limit"=>"Gemini 应用提示用量受限。不会替你购买点数或切换服务。",
        "cancelled"=>CANCEL,
        _=>"未能操作 Gemini 网页。请检查账号、扩展站点权限及网页布局。",
    }
}

fn download_path(path:&Path,id:&str)->bool{
    path.is_absolute() && !path.components().any(|p|p==std::path::Component::ParentDir)
        && path.parent().and_then(Path::file_name).is_some_and(|s|s=="LumaIsle")
        && path.file_stem().is_some_and(|s|s==id)
        && matches!(path.extension().and_then(|s|s.to_str()),Some("png"|"jpg"|"jpeg"|"webp"))
}

fn conversation_id(s:&str)->bool {
    (12..=64).contains(&s.len()) && s.bytes().all(|b|b.is_ascii_hexdigit())
}

// Store only the conversation suffix, never account or session information.
pub fn last_conversation(dir:&Path)->Option<String>{
    fs::read_dir(dir.join("private")).ok()?.flatten().filter_map(|e|{
        let name=e.file_name().into_string().ok()?;
        let id=name.strip_prefix("gemini-app-")?.strip_suffix(".ref")?;
        if !conversation_id(id) || !e.file_type().ok()?.is_file(){return None;}
        Some((e.metadata().ok()?.modified().ok()?,id.to_string()))
    }).max().map(|(_,id)|id)
}

fn save(task:&Task,id:&str,path:&Path,images:&[Vec<u8>])->Result<PathBuf,String>{
    #[cfg(windows)]
    if !matches!(path.components().next(),Some(std::path::Component::Prefix(p))
        if matches!(p.kind(),std::path::Prefix::Disk(_))){return Err(feedback("name").into());}
    if !download_path(path,id) {return Err(feedback("name").into());}
    let mut bytes=Vec::new();
    let downloaded=File::open(path).map_err(|_|feedback("download"))?;
    let meta=downloaded.metadata().map_err(|_|feedback("download"))?;
    if !meta.is_file() || !(1..=LIMIT).contains(&meta.len()){return Err(feedback("download").into());}
    downloaded.take(LIMIT+1).read_to_end(&mut bytes).map_err(|_|feedback("download"))?;
    if bytes.len() as u64!=meta.len() || images.contains(&bytes){
        return Err("网页返回了输入图或未完成的文件，已停止回贴。".into());
    }
    let ext=if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {"png"}
        else if bytes.starts_with(&[255,216,255]) {"jpg"}
        else if bytes.starts_with(b"RIFF") && bytes.get(8..12)==Some(b"WEBP") {"webp"}
        else {return Err("下载的文件不是 PNG、JPEG 或 WebP 图片。".into());};
    if exchange::load(&task.dir)?!=*task {return Err("任务已更改，成片仍保存在 Chrome 下载目录。".into());}
    lumacore::batch::write_new_output(&task.dir.join(format!("gemini-app.{ext}")),&bytes)
}

fn reply(stream:&mut TcpStream,status:&str,mime:&str,body:&[u8])->std::io::Result<()>{
    write!(stream,"HTTP/1.1 {status}\r\nContent-Type: {mime}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",body.len())?;
    stream.write_all(body)
}

#[derive(Default)]
struct State {
    claimed:bool,
    handed:bool,
    recover:bool,
    sent:bool,
    downloading:bool,
    needs_reference:bool,
    reference_seen:bool,
}

enum Action {
    Deny, Claim, Task, Stage(&'static str), Checked, Image(PathBuf), Failed(String)
}

impl State {
    fn route(&mut self,req:&Request,id:&str,check:bool)->Action{
        if req.method!="POST" || req.authorization!=format!("Bearer {id}") || req.body.len()>8192 {
            return Action::Deny;
        }
        let Ok(data)=serde_json::from_slice::<Value>(&req.body) else{return Action::Deny};
        match req.path.as_str() {
            "/lumaisle/claim" if !self.claimed=>{self.claimed=true;Action::Claim}
            "/lumaisle/task" if self.claimed && !self.handed=>{self.handed=true;Action::Task}
            "/lumaisle/checked" if check && !self.recover && self.handed=>Action::Checked,
            "/lumaisle/stage" if self.handed=>{
                let stage=match data["stage"].as_str() {
                    Some("opening"|"ready") if self.recover=>"正在打开原对话",
                    Some("opening"|"ready") if !self.sent=>"正在确认 Gemini 新对话",
                    Some("photo") if !check && !self.recover && !self.sent=>"正在上传图 1",
                    Some("mask") if !check && !self.recover && !self.sent=>"正在上传蒙版",
                    Some("reference") if !check && !self.recover && !self.sent && self.needs_reference=>{
                        self.reference_seen=true;"正在上传同组参考图"
                    }
                    Some("sending") if !check && !self.recover && !self.sent &&
                        (!self.needs_reference || self.reference_seen)=>{self.sent=true;"正在发送编辑请求"}
                    Some("waiting") if self.recover=>{self.sent=true;"正在核对已有回复"}
                    Some("waiting") if self.sent=>"等待 Gemini 生成",
                    Some("download") if self.sent=>{self.downloading=true;"正在接收原图"}
                    _=>return Action::Deny,
                };
                Action::Stage(stage)
            }
            "/lumaisle/result" if !check && self.downloading=>{
                if let Some(file)=data["file"].as_str(){Action::Image(file.into())}else{Action::Deny}
            }
            "/lumaisle/error" if self.claimed=>Action::Failed(feedback(data["code"].as_str().unwrap_or("")).into()),
            _=>Action::Deny
        }
    }
}

pub fn run(task:Option<&Task>,images:&[Vec<u8>],cancel:&AtomicBool,progress:impl Fn(&'static str))
    ->Result<Option<PathBuf>,String>{
    exchange_with_browser(task,images,None,cancel,progress,||Ok(()))
}

pub fn run_queued(task:&Task,images:&[Vec<u8>],cancel:&AtomicBool,progress:impl Fn(&'static str),
    before_send:impl FnMut()->Result<(),String>)->Result<PathBuf,String>{
    exchange_with_browser(Some(task),images,None,cancel,progress,before_send)?.ok_or("没有收到图片".into())
}

pub fn recover(task:&Task,conversation:&str,cancel:&AtomicBool,progress:impl Fn(&'static str))
    ->Result<PathBuf,String>{
    if !conversation_id(conversation){return Err("Gemini 对话编号格式无效".into());}
    exchange_with_browser(Some(task),&[],Some(conversation),cancel,progress,||Ok(()))?.ok_or("没有收到图片".into())
}

fn exchange_with_browser(task:Option<&Task>,images:&[Vec<u8>],resume:Option<&str>,cancel:&AtomicBool,progress:impl Fn(&'static str),
    mut before_send:impl FnMut()->Result<(),String>)
    ->Result<Option<PathBuf>,String>{
    if cancel.load(Ordering::Relaxed){return Err(CANCEL.into());}
    if let Some(task)=task {
        if resume.is_some() {
            if !images.is_empty() || exchange::load(&task.dir)?!=*task {return Err("取回任务已变化".into());}
        }else if exchange::uploads(task)?!=images {return Err("图片已更改，请重新预览。".into());}
    }else if !images.is_empty(){return Err("检查连接不能携带图片。".into());}
    let (_,pair)=extension()?;
    let id=random_id()?;
    let server=TcpListener::bind(("127.0.0.1",0)).map_err(|e|e.to_string())?;
    server.set_nonblocking(true).map_err(|e|e.to_string())?;
    let addr=server.local_addr().map_err(|e|e.to_string())?;
    chrome()?.arg(format!("http://{addr}/lumaisle-gemini#{id}")).spawn().map_err(|e|e.to_string())?;
    let reference=task.and_then(|t|t.reference);
    let mut state=State{recover:resume.is_some(),needs_reference:reference.is_some(),..Default::default()};
    let mut saved=false;
    let started=Instant::now();
    let mut last=started;
    let check=task.is_none();
    loop {
        if cancel.load(Ordering::Relaxed){return Err(CANCEL.into());}
        if !state.handed && started.elapsed()>Duration::from_secs(25){return Err(INSTALL.into());}
        if last.elapsed()>Duration::from_secs(45) || started.elapsed()>Duration::from_secs(650){
            return Err(if state.sent {"等待已超时，网页可能仍在生成。请先查看原对话，避免重复提交。"}else{feedback("navigation")}.into());
        }
        let (mut stream,_)=match server.accept(){
            Ok(connection)=>connection,
            Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{thread::sleep(Duration::from_millis(55));continue;}
            Err(e)=>return Err(e.to_string()),
        };
        let _=stream.set_nonblocking(false);
        let _=stream.set_read_timeout(Some(Duration::from_millis(900)));
        let _=stream.set_write_timeout(Some(Duration::from_secs(8)));
        let Ok(req)=read_request(&mut stream) else{continue};
        if req.method=="GET" && req.path=="/lumaisle-gemini" {
            let _=reply(&mut stream,"200 OK","text/html",include_bytes!("../gemini-app/launch.html"));
            continue;
        }
        if cancel.load(Ordering::Relaxed){return Err(CANCEL.into());}
        let sent_before=state.sent;
        let action=state.route(&req,&id,check);
        if !sent_before && state.sent && !state.recover {
            before_send()?;
        }
        let body=match action {
            Action::Deny=>{let _=reply(&mut stream,"403 Forbidden","text/plain",b"");continue;}
            Action::Claim=>json!({"pair":pair}).to_string(),
            Action::Task=>json!({"check":check,"resume":resume,"refKind":reference,"prompt":task.map(|t|&t.prompt),
                "images":images.iter().map(|b|BASE64_STANDARD.encode(b)).collect::<Vec<_>>()}).to_string(),
            Action::Stage(label)=>{
                let status=serde_json::from_slice::<Value>(&req.body).unwrap_or_default();
                if !saved && state.sent {
                    if let (Some(t),Some(cid))=(task,status["conversation"].as_str().filter(|s|conversation_id(s))){
                        if resume.is_some_and(|r|r!=cid){return Err(feedback("ambiguous").into());}
                        let file=t.dir.join(format!("private/gemini-app-{cid}.ref"));
                        if exchange::load(&t.dir).is_ok_and(|a|a==*t){
                            saved=File::create_new(file).is_ok();
                        }
                    }
                }
                progress(label);"{}".into()
            }
            terminal=>{
                let _=reply(&mut stream,"200 OK","application/json",b"{}");
                return match terminal {
                    Action::Checked=>Ok(None),
                    Action::Image(path)=>save(task.ok_or(INSTALL)?,&id,&path,images).map(Some),
                    Action::Failed(mut msg)=>{
                        if state.sent {msg.push_str(" 请检查原对话，光屿不会自动重发。");}
                        Err(msg)
                    }
                    _=>unreachable!(),
                };
            }
        };
        last=Instant::now();
        reply(&mut stream,"200 OK","application/json",body.as_bytes()).map_err(|_|feedback("navigation"))?;
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn req(route:&str,stage:&str)->Request{
        Request{method:"POST".into(),path:format!("/lumaisle/{route}"),
            authorization:"Bearer test".into(),body:json!({"stage":stage,"file":"x"}).to_string().into_bytes()}
    }
    #[test]
    fn single_handoff_and_single_send(){
        let mut s=State::default();
        assert!(matches!(s.route(&req("claim",""),"other",false),Action::Deny));
        let mut step=|r,stage|s.route(&req(r,stage),"test",false);
        assert!(matches!(step("task",""),Action::Deny));
        assert!(matches!(step("claim",""),Action::Claim));
        assert!(matches!(step("task",""),Action::Task));
        assert!(matches!(step("task",""),Action::Deny));
        assert!(matches!(step("result",""),Action::Deny));
        assert!(matches!(step("stage","sending"),Action::Stage(_)));
        assert!(matches!(step("stage","sending"),Action::Deny));
        assert!(matches!(step("stage","download"),Action::Stage(_)));
        assert!(matches!(step("result",""),Action::Image(_)));
    }
    #[test]
    fn series_cannot_send_before_the_reference_and_never_uploads_on_recovery(){
        let mut s=State{claimed:true,handed:true,needs_reference:true,..Default::default()};
        assert!(matches!(s.route(&req("stage","sending"),"test",false),Action::Deny));
        for stage in ["photo","mask","reference","sending"]{
            assert!(matches!(s.route(&req("stage",stage),"test",false),Action::Stage(_)));
        }
        assert!(matches!(s.route(&req("stage","reference"),"test",false),Action::Deny));
        let mut resume=State{claimed:true,handed:true,recover:true,needs_reference:true,..Default::default()};
        assert!(matches!(resume.route(&req("stage","reference"),"test",false),Action::Deny));
    }
    #[test]
    fn recovery_never_authorizes_upload_or_send(){
        assert!(!conversation_id("../app/abc"));
        assert!(conversation_id("0123456789abcdef"));
        let mut s=State{claimed:true,handed:true,recover:true,..Default::default()};
        for stage in ["photo","mask","sending","download"]{
            assert!(matches!(s.route(&req("stage",stage),"test",false),Action::Deny));
        }
        for stage in ["ready","waiting","download"]{
            assert!(matches!(s.route(&req("stage",stage),"test",false),Action::Stage(_)));
        }
        assert!(matches!(s.route(&req("result",""),"test",false),Action::Image(_)));
    }
    #[test]
    fn check_and_download_are_scoped(){
        let mut s=State{claimed:true,handed:true,..Default::default()};
        for stage in ["photo","mask","sending","waiting","download"]{
            assert!(matches!(s.route(&req("stage",stage),"test",true),Action::Deny));
        }
        assert!(matches!(s.route(&req("checked",""),"test",true),Action::Checked));
        let root=std::env::temp_dir().join("LumaIsle");
        assert!(download_path(&root.join("abc.jpg"),"abc"));
        for name in ["abc.txt","abc (1).jpg","other.png","../LumaIsle/abc.png"]{
            assert!(!download_path(&root.join(name),"abc"));
        }
        assert!(!download_path(&std::env::temp_dir().join("abc.png"),"abc"));
        assert!(run(None,&[],&AtomicBool::new(true),|_|{}).unwrap_err().contains("停止"));
    }
}

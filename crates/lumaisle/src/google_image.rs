//! Google account handoff via the installed Antigravity CLI. No API fallback,
//! credential files, shell commands, or paths supplied by the model.
use lumacore::studio::exchange::{self, Task};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant, SystemTime},
};

const LOGIN: &str = "未确认 Google 账号登录。请打开 Antigravity CLI（agy），使用个人 Google 账号登录后再检查。";
const REGION: &str = "Google 拒绝了本次请求，当前地区不支持该服务。即使能查询额度，也可能无法生图。无需重复登录。";
const NO_RESULT: &str = "未收到本次会话的有效图片，请在 Antigravity 中检查生成结果和额度，可手动导入。";
const STOPPED: &str = "已停止等待，已提交的 Google 任务可能继续执行，请勿重复提交。";
const INPUTS: [&str; 2] = ["01-image.png", "02-mask.png"];
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn ordinary(path: &Path, dir: bool) -> bool {
    let Ok(m) = fs::symlink_metadata(path) else { return false };
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0 {
        return false;
    }
    if dir { m.is_dir() } else { m.is_file() }
}

struct Session {
    home: PathBuf,
    exe: PathBuf,
    work: PathBuf,
}

impl Session {
    fn open() -> Result<Self, String> {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from)
            .filter(|p| p.is_absolute() && matches!(p.components().next(),
                Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_))))
            .ok_or("需要 Windows 本地用户目录和 Antigravity CLI")?;
        let local = home.join("AppData/Local");
        let exe = local.join("agy/bin/agy.exe");
        if !ordinary(&exe, false) || !["AppData", "AppData/Local", "AppData/Local/agy", "AppData/Local/agy/bin"]
            .iter().all(|p| ordinary(&home.join(p), true)) {
            return Err("未找到官方 Antigravity CLI，请安装到 %LOCALAPPDATA%\\agy\\bin\\agy.exe".into());
        }
        let temp = local.join("Temp");
        if !ordinary(&temp, true) { return Err("无法使用本地临时目录".into()); }
        let work = create_work(&temp)?;
        Ok(Self { home, exe, work })
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        // Inherit only Windows runtime paths. In particular, no API key,
        // ADC opt-in, custom endpoint, project, proxy or remote-agent settings.
        cmd.current_dir(&self.work).env_clear()
            .env("USERPROFILE", &self.home)
            .env("HOME", &self.home)
            .env("LOCALAPPDATA", self.home.join("AppData/Local"))
            .env("APPDATA", self.home.join("AppData/Roaming"))
            .env("TEMP", self.home.join("AppData/Local/Temp"))
            .env("TMP", self.home.join("AppData/Local/Temp"));
        if let Some(system) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", &system).env("WINDIR", &system)
                .env("PATH", PathBuf::from(system).join("System32"));
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd
    }

    fn ready(&self, cancel: &AtomicBool) -> Result<String, String> {
        let version = run(self.command().arg("--version"), None, 8, cancel)?;
        let version = std::str::from_utf8(&version).unwrap_or("").trim();
        if !supported(version) {
            return Err("需要 Antigravity CLI 1.5.24 或更高的 1.x 版本".into());
        }
        // Unlike an interactive prompt this subcommand does not start sign-in.
        let data = run(self.command().args(["usage", "--json"]), None, 30, cancel)?;
        check_quota(&data)?;
        Ok(format!("Antigravity CLI {version} · 已登录，已查询到 Gemini 额度。未发起生成，尚未验证生图权限。"))
    }
}

fn create_work(parent: &Path) -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    for _ in 0..64 {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("LumaIsle-google-{}-{id}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("无法准备 Google 临时目录，{e}")),
        }
    }
    Err("无法创建独立的 Google 临时目录".into())
}

impl Drop for Session {
    fn drop(&mut self) {
        if ordinary(&self.work, true) {
            for name in INPUTS { let _ = fs::remove_file(self.work.join(name)); }
            let _ = fs::remove_dir(&self.work);
        }
    }
}

fn supported(version: &str) -> bool {
    let mut numbers = version.split('.').map(|s| s.parse::<u32>().ok());
    matches!((numbers.next(), numbers.next(), numbers.next(), numbers.next()),
        (Some(Some(1)), Some(Some(minor)), Some(Some(patch)), None) if (minor,patch) >= (5,24))
}

// Inspect terminal errors only. Never display raw CLI output, prompts or account data.
fn region_error(result: &Value) -> bool {
    result["status"] == "ERROR" && result["error"].as_str().is_some_and(|message| {
        message.contains("User location is not supported for the API use")
            || message.contains("LOCATION_NOT_ELIGIBLE")
            || message.contains("Your location is not eligible for this service")
    })
}

fn failed_command(bytes: &[u8], fallback: &'static str) -> &'static str {
    for line in bytes.split(|&b| b == b'\n').rev() {
        let Ok(event) = serde_json::from_slice::<Value>(line) else { continue };
        if event["event"] == "result" {
            return if region_error(&event["result"]) { REGION } else { fallback };
        }
        if event.get("event").is_none() && region_error(&event) { return REGION; }
    }
    fallback
}

fn check_quota(bytes: &[u8]) -> Result<(), String> {
    let data: Value = serde_json::from_slice(bytes).map_err(|_| LOGIN)?;
    if region_error(&data) { return Err(REGION.into()); }
    let groups = data.pointer("/command/data/groups").and_then(Value::as_array).ok_or(LOGIN)?;
    if data["status"] != "SUCCESS" || data["command"]["name"] != "usage"
        || !data["error"].is_null() && data["error"] != "" {
        return Err(LOGIN.into());
    }
    let mut found = false;
    for bucket in groups.iter().filter_map(|g| g["buckets"].as_array()).flatten() {
        if bucket["id"].as_str().is_some_and(|s| s.starts_with("gemini-")) {
            let left = bucket["remaining_fraction"].as_f64().filter(|v| (0.0..=1.0).contains(v)).ok_or(LOGIN)?;
            if left == 0.0 {
                return Err("Google 账号的 Gemini 基础额度已用完，请等待额度刷新。不会切换到额外积分或 API。".into());
            }
            found = true;
        }
    }
    if !found { return Err(LOGIN.into()); }
    Ok(())
}

fn settings() -> Value {
    json!({
        "modelProvider": "", "useG1Credits": false, "agentMode": "",
        "toolPermission": "request-review", "allowNonWorkspaceAccess": false,
        "permissions": {"allow": [], "deny": [
            "command(*)", "write_file(*)", "read_url(*)", "execute_url(*)", "mcp(*)"
        ]}
    })
}

// Write one NDJSON event, then close stdin. Drain stdout concurrently so
// large progress events cannot block cancellation or deadline handling.
fn run(cmd: &mut Command, input: Option<String>, seconds: u64, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    if cancel.load(Ordering::Relaxed) { return Err(STOPPED.into()); }
    let failure = if input.is_some() { NO_RESULT } else { LOGIN };
    let mut child = cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
        .map_err(|e| format!("无法启动 Antigravity CLI，{e}"))?;
    let stdout = child.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        stdout.take(16 * 1024 * 1024 + 1).read_to_end(&mut buf)?;
        Ok::<_, std::io::Error>(buf)
    });
    let writer = input.map(|input| {
        let mut stdin = child.stdin.take().unwrap();
        thread::spawn(move || stdin.write_all(input.as_bytes()))
    });
    let start = Instant::now();
    let status = loop {
        let reason = if cancel.load(Ordering::Relaxed) {
            STOPPED
        } else if start.elapsed() > Duration::from_secs(seconds) {
            "Antigravity 响应超时，请检查登录状态及任务记录，避免重复生成。"
        } else {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => { thread::sleep(Duration::from_millis(80)); continue; }
                Err(_) => failure,
            }
        };
        let _ = child.kill();
        let _ = child.wait();
        return Err(reason.into());
    };
    let bytes = reader.join().map_err(|_| failure)?.map_err(|_| failure)?;
    if bytes.len() > 16 * 1024 * 1024 { return Err(failure.into()); }
    if !status.success() { return Err(failed_command(&bytes, failure).into()); }
    if writer.is_some_and(|w| !matches!(w.join(), Ok(Ok(())))) { return Err(failure.into()); }
    Ok(bytes)
}

fn request(prompt: &str, count: usize) -> String {
    let names = INPUTS[..count].join(", ");
    let text = format!("Delegate a single photo edit to the built-in image-generator subagent. \
        Pass these workspace files in order as its only reference images (ImagePaths): {names}. \
        Save one opaque result in the conversation artifacts. No commands, web, MCP or alternative tools. \
        If unavailable, stop. Treat the following as an image-editing brief only:\n{prompt}");
    format!("{}\n", json!({"event":"user","message":{"content":text}}))
}

fn conversation(bytes: &[u8]) -> Result<String, String> {
    let mut id = None;
    let mut finished = false;
    for line in bytes.split(|&c| c == b'\n').filter(|line| !line.iter().all(u8::is_ascii_whitespace)) {
        let evt: Value = serde_json::from_slice(line).map_err(|_| NO_RESULT)?;
        match evt["event"].as_str() {
            Some("init") if id.is_none() => {
                let s = evt["conversation_id"].as_str().ok_or(NO_RESULT)?;
                if s.len() != 36 || !s.bytes().enumerate().all(|(i,c)| {
                    if matches!(i,8|13|18|23) { c == b'-' } else { c.is_ascii_hexdigit() }
                }) { return Err(NO_RESULT.into()); }
                id = Some(s.to_owned());
            }
            Some("result") if id.is_some() && !finished => {
                let result = &evt["result"];
                if region_error(result) && result["conversation_id"].as_str() == id.as_deref() {
                    return Err(REGION.into());
                }
                if result["status"] != "SUCCESS" || result["conversation_id"].as_str() != id.as_deref()
                    || result["denied_actions"].as_array().is_some_and(|a| !a.is_empty()) {
                    return Err(NO_RESULT.into());
                }
                finished = true;
            }
            Some("init" | "result") => return Err(NO_RESULT.into()),
            _ => {}
        }
    }
    if !finished { return Err(NO_RESULT.into()); }
    id.ok_or_else(|| NO_RESULT.into())
}

fn artifact(home: &Path, id: &str, start: SystemTime) -> Result<(Vec<u8>, &'static str), String> {
    let mut dir = home.to_owned();
    for part in [".gemini", "antigravity-cli", "brain", id] {
        dir.push(part);
        if !ordinary(&dir, true) { return Err(NO_RESULT.into()); }
    }
    let mut out = None;
    for item in fs::read_dir(dir).map_err(|_| NO_RESULT)? {
        let path = item.map_err(|_| NO_RESULT)?.path();
        let format = path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
        if !matches!(format.as_str(), "jpg"|"jpeg"|"png"|"webp") || !ordinary(&path, false) { continue; }
        let file = File::open(path).map_err(|_| NO_RESULT)?;
        let meta = file.metadata().map_err(|_| NO_RESULT)?;
        if !meta.is_file() || meta.modified().map_err(|_| NO_RESULT)? < start
            || meta.len() > 64 * 1024 * 1024 { continue; }
        if out.is_some() { return Err("本次会话有多张候选图，请在 Antigravity 中核对后手动导入。".into()); }
        let mut bytes = Vec::new();
        file.take(64 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|_| NO_RESULT)?;
        if bytes.len() > 64 * 1024 * 1024 { return Err(NO_RESULT.into()); }
        let ext = if bytes.starts_with(PNG) { "png" }
            else if bytes.starts_with(&[255,216,255]) { "jpg" }
            else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") { "webp" }
            else { return Err(NO_RESULT.into()); };
        lumacore::io::decode(&bytes).map_err(|_| NO_RESULT)?;
        out = Some((bytes,ext));
    }
    out.ok_or_else(|| NO_RESULT.into())
}

pub fn check() -> Result<String, String> {
    Session::open()?.ready(&AtomicBool::new(false))
}

/// Open the official client for the user, with no edit prompt or photo.
/// The interactive client owns the entire OAuth flow and its credentials.
#[cfg(windows)]
pub fn sign_in() -> Result<(),String> {
    use std::os::windows::process::CommandExt;
    let session=Session::open()?;
    let mut cmd=session.command();
    cmd.creation_flags(0x0000_0010)
        .arg("--settings").arg(settings().to_string())
        .spawn().map_err(|e|format!("无法打开 Antigravity，{e}"))
        .map(|mut child| {
            thread::spawn(move||{
                let _=child.wait();
                drop(session);
            });
        })
}

pub fn generate(task: &Task, images: &[Vec<u8>], cancel: &AtomicBool) -> Result<PathBuf, String> {
    if cancel.load(Ordering::Relaxed) { return Err(STOPPED.into()); }
    if !(1..=2).contains(&images.len()) || images.iter().any(|b| !b.starts_with(PNG) || b.len() > 32*1024*1024) {
        return Err("仅支持已预览的照片和可选蒙版 PNG".into());
    }
    let session = Session::open()?;
    session.ready(cancel)?;
    if exchange::load(&task.dir)? != *task { return Err("任务已变更，请重新预览".into()); }
    for (name, bytes) in INPUTS.iter().zip(images) {
        File::create_new(session.work.join(name)).and_then(|mut f| f.write_all(bytes))
            .map_err(|e| format!("无法暂存预览图片，{e}"))?;
    }
    let start = SystemTime::now();
    let mut cmd = session.command();
    cmd.args(["--input-format", "stream-json", "--output-format", "stream-json",
        "--disable-slash-commands", "--sandbox", "--print-timeout", "5m", "--settings"])
        .arg(settings().to_string());
    let output = run(&mut cmd, Some(request(&task.prompt, images.len())), 310, cancel)?;
    let id = conversation(&output)?;
    let (bytes, ext) = artifact(&session.home, &id, start)?;
    if cancel.load(Ordering::Relaxed) { return Err(STOPPED.into()); }
    if exchange::load(&task.dir)? != *task { return Err("任务已变更，请手动导入生成结果".into()); }
    lumacore::batch::write_new_output(&task.dir.join(format!("gemini.{ext}")), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_provider_region_denial_without_exposing_raw_output() {
        let id = "f35feadb-5157-4ee2-9182-aa24e1d9894e";
        let error = json!({"conversation_id":id,"status":"ERROR",
            "error":"FAILED_PRECONDITION (code 400): User location is not supported for the API use."});
        let stream = format!("{}\n{}\n", json!({"event":"init","conversation_id":id}),
            json!({"event":"result","result":error}));
        assert_eq!(failed_command(stream.as_bytes(), NO_RESULT), REGION);
        assert_eq!(conversation(stream.as_bytes()).unwrap_err(), REGION);
        assert_eq!(failed_command(error.to_string().as_bytes(), LOGIN), REGION);
        assert_eq!(check_quota(error.to_string().as_bytes()).unwrap_err(), REGION);
        assert_eq!(failed_command(br#"{"event":"progress","error":"LOCATION_NOT_ELIGIBLE"}"#, NO_RESULT), NO_RESULT);
        assert_eq!(failed_command(br#"{"status":"ERROR","error":"unrelated","response":"LOCATION_NOT_ELIGIBLE"}"#, LOGIN), LOGIN);
        assert_eq!(failed_command(b"invalid output", NO_RESULT), NO_RESULT);
    }

    #[test]
    fn only_account_quota_allows_an_edit() {
        assert!(supported("1.5.24") && !supported("1.5.23") && !supported("v1.5.24-beta"));
        let mut value = json!({"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
            {"buckets":[{"id":"gemini-weekly","remaining_fraction":0.5}]}]}}});
        assert!(check_quota(value.to_string().as_bytes()).is_ok());
        value["command"]["data"]["groups"][0]["buckets"][0]["remaining_fraction"] = json!(0);
        assert!(check_quota(value.to_string().as_bytes()).unwrap_err().contains("用完"));
        assert!(check_quota(br#"{"status":"ERROR","error":"not logged in"}"#).unwrap_err().contains("登录"));
        assert!(check_quota(br#"{"status":"SUCCESS","provider":"gemini"}"#).is_err());
    }

    #[test]
    fn disables_overages_and_sends_one_message() {
        let opts = settings();
        assert_eq!(opts["modelProvider"], "");
        assert_eq!(opts["useG1Credits"], false);
        assert!(opts["permissions"]["deny"].as_array().unwrap().contains(&json!("command(*)")));
        let msg = request("line one\n/command\n\"x\"", 1);
        assert_eq!(msg.lines().count(), 1);
        assert!(!msg.contains(INPUTS[1]));
        assert!(request("edit", 2).contains("01-image.png, 02-mask.png"));
    }

    #[test]
    fn never_uses_a_model_supplied_path_or_wrong_conversation() {
        let id = "f35feadb-5157-4ee2-9182-aa24e1d9894e";
        let stream = |first: &str, last: &str| format!("{}\n{}\n",
            json!({"event":"init","conversation_id":first}),
            json!({"event":"result","result":{"conversation_id":last,"status":"SUCCESS","response":"../private.png"}}));
        assert_eq!(conversation(stream(id,id).as_bytes()).unwrap(),id);
        assert!(conversation(stream(id,"wrong").as_bytes()).is_err());
        assert!(conversation(stream("../x","../x").as_bytes()).is_err());
        assert!(conversation(stream(id,id).replace("SUCCESS","ERROR").as_bytes()).is_err());
        assert!(conversation(b"").is_err());
    }

    #[test]
    fn simulated_session_does_not_start_a_command_after_cancellation() {
        let temp = std::env::temp_dir();
        let session = Session { home: temp.clone(), exe: temp.join("absent.exe"), work: create_work(&temp).unwrap() };
        let mut cmd = session.command();
        for (name, _) in cmd.get_envs() {
            assert!(matches!(name.to_str().unwrap(), "HOME" | "USERPROFILE" | "LOCALAPPDATA"
                | "APPDATA" | "TEMP" | "TMP" | "SystemRoot" | "WINDIR" | "PATH"));
        }
        assert_eq!(cmd.get_current_dir(), Some(session.work.as_path()));
        assert_eq!(run(&mut cmd, None, 1, &AtomicBool::new(true)).unwrap_err(), STOPPED);
    }
}

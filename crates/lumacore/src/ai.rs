//! Local editing assistant, OpenAI-compatible model transport and planning.

mod edges;
pub mod guided;
#[cfg(test)]
#[path = "ai/tests.rs"]
mod tool_tests;
pub mod tools;

use std::time::Duration;

use serde_json::{json, Value};

use crate::{
    groups,
    image::ImageF,
    io::{self, ExportSettings, Format},
};

/// magpie 的本地网关。`GET /v1/models` 能列出所有可用的模型。
pub const DEFAULT_URL: &str = "http://127.0.0.1:3425/v1";
/// 默认网关路由，视觉支持由用户所选模型决定。
pub const DEFAULT_MODEL: &str = "auto/deepseek-v4.1-flash";
/// 默认技能。
pub const DEFAULT_SKILL: &str = "portrait";
/// 发给模型的预览图长边（像素）。再大只是浪费 token。
pub const PREVIEW_SIDE: usize = 768;

// ---------------------------------------------------------------- 技能（内置提示词包）

/// 一个内置技能：文件里的头字段 + 正文（额外规则与示例）。
///
/// 技能文件在 `assets/skills/*.md`，用 `include_str!` 编进二进制，所以不用随包分发。
/// 格式：
///
/// ```text
/// ---
/// id: portrait
/// title: 人像美化
/// description: 一句话说明
/// groups: 2,5,9        # 提示词优先列出这些组
/// params: a,b          # 额外要列出来的参数（可空）
/// ---
/// 正文：额外规则 + 示例
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub id: String,
    pub title: String,
    pub description: String,
    /// 优先显示的参数组，空时按处理顺序排列。
    pub groups: Vec<u8>,
    /// 除了 `groups` 之外还要列出的参数名。
    pub params: Vec<String>,
    pub body: String,
}

impl Skill {
    /// 参数是否在这个技能的范围内。
    pub fn admits(&self, group: u8, name: &str) -> bool {
        self.groups.is_empty()
            || self.groups.contains(&group)
            || self.params.iter().any(|p| p == name)
    }
}

const SKILL_FILES: &[&str] = &[
    include_str!("../assets/skills/portrait.md"),
    include_str!("../assets/skills/retouch.md"),
    include_str!("../assets/skills/idphoto.md"),
    include_str!("../assets/skills/color.md"),
    include_str!("../assets/skills/landscape.md"),
    include_str!("../assets/skills/body.md"),
    include_str!("../assets/skills/makeup.md"),
];

/// 所有内置技能（按文件顺序）。
pub fn skills() -> &'static [Skill] {
    static SKILLS: std::sync::OnceLock<Vec<Skill>> = std::sync::OnceLock::new();
    SKILLS.get_or_init(|| {
        SKILL_FILES
            .iter()
            .filter_map(|text| parse_skill(text))
            .collect()
    })
}

/// 按 id 找技能（大小写不敏感）。
pub fn skill(id: &str) -> Option<&'static Skill> {
    skills()
        .iter()
        .find(|s| s.id.eq_ignore_ascii_case(id.trim()))
}

/// 默认技能；万一文件坏了就退回第一个。
pub fn default_skill() -> &'static Skill {
    skill(DEFAULT_SKILL)
        .or_else(|| skills().first())
        .expect("至少内置一个技能")
}

/// 解析一个技能文件；头字段缺失时用文件名兜底。
pub fn parse_skill(text: &str) -> Option<Skill> {
    let mut skill = Skill {
        id: String::new(),
        title: String::new(),
        description: String::new(),
        groups: Vec::new(),
        params: Vec::new(),
        body: String::new(),
    };
    let mut lines = text.lines();
    let mut header = false;
    let mut body = String::new();
    for line in lines.by_ref() {
        if line.trim() == "---" {
            if header {
                body.push_str(&lines.collect::<Vec<_>>().join("\n"));
                break;
            }
            header = true;
            continue;
        }
        if !header {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "id" => skill.id = value.to_string(),
            "title" => skill.title = value.to_string(),
            "description" => skill.description = value.to_string(),
            "groups" => {
                skill.groups = value
                    .split(',')
                    .filter_map(|v| v.trim().parse::<u8>().ok())
                    .collect();
            }
            "params" => {
                skill.params = value
                    .split(',')
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .collect();
            }
            _ => {}
        }
    }
    skill.body = body.trim().to_string();
    if skill.id.is_empty() {
        return None;
    }
    if skill.title.is_empty() {
        skill.title = skill.id.clone();
    }
    Some(skill)
}

// ---------------------------------------------------------------- 环境（运行时上下文）

/// 提示词里的「环境」一栏：让模型知道这张图能做什么、不能做什么。
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// 图片尺寸（宽，高）。
    pub image: Option<(usize, usize)>,
    /// 是否检测到人脸；None = 不知道（没检测）。
    pub face: Option<bool>,
    /// 当前处理引擎。
    pub engine: String,
    /// 额外一行备注。
    pub note: String,
}

impl Context {
    /// 是否有可随消息发出的预览图。
    pub fn describe(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        match self.image {
            Some((w, h)) if h > 0 => {
                let shape = if w >= h { "横幅" } else { "竖幅" };
                lines.push(format!("图片 {w}×{h}（{shape}）"));
            }
            _ => {}
        }
        match self.face {
            Some(true) => lines.push("人脸：已检测到。第 5、6、7、9 组可用。".to_string()),
            Some(false) => lines
                .push("人脸：未检测到。第 5、6、7、9 组的参数写了也不会生效，别给。".to_string()),
            None => lines.push("人脸：尚未核实，不要猜测。".to_string()),
        }
        if !self.engine.is_empty() {
            lines.push(format!("引擎：{}", self.engine));
        }
        if !self.note.is_empty() {
            lines.push(self.note.clone());
        }
        lines.join("\n")
    }
}

// ---------------------------------------------------------------- 配置与客户端

#[derive(Clone)]
pub struct Config {
    pub base_url: String,
    pub api_key: String,
    /// 实际生效的模型（候选里的第一个）。
    pub model: String,
    /// 可选模型列表。每个任务只请求当前选择的 `model`。
    pub models: Vec<String>,
    pub timeout: Duration,
    /// 单次回答的 token 上限；思考型模型会先花掉一部分。
    pub max_tokens: u32,
    /// 默认技能 id（见 [`skills`]）。
    pub skill: String,
    /// 是否把照片预览发给模型。
    pub with_image: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_URL.to_string(),
            api_key: String::new(),
            model: DEFAULT_MODEL.to_string(),
            models: vec![DEFAULT_MODEL.to_string()],
            timeout: Duration::from_secs(180),
            max_tokens: 8192,
            skill: DEFAULT_SKILL.to_string(),
            with_image: true,
        }
    }
}

impl Config {
    /// 优先级：配置文件的字段 < 环境变量 < 调用方（命令行参数）。
    /// 配置文件默认在 `%APPDATA%\lumaisle\ai.json`（Unix 是 `~/.config/lumaisle/ai.json`），
    /// 可以用 `LUMAISLE_AI_CONFIG` 指向别处：
    ///
    /// ```json
    /// { "url": "http://127.0.0.1:3425/v1", "model": "auto/deepseek-v4.1-flash",
    ///   "key": "…", "skill": "portrait", "image": true, "timeout": 180 }
    /// ```
    ///
    /// 环境变量：`LUMAISLE_AI_URL` / `LUMAISLE_AI_KEY` / `LUMAISLE_AI_MODEL` / `LUMAISLE_AI_TIMEOUT`
    /// / LUMAISLE_AI_SKILL / LUMAISLE_AI_IMAGE。只从光屿自己的配置读取。
    pub fn load() -> Self {
        Self::load_with(None)
    }

    /// 同 [`Config::load`]，但可以显式给一个配置文件（命令行 `--config`）。
    pub fn load_with(path: Option<&std::path::Path>) -> Self {
        let mut cfg = Self::default();
        let file = path.map(|p| p.to_path_buf()).or_else(config_path);
        if let Some(file) = file {
            cfg.apply_file(&file);
        }
        cfg.apply_env();
        if cfg.models.is_empty() {
            cfg.models = vec![cfg.model.clone()];
        }
        cfg.model = cfg.models[0].clone();
        cfg
    }

    fn apply_file(&mut self, path: &std::path::Path) {
        let Ok(value) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .ok_or(())
        else {
            return;
        };
        let str_of = |k: &str| {
            value
                .get(k)
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
        };
        if let Some(u) = str_of("url")
            .or_else(|| str_of("base_url"))
            .filter(|s| !s.is_empty())
        {
            self.base_url = u.trim_end_matches('/').to_string();
        }
        if let Some(k) = str_of("key").or_else(|| str_of("api_key")) {
            self.api_key = k;
        }
        if let Some(m) = str_of("model").filter(|s| !s.is_empty()) {
            self.models = vec![m.clone()];
            self.model = m;
        }
        if let Some(list) = value.get("models").and_then(Value::as_array) {
            let models: Vec<String> = list
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !models.is_empty() {
                self.models = models;
            }
        }
        if let Some(s) = str_of("skill").filter(|s| !s.is_empty()) {
            self.skill = s;
        }
        if let Some(s) = value.get("timeout").and_then(Value::as_u64) {
            self.timeout = Duration::from_secs(s.max(1));
        }
        if let Some(t) = value.get("max_tokens").and_then(Value::as_u64) {
            self.max_tokens = (t as u32).max(256);
        }
        if let Some(i) = value.get("image").and_then(Value::as_bool) {
            self.with_image = i;
        }
    }

    fn apply_env(&mut self) {
        let env = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string());
        if let Some(v) = env("LUMAISLE_AI_URL").filter(|s| !s.is_empty()) {
            let url = v.trim_end_matches('/');
            if url != self.base_url {
                self.api_key.clear();
            }
            self.base_url = url.to_string();
        }
        if let Some(v) = env("LUMAISLE_AI_KEY") {
            self.api_key = v;
        }
        if let Some(v) = env("LUMAISLE_AI_MODEL").filter(|s| !s.is_empty()) {
            self.models = split_models(&v);
            self.model = v;
        }
        if let Some(v) = env("LUMAISLE_AI_MODELS") {
            let models = split_models(&v);
            if !models.is_empty() {
                self.models = models;
            }
        }
        if let Some(v) = env("LUMAISLE_AI_SKILL").filter(|s| !s.is_empty()) {
            self.skill = v;
        }
        if let Some(v) = env("LUMAISLE_AI_IMAGE") {
            self.with_image = !matches!(v.as_str(), "0" | "false" | "no" | "off");
        }
        if let Some(secs) = env("LUMAISLE_AI_TIMEOUT").and_then(|v| v.parse::<u64>().ok()) {
            self.timeout = Duration::from_secs(secs.max(1));
        }
    }

    /// 兼容旧名字：效果同 [`Config::load`]。
    pub fn from_env() -> Self {
        Self::load()
    }
}

/// 配置文件的位置：`LUMAISLE_AI_CONFIG` → `%APPDATA%\lumaisle\ai.json` → `~/.config/lumaisle/ai.json`。
pub fn config_path() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("LUMAISLE_AI_CONFIG").map(std::path::PathBuf::from) {
        return Some(p);
    }
    if let Some(appdata) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
        return Some(appdata.join("lumaisle").join("ai.json"));
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    Some(base.join("lumaisle").join("ai.json"))
}

/// 逗号分隔的候选模型；去空、去重、保序。
pub fn split_models(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split(',') {
        let model = part.trim();
        if !model.is_empty() && !out.iter().any(|m| m == model) {
            out.push(model.to_string());
        }
    }
    out
}

/// Only advertise the explicitly configured routes. Use probe to discover live models.
pub fn list_configured_models(cfg: &Config) -> Vec<String> {
    split_models(&format!("{},{}", cfg.model, cfg.models.join(",")))
}

/// 构造 OpenAI 兼容 `messages[].content`：0 张图用纯字符串，1 张或 2 张图（当前图 + 参考图）用多模态数组。
pub fn build_user_content(user: &str, image_urls: &[&str]) -> Value {
    if image_urls.is_empty() {
        return json!(user);
    }
    let mut parts = Vec::with_capacity(1 + image_urls.len());
    parts.push(json!({ "type": "text", "text": user }));
    for url in image_urls {
        parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
    }
    Value::Array(parts)
}

/// OpenAI 兼容的对话客户端。
pub struct Client {
    cfg: Config,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(cfg: Config) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(cfg.timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .new_agent();
        Self { cfg, agent }
    }

    /// 用环境变量里的配置建客户端。
    pub fn from_env() -> Self {
        Self::new(Config::from_env())
    }

    /// 探一下网关：`GET /models` 返回的模型 id（`doctor` 用）。
    pub fn probe(&self) -> Result<Vec<String>, String> {
        let url = format!("{}/models", self.cfg.base_url.trim_end_matches('/'));
        let mut request = self.agent.get(&url);
        if !self.cfg.api_key.is_empty() {
            request = request.header("Authorization", format!("Bearer {}", self.cfg.api_key));
        }
        let mut response = request.call().map_err(|e| format!("连不上 {url}：{e}"))?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("读响应失败：{e}"))?;
        if !(200..300).contains(&status) {
            return Err(format!("网关返回 HTTP {status}"));
        }
        let value: Value =
            serde_json::from_str(&text).map_err(|e| format!("网关响应不是 JSON：{e}"))?;
        let list = value
            .get("data")
            .and_then(|d| d.as_array())
            .or_else(|| value.as_array());
        Ok(list
            .map(|items| {
                items
                    .iter()
                    .filter_map(|m| m.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// Exactly one POST. No model fallbacks, retries or redirect to another endpoint.
    fn complete(
        &self,
        system: &str,
        instruction: &str,
        images: &[&str],
        tools: Option<Value>,
    ) -> Result<(Value, String), String> {
        let url = format!(
            "{}/chat/completions",
            self.cfg.base_url.trim_end_matches('/')
        );
        // Some gateways route just the multimodal message to a vision adapter.
        // Keep the actual instruction (and any review readings) as final text.
        let mut messages = vec![json!({"role":"system","content":system})];
        if !images.is_empty() {
            let media =
                build_user_content("光屿修图工作预览，具体调整目标见下一条用户消息。", images);
            messages.push(json!({"role":"user","content":media}));
        }
        messages.push(json!({"role":"user","content":instruction}));
        let mut body = json!({
            "model": self.cfg.model,
            "messages":messages,
            "temperature":0, "max_tokens":self.cfg.max_tokens, "stream":false
        });
        if let Some(tools) = tools {
            body["tools"] = tools;
            body["tool_choice"] = json!("auto");
        } else {
            body["tool_choice"] = json!("none");
            body["response_format"] = json!({"type":"json_object"});
        }
        let mut request = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json");
        if !self.cfg.api_key.is_empty() {
            request = request.header("Authorization", format!("Bearer {}", self.cfg.api_key));
        }
        let mut response = request
            .send(body.to_string())
            .map_err(|e| format!("模型连接失败，未重试。{e}"))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let hint = match status {
                400 | 422 => "请确认模型支持工具和图像，也可手动改用 JSON 或关闭发送预览",
                401 | 403 => "请检查本机网关的登录和授权",
                429 => "请检查额度或稍后再试",
                _ => "请检查模型服务",
            };
            return Err(format!("模型返回 HTTP {status}，{hint}。未切换模型"));
        }
        let text = response
            .body_mut()
            .with_config()
            .limit(2_000_000)
            .read_to_string()
            .map_err(|e| format!("读取模型答复失败。{e}"))?;
        final_message(&text, &self.cfg.model)
    }
}

fn final_message(body: &str, requested: &str) -> Result<(Value, String), String> {
    let value: Value = serde_json::from_str(body).map_err(|_| "模型服务没有返回有效的 JSON")?;
    if value.get("error").is_some_and(|v| !v.is_null()) {
        return Err("模型服务返回错误，未应用改动".into());
    }
    let reason = value
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str);
    if !matches!(reason, None | Some("stop" | "tool_calls" | "function_call")) {
        return Err("模型回复不完整或已被中止，未应用改动".into());
    }
    let msg = value
        .pointer("/choices/0/message")
        .ok_or("模型未返回最终消息")?;
    let mut result = json!({});
    if let Some(text) = msg
        .get("content")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        result["content"] = json!(text);
    }
    if let Some(calls) = msg
        .get("tool_calls")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        result["tool_calls"] = Value::Array(calls.clone());
    }
    if result.as_object().unwrap().is_empty() {
        return Err("模型没有给出完整工具调用或最终答复".into());
    }
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(requested);
    Ok((result, model.to_string()))
}

// ---------------------------------------------------------------- 指令 → 参数

/// 已经写回参数表的一处变化。
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub name: String,
    pub before: f32,
    pub after: f32,
    pub group: u8,
}

fn bracket(range: (f32, f32)) -> String {
    format!("[{}, {}]", trim(range.0), trim(range.1))
}

fn trim(v: f32) -> String {
    if (v - v.round()).abs() < 1e-3 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v}")
    }
}

pub fn range_of(name: &str) -> Option<(f32, f32)> {
    let key = crate::spec::canonical(name);
    if key == "cube_preset_choice" {
        return None;
    }
    if let Some(choices) = crate::spec::choices(key) {
        return Some((*choices.first()?, *choices.last()?));
    }
    crate::spec::range(key)
}

fn snippet(text: &str, max: usize) -> String {
    let clean: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        format!("{clean}…")
    } else {
        clean
    }
}

/// 预览图 → `data:image/jpeg;base64,…`。
pub fn data_url(img: &ImageF) -> Result<String, String> {
    let small = if img.w.max(img.h) > PREVIEW_SIDE {
        img.fit_within(PREVIEW_SIDE)
    } else {
        img.clone()
    };
    let settings = ExportSettings {
        format: Format::Jpg,
        quality: 82,
        tiff_16_bit: false,
        psd_16_bit: false,
        long_edge: None,
        super_resolution: false,
        realplksr:false,
        deblur: 0,
        ai_denoise: 0,
                portrait_protect:false,
                output_sharpen:Default::default(),
        keep_exif: false,
        color_space: crate::io::ColorSpace::Srgb,
        watermark: None,
    };
    let jpeg = io::encode(&small, &settings, None)?;
    Ok(format!("data:image/jpeg;base64,{}", base64(&jpeg)))
}

// ---------------------------------------------------------------- 调用记账

/// 记一行调用账：模型、技能、耗时、改了几项。默认写到
/// `%APPDATA%\lumaisle\ai-calls.jsonl`，`LUMAISLE_AI_LOG=0` 关掉，`LUMAISLE_AI_LOG=<路径>` 换地方。
#[derive(Clone, Debug, serde::Serialize)]
pub struct CallRecord {
    /// unix 秒
    pub at: u64,
    pub model: String,
    pub skill: String,
    pub prompt_chars: usize,
    pub image: bool,
    pub ms: u64,
    pub ok: bool,
    pub changes: usize,
    pub summary: String,
    pub error: String,
}

/// 记账文件的位置；`LUMAISLE_AI_LOG=0` 表示不记。
pub fn log_path() -> Option<std::path::PathBuf> {
    if let Some(value) = std::env::var_os("LUMAISLE_AI_LOG") {
        let text = value.to_string_lossy().to_string();
        if matches!(text.trim(), "0" | "off" | "false" | "no") {
            return None;
        }
        if !text.trim().is_empty() {
            return Some(std::path::PathBuf::from(text.trim()));
        }
    }
    let appdata = std::env::var_os("APPDATA").map(std::path::PathBuf::from)?;
    Some(appdata.join("lumaisle").join("ai-calls.jsonl"))
}

/// 追加一行。写不进去不影响主流程（记账是旁路）。
pub fn record(path: &std::path::Path, entry: &CallRecord) {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // 报错信息可能很长（网关会把整张模型表回给你），记账里截断。
    let mut entry = entry.clone();
    entry.error = entry.error.chars().take(500).collect();
    entry.summary = entry.summary.chars().take(200).collect();
    let Ok(line) = serde_json::to_string(&entry) else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// 当前时间（unix 秒）；取不到就 0。
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 标准 base64（带 `=` 补齐）。只为省一个依赖。
pub fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18 & 63) as usize] as char);
        out.push(TABLE[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6 & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn ranges_follow_the_group() {
        assert_eq!(range_of("whilening_skin_value"), Some((0.0, 100.0)));
        assert_eq!(range_of("exposure_c"), Some((-100.0, 100.0)));
        assert_eq!(range_of("eyemakeup_choice"), Some((0.0, 80.0)));
        assert_eq!(range_of("idphoto_bg_color"), Some((0.0, 27.0)));
        assert_eq!(range_of("curve_rgb_lut"), None);
        assert_eq!(range_of("cube_preset_choice"), None);
    }

    #[test]
    fn all_skills_expose_every_unique_slider_but_hide_paths_and_internal_state() {
        let o = crate::batch::BatchOptions::default();
        let catalog = crate::pack::Catalog::default();
        for skill in skills() {
            let text = guided::system(skill, &Context::default(), &o, &catalog, false, false);
            for (_, spec) in tools::sliders() {
                assert!(
                    text.contains(spec.name),
                    "{} does not expose {}",
                    skill.id,
                    spec.name
                );
            }
            assert!(text.contains("肤色美白") && text.contains("[-100, 100]"));
            assert!(!text.contains("curve_rgb_lut") && !text.contains("user_cube_filename"));
        }
    }

    #[test]
    fn builtin_skills_parse() {
        let list = skills();
        assert!(list.len() >= 5, "内置技能太少：{}", list.len());
        assert_eq!(
            skill("portrait").map(|s| s.title.as_str()),
            Some("人像美化")
        );
        assert!(skill("PORTRAIT").is_some(), "id 大小写不敏感");
        for s in list {
            assert!(!s.id.is_empty());
            assert!(!s.title.is_empty());
            assert!(!s.description.is_empty());
            assert!(!s.body.is_empty(), "{} 正文是空的", s.id);
        }
        let ids: std::collections::BTreeSet<&str> = list.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids.len(), list.len(), "技能 id 不能重复");
    }

    #[test]
    fn skill_parser_reads_header_and_body() {
        let text = "---
id: demo
title: 演示
description: 一句话
groups: 2, 9
params: stray_hairs
---
- 规则一
- 规则二
";
        let skill = parse_skill(text).expect("parse");
        assert_eq!(skill.id, "demo");
        assert_eq!(skill.title, "演示");
        assert_eq!(skill.groups, vec![2, 9]);
        assert_eq!(skill.params, vec!["stray_hairs"]);
        assert!(skill.body.contains("规则一"));
        assert!(skill.admits(2, "whilening_skin_value"));
        assert!(skill.admits(1, "stray_hairs"), "params 里的名字总是放行");
        assert!(!skill.admits(15, "exposure_c"));
    }

    #[test]
    fn prompt_carries_skill_and_environment() {
        let skill = skill("idphoto").expect("idphoto");
        let context = Context {
            image: Some((1600, 1067)),
            face: Some(false),
            engine: "rust（本地引擎）".into(),
            note: String::new(),
        };
        let text = guided::system(
            skill,
            &context,
            &crate::batch::BatchOptions::default(),
            &crate::pack::Catalog::default(),
            false,
            false,
        );
        for word in [
            "[技能] 证件照",
            "[环境]",
            "1600×1067",
            "未检测到",
            "idphoto_bg_color",
            "exposure_c",
        ] {
            assert!(text.contains(word), "{word}");
        }
    }

    #[test]
    fn config_file_supplies_values() {
        let path =
            std::env::temp_dir().join(format!("lumaisle-ai-test-{}.json", std::process::id()));
        std::fs::write(
            &path,
            r#"{"url":"http://127.0.0.1:9999/v1/","model":"demo/model","skill":"idphoto","timeout":7,"image":false,"key":"k"}"#,
        )
        .unwrap();
        let cfg = Config::load_with(Some(&path));
        let _ = std::fs::remove_file(&path);
        assert_eq!(cfg.base_url, "http://127.0.0.1:9999/v1");
        assert_eq!(cfg.model, "demo/model");
        assert_eq!(cfg.skill, "idphoto");
        assert_eq!(cfg.timeout.as_secs(), 7);
        assert!(!cfg.with_image);
        assert_eq!(cfg.api_key, "k");
    }

    #[test]
    fn incomplete_or_reasoning_only_responses_cannot_edit() {
        for msg in [
            json!({"finish_reason":"length","message":{"content":"{}"}}),
            json!({"message":{"reasoning_content":"{}"}}),
            json!({"finish_reason":"content_filter","message":{"tool_calls":[{}]}}),
        ] {
            assert!(final_message(&json!({"choices":[msg]}).to_string(), "test").is_err());
        }
        let (msg,model)=final_message(&json!({"model":"selected","choices":[{"message":{"content":"ok","reasoning_content":"private"}}]}).to_string(),"test").unwrap();
        assert_eq!(msg, json!({"content":"ok"}));
        assert_eq!(model, "selected");
    }

    #[test]
    fn config_has_usable_defaults() {
        let cfg = Config::default();
        assert!(cfg.base_url.starts_with("http://"));
        assert!(cfg.timeout.as_secs() >= 60);
    }

    #[test]
    fn multimodal_user_content_supports_current_plus_reference_image() {
        assert_eq!(build_user_content("提亮", &[]), json!("提亮"));
        let single = build_user_content("提亮", &["data:image/jpeg;base64,AAA"]);
        assert_eq!(single.as_array().unwrap().len(), 2);

        let dual = build_user_content(
            "仿照参考图",
            &[
                "data:image/jpeg;base64,CURRENT",
                "data:image/jpeg;base64,REF",
            ],
        );
        let arr = dual.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[1]["image_url"]["url"], "data:image/jpeg;base64,CURRENT");
        assert_eq!(arr[2]["image_url"]["url"], "data:image/jpeg;base64,REF");

        let mut cfg = Config::default();
        cfg.model = "custom/vision-pro".into();
        cfg.models = vec!["custom/vision-pro".into(), DEFAULT_MODEL.into()];
        let list = list_configured_models(&cfg);
        assert_eq!(list[0], "custom/vision-pro");
        assert_eq!(
            list.iter().filter(|m| m.as_str() == DEFAULT_MODEL).count(),
            1
        );
    }
}

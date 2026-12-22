//! Bridge between the Rust renderer and the packaged, isolated image worker.
//! Inputs are rendered into a new local workspace. Only a completed output
//! is copied to the requested location, never overwriting an existing file.
use crate::{
    batch::{self, BatchOptions},
    io::{self, ExportSettings, Format},
    project::Project,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};

pub struct Input {
    pub path: PathBuf,
    pub options: BatchOptions,
}
impl Input {
    pub fn source(path: PathBuf) -> Self {
        Self {
            path,
            options: BatchOptions {
                working_px: crate::project::ORIGINAL_SIZE,
                ..Default::default()
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    Hdr,
    Pano,
    HdrPano,
    Proof,
    Print,
    Perspective,
}

#[derive(Clone, Debug, Serialize)]
pub struct Request {
    pub kind: Action,
    pub align: bool,
    pub crop: bool,
    pub deghost: u8,
    pub strength: u8,
    pub ev: Vec<f32>,
    pub bracket: u8,
    pub projection: String,
    pub focal: f32,
    pub icc: Option<PathBuf>,
    pub relative: bool,
    pub gamut: bool,
    pub paper: bool,
    pub sheet: String,
    pub rows: u8,
    pub columns: u8,
    pub margin: u8,
    pub landscape: bool,
    pub numbers: bool,
    pub fill: bool,
    pub dpi: u16,
    pub sharpen: u8,
    pub long_edge: u32,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            kind: Action::Hdr,
            align: true,
            crop: true,
            deghost: 65,
            strength: 65,
            ev: vec![],
            bracket: 3,
            projection: "plane".into(),
            focal: 0.9,
            icc: None,
            relative: true,
            gamut: false,
            paper: true,
            sheet: "a4".into(),
            rows: 3,
            columns: 2,
            margin: 8,
            landscape: false,
            numbers: true,
            fill: false,
            dpi: 300,
            sharpen: 35,
            long_edge: 0,
        }
    }
}

impl Request {
    pub fn check(&self, count: usize, ext: &str) -> Result<(), String> {
        let allowed = match self.kind {
            Action::Hdr => {
                (2..=12).contains(&count)
                    && matches!(ext, "tif" | "tiff" | "png" | "jpg" | "jpeg" | "hdr")
            }
            Action::Pano => {
                (2..=16).contains(&count) && matches!(ext, "tif" | "tiff" | "png" | "jpg" | "jpeg")
            }
            Action::HdrPano => {
                (2..=9).contains(&self.bracket)
                    && count % self.bracket as usize == 0
                    && (2..=16).contains(&(count / self.bracket as usize))
                    && matches!(ext, "tif" | "tiff" | "png" | "jpg" | "jpeg")
            }
            Action::Print => {
                (1..=480).contains(&count)
                    && matches!(ext, "pdf" | "jpg")
                    && (1..=10).contains(&self.rows)
                    && (1..=8).contains(&self.columns)
                    && matches!(self.dpi, 150 | 240 | 300)
                    && matches!(self.sheet.as_str(), "a4" | "a3" | "letter" | "6inch")
            }
            Action::Proof => {
                count == 1 && ext == "png" && self.icc.as_ref().is_some_and(|p| p.is_file())
            }
            Action::Perspective => count == 1 && ext.is_empty(),
        };
        if !allowed {
            return Err("请检查照片数量、输出格式、分组和打印配置。HDR 需要 2–12 张，全景需要 2–16 张，打样需要 ICC 文件和 PNG 输出".into());
        }
        if self.strength > 100
            || self.deghost > 100
            || !matches!(self.projection.as_str(), "plane" | "cylinder" | "sphere")
            || !(0.35..=6.).contains(&self.focal)
            || self.long_edge > 30000
            || !self.ev.is_empty()
                && (self.kind != Action::Hdr
                    || self.ev.len() != count
                    || self.ev.iter().any(|n| !(-20.0..=20.).contains(n)))
        {
            return Err("合成参数无效，曝光列表需与输入照片一一对应".into());
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub output: Option<PathBuf>,
    pub result: Value,
}
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..40 {
            let root = std::env::temp_dir().join(format!(
                "LumaIsle-lab-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&root) {
                Ok(()) => return Ok(Self(root)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("无法创建临时目录，{e}")),
            }
        }
        Err("无法分配独立的处理目录".into())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub fn runtime() -> Result<PathBuf, String> {
    let d = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("lab");
    if !d.join("python.exe").is_file() || !d.join("main.py").is_file() {
        return Err("未找到随应用发布的 lab 组件，请完整解压便携包".into());
    }
    Ok(d)
}
fn text<T: Read + Send + 'static>(
    r: T,
    limit: u64,
) -> std::thread::JoinHandle<Result<Vec<u8>, String>> {
    std::thread::spawn(move || {
        let mut out = vec![];
        r.take(limit + 1)
            .read_to_end(&mut out)
            .map_err(|e| e.to_string())?;
        if out.len() as u64 > limit {
            return Err("处理结果超过上限".into());
        }
        Ok(out)
    })
}

fn invoke(req: &Value, stop: &AtomicBool) -> Result<Value, String> {
    let lab = runtime()?;
    let mut cmd = Command::new(lab.join("python.exe"));
    cmd.args(["-I", "-B", "-X", "utf8", "main.py"])
        .current_dir(&lab)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let data = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    if data.len() > 2 * 1024 * 1024 {
        return Err("请求过大，请分批处理".into());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动本机摄影工具，{e}"))?;
    let stdout = text(child.stdout.take().unwrap(), 16 * 1024 * 1024);
    let stderr = text(child.stderr.take().unwrap(), 128 * 1024);
    let result = child.stdin.take().unwrap().write_all(&data);
    let since = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if stop.load(Ordering::Acquire)
            || since.elapsed() > Duration::from_secs(1800)
            || result.is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if stop.load(Ordering::Relaxed) {
                "已取消本次操作"
            } else {
                "摄影工具超时或请求未送达"
            }
            .into());
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let out = stdout.join().map_err(|_| "处理结果读取中断")??;
    let err = stderr.join().map_err(|_| "错误信息读取中断")??;
    let value: Value = serde_json::from_slice(&out).map_err(|_| {
        format!(
            "摄影组件未返回有效结果。{}",
            String::from_utf8_lossy(&err)
                .chars()
                .take(270)
                .collect::<String>()
        )
    })?;
    if let Some(e) = value["error"].as_str() {
        return Err(e.to_owned());
    }
    if !status.success() {
        return Err("摄影组件已停止".into());
    }
    Ok(value)
}
pub fn run(
    inputs: Vec<Input>,
    dest: Option<&Path>,
    request: &Request,
    stop: &AtomicBool,
    progress: impl Fn(usize, usize),
) -> Result<Report, String> {
    let ext = dest
        .and_then(Path::extension)
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let count = inputs.len();
    request.check(count, &ext)?;
    runtime()?;
    let work = Scratch::new()?;
    let mut files = Vec::new();
    let mut pixels = 0u64;
    for (i, mut input) in inputs.into_iter().enumerate() {
        if stop.load(Ordering::Acquire) {
            return Err("已取消本次操作".into());
        }
        progress(i, count);
        let opts = &mut input.options;
        let edge = match request.kind {
            Action::Perspective => 1450,
            Action::Proof => {
                if request.long_edge == 0 {
                    2400
                } else {
                    request.long_edge.min(9000)
                }
            }
            Action::Print => {
                let w = match request.sheet.as_str() {
                    "a3" => 420.,
                    "6inch" => 152.4,
                    _ => 297.,
                };
                ((request.dpi as f32 * w / 25.4).ceil() as u32).min(5200)
            }
            _ => request.long_edge,
        };
        opts.working_px = if edge == 0 {
            crate::project::ORIGINAL_SIZE
        } else {
            edge
        };
        opts.selection = None;
        let graded = matches!(request.kind, Action::Proof | Action::Print);
        opts.export = ExportSettings {
            format: if graded { Format::Png } else { Format::Tiff },
            keep_exif: false,
            tiff_16_bit: !graded,
            ..Default::default()
        };
        let source = io::load_edit(&input.path, &opts.raw)?;
        let rendered = batch::render_owned(source, opts)?;
        pixels = pixels.saturating_add((rendered.width * rendered.height) as u64);
        if pixels > 720_000_000 {
            return Err("本批临时图像超过 7.2 亿像素，请分批处理或缩短长边".into());
        }
        let f = work
            .0
            .join(format!("{i}.{}", if graded { "png" } else { "tif" }));
        fs::write(&f, rendered.bytes).map_err(|e| format!("无法暂存画面，{e}"))?;
        files.push(f);
    }
    progress(count, count);
    let file = work.0.join(format!("result.{ext}"));
    let mut data = serde_json::to_value(request).map_err(|e| e.to_string())?;
    if let Some(icc) = &request.icc {
        data["icc"] = json!(std::path::absolute(icc).map_err(|e| e.to_string())?);
    }
    data["files"] = json!(files);
    data["out"] = json!(file);
    let result = invoke(&data, stop)?;
    if stop.load(Ordering::Acquire) {
        return Err("已取消本次操作".into());
    }
    let output = if let Some(path) = dest {
        if !fs::symlink_metadata(&file)
            .is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= 1024 * 1024 * 1024)
        {
            return Err("未生成有效输出".into());
        }
        let bytes = fs::read(&file).map_err(|e| e.to_string())?;
        Some(batch::write_new_output(path, &bytes)?)
    } else {
        None
    };
    Ok(Report { output, result })
}

#[derive(Deserialize)]
struct CatalogItem {
    path: PathBuf,
    rating: u8,
    label: String,
    copy: u32,
    info: crate::xmp::Metadata,
    develop: BTreeMap<String, String>,
}
#[derive(Deserialize)]
struct Page {
    rows: Vec<CatalogItem>,
    total: usize,
    offset: usize,
    page: usize,
    missing: usize,
    skipped: usize,
}
#[derive(Serialize,Deserialize)]
pub struct Catalog {
    pub total: usize,
    pub offset: usize,
    pub page: usize,
    pub missing: usize,
    pub skipped: usize,
    pub warnings: usize,
    pub projects: Vec<Project>,
}
pub fn save_collection(docs:&[Project],dest:&Path,stop:&AtomicBool)->Result<PathBuf,String>{
    if !dest.extension().is_some_and(|e|e.eq_ignore_ascii_case("lumalib"))||docs.is_empty(){
        return Err("请选择新建 .lumalib 文件并至少加入一张照片".into());
    }
    let tmp=Scratch::new()?;
    let rows=tmp.0.join("rows.ndjson");
    let mut sink=std::io::BufWriter::new(fs::File::create(&rows).map_err(|e|e.to_string())?);
    let mut base=docs[0].source.parent();
    for doc in docs{
        if stop.load(Ordering::Acquire){return Err("已取消".into())}
        if doc.version!=1 || !doc.source.is_absolute()||!batch::is_image(&doc.source){return Err("目录中存在无效工程或不支持的源文件".into())}
        while base.is_some_and(|root|!doc.source.starts_with(root)){base=base.and_then(Path::parent);}
        serde_json::to_writer(&mut sink,doc).map_err(|e|e.to_string())?;
        sink.write_all(b"\n").map_err(|e|e.to_string())?;
    }
    sink.flush().map_err(|e|e.to_string())?;
    drop(sink);
    let out=tmp.0.join("new.lumalib");
    let data=invoke(&json!({"kind":"new-collection","out":out,"records":rows,"base":base}),stop)?;
    if data["count"].as_u64()!=Some(docs.len()as u64)||stop.load(Ordering::Acquire){
        return Err("目录保存未完成".into())
    }
    if fs::metadata(&out).map_err(|e|e.to_string())?.len()>512*1024*1024{
        return Err("目录超过 512 MiB，请按项目分批保存".into());
    }
    batch::write_new_output(dest,&fs::read(out).map_err(|e|e.to_string())?)
}

pub fn catalog(
    path: &Path,
    root: Option<&Path>,
    offset: usize,
    limit: usize,
    stop: &AtomicBool,
) -> Result<Catalog, String> {
    let catalog = std::path::absolute(path).map_err(|e| e.to_string())?;
    let root = root
        .map(std::path::absolute)
        .transpose()
        .map_err(|e| e.to_string())?;
    if catalog.extension().is_some_and(|e|e.eq_ignore_ascii_case("lumalib")){
        use std::io::BufRead;
        let tmp=Scratch::new()?;
        let file=tmp.0.join("projects.ndjson");
        let result=invoke(&json!({"kind":"collection","catalog":catalog,"root":root,"offset":offset,"limit":limit,"records":file}),stop)?;
        let mut info:Catalog=serde_json::from_value(result).map_err(|e|e.to_string())?;
        let input=fs::File::open(file).map_err(|e|e.to_string())?;
        for line in std::io::BufReader::new(input).lines(){
            let doc:Project=serde_json::from_str(&line.map_err(|e|e.to_string())?).map_err(|e|format!("目录工程错误，{e}"))?;
            if !doc.source.is_absolute() || !batch::is_image(&doc.source)||doc.raw.validate().is_err(){
                info.skipped+=1;
                continue;
            }
            info.projects.push(doc);
        }
        return Ok(info);
    }
    let value = invoke(
        &json!({"kind":"catalog","catalog":catalog,"root":root,"offset":offset,"limit":limit}),
        stop,
    )?;
    let list: Page = serde_json::from_value(value).map_err(|e| format!("目录条目无法读取，{e}"))?;
    let mut warnings = 0;
    let mut projects = Vec::new();
    for row in list.rows {
        if !row.path.is_absolute() || !batch::is_image(&row.path) {
            continue;
        }
        let mut doc = Project::new(row.path);
        doc.rating = row.rating.min(5);
        doc.variant = row.copy;
        doc.metadata = row.info;
        let label = row.label.to_ascii_lowercase();
        if matches!(
            label.as_str(),
            "red" | "green" | "blue" | "yellow" | "purple"
        ) {
            doc.color_tag = Some(label);
        }
        match crate::xmp::Edit::from_develop(&row.develop) {
            Ok(edit) => {
                if !edit.ignored.is_empty() {
                    warnings += 1;
                }
                if edit.apply(&mut doc, true).is_err() {
                    warnings += 1;
                }
            }
            Err(_) => warnings += 1,
        }
        projects.push(doc);
    }
    Ok(Catalog {
        total: list.total,
        offset: list.offset,
        page: list.page,
        missing: list.missing,
        skipped: list.skipped,
        warnings,
        projects,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_counts_file_types_and_parameters_stop_before_decode() {
        let mut r = Request::default();
        assert!(r.check(2, "tif").is_ok());
        assert!(r.check(1, "tif").is_err());
        assert!(r.check(3, "rw2").is_err());
        r.ev = vec![1., f32::NAN];
        assert!(r.check(2, "hdr").is_err());
        r.ev.clear();
        r.kind = Action::HdrPano;
        assert!(r.check(5, "tiff").is_err());
        assert!(r.check(6, "tiff").is_ok());
        r.kind = Action::Print;
        assert!(r.check(1, "pdf").is_ok());
        r.rows = 0;
        assert!(r.check(1, "pdf").is_err());
        r.kind = Action::Proof;
        assert!(r.check(1, "png").is_err());
    }
}

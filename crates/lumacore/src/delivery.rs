//! Commercial series review. Work on immutable per-photo recipes, then require
//! a fresh source check before applying or delivering the approved subset.
use crate::{
    batch::{self, BatchOptions},
    engine,
    image::ImageF,
    io::{self, Format},
    project::Project,
    series::Reading,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub match_exposure: bool,
    pub check_skin: bool,
    pub inherit_lut: bool,
    pub inherit_tone: bool,
    pub inherit_wb: bool,
    pub inherit_smart: bool,
    pub strength: u8,
    pub max_light_gap: f32,
    pub max_new_clipping: f32,
    pub max_scene_distance: f32,
    pub min_long_edge: u32,
    pub web: bool,
    pub proof: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            match_exposure: true,
            check_skin: false,
            inherit_lut: true,
            inherit_tone: true,
            inherit_wb: false,
            inherit_smart: true,
            strength: 80,
            max_light_gap: 0.085,
            max_new_clipping: 0.01,
            max_scene_distance: 0.28,
            min_long_edge: 0,
            web: true,
            proof: true,
        }
    }
}
impl Policy {
    pub fn validate(&self) -> Result<(), String> {
        if self.strength > 100
            || !(0.0..=1.).contains(&self.max_light_gap)
            || !(0.0..=1.).contains(&self.max_new_clipping)
            || !(0.01..=3.).contains(&self.max_scene_distance)
        {
            return Err("复核阈值或匹配力度超出范围".into());
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct Frame {
    pub path: PathBuf,
    pub group: u32,
    pub standard: bool,
    pub options: BatchOptions,
    pub lut: Option<PathBuf>,
    pub expected_hash: Option<String>,
    pub preview_only: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Issue {
    pub code: &'static str,
    pub reason: String,
    /// Point on the cropped output when the problem has a meaningful location.
    pub point: Option<[f32; 2]>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Summary {
    pub number: usize,
    pub file: String,
    pub group: u32,
    pub standard: bool,
    pub before: Option<Reading>,
    pub after: Option<Reading>,
    pub standard_light: Option<f32>,
    pub correction: f32,
    pub dimensions: Option<[u32; 2]>,
    pub issues: Vec<Issue>,
    pub blocked: bool,
}
impl Summary {
    fn new(index: usize, frame: &Frame) -> Self {
        Self {
            number: index + 1,
            file: frame
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            group: frame.group,
            standard: frame.standard,
            before: None,
            after: None,
            standard_light: None,
            correction: 0.,
            dimensions: None,
            issues: Vec::new(),
            blocked: false,
        }
    }
    fn issue(&mut self, code: &'static str, reason: impl Into<String>, point: Option<[f32; 2]>) {
        self.issues.push(Issue {
            code,
            reason: reason.into(),
            point,
        });
    }
    pub fn ready(&self) -> bool {
        !self.blocked && self.issues.is_empty()
    }
}

pub struct Row {
    pub summary: Summary,
    pub frame: Frame,
    pub preview: Option<Vec<u8>>,
    pub selected: bool,
    pub changed: bool,
    dependencies: Vec<(PathBuf, String)>,
}
impl Row {
    fn broken(index: usize, frame: Frame, error: String) -> Self {
        let mut summary = Summary::new(index, &frame);
        summary.blocked = true;
        summary.issue("input", error, None);
        Self {
            summary,
            frame,
            preview: None,
            selected: false,
            changed: false,
            dependencies: Vec::new(),
        }
    }
    pub fn verify(&self) -> Result<(), String> {
        if self.summary.blocked {
            return Err(format!("第 {} 张无法交付", self.summary.number));
        }
        for (path, expected) in &self.dependencies {
            if Project::source_digest(path)? != *expected {
                return Err(format!(
                    "第 {} 张原片或依赖已变更，请重新复测",
                    self.summary.number
                ));
            }
        }
        Ok(())
    }
}

fn fingerprint(frame: &Frame) -> Result<Vec<(PathBuf, String)>, String> {
    let mut project = Project {
        source: frame.path.clone(),
        raw: frame.options.raw.clone(),
        params: frame.options.params.clone(),
        cube: frame.lut.clone(),
        export: frame.options.export.clone(),
        ..Default::default()
    };
    let mut seen = BTreeSet::new();
    let mut list = Vec::new();
    for (kind, path) in project.asset_paths_mut() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let hash = Project::source_digest(path).map_err(|_| {
            format!(
                "缺少或无法读取{kind} · {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        })?;
        if kind == "原图"
            && frame
                .expected_hash
                .as_ref()
                .is_some_and(|saved| saved != &hash)
        {
            return Err("原片与工程记录的内容不符".into());
        }
        list.push((path.clone(), hash));
    }
    if list.is_empty() {
        return Err("工程没有原片".into());
    }
    Ok(list)
}

fn inherit(frame: &mut Frame, standard: &Frame, p: &Policy) {
    let src = &standard.options;
    let dst = &mut frame.options;
    if p.inherit_lut {
        dst.cube = src.cube.clone();
        frame.lut = standard.lut.clone();
        dst.params.cube_intensity = src.params.cube_intensity;
    }
    if p.inherit_tone {
        dst.params.sync_groups(&src.params, &[16, 17, 18]);
    }
    if p.inherit_wb {
        dst.params.sewn_c = src.params.sewn_c;
        dst.params.sediao_c = src.params.sediao_c;
    }
    if p.inherit_smart {
        dst.params.smart_grade = src.params.smart_grade.clone();
    }
}

fn render_preview(base: &ImageF, options: &BatchOptions) -> Result<ImageF, String> {
    let assets = engine::Assets {
        working_space: options.raw.working_space,
        cube: options.cube.clone(),
        texture_model: options.texture_model.clone(),
        hair_model: options.hair_model.clone(),
        facemesh_model: options.facemesh_model.clone(),
        bg_model: options.bg_model.clone(),
        reference: options.reference.clone(),
    };
    let scale = (base.w.max(base.h) as f32 / options.working_px.clamp(1, 6000) as f32).min(1.);
    let mut display=engine::process(
        base,
        &options.params,
        &assets,
        scale,
        &options.liquify,
        options.anchors.as_ref(),
    )?;
    crate::working_rgb::convert(&mut display,options.raw.working_space,io::ColorSpace::Srgb)?;
    Ok(display)
}

/// Locate the tile with the largest concentration of clipped channels or
/// blocked shadows. No face coordinates or subject identifiers are stored.
fn trouble(im: &ImageF, high: bool) -> [f32; 2] {
    let mut cells = [0u32; 64];
    for i in 0..im.n() {
        let rgb = im.get(i);
        let flag = if high {
            rgb.iter().any(|&c| c > 0.993)
        } else {
            rgb.iter().all(|&c| c < 0.05)
        };
        if flag {
            cells[(i / im.w * 8 / im.h) * 8 + (i % im.w * 8 / im.w)] += 1;
        }
    }
    let cell = cells
        .iter()
        .enumerate()
        .max_by_key(|(_, n)| **n)
        .map_or(0, |(i, _)| i);
    [
        (cell % 8) as f32 / 8. + 0.0625,
        (cell / 8) as f32 / 8. + 0.0625,
    ]
}

fn review_one(
    index: usize,
    mut frame: Frame,
    standard: Option<&Row>,
    policy: &Policy,
) -> Result<Row, String> {
    let mut report = Summary::new(index, &frame);
    let mut dependencies = fingerprint(&frame)?;
    let source = io::load_edit(&frame.path, &frame.options.raw)?;
    let size = batch::export_size(
        (source.img.w, source.img.h),
        &frame.options.crop,
        frame.options.working_px,
        &frame.options.export,
    )?;
    report.dimensions = Some([size.output.0 as u32, size.output.1 as u32]);
    if size.output.0.max(size.output.1) < policy.min_long_edge as usize {
        report.issue(
            "size",
            format!("长边低于 {} 像素", policy.min_long_edge),
            None,
        );
    }
    if frame.preview_only {
        report.issue("proxy", "原片缺失，当前为拾帧预览图", None);
    }
    let base = source.working(1200);
    drop(source);
    let crop = &frame.options.crop;
    let base = if crop.is_identity() || !crop.fits(base.w as f32 / base.h as f32) {
        base.fit_within(800)
    } else {
        crop.apply(&base).fit_within(800)
    };
    let old = frame.options.params.clone();
    let original_lut = frame.lut.clone();
    let before_image = render_preview(&base, &frame.options)?;
    let before = Reading::from_image(&before_image, policy.check_skin)?;
    let mut after = before.clone();
    let mut result = before_image;
    if let Some(s) = standard {
        let reference = s
            .summary
            .after
            .as_ref()
            .ok_or("标准片不可用，请更换后重试")?;
        report.standard_light = Some(reference.light);
        if s.summary
            .issues
            .iter()
            .any(|i| matches!(i.code, "highlights" | "shadows" | "proxy" | "skin_missing"))
        {
            report.issue("standard", "标准片存在风险，请先检查本组光线及原片", None);
        }
        if policy.check_skin && (before.skin.is_none() || reference.skin.is_none()) {
            report.issue("skin_missing", "没有足够可靠的面部肤色样本", None);
        }
        inherit(&mut frame, &s.frame, policy);
        if original_lut != frame.lut {
            for pair in fingerprint(&frame)? {
                if !dependencies.contains(&pair) {
                    dependencies.push(pair)
                }
            }
        }
        if old != frame.options.params || original_lut != frame.lut {
            result = render_preview(&base, &frame.options)?;
            after = Reading::from_image(&result, policy.check_skin)?;
        }
        let distance = after.distance(reference);
        if distance > policy.max_scene_distance {
            report.issue("scene", format!("场景差异 {:.2}，建议分组", distance), None);
        } else {
            let mut adjustment =
                after.correction(reference, policy.match_exposure, policy.check_skin);
            if policy.check_skin
                && before.skin.is_some()
                && reference.skin.is_some()
                && after.skin.is_none()
            {
                report.issue("skin_missing", "同步后肤色样本不足，请检查人物区域", None);
            }
            if frame.options.params.local_layers.len() > 62
                && (adjustment.warmth != 0.
                    || adjustment.tint != 0.
                    || adjustment.skin_exposure != 0.)
            {
                report.issue("layers", "局部图层数量接近上限，跳过肤色处理", None);
                adjustment.warmth = 0.;
                adjustment.tint = 0.;
                adjustment.skin_exposure = 0.;
            }
            if adjustment.active() && policy.strength > 0 {
                let mut proposed = frame.options.clone();
                adjustment.apply(&mut proposed.params, policy.strength as f32 / 100.);
                let attempt = render_preview(&base, &proposed)?;
                let fresh = Reading::from_image(&attempt, policy.check_skin)?;
                let light = |r: &Reading| {
                    if policy.match_exposure {
                        (r.light - reference.light).abs()
                    } else {
                        0.
                    }
                };
                let skin = |r: &Reading| r.skin_distance(reference).unwrap_or(0.);
                let gain = light(&after) - light(&fresh) + 0.3 * (skin(&after) - skin(&fresh));
                if fresh.clipping > after.clipping + policy.max_new_clipping {
                    report.issue(
                        "clipping_risk",
                        "曝光补偿会增加高光截断，已跳过",
                        Some(trouble(&attempt, true)),
                    );
                } else if skin(&fresh) > skin(&after) + 0.015
                    || (after.skin.is_some() && fresh.skin.is_none())
                {
                    report.issue("skin_risk", "肤色补偿复测未通过，已跳过", None);
                } else if gain > 0.0002 && light(&fresh) <= light(&after) + 0.006 {
                    report.correction =
                        proposed.params.exposure_c - frame.options.params.exposure_c;
                    frame.options = proposed;
                    after = fresh;
                    result = attempt;
                }
            }
        }
        if policy.match_exposure && (after.light - reference.light).abs() > policy.max_light_gap {
            report.issue(
                "light",
                format!(
                    "与标准片亮度差 {:.1}%",
                    100. * (after.light - reference.light).abs()
                ),
                None,
            );
        }
        if policy.check_skin
            && after.skin_distance(reference).is_some_and(|e| {
                e > 0.12 || e > before.skin_distance(reference).unwrap_or(e) + 0.015
            })
        {
            report.issue("skin", "肤色与标准片有偏差", None);
        }
    } else if policy.check_skin && after.skin.is_none() {
        report.issue("skin_missing", "标准片缺少可靠的面部肤色样本", None);
    }
    if after.clipping > before.clipping + policy.max_new_clipping
        || after.clipping > 0.10
        || after.light > 0.94
    {
        report.issue(
            "highlights",
            format!("高光截断 {:.1}%", after.clipping * 100.),
            Some(trouble(&result, true)),
        );
    }
    if after.light < 0.06 {
        report.issue("shadows", "画面接近全黑", Some(trouble(&result, false)));
    }
    if frame
        .options
        .params
        .local_layers
        .iter()
        .any(|l| l.style_lock)
        && (old != frame.options.params || original_lut != frame.lut)
    {
        report.issue("locked", "含受保护的局部选区，请检查全局改动", None);
    }
    let changed = old != frame.options.params || original_lut != frame.lut;
    report.before = Some(before);
    report.after = Some(after);
    let preview = io::encode(
        &result.fit_within(540),
        &io::ExportSettings {
            format: Format::Jpg,
            quality: 92,
            keep_exif: false,
            ..Default::default()
        },
        None,
    )?;
    Ok(Row {
        selected: report.ready(),
        summary: report,
        frame,
        preview: Some(preview),
        changed,
        dependencies,
    })
}

pub fn review(
    frames: Vec<Frame>,
    policy: &Policy,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize),
) -> Result<Vec<Row>, String> {
    policy.validate()?;
    if frames.is_empty() {
        return Err("请先添加照片".into());
    }
    let mut map = BTreeMap::new();
    for (index, f) in frames.iter().enumerate() {
        if f.group == 0 {
            return Err("组号必须从 1 开始".into());
        }
        if f.standard && map.insert(f.group, index).is_some() {
            return Err(format!("第 {} 组只能选一张标准片", f.group));
        }
    }
    if frames.iter().any(|f| !map.contains_key(&f.group)) {
        return Err("请为每一组选定标准片".into());
    }
    let mut indices: Vec<_> = (0..frames.len()).collect();
    indices.sort_by_key(|&i| !frames[i].standard);
    let mut rows = BTreeMap::new();
    for (done, i) in indices.into_iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Err("已停止组照复测".into());
        }
        let f = frames[i].clone();
        let standard = if f.standard {
            None
        } else {
            Some(rows.get(&map[&f.group]).ok_or("标准片无效")?)
        };
        let result = review_one(i, f.clone(), standard, policy);
        rows.insert(i, result.unwrap_or_else(|e| Row::broken(i, f, e)));
        progress(done + 1);
    }
    Ok(rows.into_values().collect())
}

#[derive(Clone, Debug, Serialize)]
pub struct Product {
    pub file: String,
    pub width: usize,
    pub height: usize,
    pub sha256: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct Receipt {
    pub row: Summary,
    pub status: &'static str,
    pub products: Vec<Product>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Manifest {
    pub version: &'static str,
    pub delivered: usize,
    pub failed: usize,
    pub skipped: usize,
    pub cancelled: bool,
    pub rows: Vec<Receipt>,
}

fn write_new(path: &Path, content: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("无法创建交付文件 · {e}"))?;
    f.write_all(content)
        .and_then(|_| f.sync_all())
        .map_err(|e| format!("交付写入失败 · {e}"))
}

fn save_products(
    row: &Row,
    root: &Path,
    policy: &Policy,
    records: &mut Vec<Product>,
) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    row.verify()?;
    let source = io::load_edit(&row.frame.path, &row.frame.options.raw)?;
    let shot = format!("G{:02}-{:04}", row.summary.group, row.summary.number);
    let mut products = Vec::new();
    for (enabled, folder, limit, quality) in [
        (true, "masters", 0, 0),
        (policy.web, "web", 2048, 90),
        (policy.proof, "proofs", 960, 82),
    ] {
        if !enabled {
            continue;
        }
        let mut options = row.frame.options.clone();
        if limit != 0 {
            let e = &mut options.export;
            e.format = Format::Jpg;
            e.color_space = io::ColorSpace::Srgb;
            e.quality = quality;
            e.keep_exif = false;
            e.tiff_16_bit = false;
            e.super_resolution = false;
            e.realplksr = false;
            e.long_edge = Some(e.long_edge.unwrap_or(limit).min(limit));
            if e.output_sharpen != io::OutputSharpen::Off {
                e.output_sharpen = io::OutputSharpen::Screen
            }
        }
        let filename = format!("{folder}/{shot}.{}", options.export.format.extension());
        let encoded = batch::render(&source, &options)?;
        if limit == 0
            && row.summary.dimensions != Some([encoded.width as u32, encoded.height as u32])
        {
            return Err("成片尺寸与复测记录不符".into());
        }
        let entry = Product {
            file: filename,
            width: encoded.width,
            height: encoded.height,
            sha256: format!("{:x}", Sha256::digest(&encoded.bytes)),
        };
        products.push((entry, encoded.bytes));
    }
    row.verify()?;
    for (record, bytes) in products {
        let path = root.join(&record.file);
        write_new(&path, &bytes)?;
        if Project::source_digest(&path)? != record.sha256 {
            return Err("成片写入后校验不一致".into());
        }
        records.push(record);
    }
    Ok(())
}

fn escaped(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn contact_sheet(manifest: &Manifest) -> String {
    use std::fmt::Write;
    let mut html = String::from(
        r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src 'self' file:; style-src 'unsafe-inline'"><title>光屿 · 组照交付</title><style>body{color:#e7e7e9;background:#141519;font:15px/1.65 system-ui,sans-serif;margin:4vw auto;width:92%;max-width:1250px}h1{font-weight:600;margin:0}main{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(268px,100%),1fr));gap:18px;margin-top:26px}article{background:#202329;border:1px solid #343843;border-radius:10px;padding:16px;overflow-wrap:anywhere}img{height:208px;width:100%;object-fit:contain;background:#121315;border-radius:6px}a{color:#98cbff;margin-right:16px}small{color:#a9b0be}p{color:#f0c58d}strong{display:block;font-weight:600;margin-bottom:8px}</style><body><h1>组照交付</h1>"#,
    );
    let _=write!(html,"<div>已交付 {} 张　跳过 {} 张　失败 {} 张</div><small>光屿修图 {} · 完整校验值见 manifest.json</small><main>",manifest.delivered,manifest.skipped,manifest.failed,manifest.version);
    for receipt in &manifest.rows {
        let s = &receipt.row;
        let state = match receipt.status {
            "delivered" => "已交付",
            "approved" => "复核后交付",
            "failed" => "失败",
            "review" => "待复核",
            "blocked" => "不可用",
            "cancelled" => "已取消",
            _ => "已跳过",
        };
        let _ = write!(
            html,
            "<article><small>组 {:02} · {:04} · {} {}</small><strong>{}</strong>",
            s.group,
            s.number,
            state,
            if s.standard { "· 标准片" } else { "" },
            escaped(&s.file)
        );
        if let Some(thumb) = receipt
            .products
            .iter()
            .rev()
            .find(|p| p.file.ends_with(".jpg") || p.file.ends_with(".png"))
        {
            let _ = write!(
                html,
                r#"<img loading="lazy" src="{}" alt="交付预览">"#,
                thumb.file
            );
        }
        for issue in &s.issues {
            let _ = write!(html, "<p>{}</p>", escaped(&issue.reason));
        }
        if let Some(e) = &receipt.error {
            let _ = write!(html, "<p>{}</p>", escaped(e));
        }
        for product in &receipt.products {
            let kind = if product.file.starts_with("masters/") {
                "成片"
            } else if product.file.starts_with("web/") {
                "网络"
            } else {
                "小样"
            };
            let _ = write!(
                html,
                r#"<a href="{}">{}</a><small>{} × {}</small><br>"#,
                product.file, kind, product.width, product.height
            );
        }
        html.push_str("</article>");
    }
    html.push_str("</main></body></html>");
    html
}

/// Even a standard omitted from the export supplied measurements and possibly
/// a recipe. A changed reference invalidates the selected group.
pub fn verify_selection(rows: &[Row], cancel: &AtomicBool) -> Result<(), String> {
    let groups: BTreeSet<_> = rows
        .iter()
        .filter(|r| r.selected)
        .map(|r| r.summary.group)
        .collect();
    for row in rows
        .iter()
        .filter(|r| r.selected || r.summary.standard && groups.contains(&r.summary.group))
    {
        if cancel.load(Ordering::Acquire) {
            return Err("已停止交付".into());
        }
        row.verify()?;
    }
    Ok(())
}

/// The destination is always a brand new directory. Every delivered file is
/// hashed again after writing. Failed, held and cancelled frames are accounted
/// for separately and never silently counted as successful.
pub fn deliver(
    rows: &[Row],
    policy: &Policy,
    target: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize),
) -> Result<Manifest, String> {
    policy.validate()?;
    if rows.is_empty() {
        return Err("没有组照复测结果".into());
    }
    if target.try_exists().map_err(|e| e.to_string())? {
        return Err("交付目录已存在，请换用新目录".into());
    }
    if !rows.iter().any(|r| r.selected) {
        return Err("请先勾选要交付的照片".into());
    }
    verify_selection(rows, cancel)?;
    fs::create_dir(target).map_err(|e| format!("无法新建交付目录 · {e}"))?;
    for (enabled, dir) in [
        (true, "masters"),
        (policy.web, "web"),
        (policy.proof, "proofs"),
    ] {
        if enabled {
            fs::create_dir(target.join(dir)).map_err(|e| format!("无法新建交付子目录 · {e}"))?
        }
    }
    let mut manifest = Manifest {
        version: env!("CARGO_PKG_VERSION"),
        delivered: 0,
        failed: 0,
        skipped: 0,
        cancelled: false,
        rows: Vec::new(),
    };
    for (i, row) in rows.iter().enumerate() {
        let s = &row.summary;
        let mut receipt = Receipt {
            row: s.clone(),
            status: "skipped",
            products: Vec::new(),
            error: None,
        };
        if !row.selected {
            receipt.status = if s.blocked {
                "blocked"
            } else if !s.ready() {
                "review"
            } else {
                "skipped"
            };
            manifest.skipped += 1;
        } else if cancel.load(Ordering::Acquire) {
            receipt.status = "cancelled";
            manifest.cancelled = true;
            manifest.skipped += 1;
        } else {
            match save_products(row, target, policy, &mut receipt.products) {
                Ok(()) => {
                    receipt.status = if s.ready() { "delivered" } else { "approved" };
                    manifest.delivered += 1;
                }
                Err(error) => {
                    receipt.status = "failed";
                    receipt.error = Some(error);
                    manifest.failed += 1;
                }
            }
        }
        manifest.rows.push(receipt);
        progress(i + 1);
    }
    let mut hashes = String::new();
    for product in manifest.rows.iter().flat_map(|r| &r.products) {
        hashes.push_str(&format!("{}  {}\n", product.sha256, product.file));
    }
    write_new(&target.join("SHA256SUMS.txt"), hashes.as_bytes())?;
    write_new(
        &target.join("manifest.json"),
        &serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    )?;
    write_new(
        &target.join("index.html"),
        contact_sheet(&manifest).as_bytes(),
    )?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::LocalLayer;
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn album(test: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!(
            "luma-pack-{}-{}-{}",
            test,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        Temp(dir)
    }
    fn picture(root: &Path, name: &str, y: f32, group: u32, standard: bool) -> Frame {
        let path = root.join(name);
        let im = ImageF::from_vec(120, 80, vec![y; 120 * 80 * 3]);
        let settings = io::ExportSettings {
            format: Format::Png,
            ..Default::default()
        };
        fs::write(&path, io::encode(&im, &settings, None).unwrap()).unwrap();
        Frame {
            path,
            group,
            standard,
            options: BatchOptions {
                export: settings,
                ..Default::default()
            },
            lut: None,
            expected_hash: None,
            preview_only: false,
        }
    }

    #[test]
    fn independent_groups_repeat_measurement_retain_local_work_and_hold_outliers() {
        let tmp = album("groups");
        let stop = AtomicBool::new(false);
        let standard = picture(&tmp.0, "甲.png", 0.49, 1, true);
        let mut match_me = picture(&tmp.0, "乙.png", 0.39, 1, false);
        match_me.options.crop.w = 0.75;
        match_me
            .options
            .params
            .local_layers
            .push(LocalLayer::default());
        let different = picture(&tmp.0, "other.png", 0.24, 3, true);
        let extreme = picture(&tmp.0, "white.png", 1., 3, false);
        let mut drift = picture(&tmp.0, "changed.png", 0.3, 3, false);
        drift.expected_hash = Some("outdated".into());
        let inputs = vec![match_me.clone(), standard, different, extreme, drift];
        let policy = Policy::default();
        let rows = review(inputs, &policy, &stop, |_| {}).unwrap();
        let first = &rows[0];
        assert!(first.changed && first.selected);
        let before = first.summary.before.as_ref().unwrap().light;
        let after = first.summary.after.as_ref().unwrap().light;
        let target = first.summary.standard_light.unwrap();
        assert!((after - target).abs() < (before - target).abs());
        assert_eq!(first.frame.options.crop, match_me.options.crop);
        assert_eq!(
            first.frame.options.params.local_layers,
            match_me.options.params.local_layers
        );
        assert_eq!(first.summary.dimensions, Some([90, 80]));
        assert!(rows[3].summary.standard_light.unwrap() < 0.3);
        assert!(rows[3]
            .summary
            .issues
            .iter()
            .any(|e| e.code == "highlights" && e.point.is_some()));
        assert!(!rows[3].selected && !rows[4].selected && rows[4].summary.blocked);
        let target = tmp.0.join("交付");
        let m = deliver(&rows, &policy, &target, &stop, |_| {}).unwrap();
        assert_eq!((m.delivered, m.failed, m.skipped), (3, 0, 2));
        for r in &m.rows[..3] {
            assert_eq!(r.products.len(), 3);
            for op in &r.products {
                let file = target.join(&op.file);
                assert_eq!(Project::source_digest(&file).unwrap(), op.sha256);
                let im = io::load(&file).unwrap().img;
                assert_eq!((im.w, im.h), (op.width, op.height));
            }
        }
        assert!(target.join("manifest.json").is_file() && target.join("index.html").is_file());
        assert!(deliver(&rows, &policy, &target, &stop, |_| {}).is_err());
        fs::write(&rows[0].frame.path, b"new bytes").unwrap();
        let other = tmp.0.join("再次交付");
        assert!(deliver(&rows, &policy, &other, &stop, |_| {}).is_err());
        assert!(!other.exists());
    }
    #[test]
    fn excluded_standard_is_required_until_the_selected_group_is_delivered() {
        let tmp = album("standard-stale");
        let stop = AtomicBool::new(false);
        let a = picture(&tmp.0, "standard.png", 0.45, 1, true);
        let b = picture(&tmp.0, "target.png", 0.46, 1, false);
        let p = Policy::default();
        let mut rows = review(vec![a, b], &p, &stop, |_| {}).unwrap();
        rows[0].selected = false;
        assert!(rows[1].selected);
        fs::write(&rows[0].frame.path, b"replaced reference").unwrap();
        assert!(deliver(&rows, &p, &tmp.0.join("never"), &stop, |_| {}).is_err());
        assert!(!tmp.0.join("never").exists());
    }
    #[test]
    fn malformed_groups_and_interruption_are_accounted_for() {
        let tmp = album("guard");
        let stop = AtomicBool::new(false);
        let a = picture(&tmp.0, "standard.png", 0.45, 1, true);
        let b = picture(&tmp.0, "target.png", 0.46, 1, false);
        let p = Policy::default();
        assert!(review(vec![b.clone()], &p, &stop, |_| {}).is_err());
        assert!(review(vec![a.clone(), a.clone()], &p, &stop, |_| {}).is_err());
        let rows = review(vec![a, b], &p, &stop, |_| {}).unwrap();
        let m = deliver(&rows, &p, &tmp.0.join("output"), &stop, |n| {
            if n == 1 {
                stop.store(true, Ordering::Release)
            }
        })
        .unwrap();
        assert!(m.cancelled);
        assert_eq!((m.delivered, m.skipped), (1, 1));
        assert_eq!(m.rows[1].status, "cancelled");
        assert_eq!(
            escaped("<img onerror='bad'>"),
            "&lt;img onerror=&#39;bad&#39;&gt;"
        );
    }
}

//! Processing many photos with one set of parameters, and the full size render that the
//! export of the window uses as well.

use std::{
    borrow::Cow,
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Serialize;
mod capacity;
mod names;

use crate::{
    crop::Crop,
    cube::CubeLut,
    engine,
    liquify::Liquify,
    reshape::Anchors,
    io::{self, ExportSettings, Source},
    params::Params,
    project::DEFAULT_WORKING_PX,
};

/// One-off PNG export from the local panel, never persisted in a recipe.
#[derive(Clone, Copy)]
pub enum SelectionPng {
    Mask(usize),
    Cutout(usize),
}

#[derive(Clone)]
pub struct BatchOptions {
    pub raw: crate::raw::Settings,
    pub selection: Option<SelectionPng>,
    pub params: Params,
    pub crop: Crop,
    pub export: ExportSettings,
    pub cube: Option<Arc<CubeLut>>,
    /// 液化: brush pushes, in image coordinates
    pub liquify: Liquify,
    /// 五官重塑 anchors; None turns the group off
    pub anchors: Option<Anchors>,
    /// Longest edge of the image the pixel sized sliders (细节, 效果) were set on
    pub working_px: u32,
    /// Worker threads; 0 means "as many as the machine allows"
    pub jobs: usize,
    /// Output name pattern: {name} original stem, {index} sequence, {date} yyyy-mm-dd
    pub name_pattern: Option<String>,
    /// 质感磨皮模型（zrdn_zg）；None 时退回经典近似
    pub texture_model: Option<Arc<std::path::PathBuf>>,
    /// 碎发模型（suif_xf）；None 时跳过碎发
    pub hair_model: Option<Arc<std::path::PathBuf>>,
    /// 人脸网格模型（478 点）；None 时妆容/染发区域退回颜色估算
    pub facemesh_model: Option<Arc<std::path::PathBuf>>,
    /// 证件照换背景模型（bgclxc）；None 时跳过第 4 组
    pub bg_model: Option<Arc<std::path::PathBuf>>,
    /// 第 3 组 AI 仿色的参考图
    pub reference: Option<Arc<crate::image::ImageF>>,
}

impl Default for BatchOptions {
    fn default() -> Self {
        Self { raw:Default::default(), selection: None, params: Params::default(), crop: Crop::default(), export: ExportSettings::default(), cube: None, liquify: Liquify::default(), anchors: None, working_px: DEFAULT_WORKING_PX, jobs: 0, name_pattern: None, texture_model: None, hair_model: None, facemesh_model: None, bg_model: None, reference: None }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct BatchReport {
    pub image_lanes: usize,
    pub done: Vec<String>,
    /// (file name, reason)
    pub failed: Vec<(String, String)>,
}

pub struct Rendered {
    pub bytes: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

impl BatchOptions {
    /// Keep an active reference-light edit replayable when the original photo
    /// is no longer available. An explicitly metered profile takes precedence.
    pub fn freeze_light(&mut self) -> Result<(),String> {
        if self.params.light_match_strength>0. && self.params.light_profile.is_none() {
            let reference=self.reference.as_deref().ok_or("请先选择参考图，或关闭光线匹配")?;
            let matte=if self.params.light_match_regions>0. {self.bg_model.as_deref().map(|p|p.as_path())}else{None};
            self.params.light_profile=Some(crate::lighting::LightProfile::measure(reference,matte)?);
        }
        Ok(())
    }
}

/// The external renderer cannot consume our non-destructive brush strokes or local masks.
/// Apply them once to its decoded result before the usual export encoder/watermark.
pub fn finish_external(image: crate::image::ImageF, options: &BatchOptions) -> Result<crate::image::ImageF, String> {
    let mut image = crate::bg::lens_blur(&image, options.bg_model.as_deref().map(|p| p.as_path()),
        &options.params)?.unwrap_or(image);
    if crate::portrait::active(&options.params) {
        if let Some(lm) = crate::portrait::detect(&image, options.facemesh_model.as_deref().map(|p| p.as_path()),
            options.anchors.as_ref().map(|a| a.nose))? {
            image = crate::portrait::apply(&image, &lm, &options.params).unwrap_or(image);
        }
    }
    let mut image = crate::liquify::try_apply(&image, &options.liquify)?.unwrap_or(image);
    crate::detail::texture_and_moire(&mut image, &options.params, 1.0);
    crate::lighting::apply_all(&mut image, &options.params, options.facemesh_model.as_deref().map(|p|p.as_path()),
        options.bg_model.as_deref().map(|p|p.as_path()),options.anchors.as_ref().map(|a|a.nose),options.reference.as_deref())?;
    let mut result = Cow::Owned(image);
    crate::local::apply_cow(
        &mut result, &options.params.local_layers,
        options.bg_model.as_deref().map(|p| p.as_path()), &mut None,
    )?;
    crate::layers::apply(&mut result,&options.params.image_layers)?;
    Ok(result.into_owned())
}

/// Processes the whole photo once, from the crop to the encoded file.
pub fn render(source: &Source, options: &BatchOptions) -> Result<Rendered, String> {
    render_cow(Cow::Borrowed(&source.img), source.exif_segment.as_deref(), options, false)
}

/// Consume a one-shot decode so later stages can reuse its full-size buffer.
pub fn render_owned(source: Source, options: &BatchOptions) -> Result<Rendered, String> {
    render_cow(Cow::Owned(source.img), source.exif_segment.as_deref(), options, true)
}

/// Exact, allocation-free dimensions for both the GUI and the export worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportSize {
    pub cropped: (usize, usize),
    pub working: (usize, usize),
    pub output: (usize, usize),
}

pub fn export_size(source: (usize, usize), crop: &Crop, working_px: u32, export: &ExportSettings)
    -> Result<ExportSize, String>
{
    let (w, h) = source;
    if w == 0 || h == 0 { return Err("原图尺寸无效".into()); }
    let cropped = if crop.fits(w as f32 / h as f32) && !crop.is_identity() {
        let (_, _, cw, ch) = crop.pixel_rect(w, h);
        if crop.rotation % 2 == 1 { (ch, cw) } else { (cw, ch) }
    } else { source };
    let edge = working_edge(cropped.0, cropped.1, working_px, export.long_edge)?;
    let working = crate::image::fit_dimensions(cropped.0, cropped.1, edge);
    let output = output_size(working, export)?;
    Ok(ExportSize { cropped, working, output })
}

fn output_size((w, h): (usize, usize), export: &ExportSettings) -> Result<(usize, usize), String> {
    let edge = export.long_edge.unwrap_or(u32::MAX).max(1) as usize;
    let (w, h) = if export.format == io::Format::Psd {
        // PSD layers share the full work canvas until their final encoding.
        let (w, h) = io::enhance::dimensions(w, h, export)?;
        crate::image::fit_dimensions(w, h, edge)
    } else {
        let (w, h) = crate::image::fit_dimensions(w, h, edge);
        io::enhance::dimensions(w, h, export)?
    };
    if export.format == io::Format::Psd && w.max(h) > 30000 {
        return Err("PSD 边长不得超过 30000 像素".into());
    }
    Ok((w, h))
}

/// Resolve "original size" against the actual crop before allocating any
/// processing planes. An explicit small output limit can bound huge inputs.
fn working_edge(w: usize, h: usize, working_px: u32, limit: Option<u32>) -> Result<usize, String> {
    let mut edge=(working_px.max(1) as usize).min(w.max(h));
    if w.saturating_mul(h)>60_000_000 {
        let pixels = |e:usize| e.saturating_mul(((e as f64*w.min(h) as f64/w.max(h) as f64).round() as usize).max(1));
        if pixels(edge)>60_000_000 {
            if let Some(max)=limit { edge=edge.min(max.max(1) as usize); }
            if pixels(edge)>60_000_000 {
                return Err("工作图超过 6000 万像素，请降低工作分辨率或限制导出长边".into());
            }
        }
    }
    Ok(edge)
}

// CLI exports consume freshly loaded images. Release the old full-resolution
// buffer as soon as a crop, resize, or effect produces a replacement.
fn prepare_work<'a>(mut work:Cow<'a,crate::image::ImageF>,options:&BatchOptions)->Result<Cow<'a,crate::image::ImageF>,String>{
    let aspect = work.w as f32 / work.h.max(1) as f32;
    if options.crop.fits(aspect) && !options.crop.is_identity() {
        work = Cow::Owned(options.crop.apply(&work));
    }
    let max_working = working_edge(work.w, work.h, options.working_px, options.export.long_edge)?;
    if work.w.max(work.h) > max_working {
        work = Cow::Owned(work.fit_within(max_working));
    }
    Ok(work)
}
fn render_before_output<'a>(work:Cow<'a,crate::image::ImageF>,options:&BatchOptions,reuse_owned_skin:bool)->Result<Cow<'a,crate::image::ImageF>,String>{
    let processed = engine::process_cow(work, &options.params, &engine::Assets { working_space:options.raw.working_space, cube: options.cube.clone(), texture_model: options.texture_model.clone(), hair_model: options.hair_model.clone(), facemesh_model: options.facemesh_model.clone(), bg_model: options.bg_model.clone(), reference: options.reference.clone() }, 1.0, &options.liquify, options.anchors.as_ref(), reuse_owned_skin)?;
    let sized = match options.export.long_edge.map(|edge| edge.max(1) as usize) {
        Some(edge) if processed.w.max(processed.h) > edge => Cow::Owned(processed.fit_within(edge)),
        _ => processed,
    };
    Ok(sized)
}

pub fn denoise_comparison(source:&Source,options:&BatchOptions,center:[f32;2],edge:usize)->Result<(crate::image::ImageF,crate::image::ImageF),String>{
    let work=prepare_work(Cow::Borrowed(&source.img),options)?;
    let img=render_before_output(work,options,false)?;
    let extent=|n:usize,c:f32|{
        let size=edge.clamp(16,640).min(n);
        let start=((c.clamp(0.,1.)*n as f32) as usize).saturating_sub(size/2).min(n-size);
        (start,size)
    };
    let (x,w)=extent(img.w,center[0]);
    let (y,h)=extent(img.h,center[1]);
    let denoised=io::denoise::apply_region(&img,options.export.ai_denoise,options.export.portrait_protect,[x,y,w,h])?;
    Ok((img.crop(x,y,w,h),denoised))
}

fn render_cow(work: Cow<'_, crate::image::ImageF>, exif: Option<&[u8]>, options: &BatchOptions, reuse_owned_skin: bool) -> Result<Rendered, String> {
    let size = if options.selection.is_none() {
        Some(export_size((work.w, work.h), &options.crop, options.working_px, &options.export)?)
    } else { None };
    let work=prepare_work(work,options)?;
    if let Some(target) = options.selection {
        if options.export.format != io::Format::Png {
            return Err("导出蒙版或透明抠图请选择 PNG 文件".into());
        }
        let index = match target { SelectionPng::Mask(i) | SelectionPng::Cutout(i) => i };
        let layer = options.params.local_layers.get(index).ok_or("找不到指定的局部选区")?;
        let mut params = options.params.clone();
        params.local_layers.clear();
        params.image_layers.clear();
        let assets = engine::Assets { working_space:options.raw.working_space, cube: options.cube.clone(), texture_model: options.texture_model.clone(),
            hair_model: options.hair_model.clone(), facemesh_model: options.facemesh_model.clone(),
            bg_model: options.bg_model.clone(), reference: options.reference.clone() };
        let img = engine::process_cow(work, &params, &assets, 1., &options.liquify, options.anchors.as_ref(), reuse_owned_skin)?;
        let alpha = crate::local::selection_alpha(&img, layer, assets.bg_model.as_deref().map(|p| p.as_path()))?;
        if matches!(target, SelectionPng::Cutout(_)) {
            let display=crate::working_rgb::for_display(&img,options.raw.working_space)?;
            return encode_selection(&display, alpha, target);
        }
        return encode_selection(&img, alpha, target);
    }
    if options.export.format == io::Format::Psd {
        return layered_psd(work,options,reuse_owned_skin);
    }
    let sized=render_before_output(work,options,reuse_owned_skin)?;
    let exif = exif.map(io::upright_exif_segment);
    let (width, height) = size.expect("selection already returned").output;
    debug_assert_eq!((width, height), io::enhance::dimensions(sized.w, sized.h, &options.export)?);
    let bytes = io::encode_working(sized, options.raw.working_space, &options.export, exif.as_deref())?;
    Ok(Rendered { bytes, width, height })
}

fn encode_selection(img: &crate::image::ImageF, alpha: Vec<u8>, target: SelectionPng) -> Result<Rendered,String> {
    use image::{codecs::png::{PngEncoder, CompressionType, FilterType}, ExtendedColorType, ImageEncoder};
    let (width,height) = (img.w,img.h);
    let (data,format) = match target {
        SelectionPng::Mask(_) => (alpha, ExtendedColorType::L8),
        SelectionPng::Cutout(_) => {
            let mut rgba = vec![0u8; img.n()*4];
            for (i, a) in alpha.into_iter().enumerate() {
                if a == 0 { continue; }
                let [r,g,b] = img.get(i).map(|v| crate::image::clamp255(v) as u8);
                rgba[4*i..4*i+4].copy_from_slice(&[r,g,b,a]);
            }
            (rgba, ExtendedColorType::Rgba8)
        }
    };
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Sub)
        .write_image(&data, width as u32, height as u32, format)
        .map_err(|err| format!("选区编码失败，{err}"))?;
    Ok(Rendered {bytes, width, height})
}

fn layered_psd(work:Cow<'_,crate::image::ImageF>, o:&BatchOptions, reuse:bool) -> Result<Rendered,String> {
    let mut p=o.params.clone();
    let mut layers=std::mem::take(&mut p.image_layers);
    let (width, height) = output_size((work.w, work.h), &o.export)?;
    let limit = o.export.long_edge.unwrap_or(u32::MAX).max(1) as usize;
    let working=o.raw.working_space;
    let output=o.export.color_space;
    let high=o.export.psd_16_bit;
    // Check the two full-size layers and merged planes before retaining any copies.
    let bytes=width*height*3*if high {2}else{1};
    if bytes*3>1_500_000_000 {return Err("PSD 数据过大，请缩小长边或切换到 8 位".into());}
    let rgb=|img:&crate::image::ImageF| -> Result<crate::psd::Pixels,String> {
        let mut pic=if (img.w,img.h)==(width,height){Cow::Borrowed(img)}else{Cow::Owned(img.resize(width,height))};
        if working!=output {crate::working_rgb::convert(pic.to_mut(),working,output)?;}
        Ok(crate::psd::Pixels::from_image(&pic,high))
    };
    let original=if let Some(i)=layers.iter().position(|s| s.original && !s.enabled
        && s.scale==100. && s.x==50. && s.y==50. && s.blend==crate::layers::Blend::Normal && s.opacity>=99.99) {
        // A recovered PSD already has an original. Preserve it as the hidden
        // base rather than accumulating another hidden copy on each round trip.
        let settings=crate::raw::Settings{working_space:working,..Default::default()};
        let source=io::load_edit(&layers.remove(i).path,&settings)?;
        if o.crop.is_identity(){rgb(&source.img)?}else{rgb(&o.crop.apply(&source.img))?}
    }else{rgb(&work)?};
    let assets=engine::Assets{working_space:o.raw.working_space,cube:o.cube.clone(),texture_model:o.texture_model.clone(),hair_model:o.hair_model.clone(),
        facemesh_model:o.facemesh_model.clone(),bg_model:o.bg_model.clone(),reference:o.reference.clone()};
    let mut frame=engine::process_cow(work,&p,&assets,1.,&o.liquify,o.anchors.as_ref(),reuse)?;
    // Blend in the same working space as the canvas. When output and working
    // spaces differ, blending after conversion is not equivalent. Keep a top
    // composite for that case and the editable converted layers underneath.
    let post=o.export.watermark.is_some() || o.export.output_sharpen!=io::OutputSharpen::Off
        || o.export.ai_denoise>0 || o.export.super_resolution || o.export.deblur>0 || frame.w.max(frame.h)>limit
        || (working!=output && layers.iter().any(|l|l.enabled && l.opacity>0.));
    if post && bytes*4>1_500_000_000 {return Err("PSD 成片层数据过大，请减少图层或缩小长边".into());}
    let edited=if !layers.is_empty() || post {Some(rgb(&frame)?)} else {None};
    crate::layers::apply_in(&mut frame,&layers,working)?;
    if frame.w.max(frame.h)>limit {frame=Cow::Owned(frame.fit_within(limit));}
    let mut result=io::finish_frame_in(frame,&o.export,working)?;
    if working!=output {crate::working_rgb::convert(result.to_mut(),working,output)?;}
    let bytes=crate::psd::encode_layers(&result,Some(original),edited,&layers,post,&o.export)?;
    Ok(Rendered{bytes,width,height})
}

pub fn is_image(path: &Path) -> bool {
    crate::io::is_raw_path(path)
        || matches!(
            path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
            Some("jpg" | "jpeg" | "jfif" | "png" | "tif" | "tiff" | "webp" | "bmp" | "psd" | "psb" | "hdr")
        )
}

fn create_parent(path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir).map_err(|e| format!("无法创建文件夹 {}：{e}", dir.display()))?;
        }
    }
    Ok(())
}

/// Check file identity before an explicit replacement. This also catches hard links,
/// shortcuts through a symlinked directory, case variants and Windows short names.
/// Automatic folder exports still reserve a fresh name with `create_new`.
pub fn ensure_output_not_source(source: &Path, output: &Path) -> Result<(), String> {
    if source.as_os_str().is_empty() { return Ok(()); }
    let same = if source == output {
        true
    } else if matches!(output.try_exists(), Ok(false)) {
        false
    } else {
        match same_file::is_same_file(source, output) {
            Ok(same) => same,
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(format!("无法核对输入与输出路径（{}）：{e}", output.display())),
        }
    };
    if same {
        return Err(format!("为保护原片，输出文件不能覆盖输入文件 {}，请换一个文件名或目录", source.display()));
    }
    Ok(())
}

/// Replace an explicit destination only after a complete write in the same directory.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if crate::framepick::is_manifest(path) {return Err("拾帧清单只读，请另选保存文件名".into());}
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".lumaisle-{}-{seq}.tmp", std::process::id()));
    let tmp = write_new_output(&tmp, bytes)?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("无法写入 {}：{e}", path.display())
    })
}

/// Loads §src§, processes it and writes §dst§.
pub fn export_file(src: &Path, dst: &Path, options: &BatchOptions) -> Result<Rendered, String> {
    ensure_output_not_source(src, dst)?;
    let rendered = render_owned(io::load_edit(src,&options.raw)?, options)?;
    write_file(dst, &rendered.bytes)?;
    Ok(rendered)
}

fn numbered_output(path: &Path, n: u64) -> PathBuf {
    if n == 0 {
        return path.to_path_buf();
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    path.with_file_name(if ext.is_empty() { format!("{stem} ({n})") } else { format!("{stem} ({n}).{ext}") })
}

/// §path§ if it is free, otherwise the same name with a counter: "a (1).jpg".
/// Note: this is a suggestion, not an atomic reservation; batch uses `write_new_output`.
pub fn unique_path(path: &Path) -> PathBuf {
    let mut n = 0u64;
    loop {
        let candidate = numbered_output(path, n);
        if !candidate.exists() || n > 9999 {
            return candidate;
        }
        n += 1;
    }
}

/// Atomically creates a new non-existing destination file (`O_CREAT | O_EXCL`) and writes `bytes`.
pub fn write_new_output(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    create_parent(path)?;
    let mut n = 0u64;
    loop {
        let candidate = numbered_output(path, n);
        match fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes) {
                    drop(f);
                    let _ = fs::remove_file(&candidate);
                    return Err(format!("无法写入 {}：{e}", candidate.display()));
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                n = n.checked_add(1).ok_or("找不到可用的导出文件名")?;
            }
            Err(e) => return Err(format!("无法创建 {}：{e}", candidate.display())),
        }
    }
}

fn utc_ymd_today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86400) as i64)
        .unwrap_or(0);
    // Howard Hinnant's civil-from-days algorithm (exact Gregorian yyyy-mm-dd).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Sentinel for folder processing. Resolve separately for every source file.
pub const AUTO_PROFILE:u16=u16::MAX;

/// Processes every image directly inside §src_dir§ into §dst_dir§. §progress§ is called before
/// each photo with (index, total, file name) and once more at the end with an empty name.
pub fn run_folder(
    src_dir: &Path,
    dst_dir: &Path,
    options: &BatchOptions,
    overwrite: bool,
    progress: &(dyn Fn(usize, usize, &str) + Sync),
) -> BatchReport {
    run_folder_limited(src_dir, dst_dir, options, overwrite, 0, progress)
}

/// Like run_folder, with a separate limit on photos that can hold decoded
/// buffers at once. A zero limit retains the original scheduling.
pub fn run_folder_limited(
    src_dir: &Path,
    dst_dir: &Path,
    options: &BatchOptions,
    overwrite: bool,
    max_in_flight: usize,
    progress: &(dyn Fn(usize, usize, &str) + Sync),
) -> BatchReport {
    let entries = match fs::read_dir(src_dir) {
        Ok(entries) => entries,
        Err(e) => return BatchReport { failed: vec![(src_dir.display().to_string(), format!("无法读取文件夹：{e}"))], ..BatchReport::default() },
    };
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_image(p)).collect();
    files.sort();
    let total = files.len();
    let targets=names::plan(&files,dst_dir,options,overwrite);
    if let Err(e) = fs::create_dir_all(dst_dir) {
        return BatchReport { failed: vec![(dst_dir.display().to_string(), format!("无法创建输出文件夹：{e}"))], ..BatchReport::default() };
    }
    // A pattern can map one input to another (e.g. a.jpg -> b.jpg).
    // Check the directory identity even when it was reached through an alias.
    let mut report = BatchReport::default();
    let done = std::sync::Mutex::new(0usize);
    let threads = if options.jobs == 0 {
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 3)
    } else {
        options.jobs.clamp(1, 32)
    };
    let lanes=if max_in_flight==0 {capacity::automatic(&files,options,threads)} else {max_in_flight.min(threads)};
    report.image_lanes=lanes.min(total.max(1));
    use rayon::prelude::*;
    let today = utc_ymd_today();
    let indexed: Vec<(usize, PathBuf)> = files.into_iter().enumerate().collect();
    let run_one = |(idx, src): &(usize, PathBuf)| -> (String, Result<(), String>) {
        let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("?").to_string();
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
        let mut seq=done.lock().unwrap_or_else(|e|e.into_inner());
        let progress_index=*seq;
        *seq+=1;
        let _out_stem = match &options.name_pattern {
            Some(pattern) => pattern
                .replace("{name}", stem)
                .replace("{index}", &format!("{:04}", idx + 1))
                .replace("{date}", &today),
            None => stem.to_string(),
        };
        let dst = match targets[*idx].as_ref() {
            Ok(path)=>path,
            Err(e)=>{progress(progress_index,total,&name);return (name,Err(e.clone()));}
        };
        let mut resolved;
        let options=if options.crop.lumix_mm!=0 || options.crop.lens_db.is_some() {
            resolved=options.clone();
            resolved.crop.bind_lens(src);
            &resolved
        } else {options};
        let result = if overwrite {
            if dst.is_file() && dst.parent().is_some_and(|dir| same_file::is_same_file(src_dir, dir).unwrap_or(true)) {
                Err(format!("为保护原片，不能覆盖输入目录中的图片 {}，请更换目录或取消 --overwrite", dst.display()))
            } else {
                export_file(src, &dst, options).map(drop)
            }
        } else {
            io::load_edit(src,&options.raw)
                .and_then(|source| render_owned(source, options))
                .and_then(|rendered| write_new_output(&dst, &rendered.bytes).map(drop))
        };
        progress(progress_index, total, &name);
        (name, result)
    };
    let results: Vec<(String, Result<(), String>)> = match rayon::ThreadPoolBuilder::new().num_threads(threads).build() {
        Ok(pool) => pool.install(|| {
            if lanes == 0 || lanes >= threads {
                indexed.par_iter().map(run_one).collect()
            } else {
                run_lanes(&indexed, lanes, run_one)
            }
        }),
        Err(_) => indexed.iter().map(run_one).collect(),
    };
    for (name, result) in results {
        match result {
            Ok(_) => report.done.push(name),
            Err(e) => report.failed.push((name, e)),
        }
    }
    progress(total, total, "");
    report
}

// Each lane holds at most one image between decode and completed write, but
// its nested pixel operations still use the same full work-stealing pool.
fn run_lanes<T: Sync, U: Send>(
    files: &[T],
    lanes: usize,
    run_one: impl Fn(&T) -> U + Sync,
) -> Vec<U> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    let mut results: Vec<(usize, U)> = (0..lanes.min(files.len()))
        .into_par_iter()
        .flat_map_iter(|_| std::iter::from_fn(|| {
            let i = next.fetch_add(1, Ordering::Relaxed);
            files.get(i).map(|file| (i, run_one(file)))
        }))
        .collect();
    results.sort_unstable_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_export_protects_original_and_aliases_before_decoding() {
        let dir = std::env::temp_dir().join(format!("luma-protect-{}", std::process::id()));
        fs::create_dir_all(dir.join("nested")).unwrap();
        let src = dir.join("source.png");
        let alias = dir.join("alias.png");
        fs::write(&src, b"keep original").unwrap();
        fs::hard_link(&src, &alias).unwrap();
        for dst in [&src, &alias, &dir.join("nested/../source.png")] {
            let error = export_file(&src, dst, &BatchOptions::default()).err().unwrap();
            assert!(error.contains("保护原片"), "{error}");
            assert_eq!(fs::read(dst).unwrap(), b"keep original");
        }
        #[cfg(windows)]
        assert!(ensure_output_not_source(&src, &dir.join("SOURCE.PNG")).is_err());
        let other = dir.join("result.png");
        fs::write(&other, b"previous export").unwrap();
        ensure_output_not_source(&src, &other).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_estimate_matches_crop_rotation_caps_and_encoded_pixels() {
        let mut opts = BatchOptions::default();
        let size = |options: &BatchOptions| export_size((6000, 4000), &options.crop, options.working_px, &options.export).unwrap();
        assert_eq!(size(&opts).output, (6000, 4000));
        opts.working_px = 3000;
        opts.export.long_edge = Some(6000);
        assert_eq!(size(&opts).output, (3000, 2000));
        opts.working_px = crate::project::ORIGINAL_SIZE;
        opts.export.long_edge = Some(2048);
        assert_eq!(size(&opts).output, (2048, 1365));
        opts.crop = Crop { x: 0.25, w: 0.5, rotation: 1, ..Default::default() };
        assert_eq!(size(&opts).cropped, (4000, 3000));
        assert_eq!(size(&opts).output, (2048, 1536));
        opts.working_px = 768;
        opts.export.super_resolution = true;
        assert_eq!(size(&opts).output, (1536, 1152));
        assert!(export_size((6000, 4000), &Crop::default(), crate::project::ORIGINAL_SIZE,
            &ExportSettings { super_resolution: true, ..Default::default() }).is_err());
        let src = Source { img: flat16x12(), exif_segment: None, orientation: 1, format: None };
        opts.export.super_resolution = false;
        opts.export.format = io::Format::Png;
        opts.export.long_edge = Some(7);
        let estimate = export_size((16, 12), &opts.crop, opts.working_px, &opts.export).unwrap();
        let rendered = render(&src, &opts).unwrap();
        let decoded = image::load_from_memory(&rendered.bytes).unwrap();
        assert_eq!(estimate.output, (decoded.width() as usize, decoded.height() as usize));
        assert_eq!(estimate.output, (rendered.width, rendered.height));
    }

    #[test]
    fn original_size_respects_real_dimensions_and_caps_oversized_work_before_filters() {
        let full=crate::project::ORIGINAL_SIZE;
        assert_eq!(working_edge(8256,5504,full,None),Ok(8256));
        assert_eq!(working_edge(8256,5504,3000,None),Ok(3000));
        assert_eq!(working_edge(10000,10000,full,Some(2000)),Ok(2000));
        assert!(working_edge(10000,10000,full,None).is_err());
        assert!(working_edge(10000,10000,full,Some(9800)).is_err());
    }

    #[test]
    fn lanes_bound_active_photos_and_keep_result_order() {
        use std::sync::{atomic::{AtomicUsize, Ordering::SeqCst}, Barrier};
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
        let gate = Barrier::new(2);
        let current = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let items: Vec<usize> = (0..31).collect();
        let output = pool.install(|| run_lanes(&items, 2, |i| {
            let n = current.fetch_add(1, SeqCst) + 1;
            peak.fetch_max(n, SeqCst);
            if *i < 2 {
                gate.wait();
            }
            current.fetch_sub(1, SeqCst);
            *i
        }));
        assert_eq!(peak.load(SeqCst), 2);
        assert_eq!(current.load(SeqCst), 0);
        assert_eq!(output, items);
    }

    fn flat16x12() -> crate::image::ImageF {
        crate::image::ImageF::from_vec(16, 12, vec![0.4; 16 * 12 * 3])
    }

    #[test]
    fn explicit_write_replaces_only_the_destination_and_cleans_up_on_failure() {
        let dir = temp_dir("atomic");
        let path = dir.join("out").join("作品.jpg");
        write_file(&path, b"old").unwrap();
        let sibling = path.with_extension("jpg.tmp");
        fs::write(&sibling, b"unrelated").unwrap();
        write_file(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read(&sibling).unwrap(), b"unrelated");
        assert!(write_file(&dir.join("out"), b"invalid").is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(fs::read_dir(dir.join("out")).unwrap().count(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumacore-batch-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn selection_png_uses_the_unpainted_image_and_identical_mask_alpha() {
        use crate::local::{LocalLayer,Shape,Action};
        let png = io::encode(&flat16x12(), &ExportSettings {format:io::Format::Png,..Default::default()},None).unwrap();
        let source = io::decode(&png).unwrap();
        let mut opts=BatchOptions::default();
        opts.export.format=io::Format::Png;
        opts.params.local_layers.push(LocalLayer { shape:Shape::Rectangle,
            outline:vec![[0.,0.],[52.,100.]], action:Action::Remove, opacity:40., ..Default::default() });
        opts.selection=Some(SelectionPng::Cutout(0));
        let cutout=image::load_from_memory(&render(&source,&opts).unwrap().bytes).unwrap().to_rgba8();
        opts.selection=Some(SelectionPng::Mask(0));
        let mask=image::load_from_memory(&render(&source,&opts).unwrap().bytes).unwrap().to_luma8();
        assert_eq!(cutout.dimensions(),(16,12));
        assert_eq!(cutout.get_pixel(0,1).0,[102,102,102,255]);
        assert_eq!(cutout.get_pixel(12,1).0,[0;4]);
        assert!((1..255).contains(&mask.get_pixel(8,4).0[0]));
        assert!(cutout.pixels().zip(mask.pixels()).all(|(c,m)| c.0[3]==m.0[0]));
        opts.selection=Some(SelectionPng::Mask(1));
        assert!(render(&source,&opts).is_err());
        opts.selection=Some(SelectionPng::Mask(0));
        opts.params.local_layers[0].outline.clear();
        assert!(render(&source,&opts).is_err());
    }

    #[test]
    fn external_image_gets_brush_and_mask_once_before_encoding() {
        use crate::repair::{Mode, Stroke};
        let mut img = crate::image::ImageF::new(25, 25);
        img.data.fill(0.2);
        img.set(12 * 25 + 2, [0.45; 3]);
        let mut options = BatchOptions::default();
        assert_eq!(finish_external(img.clone(), &options).unwrap().data, img.data);
        options.liquify.repairs.push(Stroke {
            mode: Mode::Clone, radius: 0.04, opacity: 1., feather: 0.2,
            offset: [-0.4, 0.], points: vec![[0.5, 0.5]],
        });
        let clone = finish_external(img.clone(), &options).unwrap();
        assert_eq!(clone.get(312), [0.45; 3]);
        options.params.local_layers.push(crate::local::LocalLayer { exposure: 15., ..Default::default() });
        let edited = finish_external(img, &options).unwrap();
        assert!(edited.get(312)[0] > clone.get(312)[0]);
        assert_eq!(edited.get(0), clone.get(0));
    }

    #[test]
    fn render_applies_the_crop_and_the_parameters() {
        let png = io::encode(&flat16x12(), &ExportSettings { format: io::Format::Png, ..Default::default() }, None).unwrap();
        let source = io::decode(&png).unwrap();
        let options = BatchOptions {
            params: Params { exposure_c: 100.0, ..Default::default() },
            crop: Crop { x: 0.25, y: 0.0, w: 0.5, h: 1.0, source_aspect: 16.0 / 12.0, ..Crop::FULL },
            export: ExportSettings { format: io::Format::Png, ..Default::default() },
            ..Default::default()
        };
        let rendered = render(&source, &options).unwrap();
        assert_eq!((rendered.width, rendered.height), (8, 12));
        let out = io::decode(&rendered.bytes).unwrap();
        assert!(out.img.data.iter().all(|v| *v > 0.6), "{:?}", &out.img.data[..3]);
        // a crop drawn on a photo of another shape is skipped
        let other = BatchOptions { crop: Crop { source_aspect: 1.0, ..options.crop }, ..options };
        assert_eq!((render(&source, &other).unwrap().width, render(&source, &other).unwrap().height), (16, 12));
    }

    #[test]
    fn owned_render_matches_borrowed_with_crop_resize_and_metadata() {
        let (w, h) = (19, 13);
        let img = crate::image::ImageF::from_vec(w, h, (0..w*h*3).map(|i| (i % 257) as f32 / 256.0).collect());
        let exif = vec![0xff,0xe1,0,34,b'E',b'x',b'i',b'f',0,0,
            b'I',b'I',42,0,8,0,0,0,1,0,0x12,1,3,0,1,0,0,0,6,0,0,0,0,0,0,0];
        let source = Source { img, exif_segment: Some(exif), orientation: 6, format: None };
        for (crop, work, edge) in [
            (Crop::FULL, 19, None),
            (Crop::FULL, 11, Some(9)),
            (Crop::FULL, 11, Some(80)),
            (Crop { x: 0.2, y: 0.0, w: 0.65, h: 1.0, source_aspect: 19.0/13.0, ..Crop::FULL }, 14, Some(12)),
        ] {
            for format in [io::Format::Jpg, io::Format::Png, io::Format::Tiff] {
                let options = BatchOptions {
                    working_px: work, crop,
                    params: Params { exposure_c: 17.0, ..Default::default() },
                    export: ExportSettings { format, long_edge: edge, keep_exif: true, ..Default::default() },
                    ..Default::default()
                };
                let expected = render(&source, &options).unwrap();
                let actual = render_cow(Cow::Owned(source.img.clone()), source.exif_segment.as_deref(), &options, true).unwrap();
                assert_eq!((expected.width, expected.height), (actual.width, actual.height));
                assert_eq!(expected.bytes, actual.bytes);
                if matches!(format, io::Format::Jpg) {
                    let segment = io::jpeg_exif_segment(&actual.bytes).expect("retained JPEG EXIF");
                    assert_eq!(segment, io::upright_exif_segment(source.exif_segment.as_deref().unwrap()));
                }
            }
        }
    }

    #[test]
    fn a_folder_yields_one_file_per_photo_and_keeps_earlier_exports() {
        let dir = temp_dir("folder");
        let (src, dst) = (dir.join("src"), dir.join("out"));
        fs::create_dir_all(&src).unwrap();
        for (name, format) in [("a.jpg", io::Format::Jpg), ("b.png", io::Format::Png)] {
            let bytes = io::encode(&flat16x12(), &ExportSettings { format, ..Default::default() }, None).unwrap();
            fs::write(src.join(name), bytes).unwrap();
        }
        fs::write(src.join("notes.txt"), "not a photo").unwrap();
        let options = BatchOptions { params: Params { exposure_c: 1.0, ..Default::default() }, ..Default::default() };
        let seen = std::sync::atomic::AtomicUsize::new(0);
        let mut count = |_index: usize, _total: usize, name: &str| {
            if !name.is_empty() {
                seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        };
        let report = run_folder(&src, &dst, &options, false, &mut count);
        assert_eq!(report.done.len(), 2, "{:?}", report.failed);
        assert_eq!(seen.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert!(dst.join("a.jpg").is_file() && dst.join("b.jpg").is_file(), "everything is written as JPEG unless told otherwise");
        run_folder(&src, &dst, &options, false, &mut count);
        assert!(dst.join("a (1).jpg").is_file() && dst.join("b (1).jpg").is_file());
        run_folder(&src, &dst, &options, true, &mut count);
        assert!(dst.join("a.jpg").is_file() && dst.join("a (1).jpg").is_file());
        assert_eq!(run_folder(&dir.join("nowhere"), &dst, &options, true, &mut count).failed.len(), 1);
        assert!(is_image(Path::new("x.TIFF")) && !is_image(Path::new("x.txt")) && !is_image(Path::new("x")));
        assert_eq!(unique_path(&dst.join("a.jpg")), dst.join("a (2).jpg"));
        assert_eq!(unique_path(&dst.join("free.jpg")), dst.join("free.jpg"));
    }
}

//! Manual hand-off. Only the freshly encoded PNGs under upload/ are intended
//! for sharing. The working frame, soft alpha and geometry stay local.
use std::{
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use image::{
    codecs::png::{CompressionType, FilterType, PngEncoder},
    ColorType, DynamicImage, GenericImageView, ImageDecoder, ImageEncoder, ImageFormat, ImageReader,
};
use serde::{Deserialize, Serialize};

use super::{binary_mask, blend, check_cancel, match_borders, prepare_frame, Prepared, Target};
use crate::{batch::{self, BatchOptions}, image::ImageF};

const MAX_EDGE: usize = 2048;
const MAX_PIXELS: usize = 60_000_000;
const BASE: &str = "private/base.png";
const ALPHA: &str = "private/alpha.png";
const META: &str = "private/task.json";
const PHOTO: &str = "upload/01-image.png";
const GUIDE: &str = "upload/02-mask.png";
const REFERENCE: &str = "upload/03-reference.png";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ReferenceKind { Outfit, Background }

/// Snapshot once so that editing or replacing the source file cannot affect
/// another photo in the series. The source filename never enters the task.
pub struct Reference {
    pub kind:ReferenceKind,
    bytes:Vec<u8>,
    size:[usize;2],
}

impl Reference {
    pub fn bytes(&self)->&[u8]{ &self.bytes }

    pub fn open(path:&Path,kind:ReferenceKind)->Result<Self,String>{
        plain(path,false)?;
        let mut image=decode_file(File::open(path).map_err(|e|e.to_string())?,path,None,true)?;
        if image.color().has_alpha() {
            let rgba=image.into_rgba8();
            let (w,h)=rgba.dimensions();
            let (mut l,mut t,mut r,mut b)=(w,h,0,0);
            for (x,y,pixel) in rgba.enumerate_pixels(){
                if pixel[3]<16 {continue;}
                l=l.min(x); t=t.min(y); r=r.max(x+1); b=b.max(y+1);
            }
            if r<=l || b<=t {return Err("参考图没有可见区域".into());}
            // Flatten the selected subject against mid-grey. Fully transparent
            // pixels must never leak underlying RGB or an earlier portrait.
            image=DynamicImage::ImageRgb8(image::RgbImage::from_fn(r-l,b-t,|x,y|{
                let p=rgba.get_pixel(x+l,y+t);
                let a=u32::from(p[3]);
                image::Rgb(std::array::from_fn(|i|((u32::from(p[i])*a+128*(255-a)+127)/255) as u8))
            }));
        }
        if image.width().max(image.height())>1536 {
            image=image.resize(1536,1536,image::imageops::FilterType::Triangle);
        }
        let (w,h)=(image.width() as usize,image.height() as usize);
        Ok(Self{kind,bytes:png(image.into_rgb8().as_raw(),w,h,ColorType::Rgb8)?,size:[w,h]})
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Task {
    pub dir: PathBuf,
    pub prompt: String,
    /// Left, top, width, height in the working canvas, before upload resizing.
    pub rect: [usize; 4],
    pub width: usize,
    pub height: usize,
    pub is_extend: bool,
    #[serde(skip_serializing_if="Option::is_none")]
    pub reference: Option<ReferenceKind>,
    pub full: bool,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub merged: PathBuf,
    pub layer: Option<PathBuf>,
}

// No input or output filenames are accepted from the task file. This also
// makes a task portable and avoids recording the original photograph's path.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    width: usize,
    height: usize,
    rect: [usize; 4],
    keep: Option<[usize; 4]>,
    #[serde(default)]
    full: bool,
    #[serde(default,skip_serializing_if="Option::is_none")]
    reference: Option<(ReferenceKind,[usize;2])>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    bounds: Option<[f32;4]>,
    prompt: String,
}

impl Manifest {
    fn task(&self, dir: PathBuf) -> Task {
        Task {
            dir, prompt: self.prompt.clone(), rect: self.rect, width: self.width,
            height: self.height, is_extend: self.keep.is_some(), full:self.full,
            reference:self.reference.map(|(kind,_)|kind),
        }
    }

    fn validate(&self) -> Result<(), String> {
        let (w, h) = (self.width, self.height);
        let inside = |[x, y, rw, rh]: [usize; 4]| {
            x < w && y < h && rw > 0 && rh > 0 && rw <= w - x && rh <= h - y
        };
        let full = [0, 0, w, h];
        if self.version != if self.reference.is_some() || self.bounds.is_some(){2}else{1}
            || self.reference.is_some_and(|(_, [a,b])|self.full || self.keep.is_some() || a.min(b)==0 || a.max(b)>1536)
            || self.bounds.is_some_and(|[l,t,r,b]| self.full || self.keep.is_some() || !(0.<=l && l<r && r<=1. && 0.<=t && t<b && b<=1.))
            || self.prompt.trim().is_empty() || self.prompt.contains('\0')
            || w.saturating_mul(h) > MAX_PIXELS || !inside(self.rect)
            || self.keep.is_some_and(|k| !inside(k) || k == full || self.rect != full)
            || (self.full && (self.keep.is_some() || self.rect != full))
        {
            return Err("任务版本或画面范围无效，请重新准备任务".into());
        }
        Ok(())
    }
}

fn new_dir(parent: &Path) -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let parent = std::path::absolute(parent).map_err(|e| e.to_string())?;
    fs::create_dir_all(&parent).map_err(|e| format!("无法创建任务所在目录，{e}"))?;
    for _ in 0..64 {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!("Lumaisle-{stamp}-{n}"));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("无法创建生成任务目录，{e}")),
        }
    }
    Err("无法分配独立的生成任务目录".into())
}

pub(super) fn png(bytes: &[u8], w: usize, h: usize, color: ColorType) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Sub)
        .write_image(bytes, w as u32, h as u32, color.into())
        .map_err(|e| format!("编码生成任务 PNG 失败，{e}"))?;
    Ok(out)
}

// Give small selections enough local context. Outpainting needs every side
// of the original, including when only a single narrow margin was requested.
fn upload_rect([x, y, w, h]: [usize; 4], width: usize, height: usize, extend: bool) -> [usize; 4] {
    if extend {
        return [0, 0, width, height];
    }
    let pad = |start: usize, len: usize, limit: usize| {
        let size = len.max(384).min(limit);
        (start.saturating_sub((size - len) / 2).min(limit - size), size)
    };
    let (x, w) = pad(x, w, width);
    let (y, h) = pad(y, h, height);
    [x, y, w, h]
}

fn upload_size(w: usize, h: usize) -> (usize, usize) {
    let scale = (MAX_EDGE as f64 / w.max(h) as f64).min(1.0);
    let size = |n: usize| ((n as f64 * scale).round() as usize).max(1);
    (size(w), size(h))
}

pub fn prepare(
    source: &Path, parent: &Path, opts: &BatchOptions, target: Target,
    prompt: &str, cancel: &AtomicBool,
) -> Result<Task, String> {
    prepare_task(source, parent, opts, Some(target), prompt, None, cancel)
}

pub fn prepare_series(source:&Path,parent:&Path,opts:&BatchOptions,target:Target,
    prompt:&str,reference:&Reference,cancel:&AtomicBool)->Result<Task,String>{
    if matches!(target,Target::Extend(_)) {return Err("同组参考只用于局部换装或重建背景".into());}
    prepare_task(source,parent,opts,Some(target),prompt,Some(reference),cancel)
}

/// Whole-photo edits need only one upload, with no guide mask.
pub fn prepare_full(
    source: &Path, parent: &Path, opts: &BatchOptions, prompt: &str, cancel: &AtomicBool,
) -> Result<Task, String> {
    prepare_task(source, parent, opts, None, prompt, None, cancel)
}

fn prepare_task(
    source: &Path, parent: &Path, opts: &BatchOptions, target: Option<Target>,
    prompt: &str, reference:Option<&Reference>, cancel: &AtomicBool,
) -> Result<Task, String> {
    let prompt = prompt.trim();
    if prompt.is_empty() || prompt.len() > 4096 || prompt.contains('\0') {
        return Err("请填写简短的图片编辑要求".into());
    }
    let Prepared { canvas, mask, rect, keep } = prepare_frame(source, opts, target, cancel)?;
    let full = target.is_none();
    let (width, height) = (canvas.w, canvas.h);
    let rect = upload_rect(rect, width, height, keep.is_some());
    let [x, y, w, h] = rect;
    let crop = (w != width || h != height).then(|| canvas.crop(x, y, w, h));
    let roi = crop.as_ref().unwrap_or(&canvas);
    let (tw, th) = upload_size(w, h);
    let small = ((w, h) != (tw, th)).then(|| roi.resize(tw, th));
    let image = small.as_ref().unwrap_or(roi);
    check_cancel(cancel)?;
    let binary = if full { None } else { Some(binary_mask(width, &mask, rect, tw, th, cancel)?) };
    let photo = png(&image.to_u8(), tw, th, ColorType::Rgb8)?;
    drop(small);
    drop(crop);
    let instruction = if full {
        "请编辑整张照片。"
    } else if keep.is_some() {
        "图2（02-mask.png）是与图1对齐的黑白蒙版。请自然延伸白色区域的画面，保持黑色区域的原图不变。"
    } else {
        "图2（02-mask.png）是与图1对齐的黑白蒙版。只修改白色区域，黑色区域保持不变，确保边缘和光影自然衔接。"
    };
    let style=match reference.map(|r|r.kind) {
        None=>"",
        Some(ReferenceKind::Outfit)=>"图3（03-reference.png）仅作服装参考。按图3统一款式、衣领、纽扣、材质与颜色，适配图1的身形、姿态、褶皱、遮挡和光线。不要复制图3的人物、姿势或背景。灰色衬底不属于服装。",
        Some(ReferenceKind::Background)=>"图3（03-reference.png）仅作场景参考。沿用图3的空间布局、材质、光源方向和色调，按图1的视角、地平线、接触阴影和景深调整。忽略图3的人物和灰色遮罩，保留图1的每个人。",
    };
    let bounds=if let Some(Target::Bounded(_,bounds))=target {Some(bounds)} else {None};
    let manifest = Manifest {
        version: if reference.is_some() || bounds.is_some(){2}else{1}, width, height, rect, keep, full,
        reference:reference.map(|r|(r.kind,r.size)),bounds,
        prompt: format!(
            "图1（01-image.png）是待编辑的照片。{instruction}{style}\n\
             我的要求是「{prompt}」。\n\
             请保持图1原尺寸 {tw}×{th} 像素、宽高比、构图和主体位置，不裁切、不缩放主体。只返回编辑后的完整图1，不要返回局部、拼图或文字。"
        ),
    };
    check_cancel(cancel)?;
    let dir = new_dir(parent)?;
    let mut created = Vec::new();
    let result = (|| {
        for name in ["private", "upload"] {
            fs::create_dir(dir.join(name)).map_err(|e| format!("无法创建任务子目录，{e}"))?;
        }
        let mut save = |name: &str, bytes: Vec<u8>| {
            check_cancel(cancel)?;
            let path = dir.join(name);
            let mut file = File::create_new(&path).map_err(|e| format!("无法创建 {name}，{e}"))?;
            created.push(path);
            file.write_all(&bytes).map_err(|e| format!("无法写入 {name}，{e}"))?;
            check_cancel(cancel)
        };
        save(PHOTO, photo)?;
        if let Some(binary) = binary {
            save(GUIDE, png(&binary, tw, th, ColorType::L8)?)?;
        }
        if let Some(r)=reference {save(REFERENCE,r.bytes.clone())?;}
        save(BASE, png(&canvas.to_u8(), width, height, ColorType::Rgb8)?)?;
        save(ALPHA, png(&mask, width, height, ColorType::L8)?)?;
        save(META, serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?)
    })();
    if let Err(e) = result {
        for path in created {
            let _ = fs::remove_file(path);
        }
        for path in [dir.join("upload"), dir.join("private"), dir] {
            let _ = fs::remove_dir(path);
        }
        return Err(e);
    }
    Ok(manifest.task(dir))
}

fn plain(path: &Path, is_dir: bool) -> Result<(), String> {
    let m = fs::symlink_metadata(path).map_err(|e| format!("无法读取 {}，{e}", path.display()))?;
    #[cfg(windows)]
    let link = std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0;
    #[cfg(not(windows))]
    let link = m.is_symlink();
    if link || (is_dir && !m.is_dir()) || (!is_dir && (!m.is_file() || m.len() > 256 * 1024 * 1024)) {
        return Err(format!("任务需要普通目录和不超过 256 MiB 的本地文件，{}", path.display()));
    }
    Ok(())
}

fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    plain(dir, true)?;
    plain(&dir.join("private"), true)?;
    plain(&dir.join("upload"), true)?;
    for name in [META, BASE, ALPHA] {
        plain(&dir.join(name), false)?;
    }
    let mut bytes = Vec::new();
    File::open(dir.join(META)).and_then(|f| f.take(32769).read_to_end(&mut bytes))
        .map_err(|e| format!("无法读取生成任务，{e}"))?;
    if bytes.len() > 32768 {
        return Err("生成任务说明过大".into());
    }
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|e| format!("无效的生成任务，{e}"))?;
    manifest.validate()?;
    Ok(manifest)
}

pub fn load(dir: &Path) -> Result<Task, String> {
    let dir = std::path::absolute(dir).map_err(|e| e.to_string())?;
    Ok(read_manifest(&dir)?.task(dir))
}

fn checked_manifest(task: &Task) -> Result<Manifest, String> {
    let manifest = read_manifest(&task.dir)?;
    if manifest.task(task.dir.clone()) != *task {
        return Err("任务已更改，请重新打开任务目录".into());
    }
    Ok(manifest)
}

fn read_image(path: &Path, expected: Option<(usize, usize, ColorType)>) -> Result<DynamicImage, String> {
    let file = File::open(path).map_err(|e| format!("无法打开 {}，{e}", path.display()))?;
    decode_image(file, path, expected)
}

fn decode_image(file: File, path: &Path, expected: Option<(usize, usize, ColorType)>) -> Result<DynamicImage, String> {
    decode_file(file,path,expected,false)
}

fn decode_file(file: File, path: &Path, expected: Option<(usize, usize, ColorType)>,allow_alpha:bool) -> Result<DynamicImage, String> {
    let error = |e: image::ImageError| format!("无法解码 {}，{e}", path.display());
    let reader = ImageReader::new(BufReader::new(file)).with_guessed_format()
        .map_err(|e| format!("无法打开 {}，{e}", path.display()))?;
    let format = reader.format();
    if !matches!(format, Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)) {
        return Err("请使用 PNG、JPEG 或 WebP 图片".into());
    }
    let mut decoder = reader.into_decoder().map_err(error)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS as u64 {
        return Err("图片尺寸无效或超过 6000 万像素".into());
    }
    if let Some(spec) = expected {
        if format != Some(ImageFormat::Png) || (w as usize, h as usize, decoder.color_type()) != spec {
            return Err(format!("任务图片的尺寸或格式与记录不符，{}", path.display()));
        }
        return DynamicImage::from_decoder(decoder).map_err(error);
    }
    let orientation = decoder.orientation().map_err(error)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(error)?;
    image.apply_orientation(orientation);
    if !allow_alpha && image.color().has_alpha() && image.pixels().any(|(_, _, p)| p[3] != 255) {
        return Err("返回图含有透明区域，请下载编辑后的完整图1".into());
    }
    Ok(image)
}

// Rust's Windows MetadataExt::number_of_links is unstable. Inspect the same
// open handle the decoder will use, even if someone replaces the path later.
#[cfg(windows)]
fn single_link(file: &File) -> std::io::Result<bool> {
    use std::{ffi::c_void, os::windows::io::AsRawHandle};
    #[repr(C)]
    #[derive(Default)]
    struct FileStandardInfo {
        allocation_size: i64,
        end_of_file: i64,
        number_of_links: u32,
        delete_pending: u8,
        directory: u8,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandleEx(handle: *mut c_void, class: i32, data: *mut c_void, len: u32) -> i32;
    }
    let mut info = FileStandardInfo::default();
    // SAFETY: class 1 is FILE_STANDARD_INFO. The handle stays open and the
    // repr(C) output buffer is writable for exactly the byte count supplied.
    let ok = unsafe {
        GetFileInformationByHandleEx(file.as_raw_handle(), 1, std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<FileStandardInfo>() as u32)
    };
    if ok == 0 { return Err(std::io::Error::last_os_error()); }
    Ok(info.number_of_links == 1)
}

fn open_upload(path: &Path) -> Result<File, String> {
    plain(path, false)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let error = |e| format!("无法检查上传图片 {}，{e}", path.display());
    let file = options.open(path).map_err(error)?;
    let metadata = file.metadata().map_err(error)?;
    #[cfg(windows)]
    let linked = std::os::windows::fs::MetadataExt::file_attributes(&metadata) & 0x400 != 0
        || !single_link(&file).map_err(error)?;
    #[cfg(unix)]
    let linked = std::os::unix::fs::MetadataExt::nlink(&metadata) != 1;
    #[cfg(not(any(windows, unix)))]
    let linked = metadata.is_symlink();
    if linked || !metadata.is_file() || metadata.len() > 32 * 1024 * 1024 {
        return Err("上传图片必须是任务内的普通 PNG 文件，不能使用链接或超过 32 MiB".into());
    }
    Ok(file)
}

/// Preview and send the same owned bytes. Never enumerate the upload folder
/// or hand paths to the sender, which could read a different file later.
pub fn uploads(task: &Task) -> Result<Vec<Vec<u8>>, String> {
    let manifest = checked_manifest(task)?;
    let [_, _, w, h] = task.rect;
    let (tw, th) = upload_size(w, h);
    let mut files = Vec::new();
    for (name, color) in [(PHOTO, ColorType::Rgb8), (GUIDE, ColorType::L8)] {
        if name == GUIDE && manifest.full {
            break;
        }
        let path = task.dir.join(name);
        let image = decode_image(open_upload(&path)?, &path, Some((tw, th, color)))?;
        let pixels = image.as_bytes();
        if name == GUIDE && (!pixels.contains(&0) || !pixels.contains(&255)
            || pixels.iter().any(|&a| a != 0 && a != 255))
        {
            return Err("图2必须是黑白选区蒙版，请重新准备任务".into());
        }
        files.push(png(pixels, tw, th, color)?);
    }
    if let Some((_,[w,h]))=manifest.reference {
        let path=task.dir.join(REFERENCE);
        let image=decode_image(open_upload(&path)?,&path,Some((w,h,ColorType::Rgb8)))?;
        files.push(png(image.as_bytes(),w,h,ColorType::Rgb8)?);
    }
    Ok(files)
}

/// File-clipboard clients use the actual PNGs. Recheck the ordered files,
/// including any metadata changes since the sanitized preview was made.
pub fn verified_upload_paths(task: &Task, preview: &[Vec<u8>]) -> Result<Vec<PathBuf>, String> {
    let manifest = checked_manifest(task)?;
    let names: &[&str] = if manifest.full { &[PHOTO] } else if manifest.reference.is_some() {
        &[PHOTO,GUIDE,REFERENCE]
    } else { &[PHOTO, GUIDE] };
    let changed = "附件已变化，请重新准备图片并预览。";
    if preview.len() != names.len() { return Err(changed.into()); }
    names.iter().zip(preview).map(|(name, expected)| {
        let path = task.dir.join(name);
        let mut actual = Vec::new();
        open_upload(&path)?.take(expected.len() as u64 + 1)
            .read_to_end(&mut actual).map_err(|e| e.to_string())?;
        if actual != *expected { return Err(changed.into()); }
        Ok(path)
    }).collect()
}

pub fn finish(task: &Task, returned: &Path, cancel: &AtomicBool) -> Result<Output, String> {
    finish_refined(task,returned,&Refine::default(),cancel)
}

/// Explicit opt-in for providers that return a different aspect ratio.
/// The original placement and soft mask still apply after cropping.
pub fn finish_center_crop(task: &Task, returned: &Path, cancel: &AtomicBool) -> Result<Output, String> {
    finish_refined(task,returned,&Refine{center_crop:true,..Default::default()},cancel)
}

#[derive(Clone,Default,PartialEq)]
pub struct Refine {
    pub center_crop:bool,
    pub amount:u8,
    pub match_light:u8,
    pub fabric:Option<super::Fabric>,
    pub strokes:Vec<crate::local::BrushStroke>,
}

/// Explicit local additions or erasures are applied after auto blending.
/// The original returned crop and any group box are hard limits.
fn correct(alpha:&mut [u8],task:&Task,bounds:Option<[f32;4]>,strokes:&[crate::local::BrushStroke])->Result<(),String>{
    if strokes.is_empty(){return Ok(());}
    if strokes.iter().any(|s|!s.radius.is_finite() || !s.feather.is_finite() ||
        s.points.iter().flatten().any(|v|!(0.0..=100.0).contains(v))){
        return Err("补边坐标或笔刷参数无效".into());
    }
    let [left,top,w,h]=task.rect;
    let [l,t,r,b]=bounds.unwrap_or([0.,0.,1.,1.]);
    let rows=crate::local::paint_rows(strokes,task.width,task.height);
    for (y,row) in rows.iter().enumerate().skip(top).take(h) {
        let py=y as f32+0.5;
        if py<t*task.height as f32 || py>=b*task.height as f32{continue;}
        for (x,&[lo,hi]) in row.iter().enumerate().skip(left).take(w){
            let px=x as f32+0.5;
            if px<l*task.width as f32 || px>=r*task.width as f32 {continue;}
            let a=&mut alpha[y*task.width+x];
            *a=(*a).clamp(lo,hi);
        }
    }
    Ok(())
}

pub fn finish_refined(task:&Task,returned:&Path,settings:&Refine,cancel:&AtomicBool)->Result<Output,String>{
    check_cancel(cancel)?;
    let dir = &task.dir;
    let manifest = checked_manifest(task)?;
    let keep = manifest.keep;
    let full = manifest.full;
    if (full || keep.is_some()) && (settings.amount!=0 || settings.match_light!=0 || settings.fabric.is_some() || !settings.strokes.is_empty()){
        return Err("补边仅适用于局部选区任务".into());
    }
    plain(returned, false)?;
    let mut image = read_image(returned, None)?;
    check_cancel(cancel)?;
    let [_, _, w, h] = task.rect;
    let (tw, th) = upload_size(w, h);
    if settings.center_crop {
        let (rw, rh) = image.dimensions();
        let scale = (rw as f64 / tw as f64).min(rh as f64 / th as f64);
        let cw = ((tw as f64 * scale).round() as u32).clamp(1, rw);
        let ch = ((th as f64 * scale).round() as u32).clamp(1, rh);
        if (cw, ch) != (rw, rh) {
            image = image.crop_imm((rw - cw) / 2, (rh - ch) / 2, cw, ch);
        }
    }
    let (rw, rh) = (image.width() as usize, image.height() as usize);
    if rw < tw.min(64) || rh < th.min(64) {
        return Err("返回图片过小，请下载原尺寸图片".into());
    }
    let aspect = rw as f64 * th as f64 / (rh as f64 * tw as f64);
    if !(0.98..=1.02).contains(&aspect) {
        return Err(format!("返回图 {rw}×{rh} 与图1（{tw}×{th}）宽高比不符，请保持原构图并返回完整图1"));
    }
    check_cancel(cancel)?;
    let mut generated = ImageF::from_u8(rw, rh, image.into_rgb8().as_raw());
    let (width, height) = (task.width, task.height);
    let mut alpha = read_image(&dir.join(ALPHA), Some((width, height, ColorType::L8)))?.into_luma8().into_raw();
    if let Some([left, top, cw, ch]) = keep {
        for (y, row) in alpha.chunks_exact(width).enumerate() {
            check_cancel(cancel)?;
            let center = (top..top + ch).contains(&y);
            if row.iter().enumerate().any(|(x, &a)| a != if center && (left..left + cw).contains(&x) { 0 } else { 255 }) {
                return Err("扩图蒙版与原画面范围不符，请重新准备任务".into());
            }
        }
    } else if full {
        if alpha.iter().any(|&a| a != 255) {
            return Err("整图任务的蒙版已更改，请重新准备任务".into());
        }
    } else if upload_rect(super::region(width, height, &alpha)?, width, height, false) != task.rect {
        return Err("软蒙版与任务选区不符，请重新准备任务".into());
    }
    check_cancel(cancel)?;
    let base = read_image(&dir.join(BASE), Some((width, height, ColorType::Rgb8)))?.into_rgb8();
    check_cancel(cancel)?;
    let mut canvas = ImageF::from_u8(width, height, base.as_raw());
    drop(base);
    super::harmonize::correct(&canvas,&mut generated,&alpha,task.rect,settings.match_light,cancel)?;
    super::seam::harmonize(&canvas,&generated,&mut alpha,task.rect,settings.amount as f32,cancel)?;
    correct(&mut alpha,task,manifest.bounds,&settings.strokes)?;
    if let Some(tone)=settings.fabric{
        super::fabric::match_garment(&canvas,&mut generated,&alpha,task.rect,tone,cancel)?;
    }
    let mut rgba = keep.is_none().then(|| vec![0; width * height * 4]);
    blend(&mut canvas, &alpha, &generated, task.rect, rgba.as_deref_mut(), cancel)?;
    drop(generated);
    if let Some(keep) = keep {
        match_borders(&mut canvas, keep);
    }
    check_cancel(cancel)?;
    let merged = canvas.to_u8();
    drop(canvas);
    let save = |name: &str, bytes: &[u8], color| {
        check_cancel(cancel)?;
        let data = png(bytes, width, height, color)?;
        check_cancel(cancel)?;
        let path = batch::write_new_output(&dir.join(name), &data)?;
        if let Err(e) = check_cancel(cancel) {
            let _ = fs::remove_file(path);
            return Err(e);
        }
        Ok(path)
    };
    let merged = save("merged.png", &merged, ColorType::Rgb8)?;
    let layer = match rgba {
        Some(pixels) => match save("layer.png", &pixels, ColorType::Rgba8) {
            Ok(path) => Some(path),
            Err(e) => {
                let _ = fs::remove_file(merged);
                return Err(e);
            }
        },
        None => None,
    };
    Ok(Output { merged, layer })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{layers::ImageLayer, local::LocalLayer};

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            Self(new_dir(&std::env::temp_dir()).unwrap())
        }

        fn solid(&self, name: &str, w: usize, h: usize, rgb: [u8; 3]) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, png(&rgb.repeat(w * h), w, h, ColorType::Rgb8).unwrap()).unwrap();
            path
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn series_keeps_an_ordered_reference_without_transparent_pixels_or_file_paths(){
        let tmp=Temp::new();
        let src=tmp.solid("photo.png",260,170,[60;3]);
        let layer=tmp.0.join("not-for-export.png");
        let mut pixels=[1,2,3,0].repeat(120*80);
        for y in 5..65{for x in 10..90{
            if x!=40{pixels[(y*120+x)*4..(y*120+x)*4+4].copy_from_slice(&[20,35,55,255]);}
        }}
        fs::write(&layer,png(&pixels,120,80,ColorType::Rgba8).unwrap()).unwrap();
        let style=Reference::open(&layer,ReferenceKind::Outfit).unwrap();
        fs::remove_file(&layer).unwrap();
        let mut opts=BatchOptions::default();
        opts.params.local_layers.push(LocalLayer{radius:22.,..Default::default()});
        let cancel=AtomicBool::new(false);
        let task=prepare_series(&src,&tmp.0,&opts,Target::Selection(0),"蓝色",&style,&cancel).unwrap();
        assert_eq!(task.reference,Some(ReferenceKind::Outfit));
        assert!(!task.full && task.prompt.contains("图3"));
        assert!(!fs::read_to_string(task.dir.join(META)).unwrap().contains("not-for-export"));
        let loaded=load(&task.dir).unwrap();
        assert_eq!(loaded,task);
        let files=uploads(&loaded).unwrap();
        assert_eq!(files.len(),3);
        assert_eq!(files[2],style.bytes());
        let sample=image::load_from_memory(&files[2]).unwrap().into_rgb8();
        assert_eq!(sample.dimensions(),(80,60));
        assert_eq!(sample.get_pixel(0,0).0,[20,35,55]);
        assert_eq!(sample.get_pixel(30,0).0,[128;3]);
        assert_eq!(verified_upload_paths(&task,&files).unwrap()[2],task.dir.join(REFERENCE));
        fs::write(task.dir.join(REFERENCE),&files[0]).unwrap();
        assert!(uploads(&task).is_err());
        assert!(verified_upload_paths(&task,&files).is_err());
    }

    #[test]
    fn local_reblend_is_repeatable_and_respects_clip_and_layer_alpha(){
        let tmp=Temp::new();
        let src=tmp.solid("photo.png",300,200,[60;3]);
        let mut opts=BatchOptions::default();
        opts.params.local_layers.push(LocalLayer{radius:16.,..Default::default()});
        let cancel=AtomicBool::new(false);
        let task=prepare(&src,&tmp.0,&opts,Target::Bounded(0,[0.3,0.2,0.8,0.9]),"衣服",&cancel).unwrap();
        let replacement=tmp.solid("result.png",300,200,[15,20,50]);
        let brush=|x,erase|crate::local::BrushStroke{radius:3.,feather:20.,erase,points:vec![[x,50.]]};
        let settings=Refine{amount:65,strokes:vec![brush(20.,false),brush(35.,false),brush(50.,true)],..Default::default()};
        let out=finish_refined(&task,&replacement,&settings,&cancel).unwrap();
        let layer=image::open(out.layer.unwrap()).unwrap().into_rgba8();
        for (x,alpha) in [(60,0),(105,255),(150,0)]{assert_eq!(layer.get_pixel(x,100).0[3],alpha);}
        let original=finish(&task,&replacement,&cancel).unwrap();
        assert_ne!(out.merged,original.merged);
        assert_eq!(image::open(original.layer.unwrap()).unwrap().into_rgba8().get_pixel(105,100).0[3],0);
    }

    #[test]
    fn selection_round_trip_preserves_unselected_pixels_and_returns_straight_alpha_layer() {
        let tmp = Temp::new();
        let src = tmp.0.join("private-name.png");
        let mut source = Vec::new();
        let mut encoder = PngEncoder::new(&mut source);
        encoder.set_exif_metadata(b"private-marker".to_vec()).unwrap();
        encoder.write_image(&vec![0; 640 * 480 * 3], 640, 480, ColorType::Rgb8.into()).unwrap();
        fs::write(&src, &source).unwrap();
        let mut options = BatchOptions::default();
        options.params.local_layers.push(LocalLayer { radius: 8., ..Default::default() });
        let background = [20, 50, 90];
        options.params.image_layers.push(ImageLayer {
            path: tmp.solid("overlay.png", 640, 480, background), scale: 100., ..Default::default()
        });
        let cancel = AtomicBool::new(false);
        let task = prepare(&src, &tmp.0, &options, Target::Selection(0), "换成蓝色", &cancel).unwrap();
        assert!(!task.is_extend);
        assert_eq!(task, load(&task.dir).unwrap());
        assert_eq!(task.rect, [128, 48, 384, 384]);
        assert!(task.prompt.contains("换成蓝色") && task.prompt.contains("完整图1"));
        assert!(!fs::read_to_string(task.dir.join(META)).unwrap().contains("private-name"));
        let upload = task.dir.join("upload");
        assert_eq!(fs::read_dir(&upload).unwrap().count(), 2);
        for name in ["01-image.png", "02-mask.png"] {
            let path = upload.join(name);
            assert_eq!(image::image_dimensions(&path).unwrap(), (384, 384));
            let mut decoder = ImageReader::open(path).unwrap().into_decoder().unwrap();
            assert!(decoder.exif_metadata().unwrap().is_none());
        }
        let mask = image::open(upload.join("02-mask.png")).unwrap().into_luma8();
        assert!(mask.as_raw().iter().all(|&a| a == 0 || a == 255));
        assert_eq!(mask.get_pixel(192, 192)[0], 255);
        assert_eq!(mask.get_pixel(0, 0)[0], 0);
        let result = [220, 10, 100];
        let returned = tmp.solid("result.png", 192, 192, result);
        let output = finish(&task, &returned, &cancel).unwrap();
        let merged = image::open(&output.merged).unwrap().into_rgb8();
        let layer = image::open(output.layer.as_ref().unwrap()).unwrap().into_rgba8();
        let alpha = image::open(task.dir.join(ALPHA)).unwrap().into_luma8();
        assert_eq!(merged.dimensions(), (640, 480));
        assert_eq!(layer.dimensions(), merged.dimensions());
        assert!(alpha.as_raw().iter().any(|&a| (1..255).contains(&a)));
        for ((rgb, rgba), value) in merged.pixels().zip(layer.pixels()).zip(alpha.pixels()) {
            let a = value[0];
            assert_eq!(rgba[3], a);
            if a == 0 {
                assert_eq!(rgb.0, background);
                assert_eq!(rgba.0, [0; 4]);
            } else {
                assert_eq!(&rgba.0[..3], &result);
                for c in 0..3 {
                    let expected = (background[c] as u32 * (255 - a as u32) + result[c] as u32 * a as u32 + 127) / 255;
                    assert_eq!(rgb[c], expected as u8);
                }
            }
        }
        let again = finish(&task, &returned, &cancel).unwrap();
        assert_ne!(output.merged, again.merged);
        assert_ne!(output.layer, again.layer);
        assert_eq!(fs::read(src).unwrap(), source);
    }

    #[test]
    fn one_sided_extension_scales_both_uploads_and_preserves_the_original_frame() {
        let tmp = Temp::new();
        let src = tmp.solid("photo.png", 1920, 320, [50, 70, 100]);
        let options = BatchOptions { working_px: 1920, ..Default::default() };
        let cancel = AtomicBool::new(false);
        let task = prepare(&src, &tmp.0, &options, Target::Extend([25, 0, 0, 0]), "延伸", &cancel).unwrap();
        assert!(task.is_extend);
        assert_eq!(task.rect, [0, 0, 2400, 320]);
        for name in ["upload/01-image.png", "upload/02-mask.png"] {
            assert_eq!(image::image_dimensions(task.dir.join(name)).unwrap(), (2048, 273));
        }
        let returned = tmp.solid("result.png", 2048, 273, [180; 3]);
        let output = finish(&task, &returned, &cancel).unwrap();
        assert!(output.layer.is_none());
        let merged = image::open(output.merged).unwrap().into_rgb8();
        assert_eq!(merged.dimensions(), (2400, 320));
        assert_eq!(merged.get_pixel(0, 0).0, [180; 3]);
        assert_eq!(image::imageops::crop_imm(&merged, 480, 0, 1920, 320).to_image(), image::open(src).unwrap().into_rgb8());
    }

    #[test]
    fn full_edit_exports_only_the_rendered_photo_and_imports_the_entire_result() {
        let tmp = Temp::new();
        let src = tmp.solid("photo.png", 256, 160, [70; 3]);
        let mut options = BatchOptions::default();
        options.params.local_layers.push(LocalLayer { exposure: 40., ..Default::default() });
        let cancel = AtomicBool::new(false);
        let task = prepare_full(&src, &tmp.0, &options, "整张改成水彩画", &cancel).unwrap();
        assert_eq!(task.rect, [0, 0, 256, 160]);
        assert!(!task.is_extend && task.prompt.contains("256×160") && !task.prompt.contains("图2"));
        let upload = task.dir.join("upload");
        assert_eq!(fs::read_dir(&upload).unwrap().count(), 1);
        let photo = image::open(upload.join("01-image.png")).unwrap().into_rgb8();
        fs::copy(&src, task.dir.join(GUIDE)).unwrap();
        let preview = uploads(&task).unwrap();
        assert_eq!(preview.len(), 1);
        assert_eq!(verified_upload_paths(&task, &preview).unwrap(), [task.dir.join(PHOTO)]);
        assert_eq!(image::load_from_memory(&preview[0]).unwrap().into_rgb8(), photo);
        assert_eq!(photo, image::open(task.dir.join(BASE)).unwrap().into_rgb8());
        assert!(photo.get_pixel(128, 80)[0] > photo.get_pixel(0, 0)[0]);
        assert!(image::open(task.dir.join(ALPHA)).unwrap().into_luma8().as_raw().iter().all(|&a| a == 255));
        let returned = tmp.solid("result.png", 512, 320, [10, 20, 30]);
        let output = finish(&load(&task.dir).unwrap(), &returned, &cancel).unwrap();
        let merged = image::open(output.merged).unwrap().into_rgb8();
        let layer = image::open(output.layer.unwrap()).unwrap().into_rgba8();
        assert_eq!(merged.dimensions(), (256, 160));
        assert!(merged.pixels().all(|p| p.0 == [10, 20, 30]));
        assert!(layer.pixels().all(|p| p.0 == [10, 20, 30, 255]));
    }

    #[test]
    fn preview_returns_only_ordered_reencoded_png_snapshots_without_metadata() {
        let tmp = Temp::new();
        let src = tmp.solid("photo.png", 100, 100, [70; 3]);
        let task = prepare(&src, &tmp.0, &BatchOptions::default(), Target::Extend([10, 0, 0, 0]),
            "延伸", &AtomicBool::new(false)).unwrap();
        let photo = task.dir.join(PHOTO);
        let guide = task.dir.join(GUIDE);
        fs::copy(&src, task.dir.join("upload/00-unrelated.png")).unwrap();
        let clean = uploads(&task).unwrap();
        assert_eq!(verified_upload_paths(&task, &clean).unwrap(), [photo.clone(), guide.clone()]);
        assert!(verified_upload_paths(&task, &clean[..1]).is_err());
        let expected = image::open(&photo).unwrap().into_rgb8();
        let mut encoder = PngEncoder::new(File::create(&photo).unwrap());
        encoder.set_exif_metadata(b"private-marker".to_vec()).unwrap();
        encoder.write_image(expected.as_raw(), 110, 100, ColorType::Rgb8.into()).unwrap();
        let preview = uploads(&task).unwrap();
        assert_eq!(preview.len(), 2);
        assert!(verified_upload_paths(&task, &preview).is_err());
        assert_eq!(image::load_from_memory(&preview[1]).unwrap(), image::open(&guide).unwrap());
        let mut decoder = ImageReader::with_format(std::io::Cursor::new(&preview[0]), ImageFormat::Png)
            .into_decoder().unwrap();
        assert!(decoder.exif_metadata().unwrap().is_none());
        fs::write(&guide, png(&vec![127; 110 * 100], 110, 100, ColorType::L8).unwrap()).unwrap();
        assert!(uploads(&task).is_err());
        fs::write(&guide, &preview[1]).unwrap();
        fs::write(&photo, &preview[1]).unwrap();
        assert!(uploads(&task).is_err());
        fs::copy(&src, &photo).unwrap();
        assert!(uploads(&task).is_err());
        image::save_buffer_with_format(&photo, expected.as_raw(), 110, 100, ColorType::Rgb8, ImageFormat::Jpeg).unwrap();
        assert!(uploads(&task).is_err());
        // A renamed hard link can have the correct dimensions and format.
        fs::remove_file(&photo).unwrap();
        fs::hard_link(task.dir.join(BASE), &photo).unwrap();
        assert!(uploads(&task).is_err());
        assert_eq!(image::load_from_memory(&preview[0]).unwrap().into_rgb8(), expected);
    }

    #[test]
    fn center_crop_is_opt_in_and_maps_both_orientations_through_the_same_soft_mask() {
        let tmp = Temp::new();
        let src = tmp.solid("photo.png", 128, 96, [70; 3]);
        let cancel = AtomicBool::new(false);
        let mut options = BatchOptions::default();
        options.params.local_layers.push(LocalLayer::default());
        let task = prepare(&src, &tmp.0, &options, Target::Selection(0), "换背景", &cancel).unwrap();
        let reference = image::RgbImage::from_fn(128, 96, |x, y| image::Rgb([x as u8, y as u8, 120]));
        let returned = tmp.0.join("result.png");
        reference.save(&returned).unwrap();
        let direct = finish(&task, &returned, &cancel).unwrap();
        let expected = image::open(direct.merged).unwrap();
        let layer = image::open(direct.layer.unwrap()).unwrap();
        for (w, h) in [(193, 96), (128, 171)] {
            let mut image = image::RgbImage::from_pixel(w, h, image::Rgb([250, 240, 0]));
            image::imageops::replace(&mut image, &reference, ((w - 128) / 2).into(), ((h - 96) / 2).into());
            image.save(&returned).unwrap();
            assert!(finish(&task, &returned, &cancel).unwrap_err().contains("宽高比"));
            let output = finish_center_crop(&task, &returned, &cancel).unwrap();
            assert_eq!(image::open(output.merged).unwrap(), expected);
            assert_eq!(image::open(output.layer.unwrap()).unwrap(), layer);
        }
        let tiny = tmp.solid("tiny.png", 64, 100, [10; 3]);
        assert!(finish_center_crop(&task, &tiny, &cancel).unwrap_err().contains("过小"));
        cancel.store(true, Ordering::Relaxed);
        assert!(finish_center_crop(&task, &returned, &cancel).unwrap_err().contains("取消"));
    }

    #[test]
    fn rejects_cancellation_incompatible_returns_and_unsafe_or_changed_tasks() {
        let tmp = Temp::new();
        let src = tmp.solid("photo.png", 100, 100, [70; 3]);
        let options = BatchOptions::default();
        let cancel = AtomicBool::new(true);
        let start = || prepare(&src, &tmp.0, &options, Target::Extend([10, 0, 0, 0]), "延伸", &cancel);
        assert!(start().is_err());
        assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 1);
        cancel.store(false, Ordering::Relaxed);
        let task = start().unwrap();
        assert_ne!(task.dir, start().unwrap().dir);
        let returned = tmp.solid("result.png", 110, 100, [10; 3]);
        cancel.store(true, Ordering::Relaxed);
        assert!(finish(&task, &returned, &cancel).is_err());
        cancel.store(false, Ordering::Relaxed);
        assert!(finish(&task, &src, &cancel).unwrap_err().contains("宽高比"));
        assert!(finish(&task, &tmp.solid("tiny.png", 11, 10, [0; 3]), &cancel).is_err());
        let meta = task.dir.join(META);
        let original: serde_json::Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
        for (key, value) in [
            ("rect", serde_json::json!([usize::MAX, 0, 110, 100])),
            ("base", serde_json::json!("../../other.png")),
            ("keep", serde_json::json!([0, 0, 110, 101])),
        ] {
            let mut modified = original.clone();
            modified[key] = value;
            fs::write(&meta, modified.to_string()).unwrap();
            assert!(load(&task.dir).is_err());
        }
        fs::write(&meta, original.to_string()).unwrap();
        fs::write(task.dir.join(ALPHA), png(&vec![255; 110 * 100], 110, 100, ColorType::L8).unwrap()).unwrap();
        assert!(finish(&task, &returned, &cancel).is_err());
        assert!(!task.dir.join("merged.png").exists());
    }
}

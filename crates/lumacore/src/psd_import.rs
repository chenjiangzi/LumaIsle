//! PSD and PSB composite images, plus explicit extraction of flat RGB pixel stacks.
//! All sections are bounded. Opening a document never writes files or follows links.
// https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use crate::{
    image::ImageF,
    io::{Source, ColorSpace},
    layers::{Blend, ImageLayer},
    project::{Project, ORIGINAL_SIZE},
};

const BAD: &str = "PSD 文件截断或数据长度无效";
const UNSUPPORTED: &str = "仅可拆分有不透明底图的普通 RGB 像素图层，复杂文档请直接打开合并图";
const MAX_PIXELS: usize = 60_000_000;
const MAX_BYTES: u64 = 1_500_000_000;

#[path = "psd_channels.rs"]
mod channels;

struct Document<R> {
    input: R,
    width: usize,
    height: usize,
    channels: usize,
    psb: bool,
    depth: usize,
    mode: usize,
    icc: Option<Vec<u8>>,
    layer_start: u64,
    composite: u64,
    end: u64,
}

fn fixed<const N: usize>(input: &mut impl Read) -> Result<[u8; N], String> {
    let mut buf = [0; N];
    input.read_exact(&mut buf).map_err(|_| BAD)?;
    Ok(buf)
}

fn short(input: &mut impl Read) -> Result<usize, String> {
    Ok(u16::from_be_bytes(fixed(input)?) as usize)
}

fn long(input: &mut impl Read) -> Result<usize, String> {
    Ok(u32::from_be_bytes(fixed(input)?) as usize)
}

fn pos(input: &mut impl Seek) -> Result<u64, String> {
    input.stream_position().map_err(|_| BAD.into())
}

fn seek(input: &mut impl Seek, target: u64) -> Result<(), String> {
    input.seek(SeekFrom::Start(target)).map_err(|_| BAD)?;
    Ok(())
}

fn block_end(input: &mut (impl Read + Seek), limit: u64) -> Result<u64, String> {
    section_end(input, limit, false)
}

fn length(input: &mut impl Read, wide: bool) -> Result<u64, String> {
    if wide { Ok(u64::from_be_bytes(fixed(input)?)) } else { Ok(long(input)? as u64) }
}

fn section_end(input: &mut (impl Read + Seek), limit: u64, wide: bool) -> Result<u64, String> {
    let length = length(input, wide)?;
    pos(input)?.checked_add(length).filter(|&end| end <= limit).ok_or_else(|| BAD.into())
}

fn buffer<T: Default + Clone>(count: usize) -> Result<Vec<T>, String> {
    let mut v = Vec::new();
    v.try_reserve_exact(count).map_err(|_| "内存不足，请缩小 PSD 文件")?;
    v.resize(count, T::default());
    Ok(v)
}

/// One PackBits row. Reject a run crossing the row boundary. -128 is a no-op.
fn unpack(mut encoded: &[u8], row: &mut [u8]) -> Result<(), String> {
    let mut offset = 0;
    while let Some((&code, tail)) = encoded.split_first() {
        encoded = tail;
        let len = match code {
            128 => continue,
            0..=127 => code as usize + 1,
            _ => 257 - code as usize,
        };
        let dst = row.get_mut(offset..offset + len).ok_or(BAD)?;
        if code <= 127 {
            dst.copy_from_slice(encoded.get(..len).ok_or(BAD)?);
            encoded = &encoded[len..];
        } else {
            let (&v, rest) = encoded.split_first().ok_or(BAD)?;
            dst.fill(v);
            encoded = rest;
        }
        offset += len;
    }
    if offset != row.len() { return Err(BAD.into()); }
    Ok(())
}

// Image resource 1039 stores an ICC profile. Both the Pascal name and the
// payload are even-padded. Bound every record before allocating profile data.
fn resources(r:&mut (impl Read + Seek), end:u64, rgb:bool)->Result<Option<Vec<u8>>,String> {
    let mut profile=None;
    while pos(r)?<end {
        let marker = fixed::<4>(r)?;
        let id = short(r)?;
        let n = fixed::<1>(r)?[0] as u64;
        let start = pos(r)? + n + (n + 1) % 2;
        if start + 4 > end { return Err(BAD.into()); }
        seek(r,start)?;
        let len = long(r)? as u64;
        let next = pos(r)? + len + len % 2;
        if next > end { return Err(BAD.into()); }
        if rgb && id==1039 && marker==*b"8BIM" {
            if profile.is_some() || !(128..=16*1024*1024).contains(&len) {
                return Err("PSD 嵌入的 ICC 重复或大小无效".into());
            }
            let mut data = buffer::<u8>(len as usize)?;
            r.read_exact(&mut data).map_err(|_|BAD)?;
            if &data[16..20]!=b"RGB " || &data[36..40]!=b"acsp" {
                return Err("PSD 的 ICC 不是有效 RGB 配置".into());
            }
            profile=Some(data);
        }
        seek(r,next)?;
    }
    Ok(profile)
}

impl<R: Read + Seek> Document<R> {
    fn new(mut input: R) -> Result<Self, String> {
        if fixed::<4>(&mut input)? != *b"8BPS" { return Err("不是 PSD 或 PSB 文档".into()); }
        let psb = match short(&mut input)? {
            1 => false, 2 => true, _ => return Err("不支持的 Photoshop 文档版本".into()),
        };
        if fixed::<6>(&mut input)? != [0; 6] { return Err(BAD.into()); }
        let channels = short(&mut input)?;
        let height = long(&mut input)?;
        let width = long(&mut input)?;
        let max_edge = if psb { 300_000 } else { 30_000 };
        if !(1..=max_edge).contains(&height) || !(1..=max_edge).contains(&width)
            || width.saturating_mul(height) > MAX_PIXELS {
            return Err("PSD / PSB 尺寸无效或超过 6000 万像素".into());
        }
        let depth = short(&mut input)?;
        let mode = short(&mut input)?;
        // Supported colour mode identifiers equal their base channel counts.
        if !matches!(mode, 1 | 3 | 4) || !matches!(depth, 8 | 16 | 32) || !(mode..=56).contains(&channels) {
            return Err("请使用 8、16 或 32 位的灰度、RGB 或 CMYK 文档".into());
        }
        let end = input.seek(SeekFrom::End(0)).map_err(|_| BAD)?;
        seek(&mut input, 26)?;
        let mode_end = block_end(&mut input, end)?;
        seek(&mut input, mode_end)?;
        let res_end = block_end(&mut input, end)?;
        let icc = resources(&mut input, res_end, mode==3 && depth!=32)?;
        let composite = section_end(&mut input, end, psb)?;
        let layer_start = pos(&mut input)?;
        if end - composite < 2 { return Err("PSD 缺少合并图，请启用最大兼容性后重新保存".into()); }
        Ok(Self { input, width, height, channels, psb, depth, mode, icc, layer_start, composite, end })
    }

    fn merged(mut self, space:ColorSpace) -> Result<Source, String> {
        let (w, h) = (self.width, self.height);
        seek(&mut self.input, self.composite)?;
        let mut pixels = Vec::new();
        let (depth, mode) = (self.depth, self.mode);
        // Allocate the output only once the channel layout has passed validation.
        channels::Planes { w, h, count: self.channels, depth, psb: self.psb }
            .read(&mut self.input, self.end, |c, y, row| {
                if c >= mode { return Ok(()); }
                if pixels.is_empty() { pixels = buffer::<f32>(w*h*3)?; }
                let dst = &mut pixels[y*w*3..(y+1)*w*3];
                for (pixel, bytes) in dst.chunks_exact_mut(3).zip(row.chunks_exact(depth/8)) {
                    let value = match bytes {
                        [v] => *v as f32 * (1. / 255.),
                        [a,b] => u16::from_be_bytes([*a,*b]) as f32 * (1. / 65535.),
                        [a,b,c,d] => {
                            let linear = f32::from_be_bytes([*a,*b,*c,*d]);
                            if !linear.is_finite() { return Err("PSD 包含无效浮点像素".into()); }
                            crate::color::linear_to_srgb(linear.clamp(0.,1.))
                        }
                        _ => unreachable!(),
                    };
                    // PSD stores inverted CMYK. This is a device-independent
                    // approximation for unprofiled files, not an ICC transform.
                    if mode == 1 { pixel.fill(value); }
                    else if c == 3 { for v in pixel { *v *= value; } }
                    else { pixel[c] = value; }
                }
                Ok(())
            })?;
        let mut img=ImageF::from_vec(w,h,pixels);
        crate::working_rgb::input(&mut img,self.icc.as_deref(),space)?;
        Ok(Source { img, exif_segment: None, orientation: 1, format: None })
    }
}

fn open(path: &Path) -> Result<Document<BufReader<File>>, String> {
    let file = File::open(path).map_err(|e| format!("无法读取 {}：{e}",path.display()))?;
    Document::new(BufReader::new(file))
}

/// Open a merged preview directly without copying the layer section into RAM.
pub fn load(path: &Path) -> Result<Source, String> { load_in(path,ColorSpace::Srgb) }
pub(crate) fn load_in(path:&Path, space:ColorSpace)->Result<Source,String>{open(path)?.merged(space)}

pub fn decode(bytes: &[u8]) -> Result<Source, String> { decode_in(bytes,ColorSpace::Srgb) }
pub(crate) fn decode_in(bytes:&[u8],space:ColorSpace)->Result<Source,String>{Document::new(Cursor::new(bytes))?.merged(space)}

struct Layer {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    channels: Vec<(usize,u64)>,
    opacity: u8,
    enabled: bool,
    blend: Blend,
    name: String,
}

// Tagged block lengths are generally 32 bits, even for PSB. Only the
// documented large record keys use a 64-bit length in version 2 files.
fn tag(r: &mut (impl Read + Seek), end: u64, psb: bool) -> Result<([u8;4],u64),String> {
    if !matches!(&fixed::<4>(r)?, b"8BIM" | b"8B64") { return Err(UNSUPPORTED.into()); }
    let key = fixed::<4>(r)?;
    let wide = psb && matches!(&key, b"LMsk" | b"Lr16" | b"Lr32" | b"Layr" | b"Mt16" | b"Mt32"
        | b"Mtrn" | b"Alph" | b"FMsk" | b"lnk2" | b"lnk3" | b"lnkE" | b"FXid" | b"FEid" | b"FELS"
        | b"PxSD" | b"pths" | b"extd" | b"extn" | b"cinf" | b"artd");
    Ok((key, section_end(r,end,wide)?))
}

impl Layer {
    fn record(r: &mut (impl Read + Seek), w: usize, h: usize, end: u64, psb: bool) -> Result<Self,String> {
        let (y,x) = (long(r)?,long(r)?);
        let (bottom,right) = (long(r)?,long(r)?);
        if y >= bottom || x >= right || bottom > h || right > w { return Err(UNSUPPORTED.into()); }
        let (w,h) = (right-x,bottom-y);
        let count = short(r)?;
        if !(3..=4).contains(&count) { return Err(UNSUPPORTED.into()); }
        let mut channels = Vec::with_capacity(count);
        for _ in 0..count {
            let id = match short(r)? {
                65535 => 3, n @ 0..=2 => n, _ => return Err(UNSUPPORTED.into()),
            };
            let size = length(r, psb)?;
            if size < 2 || size > MAX_BYTES || id >= count || channels.iter().any(|&(c,_)| c == id) {
                return Err(BAD.into());
            }
            channels.push((id,size));
        }
        if fixed::<4>(r)? != *b"8BIM" { return Err(BAD.into()); }
        let code = fixed::<4>(r)?;
        let blend = Blend::ALL.into_iter().find(|b| b.psd() == &code).ok_or(UNSUPPORTED)?;
        let [opacity,clipping,flags,_] = fixed::<4>(r)?;
        if clipping != 0 || flags & 16 != 0 { return Err(UNSUPPORTED.into()); }
        let extra = block_end(r,end)?;
        if long(r)? != 0 { return Err(UNSUPPORTED.into()); }
        let ranges = long(r)?;
        if ranges % 8 != 0 || ranges > 8*57 { return Err(UNSUPPORTED.into()); }
        for _ in 0..ranges/4 {
            if long(r)? != 65535 { return Err(UNSUPPORTED.into()); }
        }
        let size = fixed::<1>(r)?[0] as usize;
        let next = pos(r)? + ((size+1).next_multiple_of(4)-1) as u64;
        if next > extra { return Err(BAD.into()); }
        let mut bytes = vec![0;size];
        r.read_exact(&mut bytes).map_err(|_| BAD)?;
        let mut name = String::from_utf8_lossy(&bytes).into_owned();
        seek(r,next)?;
        while pos(r)? < extra {
            let (key,stop) = tag(r,extra,psb)?;
            match &key {
                b"luni" => {
                    let n = long(r)?;
                    if n>4096 || pos(r)? + (n*2) as u64 > stop { return Err(BAD.into()); }
                    let mut utf16 = vec![0u16;n];
                    for ch in &mut utf16 { *ch = short(r)? as u16; }
                    name = String::from_utf16(&utf16).map_err(|_| BAD)?;
                }
                // Ignore descriptive metadata only. A group, mask, effect,
                // adjustment or smart object would change the rendered stack.
                b"lyid" | b"lclr" | b"lnsr" | b"lspf" | b"shmd" | b"fxrp" | b"name" | b"lyvr" => {}
                b"iOpa" if pos(r)? < stop && fixed::<1>(r)?[0] == 255 => {}
                _ => return Err(UNSUPPORTED.into()),
            }
            seek(r,stop)?;
        }
        Ok(Self { x,y,w,h,channels,opacity,enabled: flags & 2 == 0,blend,name })
    }

    fn full_rgb(&self, w: usize, h: usize) -> bool {
        self.w == w && self.h == h && self.opacity == 255 && self.blend == Blend::Normal
    }

    fn to_png(&self, r: &mut (impl Read + Seek), file: &File, psb: bool, depth: usize, base: bool, icc: Option<&[u8]>) -> Result<(), String> {
        use image::{codecs::png::{PngEncoder, CompressionType, FilterType}, ImageEncoder, ExtendedColorType};
        let count = self.channels.len();
        let step = depth/8;
        let mut pixels = buffer::<u8>(self.w*self.h*count*step)?;
        for &(c, len) in &self.channels {
            let end = pos(r)?.checked_add(len).ok_or(BAD)?;
            channels::Planes { w:self.w, h:self.h, count:1, depth, psb }.read(r,end,|_,y,row| {
                if base && c==3 && row.iter().any(|&v| v!=255) { return Err(UNSUPPORTED.into()); }
                let start = y*self.w*count*step;
                for (pixel,sample) in pixels[start..].chunks_exact_mut(count*step).zip(row.chunks_exact(step)) {
                    if step==1 { pixel[c] = sample[0]; }
                    else {
                        let value = u16::from_be_bytes([sample[0],sample[1]]);
                        pixel[c*2..c*2+2].copy_from_slice(&value.to_ne_bytes());
                    }
                }
                Ok(())
            })?;
            if pos(r)? != end { return Err(BAD.into()); }
        }
        let mut writer = BufWriter::new(file);
        let color = match (count,depth) {
            (3,8) => ExtendedColorType::Rgb8, (4,8) => ExtendedColorType::Rgba8,
            (3,16) => ExtendedColorType::Rgb16, (4,16) => ExtendedColorType::Rgba16,
            _ => return Err(UNSUPPORTED.into()),
        };
        let mut encoder=PngEncoder::new_with_quality(&mut writer,CompressionType::Fast,FilterType::Sub);
        if let Some(icc)=icc {
            encoder.set_icc_profile(icc.to_vec()).map_err(|e|format!("写入 PSD 图层 ICC 失败，{e}"))?;
        }
        encoder.write_image(&pixels,self.w as u32,self.h as u32,color)
            .map_err(|e| format!("写入 PSD 图层失败：{e}"))?;
        writer.flush().map_err(|e|e.to_string())
    }
}

/// Photoshop often stores the 16-bit stack inside Lr16 instead of the
/// primary layer section. Locate that block without reading linked data.
fn layer_body<R:Read+Seek>(doc: &mut Document<R>) -> Result<u64,String> {
    let r = &mut doc.input;
    seek(r,doc.layer_start)?;
    let primary = section_end(r,doc.composite,doc.psb)?;
    if pos(r)? < primary { return Ok(primary); }
    if doc.composite - primary < 4 { return Err(UNSUPPORTED.into()); }
    let tail = block_end(r,doc.composite)?;
    seek(r,tail)?;
    while pos(r)? < doc.composite {
        let (key,end) = tag(r,doc.composite,doc.psb)?;
        if key == *b"Layr" || (doc.depth==16 && key==*b"Lr16") { return Ok(end); }
        let size = end-pos(r)?;
        let next = end + (4-size%4)%4;
        if next > doc.composite { return Err(BAD.into()); }
        seek(r,next)?;
    }
    Err(UNSUPPORTED.into())
}

/// Extract supported raster layers to a *new* directory, returning a portable
/// project file. Sliders are not recoverable from a baked RGB layer.
pub fn extract_project(path: &Path, new_directory: &Path) -> Result<PathBuf,String> {
    let mut doc = open(path)?;
    let (w,h) = (doc.width,doc.height);
    if doc.mode != 3 || doc.depth == 32 || doc.composite-doc.layer_start < 6 { return Err(UNSUPPORTED.into()); }
    let end = layer_body(&mut doc)?;
    let r = &mut doc.input;
    let count = (short(r)? as i16).unsigned_abs() as usize;
    if !(1..=8003).contains(&count) { return Err(UNSUPPORTED.into()); }
    let mut layers = Vec::with_capacity(count);
    let mut bytes = 0u64;
    let mut expanded = 0u64;
    for _ in 0..count {
        let layer = Layer::record(r,w,h,end,doc.psb)?;
        bytes += layer.channels.iter().map(|&(_,n)| n).sum::<u64>();
        expanded += (layer.w*layer.h*layer.channels.len()*(doc.depth/8)) as u64;
        if bytes > MAX_BYTES || expanded > MAX_BYTES { return Err("PSD 图层数据超过光屿限制".into()); }
        layers.push(layer);
    }
    let data = pos(r)?;
    let available = end.checked_sub(data).ok_or(BAD)?;
    if bytes > available || available - bytes > 3 { return Err(BAD.into()); }
    // Our writer puts a hidden reference before the edited base. Other
    // stacks need an opaque, full-frame first layer to be representable.
    let base = usize::from(layers[0].name=="原片 · 裁切后" && !layers[0].enabled && layers[0].full_rgb(w,h)
        && layers[0].channels.len()==3 && layers.get(1).is_some_and(|l| l.name=="光屿精修"));
    let edited = layers.get(base).ok_or(UNSUPPORTED)?;
    if !edited.full_rgb(w,h) || !edited.enabled { return Err(UNSUPPORTED.into()); }
    for layer in layers.iter().skip(base+1) {
        if layer.w*100 < w && layer.h*100 < h {
            return Err("该 PSD 含小于图层最小缩放范围的图层，请打开合并图".into());
        }
    }
    seek(r,data)?;
    fs::create_dir(new_directory).map_err(|e|format!("请为拆分工程指定一个尚不存在的新目录：{e}"))?;
    let mut created = Vec::new();
    let mut extract = || -> Result<PathBuf,String> {
        let mut project = Project::new("base.png");
        project.working_px = ORIGINAL_SIZE;
        if let Some(icc) = doc.icc.as_deref() {
            let space=crate::working_rgb::standard(icc)?.unwrap_or(ColorSpace::Srgb);
            project.raw.working_space=space;
            project.export.color_space=space;
        }
        project.export.psd_16_bit=doc.depth==16;
        project.export.tiff_16_bit=doc.depth==16;
        for (i,layer) in layers.iter().enumerate() {
            // Never use file names or paths supplied by an external document.
            let name = if i==base { "base.png".to_string() } else {
                let text:String = layer.name.chars().take(36)
                    .map(|c| if c.is_alphanumeric() || c=='-' {c} else {'_'}).collect();
                format!("{i:04}-{text}.png")
            };
            let output = new_directory.join(&name);
            let file = File::create_new(&output).map_err(|e|e.to_string())?;
            created.push(output);
            layer.to_png(r,&file,doc.psb,doc.depth,i==base,doc.icc.as_deref())?;
            if i != base {
                let scale = 100. * (layer.w as f32 / w as f32).max(layer.h as f32 / h as f32);
                project.params.image_layers.push(ImageLayer {
                    original:i==0 && base==1,grade:Default::default(),
                    path:name.into(),enabled:layer.enabled,blend:layer.blend,
                    opacity:layer.opacity as f32 / 2.55,scale,
                    x:100.*(layer.x as f32+layer.w as f32*0.5)/w as f32,
                    y:100.*(layer.y as f32+layer.h as f32*0.5)/h as f32,
                });
            }
        }
        let output = new_directory.join("layers.lumaisle.json");
        let mut file = File::create_new(&output).map_err(|e|e.to_string())?;
        created.push(output.clone());
        file.write_all(project.to_json()?.as_bytes()).map_err(|e|e.to_string())?;
        file.flush().map_err(|e|e.to_string())?;
        Ok(output)
    };
    let result = extract();
    if result.is_err() {
        for file in created { let _=fs::remove_file(file); }
        let _=fs::remove_dir(new_directory);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(psb: bool, w: u32, h: u32, mode: u16, depth: u16, method: u16, data: &[u8]) -> Vec<u8> {
        let mut out = b"8BPS".to_vec();
        out.extend([0, if psb { 2 } else { 1 }]);
        out.extend([0;6]);
        out.extend(mode.to_be_bytes());
        out.extend(h.to_be_bytes());
        out.extend(w.to_be_bytes());
        out.extend(depth.to_be_bytes());
        out.extend(mode.to_be_bytes());
        out.extend([0;12]);
        if psb { out.extend([0;4]); }
        out.extend(method.to_be_bytes());
        if method == 2 || method == 3 {
            let mut z = flate2::write::ZlibEncoder::new(&mut out, flate2::Compression::fast());
            z.write_all(data).unwrap();
            z.finish().unwrap();
        } else {
            out.extend(data);
        }
        out
    }

    #[test]
    fn psb_uses_wide_row_counts_and_rejects_overflow_or_oversize() {
        let mut data = Vec::new();
        let mut encoded = Vec::new();
        for _ in 0..300 { encoded.extend([129,70]); }
        data.extend((encoded.len() as u32).to_be_bytes());
        data.extend(encoded);
        let mut psb = preview(true,38_400,1,1,8,1,&data);
        let image = decode(&psb).unwrap().img;
        assert_eq!(image.w,38_400);
        assert!(image.to_u8().iter().all(|&v| v == 70));
        psb[34..42].copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(decode(&psb).is_err());
        for (psb,w,h) in [(false,30_001,1),(true,300_001,1),(true,30_000,2_001)] {
            assert!(decode(&preview(psb,w,h,1,8,0,&[])).is_err());
        }
    }

    #[test]
    fn zip_prediction_restores_words_row_by_row_and_rejects_bad_streams() {
        let words = [0x12ffu16, 3, 0xfffd, 4, 0xfffc, 11];
        let data: Vec<_> = words.into_iter().flat_map(u16::to_be_bytes).collect();
        let bytes = preview(true,3,2,1,16,3,&data);
        let image = decode(&bytes).unwrap().img;
        let expected:Vec<u16> = [0x12ff,0x1302,0x12ff,4,0,11].into_iter().flat_map(|v| [v;3]).collect();
        assert_eq!(image.to_u16(),expected);
        for n in 0..bytes.len() { assert!(decode(&bytes[..n]).is_err(),"accepted prefix {n}"); }
        let mut bad = bytes.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(decode(&bad).is_err());
        assert!(decode(&preview(false,1,1,1,8,2,&[1,2])).is_err());
        assert!(decode(&preview(false,2,1,1,8,2,&[1])).is_err());
        let rgb = preview(false,2,1,3,8,3,&[220,46,255,1,70,50]);
        assert_eq!(decode(&rgb).unwrap().img.to_u8(),vec![220,255,70,10,0,120]);
    }

    #[test]
    fn inverted_cmyk_and_predicted_float_gray_use_the_correct_planes() {
        let bytes = preview(false,2,1,4,8,2,&[255,255,255,0,255,0,128,255]);
        assert_eq!(decode(&bytes).unwrap().img.to_u8(),vec![128,128,128,255,0,0]);
        let raw = [0x3e_u8,0x3f,0x80,0x80,0,0,0,0]; // linear 0.25 and 1.0
        let mut deltas = raw;
        for i in 1..raw.len() { deltas[i] = raw[i].wrapping_sub(raw[i-1]); }
        let bytes = preview(true,2,1,1,32,3,&deltas);
        assert_eq!(decode(&bytes).unwrap().img.to_u8(),vec![137,137,137,255,255,255]);
        assert!(decode(&preview(false,1,1,1,32,2,&f32::NAN.to_be_bytes())).is_err());
    }

    #[test]
    fn merged_raw_roundtrip_rejects_every_truncated_prefix() {
        let image = ImageF::from_u8(2,1,&[12,44,71,75,88,192]);
        let encoded = crate::psd::encode(&image,Some(vec![0;6]),None,&[],false).unwrap();
        assert_eq!(decode(&encoded).unwrap().img.to_u8(), image.to_u8());
        for n in 0..encoded.len() {
            assert!(decode(&encoded[..n]).is_err(), "accepted {n} of {} bytes",encoded.len());
        }
        let mut bad = encoded.clone();
        bad[14..18].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode(&bad).is_err());
        bad = encoded;
        bad[34..38].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode(&bad).is_err());
    }

    #[test]
    fn merged_packbits_counts_include_all_channels_and_are_per_row() {
        let mut bytes = b"8BPS".to_vec();
        bytes.extend([0,1,0,0,0,0,0,0,0,4]);
        bytes.extend([0,0,0,1,0,0,0,3,0,8,0,3]);
        bytes.extend([0;12]);
        bytes.extend([0,1,0,2,0,4,0,3,0,2]);
        bytes.extend([254,20,2,11,12,13,128,254,99,254,255]);
        assert_eq!(decode(&bytes).unwrap().img.to_u8(),vec![20,11,99,20,12,99,20,13,99]);
        bytes[48] = 253;
        assert!(decode(&bytes).is_err());
        assert!(unpack(&[255],&mut [0;2]).is_err());
        assert!(unpack(&[1,9],&mut [0;2]).is_err());
        assert!(unpack(&[128],&mut [0;2]).is_err());
    }

    #[test]
    fn explicit_recovery_regenerates_png_assets_and_rejects_existing_directory() {
        let dir = std::env::temp_dir().join(format!("luma-psd-import-{}",std::process::id()));
        fs::create_dir(&dir).unwrap();
        let overlay = dir.join("alpha.png");
        image::RgbaImage::from_raw(2,1,vec![2,34,56,200,99,44,22,0]).unwrap().save(&overlay).unwrap();
        let image = ImageF::from_u8(4,2,&[11;24]);
        let layer = ImageLayer{ path:overlay.clone(),scale:50.,blend:Blend::Screen,opacity:60.,..Default::default() };
        let bytes=crate::psd::encode(&image,Some(vec![21;24]),Some(vec![31;24]),&[layer],false).unwrap();
        let source=dir.join("composite.psd");
        fs::write(&source,&bytes).unwrap();
        let assets=dir.join("assets");
        let project_path=extract_project(&source,&assets).unwrap();
        let (project,_)=Project::load_for_render(&project_path).unwrap();
        assert_eq!(crate::io::load(&project.source).unwrap().img.to_u8(),vec![31;24]);
        assert_eq!(project.params.image_layers.len(),2);
        assert!(!project.params.image_layers[0].enabled);
        assert!(project.params.image_layers[0].original);
        let opts=crate::batch::BatchOptions {
            params:project.params.clone(),
            export:crate::io::ExportSettings{format:crate::io::Format::Psd,..Default::default()},
            ..Default::default()
        };
        let again=crate::batch::render_owned(crate::io::load(&project.source).unwrap(),&opts).unwrap();
        assert_eq!(&again.bytes[42..44],&[0,3],"re-export must not add another hidden layer");
        let overlay_layer=&project.params.image_layers[1];
        assert_eq!(overlay_layer.blend, Blend::Screen);
        assert!((overlay_layer.opacity-60.).abs()<0.01);
        assert_eq!(overlay_layer.scale,50.);
        let png=image::open(&overlay_layer.path).unwrap().into_rgba8();
        assert_eq!(png.dimensions(),(2,1));
        assert_eq!(png.get_pixel(0,0).0,[2,34,56,200]);
        assert!(extract_project(&source,&assets).is_err());
        assert_eq!(fs::read(&source).unwrap(),bytes);
        for layer in &project.params.image_layers {fs::remove_file(&layer.path).unwrap();}
        for file in [source,overlay,project.source,project_path] {fs::remove_file(file).unwrap();}
        fs::remove_dir(assets).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn wide_psd_uses_an_icc_and_a_16_bit_layer_info_record() {
        use crate::{io::{ExportSettings,Format},psd::{Pixels,encode_layers}};
        let codes=vec![11,222,65530,60003,238,9011];
        let img=ImageF::from_u16(2,1,&codes);
        for space in ColorSpace::ALL {
            let options=ExportSettings{format:Format::Psd,psd_16_bit:true,color_space:space,..Default::default()};
            let doc=encode_layers(&img,Some(Pixels::Sixteen(codes.clone())),None,&[],false,&options).unwrap();
            let mut parsed=Document::new(Cursor::new(doc.as_slice())).unwrap();
            assert_eq!(parsed.depth,16);
            assert_eq!(crate::working_rgb::standard(parsed.icc.as_ref().unwrap()).unwrap(),Some(space));
            let offset=parsed.layer_start as usize;
            assert_eq!(&doc[offset+8..offset+16],b"8BIMLr16");
            let end=layer_body(&mut parsed).unwrap();
            assert!(end<=parsed.composite);
            assert_eq!(short(&mut parsed.input).unwrap(),2);
            assert_eq!(decode_in(&doc,space).unwrap().img.to_u16(),codes);
            let mut invalid=doc.clone();
            invalid[42..46].copy_from_slice(&u32::MAX.to_be_bytes());
            assert!(decode(&invalid).is_err());
            let mut invalid=doc.clone();
            invalid[46+16..46+20].copy_from_slice(b"CMYK");
            assert!(decode(&invalid).is_err());
            assert!(decode(&doc[..doc.len()-1]).is_err());
        }
    }

    #[test]
    fn image_resources_honor_pascal_name_padding_and_bounded_payloads(){
        let mut res=b"8BIM\x01\x00\x02ab\x00\x00\x00\x00\x03abc\0".to_vec();
        let mut cursor=Cursor::new(res.as_slice());
        assert_eq!(resources(&mut cursor,res.len() as u64,true).unwrap(),None);
        res.pop();
        assert!(resources(&mut Cursor::new(res.as_slice()),res.len() as u64,true).is_err());
    }

}

//! Image files: decoding, EXIF handling and encoding.
//!
//! Reads JPEG, PNG, TIFF, WebP and BMP. Writes JPEG with the defaults of the original (quality
//! 95, EXIF carried over), PNG and TIFF in 8 or 16 bits.

use std::{fs, io::Cursor, path::Path};

use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, Limits};
use serde::{Deserialize, Serialize};

use crate::image::ImageF;

#[path = "enhance.rs"]
pub mod enhance;
#[path = "denoise.rs"]
pub mod denoise;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all="snake_case")]
pub enum OutputSharpen { #[default] Off, Screen, Matte, Glossy }
impl OutputSharpen{
    fn disabled(&self)->bool{*self==Self::Off}
    pub fn label(self)->&'static str {match self{
        Self::Off=>"关闭",Self::Screen=>"屏幕",Self::Matte=>"哑光纸",Self::Glossy=>"光面纸",
    }}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Jpg,
    Png,
    Tiff,
    Psd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ColorSpace { #[default] Srgb, DisplayP3, AdobeRgb, #[serde(alias="prophoto-rgb")] ProPhotoRgb }

impl ColorSpace {
    pub fn label(self)->&'static str { match self { Self::Srgb=>"sRGB",Self::DisplayP3=>"Display P3",Self::AdobeRgb=>"Adobe RGB",Self::ProPhotoRgb=>"ProPhoto RGB" } }
    pub fn icc(self)->Result<Vec<u8>,String>{
        let p=self.profile();
        p.encode().map_err(|e|format!("ICC 配置文件生成失败：{e}"))
    }
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Jpg => "JPG",
            Format::Png => "PNG",
            Format::Tiff => "TIFF",
            Format::Psd => "PSD",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Jpg => "jpg",
            Format::Png => "png",
            Format::Tiff => "tiff",
            Format::Psd => "psd",
        }
    }

    pub fn from_name(name: &str) -> Option<Format> {
        match name.trim().to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "jfif" => Some(Format::Jpg),
            "png" => Some(Format::Png),
            "tif" | "tiff" => Some(Format::Tiff),
            "psd" => Some(Format::Psd),
            _ => None,
        }
    }

    pub fn from_path(path: &Path) -> Option<Format> {
        path.extension().and_then(|e| e.to_str()).and_then(Format::from_name)
    }
}

/// The original always exports JPEG at quality 0.95 with the EXIF of the photo; these defaults
/// match it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportSettings {
    pub format: Format,
    /// JPEG quality, 1..=100
    pub quality: u8,
    /// 16-bit TIFF instead of 8-bit
    pub tiff_16_bit: bool,
    /// Longest edge of the exported image in pixels; None keeps the full size of the source
    pub long_edge: Option<u32>,
    #[serde(skip_serializing_if = "sr_disabled")]
    pub super_resolution: bool,
    #[serde(default,skip_serializing_if="sr_disabled")]
    pub realplksr: bool,
    #[serde(skip_serializing_if = "no_deblur")]
    pub deblur: u8,
    #[serde(skip_serializing_if = "denoise_off")]
    pub ai_denoise: u8,
    #[serde(default,skip_serializing_if="sr_disabled")]
    pub portrait_protect:bool,
    #[serde(default,skip_serializing_if="OutputSharpen::disabled")]
    pub output_sharpen: OutputSharpen,
    /// Carry the EXIF of the source over to the JPEG
    pub keep_exif: bool,
    pub color_space: ColorSpace,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watermark: Option<crate::watermark::Watermark>,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self { format: Format::Jpg, quality: 95, tiff_16_bit: false, long_edge: None, super_resolution: false,realplksr:false, deblur: 0, ai_denoise: 0, portrait_protect:false,output_sharpen:OutputSharpen::Off, keep_exif: true, color_space: ColorSpace::Srgb, watermark: None }
    }
}

/// A decoded photo, ready for the engine.
#[derive(Clone, Debug)]
pub struct Source {
    /// Full resolution, turned the right way up
    pub img: ImageF,
    /// The EXIF segment of a JPEG source: marker, length, "Exif" and the TIFF data
    pub exif_segment: Option<Vec<u8>>,
    /// The EXIF orientation tag of the source (1 when there is none)
    pub orientation: u16,
    pub format: Option<ImageFormat>,
}

impl Source {
    /// A copy with its longest edge reduced to at most `long_edge` pixels.
    pub fn working(&self, long_edge: usize) -> ImageF {
        self.img.fit_within(long_edge)
    }
}

/// Extensions that go through rawler instead of the image crate.
pub const RAW_EXTENSIONS: &[&str] = &[
    "rw2", "orf", "cr2", "cr3", "nef", "arw", "raf", "dng", "pef", "srw", "rwl", "3fr", "erf", "kdc", "mrw", "iiq",
];

pub fn is_raw_path(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => {
            let ext = ext.to_ascii_lowercase();
            RAW_EXTENSIONS.contains(&ext.as_str())
        }
        None => false,
    }
}

pub fn load(path: &Path) -> Result<Source, String> {
    load_edit(path,&Default::default())
}

/// Resolve settings before any render or thumbnail resampling.
pub fn load_edit(path:&Path, raw:&crate::raw::Settings)->Result<Source,String> {
    raw.validate_rgb()?;
    let mut source = if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("psd") || ext.eq_ignore_ascii_case("psb")) {
        let mut s = crate::psd_import::load(path)?;
        crate::working_rgb::convert(&mut s.img,ColorSpace::Srgb,raw.working_space)?;
        s
    } else if is_raw_path(path) {
        safe_raw(path,raw,raw.working_space)?
    } else {
        let bytes = fs::read(path).map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
        decode_in_space(&bytes,raw.working_space)?
    };
    crate::professional::develop(&mut source.img,raw,path)?;
    Ok(source)
}

fn safe_raw(path:&Path,raw:&crate::raw::Settings,space:ColorSpace)->Result<Source,String>{
    std::panic::catch_unwind(||load_raw(path,raw,space))
        .map_err(|_|"相机 RAW 无法解码，请检查原片及相机支持情况".to_string())?
}

/// Direct sensor → ProPhoto → chosen output, before clipping into sRGB.
/// This separate wide-gamut master deliberately skips retouch and overlays.
pub fn raw_master(path:&Path,raw:&crate::raw::Settings,space:ColorSpace)->Result<Vec<u8>,String>{
    if !is_raw_path(path) {return Err("原片母版需要 RAW 输入".into());}
    let frame=safe_raw(path,&raw.sensor_only(),space)?.img;
    encode_pixels(&frame,&ExportSettings{format:Format::Tiff,tiff_16_bit:true,color_space:space,..Default::default()},None)
}

/// Decodes a camera RAW. rawler develops it with the camera profile baked into the file:
/// white balance, colour matrix, sRGB transfer, and the crop to the active area.
#[cfg(feature = "raw")]
fn load_raw(path: &Path,settings:&crate::raw::Settings,space:ColorSpace) -> Result<Source, String> {
    use rawler::imgop::develop::Intermediate;
    let mut raw = rawler::decode_file(path).map_err(|e| format!("RAW 解码失败（{}）：{e}", path.display()))?;
    // RawDevelop crops and demosaics in sensor coordinates. The RW2 decoder
    // currently leaves RawImage.orientation at Normal even for portrait files.
    let orientation = match path.extension().and_then(|s| s.to_str()) {
        Some(s) if s.eq_ignore_ascii_case("rw2") || s.eq_ignore_ascii_case("rwl") => {
            let mut file = fs::File::open(path).map_err(|e| format!("无法读取 RAW 方向：{e}"))?;
            rw2_orientation(&mut file).unwrap_or(1)
        }
        _ => raw.orientation.to_u16().max(1),
    };
    let developed = crate::raw::develop(&mut raw,settings,space)?;
    drop(raw);
    let dim = developed.dim();
    let (w, h) = (dim.w as usize, dim.h as usize);
    let data: Vec<f32> = match developed {
        // Move rawler's RGB allocation into ImageF; no second 24 MP frame.
        Intermediate::ThreeColor(px) => px.into_inner().into_flattened(),
        Intermediate::FourColor(px) => px.pixels().iter().flat_map(|p| [p[0], p[1], p[2]]).collect(),
        Intermediate::Monochrome(_) => return Err("RAW 只有单通道数据，无法显示".to_string()),
    };
    if w == 0 || h == 0 || data.len() != w * h * 3 {
        return Err(format!("RAW 显影结果尺寸异常：{}×{}，{} 个分量", w, h, data.len()));
    }
    let img = orient_raw(ImageF::from_vec(w, h, data), orientation);
    Ok(Source { img, exif_segment: None, orientation, format: None })
}

// RW2 uses little-endian TIFF with magic 0x55 rather than 0x2a. Read only
// primary IFD records, never the embedded JPEG's separate orientation.
#[cfg(feature = "raw")]
fn rw2_orientation(input: &mut (impl std::io::Read + std::io::Seek)) -> Option<u16> {
    let mut header = [0; 8];
    input.read_exact(&mut header).ok()?;
    if &header[..4] != b"II\x55\0" { return None; }
    let offset = u32::from_le_bytes(header[4..].try_into().ok()?);
    input.seek(std::io::SeekFrom::Start(offset.into())).ok()?;
    let mut count = [0; 2];
    input.read_exact(&mut count).ok()?;
    for _ in 0..u16::from_le_bytes(count) {
        let mut entry = [0; 12];
        input.read_exact(&mut entry).ok()?;
        if entry[..8] == [0x12, 1, 3, 0, 1, 0, 0, 0] {
            let value = u16::from_le_bytes([entry[8], entry[9]]);
            return (1..=8).contains(&value).then_some(value);
        }
    }
    None
}

#[cfg(feature = "raw")]
fn orient_raw(img: ImageF, orientation: u16) -> ImageF {
    use crate::crop::{fliph, flipv, rotate90, rotate180, rotate270};
    match orientation {
        2 => fliph(&img),
        3 => rotate180(&img),
        4 => flipv(&img),
        5 => rotate270(&fliph(&img)),
        6 => rotate90(&img),
        7 => rotate90(&fliph(&img)),
        8 => rotate270(&img),
        _ => img,
    }
}

#[cfg(all(test, feature = "raw"))]
#[test]
fn rw2_primary_tag_and_float_orientation_follow_exif() {
    let mut header = b"II\x55\0\x18\0\0\0".to_vec();
    header.resize(24, 0);
    header.extend_from_slice(&[1,0, 0x12,1, 3,0, 1,0,0,0, 6,0,0,0]);
    for value in 1..=8 {
        header[34] = value;
        let tag = rw2_orientation(&mut Cursor::new(&header)).unwrap();
        assert_eq!(tag, value as u16);
        let data = (0..18u8).collect::<Vec<_>>();
        let source = DynamicImage::ImageRgb8(image::RgbImage::from_raw(3,2,data.clone()).unwrap());
        let expected = orient(source, tag).into_rgb8();
        let actual = orient_raw(ImageF::from_u8(3,2,&data), tag);
        assert_eq!((actual.w as u32, actual.h as u32), expected.dimensions());
        assert_eq!(actual.to_u8(), expected.into_raw());
    }
    header[34]=9;
    assert_eq!(rw2_orientation(&mut Cursor::new(&header)),None);
    assert_eq!(rw2_orientation(&mut Cursor::new(&header[..28])),None);
}

#[cfg(not(feature = "raw"))]
fn load_raw(path: &Path,_:&crate::raw::Settings,_:ColorSpace) -> Result<Source, String> {
    Err(format!("{} 是 RAW 文件；这个构建没有启用 raw 特性（构建时加 --features raw）", path.display()))
}

pub fn decode(bytes: &[u8]) -> Result<Source, String> {
    decode_in_space(bytes,ColorSpace::Srgb)
}

pub fn decode_in_space(bytes: &[u8], working: ColorSpace) -> Result<Source, String> {
    if bytes.starts_with(b"8BPS") {
        let mut s=crate::psd_import::decode(bytes)?;
        crate::working_rgb::convert(&mut s.img,ColorSpace::Srgb,working)?;
        return Ok(s);
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("无法识别图片格式：{e}"))?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    let format = reader.format();
    use image::ImageDecoder;
    let mut decoder=reader.into_decoder().map_err(|e| format!("无法解码图片：{e}"))?;
    let embedded=decoder.icc_profile().map_err(|e|format!("无法读取嵌入的 ICC，{e}"))?;
    let decoded=DynamicImage::from_decoder(decoder).map_err(|e|format!("无法解码图片：{e}"))?;
    let orientation = read_orientation(bytes).unwrap_or(1);
    let mut img = to_image_f(orient(decoded, orientation));
    let profile=embedded.as_deref().filter(|v|!v.is_empty())
        .or_else(||if format==Some(ImageFormat::Tiff){tiff_profile(bytes)}else{None});
    crate::working_rgb::input(&mut img,profile,working)?;
    let exif_segment = if format == Some(ImageFormat::Jpeg) { jpeg_exif_segment(bytes).map(<[u8]>::to_vec) } else { None };
    Ok(Source { img, exif_segment, orientation, format })
}

pub(crate) fn read_orientation(bytes: &[u8]) -> Option<u16> {
    let exif = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)).ok()?;
    let value = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?.value.get_uint(0)?;
    Some(value as u16)
}

fn to_image_f(d: DynamicImage) -> ImageF {
    use image::DynamicImage as D;
    let (w, h) = (d.width() as usize, d.height() as usize);
    match d {
        D::ImageRgb32F(buf)=>{
            // A Radiance file preserves values above reference white. Use a
            // display shoulder on load without altering the HDR master.
            let mut data=buf.into_raw();
            for rgb in data.chunks_exact_mut(3){
                let peak=rgb.iter().copied().fold(0.,f32::max);
                let scale=if peak>0.65{(0.65+(peak-0.65)/(1.+(peak-0.65)/0.35))/peak}else{1.};
                for x in rgb{*x=crate::color::linear_to_srgb((*x*scale).max(0.));}
            }
            ImageF::from_vec(w,h,data)
        }
        D::ImageRgb8(buf) => ImageF::from_u8(w, h, buf.as_raw()),
        D::ImageRgba8(buf) => {
            let rgb: Vec<u8> = buf.pixels().flat_map(|p| over_white_u8([p[0], p[1], p[2]], p[3])).collect();
            ImageF::from_u8(w, h, &rgb)
        }
        D::ImageRgb16(buf) => ImageF::from_u16(w, h, buf.as_raw()),
        D::ImageRgba16(buf) => {
            let rgb: Vec<u16> = buf.pixels().flat_map(|p| over_white_u16([p[0], p[1], p[2]], p[3])).collect();
            ImageF::from_u16(w, h, &rgb)
        }
        other => {
            let values: Vec<f32> = other.to_rgb32f().into_raw().iter().map(|&v| crate::image::clamp01(v)).collect();
            ImageF::from_vec(w, h, values)
        }
    }
}

fn over_white_u8(c: [u8; 3], alpha: u8) -> [u8; 3] {
    let a = alpha as f32 / 255.0;
    let mut out = [0u8; 3];
    for k in 0..3 {
        out[k] = (c[k] as f32 * a + 255.0 * (1.0 - a) + 0.5) as u8;
    }
    out
}

fn over_white_u16(c: [u16; 3], alpha: u16) -> [u16; 3] {
    let a = alpha as f32 / 65535.0;
    let mut out = [0u16; 3];
    for k in 0..3 {
        out[k] = (c[k] as f32 * a + 65535.0 * (1.0 - a) + 0.5) as u16;
    }
    out
}

/// Turns the pixels the way the EXIF orientation tag asks, so the image is upright. The tag
/// numbers are the EXIF standard ones: 2 mirror, 3 half turn, 4 mirror upright, 5 transpose,
/// 6 quarter turn to the right, 7 transverse, 8 quarter turn to the left.
pub(crate) fn orient(d: DynamicImage, orientation: u16) -> DynamicImage {
    match orientation {
        2 => d.fliph(),
        3 => d.rotate180(),
        4 => d.flipv(),
        5 => d.fliph().rotate270(),
        6 => d.rotate90(),
        7 => d.fliph().rotate90(),
        8 => d.rotate270(),
        _ => d,
    }
}

struct JpegRows<'a>(&'a ImageF);

impl jpeg_encoder::ImageBuffer for JpegRows<'_> {
    fn get_jpeg_color_type(&self) -> jpeg_encoder::JpegColorType {
        jpeg_encoder::JpegColorType::Ycbcr
    }

    fn width(&self) -> u16 { self.0.w as u16 }
    fn height(&self) -> u16 { self.0.h as u16 }

    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        use crate::image::clamp255;
        use jpeg_encoder::rgb_to_ycbcr;

        // The same quantizer and codec conversion as the full RGB buffer,
        // in bounded chunks. Avoid a 3 * width * height byte allocation.
        let mut rows = [[0_u8; 16]; 3];
        for chunk in self.0.row(usize::from(y)).chunks(3 * 16) {
            let len = chunk.len() / 3;
            for (ix, px) in chunk.chunks_exact(3).enumerate() {
                let (y, cb, cr) = rgb_to_ycbcr(clamp255(px[0]) as u8, clamp255(px[1]) as u8, clamp255(px[2]) as u8);
                rows[0][ix] = y;
                rows[1][ix] = cb;
                rows[2][ix] = cr;
            }
            for (dst, values) in buffers.iter_mut().zip(rows.iter()) {
                dst.extend_from_slice(&values[..len]);
            }
        }
    }
}

pub fn encode(img: &ImageF, settings: &ExportSettings, exif_segment: Option<&[u8]>) -> Result<Vec<u8>, String> {
    encode_cow(std::borrow::Cow::Borrowed(img), settings, exif_segment)
}

/// Some TIFF readers only expose 34675 as a byte list, although ICC
/// profiles may be stored as BYTE or UNDEFINED. Borrow the first IFD value
/// directly if the codec did not return it, without decoding any pixel strips.
fn tiff_profile(bytes:&[u8])->Option<&[u8]>{
    let le=match bytes.get(..4)?{b"II*\x00"=>true,b"MM\x00*"=>false,_=>return None};
    let u16_at=|at:usize|->Option<u16>{
        let value=bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if le{u16::from_le_bytes(value)}else{u16::from_be_bytes(value)})
    };
    let u32_at=|at:usize|->Option<usize>{
        let value=bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if le{u32::from_le_bytes(value)}else{u32::from_be_bytes(value)}as usize)
    };
    let start=u32_at(4)?;
    let n=u16_at(start)? as usize;
    let entries=start.checked_add(2)?;
    let ifd=bytes.get(entries..entries.checked_add(n*12)?)?;
    for (i,_) in ifd.chunks_exact(12).enumerate(){
        let at=entries+i*12;
        if u16_at(at)?==34675 && matches!(u16_at(at+2)?,1|7){
            let size=u32_at(at+4)?;
            if !(128..=16*1024*1024).contains(&size){return None;}
            let offset=u32_at(at+8)?;
            return bytes.get(offset..offset.checked_add(size)?);
        }
    }
    None
}

fn sr_disabled(x: &bool) -> bool { !*x }
fn no_deblur(x: &u8) -> bool { *x == 0 }
fn denoise_off(x: &u8) -> bool { *x == 0 }

pub(crate) fn finish_frame<'a>(frame: std::borrow::Cow<'a, ImageF>, settings: &ExportSettings) -> Result<std::borrow::Cow<'a,ImageF>,String> {
    finish_frame_in(frame,settings,ColorSpace::Srgb)
}

fn finish_frame_in<'a>(mut frame: std::borrow::Cow<'a,ImageF>,settings:&ExportSettings,working:ColorSpace)->Result<std::borrow::Cow<'a,ImageF>,String>{
    if settings.ai_denoise>0 {
        let region=[0,0,frame.w,frame.h];
        frame=std::borrow::Cow::Owned(denoise::apply_region(frame.as_ref(),settings.ai_denoise,settings.portrait_protect,region)?);
    }
    if settings.super_resolution || settings.deblur > 0 {
        frame = std::borrow::Cow::Owned(enhance::apply(frame, settings)?);
    }
    if !settings.output_sharpen.disabled(){
        enhance::output_sharpen(frame.to_mut(),settings.output_sharpen);
    }
    if let Some(mark) = &settings.watermark {
        mark.apply_in(frame.to_mut(),working)?;
    }
    Ok(frame)
}

pub(crate) fn encode_cow(frame: std::borrow::Cow<'_, ImageF>, settings: &ExportSettings, exif_segment: Option<&[u8]>) -> Result<Vec<u8>, String> {
    encode_working(frame,ColorSpace::Srgb,settings,exif_segment)
}

/// 'frame' carries native working RGB until this final output boundary.
pub(crate) fn encode_working(mut frame: std::borrow::Cow<'_,ImageF>, working:ColorSpace, settings:&ExportSettings, exif_segment:Option<&[u8]>) -> Result<Vec<u8>,String>{
    if settings.format==Format::Psd && settings.color_space!=ColorSpace::Srgb {
        return Err("分层 PSD 支持 sRGB，广色域请使用 TIFF、JPEG 或 PNG".into());
    }
    frame=finish_frame_in(frame,settings,working)?;
    if working!=settings.color_space {
        crate::working_rgb::convert(frame.to_mut(),working,settings.color_space)?;
    }
    encode_pixels(frame.as_ref(),settings,exif_segment)
}
fn encode_pixels(img:&ImageF,settings:&ExportSettings,exif_segment:Option<&[u8]>)->Result<Vec<u8>,String>{
    if img.w == 0 || img.h == 0 {
        return Err("图片尺寸为 0，无法编码".into());
    }
    let icc=(settings.color_space != ColorSpace::Srgb).then(||settings.color_space.icc()).transpose()?;
    match settings.format {
        Format::Psd => crate::psd::encode(img,None,None,&[],false),
        Format::Jpg => {
            if img.w > u16::MAX as usize || img.h > u16::MAX as usize {
                return Err(format!("JPEG 的边长最多 65535 像素，当前 {}×{}", img.w, img.h));
            }
            let mut out = Vec::new();
            let mut encoder=jpeg_encoder::Encoder::new(&mut out, settings.quality.clamp(1, 100));
            if let Some(profile)=icc.as_deref(){encoder.add_icc_profile(profile).map_err(|e|format!("JPEG ICC 写入失败：{e:?}"))?;}
            encoder.encode_image(JpegRows(img)).map_err(|e| format!("JPEG 编码失败：{e:?}"))?;
            match exif_segment.filter(|_| settings.keep_exif) {
                Some(segment) => Ok(with_exif(&out, segment)),
                None => Ok(out),
            }
        }
        Format::Png => {
            use image::codecs::png::{CompressionType, FilterType, PngEncoder};
            let mut out = Vec::with_capacity(img.n());
            let mut encoder=PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Sub);
            if let Some(profile)=icc {encoder.set_icc_profile(profile).map_err(|e|format!("PNG ICC 写入失败，{e}"))?;}
            encoder.write_image(&img.to_u8(), img.w as u32, img.h as u32, ExtendedColorType::Rgb8)
                .map_err(|e| format!("PNG 编码失败：{e}"))?;
            Ok(out)
        }
        Format::Tiff => {
            let mut out = Vec::new();
            let mut encoder = image::codecs::tiff::TiffEncoder::new(Cursor::new(&mut out));
            if let Some(profile)=icc { encoder.set_icc_profile(profile).map_err(|e|format!("TIFF ICC 写入失败，{e}"))?; }
            if settings.tiff_16_bit {
                let u16s = img.to_u16();
                // Borrow the native-endian buffer, avoiding a second 6 bytes / pixel.
                use image::EncodableLayout;
                encoder.write_image(u16s.as_slice().as_bytes(), img.w as u32, img.h as u32, ExtendedColorType::Rgb16).map_err(|e| format!("TIFF 编码失败：{e}"))?;
            } else {
                encoder.write_image(&img.to_u8(), img.w as u32, img.h as u32, ExtendedColorType::Rgb8).map_err(|e| format!("TIFF 编码失败：{e}"))?;
            }
            Ok(out)
        }
    }
}

/// Puts an EXIF segment right behind the image header of an encoded JPEG.
fn with_exif(jpeg: &[u8], segment: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(jpeg.len() + segment.len());
    out.extend_from_slice(&jpeg[..2]);
    out.extend_from_slice(segment);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// The EXIF segment (marker and length included) of a JPEG file, if it has one.
pub fn jpeg_exif_segment(jpeg: &[u8]) -> Option<&[u8]> {
    if !jpeg.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    while i + 4 <= jpeg.len() {
        if jpeg[i] != 0xFF {
            return None;
        }
        let marker = jpeg[i + 1];
        if marker == 0xFF || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        if marker == 0xD8 || marker == 0xD9 || marker == 0xDA {
            return None;
        }
        let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
        if len < 2 || i + 2 + len > jpeg.len() {
            return None;
        }
        let segment = &jpeg[i..i + 2 + len];
        if marker == 0xE1 && segment[4..].starts_with(b"Exif\0\0") {
            return Some(segment);
        }
        i += 2 + len;
    }
    None
}

/// The same segment with its orientation tag set to 1: the pixels that leave this engine are
/// already upright, so a reader must not turn them a second time.
pub fn upright_exif_segment(segment: &[u8]) -> Vec<u8> {
    // marker (2) + length (2) + "Exif" (6), then the TIFF data
    let mut out = segment.to_vec();
    if out.len() < 18 || !out[4..].starts_with(b"Exif\0\0") {
        return out;
    }
    let tiff = &mut out[10..];
    let little = match tiff[..2] {
        [0x49, 0x49] => true,
        [0x4D, 0x4D] => false,
        _ => return out,
    };
    let read16 = |b: &[u8]| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) };
    let read32 = |b: &[u8]| {
        if little {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        }
    };
    let ifd = read32(&tiff[4..8]) as usize;
    if ifd + 2 > tiff.len() {
        return out;
    }
    let entries = read16(&tiff[ifd..ifd + 2]) as usize;
    for k in 0..entries {
        let entry = ifd + 2 + k * 12;
        if entry + 12 > tiff.len() {
            break;
        }
        if read16(&tiff[entry..entry + 2]) == 0x0112 {
            let upright = if little { [1u8, 0] } else { [0, 1] };
            tiff[entry + 8..entry + 10].copy_from_slice(&upright);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(w: usize, h: usize) -> ImageF {
        ImageF::from_vec(w, h, (0..w * h).flat_map(|i| [(i % w) as f32 / w as f32, (i / w) as f32 / h as f32, 0.25]).collect())
    }

    fn exif_segment(orientation: u16) -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let len = (2 + 6 + tiff.len()) as u16;
        let mut segment = vec![0xFF, 0xE1];
        segment.extend_from_slice(&len.to_be_bytes());
        segment.extend_from_slice(b"Exif\0\0");
        segment.extend_from_slice(&tiff);
        segment
    }

    #[test]
    fn every_format_round_trips() {
        let img = ramp(40, 30);
        let cases = [
            (ExportSettings::default(), 0.06),
            (ExportSettings { format: Format::Png, ..Default::default() }, 0.0),
            (ExportSettings { format: Format::Tiff, ..Default::default() }, 0.0),
            (ExportSettings { format: Format::Tiff, tiff_16_bit: true, ..Default::default() }, 0.0),
        ];
        for (settings, tolerance) in cases {
            let bytes = encode(&img, &settings, None).unwrap();
            let back = decode(&bytes).unwrap();
            assert_eq!((back.img.w, back.img.h), (40, 30));
            let worst = back.img.data.iter().zip(&img.data).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(worst <= tolerance + 1.5 / 255.0, "{:?}: worst difference {worst}", settings.format);
        }
    }

    #[test]
    fn exif_orientation_turns_the_pixels_and_is_reset_on_export() {
        let plain = encode(&ramp(3, 2), &ExportSettings::default(), None).unwrap();
        let segment = exif_segment(6);
        let mut file = Vec::new();
        file.extend_from_slice(&plain[..2]);
        file.extend_from_slice(&segment);
        file.extend_from_slice(&plain[2..]);
        assert_eq!(jpeg_exif_segment(&file), Some(&segment[..]));

        let source = decode(&file).unwrap();
        assert_eq!((source.img.w, source.img.h), (2, 3), "orientation 6 turns the image a quarter to the right");
        assert_eq!(source.orientation, 6);

        let upright = upright_exif_segment(&segment);
        let out = encode(&source.img, &ExportSettings::default(), Some(&upright)).unwrap();
        assert_eq!(jpeg_exif_segment(&out), Some(&upright[..]), "the EXIF sits right behind the image header");
        let again = decode(&out).unwrap();
        assert_eq!((again.img.w, again.img.h), (2, 3), "the exported file must not be turned a second time");
        assert_eq!(again.orientation, 1);
        assert!(encode(&source.img, &ExportSettings { keep_exif: false, ..Default::default() }, Some(&upright)).unwrap().len() < out.len());
    }

    #[test]
    fn every_exif_orientation_matches_its_definition() {
        use image::{GenericImageView, Rgb};
        let at = |img: &DynamicImage, x: u32, y: u32| -> [u8; 3] {
            let p = img.get_pixel(x, y);
            [p[0], p[1], p[2]]
        };
        // A pixel stored at (sx, sy) shows up at (dx, dy). The stored image is 2 wide, 3 high.
        let cases: [(u16, (u32, u32), (u32, u32), [u8; 3]); 8] = [
            (1, (1, 2), (1, 2), [1, 2, 0]),
            (2, (0, 1), (1, 1), [0, 1, 0]),
            (3, (0, 0), (1, 2), [0, 0, 0]),
            (4, (0, 0), (0, 2), [0, 0, 0]),
            (5, (0, 1), (1, 0), [0, 1, 0]),
            (6, (0, 0), (2, 0), [0, 0, 0]),
            (7, (1, 1), (1, 0), [1, 1, 0]),
            (8, (1, 0), (0, 0), [1, 0, 0]),
        ];
        for (orientation, stored, shown, rgb) in cases {
            let source = image::RgbImage::from_fn(2, 3, |x, y| Rgb([x as u8, y as u8, 0]));
            let img = orient(DynamicImage::ImageRgb8(source), orientation);
            assert_eq!(at(&img, shown.0, shown.1), rgb, "orientation {orientation}: stored {stored:?} should appear at {shown:?}");
        }
    }

    #[test]
    fn transparent_pixels_are_laid_over_white() {
        let rgba = image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 0, 0, 128]));
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png).write_image(rgba.as_raw(), 2, 1, ExtendedColorType::Rgba8).unwrap();
        let source = decode(&png).unwrap();
        for i in 0..2 {
            let c = source.img.get(i);
            assert!((c[0] - 1.0).abs() < 1.0 / 255.0 && (c[1] - 0.5).abs() < 1.0 / 255.0 && (c[2] - c[1]).abs() < 1e-6, "{c:?}");
        }
        assert!(source.exif_segment.is_none());
    }

    #[test]
    fn formats_are_named_by_their_extension() {
        use std::path::Path;
        assert_eq!(Format::from_path(Path::new("A.JPEG")), Some(Format::Jpg));
        assert_eq!(Format::from_path(Path::new("a.tiff")), Some(Format::Tiff));
        assert_eq!(Format::from_path(Path::new("a.webp")), None);
        assert_eq!(Format::from_name("png"), Some(Format::Png));
        assert!(decode(&[1, 2, 3]).is_err());
    }
}

#[cfg(test)]
#[test]
fn jpeg_rows_match_quantized_rgb_stream() {
    for width in [1, 7, 15, 16, 17, 19, 32, 33, 257] {
        for height in [1, 2, 7, 8, 17] {
            let data = (0..width*height*3).map(|i| {
                match i % 101 {
                    0 => f32::NAN,
                    1 => f32::INFINITY,
                    2 => f32::NEG_INFINITY,
                    3 => -0.0,
                    _ => ((i * 421) % 1891) as f32 / 1024.0 - 0.22,
                }
            }).collect();
            let img = ImageF::from_vec(width,height,data);
            for quality in [1, 40, 90, 95, 100] {
                let mut expected = Vec::new();
                jpeg_encoder::Encoder::new(&mut expected, quality)
                    .encode(&img.to_u8(),width as u16,height as u16,jpeg_encoder::ColorType::Rgb).unwrap();
                let settings = ExportSettings { quality, format: Format::Jpg, ..Default::default() };
                let actual = encode(&img,&settings,None).unwrap();
                assert_eq!(actual,expected,"{width}x{height}, q{quality}");
            }
        }
    }
}

#[cfg(test)]
mod color_space_tests {
    use super::*;
    #[test]
    fn tagged_png_and_tiff_reopen_in_working_space(){
        let input=ImageF::from_vec(2,2,[0.27,0.62,0.74,0.66,0.44,0.32].repeat(2));
        for format in [Format::Tiff,Format::Png]{
            for space in [ColorSpace::DisplayP3,ColorSpace::AdobeRgb,ColorSpace::ProPhotoRgb]{
                let bytes=encode(&input,&ExportSettings{format,color_space:space,tiff_16_bit:true,..Default::default()},None).unwrap();
                let next=decode(&bytes).unwrap().img;
                let error=input.data.iter().zip(next.data).map(|(a,b)|(a-b).abs()).fold(0.,f32::max);
                assert!(error<0.012,"{format:?} {space:?} {error}");
            }
        }
    }

    #[test]
    fn output_color_spaces_convert_and_tiff_embeds_profile() {
        let img=ImageF::from_vec(3,2,[0.2,0.4,0.8,0.8,0.3,0.1].repeat(3));
        let mut rgb=img.clone();
        crate::working_rgb::convert(&mut rgb,ColorSpace::Srgb,ColorSpace::DisplayP3).unwrap();
        assert_eq!(rgb.w,img.w); assert_eq!(rgb.h,img.h);
        assert_ne!(rgb.data,img.data);
        assert!(rgb.data.iter().all(|v| (0.0..=1.0).contains(v)));
        let bytes=encode(&img,&ExportSettings{format:Format::Tiff,color_space:ColorSpace::DisplayP3,..Default::default()},None).unwrap();
        assert!(bytes.len()>100);
    }
}

#[cfg(test)]
mod native_working_tests {
    use super::*;
    use std::borrow::Cow;

    #[test]
    fn native_wide_tiff_has_a_lossless_sixteen_bit_reopen(){
        let colours=[65535u16,0,1, 0,65535,7, 0,17,65535, 8000,8001,8002, 62005,120,57221];
        let input=ImageF::from_u16(5,1,&colours);
        for space in [ColorSpace::DisplayP3,ColorSpace::AdobeRgb,ColorSpace::ProPhotoRgb]{
            let output=ExportSettings{format:Format::Tiff,color_space:space,tiff_16_bit:true,..Default::default()};
            let bytes=encode_working(Cow::Borrowed(&input),space,&output,None).unwrap();
            let native=decode_in_space(&bytes,space).unwrap().img;
            assert_eq!(native.to_u16(),colours,"{space:?}");
            let mut via_display=decode(&bytes).unwrap().img;
            crate::working_rgb::convert(&mut via_display,ColorSpace::Srgb,space).unwrap();
            assert!(via_display.data.iter().zip(&native.data).any(|(x,y)|(x-y).abs()>0.03));
        }
    }

    #[test]
    fn untagged_input_is_converted_before_editing_and_default_stays_unchanged(){
        let input=ImageF::from_u8(4,1,&[211,77,35,11,239,72,80,77,218,44,55,66]);
        let png=ExportSettings{format:Format::Png,..Default::default()};
        let bytes=encode(&input,&png,None).unwrap();
        assert_eq!(decode(&bytes).unwrap().img.to_u8(),input.to_u8());
        for space in ColorSpace::ALL{
            let native=decode_in_space(&bytes,space).unwrap().img;
            if space!=ColorSpace::Srgb {assert_ne!(native.to_u8(),input.to_u8());}
            let re=encode_working(Cow::Owned(native),space,&png,None).unwrap();
            let screen=decode(&re).unwrap().img;
            assert!(screen.to_u8().into_iter().zip(input.to_u8()).all(|(x,y)|x.abs_diff(y)<=1));
        }
    }
}

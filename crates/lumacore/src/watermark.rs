//! Watermarks are composited once, after crop, edits and output sizing.
//! The render queue shares the same prepared stamp as the settings preview.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use ab_glyph::{point, Font, FontArc, ScaleFont};
use image::{imageops, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::image::ImageF;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatermarkConfig {
    pub text: String,
    pub color: [u8; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logo: Option<PathBuf>,
    /// Row-major, from top-left (0) to bottom-right (8).
    pub landscape: u8,
    pub portrait: u8,
    /// Width relative to the output width; margin relative to the shorter edge.
    pub width: u8,
    pub margin: u8,
    pub opacity: u8,
}

impl Default for WatermarkConfig {
    fn default() -> Self {
        Self {
            text: "© LumaIsle".into(),
            color: [255; 3],
            logo: None,
            landscape: 8,
            portrait: 8,
            width: 22,
            margin: 4,
            opacity: 75,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Watermark {
    #[serde(flatten)]
    pub(crate) config: WatermarkConfig,
    #[serde(skip)]
    raster: Arc<OnceLock<RgbaImage>>,
}

impl PartialEq for Watermark {
    fn eq(&self, other: &Self) -> bool {
        self.config == other.config
    }
}

impl Watermark {
    pub fn config(&self) -> &WatermarkConfig {
        &self.config
    }

    /// Previously queued jobs retain their raster when the user edits the draft.
    pub fn update(&mut self, config: WatermarkConfig, reload: bool) -> bool {
        let dirty = reload || self.config.logo != config.logo || self.config.text != config.text
            || self.config.color != config.color;
        self.config = config;
        if dirty {
            self.raster = Arc::default();
        }
        dirty
    }

    /// Premultiplication before the downsample avoids black edges around a translucent logo.
    fn raster(&self) -> Result<&RgbaImage, String> {
        if let Some(image) = self.raster.get() {
            return Ok(image);
        }
        let mut image = match &self.config.logo {
            Some(path) => logo(path)?,
            None => text_image(self.config.text.trim(), self.config.color)?,
        };
        for px in image.pixels_mut() {
            let alpha = u16::from(px[3]);
            for channel in &mut px.0[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
        Ok(self.raster.get_or_init(|| image))
    }

    pub fn preview(&self) -> Result<RgbaImage, String> {
        let image = self.raster()?;
        let scale = (720.0 / image.width() as f32).min(320.0 / image.height() as f32).min(1.0);
        let w = (image.width() as f32 * scale).round().max(1.0) as u32;
        let h = (image.height() as f32 * scale).round().max(1.0) as u32;
        Ok(imageops::resize(image, w, h, imageops::FilterType::Triangle))
    }

    /// [x, y, width, height] in the final image; square images use the landscape anchor.
    pub fn bounds(&self, w: u32, h: u32) -> Result<[u32; 4], String> {
        if w == 0 || h == 0 {
            return Err("水印画布为空".into());
        }
        let cfg = &self.config;
        let pos = if w < h { cfg.portrait } else { cfg.landscape }.min(8);
        let margin = (w.min(h) as f64 * cfg.margin.min(20) as f64 / 100.0).round() as u32;
        let avail_w = (w - 2 * margin).max(1);
        let avail_h = (h - 2 * margin).max(1);
        let (sw, sh) = self.raster()?.dimensions();
        let width = (w as f64 * cfg.width.clamp(3, 75) as f64 / 100.0).min(avail_w as f64);
        let scale = (width / sw as f64).min(avail_h as f64 / sh as f64);
        let dw = (sw as f64 * scale).round().max(1.0) as u32;
        let dh = (sh as f64 * scale).round().max(1.0) as u32;
        let offset = |space: u32, slot: u8| margin + match slot { 0 => 0, 1 => space / 2, _ => space };
        Ok([offset(avail_w - dw, pos % 3), offset(avail_h - dh, pos / 3), dw, dh])
    }

    pub(crate) fn apply_in(&self, image: &mut ImageF, working: crate::io::ColorSpace) -> Result<(), String> {
        let [left, top, w, h] = self.bounds(image.w as u32, image.h as u32)?;
        let mut stamp = imageops::resize(self.raster()?, w, h, imageops::FilterType::Triangle);
        crate::working_rgb::rgba(&mut stamp,None,working,true)?;
        let opacity = self.config.opacity.min(100) as f32 / (100.0 * 255.0);
        for (x, y, px) in stamp.enumerate_pixels() {
            if px[3] == 0 {
                continue;
            }
            let index = (top + y) as usize * image.w + (left + x) as usize;
            let dst = &mut image.data[index * 3..index * 3 + 3];
            let keep = 1.0 - opacity * px[3] as f32;
            for (channel, src) in dst.iter_mut().zip(px.0) {
                *channel = *channel * keep + src as f32 * opacity;
            }
        }
        Ok(())
    }
}

fn logo(path: &Path) -> Result<RgbaImage, String> {
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| format!("无法打开水印 {}：{e}", path.display()))?;
    reader.set_format(image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 << 20);
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| format!("水印需要最长边不超过 4096 的 PNG：{e}"))?.into_rgba8();
    if image.pixels().all(|p| p[3] == 0) {
        return Err("水印 PNG 完全透明，请更换图片".into());
    }
    Ok(image)
}

fn text_image(text: &str, color: [u8; 3]) -> Result<RgbaImage, String> {
    if text.is_empty() || text.chars().count() > 80 {
        return Err("水印文字需要 1 至 80 个字符".into());
    }
    static FONT: OnceLock<Option<FontArc>> = OnceLock::new();
    let font = FONT.get_or_init(|| {
        [
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\Deng.ttf",
            r"C:\Windows\Fonts\simhei.ttf",
            r"C:\Windows\Fonts\simsun.ttc",
            r"C:\Windows\Fonts\arial.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ].into_iter().find_map(|p| FontArc::try_from_vec(fs::read(p).ok()?).ok())
    }).as_ref().ok_or("未找到文字水印字体，请改用透明 PNG")?;
    let scaled = font.as_scaled((3900.0 / text.chars().count() as f32).min(320.0));
    let mut pen = 0.0;
    let mut prev = None;
    let mut outlines = Vec::new();
    for c in text.chars() {
        let mut glyph = scaled.scaled_glyph(c);
        if glyph.id.0 == 0 {
            return Err(format!("水印字体不支持字符「{c}」"));
        }
        if let Some(last) = prev {
            pen += scaled.kern(last, glyph.id);
        }
        glyph.position = point(pen, 0.0);
        pen += scaled.h_advance(glyph.id);
        prev = Some(glyph.id);
        if let Some(outline) = scaled.outline_glyph(glyph) {
            outlines.push(outline);
        }
    }
    let mut bounds = outlines.first().ok_or("水印没有可显示的字符")?.px_bounds();
    for glyph in &outlines {
        let b = glyph.px_bounds();
        bounds.min.x = bounds.min.x.min(b.min.x);
        bounds.min.y = bounds.min.y.min(b.min.y);
        bounds.max.x = bounds.max.x.max(b.max.x);
        bounds.max.y = bounds.max.y.max(b.max.y);
    }
    let mut out = RgbaImage::new(bounds.width() as u32, bounds.height() as u32);
    for glyph in outlines {
        let origin = glyph.px_bounds().min - bounds.min;
        glyph.draw(|x, y, coverage| {
            let px = out.get_pixel_mut(origin.x as u32 + x, origin.y as u32 + y);
            let alpha = (coverage * 255.0).round() as u8;
            *px = Rgba([color[0], color[1], color[2], px[3].max(alpha)]);
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{decode, encode, ExportSettings, Format};

    #[test]
    fn logo_transparency_and_opacity_are_applied_only_to_the_export() {
        let path = std::env::temp_dir().join(format!("luma-logo-{}.png", std::process::id()));
        let mut logo = RgbaImage::new(2, 1);
        logo.put_pixel(0, 0, Rgba([255, 0, 0, 128]));
        logo.put_pixel(1, 0, Rgba([0, 0, 255, 0]));
        logo.save(&path).unwrap();
        let mut mark = Watermark::default();
        mark.update(WatermarkConfig {
            logo: Some(path.clone()), width: 50, margin: 0, opacity: 50, ..Default::default()
        }, false);
        let img = ImageF::new(4, 2);
        mark.raster().unwrap();
        let settings = ExportSettings { format: Format::Png, watermark: Some(mark.clone()), ..Default::default() };
        std::fs::remove_file(path).unwrap();
        mark.update(WatermarkConfig::default(), false);
        let output = decode(&encode(&img, &settings, None).unwrap()).unwrap();
        assert_eq!(&output.img.to_u8()[18..], &[64, 0, 0, 0, 0, 0]);
        assert!(output.img.to_u8()[..18].iter().all(|v| *v == 0));
        assert!(img.data.iter().all(|v| *v == 0.0));
        let restored: ExportSettings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(restored, settings);
        assert!(encode(&img, &restored, None).is_err(), "a missing PNG must never yield an unmarked export");
    }

    #[test]
    fn anchors_follow_final_orientation_and_fit_tiny_outputs() {
        let mut mark = Watermark::default();
        mark.raster.set(RgbaImage::new(10, 5)).unwrap();
        mark.config.width = 20;
        mark.config.margin = 5;
        mark.config.landscape = 8;
        mark.config.portrait = 0;
        assert_eq!(mark.bounds(200, 100).unwrap(), [155, 75, 40, 20]);
        assert_eq!(mark.bounds(100, 200).unwrap(), [5, 5, 20, 10]);
        assert_eq!(mark.bounds(1, 1).unwrap(), [0, 0, 1, 1]);
        for slot in 0..9 {
            mark.config.landscape = slot;
            let [x, y, _, _] = mark.bounds(200, 100).unwrap();
            assert_eq!(x, [5, 80, 155][(slot % 3) as usize]);
            assert_eq!(y, [5, 40, 75][(slot / 3) as usize]);
        }
    }

    #[test]
    fn text_and_legacy_export_settings_are_compatible() {
        let legacy: ExportSettings = serde_json::from_str(r#"{"format":"jpg"}"#).unwrap();
        assert!(legacy.watermark.is_none());
        assert!(!serde_json::to_string(&legacy).unwrap().contains("watermark"));
        let mark: Watermark = serde_json::from_str(r#"{"text":"LumaIsle"}"#).unwrap();
        assert_eq!(mark.config.opacity, 75);
        assert!(text_image(" ", [255; 3]).is_err());
        #[cfg(windows)]
        {
            let mut output = ImageF::new(240, 160);
            let chinese = text_image("© 光屿修图", [255; 3]).unwrap();
            assert!(chinese.pixels().any(|p| p[3] == 255));
            mark.apply_in(&mut output,crate::io::ColorSpace::Srgb).unwrap();
            assert!(output.data.iter().any(|v| *v > 0.0));
        }
    }
}

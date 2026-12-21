//! Subject matting, background retouching and depth effects.

#[cfg(feature = "ort")]
use std::path::{Path, PathBuf};

use crate::{image::ImageF, onnx};

/// 证件照底色：`(choice, 名称, RGB)`。0 表示不换背景。
pub const BG_PRESETS: &[(u32, &str, [u8; 3])] = &[
    (0, "原图", [0, 0, 0]),
    (1, "白色", [0xff, 0xff, 0xff]),
    (2, "浅灰", [0xcf, 0xd0, 0xd2]),
    (3, "经典蓝", [0x42, 0x8d, 0xde]),
    (4, "正红", [0x99, 0x01, 0x00]),
    (5, "水蓝", [0x35, 0xa2, 0xbf]),
    (6, "粉蓝", [0x67, 0xc6, 0xff]),
    (8, "浅蓝", [0x82, 0xce, 0xff]),
    (12, "深蓝", [0x1a, 0x63, 0x54]),
    (14, "高级灰", [0x78, 0x71, 0x79]),
    (15, "简灰", [0xb0, 0xb0, 0xb0]),
    (16, "奶茶", [0xc7, 0xae, 0x90]),
    (18, "果绿", [0x7f, 0x9f, 0x90]),
    (20, "粉色", [0xfb, 0xcb, 0xd9]),
    (21, "橄榄绿", [0x99, 0x9a, 0x6a]),
    (22, "蜜瓜橙", [0xd8, 0x9c, 0x94]),
    (23, "浅灰2", [0xb0, 0xb0, 0xb0]),
    (25, "深灰", [0x78, 0x71, 0x79]),
    (27, "松绿", [0x2c, 0x5f, 0x4e]),
];

/// 按 `choice` 找底色；0 或找不到返回 None。
pub fn preset(choice: u32) -> Option<[u8; 3]> {
    (choice != 0)
        .then(|| BG_PRESETS.iter().find(|(c, _, _)| *c == choice).map(|(_, _, rgb)| *rgb))
        .flatten()
}

/// Resolve portrait matting independently of background repair. The latter
/// may use its own two-output model when users upgrade an existing install.
pub(crate) fn matte_model() -> Option<PathBuf> {
    onnx::find_model("LUMA_MODNET", &["models/modnet.onnx","modnet.onnx"], &[])
}

/// Prefer the optional two-output model, then the public MODNet portrait matte.
#[cfg(feature = "ort")]
pub fn default_model() -> Option<PathBuf> {
    onnx::find_model(
        "LUMAISLE_BGCLXC",
        &["bgclxc.onnx", "models/bgclxc.onnx"],
        &["tmp/models/bgclxc.onnx", "crates/lumaisle/assets/bgclxc.onnx"],
    ).or_else(matte_model)
}

fn is_matte(model:&Path)->bool{
    model.file_name().and_then(|v|v.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("modnet.onnx")) ||
        std::env::var_os("LUMA_MODNET").is_some_and(|v|Path::new(&v)==model)
}

fn matte(img:&ImageF,model:&Path)->Result<Vec<f32>,String>{
    let work=img.fit_within(1024);
    let alpha=crate::local::portrait_alpha(&work,model,768)?;
    let mask:Vec<f32>=alpha.into_iter().map(|v|v as f32/255.).collect();
    Ok(crate::image::upscale_plane(&mask,work.w,work.h,img.w,img.h))
}

/// 跑一次 `bgclxc`：返回 `(人物掩膜 0..1, 修好的图)`，尺寸与原图一致。
#[cfg(feature = "ort")]
pub fn analyze(img: &ImageF, model: &Path) -> Result<(Vec<f32>, ImageF), String> {
    if is_matte(model){
        let mask=matte(img,model)?;
        let mut repair=img.clone();
        crate::hair::clean_edges(img,&mut repair,&mask,1.,false);
        return Ok((mask,repair));
    }
    onnx::run_padded64_pair(img, model, "bgclxc", "mask", "repair", false)
}

/// Recover the contour from local contrast at a bounded scale, without
/// allocating a dozen full-resolution guided filter intermediates per photo.
pub(crate) fn person_mask(img: &ImageF, model: &Path) -> Result<Vec<f32>, String> {
    if is_matte(model){return matte(img,model);}
    let small = img.fit_within(192);
    let (mask, _) = analyze(&small, model)?;
    let guide = img.fit_within(1280);
    let coarse = crate::image::upscale_plane(&mask, small.w, small.h, guide.w, guide.h);
    let luma = guide.luma([0.2126,0.7152,0.0722]);
    let radius = (guide.w.max(guide.h)/95).max(2);
    let mut refined = crate::filters::guided_gray(&luma,&coarse,guide.w,guide.h,radius,0.0012);
    for (a,b) in refined.iter_mut().zip(coarse) {
        *a = crate::color::smoothstep(0.10,0.90,0.85*(*a)+0.15*b);
    }
    Ok(crate::image::upscale_plane(&refined,guide.w,guide.h,img.w,img.h))
}

/// 换背景：`person` 是人物掩膜（1=人）。`edge` 是边缘羽化，`opacity` 是整体不透明度。
pub fn replace_background(img: &ImageF, person: &[f32], colour: [u8; 3], edge: f32, opacity: f32) -> Option<ImageF> {
    if opacity <= 0.0 {
        return None;
    }
    let (w, h) = (img.w, img.h);
    let unit = (w.max(h) as f32 / 3000.0).max(0.05);
    let soft = crate::skin::blur_plane(person, w, h, ((0.5 + edge / 100.0 * 6.0) * unit).max(0.5));
    let c = [colour[0] as f32 / 255.0, colour[1] as f32 / 255.0, colour[2] as f32 / 255.0];
    let k = (opacity / 100.0).clamp(0.0, 1.0);
    let mut out = img.clone();
    for i in 0..w * h {
        let bg = (1.0 - soft[i].clamp(0.0, 1.0)) * k;
        if bg <= 1e-4 {
            continue;
        }
        let p = img.get(i);
        out.set(i, [p[0] + (c[0] - p[0]) * bg, p[1] + (c[1] - p[1]) * bg, p[2] + (c[2] - p[2]) * bg]);
    }
    Some(out)
}

/// 背景瑕疵：把 `bgclxc` 的 `repair` 按背景权重贴回去。
pub fn clean_background(img: &ImageF, person: &[f32], repair: &ImageF, strength: f32) -> Option<ImageF> {
    onnx::blend_mask(img, person, repair, (strength / 100.0).clamp(0.0, 1.0), true)
}

#[path = "bokeh.rs"]
mod bokeh;
pub use bokeh::{depth_model, LENS_KEYS};
pub(crate) use bokeh::{lens_blur,predict_depth,Depth};

/// Blur just the background. Normalize by the blurred background coverage so
/// skin and dark hair do not bleed into a light wall along the silhouette.
pub(crate) fn depth_blur(img: &ImageF, model: Option<&std::path::Path>, amount: f32) -> Result<Option<ImageF>, String> {
    if amount <= 0. { return Ok(None); }
    let model = model.ok_or("背景虚化需要人物分割模型")?;
    let small = img.fit_within(192);
    let person = if is_matte(model){matte(&small,model)?}else{analyze(&small,model)?.0};
    let work = img.fit_within(1024);
    let coverage = crate::image::upscale_plane(&person, small.w, small.h, work.w, work.h);
    Ok(Some(blur_behind(img, work, coverage, amount)))
}

fn blur_behind(img: &ImageF, mut work: ImageF, mut person: Vec<f32>, amount: f32) -> ImageF {
    use rayon::prelude::*;
    use crate::{color::smoothstep, image::{clamp01, gaussian, upscale_plane}, skin::blur_plane_mono};
    let (w,h) = (work.w,work.h);
    let k = clamp01(amount * 0.01);
    let sigma = w.max(h) as f32 * 0.022 * k;
    for (rgb, m) in work.data.chunks_exact_mut(3).zip(&mut person) {
        *m = 1. - smoothstep(0.08, 0.92, *m);
        for c in rgb { *c *= *m; }
    }
    let mut soft = gaussian(&work, sigma);
    let weights = blur_plane_mono(&person, w, h, sigma);
    for (rgb, weight) in soft.data.chunks_exact_mut(3).zip(weights) {
        for c in rgb { *c = clamp01(*c / weight.max(1e-6)); }
    }
    let mask = upscale_plane(&person, w,h,img.w,img.h);
    let mut out = img.clone_par();
    let mix = smoothstep(0., 0.25, k);
    out.par_rows_mut().enumerate().for_each(|(y,row)| {
        for (x,pixel) in row.chunks_exact_mut(3).enumerate() {
            let alpha = mix * mask[y*img.w+x];
            if alpha <= 0. { continue; }
            let sample = crate::liquify::sample(&soft,
                (x as f32 + 0.5) * w as f32 / img.w as f32 - 0.5,
                (y as f32 + 0.5) * h as f32 / img.h as f32 - 0.5);
            for (c, dest) in pixel.iter_mut().zip(sample) { *c += (dest - *c) * alpha; }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_defocus_preserves_subject_and_excludes_foreground_color() {
        let mut image = ImageF::new(120,64);
        let mut person = vec![0.;image.n()];
        for (i,m) in person.iter_mut().enumerate() {
            if i%120 < 60 {
                *m = 1.;
                image.set(i,[1.,0.,0.]);
            } else {
                image.set(i,[0.,(i%2) as f32,0.4]);
            }
        }
        assert!(depth_blur(&image,None,0.).unwrap().is_none());
        let out = blur_behind(&image,image.clone(),person,100.);
        assert_eq!(out.get(59),[1.,0.,0.]);
        assert_eq!(out.get(60)[0],0.);
        assert!((out.get(60)[2]-0.4).abs() < 1e-5);
        assert!((out.get(74)[1]-0.5).abs() < 0.02);
    }
}

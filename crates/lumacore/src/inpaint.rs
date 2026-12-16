//! Local LaMa inference on a square crop around the selection. Only masked
//! pixels are composited back into the full-resolution working image.
use crate::{image::{ImageF, clamp01}, liquify::sample};
use super::Stroke;

const SIDE: usize = 512;
const AREA: usize = SIDE * SIDE;

pub fn inpaint_model() -> Option<std::path::PathBuf> {
    crate::onnx::find_model("LUMAISLE_LAMA", &["models/lama_fp32.onnx", "lama_fp32.onnx"],
        &["crates/lumaisle/assets/lama_fp32.onnx", "tmp/models/lama_fp32.onnx"])
}

/// Full-image mask in row-major order. 0 preserves the original pixel, 1
/// replaces it with a generated pixel; intermediate values blend the two.
pub fn inpaint(img: &ImageF, mask: &[f32]) -> Result<ImageF, String> {
    let mut out = img.clone_par();
    composite(&mut out, mask)?;
    Ok(out)
}

pub(super) fn paint(mask: &mut [f32], w: usize, h: usize, stroke: &Stroke) {
    paint_region(mask,w,h,stroke,[0,0,w,h]);
}

pub(super) fn paint_region(mask: &mut [f32], w: usize, h: usize, stroke: &Stroke, [x0,y0,x1,y1]: [usize;4]) {
    if stroke.radius <= 0. || stroke.opacity <= 0. { return; }
    let r = (stroke.radius.min(0.12) * w.max(h) as f32).max(1.);
    let fade = stroke.feather.clamp(0.01, 1.);
    for &[nx,ny] in &stroke.points {
        if !(0.0..=1.).contains(&nx) || !(0.0..=1.).contains(&ny) { continue; }
        let (cx,cy) = (nx*w as f32 - 0.5, ny*h as f32 - 0.5);
        for y in ((cy-r).ceil() as usize).max(y0)..((cy+r).ceil() as usize).min(y1) {
            for x in ((cx-r).ceil() as usize).max(x0)..((cx+r).ceil() as usize).min(x1) {
                let d = ((x as f32-cx).powi(2)+(y as f32-cy).powi(2)).sqrt();
                let t = clamp01((1.-d/r)/fade);
                let a = t*t*(3.-2.*t)*clamp01(stroke.opacity);
                let index=(y-y0)*(x1-x0)+x-x0;
                mask[index] = mask[index].max(a);
            }
        }
    }
}

// Serialize model initialization and inference. Parallel exports must not
// each allocate their own copy of the 200 MB model and its working tensors.
fn run(image: Vec<f32>, mask: Vec<f32>) -> Result<ImageF, String> {
    use ort::{session::Session, value::Tensor};
    use std::sync::Mutex;
    static SESSION: Mutex<Option<Session>> = Mutex::new(None);
    // Only the normalized network inputs determine the prediction. Reuse one
    // exact match when changing opacity or repeating a preview for export.
    static LAST: Mutex<Option<(Vec<f32>, Vec<f32>, ImageF)>> = Mutex::new(None);
    let mut slot = SESSION.lock().map_err(|_| "智能消除引擎不可用")?;
    let mut last = LAST.lock().map_err(|_| "智能消除缓存不可用")?;
    if let Some((prev, hole, result)) = &*last {
        if image == *prev && mask == *hole { return Ok(result.clone()); }
    }
    if slot.is_none() {
        let path = inpaint_model().ok_or("智能消除缺少 models/lama_fp32.onnx")?;
        let builder = Session::builder(crate::onnx::env()?).map_err(|e| e.to_string())?;
        let mut builder = builder.with_intra_threads(4).map_err(|e| e.to_string())?;
        *slot = Some(builder.commit_from_file(path).map_err(|e| format!("加载 LaMa 失败，{e}"))?);
    }
    let session = slot.as_mut().unwrap();
    let rgb = Tensor::from_array(([1,3,SIDE,SIDE],image.clone())).map_err(|e| e.to_string())?;
    let hole = Tensor::from_array(([1,1,SIDE,SIDE],mask.clone())).map_err(|e| e.to_string())?;
    let outputs = session.run(ort::inputs!["image" => rgb, "mask" => hole])
        .map_err(|e| format!("智能消除推理失败，{e}"))?;
    let tensor = outputs.get("output").ok_or("LaMa 输出缺失")?;
    let (shape, data) = tensor.try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
    if shape.iter().copied().ne([1,3,512,512]) || data.len() != 3*AREA || !data.iter().all(|v|v.is_finite()) {
        return Err("LaMa 输出异常".into());
    }
    let mut out = ImageF::new(SIDE,SIDE);
    for i in 0..AREA {
        out.set(i,std::array::from_fn(|c|clamp01(data[c*AREA+i]/255.)));
    }
    *last = Some((image, mask, out.clone()));
    Ok(out)
}

pub(crate) fn composite(img: &mut ImageF, mask: &[f32]) -> Result<(),String> {
    let (w,h) = (img.w,img.h);
    if mask.len()!=w*h { return Err("补全蒙版与图片尺寸不一致".into()); }
    let (mut left, mut top, mut right, mut bottom) = (w,h,0usize,0usize);
    for (i,&a) in mask.iter().enumerate() {
        if a>0. {
            left=left.min(i%w);
            top=top.min(i/w);
            right=right.max(i%w+1);
            bottom=bottom.max(i/w+1);
        }
    }
    if left>=right || top>=bottom { return Ok(()); }
    let extent = (right-left).max(bottom-top);
    let side = (extent*2).max(w.max(h)/5).max(16).min(w.max(h));
    let origin = |a:usize,b:usize,n:usize| -> f32 {
        let hi = n as f32-side as f32;
        ((a+b) as f32*0.5-side as f32*0.5).clamp(hi.min(0.),hi.max(0.))
    };
    let (x0,y0) = (origin(left,right,w), origin(top,bottom,h));
    let scale = side as f32 / SIDE as f32;
    let mut input = vec![0.; 3*AREA];
    let mut hole = vec![0.; AREA];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let sx=x0+(x as f32+0.5)*scale-0.5;
            let sy=y0+(y as f32+0.5)*scale-0.5;
            let src=sample(img,sx,sy);
            let i = y*SIDE+x;
            for k in 0..3 { input[k*AREA+i] = clamp01(src[k]); }
            if mask[(sy.round() as usize).min(h-1)*w+(sx.round() as usize).min(w-1)] > 0. {
                hole[i]=1.;
            }
        }
    }
    let coord=|v:usize,offset:f32| (v as f32+0.5-offset)/scale-0.5;
    // A small hole can fall between samples while reducing a large image.
    if scale > 1. {
        for y in top..bottom {
            for x in left..right {
                if mask[y*w+x]>0. {
                    let px = (coord(x,x0).round() as usize).min(SIDE-1);
                    let py = (coord(y,y0).round() as usize).min(SIDE-1);
                    hole[py*SIDE+px]=1.;
                }
            }
        }
    }
    if hole.iter().all(|&a| a>0.) { return Err("请缩小消除范围，保留可供补全的周围区域".into()); }
    let generated = run(input,hole)?;
    for y in top..bottom {
        for x in left..right {
            let i=y*w+x;
            let a=clamp01(mask[i]);
            if a<=0. { continue; }
            let src=img.get(i);
            let g=sample(&generated,coord(x,x0),coord(y,y0));
            img.set(i,std::array::from_fn(|k|src[k]+(g[k]-src[k])*a));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repair::Mode;

    #[test]
    fn inpaint_mask_retains_feather_and_opacity_on_overlapping_dabs() {
        let s=Stroke { mode:Mode::Inpaint, radius:0.1, feather:0.5, opacity:0.8,
            points:vec![[0.5,0.5],[0.5,0.5]],offset:[0.;2] };
        let mut a=vec![0.;101*81];
        paint(&mut a,101,81,&s);
        let center=40*101+50;
        assert_eq!(a[center],0.8);
        assert!(a[center+8]>0. && a[center+8]<0.8);
        assert_eq!(a[center+11],0.);
        let img=ImageF::new(64,64);
        assert!(inpaint(&img,&a).is_err());
        assert_eq!(inpaint(&img,&vec![0.;64*64]).unwrap().data,img.data);
        assert!(inpaint(&img,&vec![1.;64*64]).is_err());
    }

    #[test]
    fn inpaint_stroke_is_saved_in_project() {
        let mut p=crate::project::Project::default();
        p.liquify.repairs.push(Stroke {mode:Mode::Inpaint, radius:0.08, opacity:1.,
            feather:0.1,offset:[0.;2],points:vec![[0.65,0.3]]});
        let q=crate::project::Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(q.liquify, p.liquify);
    }
}

//! Subject masks share one six-class segmentation pass and one mesh per detected
//! face. Only the requested masks are retained, at most 1024 pixels on the long side.
use std::{path::PathBuf, sync::{Arc, Mutex}};

use super::{ImageF, Prepared, Shape};
use crate::{color::smoothstep, makeup, onnx};

#[path = "scene.rs"]
mod scene;
pub use scene::{pet_model, scene_model};
pub(crate) use scene::{pedestrian,survey_scene};

const SIDE: usize = 256;
const CHANNELS: usize = 6;

pub fn segmentation_model() -> Option<PathBuf> {
    onnx::find_model(
        "LUMAISLE_SEGMENTATION",
        &["models/selfie_multiclass.onnx", "selfie_multiclass.onnx"],
        &["crates/lumaisle/assets/selfie_multiclass.onnx"],
    )
}

pub(super) struct Plane {
    data: Vec<u8>,
    width: usize,
    height: usize,
    scale: [f32; 2],
}

impl Plane {
    pub(super) fn new(data: Vec<u8>, w: usize, h: usize, target: &ImageF) -> Self {
        Self { data, width: w, height: h, scale: [w as f32 / target.w as f32, h as f32 / target.h as f32] }
    }

    /// Sample at pixel centres. Upscaling at lookup avoids a full-resolution
    /// float image per mask (240 MB per layer on a 60 MP photo).
    #[inline]
    pub(super) fn at(&self, x: f32, y: f32) -> f32 {
        let x = (x * self.scale[0] - 0.5).clamp(0., (self.width - 1) as f32);
        let y = (y * self.scale[1] - 0.5).clamp(0., (self.height - 1) as f32);
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let right = (ix + 1).min(self.width - 1);
        let row = |r: usize| {
            let left = self.data[r * self.width + ix] as f32;
            left + fx * (self.data[r * self.width + right] as f32 - left)
        };
        let a = row(iy);
        (a + fy * (row((iy + 1).min(self.height - 1)) - a)) / 255.
    }
}

fn classify(logits: &[f32]) -> [u8; CHANNELS] {
    let peak = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let weights: [f32; CHANNELS] = std::array::from_fn(|i| (logits[i] - peak).exp());
    let total: f32 = weights.iter().sum();
    // Suppress low-confidence tails so a hair adjustment cannot tint the whole frame.
    weights.map(|v| (smoothstep(0.12, 0.88, v / total) * 255.).round() as u8)
}

fn segment(img: &ImageF) -> Result<Vec<[u8; CHANNELS]>, String> {
    let path = segmentation_model().ok_or("人像分区缺少 models/selfie_multiclass.onnx")?;
    let rgb = img.resize(SIDE, SIDE);
    let outputs = onnx::run(&path, [1, SIDE as i64, SIDE as i64, 3], rgb.data)
        .map_err(|e| format!("人像分区推理失败：{e}"))?;
    let (_, logits, _) = outputs.iter().find(|(_, data, dims)| {
        dims.as_slice() == [1, SIDE, SIDE, CHANNELS] && data.len() == SIDE * SIDE * CHANNELS
    }).ok_or("人像分区模型输出应为 1×256×256×6")?;
    Ok(logits.chunks_exact(CHANNELS).map(classify).collect())
}

pub fn wardrobe_model()->Option<PathBuf>{
    onnx::find_model("LUMAISLE_WARDROBE",&["models/segformer_b0_clothes.onnx"],&[])
}

/// SegFormer B0 ATR classes from mattmdjaga. Input and category order
/// follow the upstream config; the output is NCHW, one plane per class.
fn garment_logits(img:&ImageF,path:&std::path::Path)->Result<(Plane,Plane),String>{
    let input=onnx::to_nchw(img,512,512,[123.675,116.28,103.53],[58.395,57.12,57.375]);
    let out=onnx::run(path,[1,3,512,512],input)?;
    let (_,scores,dims)=out.first().ok_or("衣物模型没有输出")?;
    if dims.as_slice()!=[1,18,128,128] || scores.len()!=18*128*128 ||
        scores.iter().any(|x|!x.is_finite()){return Err("衣物模型输出应为 1×18×128×128".into());}
    let len=128*128;
    let (mut fabric,mut avoid)=(vec![0;len],vec![0;len]);
    for pos in 0..len{
        let peak=(0..18).map(|k|scores[k*len+pos]).fold(f32::NEG_INFINITY,f32::max);
        let prob:[f32;18]=std::array::from_fn(|n|(scores[n*len+pos]-peak).exp());
        let sum=prob.iter().sum::<f32>();
        let clothing=(prob[4]+prob[7])/sum;
        let protected=(prob[1]+prob[2]+prob[3]+prob[8]+prob[9]+prob[10]+prob[11]+
           prob[12]+prob[13]+prob[14]+prob[15]+prob[16])/sum;
        fabric[pos]=(255.*smoothstep(0.18,0.68,clothing)).round()as u8;
        avoid[pos]=(255.*smoothstep(0.41,0.87,protected)).round()as u8;
    }
    Ok((Plane::new(fabric,128,128,img),Plane::new(avoid,128,128,img)))
}

/// The base segmenter can classify dark fabrics or white dresses against a
/// lit backdrop as holes. Re-evaluate the same frame with lifted shadows,
/// then on a neutral backdrop obtained from the portrait matte. Accept
/// additional fabric only on the person, excluding hair, face and arms.
pub(crate) fn fabric_plane(img:&ImageF)->Result<impl Fn(f32,f32)->f32+Sync,String>{
    let model=crate::bg::matte_model().ok_or("衣料复核缺少 MODNet")?;
    let work=img.fit_within(832);
    let mut neutral=work.resize(SIDE,SIDE);
    let alpha=portrait_alpha(&work,&model,768)?;
    let a=Plane::new(alpha,work.w,work.h,&neutral);
    let mut lifted=neutral.clone();
    let raw=segment(&neutral)?;
    for k in 0..neutral.n(){
        let colour=neutral.get(k);
        let opacity=a.at((k%SIDE)as f32+0.5,(k/SIDE)as f32+0.5);
        neutral.set(k,colour.map(|c|0.74+(c-0.74)*opacity));
        lifted.set(k,colour.map(|c|c.clamp(0.,1.).powf(0.56)));
    }
    let mid=segment(&neutral)?;
    let high=segment(&lifted)?;
    let soft=|a:u8|a as f32/255.;
    let mut values=vec![0;raw.len()];
    for (i,p)in raw.iter().enumerate(){
        let support=a.at((i%SIDE)as f32+0.5,(i/SIDE)as f32+0.5);
        let protected=p[1].max(p[2]).max(p[3]);
        let observed=soft(mid[i][4].max(high[i][4]));
        let allow=smoothstep(0.43,0.96,support)*(1.-smoothstep(0.14,0.78,soft(protected)));
        values[i]=(soft(p[4]).max(observed*allow)*255.).round()as u8;
    }
    let plane=Plane::new(values,SIDE,SIDE,img);
    let parser=wardrobe_model().map(|path|garment_logits(&work,&path)).transpose()?;
    let sx=work.w as f32/img.w as f32;
    let sy=work.h as f32/img.h as f32;
    Ok(move |x,y|{
        let coarse=plane.at(x,y);
        if let Some((cloth,avoid))=&parser{
            let (u,v)=(x*sx,y*sy);
            let fine=cloth.at(u,v);
            let skin=avoid.at(u,v);
            // Keep the calibrated result where one parser misses a
            // garment, but veto confident arms, bags and foreground hair.
            coarse.max(fine)*(1.-skin)
        }else{coarse}
    })
}

/// Run on a face-centred crop, so a hand over a small face in a group
/// still has enough pixels to be separated from the face class. Protect
/// hair, body skin, clothing and scene objects. The eye/lip holes used for
/// colour grading are intentionally not punched into this matte.
pub(crate) fn visible_face(img:&ImageF)->Result<impl Fn(usize,usize)->f32+Sync,String>{
    let classes=segment(img)?;
    let data=classes.iter().map(|p|{
        let obstruction=p[2].max(p[1]).max(p[4]).max(p[5]);
        let keep=smoothstep(0.17,0.82,p[3] as f32/255.)*
            (1.-smoothstep(0.08,0.48,obstruction as f32/255.));
        (keep*255.).round()as u8
    }).collect();
    let plane=Plane::new(data,SIDE,SIDE,img);
    Ok(move|x,y|plane.at(x as f32+0.5,y as f32+0.5))
}

// MODNet uses RGB [-1,1]. Keep continuous hair alpha instead of thresholding
// the image like a semantic classification.
fn matte(work: &ImageF, target: &ImageF) -> Result<Arc<Plane>,String> {
    let path = onnx::find_model("LUMA_MODNET", &["models/modnet.onnx"], &[])
        .ok_or("精细抠图缺少 models/modnet.onnx")?;
    let mut coverage=portrait_alpha(work,&path,768)?;
    // Small faces at the back of a group can vanish in a whole-frame
    // portrait matte. Revisit only missed detections at a larger scale.
    if let Some(detector) = crate::face::default_model() {
        let faces = crate::face::detect_faces(work,&detector)?;
        let (w,h)=(work.w,work.h);
        for f in faces.iter().take(12) {
            let [x,y,fw,fh]=f.bbox;
            let cx=(x+fw*0.5)*w as f32;
            let cy=(y+fh*0.5)*h as f32;
            let span=(fw*w as f32).max(fh*h as f32);
            if span<16. || span>0.38*w.max(h) as f32 {continue;}
            let ix=(cx as usize).min(w-1);
            let iy=(cy as usize).min(h-1);
            if coverage[iy*w+ix]>=200 {continue;}
            let (x0,y0)=((cx-span*2.) as usize,(cy-span*1.65) as usize);
            let (x1,y1)=(((cx+span*2.) as usize).min(w),((cy+span*5.5) as usize).min(h));
            if ix<x0 || iy<y0 || ix>=x1 || iy>=y1 {continue;}
            let crop=work.crop(x0,y0,x1-x0,y1-y0);
            let local=portrait_alpha(&crop,&path,384)?;
            if local[(iy-y0)*crop.w+ix-x0]<200 {continue;}
            let taper=|i:usize,a:usize,b:usize,n:usize| {
                let lo=if a==0 {1.} else {smoothstep(0.,span*0.55,(i-a) as f32)};
                let hi=if b==n {1.} else {smoothstep(0.,span*0.55,(b-i-1) as f32)};
                lo*hi
            };
            for j in y0..y1 {
                let ky=taper(j,y0,y1,h);
                for i in x0..x1 {
                    let k=ky*taper(i,x0,x1,w);
                    let alpha=(k*local[(j-y0)*crop.w+i-x0] as f32).round() as u8;
                    coverage[j*w+i]=coverage[j*w+i].max(alpha);
                }
            }
        }
    }
    Ok(Arc::new(Plane::new(coverage,work.w,work.h,target)))
}

pub(crate) fn portrait_alpha(work:&ImageF, path:&std::path::Path, edge_limit:usize) -> Result<Vec<u8>,String> {
    let scale = (edge_limit as f32 / work.w.max(work.h).max(1) as f32).min(2.);
    let align = |n:usize| ((n as f32 * scale / 32.).round() as usize).clamp(2,24) * 32;
    let (w,h)=(align(work.w),align(work.h));
    let input = onnx::to_nchw(work,w,h,[127.5;3],[127.5;3]);
    let output=onnx::run(path,[1,3,h as i64,w as i64],input)?;
    let (_,alpha,_) = output.iter().find(|(_,a,d)| a.len()==w*h && d.as_slice()==[1,1,h,w])
        .ok_or("MODNet 蒙版尺寸异常")?;
    if alpha.iter().any(|v| !v.is_finite()) { return Err("MODNet 输出含无效透明度".into()); }
    let full=crate::image::upscale_plane(alpha,w,h,work.w,work.h);
    let luma=work.luma([0.2126,0.7152,0.0722]);
    let edge=crate::filters::guided_gray(&luma,&full,work.w,work.h,4,0.0008);
    let coverage=full.into_iter().zip(edge).map(|(a,b)| {
        let v = (a*0.38+b*0.62).clamp(0.,1.);
        crate::image::clamp255((v-0.012)/0.976) as u8
    }).collect();
    Ok(coverage)
}

fn landmarks(img: &ImageF) -> Result<Vec<Vec<[f32; 2]>>, String> {
    let detector = crate::face::default_model().ok_or("局部五官蒙版缺少 yunet.onnx")?;
    let mesh = crate::facemesh::default_model().ok_or("局部五官蒙版缺少 facemesh.onnx")?;
    crate::face::detect_faces(img, &detector)?.into_iter()
        .map(|face| crate::facemesh::landmarks(img, face.bbox, &mesh)).collect()
}

fn face_mask(shape: Shape, lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    match shape {
        Shape::Eyes => makeup::eyes_mask_from(lm, w, h),
        Shape::Brows => makeup::brows_mask_from(lm, w, h),
        Shape::Iris => {
            let mut mask = makeup::iris_mask_from(lm, w, h);
            for (a, eye) in mask.iter_mut().zip(makeup::eyes_mask_from(lm, w, h)) { *a *= eye; }
            mask
        }
        Shape::Lips => makeup::lips_mask_from(lm, w, h),
        Shape::FaceSkin => {
            // MediaPipe's face label includes eyes, brows and the whole mouth.
            // Exclude the outer lip polygon (including teeth) and both pairs.
            let mouth: Vec<_> = makeup::LIPS_OUTER.iter().map(|&i| [lm[i][0] * w as f32, lm[i][1] * h as f32]).collect();
            let mut excluded = makeup::polygon_mask(w, h, &mouth, 1.);
            for m in [makeup::eyes_mask_from, makeup::brows_mask_from] {
                for (a, b) in excluded.iter_mut().zip(m(lm, w, h)) { *a = a.max(b); }
            }
            excluded
        }
        _ => unreachable!(),
    }
}

struct LastMasks {
    target: (usize, usize),
    input: ImageF,
    planes: Vec<(Shape, Arc<Plane>)>,
    people: Option<Arc<scene::People>>,
}

pub(super) fn prepare(img: &ImageF, layers: &mut [Prepared]) -> Result<(), String> {
    // Keep a single bounded set across slider changes (not one per batch worker).
    // Compare actual model inputs, so a different crop or preceding edit cannot
    // accidentally inherit a mask. Never hold the mutex while running inference.
    static LAST: Mutex<Option<LastMasks>> = Mutex::new(None);
    let work = img.fit_within(1024);
    let (w, h) = (work.w, work.h);
    let target = (img.w,img.h);
    let (mut ready,mut people) = LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|m| m.target == target && m.input.data == work.data)
        .map(|m| (m.planes.clone(),m.people.clone())).unwrap_or_default();
    let missing = |shape| !ready.iter().any(|(s, _)| *s == shape);
    let classes = if layers.iter().any(|l| l.shape.uses_segmentation() && missing(l.shape)) { segment(&work)? } else { Vec::new() };
    let faces = if layers.iter().any(|l| l.shape.uses_mesh() && missing(l.shape)) { landmarks(&work)? } else { Vec::new() };
    let reused = ready.len();
    let pets_missing = layers.iter().any(|l| l.shape == Shape::Pets && missing(l.shape));
    let matte_missing = layers.iter().any(|l| l.shape == Shape::Matte && missing(l.shape));
    let need_people = people.is_none() && layers.iter().any(|l| l.shape == Shape::Pedestrian);
    if need_people { people=Some(Arc::new(scene::People::detect(&work)?)); }
    if let Some(detected)=&people {
        for layer in layers.iter_mut().filter(|l| l.shape == Shape::Pedestrian) {
            layer.part=Some(detected.plane(img,layer.center)?);
        }
    }
    if layers.iter().any(|l| l.shape.uses_scene() && !matches!(l.shape,Shape::Pets|Shape::Pedestrian) && missing(l.shape)) {
        ready.extend(scene::planes(&work, img, people.as_deref())?);
    }
    if pets_missing { ready.push((Shape::Pets, scene::pets(&work, img)?)); }
    if matte_missing { ready.push((Shape::Matte,matte(&work,img)?)); }
    for layer in layers.iter_mut().filter(|l| (l.shape.uses_scene() && l.shape != Shape::Pedestrian) || l.shape == Shape::Matte) {
        let plane = ready.iter().find(|(s, _)| *s == layer.shape)
            .ok_or("场景模型没有返回所选分区")?;
        layer.part = Some(Arc::clone(&plane.1));
    }
    for layer in layers.iter_mut().filter(|l| l.shape.uses_mesh() || l.shape.uses_segmentation()) {
        let shape = layer.shape;
        if let Some((_, plane)) = ready.iter().find(|(s, _)| *s == shape) {
            layer.part = Some(Arc::clone(plane));
            continue;
        }
        let class = match shape {
            Shape::Hair => Some(1),
            Shape::BodySkin => Some(2),
            Shape::FaceSkin => Some(3),
            Shape::Clothes => Some(4),
            _ => None,
        };
        let mut mask = vec![0u8; w * h];
        if let Some(index) = class {
            let base = Plane::new(classes.iter().map(|v| v[index]).collect(), SIDE, SIDE, &work);
            for (i, m) in mask.iter_mut().enumerate() {
                *m = (255. * base.at((i % w) as f32 + 0.5, (i / w) as f32 + 0.5)).round() as u8;
            }
        }
        if shape.uses_mesh() {
            for lm in &faces {
                for (m, value) in mask.iter_mut().zip(face_mask(shape, lm, w, h)) {
                    *m = if shape == Shape::FaceSkin {
                        (*m as f32 * (1. - value)).round() as u8
                    } else { (*m).max((255. * value).round() as u8) };
                }
            }
        }
        let plane = Arc::new(Plane::new(mask, w, h, img));
        ready.push((shape, Arc::clone(&plane)));
        layer.part = Some(plane);
    }
    if ready.len() > reused || need_people {
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(LastMasks { target, input: work, planes: ready, people });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{BrushStroke, LocalLayer};

    #[test]
    fn uncertain_clothing_edges_need_an_explicit_brush_for_recolouring() {
        let img=ImageF::new(3,1);
        let settings=LocalLayer { shape:Shape::Clothes, hue:90., ..Default::default() };
        let mut layer=Prepared::new(&settings,3,1);
        layer.part=Some(Arc::new(Plane::new(vec![112,170,242],3,1,&img)));
        assert_eq!(layer.weight(0.5,0.5,0.,[0.;3]),0.);
        assert!((0.01..0.99).contains(&layer.weight(1.5,0.5,0.,[0.;3])));
        assert_eq!(layer.weight(2.5,0.5,0.,[0.;3]),1.);
        layer.rows=vec![vec![[255,255],[0,255],[0,0]]];
        assert_eq!(layer.weight(0.5,0.5,0.,[0.;3]),1.);
        assert_eq!(layer.weight(2.5,0.5,0.,[0.;3]),0.);
    }

    #[test]
    fn class_masks_use_stable_logits_and_aligned_sampling() {
        assert_eq!(classify(&[2000., 2012., 2000., 2000., 2000., 2000.]), [0,255,0,0,0,0]);
        let p = Plane::new(vec![0,255], 2,1,&ImageF::new(4,2));
        for (x, expected) in [0.,0.25,0.75,1.].into_iter().enumerate() {
            assert!((p.at(x as f32+0.5,1.5) - expected).abs()<1e-6);
        }
    }

    #[test]
    fn segmented_layers_round_trip_preserve_brush_corrections_and_skip_disabled_models() {
        let img = ImageF::new(100,100);
        for shape in [Shape::Matte,Shape::FaceSkin,Shape::Hair,Shape::Clothes,Shape::BodySkin,
            Shape::Lips,Shape::Eyes,Shape::Brows,Shape::Iris,Shape::Sky,Shape::Grass,Shape::Ground,
            Shape::Building,Shape::Water,Shape::Sand,Shape::Mountain,Shape::Rock,
            Shape::Trees,Shape::Flowers,Shape::Vehicles,Shape::Pets,Shape::Pedestrian] {
            let mut layer = LocalLayer { shape, exposure:35., ..Default::default() };
            layer.strokes.push(BrushStroke {radius:4., feather:10., erase:true, points:vec![[20.,50.]]});
            let json = serde_json::to_string(&layer).unwrap();
            assert_eq!(layer, serde_json::from_str::<LocalLayer>(&json).unwrap());
            let mut prepared = Prepared::new(&layer,100,100);
            prepared.part = Some(Arc::new(Plane::new(vec![255],1,1,&img)));
            assert_eq!(prepared.weight(20.,50.,0.,[0.;3]),0.);
            assert_eq!(prepared.weight(40.,50.,0.,[0.;3]),1.);
            layer.enabled=false;
            assert!(super::super::apply(&img,&[layer],None,&mut None).unwrap().is_none());
        }
    }
}

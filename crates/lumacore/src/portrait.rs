//! Face-specific light, detail and contour adjustments. All masks are built inside the
//! detected face ROI, so a large photo does not need a full-size plane per facial feature.
use crate::{
    color::smoothstep, image::{clamp01, ImageF}, liquify::sample,
    makeup::{self, polygon_mask}, params::Params, skin::{blur_plane_mono, luma, skin_weight},
};

pub const KEYS: &[&str] = &[
    "portrait_shadow", "portrait_shine", "portrait_jaw", "portrait_teeth", "portrait_eye_detail",
];

pub(crate) fn active(p: &Params) -> bool {
    KEYS.iter().any(|key| p.get_f32(key) > 0.)
}

/// Return an actual detection nearest to the selected nose. Never substitute
/// the centre of a landscape or another subject for a missing face.
pub(crate) fn detect(
    image: &ImageF, model: Option<&std::path::Path>, target: Option<[f32; 2]>,
) -> Result<Option<Vec<[f32; 2]>>, String> {
    let mesh = model.ok_or("面部精修缺少 facemesh.onnx")?;
    let yunet = crate::face::default_model().ok_or("面部精修缺少 yunet.onnx")?;
    let faces = crate::face::detect_faces(image, &yunet)?;
    let face = if let Some([x, y]) = target {
        let distance = |nose: [f32; 2]| (nose[0] - x).powi(2) + (nose[1] - y).powi(2);
        faces.iter().min_by(|a, b| distance(a.anchors.nose).total_cmp(&distance(b.anchors.nose)))
            .filter(|f| distance(f.anchors.nose) < 0.36 * (f.bbox[2].powi(2) + f.bbox[3].powi(2)))
    } else {
        faces.first()
    };
    let Some(face) = face else { return Ok(None) };
    crate::facemesh::landmarks(image, face.bbox, mesh).map(Some)
}

/// Soften dark fine lines around the brow centre, outer eyes, cheeks and
/// mouth corners. Distances follow the eye axis and scale with face size.
pub(crate) fn soften_lines(img: &ImageF, lm: &[[f32;2]], amounts: [f32;4]) -> Option<ImageF> {
    if lm.len() < 468 || amounts == [0.;4] { return None; }
    let point = |i:usize| [lm[i][0]*img.w as f32, lm[i][1]*img.h as f32];
    let [lx,ly] = point(33);
    let [rx,ry] = point(263);
    let span = (rx-lx).hypot(ry-ly);
    if !span.is_finite() || span < 14. { return None; }
    let (dx,dy) = ((rx-lx)/span, (ry-ly)/span);
    let oval: Vec<_> = makeup::FACE_OVAL.iter().copied().map(point).collect();
    let bounds = |axis:usize, size:usize| {
        let a = oval.iter().map(|v|v[axis]).fold(f32::INFINITY, f32::min).max(0.) as usize;
        let b = oval.iter().map(|v|v[axis]).fold(f32::NEG_INFINITY, f32::max).ceil() as usize;
        (a, b.min(size).saturating_sub(a))
    };
    let (x0,w) = bounds(0,img.w);
    let (y0,h) = bounds(1,img.h);
    if w < 12 || h < 12 { return None; }
    let mask = |indices:&[usize]| {
        let coords:Vec<_> = indices.iter().map(|&n| {
            let [x,y] = point(n);
            [x-x0 as f32,y-y0 as f32]
        }).collect();
        polygon_mask(w,h,&coords,0.)
    };
    let mut skin = mask(makeup::FACE_OVAL);
    for feature in [makeup::EYE_LEFT,makeup::EYE_RIGHT,makeup::BROW_LEFT,makeup::BROW_RIGHT,makeup::LIPS_OUTER] {
        for (a,b) in skin.iter_mut().zip(mask(feature)) { *a *= 1.-b; }
    }
    let idx = |i:usize| (y0+i/w)*img.w+x0+i%w;
    let luminance:Vec<_> = (0..w*h).map(|i| luma(img.get(idx(i)))).collect();
    let low = blur_plane_mono(&luminance,w,h,(span*0.010).clamp(0.8,18.));
    let zones = [
        (168, 0., -0.065, 0.105, 0.16, amounts[0]),
        (33,-0.035,0.045,0.15,0.14,amounts[1]),(263,0.035,0.045,0.15,0.14,amounts[1]),
        (50,0.,0.02,0.20,0.21,amounts[2]),(280,0.,0.02,0.20,0.21,amounts[2]),
        (61,-0.03,0.10,0.11,0.19,amounts[3]),(291,0.03,0.10,0.11,0.19,amounts[3]),
    ].map(|(n,u,v,a,b,k)| (point(n),u,v,a,b,k));
    let mut out = img.clone_par();
    for i in 0..w*h {
        let dark = low[i]-luminance[i];
        if skin[i] <= 0. || !(0.003..0.19).contains(&dark) { continue; }
        let mut weight = 0f32;
        for &([cx,cy],u,v,a,b,k) in &zones {
            if k == 0. { continue; }
            let x = ((x0+i%w) as f32+0.5-cx)/span;
            let y = ((y0+i/w) as f32+0.5-cy)/span;
            let r2 = ((x*dx+y*dy-u)/a).powi(2) + ((y*dx-x*dy-v)/b).powi(2);
            weight = weight.max(k*(1.-smoothstep(0.08,1.,r2)));
        }
        if weight <= 0. { continue; }
        let old = img.get(idx(i));
        let lift = weight * skin[i] * skin_weight(old) * dark.min(0.065) * 0.66
            * smoothstep(0.003,0.014,dark) * (1.-smoothstep(0.085,0.19,dark));
        out.set(idx(i), old.map(|c| clamp01(c+lift)));
    }
    Some(out)
}

fn brighten_teeth(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let y = luma(rgb);
    // Exclude the tongue, dark mouth cavity and saturated lips. Reduce the
    // yellow cast without turning the gaps between the teeth white.
    let k = amount * smoothstep(0.32, 0.62, y)
        * (1. - smoothstep(0.08, 0.22, rgb[0] - rgb[1]))
        * (1. - smoothstep(0.22, 0.42, rgb[0] - rgb[2]));
    rgb.map(|v| clamp01(v + k * (0.63 * (y - v) + 0.23 * (1. - y))))
}

pub(crate) fn apply(img: &ImageF, lm: &[[f32; 2]], p: &Params) -> Option<ImageF> {
    if !active(p) || lm.len() < 468 { return None; }
    let amount = |k| clamp01(p.get_f32(k) * 0.01);
    let fill = amount("portrait_shadow");
    let matte = amount("portrait_shine");
    let teeth = amount("portrait_teeth");
    let eye = amount("portrait_eye_detail");
    let jaw = amount("portrait_jaw");
    let point = |n: usize| [lm[n][0] * img.w as f32, lm[n][1] * img.h as f32];
    let oval: Vec<_> = makeup::FACE_OVAL.iter().copied().map(point).collect();
    let lo = |axis: usize| oval.iter().map(|v| v[axis]).fold(f32::INFINITY, f32::min);
    let hi = |axis: usize| oval.iter().map(|v| v[axis]).fold(f32::NEG_INFINITY, f32::max);
    let width = hi(0) - lo(0);
    if width < 10. || hi(1) - lo(1) < 10. { return None; }
    let pad = width * if jaw > 0. { 0.34 } else { 0.04 };
    let x0 = (lo(0) - pad).max(0.) as usize;
    let y0 = (lo(1) - pad).max(0.) as usize;
    let w = img.w.min((hi(0) + pad).ceil() as usize).saturating_sub(x0);
    let h = img.h.min((hi(1) + pad).ceil() as usize).saturating_sub(y0);
    if w < 4 || h < 4 { return None; }
    let idx = |i: usize| (y0 + i / w) * img.w + x0 + i % w;
    let mask = |indices: &[usize]| {
        let points: Vec<_> = indices.iter().map(|&n| {
            let [x,y] = point(n);
            [x - x0 as f32, y - y0 as f32]
        }).collect();
        polygon_mask(w, h, &points, 0.)
    };
    let mut out = img.clone_par();
    let lighting = fill > 0. || matte > 0.;
    if lighting || eye > 0. {
        let mut eyes = mask(makeup::EYE_LEFT);
        for (a,b) in eyes.iter_mut().zip(mask(makeup::EYE_RIGHT)) { *a = a.max(b); }
        let lum: Vec<_> = (0..w*h).map(|i| luma(img.get(idx(i)))).collect();
        if lighting {
            let mut skin = mask(makeup::FACE_OVAL);
            for exclude in [makeup::BROW_LEFT, makeup::BROW_RIGHT, makeup::LIPS_OUTER] {
                for (a,b) in skin.iter_mut().zip(mask(exclude)) { *a *= 1. - b; }
            }
            let mut bins = [0usize; 256];
            for (i, s) in skin.iter_mut().enumerate() {
                *s *= 1. - eyes[i];
                if *s > 0. && lum[i] > 0.08 {
                    bins[(clamp01(lum[i]) * 255.) as usize] += 1;
                }
            }
            let count: usize = bins.iter().sum();
            if count > 0 {
                let mut cumulative = 0;
                let target = bins.iter().position(|n| {
                    cumulative += n;
                    cumulative * 100 >= count * 62
                }).unwrap_or(255) as f32 / 255.;
                let soft = blur_plane_mono(&skin, w, h, (width * 0.012).max(0.65));
                let base = blur_plane_mono(&lum, w, h, (width * 0.026).max(0.8));
                for i in 0..w*h {
                    if skin[i] == 0. { continue; }
                    let pixel = img.get(idx(i));
                    let low = (target - base[i]).clamp(0., 0.27);
                    let peak = (lum[i] - target - 0.035).clamp(0., 0.32);
                    let gate = smoothstep(0.11, 0.33, lum[i]) * (0.42 + 0.58 * skin_weight(pixel));
                    let delta = soft[i] * (fill * gate * low * 0.76 - matte * peak * 0.68);
                    // A luminance gain preserves chroma and leaves fine skin detail intact.
                    let gain = 1. + delta / lum[i].max(0.12);
                    out.set(idx(i), pixel.map(|v| clamp01(v * gain)));
                }
            }
        }
        if eye > 0. {
            let base = blur_plane_mono(&lum, w, h, (width * 0.008).max(0.7));
            let edge = blur_plane_mono(&eyes, w, h, (width * 0.006).max(0.5));
            for i in 0..w*h {
                if eyes[i] == 0. { continue; }
                let delta = ((lum[i] - base[i]) * 1.15).clamp(-0.1, 0.1) * edge[i] * eye;
                out.set(idx(i), img.get(idx(i)).map(|v| clamp01(v + delta)));
            }
        }
    }
    if teeth > 0. {
        let inner = mask(makeup::LIPS_INNER);
        let soft = blur_plane_mono(&inner, w, h, (width * 0.004).max(0.55));
        for (i, &v) in inner.iter().enumerate() {
            if v > 0. { out.set(idx(i), brighten_teeth(img.get(idx(i)), teeth * soft[i])); }
        }
    }
    if jaw > 0. {
        // Compress the tissue immediately below the chin along the face axis.
        // The mouth, chin tip and the far edge of the neck remain stationary.
        let [cx,cy] = point(152);
        let [tx,ty] = point(10);
        let size = (cx-tx).hypot(cy-ty).max(1.);
        let (dx,dy) = ((cx-tx)/size, (cy-ty)/size);
        for i in 0..w*h {
            let (x,y) = ((x0 + i%w) as f32, (y0 + i/w) as f32);
            let side = ((x-cx)*dy - (y-cy)*dx) / width;
            if side.abs() > 0.37 { continue; }
            let down = ((x-cx)*dx + (y-cy)*dy) / width + 1.05 * side * side;
            if !(0.0..0.29).contains(&down) { continue; }
            let k = (1. - smoothstep(0.12, 0.37, side.abs()))
                * smoothstep(0., 0.09, down) * (1. - smoothstep(0.09, 0.29, down));
            let shift = k * width * jaw * 0.064;
            let src = sample(img, x + shift*dx, y + shift*dy);
            let old = img.get(idx(i));
            let weight = skin_weight(old).min(skin_weight(src));
            if weight > 0. {
                out.set(idx(i), std::array::from_fn(|c| old[c] + (src[c] - old[c]) * weight));
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regional_lines_change_only_the_requested_zone() {
        let mut img=ImageF::new(200,200);
        for i in 0..img.n() {img.set(i,[0.8,0.63,0.52]);}
        let mut lm=vec![[0.5,0.5];478];
        for (i,&k) in makeup::FACE_OVAL.iter().enumerate() {
            let t=std::f32::consts::TAU*i as f32/makeup::FACE_OVAL.len() as f32;
            lm[k]=[0.5+0.43*t.sin(),0.5-0.46*t.cos()];
        }
        for (k,x,y) in [(33,50,76),(263,150,76),(168,100,70),(50,53,113),(280,147,113),(61,77,140),(291,123,140)] {
            lm[k]=[x as f32/200.,y as f32/200.];
        }
        let targets=[63*200+100,81*200+46,115*200+53,150*200+74];
        for i in targets { img.set(i,[0.74,0.57,0.46]); }
        for k in 0..4 {
            let mut amounts=[0.;4];
            amounts[k]=1.;
            let out=soften_lines(&img,&lm,amounts).unwrap();
            for (j,i) in targets.into_iter().enumerate() {
                assert_eq!(out.get(i)[0]>img.get(i)[0],j==k,"zone {k} at {j}");
            }
        }
    }

    #[test]
    fn teeth_reject_lips_and_dark_gaps() {
        for color in [[0.68, 0.19, 0.18], [0.14, 0.10, 0.08]] {
            assert_eq!(brighten_teeth(color, 1.), color);
        }
        let enamel = [0.8, 0.75, 0.6];
        let result = brighten_teeth(enamel, 1.);
        assert!(luma(result) > luma(enamel));
        assert!(result[0]-result[2] < enamel[0]-enamel[2]);
    }

    #[test]
    fn adaptive_lighting_is_local_preserves_features_and_defaults_off() {
        let mut img = ImageF::new(128,128);
        for i in 0..img.n() {
            img.set(i, match i % 128 {
                0..=46 => [0.46,0.31,0.25], 84.. => [0.96,0.93,0.88], _ => [0.74,0.59,0.51],
            });
        }
        let mut lm = vec![[0.5,0.5]; 478];
        let mut ellipse = |keys:&[usize], x:f32,y:f32,rx:f32,ry:f32| {
            for (i,&k) in keys.iter().enumerate() {
                let a = std::f32::consts::TAU * i as f32 / keys.len() as f32;
                lm[k] = [x+rx*a.sin(),y-ry*a.cos()];
            }
        };
        ellipse(makeup::FACE_OVAL,0.5,0.5,0.38,0.44);
        ellipse(makeup::EYE_LEFT,0.29,0.42,0.06,0.03);
        let mut p = Params::default();
        assert!(apply(&img,&lm,&p).is_none());
        p.set_f32("portrait_shadow",100.);
        p.set_f32("portrait_shine",100.);
        let out = apply(&img,&lm,&p).unwrap();
        let diff = |x,y| luma(out.get(128*y+x)) - luma(img.get(128*y+x));
        assert!(diff(35usize,73usize) > 0.02);
        assert!(diff(94,73) < -0.02);
        assert_eq!(diff(37,54),0.);
        assert_eq!(diff(3,64),0.);
        assert!(apply(&img,&[],&p).is_none());
    }
}

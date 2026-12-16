//! Fine retouching inside one detected face. Only rasterize each feature's
//! bounding rectangle; four eye/lip masks need not occupy four full-size planes.
use super::FaceEdit;
use crate::{
    color::smoothstep,
    image::{clamp01, ImageF},
    makeup::{polygon_mask, BROW_LEFT, BROW_RIGHT, EYE_LEFT, EYE_RIGHT, FACE_OVAL, LIPS_INNER, LIPS_OUTER},
    skin::{blur_plane_mono, luma, skin_weight},
};

// Adapted from PhotoCraft crates/algo/src/retouch.rs::sponge, f58d30c,
// MIT (see licenses/PhotoCraft-MIT.txt). The desaturate-only operation is a
// convex blend, so its result is in gamut for all normalized inputs.
fn desaturate(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    if amount <= 0. { return rgb; }
    let y = 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2];
    let gain = 1. - clamp01(amount);
    rgb.map(|v| y + (v - y) * gain)
}

struct Region {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    mask: Vec<f32>,
}

impl Region {
    fn new(points: &[[f32; 2]], ids: &[usize], w: usize, h: usize) -> Self {
        let mut poly: Vec<_> = ids.iter().map(|&n| points[n]).collect();
        let extent = |axis: usize, limit: usize| {
            let lo = poly.iter().map(|p| p[axis]).fold(f32::INFINITY, f32::min);
            let hi = poly.iter().map(|p| p[axis]).fold(f32::NEG_INFINITY, f32::max);
            let start = ((lo - 1.).floor() as usize).min(limit - 1);
            let end = ((hi + 2.).ceil() as usize).clamp(start + 1, limit);
            (start, end - start)
        };
        let (x, w) = extent(0, w);
        let (y, h) = extent(1, h);
        for p in &mut poly {
            p[0] -= x as f32;
            p[1] -= y as f32;
        }
        Self { x, y, w, h, mask: polygon_mask(w, h, &poly, 0.) }
    }

    fn index(&self, n: usize, stride: usize) -> usize {
        (self.y + n / self.w) * stride + self.x + n % self.w
    }

    fn exclude(&mut self, hole: &Self) {
        for (n, &weight) in hole.mask.iter().enumerate() {
            if weight == 0. { continue; }
            let x = hole.x + n % hole.w;
            let y = hole.y + n / hole.w;
            if (self.x..self.x+self.w).contains(&x) && (self.y..self.y+self.h).contains(&y) {
                self.mask[(y - self.y) * self.w + x - self.x] = 0.;
            }
        }
    }

    fn feather_inside(&mut self, sigma: f32) {
        let soft = blur_plane_mono(&self.mask, self.w, self.h, sigma.max(0.5));
        for (v, a) in self.mask.iter_mut().zip(soft) { *v *= a; }
    }
}

fn correct_teeth(rgb: [f32; 3], strength: f32) -> [f32; 3] {
    let [r,g,b] = rgb;
    let yellow = smoothstep(0.01, 0.14, r.min(g) - b);
    let enamel = smoothstep(0.34, 0.64, luma(rgb)) * (1. - smoothstep(0.07, 0.19, r - g));
    desaturate(rgb, strength * 0.88 * yellow * enamel)
}

// Only adjacent columns of light enamel may steer the lower tooth edge.
// A dark mouth, gum line or a wide gap must not be filled with white.
pub(super) fn enamel(img:&mut ImageF,points:&[[f32;2]],edit:&FaceEdit,guard:&impl Fn(usize)->f32) {
    let mut mouth=Region::new(points,LIPS_INNER,img.w,img.h);
    let (w,h)=(mouth.w,mouth.h);
    if w<10 || h<4 { return; }
    let src=img.crop(mouth.x,mouth.y,w,h);
    let detail=edit.teeth_detail.clamp(-100.,100.)*0.01;
    let even=clamp01(edit.teeth_even*0.01);
    mouth.feather_inside((w as f32*0.009).max(0.6));
    let mut edge=vec![None;w];
    let mut strength=vec![0.;w*h];
    let mut values=vec![0.;w*h];
    for (i,&alpha) in mouth.mask.iter().enumerate() {
        let rgb=src.get(i);
        values[i]=luma(rgb);
        let enamel=alpha*smoothstep(0.38,0.64,values[i])
            *(1.-smoothstep(0.065,0.16,rgb[0]-rgb[1]))
            *(1.-smoothstep(0.18,0.32,rgb[0]-rgb[2]));
        strength[i]=enamel;
        if enamel>0.54 { edge[i%w]=Some(i/w); }
    }
    if edge.iter().filter(|y|y.is_some()).count()<w/9 {return;}
    let soft=blur_plane_mono(&values,w,h,(w as f32*0.008).clamp(0.7,5.));
    let radius=(w/16).clamp(2,40);
    for x in 0..w {
        let Some(last)=edge[x] else {continue};
        let mut sum=0.;
        let mut count=0.;
        for &y in edge[x.saturating_sub(radius)..(x+radius+1).min(w)].iter().flatten() {
            if y.abs_diff(last)<=radius {
                sum+=y as f32;
                count+=1.;
            }
        }
        let shift=if count>=3. { (last as f32-sum/count).clamp(-2.5,2.5)*even } else {0.};
        for y in 0..h {
            let i=y*w+x;
            let j=mouth.index(i,img.w);
            let protected=guard(j);
            if protected<=0. || mouth.mask[i]<=0. {continue;}
            let old=src.get(i);
            let mut rgb=old;
            let near=1.-smoothstep(0.,radius as f32*0.85,y.abs_diff(last) as f32);
            if shift!=0. && near>0. {
                let sample_y=(y as f32+shift*near).clamp(0.,h as f32-1.);
                let donor=crate::liquify::sample(&src,x as f32,sample_y);
                let k=mouth.mask[i]*mouth.mask[sample_y.round() as usize*w+x]
                    *(1.-smoothstep(0.07,0.15,old[0]-old[1]))
                    *(1.-smoothstep(0.07,0.15,donor[0]-donor[1]));
                rgb=std::array::from_fn(|c|old[c]+k*(donor[c]-old[c]));
            }
            let delta=detail*strength[i]*(values[i]-soft[i]).clamp(-0.045,0.045)*0.82;
            if delta!=0. || old!=rgb {
                img.set(j,std::array::from_fn(|c|clamp01(old[c]+protected*(rgb[c]-old[c]+delta))));
            }
        }
    }
}

fn lips(img: &mut ImageF, area: &Region, amount: f32) {
    // Remove only narrow luminance variations. Normalized convolution excludes
    // teeth and skin even where the lip itself is thinner than the kernel.
    let sigma = (area.w as f32 * 0.014).max(0.8);
    let y: Vec<_> = area.mask.iter().enumerate().map(|(i, &a)| {
        a * luma(img.get(area.index(i, img.w)))
    }).collect();
    let sum = blur_plane_mono(&y, area.w, area.h, sigma);
    let weights = blur_plane_mono(&area.mask, area.w, area.h, sigma);
    for (n, &mask) in area.mask.iter().enumerate() {
        if mask == 0. || weights[n] <= 0.20 { continue; }
        let j = area.index(n, img.w);
        let p = img.get(j);
        let diff = sum[n] / weights[n] - luma(p);
        let keep_edge = 1. - smoothstep(0.11, 0.23, diff.abs());
        let delta = mask * amount * keep_edge * diff.clamp(-0.045, 0.085) * 0.85;
        img.set(j, p.map(|v| clamp01(v + delta)));
    }
}

fn eyes(img: &mut ImageF, points: &[[f32; 2]], area: &mut Region, edit: &FaceEdit, right: bool) {
    let clear=clamp01(edit.sclera_clear*0.01);
    let controls=if right && edit.eyes_unlinked {
        [edit.right_catchlight, edit.right_iris_light, edit.right_sclera_light]
    } else {
        [edit.catchlight, edit.iris_light, edit.sclera_light]
    };
    let [light,iris,white]=controls.map(|v| v.clamp(-100.,100.)*0.01);
    if clear==0. && light==0. && iris==0. && white==0. { return; }
    // Require a visible opening, not just a bounding box on a tilted lid.
    let span = area.w.saturating_sub(3) as f32;
    if points.len() < 478 || span < 5. || area.mask.iter().sum::<f32>() < span * span * 0.053 {
        return;
    }
    let mid = [area.x as f32 + area.w as f32 * 0.5, area.y as f32 + area.h as f32 * 0.5];
    let dist = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let id = if dist(points[468], mid) < dist(points[473], mid) { 468 } else { 473 };
    let centre = points[id];
    let radius = (1..=4).map(|i| dist(points[id+i], centre)).sum::<f32>() * 0.25;
    if !(0.065*span..0.35*span).contains(&radius) || dist(centre, mid) > span * 0.46 { return; }
    area.feather_inside(span * 0.021);
    let mut offset=[-0.29+edit.catchlight_x.clamp(-100.,100.)*0.008,
                    -0.30+edit.catchlight_y.clamp(-100.,100.)*0.008];
    let length=offset[0].hypot(offset[1]);
    if length>0.72 {offset=offset.map(|v| v*0.72/length);}
    let spot = [centre[0] + offset[0] * radius, centre[1] + offset[1] * radius];
    let sigma = (0.145 * radius).max(0.49);
    for (n, &edge) in area.mask.iter().enumerate() {
        if edge == 0. { continue; }
        let j = area.index(n, img.w);
        let p = [(j % img.w) as f32 + 0.5, (j / img.w) as f32 + 0.5];
        let mut rgb = img.get(j);
        let t = dist(p, centre) / radius;
        let tone = if t<1. {
            iris * (1. - smoothstep(0.82,1.,t)) * smoothstep(0.12,0.50,t)
        } else {
            white * smoothstep(1.,1.20,t) * smoothstep(0.15,0.46,luma(rgb))
        };
        if tone!=0. {
            rgb=rgb.map(|v|clamp01(v + 0.87*tone*edge*v*(1.-v)));
            img.set(j,rgb);
        }
        if t > 1. && clear > 0. {
            let red = rgb[0] - 0.5 * (rgb[1] + rgb[2]);
            let veins = smoothstep(0.012, 0.115, red) * smoothstep(0.25, 0.54, luma(rgb));
            let amount = clear * edge * smoothstep(1., 1.22, t) * veins;
            if amount > 0. { img.set(j, desaturate(rgb, 0.93 * amount)); }
        } else if t < 0.88 && light > 0. {
            let d = dist(p, spot) / sigma;
            let reflection = (-0.5 * d * d).exp() * edge * light * 0.86;
            img.set(j, rgb.map(|v| v + (1. - v) * reflection));
        }
    }
}

pub(super) fn apply(img: &mut ImageF, lm: &[[f32; 2]], edit: &FaceEdit) {
    let amount = |v: f32| clamp01(v * 0.01);
    let [red, lip, yellow, clear, light] = [
        edit.redness, edit.lip_texture, edit.teeth_yellow, edit.sclera_clear, edit.catchlight,
    ].map(amount);
    let eye_active=clear>0. || light>0. || edit.iris_light!=0. || edit.sclera_light!=0.
        || (edit.eyes_unlinked && (edit.right_catchlight>0. || edit.right_iris_light!=0. || edit.right_sclera_light!=0.));
    if (!eye_active && red + lip + yellow == 0.) || lm.len() < 468 || img.n() == 0 { return; }
    let (w, h) = (img.w, img.h);
    let points: Vec<_> = lm.iter().map(|p| [p[0] * w as f32, p[1] * h as f32]).collect();
    let region = |ids| Region::new(&points, ids, w, h);
    if red > 0. {
        let mut skin = region(FACE_OVAL);
        for hole in [BROW_LEFT, BROW_RIGHT, EYE_LEFT, EYE_RIGHT, LIPS_OUTER] {
            skin.exclude(&region(hole));
        }
        skin.feather_inside(skin.w as f32 * 0.012);
        for (n, &mask) in skin.mask.iter().enumerate() {
            if mask == 0. { continue; }
            let j = skin.index(n, w);
            let rgb = img.get(j);
            // Discount warm yellow illumination and the red in natural skin.
            let excess = (rgb[0] - rgb[1]) - 0.60 * (rgb[1] - rgb[2]).max(0.);
            let weight = mask * skin_weight(rgb) * smoothstep(0.055, 0.22, excess);
            if weight > 0. { img.set(j, desaturate(rgb, red * weight * 0.57)); }
        }
    }
    if lip > 0. || yellow > 0. {
        let mut mouth = region(LIPS_INNER);
        if lip > 0. {
            let mut area = region(LIPS_OUTER);
            area.exclude(&mouth);
            area.feather_inside(area.w as f32 * 0.008);
            lips(img, &area, lip);
        }
        if yellow > 0. {
            mouth.feather_inside(mouth.w as f32 * 0.007);
            for (n, &weight) in mouth.mask.iter().enumerate() {
                if weight == 0. { continue; }
                let j = mouth.index(n, w);
                img.set(j, correct_teeth(img.get(j), yellow * weight));
            }
        }
    }
    if eye_active {
        for (ids,right) in [(EYE_LEFT,false),(EYE_RIGHT,true)] {
            eyes(img, &points, &mut region(ids), edit, right);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 240;
    const H: usize = 192;

    fn mesh() -> Vec<[f32; 2]> {
        let mut lm = vec![[0.5,0.5];478];
        let mut ellipse = |ids: &[usize], x: f32, y: f32, rx: f32, ry: f32| {
            for (n,&id) in ids.iter().enumerate() {
                let t = std::f32::consts::TAU * n as f32 / ids.len() as f32;
                lm[id] = [(x + rx*t.cos()) / W as f32, (y + ry*t.sin()) / H as f32];
            }
        };
        ellipse(FACE_OVAL,120.,94.,96.,90.);
        ellipse(EYE_LEFT,80.,75.,24.,9.);
        ellipse(EYE_RIGHT,160.,75.,24.,9.);
        ellipse(LIPS_OUTER,120.,135.,36.,15.);
        ellipse(LIPS_INNER,120.,135.,22.,5.);
        ellipse(&[469,470,471,472],80.,75.,8.,8.);
        ellipse(&[474,475,476,477],160.,75.,8.,8.);
        lm[468]=[80./W as f32,75./H as f32];
        lm[473]=[160./W as f32,75./H as f32];
        lm
    }

    #[test]
    fn zero_strength_is_exact_and_structured_settings_survive_saved_projects() {
        let old: FaceEdit = serde_json::from_str(r#"{"bbox":[0.1,0.1,0.7,0.7]}"#).unwrap();
        assert!(!old.active());
        let mut img = ImageF::new(W,H);
        img.data.fill(0.42);
        let original = img.data.clone();
        apply(&mut img,&mesh(),&old);
        assert_eq!(original,img.data);
        let next = FaceEdit { redness:42., lip_texture:60., teeth_yellow:90.,
            sclera_clear:55., catchlight:30., ..old };
        assert!(next.active());
        let mut p=crate::project::Project::default();
        p.liquify.faces.push(next.clone());
        let json=serde_json::to_string(&p).unwrap();
        let loaded:crate::project::Project=serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.liquify.faces,vec![next]);
    }

    #[test]
    fn teeth_preserve_luminance_gums_and_tongue_and_lips_keep_their_outline() {
        let l = |p:[f32;3]| 0.299*p[0]+0.587*p[1]+0.114*p[2];
        for c in [[0.77,0.28,0.25], [0.18,0.14,0.12], [0.8;3]] {
            assert_eq!(correct_teeth(c,1.),c);
        }
        let enamel=[0.82,0.77,0.58];
        let white=correct_teeth(enamel,1.);
        assert!(white[2]>enamel[2] && (l(white)-l(enamel)).abs()<1e-6);
        let mut img=ImageF::new(W,H);
        img.data.fill(0.5);
        img.set(135*W+120,enamel);
        img.set(126*W+120,[0.42;3]);
        apply(&mut img,&mesh(),&FaceEdit { lip_texture:100., ..Default::default() });
        assert!(img.get(126*W+120)[0]>0.45);
        assert_eq!(img.get(135*W+120),enamel);
        assert_eq!(img.get(117*W+120),[0.5;3]);
        apply(&mut img,&mesh(),&FaceEdit { teeth_yellow:100., ..Default::default() });
        assert!(img.get(135*W+120)[2]>enamel[2]);
    }

    #[test]
    fn sclera_correction_keeps_iris_and_closed_eyes_unchanged() {
        let mut img=ImageF::new(W,H);
        let red=[0.77,0.59,0.59];
        for i in 0..img.n() { img.set(i,red); }
        let mut lm=mesh();
        for &idx in EYE_RIGHT { lm[idx][1]=75./H as f32; }
        let mut edit=FaceEdit { sclera_clear:100., ..Default::default() };
        apply(&mut img,&lm,&edit);
        assert_eq!(img.get(75*W+80),red);
        assert!(img.get(75*W+96)[0]<red[0]-0.04);
        assert_eq!(img.get(75*W+160),red);
        let before=img.get(75*W+96);
        edit.sclera_clear=0.;
        edit.catchlight=100.;
        apply(&mut img,&lm,&edit);
        assert!(img.get(72*W+77)[0]>red[0]+0.08);
        assert_eq!(img.get(75*W+96),before);
        assert_eq!(img.get(72*W+157),red);
    }

    #[test]
    fn unlinked_eye_brightness_and_catchlights_stay_on_the_requested_side() {
        let mut img=ImageF::new(W,H);
        img.data.fill(0.46);
        let lm=mesh();
        let edit=FaceEdit{eyes_unlinked:true,right_catchlight:86.,right_iris_light:50.,
            right_sclera_light:46.,catchlight_x:70.,..Default::default()};
        apply(&mut img,&lm,&edit);
        assert_eq!(img.get(75*W+80),[0.46;3]);
        assert_eq!(img.get(75*W+96),[0.46;3]);
        assert!(img.get(75*W+177)[0]>0.49);
        assert!(img.get(75*W+165)[0]>0.49);
        assert!(img.get(72*W+162)[0]>img.get(72*W+157)[0]);
        assert_eq!(img.get(40*W+160),[0.46;3]);
    }

    #[test]
    fn skin_redness_is_local_and_protects_eyes_and_lips() {
        let mut img=ImageF::new(W,H);
        let skin=[0.78,0.56,0.52];
        for i in 0..img.n() { img.set(i,skin); }
        apply(&mut img,&mesh(),&FaceEdit { redness:100., ..Default::default() });
        assert!(img.get(105*W+84)[0]<skin[0]-0.03);
        for i in [75*W+80, 135*W+120, 100*W+230] { assert_eq!(img.get(i),skin); }
    }
}

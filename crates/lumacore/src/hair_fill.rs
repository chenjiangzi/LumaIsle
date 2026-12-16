//! Conservative dark-hair parting repair. Find a narrow, continuous light
//! streak between two dark flanks above the face. Avoid filling a silhouette
//! against the sky, the forehead itself or an entire area of sparse hair.
use crate::{
    image::{minmax_plane, upscale_plane, ImageF},
    liquify::sample,
    makeup::{polygon_mask, FACE_OVAL},
    skin::{blur_plane_mono, luma},
};

pub(crate) fn fill(img: &ImageF, lm: &[[f32;2]], strength: f32) -> Result<Option<ImageF>,String> {
    if strength <= 0. || img.w == 0 || img.h == 0 || lm.len() < 468 {
        return Ok(None);
    }
    let small = img.fit_within(640);
    let Some(selection) = parting(&small, lm) else { return Ok(None) };
    let mut mask = upscale_plane(&selection, small.w, small.h, img.w, img.h);
    let amount = (strength / 100.).clamp(0.,1.);
    for a in &mut mask { *a *= amount; }
    crate::repair::inpaint(img, &mask).map(Some)
}

fn parting(img: &ImageF, lm: &[[f32;2]]) -> Option<Vec<f32>> {
    let (w,h) = (img.w, img.h);
    let pixel = |i: usize| [lm[i][0] * w as f32, lm[i][1] * h as f32];
    let [fx,fy] = pixel(10);
    let [cx,cy] = pixel(152);
    let size = (fx-cx).hypot(fy-cy);
    if !size.is_finite() || size < 48. || size > w.max(h) as f32 * 1.5 { return None; }
    let (ux,uy) = ((fx-cx)/size,(fy-cy)/size);
    let face = polygon_mask(w,h,&FACE_OVAL.iter().copied().map(pixel).collect::<Vec<_>>(),0.);
    let head = |x:f32,y:f32| {
        let (dx,dy) = ((x-fx)/size,(y-fy)/size);
        (dx*uy-dy*ux, dx*ux+dy*uy)
    };
    let inside = |x:f32,y:f32| x>=0. && y>=0. && x<w as f32-1. && y<h as f32-1.;
    let mut seeds = vec![0.; w*h];
    for i in 0..w*h {
        let (x,y) = ((i%w) as f32,(i/w) as f32);
        let (side,up) = head(x,y);
        if face[i] > 0. || side.abs() > 0.29 || !(0.035..0.42).contains(&up) { continue; }
        let rgb = img.get(i);
        let center = luma(rgb);
        if !(0.19..0.83).contains(&center) || rgb[0]+0.035 < rgb[2] || rgb[0] < rgb[1]-0.02 { continue; }
        let supported = [-1.,1.].iter().all(|sign| {
            let mut sum = 0.;
            for step in [0.048, 0.065, 0.082] {
                let d = sign*step*size;
                let (sx,sy) = (x+d*uy,y-d*ux);
                if !inside(sx,sy) { return false; }
                sum += luma(sample(img,sx,sy));
            }
            let mean = sum/3.;
            mean < 0.38 && center > mean+0.058
        });
        if supported { seeds[i]=1.; }
    }
    if !seeds.contains(&1.) { return None; }

    // Join short breaks in a parting, then keep only the strongest elongated
    // component. A dark cap above its tip rejects open background between tufts.
    let mut connected = minmax_plane(&seeds,w,h,(0.005*size).round().max(1.) as usize,true);
    let mut best = Vec::new();
    for first in 0..w*h {
        if connected[first] == 0. { continue; }
        connected[first]=0.;
        let mut stack = vec![first];
        let mut component = Vec::new();
        let (mut left,mut right,mut bottom,mut top) = (1f32,-1f32,1f32,-1f32);
        let mut tip = (0.,0.);
        while let Some(i) = stack.pop() {
            let (x,y) = (i%w,i/w);
            if seeds[i]>0. {
                component.push(i);
                let (side,up) = head(x as f32,y as f32);
                left=left.min(side);
                right=right.max(side);
                bottom=bottom.min(up);
                if up>top { top=up; tip=(x as f32,y as f32); }
            }
            for row in y.saturating_sub(1)..=(y+1).min(h-1) {
                for col in x.saturating_sub(1)..=(x+1).min(w-1) {
                    let id = row*w+col;
                    if connected[id]>0. { connected[id]=0.; stack.push(id); }
                }
            }
        }
        let height=top-bottom;
        if component.len() <= best.len() || component.len()<5 || height < 0.04
            || height>0.34 || right-left > 0.16 || right-left > height*1.35
            || bottom>0.19 || component.len() as f32 > size*size*0.023 { continue; }
        let (x,y) = (tip.0+ux*size*0.022,tip.1+uy*size*0.022);
        if inside(x,y) && luma(sample(img,x,y)) < 0.38 { best=component; }
    }
    if best.is_empty() { return None; }
    seeds.fill(0.);
    for i in best { seeds[i]=1.; }
    let expanded=minmax_plane(&seeds,w,h,(size*0.008).ceil() as usize,true);
    let mut mask=blur_plane_mono(&expanded,w,h,(size*0.005).max(0.65));
    for (i,a) in mask.iter_mut().enumerate() {
        if face[i]>0. || *a<0.015 { *a=0.; }
    }
    Some(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (ImageF, Vec<[f32;2]>) {
        let mut img=ImageF::new(200,240);
        img.data.fill(0.12);
        let mut lm=vec![[0.5,0.6];478];
        for (j,&id) in FACE_OVAL.iter().enumerate() {
            let t=j as f32 * std::f32::consts::TAU/FACE_OVAL.len() as f32;
            lm[id]=[0.5+0.25*t.sin(),0.6-0.3*t.cos()];
        }
        (img,lm)
    }

    #[test]
    fn narrow_parting_excludes_face_and_keeps_soft_edges() {
        let (mut img,lm)=fixture();
        for y in 34..65 { for x in 98..103 { img.set(y*200+x,[0.52,0.42,0.35]); } }
        let mask=parting(&img,&lm).unwrap();
        assert!(mask[50*200+100]>0.9);
        assert!(mask.iter().any(|&v| v>0.1 && v<0.8));
        assert!(mask[72*200..].iter().all(|&v| v==0.));
        assert!(fill(&img,&lm,0.).unwrap().is_none());
    }

    #[test]
    fn skips_uniform_hair_bright_background_and_broad_or_open_gaps() {
        let (mut img,lm)=fixture();
        assert!(fill(&img,&lm,100.).unwrap().is_none());
        for y in 0..66 { for x in 98..103 { img.set(y*200+x,[0.56;3]); } }
        assert!(parting(&img,&lm).is_none());
        for y in 32..72 { for x in 78..123 { img.set(y*200+x,[0.56;3]); } }
        assert!(parting(&img,&lm).is_none());
        img.data.fill(0.91);
        assert!(parting(&img,&lm).is_none());
    }
}

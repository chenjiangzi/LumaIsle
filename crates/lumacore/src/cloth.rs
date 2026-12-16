//! Group 1 garment retouch. Segmentation, local illumination and the full-size
//! detail/spot pass are independent so unused sliders require no extra filters.
use rayon::prelude::*;

use crate::{
    color::smoothstep,
    image::{clamp01, gaussian, ImageF},
    liquify::sample,
    params::Params,
};

pub(crate) fn apply(img: &ImageF, params: &Params) -> Result<Option<ImageF>, String> {
    let amounts = ["cloth_blemish_remove", "cloth_smooth", "cloth_detail", "cloth_wrinkle_remove"]
        .map(|key| clamp01(params.get_f32(key) * 0.01));
    let shape = ["cloth_edge_smooth", "cloth_large_fold", "cloth_prop_protect"]
        .map(|key| clamp01(params.get_f32(key) * 0.01));
    if (amounts == [0.; 4] && shape[0] == 0. && shape[1] == 0.) || img.w == 0 || img.h == 0 {
        return Ok(None);
    }
    let mask = crate::local::clothing_mask(img)?;
    let faces=if shape[0]>0. || shape[1]>0. {
        let detector=crate::face::default_model().ok_or("衣服轮廓保护缺少 yunet.onnx")?;
        crate::face::detect_faces(&img.fit_within(1100),&detector)?
            .into_iter().map(|face|face.bbox).collect::<Vec<_>>()
    } else {Vec::new()};
    Ok(Some(render(img, amounts, mask, shape, &faces)))
}

#[inline]
fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Subtract only the mid-scale luminance band. Normalizing each blur by the
/// garment coverage keeps nearby bright sky and skin out of the lighting guide.
fn lighting(img: &ImageF, mask: &(impl Fn(f32, f32) -> f32 + Sync)) -> ImageF {
    let mut guide = img.fit_within(896);
    let (w, h) = (guide.w, guide.h);
    let (sx, sy) = (img.w as f32 / w as f32, img.h as f32 / h as f32);
    guide.par_px_mut().enumerate().for_each(|(i, p)| {
        let m = mask((i % w) as f32 * sx + sx * 0.5, (i / w) as f32 * sy + sy * 0.5);
        let y = luma([p[0], p[1], p[2]]);
        p.copy_from_slice(&[m * y, m, m * y * y]);
    });
    let long = w.max(h) as f32;
    let mut fine = gaussian(&guide, (long * 0.0015).max(0.6));
    let broad = gaussian(&guide, (long * 0.014).max(2.5));
    fine.par_px_mut().enumerate().for_each(|(i, p)| {
        let [sum, weight, square] = broad.get(i);
        let mean = sum / weight.max(0.001);
        let variance = (square / weight.max(0.001) - mean * mean).max(0.);
        let protect_print = 1. - smoothstep(0.008, 0.032, variance);
        p[0] = (mean - p[0] / p[1].max(0.001)).clamp(-0.10, 0.10)
            * protect_print * smoothstep(0.2, 0.7, weight);
    });
    fine
}

const RING: [(isize, isize); 8] = [
    (-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (1, -1), (-1, 1),
];

/// Build one bounded field for changes in the silhouette (dx,dy) and broad
/// folds (luma). Neither path blurs the full-resolution fabric texture.
fn garment_field(img: &ImageF, mask: &(impl Fn(f32,f32)->f32 + Sync),
                 [edge,fold,protect]: [f32;3]) -> ImageF {
    let photo=img.fit_within(896);
    let (w,h)=(photo.w,photo.h);
    let (sx,sy)=(img.w as f32/w as f32,img.h as f32/h as f32);
    let length=w.max(h) as f32;
    let mut field=ImageF::new(w,h);
    field.par_px_mut().enumerate().for_each(|(i,p)|{
        let m=mask((i%w) as f32*sx+sx*0.5,(i/w) as f32*sy+sy*0.5);
        let y=luma(photo.get(i));
        p.copy_from_slice(&[m,m*y,m*y*y]);
    });
    let near=gaussian(&field,(length*0.0023).max(0.85));
    let sigma=(length*0.016).max(3.);
    let border=if edge>0. {
        let broad=gaussian(&field,sigma);
        let mut offsets=ImageF::new(w,h);
        offsets.par_px_mut().enumerate().for_each(|(i,p)|{
            let (x,y)=((i%w) as f32,(i/w) as f32);
            let m=near.get(i)[0];
            if !(0.30..0.70).contains(&m) { return; }
            let gradient=|a:&ImageF| {
                [(sample(a,x+1.,y)[0]-sample(a,x-1.,y)[0])*0.5,
                 (sample(a,x,y+1.)[0]-sample(a,x,y-1.)[0])*0.5]
            };
            let [dx,dy]=gradient(&near);
            let norm=dx.hypot(dy);
            if norm<0.025 { return; }
            let [nx,ny]=[dx/norm,dy/norm];
            let [bx,by]=gradient(&broad);
            let slope=bx*nx+by*ny;
            // Locate both half-coverage contours along the same normal.
            // On a straight boundary their position is unchanged regardless
            // of feather width. Do not pull across thin straps or holes.
            let confidence=smoothstep(0.10,0.27,slope*sigma);
            if confidence<=0. { return; }
            let delta=(broad.get(i)[0]-0.5)-(m-0.5)*slope/norm;
            let shift=(delta/slope).clamp(-0.34*sigma,0.34*sigma);
            let mut k=confidence*(1.-smoothstep(0.04,0.20,(m-0.5).abs()));
            if protect>0. {
                // A clean silhouette has little variation along its tangent.
                // A crossing hand, prop or seam introduces a second edge.
                let mut risk=0f32;
                for s in [-0.60,0.60] {
                    let (u,v)=(x+s*sigma*nx,y+s*sigma*ny);
                    let a=sample(&photo,u-0.55*sigma*ny,v+0.55*sigma*nx);
                    let b=sample(&photo,u+0.55*sigma*ny,v-0.55*sigma*nx);
                    let contrast=(0..3).map(|c|(a[c]-b[c]).abs()).fold(0.,f32::max);
                    risk=risk.max(smoothstep(0.045,0.21,contrast))
                        .max(crate::skin::skin_weight(a)).max(crate::skin::skin_weight(b));
                }
                k*=1.-protect*risk;
            }
            p.copy_from_slice(&[shift*nx*k,shift*ny*k,confidence]);
        });
        Some(gaussian(&offsets,(sigma*0.45).max(1.25)))
    } else { None };
    let folds=(fold>0.).then(||gaussian(&field,(length*0.006).max(1.)));
    field.par_px_mut().enumerate().for_each(|(i,p)|{
        let (x,y)=((i%w) as f32,(i/w) as f32);
        let m=p[0];
        p.fill(0.);
        let [alpha,sum,sq]=near.get(i);
        if alpha<0.02 || m<0.02 {return;}
        let mean=sum/alpha;
        let variance=(sq/alpha-mean*mean).max(0.);
        let risk=if protect>0. {crate::skin::skin_weight(photo.get(i)).max(smoothstep(0.002,0.016,variance))} else {0.};
        let keep=1.-protect*risk;
        if let Some(g)=&border {
            let [a,b,n]=g.get(i);
            let k=edge*keep*smoothstep(0.02,0.19,m)*smoothstep(0.003,0.042,n)/n.max(0.01);
            p[0]=sx*a*k;
            p[1]=sy*b*k;
        }
        if let Some(g)=&folds {
            if m<=0.62 || alpha<0.6 {return;}
            let [a,sum,_]=g.get(i);
            if a<0.6 {return;}
            let base=sum/a;
            let mut delta=0f32;
            // Only attenuate a ridge or a valley supported by fabric on both
            // sides. A monotonic gradient or a single colour edge is retained.
            for (dx,dy) in [(1.,0.),(0.,1.),(0.707,0.707),(0.707,-0.707)] {
                for r in [1.8*sigma,3.6*sigma] {
                    let l=sample(g,x-dx*r,y-dy*r);
                    let r=sample(g,x+dx*r,y+dy*r);
                    if l[0].min(r[0])<0.72 {continue;}
                    let (a,b)=(l[1]/l[0]-base,r[1]/r[0]-base);
                    if a*b<=0. {continue;}
                    let k=a.abs().min(b.abs())*(1.-smoothstep(0.05,0.20,(a-b).abs()));
                    if k>delta.abs() {delta=k.copysign(a);}
                }
            }
            p[2]=fold*keep*smoothstep(0.62,0.94,m)*(1.-smoothstep(0.009,0.032,variance))
                *smoothstep(0.008,0.048,delta.abs())*(1.-smoothstep(0.22,0.40,delta.abs()))
                *delta.clamp(-0.10,0.14)*0.73;
        }
    });
    field
}

fn face_guard(faces:&[[f32;4]], x:f32, y:f32) -> f32 {
    let mut keep=1f32;
    for &[left,top,width,height] in faces {
        let u=((x-left)/width.max(1e-5)-0.5).abs();
        let v=((y-top)/height.max(1e-5)-0.5).abs();
        keep=keep.min(smoothstep(0.59,0.68,u.max(v)));
    }
    keep
}

fn render(img: &ImageF, [spots, smooth, detail, level]: [f32; 4],
          mask: impl Fn(f32, f32) -> f32 + Sync, shape:[f32;3], faces:&[[f32;4]]) -> ImageF {
    let coverage = |x, y| smoothstep(0.48, 0.88, mask(x, y));
    let guide = (level > 0.).then(|| lighting(img, &coverage));
    let field = (shape[0]>0. || shape[1]>0.).then(||garment_field(img,&mask,shape));
    let long = img.w.max(img.h) as f32;
    let fine = (long * 0.00055).round().clamp(1., 4.) as isize;
    let wide = (long * 0.0028).round().clamp(2., 24.) as isize;
    let mut out = img.clone_par();
    out.par_rows_mut().enumerate().for_each(|(y, row)| {
        for (x, dst) in row.chunks_exact_mut(3).enumerate() {
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let m=mask(cx,cy);
            if m<=0.20 {continue;}
            let alpha = smoothstep(0.48,0.88,m);
            let mut old = [dst[0], dst[1], dst[2]];
            let (mut x,mut y)=(x,y);
            let mut lift=0.;
            if let Some(g)=&field {
                let safe=face_guard(faces,cx/img.w as f32,cy/img.h as f32);
                if safe<=0. {continue;}
                let [dx,dy,delta]=sample(g,cx*g.w as f32/img.w as f32-0.5,cy*g.h as f32/img.h as f32-0.5);
                let k=safe*smoothstep(0.20,0.48,m)*(1.-shape[2]*crate::skin::skin_weight(old));
                if k>0. && dx.abs()+dy.abs()>0.01 {
                    let (u,v)=(x as f32+dx*k,y as f32+dy*k);
                    let donor=sample(img,u,v);
                    let keep=(1.-shape[2]*crate::skin::skin_weight(donor))
                        *face_guard(faces,(u+0.5)/img.w as f32,(v+0.5)/img.h as f32);
                    old=std::array::from_fn(|c|old[c]+keep*(donor[c]-old[c]));
                    dst.copy_from_slice(&old);
                    x=(u.round() as usize).min(img.w-1);
                    y=(v.round() as usize).min(img.h-1);
                }
                lift=delta*k;
            }
            if alpha <= 0. { continue; }
            let mut rgb = old;
            let neighbour = |dx: isize, dy: isize, radius: isize| {
                let u = x.saturating_add_signed(dx * radius).min(img.w - 1);
                let v = y.saturating_add_signed(dy * radius).min(img.h - 1);
                img.get(v * img.w + u)
            };
            if smooth > 0. || detail > 0. {
                let mut sum = [0.; 3];
                let mut weight = 1.;
                for (dx, dy) in RING {
                    let p = neighbour(dx, dy, fine);
                    let diff = [p[0] - old[0], p[1] - old[1], p[2] - old[2]];
                    let distance = diff[0].abs().max(diff[1].abs()).max(diff[2].abs());
                    let w = 1. - smoothstep(0.045, 0.18, distance);
                    for c in 0..3 { sum[c] += w * diff[c]; }
                    weight += w;
                }
                let texture = luma(sum) / weight;
                for c in 0..3 {
                    rgb[c] += smooth * 0.88 * sum[c] / weight - detail * 0.72 * texture;
                }
            }
            if spots > 0. {
                // A small isolated spot has a consistent ring around it. A seam,
                // lettering or a colour boundary usually crosses the ring.
                let mut mean = [0.; 3];
                let mut lo = [f32::INFINITY; 3];
                let mut hi = [f32::NEG_INFINITY; 3];
                for (dx, dy) in RING {
                    let p = neighbour(dx, dy, wide);
                    for c in 0..3 {
                        mean[c] += p[c] * 0.125;
                        lo[c] = lo[c].min(p[c]);
                        hi[c] = hi[c].max(p[c]);
                    }
                }
                let mut contrast = 0f32;
                let mut spread = 0f32;
                for c in 0..3 {
                    contrast = contrast.max((old[c] - mean[c]).abs());
                    spread = spread.max(hi[c] - lo[c]);
                }
                let amount = spots * smoothstep(0.035, 0.12, contrast - spread * 0.55)
                    * (1. - smoothstep(0.045, 0.15, spread));
                for c in 0..3 { rgb[c] += amount * (mean[c] - rgb[c]); }
            }
            if let Some(g) = &guide {
                let dx = cx * g.w as f32 / img.w as f32 - 0.5;
                let dy = cy * g.h as f32 / img.h as f32 - 0.5;
                let delta = level * 0.72 * sample(g, dx, dy)[0];
                for v in &mut rgb { *v += delta; }
            }
            if lift!=0. {for v in &mut rgb {*v+=lift;}}
            for c in 0..3 {
                dst[c] = old[c] + alpha * (clamp01(rgb[c]) - old[c]);
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_sliders_skip_model_and_preserve_input() {
        assert!(apply(&ImageF::new(10, 10), &Params::original()).unwrap().is_none());
        let mut p=Params::original();
        p.set_f32("cloth_prop_protect",100.);
        assert!(apply(&ImageF::new(10,10),&p).unwrap().is_none());
    }

    #[test]
    fn broad_fold_preserves_flat_fabric_and_outside_pixels() {
        let mut img=ImageF::new(320,160);
        img.data.fill(0.58);
        for y in 0..img.h {
            for x in [70,160] {
                for u in x-5..=x+5 { img.set(y*img.w+u,[0.43;3]); }
            }
        }
        let out=render(&img,[0.;4],|x,_|if x<105.{0.}else{1.},[0.,1.,0.],&[]);
        let row=80*img.w;
        assert!(out.get(row+160)[0]>0.47);
        assert_eq!(out.get(row+70),img.get(row+70));
        assert_eq!(out.get(row+240),img.get(row+240));
        let texture=render(&img,[0.2,0.5,0.1,0.6],|_,_|1.,[0.;3],&[]);
        let guarded=render(&img,[0.2,0.5,0.1,0.6],|_,_|1.,[0.,0.,1.],&[]);
        assert_eq!(texture.data,guarded.data);
    }

    #[test]
    fn edge_flow_recedes_on_a_bulge_and_protects_a_crossing_hand() {
        let mut img=ImageF::new(320,160);
        let boundary=|y:f32|120.-3.*(-((y-80.)/3.).powi(2)).exp();
        let mask=|x:f32,y:f32|smoothstep(-2.,2.,x-boundary(y));
        for i in 0..img.n() {
            let k=mask((i%320) as f32+0.5,(i/320) as f32+0.5);
            img.set(i,[0.13+0.66*k;3]);
        }
        let out=render(&img,[0.;4],mask,[1.,0.,0.],&[]);
        let x=80*320+117;
        assert!(out.get(x)[0]<img.get(x)[0]-0.01);
        assert_eq!(out.get(x-10),img.get(x-10));
        assert_eq!(out.get(x+40),img.get(x+40));
        let by_face=render(&img,[0.;4],mask,[1.,0.,0.],&[[0.35,0.46,0.04,0.08]]);
        assert_eq!(by_face.get(x),img.get(x));
        img.set(x,[0.78,0.6,0.49]);
        let protected=render(&img,[0.;4],mask,[1.,0.,1.],&[]);
        assert_eq!(protected.get(x),img.get(x));
    }

    #[test]
    fn independent_controls_protect_background_and_seams() {
        let mut img = ImageF::new(80, 40);
        img.data.fill(0.5);
        let i = img.w * 20;
        img.set(i + 9, [0.15, 0.1, 0.2]);
        img.set(i + 31, [0.545; 3]);
        img.set(i + 71, [0.14; 3]);
        for y in 0..img.h {
            img.set(y * img.w + 20, [0.1; 3]);
            for x in 45..48 { img.set(y * img.w + x, [0.41; 3]); }
        }
        for n in 0..4 {
            let mut values = [0.; 4];
            values[n] = 1.;
            let out = render(&img, values, |x, _| if x < 60. { 1. } else { 0.3 }, [0.;3], &[]);
            for y in 0..img.h {
                assert_eq!(&out.row(y)[180..], &img.row(y)[180..]);
            }
            match n {
                0 => {
                    assert!((out.get(i + 9)[0] - 0.5).abs() < 1e-5);
                    assert_eq!(out.get(i + 20), img.get(i + 20));
                }
                1 => assert!(out.get(i + 31)[0] < 0.53),
                2 => assert!(out.get(i + 31)[0] > 0.56),
                _ => assert!(out.get(i + 46)[0] > 0.43),
            }
        }
    }
}

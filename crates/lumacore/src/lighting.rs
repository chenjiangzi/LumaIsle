//! Photographic light and atmosphere controls. Direction, lamp colour and
//! Retinex/Lambert shading adapted from PhotoCraft crates/algo/src/relight.rs.
//! Copyright (c) 2026 ArtCraft Team and the PhotoCraft contributors.
//! MIT license in ../licenses/PhotoCraft-MIT.txt, source f58d30c04719237d61e2cfd0c93938de957e1221.
//! Operate on a bounded illumination field; keep original resolution for RGB.
use rayon::prelude::*;
use crate::{color::smoothstep, image::{clamp01, ImageF}, params::Params, skin::blur_plane_mono};

pub mod defog;
mod face;
#[cfg(test)]
#[path = "lighting/tests.rs"]
mod region_tests;
mod zones;
pub mod review;
pub use zones::LightProfile;

pub const FACE_KEYS: &[&str] = &["face_light_strength", "face_light_angle", "face_light_warmth", "face_light_softness", "face_light_forehead", "face_light_orbit", "face_light_nose", "face_light_cheek", "face_light_chin", "face_light_eye"];
pub const SPLIT_KEYS: &[&str] = &["subject_light_strength", "subject_light_warmth", "background_light_strength", "background_light_warmth", "subject_background_feather", "light_balance"];
pub const MATCH_KEYS: &[&str] = &["light_match_strength", "light_match_warmth", "light_match_direction", "light_match_regions"];
pub const KEYS: &[&str]=&[
    "light_strength","light_angle","light_elevation","light_warmth","light_softness",
    "light_glow","light_glow_radius","light_glow_threshold","light_clarity","light_dehaze","light_vignette",
    "light_recover","light_defog",
];

pub fn is_control(key: &str) -> bool {
    [KEYS, FACE_KEYS, SPLIT_KEYS, MATCH_KEYS].iter().any(|keys| keys.contains(&key))
}

pub fn active(p: &Params) -> bool {
    p.light_defog>0. || legacy(p) || face::active(p) || zones::active(p)
}

/// Single stage for the interactive cache, full exports and batch processing.
/// No optional model is opened until the corresponding effect is enabled.
pub(crate) fn apply_all(img: &mut ImageF, p: &Params, mesh: Option<&std::path::Path>,
    matte: Option<&std::path::Path>, nose: Option<[f32; 2]>, reference: Option<&ImageF>
) -> Result<(), String> {
    if img.n()==0 {return Ok(());}
    defog::apply(img,p.light_defog);
    apply(img,p);
    if zones::active(p) { zones::apply(img,p,matte,reference)?; }
    if face::active(p) { face::apply(img,p,mesh,nose)?; }
    Ok(())
}

fn legacy(p: &Params) -> bool {
    p.light_strength>0. || p.light_glow>0. || p.light_clarity!=0. || p.light_dehaze!=0. || p.light_vignette!=0.
}

/// Infinite-light direction: 0° from the right, 90° from above (image space, y down).
fn light_dir(angle: f32, elevation: f32) -> [f32; 3] {
    let (s, co) = angle.to_radians().sin_cos();
    let e = elevation.clamp(0.0, 90.0).to_radians();
    norm3([co * e.cos(), -s * e.cos(), e.sin()])
}

fn norm3(v: [f32; 3]) -> [f32; 3] {
    let m = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if !m.is_finite() || m < 1e-9 { [0.0, 0.0, 1.0] } else { [v[0] / m, v[1] / m, v[2] / m] }
}

fn light_color(warmth: f32) -> [f32; 3] {
    let w = warmth.clamp(-100.0, 100.0) / 100.0;
    if w >= 0.0 {
        [1.0 + 0.15 * w, 1.0 - 0.05 * w, 1.0 - 0.25 * w]
    } else {
        let t = -w;
        [1.0 - 0.20 * t, 1.0 - 0.10 * t, 1.0 + 0.15 * t]
    }
}

struct Map {
    values: Vec<f32>,
    w: usize,
    h: usize,
}

impl Map {
    #[inline]
    fn at(&self, x: f32, y: f32) -> f32 {
        let x=x.clamp(0., (self.w-1) as f32);
        let y=y.clamp(0., (self.h-1) as f32);
        let (i,j)=(x as usize,y as usize);
        let (fx,fy)=(x-i as f32,y-j as f32);
        let line=|r:usize| {
            let a=self.values[r*self.w+i];
            a+fx*(self.values[r*self.w+(i+1).min(self.w-1)]-a)
        };
        let top=line(j);
        top+fy*(line((j+1).min(self.h-1))-top)
    }
}

pub(crate) fn apply(img:&mut ImageF, p:&Params) {
    if !legacy(p) || img.n()==0 {return;}
    let mix=clamp01(p.light_strength/100.);
    let glow=clamp01(p.light_glow/100.);
    let clarity=p.light_clarity.clamp(-100.,100.)/100.;
    let haze=p.light_dehaze.clamp(-100.,100.)/100.;
    let vignette=p.light_vignette.clamp(-100.,100.)/100.;
    let work=img.fit_within(1440);
    let (w,h)=(work.w,work.h);
    let unit=w.min(h) as f32;
    let lum=work.luma([0.2126,0.7152,0.0722]);
    let blur=|plane:&[f32],sigma:f32|Map{values:blur_plane_mono(plane,w,h,sigma.max(0.6)),w,h};
    let lamp=light_color(p.light_warmth);
    let dir=light_dir(p.light_angle,p.light_elevation);
    let field=(mix>0.).then(|| {
        let sigma=(unit*p.light_softness.clamp(1.,100.)*0.0008).clamp(2.,96.);
        let smooth=blur(&lum,sigma);
        let step=(sigma.round() as usize).clamp(1,32);
        let mut shading=vec![0.;w*h];
        shading.par_chunks_mut(w).enumerate().for_each(|(y,row)|{
            for (x,v) in row.iter_mut().enumerate() {
                let at=|u:usize,t:usize| smooth.values[t.min(h-1)*w+u.min(w-1)];
                let nx=2.*(at(x.saturating_sub(step),y)-at(x+step,y));
                let ny=2.*(at(x,y.saturating_sub(step))-at(x,y+step));
                let normal=norm3([nx,ny,1.]);
                let ndl=(normal[0]*dir[0]+normal[1]*dir[1]+normal[2]*dir[2]).max(0.);
                // Limit gain in deep shadows and avoid turning a flat field grey.
                let s0=at(x,y).max(0.04);
                let shade=(0.20+0.53*ndl).clamp(s0*0.60,s0*1.8);
                *v=shade/s0;
            }
        });
        Map{values:shading,w,h}
    });
    let bloom=(glow>0.).then(|| {
        let cutoff=p.light_glow_threshold.clamp(0.,98.)/100.;
        let bright:Vec<_>=lum.iter().map(|&v| smoothstep(cutoff,1.,v)*v).collect();
        blur(&bright,unit*p.light_glow_radius.clamp(1.,100.)*0.00065)
    });
    let local=(clarity!=0.).then(|| blur(&lum,unit*0.011));
    let air=(haze!=0.).then(|| {
        let low:Vec<f32>=work.par_px().map(|c|c[0].min(c[1]).min(c[2])).collect();
        let dark=crate::image::minmax_plane(&low,w,h,((unit*0.012) as usize).clamp(1,18),false);
        blur(&dark,unit*0.023)
    });
    let (iw,ih)=(img.w as f32,img.h as f32);
    img.par_rows_mut().enumerate().for_each(|(j,row)| {
        let v=(j as f32+0.5)/ih;
        let y=v*h as f32-0.5;
        for (i,c) in row.chunks_exact_mut(3).enumerate() {
            let u=(i as f32+0.5)/iw;
            let x=u*w as f32-0.5;
            let l=0.2126*c[0]+0.7152*c[1]+0.0722*c[2];
            let light=field.as_ref().map_or(1.,|f|f.at(x,y));
            let halo=bloom.as_ref().map_or(0.,|f|glow*f.at(x,y)*0.85);
            let contrast=local.as_ref().map_or(0.,|f| {
                let d=(l-f.at(x,y)).clamp(-0.14,0.14);
                clarity*d*4.*l*(1.-l)
            });
            let fog=air.as_ref().map_or(0.,|f|haze*f.at(x,y).clamp(0.,0.8)*0.52);
            let edge=if vignette==0. {0.} else {
                vignette*smoothstep(0.08,1.7,(u*2.-1.).powi(2)+(v*2.-1.).powi(2))
            };
            for (p,lc) in c.iter_mut().zip(lamp) {
                let mut val=(*p+contrast-0.9*fog)/(1.-fog);
                val*=1.+mix*(light*lc-1.);
                val+=halo*(1.-val);
                *p=clamp01(val+edge*val*(1.-val));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn light_stays_off_by_default_and_direction_matters() {
        let mut img=ImageF::new(120,90);
        for i in 0..img.n() {img.set(i, [0.18+(i%120) as f32/240.;3]);}
        let mut p=Params::default();
        let mut a=img.clone();
        apply(&mut a,&p);
        assert_eq!(a.data,img.data);
        p.light_strength=80.;
        p.light_angle=0.;
        apply(&mut a,&p);
        p.light_angle=180.;
        let mut b=img.clone();
        apply(&mut b,&p);
        assert_ne!(a.data,b.data);
        assert!(b.data.iter().all(|v|(0.0..=1.).contains(v)));
        assert!(!p.for_native_apply().contains_key("light_strength"));
    }

    #[test]
    fn glow_spills_around_highlights_and_keeps_distant_black() {
        let mut img=ImageF::new(101,101);
        for y in 46..55 {for x in 46..55 {img.set(y*101+x,[1.;3]);}}
        let p=Params{light_glow:80.,light_glow_radius:60.,..Default::default()};
        apply(&mut img,&p);
        assert!(img.get(50*101+56)[0]>0.02);
        assert_eq!(img.get(0),[0.;3]);
    }

    #[test]
    fn cached_and_full_export_match_with_grain_and_lighting() {
        use crate::engine::{Assets,Engine,process};
        let mut img=ImageF::new(85,69);
        for i in 0..img.n(){img.set(i,[(i%73) as f32/73.,0.65,0.5]);}
        let p=Params{light_strength:45.,light_angle:-30.,light_glow:62.,light_clarity:27.,
            light_dehaze:40.,light_vignette:-25.,effects_grain_amount:14.,..Default::default()};
        let mut engine=Engine::new();
        engine.set_source(img.clone());
        let assets=Assets::default();
        let full=process(&img,&p,&assets,1.,&Default::default(),None).unwrap();
        assert_eq!(engine.render(&p,&assets,1.).unwrap().data,full.data);
        assert_eq!(engine.render(&Params::default(),&assets,1.).unwrap().data,img.data);
    }
}

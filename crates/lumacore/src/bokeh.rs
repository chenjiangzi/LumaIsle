//! Lens blur. Focus band, iris and interpolation between blur levels adapted from
//! PhotoCraft crates/algo/src/gallery.rs at f58d30c04719237d61e2cfd0c93938de957e1221.
//! Copyright (c) 2026 ArtCraft Team and the PhotoCraft contributors.
//! MIT license in ../licenses/PhotoCraft-MIT.txt. Aperture kernels use row spans.
use std::{path::{Path, PathBuf}, sync::{Arc,Mutex}};
use rayon::prelude::*;
use crate::{color::smoothstep, image::{ImageF,clamp01}, liquify::sample, params::Params};

pub const LENS_KEYS: &[&str] = &[
    "bg_focus_mode", "bg_focus_x", "bg_focus_y", "bg_focus_width",
    "bg_focus_feather", "bg_focus_angle", "bg_bokeh_shape", "bg_bokeh_gain",
];

pub fn depth_model() -> Option<PathBuf> {
    crate::onnx::find_model("LUMA_DEPTH_MODEL", &["models/depth_anything_v2_small.onnx"], &[])
}

fn value(p: &Params, key: &str, default: f32) -> f32 {
    p.other.get(key).and_then(|v|v.as_f64()).map_or(default,|v|v as f32)
}

pub(crate) struct Depth {
    w: usize,
    h: usize,
    map: Vec<f32>,
}

impl Depth {
    pub(crate) fn at(&self,x:f32,y:f32)->f32 {
        let px=(x*self.w as f32-0.5).clamp(0.,(self.w-1) as f32);
        let py=(y*self.h as f32-0.5).clamp(0.,(self.h-1) as f32);
        let (i,j)=(px as usize,py as usize);
        let line=|r:usize| {
            let a=self.map[r*self.w+i];
            a+(px-i as f32)*(self.map[r*self.w+(i+1).min(self.w-1)]-a)
        };
        let a=line(j);
        a+(py-j as f32)*(line((j+1).min(self.h-1))-a)
    }
}

pub(crate) fn predict_depth(img:&ImageF) -> Result<Arc<Depth>,String> {
    let path=depth_model().ok_or("深度对焦缺少 depth_anything_v2_small.onnx")?;
    let scale=518./img.w.max(img.h) as f32;
    let align=|n:usize| ((n as f32*scale/14.).round() as usize).max(4)*14;
    let (w,h)=(align(img.w),align(img.h));
    let resized=img.resize(w,h);
    static CACHE: Mutex<Option<(PathBuf, ImageF, Arc<Depth>)>>=Mutex::new(None);
    let mut cache=CACHE.lock().map_err(|_|"深度缓存不可用")?;
    if let Some((old,frame,depth))=&*cache {
        if old==&path && frame.w==w && frame.h==h && frame.data==resized.data {
            return Ok(Arc::clone(depth));
        }
    }
    let mut input=vec![0f32;3*w*h];
    for (i,p) in resized.data.chunks_exact(3).enumerate(){
        for c in 0..3 {
            input[c*w*h+i]=(p[c]-[0.485,0.456,0.406][c])/[0.229,0.224,0.225][c];
        }
    }
    let outputs=crate::onnx::run(&path,[1,3,h as i64,w as i64],input)?;
    let (_,mut map,_)=outputs.into_iter().find(|(name,_,s)|name=="predicted_depth" && s.as_slice()==[1,h,w])
        .ok_or("深度模型输出尺寸异常")?;
    if !map.iter().all(|v|v.is_finite()){return Err("深度图含无效值".into());}
    let mut ordered=map.clone();
    let lo=*ordered.select_nth_unstable_by(w*h/100,f32::total_cmp).1;
    let hi=*ordered.select_nth_unstable_by(w*h*99/100,f32::total_cmp).1;
    for v in &mut map {*v=clamp01((*v-lo)/(hi-lo).max(1e-6));}
    let depth=Arc::new(Depth{w,h,map});
    *cache=Some((path,resized,Arc::clone(&depth)));
    Ok(depth)
}

fn focus_field(img:&ImageF,p:&Params,person_model:Option<&Path>)->Result<Vec<f32>,String>{
    let (w,h)=(img.w,img.h);
    let mode=p.get_f32("bg_focus_mode").round().clamp(0.,3.) as usize;
    if mode==0 {
        let model=person_model.ok_or("人像对焦需要人物分割模型")?;
        let small=img.fit_within(192);
        let mask=super::person_mask(&small,model)?;
        let mut alpha=crate::image::upscale_plane(&mask,small.w,small.h,w,h);
        for v in &mut alpha {*v=1.-smoothstep(0.08,0.92,*v);}
        return Ok(alpha);
    }
    let x=clamp01(value(p,"bg_focus_x",50.)/100.);
    let y=clamp01(value(p,"bg_focus_y",50.)/100.);
    let width=clamp01(value(p,"bg_focus_width",25.)/100.)*0.5;
    let fade=value(p,"bg_focus_feather",38.).clamp(1.,100.)*0.005;
    let depth=if mode==3 {Some(predict_depth(img)?)}else{None};
    let plane=depth.as_ref().map_or(0.,|d|d.at(x,y));
    let (s,c)=p.get_f32("bg_focus_angle").clamp(-90.,90.).to_radians().sin_cos();
    let side=w.min(h) as f32;
    let mut res=vec![0f32;w*h];
    res.par_chunks_mut(w).enumerate().for_each(|(j,row)|{
        for (i,a) in row.iter_mut().enumerate(){
            let px=i as f32+0.5;
            let py=j as f32+0.5;
            let dx=px-x*w as f32;
            let dy=py-y*h as f32;
            let distance=if let Some(ref field)=depth {
                (field.at(px/w as f32,py/h as f32)-plane).abs()
            } else if mode==2 {
                (dx*s+dy*c).abs()/side
            } else {dx.hypot(dy)/side};
            *a=smoothstep(width,width+fade,distance);
        }
    });
    Ok(res)
}

// Horizontal convex aperture spans for every row of the point-spread function.
fn spans(shape:usize,r:usize)->Vec<(isize,isize,isize)>{
    let radius=r as isize;
    let inside=|u:f32,v:f32|match shape {
        2|3 => {
            let sides=if shape==2 {5}else{8};
            let angle=std::f32::consts::TAU/sides as f32;
            let bound=(angle*0.5).cos();
            (0..sides).all(|k|{let (sin,cos)=(k as f32*angle).sin_cos();u*sin+v*cos<=bound})
        }
        4 => u*u+(v.abs()+0.42).powi(2)<=1.1764,
        _ => u*u+v*v<=1.,
    };
    (-radius..=radius).filter_map(|dy|{
        let x=(0..=radius).rev().find(|&dx|inside(dx as f32/r as f32,dy as f32/r as f32))?;
        Some((dy,-x,x+1))
    }).collect()
}

// Normalize by the exposed area so sharp foreground colours cannot smear into the background.
fn aperture(work:&ImageF,alpha:&[f32],radius:usize,shape:usize,gain:f32)->ImageF {
    let (w,h)=(work.w,work.h);
    let contribution=|i:usize,rgb:[f32;3]| {
        let highlight=smoothstep(0.72,0.99,crate::skin::luma(rgb));
        alpha[i]*(1.+gain*highlight*12.)
    };
    if shape==0 {
        let sigma=radius as f32*0.53;
        let mut light=work.clone();
        let mut weights=vec![0.;work.n()];
        for (i,a) in weights.iter_mut().enumerate() {
            let pixel=work.get(i);
            *a=contribution(i,pixel);
            light.set(i,pixel.map(|v|v * *a));
        }
        let mut out=crate::image::gaussian(&light,sigma);
        let blurred=crate::skin::blur_plane_mono(&weights,w,h,sigma);
        for (i,&weight) in blurred.iter().enumerate(){
            let pixel=if weight>1e-5 {out.get(i).map(|v|clamp01(v/weight))} else {work.get(i)};
            out.set(i,pixel);
        }
        return out;
    }
    let mut sums=vec![[0f32;4];(w+1)*h];
    sums.par_chunks_mut(w+1).enumerate().for_each(|(j,row)|{
        let mut acc=[0.;4];
        for i in 0..w {
            let rgb=work.get(j*w+i);
            let weight=contribution(j*w+i,rgb);
            for k in 0..3 {acc[k]+=rgb[k]*weight;}
            acc[3]+=weight;
            row[i+1]=acc;
        }
    });
    let mut out=ImageF::new(w,h);
    let kernel=spans(shape,radius);
    out.par_rows_mut().enumerate().for_each(|(j,row)|{
        for (i,dst) in row.chunks_exact_mut(3).enumerate(){
            if alpha[j*w+i]<=0. {continue;}
            let mut acc=[0.;4];
            for &(dy,l,r) in &kernel {
                let base=(j as isize+dy).clamp(0,h as isize-1) as usize*(w+1);
                let a=sums[base+(i as isize+l).max(0) as usize];
                let b=sums[base+(i as isize+r).min(w as isize) as usize];
                for k in 0..4 {acc[k]+=b[k]-a[k];}
            }
            if acc[3]>1e-5 {
                for c in 0..3 {dst[c]=clamp01(acc[c]/acc[3]);}
            } else {dst.copy_from_slice(&work.get(j*w+i));}
        }
    });
    out
}

pub(crate) fn lens_blur(img:&ImageF,model:Option<&Path>,p:&Params)->Result<Option<ImageF>,String>{
    let amount=clamp01(p.get_f32("bg_depth_blur")/100.);
    if amount==0. || img.w==0 || img.h==0 {return Ok(None);}
    let shape=p.get_f32("bg_bokeh_shape").round().clamp(0.,4.) as usize;
    let gain=clamp01(p.get_f32("bg_bokeh_gain")/100.);
    if p.get_f32("bg_focus_mode")==0. && shape==0 && gain==0. {
        return super::depth_blur(img,model,p.get_f32("bg_depth_blur"));
    }
    let work=img.fit_within(1024);
    let (w,h)=(work.w,work.h);
    let alpha=focus_field(&work,p,model)?;
    let radius=(amount*w.max(h) as f32*0.041).round().max(1.) as usize;
    // A half-strength defocus level avoids a hard jump to full aperture in the transition.
    let low=aperture(&work,&alpha,(radius/2).max(1),shape,gain);
    let high=aperture(&work,&alpha,radius,shape,gain);
    let full=crate::image::upscale_plane(&alpha,w,h,img.w,img.h);
    let mut out=img.clone_par();
    let mix=smoothstep(0.,0.23,amount);
    out.par_rows_mut().enumerate().for_each(|(j,row)|{
        for (i,dst) in row.chunks_exact_mut(3).enumerate(){
            let a=full[j*img.w+i];
            if a<=0. {continue;}
            let x=(i as f32+0.5)*w as f32/img.w as f32-0.5;
            let y=(j as f32+0.5)*h as f32/img.h as f32-0.5;
            let c=sample(&high,x,y);
            let b=if a>=1. {c}else{sample(&low,x,y)};
            let t=(a*2.-1.).max(0.);
            for k in 0..3 {
                let target=b[k]+t*(c[k]-b[k]);
                dst[k]+=mix*a*(target-dst[k]);
            }
        }
    });
    Ok(Some(out))
}

#[cfg(test)]
mod tests{
    use super::*;

    #[test]
    fn focus_band_rotates_and_radial_focus_obeys_explicit_zero(){
        let img=ImageF::new(101,81);
        let mut p=Params::default();
        p.set_f32("bg_focus_mode",2.);
        let a=focus_field(&img,&p,None).unwrap();
        assert_eq!(a[40*101],0.);
        assert_eq!(a[50],1.);
        p.set_f32("bg_focus_angle",90.);
        let b=focus_field(&img,&p,None).unwrap();
        assert_eq!(b[40*101],1.);
        assert_eq!(b[50],0.);
        p.set_f32("bg_focus_mode",1.);
        p.set_f32("bg_focus_x",0.);
        p.set_f32("bg_focus_y",0.);
        let c=focus_field(&img,&p,None).unwrap();
        assert_eq!(c[0],0.);
        assert_eq!(c[40*101+50],1.);
    }

    #[test]
    fn aperture_is_shape_dependent_and_keeps_the_focus_pixels_unchanged(){
        let mut img=ImageF::new(201,171);
        for i in 0..img.n(){img.set(i,[if i%2==0{1.}else{0.};3]);}
        let mut p=Params::default();
        p.set_f32("bg_focus_mode",1.);
        assert!(lens_blur(&img,None,&p).unwrap().is_none());
        p.set_f32("bg_depth_blur",100.);
        let out=lens_blur(&img,None,&p).unwrap().unwrap();
        assert_eq!(out.get(85*201+100),img.get(85*201+100));
        assert!((out.get(0)[0]-img.get(0)[0]).abs()>0.15);
        assert_ne!(spans(1,20),spans(2,20));
        assert_ne!(spans(2,20),spans(3,20));
        assert_ne!(spans(1,20),spans(4,20));
    }

    #[test]
    fn aperture_excludes_foreground_color_and_preserves_a_uniform_wall(){
        let mut img=ImageF::new(40,40);
        let mut coverage=vec![1.;img.n()];
        for i in 0..img.n(){
            if i%40<20 {coverage[i]=0.;img.set(i,[1.,0.,0.]);}
            else {img.set(i,[0.,0.3,0.9]);}
        }
        let out=aperture(&img,&coverage,8,2,0.8);
        assert_eq!(out.get(20)[0],0.);
        assert!((out.get(20)[2]-0.9).abs()<1e-5);
    }
}

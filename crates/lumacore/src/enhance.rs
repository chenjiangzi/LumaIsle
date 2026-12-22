//! Export-only detail recovery. The ESPCN model operates on luminance at 3x;
//! integrate its predictions over the final 2x pixel grid before adding chroma.

use std::{borrow::Cow, path::PathBuf};

use super::ExportSettings;
use crate::{image::{clamp01, ImageF}, skin::blur_plane_mono};

pub fn model_path() -> Option<PathBuf> {
    #[cfg(feature = "ort")]
    {
        crate::onnx::find_model("LUMA_SR_MODEL", &["models/super-resolution-10.onnx"], &["models/super-resolution-10.onnx"])
    }
    #[cfg(not(feature = "ort"))]
    { None }
}

pub fn real_model()->Option<PathBuf>{
    #[cfg(feature="ort")]
    {crate::onnx::find_model("LUMA_REALPLKSR_MODEL",&["models/realplksr_x2.onnx"],&[])}
    #[cfg(not(feature="ort"))]
    {None}
}

// Correct low-frequency drift without copying an entire double-size output.
// The model supplies texture, then one back-projection constrains each channel
// using the original photosites of this tile.
#[cfg(any(feature="ort",test))]
fn restore_tone(tile:&ImageF,prediction:&mut [f32]){
    let w=tile.w*2;
    let h=tile.h*2;
    let area=w*h;
    let base=tile.resize(w,h);
    for (k,plane) in prediction.chunks_exact_mut(area).enumerate(){
        for (i,v) in plane.iter_mut().enumerate(){
            *v=base.data[i*3+k]*0.60+*v*0.40;
        }
        let mut diff=vec![0.;tile.n()];
        for (i,d) in diff.iter_mut().enumerate(){
            let off=i/tile.w*2*w+(i%tile.w)*2;
            *d=tile.data[i*3+k]-(plane[off]+plane[off+1]+plane[off+w]+plane[off+w+1])*0.25;
        }
        let pos=|pos:usize,limit:usize|{
            let cur=pos/2;
            (cur,if pos%2==0{cur.saturating_sub(1)}else{(cur+1).min(limit-1)})
        };
        for (y,row) in plane.chunks_exact_mut(w).enumerate(){
            let (center,neighbor)=pos(y,tile.h);
            for (x,v) in row.iter_mut().enumerate(){
                let (c,n)=pos(x,tile.w);
                let f=|j:usize|diff[j*tile.w+c]*0.75+diff[j*tile.w+n]*0.25;
                *v+=f(center)*0.75+f(neighbor)*0.25;
            }
        }
    }
}

#[cfg(feature="ort")]
fn real_sr(img:&ImageF,dims:(usize,usize))->Result<ImageF,String>{
    let model=real_model().ok_or("精细超分需要 realplksr_x2.onnx")?;
    const TILE:usize=512;
    const MARGIN:usize=40;
    const STEP:usize=TILE-MARGIN*2;
    const SIDE:usize=TILE*2;
    let mut output=ImageF::new(dims.0,dims.1);
    for y in (0..img.h).step_by(STEP){
        for x in (0..img.w).step_by(STEP){
            let mut tile=ImageF::new(TILE,TILE);
            let mut input=vec![0.;3*TILE*TILE];
            let mirror=|a:usize,n:usize|{
                if n==1{return 0}
                let span=2*(n-1);
                let idx=(a as isize-MARGIN as isize).rem_euclid(span as isize) as usize;
                idx.min(span-idx)
            };
            for j in 0..TILE{
                let row=mirror(y+j,img.h)*img.w;
                for i in 0..TILE{
                    let v=img.get(row+mirror(x+i,img.w));
                    tile.set(j*TILE+i,v);
                    for c in 0..3{input[c*TILE*TILE+j*TILE+i]=v[c];}
                }
            }
            let mut v=crate::onnx::run(&model,[1,3,TILE as i64,TILE as i64],input)?;
            let (_,mut rgb,shape)=v.pop().ok_or("RealPLKSR 没有输出")?;
            if shape!=[1,3,SIDE,SIDE]||rgb.len()!=3*SIDE*SIDE||!rgb.iter().all(|v|v.is_finite()){
                return Err("RealPLKSR 输出尺寸或数据异常".into());
            }
            restore_tone(&tile,&mut rgb);
            let region=|start:usize,src:usize,out:usize|{
                let edge=|v:usize| (v.min(src)*out).div_ceil(src);
                edge(start)..edge(start+STEP)
            };
            let axis=|v:usize,src:usize,out:usize,start:usize|{
                let a=(v as f32+0.5)*2.*src as f32/out as f32-0.5+2.*(MARGIN as f32-start as f32);
                (a.clamp(0.,(SIDE-2)as f32)as usize,a.fract().max(0.))
            };
            for py in region(y,img.h,dims.1){
                let (iy,vy)=axis(py,img.h,dims.1,y);
                for px in region(x,img.w,dims.0){
                    let (ix,vx)=axis(px,img.w,dims.0,x);
                    let result=std::array::from_fn(|c|{
                        let pos=c*SIDE*SIDE+iy*SIDE+ix;
                        let line=|p:usize|rgb[p]+vx*(rgb[p+1]-rgb[p]);
                        clamp01(line(pos)*(1.-vy)+vy*line(pos+SIDE))
                    });
                    output.set(py*dims.0+px,result);
                }
            }
        }
    }
    Ok(output)
}

pub fn dimensions(w: usize, h: usize, settings: &ExportSettings) -> Result<(usize, usize), String> {
    if !settings.super_resolution { return Ok((w, h)); }
    if w == 0 || h == 0 { return Err("超分辨率需要有效图片".into()); }
    let edge = settings.long_edge.map(|n| n.max(1) as usize).unwrap_or(usize::MAX);
    let scale = (edge as f64 / w.max(h) as f64).min(2.);
    let dims = ((w as f64 * scale).round().max(1.) as usize,
                (h as f64 * scale).round().max(1.) as usize);
    if dims.0.saturating_mul(dims.1) > 60_000_000 {
        return Err("超分辨率输出超过 6000 万像素，请降低长边上限".into());
    }
    Ok(dims)
}

fn y(rgb: [f32; 3]) -> f32 {
    0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]
}

/// Bounded luma sharpening after final resizing. Five original scanlines
/// suffice even on a 60 MP print. A threshold keeps low-level noise quiet.
pub(super) fn output_sharpen(img:&mut ImageF,medium:super::OutputSharpen){
    let (gain,outer)=match medium{
        super::OutputSharpen::Off=>return,
        super::OutputSharpen::Screen=>(0.48,0.),
        super::OutputSharpen::Glossy=>(0.60,0.25),
        super::OutputSharpen::Matte=>(0.81,0.48),
    };
    let (w,h)=(img.w,img.h);
    if w<2||h<2{return}
    let mut rows=vec![0f32;5*w];
    let mut next=0;
    for j in 0..h{
        while next<(j+3).min(h){
            for i in 0..w{rows[next%5*w+i]=y(img.get(next*w+i));}
            next+=1;
        }
        for i in 0..w{
            let v=rows[j%5*w+i];
            let low=|step:usize|{
                let left=i.saturating_sub(step);
                let right=(i+step).min(w-1);
                let sum=|row:usize|{
                    let k=row%5*w;
                    rows[k+left]+rows[k+i]*2.+rows[k+right]
                };
                (sum(j.saturating_sub(step))+2.*sum(j)+sum((j+step).min(h-1)))*0.0625
            };
            let diff=v-(low(1)*(1.-outer)+low(2)*outer);
            let delta=gain*diff.signum()*(diff.abs()-0.004).clamp(0.,0.048);
            let rgb=img.get(j*w+i);
            let floor=rgb[0].min(rgb[1]).min(rgb[2]);
            let peak=rgb[0].max(rgb[1]).max(rgb[2]);
            let delta=delta.clamp(-floor.max(0.),(1.-peak).max(0.));
            img.set(j*w+i,rgb.map(|v|clamp01(v+delta)));
        }
    }
}

// Two damped Van Cittert iterations on luminance. Clamp the correction to
// avoid ringing at strong edges and keep the original colour differences.
fn deblur(image: &mut ImageF, amount: u8) {
    let original: Vec<_> = (0..image.n()).map(|i| y(image.get(i))).collect();
    let mut estimate = original.clone();
    let gain = 0.7 * amount.min(100) as f32 / 100.;
    for _ in 0..2 {
        let blurred = blur_plane_mono(&estimate, image.w, image.h, 0.88);
        for ((l, &src), b) in estimate.iter_mut().zip(&original).zip(blurred) {
            let error = src - b;
            let delta = error.signum() * (error.abs() - 0.003).clamp(0., 0.065);
            *l = clamp01(*l + gain * delta);
        }
    }
    for ((rgb, a), b) in image.data.chunks_exact_mut(3).zip(estimate).zip(original) {
        let delta = a - b;
        for c in rgb { *c = clamp01(*c + delta); }
    }
}

pub(super) fn apply(mut image: Cow<'_, ImageF>, settings: &ExportSettings) -> Result<ImageF, String> {
    let dims = dimensions(image.w, image.h, settings)?;
    if settings.deblur > 0 { deblur(image.to_mut(), settings.deblur); }
    if dims == (image.w, image.h) { return Ok(image.into_owned()); }
    if dims.0 <= image.w && dims.1 <= image.h { return Ok(image.resize(dims.0, dims.1)); }
    #[cfg(feature = "ort")]
    {
        if settings.realplksr{return real_sr(&image,dims);}
        let model = model_path().ok_or("超分辨率缺少 models/super-resolution-10.onnx")?;
        let mut output = image.resize(dims.0, dims.1);
        // Eight real source pixels on each side exceed the CNN receptive radius.
        // Replicate only the outer frame edges, never an interior tile edge.
        const TILE: usize = 224;
        const PAD: usize = 8;
        const STRIDE: usize = TILE - 2 * PAD;
        const SIDE: usize = TILE * 3;
        for top in (0..image.h).step_by(STRIDE) {
            for left in (0..image.w).step_by(STRIDE) {
                let mut input = Vec::with_capacity(TILE * TILE);
                for v in top..top+TILE {
                    let row = v.saturating_sub(PAD).min(image.h - 1) * image.w;
                    for u in left..left+TILE {
                        input.push(y(image.get(row + u.saturating_sub(PAD).min(image.w - 1))));
                    }
                }
                let outputs = crate::onnx::run(&model, [1, 1, TILE as i64, TILE as i64], input)
                    .map_err(|e| format!("超分辨率失败：{e}"))?;
                let (_, plane, shape) = outputs.first().ok_or("超分辨率模型没有输出")?;
                if shape != &[1, 1, SIDE, SIDE] || plane.len() != SIDE * SIDE {
                    return Err(format!("超分辨率输出尺寸异常：{shape:?}"));
                }
                let bounds = |start: usize, n: usize, size: usize| {
                    let edge = |v: usize| v.min(n).saturating_mul(size) / n;
                    edge(start)..edge(start + STRIDE)
                };
                let axis = |i: usize, n: usize, size: usize, start: usize| {
                    let pos = ((i as f64 + 0.5) * n as f64 / size as f64 - start as f64 + PAD as f64) * 3. - 0.5;
                    let index = pos.floor() as usize;
                    let t = if size == 2*n {
                        // Each 2x output pixel covers 1.5 predictions on the 3x grid.
                        if i % 2 == 0 { 1./3. } else { 2./3. }
                    } else {
                        pos.fract() as f32
                    };
                    (index, t)
                };
                for v in bounds(top, image.h, output.h) {
                    let (iy, fy) = axis(v, image.h, output.h, top);
                    for u in bounds(left, image.w, output.w) {
                        let (ix, fx) = axis(u, image.w, output.w, left);
                        let i = iy * SIDE + ix;
                        let line = |j: usize| plane[j] + fx * (plane[j+1] - plane[j]);
                        let predicted = line(i) * (1. - fy) + line(i+SIDE) * fy;
                        if !predicted.is_finite() { return Err("超分辨率模型输出无效".into()); }
                        let j = v * output.w + u;
                        let rgb = output.get(j);
                        let delta = clamp01(predicted) - y(rgb);
                        output.set(j, rgb.map(|v| clamp01(v + delta)));
                    }
                }
            }
        }
        Ok(output)
    }
    #[cfg(not(feature = "ort"))]
    { Err("此版本不支持 ONNX 超分辨率".into()) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn output_profiles_retain_flat_fields_and_limit_sharpening(){
        use crate::io::OutputSharpen::*;
        let mut src=super::ImageF::from_vec(12,7,[0.4,0.5,0.6].repeat(84));
        src.set(42,[0.6,0.7,0.8]);
        let mut prev=0.6;
        for profile in [Screen,Glossy,Matte]{
            let mut out=src.clone();
            super::output_sharpen(&mut out,profile);
            assert_eq!(out.get(0),src.get(0));
            let px=out.get(42);
            assert!(px[0]>prev&&px[0]<0.65);
            assert!((px[2]-px[0]-0.2).abs()<1e-5);
            prev=px[0];
        }
    }
    #[test]
    fn correction_preserves_neutral_planes_and_keeps_high_frequency_detail(){
        let input=super::ImageF::from_vec(7,5,[0.39,0.50,0.61].repeat(35));
        let mut guess=[0.44,0.45,0.7].iter().flat_map(|&v|vec![v;140]).collect::<Vec<_>>();
        guess[0]+=0.1;guess[1]-=0.1;
        super::restore_tone(&input,&mut guess);
        assert!(guess[0]>0.40&&guess[1]<0.38);
        for c in 0..3{
            let mean=guess[c*140..(c+1)*140].iter().sum::<f32>()/140.;
            assert!((mean-input.get(0)[c]).abs()<1e-5)
        }
    }
    use super::*;

    #[test]
    fn export_enhancement_is_opt_in_respects_final_cap_and_rejects_oversize() {
        let mut s: ExportSettings = serde_json::from_str("{}").unwrap();
        assert!(!s.super_resolution && s.deblur == 0);
        assert_eq!(dimensions(800, 500, &s).unwrap(), (800,500));
        s.super_resolution = true;
        assert_eq!(dimensions(800, 500, &s).unwrap(), (1600,1000));
        assert!(dimensions(6000, 4000, &s).is_err());
        s.long_edge = Some(1200);
        assert_eq!(dimensions(800, 500, &s).unwrap(), (1200,750));
        s.deblur = 40;
        let saved = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<ExportSettings>(&saved).unwrap(), s);
    }

    #[test]
    fn deblur_restores_local_contrast_and_preserves_flat_regions() {
        let mut img = ImageF::new(41, 11);
        for i in 0..img.n() {
            img.set(i, [if i%41 < 20 {0.36} else {0.62};3]);
        }
        let original = img.clone();
        deblur(&mut img, 80);
        assert_eq!(img.get(2), original.get(2));
        assert!(img.get(20)[0]-img.get(19)[0] > 0.26);
        assert!(img.data.iter().all(|&v| (0.0..=1.).contains(&v)));
    }
}

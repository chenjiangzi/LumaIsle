//! Wand span fill and replicated-edge box filtering adapted from PhotoCraft,
//! crates/algo/src/{selection,selection_blur}.rs at f58d30c04719237d61e2cfd0c93938de957e1221.
//! Copyright (c) 2026 ArtCraft Team and the PhotoCraft contributors.
//! MIT license, see ../licenses/PhotoCraft-MIT.txt.
//!
//! Coverage stays 8-bit throughout. Each new refined layer retains just one byte
//! per pixel. No extra mask is allocated on older unrefined edits.
use std::collections::VecDeque;
use rayon::prelude::*;
use super::{ImageF, LocalLayer, Prepared, Shape};

// Scanline intersections and four vertical subsamples adapted from PhotoCraft
// selection.rs::polygon_window. Store byte coverage directly for large RAWs.
fn outline(settings:&LocalLayer,w:usize,h:usize) -> Vec<u8> {
    let mut mask=vec![0u8;w*h];
    let path:Vec<_>=settings.outline.iter().map(|p|[
        p[0].clamp(0.,100.)*0.01*w as f32,
        p[1].clamp(0.,100.)*0.01*h as f32,
    ]).collect();
    if path.len()<2 {return mask;}
    let [x0,y0]=path[0];
    let [x1,y1]=path[1];
    let (cx,cy)=((x0+x1)*0.5,(y0+y1)*0.5);
    let (rx,ry)=((x1-x0).abs()*0.5,(y1-y0).abs()*0.5);
    let mut edges:Vec<_>=path.iter().zip(path.iter().cycle().skip(1)).filter_map(|(a,b)| {
        if a[1]==b[1]{None}else if a[1]<b[1]{Some((*a,*b))}else{Some((*b,*a))}
    }).collect();
    edges.sort_by(|p,q|p.0[1].total_cmp(&q.0[1]));
    mask.par_chunks_mut(w*64).enumerate().for_each(|(band,rows)|{
        let top=(band*64) as f32;
        let stop=edges.partition_point(|p|p.0[1]<top+64.);
        let nearby:Vec<_>=edges[..stop].iter().filter(|p|p.1[1]>top).collect();
        let mut xs=Vec::new();
        for (j,row) in rows.chunks_exact_mut(w).enumerate() {
            for sub in 0..4 {
                let y=top+j as f32+(sub as f32+0.5)*0.25;
                xs.clear();
                if settings.shape==Shape::Lasso {
                    for &&(a,b) in &nearby {
                        if a[1]<=y && b[1]>y {
                            xs.push(a[0]+(b[0]-a[0])*(y-a[1])/(b[1]-a[1]));
                        }
                    }
                    xs.sort_by(f32::total_cmp);
                } else {
                    if (cy-y).abs()>=ry || rx<=0. {continue;}
                    let span=if settings.shape==Shape::Ellipse {
                        rx*(1.-((y-cy)/ry).powi(2)).max(0.).sqrt()
                    } else {rx};
                    xs.extend([cx-span,cx+span]);
                }
                for pair in xs.chunks_exact(2) {
                    let lo=pair[0].max(0.) as usize;
                    let hi=(pair[1].ceil() as usize).min(w);
                    for i in lo..hi {
                        let cover=((i as f32+1.).min(pair[1])-(i as f32).max(pair[0])).max(0.);
                        row[i]=row[i].saturating_add((64.*cover).round() as u8);
                    }
                }
            }
        }
    });
    mask
}

/// Fit the uncertain band to the original colour edges. Keep the fully
/// opaque/transparent cores fixed; sample only the ambiguous pixels.
fn guided_boundary(img:&ImageF,mask:&mut [u8],amount:u8){
    let (w,h)=(img.w,img.h);
    if w<3||h<3||mask.len()!=img.n()||amount==0{return;}
    let src=mask.to_vec();
    let radius=((w.max(h)as f32/260.).round()as usize).clamp(2,24);
    let step=(radius/3).max(1);
    let strength=amount.min(100)as f32*0.01;
    mask.par_chunks_mut(w).enumerate().for_each(|(y,row)|{
        for (x,value)in row.iter_mut().enumerate(){
            if !(3..=252).contains(value){continue;}
            let i=y*w+x;
            let c=img.get(i);
            let mut total=1.;
            let mut sum=*value as f32;
            let (mut lo,mut hi)=(255u8,0u8);
            let mut best_fg=f32::INFINITY;
            let mut best_bg=f32::INFINITY;
            for j in (y.saturating_sub(radius)..=(y+radius).min(h-1)).step_by(step){
                for k in (x.saturating_sub(radius)..=(x+radius).min(w-1)).step_by(step){
                    let n=j*w+k;
                    let alpha=src[n];
                    lo=lo.min(alpha);hi=hi.max(alpha);
                    let a=img.get(n);
                    let delta=(c[0]-a[0]).powi(2)+(c[1]-a[1]).powi(2)+(c[2]-a[2]).powi(2);
                    let dist=((x.abs_diff(k).pow(2)+y.abs_diff(j).pow(2))as f32)/(radius*radius)as f32;
                    let d=delta+0.0025*dist;
                    if alpha>=210{best_fg=best_fg.min(d);}
                    if alpha<=45{best_bg=best_bg.min(d);}
                    let weight=1./(1.+delta*220.+dist*1.35).powi(2);
                    sum+=weight*alpha as f32;
                    total+=weight;
                }
            }
            if hi.saturating_sub(lo)<32 {continue;}
            let mut target=sum/total;
            if best_fg.is_finite()&&best_bg.is_finite(){
                let evidence=(best_bg-best_fg)/(best_bg+best_fg+0.008);
                let sign=if evidence>0.{255.}else{0.};
                target+=(sign-target)*evidence.abs()*0.82;
            }
            let old=*value as f32;
            *value=(old+strength*(target-old)).clamp(lo as f32,hi as f32).round()as u8;
        }
    });
}

pub(super) fn prepare(img: &ImageF, layer: &mut Prepared, settings: &LocalLayer, person: Option<&[f32]>) {
    let (w, h) = (img.w, img.h);
    let wand = layer.shape == Shape::MagicWand;
    let drawn=layer.shape.is_outline();
    if w == 0 || h == 0 || (!wand && !drawn && settings.edge_shift == 0. && settings.edge_smooth == 0. && settings.edge_feather == 0. && settings.advanced.edge_guide==0) {
        return;
    }
    let mut data = if wand {
        let x = (layer.center[0] as usize).min(w - 1);
        let y = (layer.center[1] as usize).min(h - 1);
        flood(img, x, y, layer.range)
    } else if drawn {
        outline(settings,w,h)
    } else {
        vec![0; w * h]
    };
    if !(wand || drawn) || layer.invert || !layer.rows.is_empty() {
        data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, value) in row.iter_mut().enumerate() {
                let i = y * w + x;
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let alpha = if wand || drawn {
                    layer.correct(px, py, *value as f32 / 255.)
                } else {
                    layer.weight(px, py, person.map_or(0., |mask| mask[i]), img.get(i))
                };
                *value = (alpha * 255.).round() as u8;
            }
        });
    }
    if settings.advanced.edge_guide>0 {
        guided_boundary(img,&mut data,settings.advanced.edge_guide);
    }
    layer.rows = Vec::new();
    layer.part = None;
    let radius = |v: f32| ((v.abs().min(100.) * w.max(h) as f32 / 3000.).round() as usize).clamp(1, 512);
    if settings.edge_shift != 0. {
        let expand = settings.edge_shift > 0.;
        filter(&mut data, w, h, radius(settings.edge_shift), Some(expand));
    }
    if settings.edge_smooth > 0. {
        filter(&mut data, w, h, radius(settings.edge_smooth), None);
        for a in &mut data {
            *a = if *a >= 128 { 255 } else { 0 };
        }
    }
    if settings.edge_feather > 0. {
        // Three separable box passes approximate a Gaussian with bounded memory.
        let r = radius(settings.edge_feather);
        for _ in 0..3 { filter(&mut data, w, h, r, None); }
    }
    layer.coverage = data;
}

// Four-connected, fixed-colour flood. Compare each pixel to the seed rather
// than its neighbour so a gradual colour ramp cannot leak across the picture.
fn flood(img: &ImageF, sx: usize, sy: usize, tolerance: f32) -> Vec<u8> {
    let (w, h) = (img.w, img.h);
    let seed = img.get(sy * w + sx);
    let similar = |i| {
        let pixel = img.get(i);
        (0..3).all(|k| (pixel[k] - seed[k]).abs() <= tolerance + 1e-6)
    };
    let mut marks = vec![0u8; w*h];
    let mut stack = vec![(sx, sy)];
    while let Some((x, y)) = stack.pop() {
        let row = y * w;
        if marks[row + x] != 0 { continue; }
        let (mut l, mut r) = (x, x);
        while l > 0 && marks[row + l - 1] == 0 && similar(row + l - 1) { l -= 1; }
        while r + 1 < w && marks[row + r + 1] == 0 && similar(row + r + 1) { r += 1; }
        marks[row + l..=row + r].fill(255);
        for ny in [y.wrapping_sub(1), y + 1] {
            if ny >= h { continue; }
            let nrow = ny * w;
            let mut in_run = false;
            for nx in l..=r {
                let ok = marks[nrow + nx] == 0 && similar(nrow + nx);
                if ok && !in_run { stack.push((nx, ny)); }
                in_run = ok;
            }
        }
    }
    marks
}

// Each horizontal pass gets a short private line. The vertical pass streams
// columns via cache-friendly strips; no full-size float or transposed copies.
fn filter(mask: &mut [u8], w: usize, h: usize, r: usize, expand: Option<bool>) {
    let mut tmp = vec![0u8; mask.len()];
    tmp.par_chunks_mut(w).zip(mask.par_chunks(w)).for_each(|(dst, src)| {
        line(src, dst, r, expand);
    });
    // Work on 64 columns together so reads and writes stay contiguous.
    const STRIP: usize = 64;
    let mut src = vec![0u8; h];
    let mut dst = vec![0u8; h];
    let mut strip = vec![0u8; h * STRIP.min(w)];
    for x0 in (0..w).step_by(STRIP) {
        let n = (w - x0).min(STRIP);
        for x in 0..n {
            for y in 0..h { src[y] = tmp[y*w+x0+x]; }
            line(&src, &mut dst, r, expand);
            for y in 0..h { strip[y*n+x] = dst[y]; }
        }
        for y in 0..h {
            mask[y*w+x0..y*w+x0+n].copy_from_slice(&strip[y*n..y*n+n]);
        }
    }
}

fn line(src: &[u8], dst: &mut [u8], r: usize, expand: Option<bool>) {
    let n = src.len();
    if let Some(grow) = expand {
        // Sliding extrema in linear time, independent of brush radius.
        let mut q = VecDeque::<usize>::with_capacity((2*r+1).min(n));
        let mut end = 0;
        for (x, out) in dst.iter_mut().enumerate() {
            let left = x.saturating_sub(r);
            while q.front().is_some_and(|&i| i < left) { q.pop_front(); }
            while end < n.min(x + r + 1) {
                while q.back().is_some_and(|&i| if grow {src[i] <= src[end]} else {src[i] >= src[end]}) {
                    q.pop_back();
                }
                q.push_back(end);
                end += 1;
            }
            *out = src[q[0]];
        }
    } else {
        let inside = r.min(n-1);
        let mut acc = r * src[0] as usize + src[..=inside].iter().map(|&v| v as usize).sum::<usize>()
            + (r-inside) * src[n-1] as usize;
        for (x, out) in dst.iter_mut().enumerate() {
            *out = ((acc+r)/(2*r+1)) as u8;
            acc += src[(x + r + 1).min(n-1)] as usize;
            acc -= src[x.saturating_sub(r)] as usize;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawn_regions_scale_to_export_and_preserve_exclusions(){
        for (w,h) in [(200,100),(800,600)] {
            let layer=LocalLayer{shape:Shape::Rectangle,outline:vec![[80.,80.],[20.,20.]],..Default::default()};
            let rect=outline(&layer,w,h);
            let sample=|m:&[u8],x:usize,y:usize|m[(h*y/100)*w+w*x/100];
            assert_eq!(sample(&rect,25,25),255);
            assert_eq!(sample(&rect,85,25),0);
            let oval=outline(&LocalLayer{shape:Shape::Ellipse,..layer},w,h);
            assert_eq!(sample(&oval,25,25),0);
            assert_eq!(sample(&oval,50,50),255);
            let triangle=outline(&LocalLayer{shape:Shape::Lasso,outline:vec![[0.,0.],[100.,0.],[0.,100.]],..Default::default()},w,h);
            assert_eq!(sample(&triangle,10,10),255);
            assert_eq!(sample(&triangle,95,95),0);
        }
    }
    use crate::local::{apply, BrushStroke};

    #[test]
    fn wand_excludes_disconnected_colours_diagonals_and_gradual_ramps() {
        let mut img = ImageF::new(5, 3);
        for (i, v) in [0.2,0.23,0.26,0.29,0.2, 0.2,0.9,0.9,0.9,0.2, 0.9,0.2,0.2,0.2,0.2].into_iter().enumerate() {
            img.set(i, [v;3]);
        }
        assert_eq!(flood(&img,0,0,0.05), vec![255,255,0,0,0, 255,0,0,0,0, 0,0,0,0,0]);
        let mut layer = LocalLayer { shape:Shape::MagicWand, x:0., y:0., exposure:50., range:5., ..Default::default() };
        assert!(apply(&img, &[layer.clone()], None, &mut None).unwrap().is_none());
        layer.sample = Some([51;3]);
        let out = apply(&img, &[layer.clone()], None, &mut None).unwrap().unwrap();
        assert!(out.get(0)[0] > img.get(0)[0]);
        assert_eq!(out.get(4), img.get(4));
        layer.invert = true;
        layer.strokes.push(BrushStroke { points:vec![[10.,16.66]], radius:10., feather:0., erase:false });
        let out = apply(&img, &[layer.clone()], None, &mut None).unwrap().unwrap();
        assert!(out.get(0)[0] > img.get(0)[0]);
        assert_eq!(out.get(1), img.get(1));
        assert!(out.get(4)[0] > img.get(4)[0]);
        layer.edge_shift = 8.;
        layer.edge_smooth = 3.;
        layer.edge_feather = 2.;
        let text = serde_json::to_string(&layer).unwrap();
        assert_eq!(serde_json::from_str::<LocalLayer>(&text).unwrap(),layer);
    }

    #[test]
    fn edge_operations_grow_shrink_smooth_and_feather_across_strip_boundaries() {
        let (w,h) = (133,13);
        let mut data = vec![0u8;w*h];
        let center = w*6+64;
        data[center] = 255;
        let mut expanded = data.clone();
        filter(&mut expanded,w,h,2,Some(true));
        assert_eq!(expanded.iter().filter(|&&a|a==255).count(),25);
        filter(&mut expanded,w,h,2,Some(false));
        assert_eq!(expanded,data);
        filter(&mut data,w,h,1,None);
        assert!(data[center]>0 && data[center]<128 && data[center+1]>0);
        assert_eq!(data[center+2],0);
        let mut tiny = vec![212u8];
        filter(&mut tiny,1,1,150,None);
        assert_eq!(tiny,[212]);
    }
}

#[cfg(test)]
#[test]
fn guided_edges_preserve_cores_and_follow_luminance(){
    let mut img=ImageF::new(21,13);
    let mut alpha=vec![0;img.n()];
    for i in 0..img.n(){
        let x=i%img.w;
        img.set(i,[if x<10{0.1}else{0.9};3]);
        alpha[i]=if x<9{0}else if x>10{255}else{127};
    }
    let original=alpha.clone();
    guided_boundary(&img,&mut alpha,100);
    assert!(alpha[9]<40&&alpha[10]>210);
    for (i,a)in alpha.iter().enumerate(){if original[i]!=127{assert_eq!(original[i],*a);}}
}

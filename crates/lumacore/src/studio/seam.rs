//! Refine a soft selection against the source edge before compositing. The
//! caller passes strength in percent (0..100). Only partial alpha is updated,
//! so the same mask drives both the final image and the straight-alpha layer.
use crate::image::ImageF;
use std::sync::atomic::AtomicBool;

fn distance(a:[f32;3], b:[f32;3])->f32 {
    ((a[0]-b[0]).powi(2)+(a[1]-b[1]).powi(2)+(a[2]-b[2]).powi(2)).sqrt()
}

fn ramp(low:f32,high:f32,x:f32)->f32 {
    let u=((x-low)/(high-low)).clamp(0.,1.);
    u*u*(3.-2.*u)
}

// Along a short line crossing the soft edge, the original photograph gives
// examples of the two materials. Use their RGB distances as a trimap guide.
// A third material, a weak edge, or a returning image matching the original
// supplies little evidence that changing the matte would improve the seam.
fn refine(pixel:[f32;3], replacement:[f32;3], inside:[f32;3], outside:[f32;3])->(f32,f32) {
    let contrast=distance(inside,outside);
    let near_out=distance(pixel,outside);
    let near_in=distance(pixel,inside);
    let confidence=ramp(0.12,0.48,contrast)
        * (1.-ramp(0.14,0.55,near_in+near_out-contrast));
    // When the replacement still matches the outside material but the
    // original cloth protrudes past its new outline, keep the uninterrupted
    // background instead of blending the old edge back into it.
    let continuation=1.-ramp(0.035,0.14,distance(replacement,outside));
    let membership=ramp(0.10,0.85,near_out/(near_in+near_out).max(0.001));
    (membership.max(continuation),confidence)
}

pub(super) fn harmonize(base:&ImageF,generated:&ImageF,alpha:&mut [u8],
    [left,top,w,h]:[usize;4],amount:f32,cancel:&AtomicBool)->Result<(),String> {
    super::check_cancel(cancel)?;
    if !amount.is_finite() || !(0.0..=100.).contains(&amount) {
        return Err("边缘融合强度须在 0 至 100 之间".into());
    }
    if amount==0. {return Ok(());}
    if base.n()!=alpha.len() || w==0 || h==0 || generated.w==0 || generated.h==0
        || left>base.w || top>base.h || w>base.w-left || h>base.h-top {
        return Err("边缘融合的图片与选区尺寸不一致".into());
    }
    let strength=amount*0.01;
    let radius=(base.w.max(base.h) / 100).clamp(4,64).min(w.min(h));
    // Delay writes by the sample radius: no feedback into following rows,
    // and no need to duplicate a potentially 60 megapixel coverage plane.
    let rows=radius+1;
    let mut pending=vec![0u8;w*rows];
    for y in 0..h+radius {
        super::check_cancel(cancel)?;
        if y<h {
            let start=(top+y)*base.w+left;
            let offset=y%rows*w;
            let row=&mut pending[offset..offset+w];
            row.copy_from_slice(&alpha[start..start+w]);
            for (x,a) in row.iter_mut().enumerate(){
                if *a==0 || *a==255 {continue;}
                let index=start+x;
                // Seek a confidently selected / protected pair, preferring
                // the closest scale. Never infer an edge in a flat matte.
                let sx=(x as f32+0.5)*generated.w as f32/w as f32-0.5;
                let sy=(y as f32+0.5)*generated.h as f32/h as f32-0.5;
                let replacement=crate::liquify::sample(generated,sx,sy);
                let pixel=base.get(index);
                let mut sum=0.;
                let mut weight=0.;
                for r in [(radius/4).max(1), (radius/2).max(1),radius] {
                    let xl=x.saturating_sub(r);
                    let xr=(x+r).min(w-1);
                    let yt=y.saturating_sub(r);
                    let yb=(y+r).min(h-1);
                    let idx=|u:usize,v:usize| (top+v)*base.w+left+u;
                    for (i,j) in [(idx(xl,y),idx(xr,y)),(idx(x,yt),idx(x,yb)),
                                  (idx(xl,yt),idx(xr,yb)),(idx(xr,yt),idx(xl,yb))] {
                        let (inner,outer)=if alpha[i]>alpha[j] {(i,j)} else {(j,i)};
                        let covered=alpha[inner] as f32/255.;
                        let clear=1.-alpha[outer] as f32/255.;
                        if covered<=0.7 || clear<=0.80 {continue;}
                        let (candidate,confidence)=refine(pixel,replacement,base.get(inner),base.get(outer));
                        let evidence=confidence*ramp(0.7,0.98,covered)*ramp(0.8,0.99,clear);
                        sum+=evidence*candidate;
                        weight+=evidence;
                    }
                }
                if weight<=0. {continue;}
                let original=*a as f32/255.;
                let confidence=ramp(0.,1.8,weight)*ramp(0.005,0.12,distance(pixel,replacement));
                let support=ramp(0.,0.05,original)*ramp(0.,0.05,1.-original);
                let adjusted=original+(sum/weight-original)*strength*confidence*support;
                *a=(adjusted*255.).round().clamp(0.,255.) as u8;
            }
        }
        if y>=radius {
            let row=y-radius;
            let dst=(top+row)*base.w+left;
            let src=row%rows*w;
            alpha[dst..dst+w].copy_from_slice(&pending[src..src+w]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn displaced_garment_edge_keeps_original_protection_and_softens_double_contour(){
        let mut base=ImageF::new(64,32);
        let mut a=vec![0;64*32];
        let mut generated=ImageF::new(24,12);
        for i in 0..base.n() {
            let x=i%64;
            base.set(i,if x<30 {[0.9;3]}else{[0.2;3]});
            a[i]=match x {0..=27=>0,28=>10,29=>35,30=>52,31=>98,32=>145,33=>216,_=>255};
        }
        for i in 0..generated.n(){generated.set(i,if i%24<13 {[0.9;3]}else{[0.1;3]});}
        let orig=a.clone();
        let cancel=AtomicBool::new(false);
        harmonize(&base,&generated,&mut a,[8,4,48,24],0.,&cancel).unwrap();
        assert_eq!(a,orig);
        harmonize(&base,&generated,&mut a,[8,4,48,24],100.,&cancel).unwrap();
        for (i,&old) in orig.iter().enumerate() {
            if old==0 || old==255 || !(4..28).contains(&(i/64)) {assert_eq!(a[i],old);}
        }
        for y in 4..28 {assert!(a[y*64+30]>235);}
    }
    #[test]
    fn uniform_matte_and_weak_edges_stay_unchanged_and_invalid_inputs_stop(){
        let base=ImageF::new(12,8);
        let result=ImageF::from_vec(8,6,vec![0.7;8*6*3]);
        let cancel=AtomicBool::new(false);
        for original in [vec![127;96],(0..96).map(|i|((i%12)*23) as u8).collect()] {
            let mut a=original.clone();
            harmonize(&base,&result,&mut a,[0,0,12,8],100.,&cancel).unwrap();
            assert_eq!(a,original);
            assert!(harmonize(&base,&result,&mut a,[1,0,12,8],60.,&cancel).is_err());
            assert!(harmonize(&base,&result,&mut a,[0,0,12,8],f32::NAN,&cancel).is_err());
            assert!(harmonize(&base,&result,&mut a,[0,0,12,8],70.,&AtomicBool::new(true)).is_err());
        }
    }
}

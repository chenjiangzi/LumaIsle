//! Local expression edits. Coordinates are measured in feature widths, so
//! tilted heads, previews and full-size originals share the same geometry.
use super::FaceEdit;
use crate::{color::smoothstep, image::{clamp01, ImageF}, liquify::sample, skin::{luma, skin_weight}};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

type Point = [f32; 2];

#[derive(Clone,Copy)]
struct Axis {
    center: Point,
    dir: Point,
    width: f32,
}

impl Axis {
    fn between(a:Point,b:Point) -> Option<Self> {
        let width=(b[0]-a[0]).hypot(b[1]-a[1]);
        if !width.is_finite() || width<5. {return None;}
        Some(Self {
            center:[(a[0]+b[0])*0.5,(a[1]+b[1])*0.5],
            dir:[(b[0]-a[0])/width,(b[1]-a[1])/width],
            width,
        })
    }

    fn local(self, [x,y]:Point) -> Point {
        let a=(x-self.center[0])/self.width;
        let b=(y-self.center[1])/self.width;
        [a*self.dir[0]+b*self.dir[1],b*self.dir[0]-a*self.dir[1]]
    }

    fn at(self, u:f32,v:f32) -> Point {
        [self.center[0]+self.width*(u*self.dir[0]-v*self.dir[1]),
         self.center[1]+self.width*(u*self.dir[1]+v*self.dir[0])]
    }

    fn bounds(self, img:&ImageF, radius:f32) -> [usize;4] {
        let r=self.width*radius+2.;
        let [x,y]=self.center;
        [(x-r).max(0.) as usize,(y-r).max(0.) as usize,
         ((x+r).ceil() as usize).min(img.w),((y+r).ceil() as usize).min(img.h)]
    }
}

fn pixels(img:&ImageF, lm:&[Point]) -> Vec<Point> {
    lm.iter().map(|p|[p[0]*img.w as f32,p[1]*img.h as f32]).collect()
}

#[derive(Clone,Copy)]
struct Eye { axis:Axis, gap:f32 }
fn eyes(points:&[Point]) -> Option<[Eye;2]> {
    let eye=|a:usize,b:usize,upper:[usize;3],lower:[usize;3]| {
        let axis=Axis::between(points[a],points[b])?;
        let gap=upper.into_iter().zip(lower).map(|(u,v)|
            axis.local(points[v])[1]-axis.local(points[u])[1]).sum::<f32>()/3.;
        if !(-0.08..0.60).contains(&gap) {return None;}
        Some(Eye{axis,gap:gap.max(0.)})
    };
    let l=eye(33,133,[160,159,158],[144,145,153])?;
    let r=eye(362,263,[385,386,387],[380,374,373])?;
    let ratio=l.axis.width/r.axis.width;
    if !(0.52..1.92).contains(&ratio) {return None;}
    let sep=l.axis.local(r.axis.center)[0];
    if !(1.32..5.5).contains(&sep) {return None;}
    Some([l,r])
}

// Two fixed-size RGB crops. Explicit capture is the only source of reference
// pixels. Loading a project never opens an external file or evaluates a path.
const W:usize=160;
const H:usize=96;
const BYTES:usize=W*H*3*2;
const SCALE:f32=1.4/W as f32;

#[derive(Clone, PartialEq)]
pub struct EyeReference(Arc<[u8]>);

impl std::fmt::Debug for EyeReference {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        f.write_str("EyeReference(2 RGB patches)")
    }
}

impl Serialize for EyeReference {
    fn serialize<S:serde::Serializer>(&self,s:S)->Result<S::Ok,S::Error> {
        const HEX:&[u8]=b"0123456789abcdef";
        let mut text=String::with_capacity(BYTES*2);
        for &v in self.0.iter() {
            text.push(HEX[(v>>4) as usize] as char);
            text.push(HEX[(v&15) as usize] as char);
        }
        s.serialize_str(&text)
    }
}

impl<'de> Deserialize<'de> for EyeReference {
    fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error> {
        use serde::de::Error;
        let s=String::deserialize(d)?;
        if s.len()!=BYTES*2 || !s.is_ascii() {return Err(D::Error::custom("参考眼部图块长度无效"));}
        let mut data=Vec::with_capacity(BYTES);
        for i in (0..s.len()).step_by(2) {
            data.push(u8::from_str_radix(&s[i..i+2],16).map_err(|_| D::Error::custom("参考眼部图块损坏"))?);
        }
        Ok(Self(data.into()))
    }
}

// A geometrically open lid can still contain a dark, unresolved blur.
// Require both light and detail in the central strip of each eye.
fn clear_reference(patch:&ImageF)->bool {
    let mut bright=0;
    let mut edges=0;
    for y in 40..55 {
        for x in 43..117 {
            let i=y*W+x;
            let v=luma(patch.get(i));
            if v>0.29 {bright+=1;}
            if (v-luma(patch.get(i+1))).abs()>0.027 {edges+=1;}
        }
    }
    bright>=32 && edges>=8
}

impl EyeReference {
    /// Capture both open eyes from an explicitly selected portrait.
    pub fn capture(img:&ImageF,bbox:[f32;4])->Result<Self,String> {
        let model=crate::facemesh::default_model().ok_or("缺少 facemesh.onnx")?;
        let lm=crate::facemesh::landmarks(img,bbox,&model)?;
        let donor=eyes(&pixels(img,&lm)).ok_or("参考脸过小或角度过大，请选正面照片")?;
        if donor.iter().any(|e|e.gap<0.17 || e.axis.width<14.) {
            return Err("参考眼睛过小或未充分睁开，请换一张清晰睁眼照".into());
        }
        let mut data=Vec::with_capacity(BYTES);
        for eye in donor {
            for y in 0..H {
                for x in 0..W {
                    let [u,v]=eye.axis.at((x as f32+0.5-W as f32*0.5)*SCALE,
                                         (y as f32+0.5-H as f32*0.5)*SCALE);
                    if u<0. || v<0. || u>=img.w as f32 || v>=img.h as f32 {
                        return Err("参考眼部超出画面，请选择完整人像".into());
                    }
                    data.extend(sample(img,u,v).map(|c|crate::image::clamp255(c) as u8));
                }
            }
        }
        let patches=Self(data.into());
        for side in 0..2 {
            if !clear_reference(&patches.eye(side)) {
                return Err("参考眼睛过暗或模糊，请选虹膜与眼白清晰可见的照片".into());
            }
        }
        Ok(patches)
    }

    fn eye(&self,side:usize)->ImageF {
        let n=W*H*3;
        ImageF::from_vec(W,H,self.0[n*side..n*(side+1)].iter().map(|&c| c as f32/255.).collect())
    }
}

fn blend(img:&mut ImageF,i:usize,other:[f32;3],amount:f32) {
    if amount<=0. {return;}
    let old=img.get(i);
    img.set(i,std::array::from_fn(|k|clamp01(old[k]+amount*(other[k]-old[k]))));
}

fn repair_eye(img:&mut ImageF,axis:Axis,donor:&ImageF,amount:f32,guard:&impl Fn(usize)->f32) {
    let lookup=|u:f32,v:f32| sample(donor, u/SCALE+W as f32*0.5-0.5,v/SCALE+H as f32*0.5-0.5);
    // Correct the colour of the patch from the surrounding skin only.
    let mut offset=[0.;3];
    let mut count=0.;
    for u in [-0.40,-0.23,0.,0.23,0.40] {
        for v in [-0.30,0.26] {
            let [x,y]=axis.at(u,v);
            let old=sample(img,x,y);
            let new=lookup(u,v);
            if skin_weight(old).min(skin_weight(new))<0.15 {continue;}
            for c in 0..3 {offset[c]+=old[c]-new[c];}
            count+=1.;
        }
    }
    if count>0. {offset=offset.map(|v|(v/count).clamp(-0.18,0.18));}
    let [x0,y0,x1,y1]=axis.bounds(img,0.74);
    for y in y0..y1 {
        for x in x0..x1 {
            let [u,v]=axis.local([x as f32,y as f32]);
            let dist=(u/0.64).powi(2)+((v+0.038)/0.355).powi(2);
            if dist>=1. {continue;}
            let i=y*img.w+x;
            let weight=amount*(1.-smoothstep(0.45,1.,dist))*guard(i);
            let rgb=lookup(u,v);
            let corrected=std::array::from_fn(|k|rgb[k]+offset[k]*smoothstep(0.02,0.35,luma(rgb)));
            blend(img,i,corrected,weight);
        }
    }
}

// Transform in an oriented local frame. Sample an untouched feature crop,
// never pixels that an earlier output row has already warped.
fn warp(img:&mut ImageF,axis:Axis,guard:&impl Fn(usize)->f32,map:impl Fn(f32,f32)->Point) {
    let [x0,y0,x1,y1]=axis.bounds(img,0.95);
    if x0>=x1 || y0>=y1 {return;}
    let src=img.crop(x0,y0,x1-x0,y1-y0);
    for y in y0..y1 {
        for x in x0..x1 {
            let [u,v]=axis.local([x as f32,y as f32]);
            let [du,dv]=map(u,v);
            if du==0. && dv==0. {continue;}
            let [a,b]=axis.at(u+du,v+dv);
            let i=y*img.w+x;
            let rgb=sample(&src,a-x0 as f32,b-y0 as f32);
            blend(img,i,rgb,guard(i));
        }
    }
}

pub(super) fn apply(img:&mut ImageF,lm:&[Point],edit:&FaceEdit,guard:impl Fn(usize)->f32) {
    if lm.len()<468 {return;}
    let points=pixels(img,lm);
    if edit.teeth_even>0. || edit.teeth_detail!=0. {
        super::detail::enamel(img,&points,edit,&guard);
    }
    if edit.smile!=0. {
        if let Some(axis)=Axis::between(points[61],points[291]) {
            let amount=edit.smile.clamp(-100.,100.)/100.;
            warp(img,axis,&guard,|u,v| {
                let k=1.-smoothstep(0.,1.,((u.abs()-0.47)/0.40).powi(2)+(v/0.33).powi(2));
                [-0.035*amount*k*u.signum(),0.072*amount*k]
            });
        }
    }
    if edit.eye_open<=0. && edit.blink_repair<=0. {return;}
    let Some(pair)=eyes(&points) else {return};
    for (side,eye) in pair.into_iter().enumerate() {
        let axis=eye.axis;
        let selected=match edit.blink_side {0=>eye.gap<0.15,1=>side==0,2=>side==1,3=>true,_=>false};
        if let Some(reference)=edit.eye_reference.as_ref().filter(|_|selected && edit.blink_repair>0.) {
            repair_eye(img,axis,&reference.eye(side),clamp01(edit.blink_repair/100.),&guard);
        } else if edit.eye_open>0. && (0.15..0.44).contains(&eye.gap) {
            let amount=clamp01(edit.eye_open/100.)*0.19;
            warp(img,axis,&guard,|u,v| {
                let fade=1.-smoothstep(0.20,1.,(u/0.59).powi(2)+((v+0.025)/0.41).powi(2));
                [0.,-amount*fade*(v+0.018)]
            });
        }
    }
}

// Reconstruct narrow under-chin shadow folds from nearby skin on both sides
// of the crease. Leave broad gradients, collars and the jaw boundary alone.
pub(super) fn chin(img:&ImageF,lm:&[Point],amount:f32,mut put:impl FnMut(usize,f32)) {
    if lm.len()<468 {return;}
    let pts=pixels(img,lm);
    let Some(mut axis)=Axis::between(pts[234],pts[454]) else {return};
    if axis.width<30. {return;}
    axis.center=pts[152];
    let [x0,y0,x1,y1]=axis.bounds(img,0.46);
    let step=(axis.width*0.030).clamp(1.3,48.);
    let [dx,dy]=[-axis.dir[1]*step,axis.dir[0]*step];
    for y in y0..y1 {
        for x in x0..x1 {
            let [u,v]=axis.local([x as f32,y as f32]);
            let d=v+0.96*u*u;
            if u.abs()>0.35 || !(0.012..0.235).contains(&d) {continue;}
            let i=y*img.w+x;
            let old=img.get(i);
            let a=sample(img,x as f32-dx,y as f32-dy);
            let b=sample(img,x as f32+dx,y as f32+dy);
            let guard=skin_weight(old).min(skin_weight(a)).min(skin_weight(b));
            if guard<0.08 {continue;}
            let dark=luma(a).min(luma(b))-luma(old);
            let k=guard*amount*(1.-smoothstep(0.17,0.35,u.abs()))*smoothstep(0.012,0.052,d)
                *(1.-smoothstep(0.14,0.235,d))*smoothstep(0.009,0.038,dark)
                *(1.-smoothstep(0.13,0.25,dark));
            if k>0. { put(i,k*dark.min(0.095)*0.84); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry() -> (ImageF,Vec<Point>) {
        let mut img=ImageF::new(240,200);
        img.data.fill(0.48);
        let mut lm=vec![[0.5,0.5];478];
        for (id,x,y) in [
            (33,60,70),(133,96,70),(362,144,70),(263,180,70),
            (61,88,120),(291,152,120),(234,40,100),(454,200,100),(152,120,159),
        ] {lm[id]=[x as f32/240.,y as f32/200.];}
        for id in [160,159,158,144,145,153] {lm[id]=[78./240.,70./200.];}
        for id in [385,386,387] {lm[id]=[162./240.,65./200.];}
        for id in [380,374,373] {lm[id]=[162./240.,75./200.];}
        (img,lm)
    }

    #[test]
    fn unresolved_dark_reference_is_refused() {
        let mut patch=ImageF::new(W,H);
        patch.data.fill(0.055);
        assert!(!clear_reference(&patch));
        patch.data.fill(0.6);
        assert!(!clear_reference(&patch));
        for y in 41..54 {for x in 72..88 {patch.set(y*W+x,[0.1;3]);}}
        assert!(clear_reference(&patch));
    }

    #[test]
    fn donor_is_embedded_and_blink_only_mode_protects_the_open_eye() {
        let (mut img,lm)=geometry();
        let donor=EyeReference(vec![12;BYTES].into());
        let mut edit=FaceEdit { eye_reference:Some(donor),..Default::default() };
        assert!(!edit.active());
        edit.blink_repair=100.;
        let saved=serde_json::to_string(&edit).unwrap();
        let mut loaded:FaceEdit=serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded,edit);
        assert!(serde_json::from_str::<EyeReference>("\"abc\"").is_err());
        apply(&mut img,&lm,&loaded,|_|1.);
        assert!(img.get(70*240+78)[0]<0.1);
        assert_eq!(img.get(70*240+162),[0.48;3]);
        loaded.blink_side=2;
        apply(&mut img,&lm,&loaded,|i|if i%240>=162 {0.}else{1.});
        assert_eq!(img.get(70*240+162),[0.48;3]);
        assert!(img.get(70*240+159)[0]<0.1);
        assert_eq!(img.get(37*240+89),[0.48;3]);
    }

    #[test]
    fn smile_lifts_corners_without_moving_the_lip_centre() {
        let (mut img,lm)=geometry();
        for y in 0..200 {for x in 0..240 {img.set(y*240+x,[y as f32/200.;3]);}}
        let before=img.clone();
        apply(&mut img,&lm,&FaceEdit{smile:95.,..Default::default()},|_|1.);
        assert!(img.get(120*240+88)[0]>before.get(120*240+88)[0]);
        assert_eq!(img.get(120*240+120),before.get(120*240+120));
        assert_eq!(img.get(70*240+162),before.get(70*240+162));
        let mut other=before.clone();
        apply(&mut other,&lm,&FaceEdit{smile:95.,eye_open:55.,..Default::default()},|_|0.);
        assert_eq!(other.data,before.data);
    }

    #[test]
    fn chin_fold_lifts_only_the_darker_skin_ridge() {
        let (mut img,lm)=geometry();
        for i in 0..img.n() {img.set(i,[0.8,0.64,0.55]);}
        let crease=172*240+120;
        img.set(crease,[0.74,0.58,0.49]);
        img.set(crease+1,[0.05;3]);
        let mut lifted=vec![];
        chin(&img,&lm,1.,|i,d|if d>0. {lifted.push(i)});
        assert_eq!(lifted,[crease]);
    }

    #[test]
    fn enamel_ignores_gums_and_protects_the_mouth_border() {
        let (mut img,mut lm)=geometry();
        let ids=crate::makeup::LIPS_INNER;
        for (i,&n) in ids.iter().enumerate() {
            let t=std::f32::consts::TAU*i as f32/ids.len() as f32;
            lm[n]=[(120.+35.*t.cos())/240.,(120.+10.*t.sin())/200.];
        }
        for i in 0..img.n(){img.set(i,[0.77,0.28,0.26]);}
        for x in 99..141 {for y in 114..=120+usize::from(x==120)*2 {
            img.set(y*240+x,[0.84,0.80,0.72]);
        }}
        let old=img.clone();
        apply(&mut img,&lm,&FaceEdit {teeth_detail:100.,teeth_even:100.,..Default::default()},|_|1.);
        assert_ne!(img.data,old.data);
        assert_eq!(img.get(125*240+120),old.get(125*240+120));
        assert_eq!(img.get(100*240+120),old.get(100*240+120));
    }
}

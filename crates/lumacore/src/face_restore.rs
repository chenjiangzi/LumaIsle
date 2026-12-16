//! Local GFPGAN 1.4 restoration. Fit a similarity transform from five facial
//! landmarks, run on an aligned 512 square, and blend inside the face only.
use std::{path::PathBuf, sync::Mutex};
use crate::{image::{clamp01, ImageF}, liquify::sample, makeup, skin::blur_plane_mono};

const SIDE: usize = 512;
const N: usize = SIDE * SIDE;
// FFHQ 512 reference locations in pixels (eyes, nose, mouth corners).
const REFERENCE: [[f32; 2]; 5] = [
    [192.98138,239.94708], [318.90277,240.19360], [256.63416,314.01935],
    [201.26117,371.41043], [313.08905,371.15118],
];

pub fn model_path() -> Option<PathBuf> {
    crate::onnx::find_model("LUMA_GFPGAN", &["models/gfpgan_1.4.onnx"], &["crates/lumaisle/assets/gfpgan_1.4.onnx"])
}

pub(crate) struct Alignment { a:f32, b:f32, x:f32, y:f32 }

impl Alignment {
    fn fit(src: [[f32; 2]; 5]) -> Option<Self> {
        Self::fit_to(src, REFERENCE)
    }

    pub(crate) fn fit_to(src: [[f32; 2]; 5], reference: [[f32; 2]; 5]) -> Option<Self> {
        let mean = |points: &[[f32; 2]]| points.iter().fold([0.,0.], |[x,y],v| [x+v[0]/5.,y+v[1]/5.]);
        let [u,v] = mean(&reference);
        let [x,y] = mean(&src);
        let (mut dot, mut cross, mut sum) = (0.,0.,0.);
        for ([px,py],[qx,qy]) in reference.into_iter().zip(src) {
            let (du,dv,dx,dy) = (px-u,py-v,qx-x,qy-y);
            dot += du*dx+dv*dy;
            cross += du*dy-dv*dx;
            sum += du*du+dv*dv;
        }
        let (a,b) = (dot/sum, cross/sum);
        (a.hypot(b)>0.025).then_some(Self{a,b,x:x-a*u+b*v,y:y-b*u-a*v})
    }
    pub(crate) fn source(&self,u:f32,v:f32)->[f32;2] {
        [self.x+self.a*u-self.b*v,self.y+self.b*u+self.a*v]
    }
    fn aligned(&self,x:f32,y:f32)->[f32;2] {
        let (dx,dy) = (x-self.x,y-self.y);
        let denom = self.a*self.a+self.b*self.b;
        [(self.a*dx+self.b*dy)/denom,(self.a*dy-self.b*dx)/denom]
    }
}

fn predict(input: Vec<f32>) -> Result<ImageF,String> {
    let model = model_path().ok_or("生成式人像修复缺少 models/gfpgan_1.4.onnx")?;
    // Changing only the mix slider must not rerun the network. Compare the full
    // aligned tensor, never just a filename or an ID recycled by the preview.
    static LAST: Mutex<Option<(PathBuf,Vec<f32>,ImageF)>> = Mutex::new(None);
    let mut slot = LAST.lock().map_err(|_| "人像修复缓存不可用")?;
    if let Some((path,pixels,out)) = &*slot {
        if *path == model && *pixels == input { return Ok(out.clone()); }
    }
    let data = crate::onnx::run(&model,[1,3,SIDE as i64,SIDE as i64],input.clone())?;
    let (_,raw,_) = data.into_iter().find(|(_,v,_)|v.len()==3*N).ok_or("人像修复模型输出尺寸异常")?;
    if !raw.iter().all(|v| v.is_finite()) { return Err("人像修复模型输出包含无效值".into()); }
    let mut restored = ImageF::new(SIDE,SIDE);
    for i in 0..N {
        restored.set(i, std::array::from_fn(|c| clamp01(raw[i+c*N]*0.5+0.5)));
    }
    *slot=Some((model,input,restored.clone()));
    Ok(restored)
}

pub(crate) fn restore(img: &mut ImageF, lm: &[[f32;2]], amount: f32)->Result<(),String> {
    if amount<=0. { return Ok(()); }
    if lm.len()<468 { return Err("缺少人脸关键点，无法对齐人像".into()); }
    let point=|i:usize| [lm[i][0]*img.w as f32,lm[i][1]*img.h as f32];
    let mid=|i,j| {let a=point(i);let b=point(j);[(a[0]+b[0])*0.5,(a[1]+b[1])*0.5]};
    let t=Alignment::fit([mid(33,133),mid(362,263),point(4),point(61),point(291)])
        .ok_or("人脸过小，无法进行生成式修复")?;
    let mut data = vec![0.;3*N];
    for i in 0..N {
        let [x,y]=t.source((i%SIDE) as f32,(i/SIDE) as f32);
        let rgb=sample(img,x,y);
        for c in 0..3 { data[c*N+i]=rgb[c]*2.-1.; }
    }
    let restored=predict(data)?;
    let outline:Vec<_>=makeup::FACE_OVAL.iter().map(|&n|point(n)).collect();
    let hard=makeup::polygon_mask(img.w,img.h,&outline,0.);
    let soft=blur_plane_mono(&hard,img.w,img.h,(t.a.hypot(t.b)*10.).max(0.9));
    for i in 0..img.n() {
        if hard[i]==0. {continue;}
        let [u,v]=t.aligned((i%img.w) as f32,(i/img.w) as f32);
        if u<0.||v<0.||u>511.||v>511. {continue;}
        let k=clamp01(amount*0.01)*crate::color::smoothstep(0.49,1.,soft[i]);
        let rgb=sample(&restored,u,v);
        let old=img.get(i);
        img.set(i,std::array::from_fn(|c|old[c]+k*(rgb[c]-old[c])));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn similarity_transform_roundtrips_rotated_face_and_rejects_collapsed_points() {
        let src=REFERENCE.map(|[x,y]|[3.+0.7*x-0.2*y,28.+0.2*x+0.7*y]);
        let t=Alignment::fit(src).unwrap();
        for ([u,v],[x,y]) in REFERENCE.into_iter().zip(src) {
            let p=t.source(u,v);
            let q=t.aligned(x,y);
            assert!((p[0]-x).abs()+(p[1]-y).abs()<0.001);
            assert!((q[0]-u).abs()+(q[1]-v).abs()<0.001);
        }
        assert!(Alignment::fit([[0.,0.];5]).is_none());
    }
}

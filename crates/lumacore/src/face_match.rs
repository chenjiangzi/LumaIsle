//! Session-only comparisons for copying one face's settings between photos.
//! OpenCV FaceRecognizerSF 112x112 alignment and RGB 0..255 input convention.
//! See opencv/modules/objdetect/src/face_recognize.cpp and models/face_recognition_sface.
use crate::{face,face_restore::Alignment,image::ImageF,liquify::sample,onnx,people::FaceEdit};
use std::path::{Path, PathBuf};

const TARGET: [[f32;2];5]=[
    [38.2946,51.6963],[73.5318,51.5014],[56.0252,71.7366],[41.5493,92.3655],[70.7299,92.2041]
];

pub fn model_path() -> Option<PathBuf> {
    onnx::find_model("LUMA_SFACE", &["models/face_recognition_sface_2021dec.onnx"], &[])
}

fn vector(img:&ImageF, face:&face::FaceDetection, model:&Path) -> Result<[f32;128],String> {
    let points=face.landmarks.map(|[x,y]| [x*img.w as f32,y*img.h as f32]);
    let fit=Alignment::fit_to(points,TARGET).ok_or("人脸过小，无法对齐")?;
    let mut data=vec![0.;3*112*112];
    for y in 0..112 {
        for x in 0..112 {
            let [u,v]=fit.source(x as f32,y as f32);
            if u<0. || v<0. || u>=img.w as f32 || v>=img.h as f32 {continue;}
            let rgb=sample(img,u,v);
            for k in 0..3 { data[k*112*112+y*112+x]=rgb[k]*255.; }
        }
    }
    let mut result=onnx::run(model,[1,3,112,112],data)?.into_iter()
        .find(|(_,v,_)|v.len()==128).ok_or("SFace 输出应为 128 维")?.1;
    let norm=result.iter().map(|x|x*x).sum::<f32>().sqrt();
    if !norm.is_finite() || norm<1e-6 {return Err("人脸特征无效".into());}
    result.iter_mut().for_each(|v| *v/=norm);
    result.try_into().map_err(|_|"无法读取人脸向量".into())
}

/// Kept in the scan worker only. No embeddings are serialized or passed to the GUI.
pub struct Search {
    model:PathBuf,
    detector:PathBuf,
    reference:[f32;128],
}

#[derive(Debug,Clone,Copy)]
pub struct Candidate { pub bbox:[f32;4], pub similarity:f32, pub ambiguous:bool }

fn best(mut scores:Vec<([f32;4],f32)>) -> Option<Candidate> {
    scores.sort_by(|a,b|b.1.total_cmp(&a.1));
    let &(bbox,similarity)=scores.first()?;
    if similarity<0.363 {return None;}
    let ambiguous=similarity<0.45 || scores.get(1).is_some_and(|v|similarity-v.1<0.08);
    Some(Candidate{bbox,similarity,ambiguous})
}

impl Search {
    pub fn start(source:&ImageF, edit:&FaceEdit) -> Result<Self,String> {
        let detector=face::default_model().ok_or("缺少 YuNet 人脸检测模型")?;
        let model=model_path().ok_or("缺少 SFace 同人匹配模型")?;
        let target=face::detect_faces(source,&detector)?.into_iter()
            .find(|f|edit.matches(f.bbox)).ok_or("目标人脸位置已变化，请重新选择人物")?;
        Ok(Self{reference:vector(source,&target,&model)?,model,detector})
    }

    pub fn find(&self,image:&ImageF)->Result<Option<Candidate>,String>{
        self.compare(image).map(|(hit,_)| hit)
    }

    pub fn compare(&self,image:&ImageF)->Result<(Option<Candidate>,usize),String>{
        let mut scores=Vec::new();
        let mut skipped=0;
        for f in face::detect_faces(image,&self.detector)? {
            let eye_width=(f.landmarks[0][0]-f.landmarks[1][0])*image.w as f32;
            let eye_height=(f.landmarks[0][1]-f.landmarks[1][1])*image.h as f32;
            if eye_width.hypot(eye_height)<6. {skipped+=1;continue;}
            let other=vector(image,&f,&self.model)?;
            let dot=self.reference.iter().zip(other).map(|(a,b)|a*b).sum::<f32>();
            scores.push((f.bbox,dot.clamp(-1.,1.)));
        }
        Ok((best(scores),skipped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_weak_candidate_and_near_ties_need_review() {
        let a=[0.1,0.1,0.2,0.3];
        let b=[0.5,0.1,0.2,0.3];
        assert!(best(vec![]).is_none());
        assert!(best(vec![(a,0.31)]).is_none());
        assert!(best(vec![(a,0.38)]).unwrap().ambiguous);
        let c=best(vec![(a,0.62),(b,0.64)]).unwrap();
        assert_eq!(c.bbox,b);
        assert!(c.ambiguous);
        assert!(!best(vec![(a,0.5),(b,0.18)]).unwrap().ambiguous);
    }
}

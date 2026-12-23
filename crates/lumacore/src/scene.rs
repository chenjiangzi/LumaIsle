//! PP-MobileSeg-Base ADE20K. Keep logits at 64×64 and perform the network's
//! final half-pixel bilinear resize while choosing the winning class. This
//! avoids two 150 MiB output buffers, including during parallel exports.
use super::{onnx, Arc, ImageF, PathBuf, Plane, Shape};
use rayon::prelude::*;

const SIDE: usize = 512;
const GRID: usize = 64;
const AREA: usize = GRID * GRID;
const CLASSES: usize = 150;

pub fn scene_model() -> Option<PathBuf> {
    onnx::find_model(
        "LUMAISLE_SCENE",
        &["models/pp-mobileseg-base.onnx", "pp-mobileseg-base.onnx"],
        &["crates/lumaisle/assets/pp-mobileseg-base.onnx"],
    )
}

pub fn pet_model() -> Option<PathBuf> {
    onnx::find_model(
        "LUMAISLE_PETS",
        &["models/deeplab-pets.onnx", "deeplab-pets.onnx"],
        &["crates/lumaisle/assets/deeplab-pets.onnx"],
    )
}

// Pascal VOC labels 8 and 12 are cat and dog. ADE20K's broad animal class
// misses close-up pet portraits. Run this separate model only for pet edits.
pub(super) fn pets(work: &ImageF, target: &ImageF) -> Result<Arc<Plane>, String> {
    const EDGE: usize = 513;
    let path = pet_model().ok_or("猫狗分区缺少 models/deeplab-pets.onnx")?;
    let mut input = work.resize(EDGE, EDGE).data;
    for c in &mut input { *c = (c.clamp(0., 1.) * 255.).round(); }
    let result = onnx::run(&path, [1, EDGE as i64, EDGE as i64, 3], input)
        .map_err(|e| format!("猫狗分区推理失败：{e}"))?;
    let (_, labels, _) = result.iter().find(|(_, data, dims)| {
        dims.as_slice() == [1, EDGE, EDGE] && data.len() == EDGE * EDGE
    }).ok_or("猫狗模型输出应为 1×513×513")?;
    let mask = labels.iter().map(|&id| if id == 8. || id == 12. { 255 } else { 0 }).collect();
    Ok(Arc::new(Plane::new(mask, EDGE, EDGE, target)))
}

// Zero-based ADE20K class order. Exclude "person" (12).
const PARTS: &[(Shape, &[u8])] = &[
    (Shape::Sky, &[2]),
    (Shape::Grass, &[9]),
    (Shape::Ground, &[3, 6, 11, 13, 91, 94]),
    (Shape::Building, &[1, 25, 48, 61, 84]),
    (Shape::Water, &[21, 26, 60, 109, 113, 128]),
    (Shape::Sand, &[46]),
    (Shape::Mountain, &[16]),
    (Shape::Rock, &[34]),
    (Shape::Trees, &[4, 72]),
    (Shape::Flowers, &[66]),
    (Shape::Vehicles, &[20, 80, 83, 102, 116, 127]),
];

fn axis(pixel: usize) -> (usize, usize, f32) {
    let p = ((pixel as f32 + 0.5) * GRID as f32 / SIDE as f32 - 0.5)
        .clamp(0., (GRID - 1) as f32);
    let i = p as usize;
    (i, (i + 1).min(GRID - 1), p - i as f32)
}

fn labels(scores: &[f32]) -> Result<Vec<u8>, String> {
    if scores.len() != CLASSES * AREA || scores.iter().any(|v| !v.is_finite()) {
        return Err("场景模型输出无效".into());
    }
    let mut winner = vec![0u8; AREA];
    for (class, channel) in scores.chunks_exact(AREA).enumerate().skip(1) {
        for (i, id) in winner.iter_mut().enumerate() {
            if channel[i] > scores[*id as usize * AREA + i] { *id = class as u8; }
        }
    }
    let mut result = vec![0; SIDE * SIDE];
    result.par_chunks_mut(SIDE).enumerate().for_each(|(y, row)| {
        let (top, bottom, ty) = axis(y);
        for (x, out) in row.iter_mut().enumerate() {
            let (left, right, tx) = axis(x);
            let corners = [top * GRID + left, top * GRID + right, bottom * GRID + left, bottom * GRID + right];
            let first = winner[corners[0]];
            // A class winning all four corners wins every convex interpolation.
            if corners.iter().all(|&i| winner[i] == first) {
                *out = first;
                continue;
            }
            let mut best = f32::NEG_INFINITY;
            for (class, channel) in scores.chunks_exact(AREA).enumerate() {
                let [a,b,c,d] = corners.map(|i| channel[i]);
                let upper = a + tx * (b-a);
                let value = upper + ty * (c + tx * (d-c) - upper);
                if value > best {
                    best = value;
                    *out = class as u8;
                }
            }
        }
    });
    Ok(result)
}

fn classify_image(work: &ImageF) -> Result<Vec<u8>,String> {
    let path = scene_model().ok_or("场景分区缺少 models/pp-mobileseg-base.onnx")?;
    let rgb = work.resize(SIDE, SIDE);
    let mut input = vec![0.; 3 * SIDE * SIDE];
    for (i, c) in rgb.data.chunks_exact(3).enumerate() {
        for k in 0..3 {
            input[k * SIDE * SIDE + i] = (c[k] - [0.485, 0.456, 0.406][k]) / [0.229, 0.224, 0.225][k];
        }
    }
    let output = onnx::run(&path, [1, 3, SIDE as i64, SIDE as i64], input)
        .map_err(|e| format!("场景分区推理失败：{e}"))?;
    let (_, data, _) = output.iter().find(|(_, _, dims)| dims.as_slice() == [1, CLASSES, GRID, GRID])
        .ok_or("场景模型需要 1×150×64×64 的原生得分图")?;
    labels(data)
}

/// Area fractions and brightness by class on the same scene grid as the
/// editor. Ignore tiny, fragmentary classes when generating local edits.
pub(crate) fn survey_scene(image:&ImageF)->Result<Vec<(Shape,f32,f32)>,String>{
    let small=image.fit_within(1024);
    let classes=classify_image(&small)?;
    let rgb=small.resize(SIDE,SIDE);
    let mut count=[0usize;CLASSES];
    let mut light=[0f32;CLASSES];
    for (i,&id) in classes.iter().enumerate(){
        let [r,g,b]=rgb.get(i);
        count[id as usize]+=1;
        light[id as usize]+=0.2126*r+0.7152*g+0.0722*b;
    }
    Ok(PARTS.iter().filter_map(|&(shape,labels)|{
        let n=labels.iter().map(|&k|count[k as usize]).sum::<usize>();
        let fraction=n as f32/(SIDE*SIDE)as f32;
        if fraction<0.045||fraction>0.97{return None;}
        let l=labels.iter().map(|&k|light[k as usize]).sum::<f32>()/n as f32;
        Some((shape,fraction,l))
    }).collect())
}

pub(super) fn planes(work: &ImageF, target: &ImageF, people: Option<&People>) -> Result<Vec<(Shape, Arc<Plane>)>, String> {
    let fresh;
    let classes=if let Some(people)=people { &people.classes } else {
        fresh=classify_image(work)?;
        &fresh
    };
    // Retain all eleven tiny planes together. Another scene selection on
    // this same image can be added without a second inference.
    Ok(PARTS.iter().map(|&(shape, ids)| {
        let mask = classes.iter().map(|id| if ids.contains(id) { 255 } else { 0 }).collect();
        (shape, Arc::new(Plane::new(mask, SIDE, SIDE, target)))
    }).collect())
}

// Cache model results, never the selected component. Two layers on one
// photograph may point at different people, including after a seed move.
pub(super) struct People {
    classes: Vec<u8>,
    faces: Vec<[f32;4]>,
}

impl People {
    pub(super) fn detect(work:&ImageF)->Result<Self,String> {
        let classes=classify_image(work)?;
        let detector=crate::face::default_model().ok_or("点选路人需要 yunet.onnx 复核相邻人脸")?;
        let faces=crate::face::detect_faces(work,&detector)?.into_iter().map(|f|f.bbox).collect();
        Ok(Self { classes, faces })
    }

    fn selection(&self, point:[f32;2])->Result<Vec<f32>,String> {
        let [x,y]=point.map(|p| ((p.clamp(0.,1.)*SIDE as f32) as usize).min(SIDE-1));
        let mask=connected_person(&self.classes,x,y)?;
        let expanded=crate::image::minmax_plane(&mask,SIDE,SIDE,4,true);
        check_neighbours(&expanded,self.faces.iter().copied())?;
        Ok(crate::skin::blur_plane_mono(&expanded,SIDE,SIDE,1.3))
    }

    pub(super) fn plane(&self, target:&ImageF, center:[f32;2])->Result<Arc<Plane>,String> {
        let point=[center[0]/target.w as f32,center[1]/target.h as f32];
        let soft=self.selection(point)?;
        let mask=soft.into_iter().map(|a|crate::image::clamp255(a) as u8).collect();
        Ok(Arc::new(Plane::new(mask,SIDE,SIDE,target)))
    }
}

pub(crate) fn pedestrian(img:&ImageF, point:[f32;2])->Result<Vec<f32>,String> {
    let soft=People::detect(&img.fit_within(1024))?.selection(point)?;
    Ok(crate::image::upscale_plane(&soft,SIDE,SIDE,img.w,img.h))
}

// The semantic mask joins touching people. Reject this case rather than
// sending an entire pair to the fill model when only one person was clicked.
fn check_neighbours(mask:&[f32],faces:impl Iterator<Item=[f32;4]>)->Result<(),String>{
    let mut hits=0;
    for [x,y,w,h] in faces {
        let mut inside=0;
        for dx in [0.25,0.5,0.75] {
            for dy in [0.3,0.5,0.7] {
                let px=(((x+dx*w)*SIDE as f32) as usize).min(SIDE-1);
                let py=(((y+dy*h)*SIDE as f32) as usize).min(SIDE-1);
                if mask[py*SIDE+px]>0.5 {inside+=1;}
            }
        }
        if inside>=3 {hits+=1;}
        if hits>=2 {return Err("选区内有多张人脸，已停止处理。请撤销点选，改用画笔细选。".into());}
    }
    Ok(())
}

fn connected_person(classes:&[u8],x:usize,y:usize)->Result<Vec<f32>,String> {
    let seed=y*SIDE+x;
    if classes[seed]!=12 {return Err("未点中人物，请重新点击身体内部或改用画笔。".into());}
    let mut stack=vec![seed];
    let mut mask=vec![0.;SIDE*SIDE];
    let mut n=0;
    while let Some(i)=stack.pop(){
        if classes[i]!=12 || mask[i]>0. {continue;}
        mask[i]=1.;n+=1;
        if i%SIDE>0 {stack.push(i-1);}
        if i%SIDE+1<SIDE {stack.push(i+1);}
        if i>=SIDE {stack.push(i-SIDE);}
        if i+SIDE<mask.len(){stack.push(i+SIDE);}
    }
    if n>SIDE*SIDE/4 {return Err("选区过大或人物相连，请撤销点选并改用画笔。".into());}
    Ok(mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pedestrian_layer_selects_by_cropped_percentages_and_rejects_joined_faces(){
        use crate::local::{LocalLayer,Prepared};
        let target=ImageF::new(800,300);
        let mut people=People {
            classes: vec![0;SIDE*SIDE],
            faces: vec![[0.21,0.14,0.08,0.08],[0.71,0.14,0.08,0.08]],
        };
        for y in 48..164 {
            let row=&mut people.classes[y*SIDE..(y+1)*SIDE];
            row[92..164].fill(12);
            row[348..420].fill(12);
        }
        let left:LocalLayer=serde_json::from_str(r#"{"shape":"pedestrian","x":25,"y":20}"#).unwrap();
        assert!(left.shape.is_automatic() && left.shape.uses_scene());
        let center=|layer:&LocalLayer| Prepared::new(layer, target.w, target.h).center;
        let selected=people.plane(&target,center(&left)).unwrap();
        assert_eq!(selected.at(200.,60.),1.);
        assert_eq!(selected.at(600.,60.),0.);
        let right=LocalLayer{x:75.,..left.clone()};
        let other=people.plane(&target,center(&right)).unwrap();
        assert_eq!(other.at(200.,60.),0.);
        assert_eq!(other.at(600.,60.),1.);
        assert!(people.plane(&target,[400.,60.]).is_err());
        people.classes[100*SIDE+164..100*SIDE+348].fill(12);
        assert!(people.plane(&target,center(&left)).err().unwrap().contains("多张人脸"));
    }
    #[test]
    fn connected_people_do_not_go_to_the_fill_model_together(){
        let mut mask=vec![0.;SIDE*SIDE];
        let faces=[[0.21,0.1,0.15,0.17],[0.57,0.1,0.13,0.2]];
        for row in mask.chunks_mut(SIDE){row[..SIDE/2].fill(1.);}
        assert!(check_neighbours(&mask,faces.into_iter()).is_ok());
        mask.fill(1.);
        assert!(check_neighbours(&mask,faces.into_iter()).is_err());
    }

    #[test]
    fn pedestrian_selection_is_connected_and_rejects_the_background() {
        let mut labels=vec![0u8;SIDE*SIDE];
        for i in [21,22,23,30,31] {labels[i]=12;}
        let mask=connected_person(&labels,22,0).unwrap();
        assert_eq!(mask[21],1.);
        assert_eq!(mask[30],0.);
        assert!(connected_person(&labels,3,3).is_err());
        labels.fill(12);
        assert!(connected_person(&labels,3,3).is_err());
    }

    #[test]
    fn scene_classes_do_not_overlap_and_exclude_people() {
        let mut seen = [false; CLASSES];
        for &(shape, ids) in PARTS {
            assert!(shape.uses_scene() && shape.is_automatic());
            for &id in ids {
                assert!(!seen[id as usize]);
                seen[id as usize] = true;
            }
        }
        assert!(!seen[12]);
    }

    #[test]
    fn background_competes_with_sky_before_final_argmax() {
        let mut data = vec![0.; CLASSES * AREA];
        for x in 0..GRID {
            for y in 0..GRID {
                let class = if x < GRID/2 { 2 } else { 12 };
                data[class * AREA + y * GRID + x] = 4.;
            }
        }
        let result = labels(&data).unwrap();
        assert!(result.chunks_exact(SIDE).all(|r| r[0]==2 && r[255]==2 && r[256]==12 && r[511]==12));
        data[7] = f32::NAN;
        assert!(labels(&data).is_err());
    }
}

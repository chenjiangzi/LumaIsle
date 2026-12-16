//! Split a semantic clothing or portrait mask with positive and negative
//! clicks. Costs are evaluated on a bounded grid, not the full RAW frame.
use std::{cmp::Reverse, collections::BinaryHeap, sync::Arc};
use rayon::prelude::*;
use super::{segmentation::Plane, selection, ImageF, LocalLayer, Prepared, Shape};

// Geodesic Voronoi partition. A seam, contrasting fabric or a low-confidence
// bridge is more expensive to cross than a nearby point on the same jacket.
// The low bit breaks ties in favour of the excluded region.
fn partition(work:&ImageF, alpha:&[u8], settings:&LocalLayer) -> Result<Vec<bool>,String> {
    let (w,h)=(work.w,work.h);
    let clothes=settings.shape==Shape::Clothes;
    let floor=if clothes {104} else {16};
    if settings.include_points.is_empty() {return Err("请先点选目标人物。".into());}
    let mut queue=BinaryHeap::new();
    let mut distance=vec![u32::MAX;w*h];
    for (points,side) in [(&settings.include_points,1u32),(&settings.exclude_points,0u32)] {
        for &[x,y] in points {
            if !(0.0..=100.).contains(&x) || !(0.0..=100.).contains(&y) {
                return Err("人物标记超出当前画面，请重新点选。".into());
            }
            let pos=|v:f32,n:usize| ((v*0.01*n as f32) as usize).min(n-1);
            let i=pos(y,h)*w+pos(x,w);
            if alpha[i] < if clothes {136} else {100} {
                return Err(if clothes {"标记未落在衣服内，请点在衣身中央或改手绘。"}
                    else {"标记未落在人物内，请点在身体内部或改手绘。"}.into());
            }
            if distance[i]==side {continue;}
            if distance[i]!=u32::MAX {return Err("点选与排除位置重叠，请撤回最后一个点。".into());}
            distance[i]=side;
            queue.push(Reverse((side,i)));
        }
    }
    while let Some(Reverse((cost,i)))=queue.pop(){
        if distance[i]!=cost {continue;}
        let rgb=work.get(i);
        let mut visit=|j:usize|{
            if alpha[j]<floor || distance[j]<=cost {return;}
            let other=work.get(j);
            let step=(0..3).map(|k|(rgb[k]-other[k]).abs()).fold(0f32,f32::max);
            let penalty=(step.min(1.)*240.) as u32 + (255-alpha[j].min(alpha[i])) as u32/12;
            let next=cost+2*(4+penalty);
            if next<distance[j] {
                distance[j]=next;
                queue.push(Reverse((next,j)));
            }
        };
        if i%w>0 {visit(i-1);}
        if i%w+1<w {visit(i+1);}
        if i>=w {visit(i-w);}
        if i+w<w*h {visit(i+w);}
    }
    Ok(distance.into_iter().map(|d|d!=u32::MAX && d&1==1).collect())
}

// A clothing mask typically starts below the chin. Inspect the first clearly
// covered chest row rather than counting a coat further down the column.
fn check_faces(owner:&[bool],alpha:&[u8],w:usize,h:usize,clothes:bool,
               faces:impl Iterator<Item=[f32;4]>)->Result<(),String>{
    let mut count=0;
    for [x,y,fw,fh] in faces {
        let mut hit=false;
        let start=if clothes {0.95}else{0.32};
        for n in 0..if clothes{14}else{4} {
            let py=((y+fh*(start+n as f32*0.12))*h as f32) as usize;
            if py>=h {break;}
            let mut covered=0;
            let mut selected=0;
            for offset in [0.2,0.35,0.5,0.65,0.8] {
                let px=(((x+fw*offset)*w as f32) as usize).min(w-1);
                let i=py*w+px;
                if alpha[i]>=136 {
                    covered+=1;
                    if owner[i]{selected+=1;}
                }
            }
            if covered>=3 {
                hit=selected>=2;
                break;
            }
        }
        if hit {count+=1;}
        if count>=2 {
            return Err("选区仍连着多个人物，请在相邻人物身上添加排除点或改用手绘。".into());
        }
    }
    Ok(())
}

pub(super) fn prepare(img:&ImageF, layer:&mut Prepared, settings:&LocalLayer)->Result<(),String>{
    if !matches!(layer.shape,Shape::Clothes|Shape::Matte) {
        return Err("点选单人只适用于衣服和精细人像蒙版。".into());
    }
    let source=layer.part.as_ref().ok_or("缺少人物分区")?;
    let work=img.fit_within(768);
    let (w,h)=(work.w,work.h);
    let (sx,sy)=(img.w as f32/w as f32,img.h as f32/h as f32);
    let alpha:Vec<u8>=(0..w*h).map(|i|{
        let v=source.at((i%w) as f32*sx+0.5*sx,(i/w) as f32*sy+0.5*sy);
        (v*255.).round() as u8
    }).collect();
    let owner=partition(&work,&alpha,settings)?;
    let detector=crate::face::default_model().ok_or("点选单人需要 yunet.onnx 复核相邻人脸")?;
    let faces=crate::face::detect_faces(&work,&detector)?;
    check_faces(&owner,&alpha,w,h,settings.shape==Shape::Clothes,faces.into_iter().map(|f|f.bbox))?;
    refine(img,layer,settings,w,h,alpha,&owner);
    Ok(())
}

fn refine(img:&ImageF,layer:&mut Prepared,settings:&LocalLayer,w:usize,h:usize,
          mut alpha:Vec<u8>,owner:&[bool]){
    // Keep a compact veto map for the unselected subject. After morphology
    // it clips dilation and feathering before applying ordered brush edits.
    let mut veto=vec![0;w*h];
    for (i,a) in alpha.iter_mut().enumerate(){
        if owner[i]==layer.invert && *a>=if layer.invert {224} else {40} {veto[i]=255;}
        if !owner[i]{*a=0;}
    }
    let veto=Plane::new(veto,w,h,img);
    layer.part=Some(Arc::new(Plane::new(alpha,w,h,img)));
    let rows=std::mem::take(&mut layer.rows);
    selection::prepare(img,layer,settings,None);
    if layer.coverage.is_empty(){
        layer.rows=rows;
        return;
    }
    layer.coverage.par_chunks_mut(img.w).enumerate().for_each(|(y,row)|{
        for (x,a) in row.iter_mut().enumerate(){
            if *a!=0 && veto.at(x as f32+0.5,y as f32+0.5)>0. { *a=0; }
            if let Some(&[lo,hi])=rows.get(y).and_then(|v|v.get(x)){*a=(*a).clamp(lo,hi);}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::BrushStroke;

    #[test]
    fn touching_jackets_need_a_negative_point_and_remain_separate_after_dilation(){
        let (w,h)=(100,80);
        let mut work=ImageF::new(w,h);
        let mut alpha=vec![0;w*h];
        for y in 30..h {
            for x in 5..95 {
                let i=y*w+x;
                work.set(i,if x<48 {[0.1;3]}else{[0.9;3]});
                alpha[i]=255;
            }
        }
        let faces=[[0.14,0.12,0.19,0.25],[0.65,0.12,0.19,0.25]];
        let mut layer=LocalLayer{shape:Shape::Clothes,include_points:vec![[20.,65.]],
            edge_shift:60.,edge_feather:15.,..Default::default()};
        let joined=partition(&work,&alpha,&layer).unwrap();
        assert!(check_faces(&joined,&alpha,w,h,true,faces.into_iter()).is_err());
        layer.exclude_points.push([63.,65.]);
        let left=partition(&work,&alpha,&layer).unwrap();
        check_faces(&left,&alpha,w,h,true,faces.into_iter()).unwrap();
        assert!(left[50*w+47] && !left[50*w+48]);
        layer.strokes.push(BrushStroke{radius:5.,feather:0.,erase:true,points:vec![[20.,65.]]});
        let mut built=Prepared::new(&layer,w,h);
        refine(&work,&mut built,&layer,w,h,alpha,&left);
        assert_eq!(built.coverage[52*w+20],0);
        assert_eq!(built.coverage[52*w+35],255);
        for row in built.coverage.chunks_exact(w).skip(30){assert!(row[48..95].iter().all(|&a|a==0));}
    }

    #[test]
    fn disconnected_foreground_and_ambiguous_marks_are_checked(){
        let work=ImageF::new(40,20);
        let mut alpha=vec![255;800];
        for row in alpha.chunks_exact_mut(40){row[20..24].fill(0);}
        let mut layer=LocalLayer{shape:Shape::Matte,invert:true,include_points:vec![[10.,50.]],
            edge_shift:60.,..Default::default()};
        let owner=partition(&work,&alpha,&layer).unwrap();
        let mut p=Prepared::new(&layer,40,20);
        refine(&work,&mut p,&layer,40,20,alpha.clone(),&owner);
        assert_eq!(p.coverage[19],0);
        assert_eq!(p.coverage[36],255);
        layer.exclude_points.push([10.,50.]);
        assert!(partition(&work,&alpha,&layer).is_err());
        layer.exclude_points.clear();
        layer.include_points[0]=[54.,50.];
        assert!(partition(&work,&alpha,&layer).is_err());
        let json=serde_json::to_string(&LocalLayer::default()).unwrap();
        assert!(!json.contains("include_points") && !json.contains("exclude_points"));
        assert_eq!(serde_json::from_str::<LocalLayer>(&serde_json::to_string(&layer).unwrap()).unwrap(),layer);
    }
}

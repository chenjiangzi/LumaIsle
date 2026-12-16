//! Shape only hair belonging to the selected face. Work in forehead-to-chin
//! units and pull real pixels from the input, without warping the entire ROI.
use super::{FaceEdit, ImageF};
use crate::{color::smoothstep, liquify::sample};

/// Keep unthresholded hair, background and face probabilities together. The
/// outer silhouette and the hairline need opposite protections at the edge.
fn classes(img: &ImageF) -> Result<ImageF,String> {
    let model = crate::local::segmentation_model().ok_or("头发塑形缺少 selfie_multiclass.onnx")?;
    let outputs = crate::onnx::run(&model,[1,256,256,3],img.resize(256,256).data)?;
    let (_,data,_) = outputs.iter().find(|(_,v,d)| d.as_slice()==[1,256,256,6] && v.len()==256*256*6)
        .ok_or("头发分区模型输出尺寸不正确")?;
    let mut map = ImageF::new(256,256);
    for (i,v) in data.chunks_exact(6).enumerate() {
        let peak = v.iter().copied().fold(f32::NEG_INFINITY,f32::max);
        let weights: [f32;6] = std::array::from_fn(|k| (v[k]-peak).exp());
        let total: f32 = weights.iter().sum();
        if total.is_finite() && total>0. {
            map.set(i,[weights[1]/total,weights[0]/total,weights[3]/total]);
        }
    }
    Ok(map)
}

pub(super) fn shape(
    img: &ImageF, lm: &[[f32;2]], face: &[f32], edit: &FaceEdit,
    put: impl FnMut(usize,f32,f32,f32),
) -> Result<(),String> {
    let pixel = |i:usize| [lm[i][0]*img.w as f32,lm[i][1]*img.h as f32];
    let [fx,fy] = pixel(10);
    let [cx,cy] = pixel(152);
    let size = (fx-cx).hypot(fy-cy);
    if !size.is_finite() || size<48. || size>img.w.max(img.h) as f32 { return Ok(()); }
    let up = [(fx-cx)/size,(fy-cy)/size];
    let head = Head { origin:[fx,fy], up, size };
    let amount = [edit.hair_lift,edit.hair_sides,edit.hairline_fill].map(|v| v.clamp(0.,100.)*0.01);
    head.warp(img,face,&classes(img)?,amount,put);
    Ok(())
}

struct Head {
    origin: [f32;2],
    up: [f32;2],
    size: f32,
}

impl Head {
    fn warp(&self,img:&ImageF,face:&[f32],map:&ImageF,amount:[f32;3],mut put:impl FnMut(usize,f32,f32,f32)) {
        let (w,h) = (img.w,img.h);
        let [ux,uy] = self.up;
        let [fx,fy] = self.origin;
        let size = self.size;
        let [lift,sides,fill] = amount;
        let (mx,my) = (map.w as f32/w as f32,map.h as f32/h as f32);
        let confidence = |x:f32,y:f32| sample(map,(x+0.5)*mx-0.5,(y+0.5)*my-0.5);
        for (i,&skin) in face.iter().enumerate() {
            if skin>=0.12 { continue; }
            let (x,y) = ((i%w) as f32,(i/w) as f32);
            let (dx,dy) = ((x-fx)/size,(y-fy)/size);
            let up = dx*ux+dy*uy;
            let across = -dx*uy+dy*ux;
            let side = across.abs();
            if !(-0.62..0.50).contains(&up) || side>=0.68 { continue; }
            // Fixed roots under the crown. At full strength the outer edge
            // moves at most 5.5% of the face height up or 4% to either side.
            let crown = lift*smoothstep(0.07,0.25,up)*(1.-smoothstep(0.34,0.50,up))
                *(1.-smoothstep(0.18,0.48,side));
            let width = sides*smoothstep(0.26,0.48,side)*(1.-smoothstep(0.53,0.68,side))
                *smoothstep(-0.62,-0.28,up)*(1.-smoothstep(0.02,0.27,up));
            let fringe = fill*smoothstep(-0.04,0.035,up)*(1.-smoothstep(0.09,0.20,up))
                *(1.-smoothstep(0.22,0.36,side));
            let du = size*(0.042*fringe-0.055*crown);
            let ds = -size*0.04*width*across.signum();
            if du.abs()+ds.abs()<0.02 { continue; }
            let (sx,sy) = (x+ux*du-uy*ds,y+uy*du+ux*ds);
            let border = |x:f32,y:f32| x.min(y).min(w as f32-1.-x).min(h as f32-1.-y);
            let edge = border(x,y).min(border(sx,sy));
            if edge<1. || face[sy.round() as usize*w+sx.round() as usize]>=0.12 { continue; }
            let hair = confidence(sx,sy)[0];
            if hair<=0.48 { continue; }
            let [strand,bg,forehead] = confidence(x,y);
            // The silhouette may cover nearby background but never skin,
            // clothes or accessories. Filling only reaches the forehead edge.
            let target = if du>0. {strand+forehead} else {strand+bg};
            let weight = smoothstep(0.48,0.82,hair)*smoothstep(0.57,0.88,target)
                *(1.-smoothstep(0.01,0.12,skin))*smoothstep(1.,(0.035*size).max(2.),edge);
            if weight>0. { put(i,sx,sy,weight); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_controls_move_hair_without_sampling_face_or_background() {
        let mut img = ImageF::new(200,240);
        let mut map = ImageF::new(200,240);
        let mut face = vec![0.;img.n()];
        for (i,f) in face.iter_mut().enumerate() {
            let (x,y) = (i%200,i/200);
            let hair = (50..150).contains(&x) && (50..120).contains(&y)
                && (y<72 || !(61..139).contains(&x));
            let skin = !hair && (61..139).contains(&x) && y>=72;
            if skin && y>=80 { *f=1.; }
            map.set(i,if hair {[1.,0.,0.]} else if skin {[0.,0.,1.]} else {[0.,1.,0.]});
            img.set(i,if hair {[0.1;3]} else {[0.8;3]});
        }
        let head = Head {origin:[100.,80.],up:[0.,-1.],size:100.};
        let run = |amount,map:&ImageF| {
            let mut out = img.clone();
            head.warp(&img,&face,map,amount,|i,x,y,a| {
                assert_eq!(face[i],0.);
                let v = sample(&img,x,y)[0];
                out.set(i,[img.get(i)[0]+a*(v-img.get(i)[0]);3]);
            });
            out
        };
        let top=run([1.,0.,0.],&map);
        let side=run([0.,1.,0.],&map);
        let fill=run([0.,0.,1.],&map);
        for (image,expected) in [(&top,[true,false,false]),(&side,[false,true,false]),(&fill,[false,false,true])] {
            let dark = [47*200+100,95*200+48,74*200+100].map(|i| image.get(i)[0]<0.3);
            assert_eq!(dark,expected);
            assert_eq!(image.get(95*200+151),image.get(95*200+48));
            assert_eq!(image.get(80*200+100),img.get(80*200+100));
            assert_eq!(image.get(37*200+100),img.get(37*200+100));
        }
        assert_eq!(run([0.;3],&map).data,img.data);
        assert_eq!(run([1.;3],&ImageF::new(256,256)).data,img.data);
        // Keep a hat/obstruction even when hair is available behind it.
        map.set(47*200+100,[0.;3]);
        assert_eq!(run([1.;3],&map).get(47*200+100),[0.8;3]);
    }
}

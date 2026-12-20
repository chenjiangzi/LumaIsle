//! Photo-bound, independently editable face recipes. The face boxes and edits
//! travel with the project's spatial tools, never with a general colour preset.
use crate::{crop::Crop, image::ImageF, makeup, params::Params, reshape, skin};
use serde::{Serialize,Deserialize};

#[path = "people_detail.rs"]
mod detail;
#[path="people_protection.rs"]
pub mod protection;
#[path = "people_hair.rs"]
mod hair;
#[path = "people_expression.rs"]
mod expression;
pub use expression::EyeReference;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FaceEdit {
    pub bbox: [f32;4],
    pub frame: Crop,
    pub enabled: bool,
    pub paused: bool,
    pub restore: f32,
    pub hair_fill: f32,
    pub hair_lift: f32,
    pub hair_sides: f32,
    pub hairline_fill: f32,
    pub smooth: f32,
    pub pore_balance:f32,
    pub forehead_lines:f32,
    #[serde(default)]
    pub protect_occlusion:bool,
    #[serde(default,skip_serializing_if="std::ops::Not::not")]
    pub protect_hands:bool,
    #[serde(default,skip_serializing_if="std::ops::Not::not")]
    pub protect_glasses:bool,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub shield:Vec<crate::local::BrushStroke>,
    pub brighten: f32,
    pub shadow: f32,
    pub shine: f32,
    pub teeth: f32,
    pub eyes: f32,
    pub jaw: f32,
    pub slim: f32,
    pub eye_size: f32,
    pub smile: f32,
    pub teeth_even: f32,
    pub teeth_detail: f32,
    pub chin_crease: f32,
    pub blink_repair: f32,
    /// 0 only detected blinks, 1 image-left, 2 image-right, 3 both.
    pub blink_side: u8,
    pub eye_open: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eye_reference: Option<EyeReference>,
    pub lips: f32,
    pub blush: f32,
    pub brows: f32,
    pub redness: f32,
    pub lip_texture: f32,
    pub teeth_yellow: f32,
    pub sclera_clear: f32,
    pub catchlight: f32,
    pub catchlight_x: f32,
    pub catchlight_y: f32,
    pub iris_light: f32,
    pub sclera_light: f32,
    pub eyes_unlinked: bool,
    pub right_catchlight: f32,
    pub right_iris_light: f32,
    pub right_sclera_light: f32,
}

impl Default for FaceEdit {
    fn default() -> Self {
        Self { bbox: [0.;4], frame: Crop::FULL, enabled:true, paused:false, restore:0., hair_fill:0.,
            hair_lift:0., hair_sides:0., hairline_fill:0.,
            smooth:0., pore_balance:0., forehead_lines:0., protect_occlusion:false,protect_hands:false,protect_glasses:false,shield:Vec::new(), brighten:0., shadow:0., shine:0., teeth:0., eyes:0., jaw:0.,
            slim:0., eye_size:0., lips:0., blush:0., brows:0.,
            smile:0., teeth_even:0., teeth_detail:0., chin_crease:0.,
            blink_repair:0., blink_side:0, eye_open:0., eye_reference:None,
            redness:0., lip_texture:0., teeth_yellow:0., sclera_clear:0., catchlight:0.,
            catchlight_x:0., catchlight_y:0., iris_light:0., sclera_light:0., eyes_unlinked:false,
            right_catchlight:0., right_iris_light:0., right_sclera_light:0. }
    }
}

impl FaceEdit {
    pub fn active(&self) -> bool {
        self.enabled && !self.paused && *self != Self {
            bbox:self.bbox, frame:self.frame, eye_reference:self.eye_reference.clone(),
            blink_side:self.blink_side, protect_occlusion:self.protect_occlusion,protect_hands:self.protect_hands,protect_glasses:self.protect_glasses,shield:self.shield.clone(), ..Self::default()
        }
    }
    pub fn check_frame(&mut self, frame: Crop) {
        // Stale coordinates could otherwise modify another face after a crop.
        self.paused = Crop { source_aspect:0., ..self.frame } != Crop { source_aspect:0., ..frame };
    }
    pub fn matches(&self, bbox: [f32;4]) -> bool {
        if self.paused {return false;}
        let [x,y,w,h]=self.bbox;
        let [a,b,c,d]=bbox;
        let area = ((x+w).min(a+c)-x.max(a)).max(0.)*((y+h).min(b+d)-y.max(b)).max(0.);
        area > 0.50*(w*h+c*d-area)
    }
}

/// Reuse the iris geometry, eyelid mask and closed-eye checks of per-person retouching.
pub(crate) fn catchlight(roi: &mut ImageF, lm: &[[f32; 2]], intensity: f32, angle: f32) {
    let (s,c) = angle.to_radians().sin_cos();
    detail::apply(roi, lm, &FaceEdit { catchlight: intensity, catchlight_x: 36.25+c*55.,
        catchlight_y: 37.5-s*55., ..Default::default() });
}

// Use the same set of detected boxes when a neighbour is edited, disabled or
// absent from the recipe. Otherwise the last face in the stack can overwrite
// the first one where their feathered masks meet.
fn ownership(boxes:&[[f32;4]], current:usize, x:f32, y:f32)->f32 {
    let distance=|[left,top,w,h]:[f32;4]| {
        ((x-left)/w.max(1e-5)-0.5).powi(2)+((y-top)/h.max(1e-5)-0.5).powi(2)
    };
    let own=distance(boxes[current]);
    let mut nearest=f32::INFINITY;
    for (idx,b) in boxes.iter().enumerate() {
        if idx==current {continue;}
        nearest=nearest.min(distance(*b));
    }
    if nearest.is_infinite() {return 1.;}
    crate::color::smoothstep(0.,0.065,nearest-own)
}

// A mesh fitted to a partially obscured face can extend onto an arm or an
// adjacent forehead. Keep colour/detail edits within the selected box, and
// leave a soft unedited band around other detections. Reshaping and hair
// reconstruction legitimately operate beyond the box.
fn signed_edge([left,top,width,height]:[f32;4], x:f32, y:f32) -> f32 {
    let u=(x-left)/width.max(1e-5);
    let v=(y-top)/height.max(1e-5);
    u.min(1.-u).min(v.min(1.-v))
}

fn neighbour_guard(boxes:&[[f32;4]], current:usize, x:f32, y:f32) -> f32 {
    let mut weight=1.;
    for (idx,other) in boxes.iter().enumerate() {
        if current==idx {continue;}
        weight*=crate::color::smoothstep(0.045,0.11,-signed_edge(*other,x,y));
    }
    weight
}

pub(crate) fn detail_guard(bbox:[f32;4], boxes:&[[f32;4]], current:usize, x:f32, y:f32) -> f32 {
    crate::color::smoothstep(0.,0.055,signed_edge(bbox,x,y))*neighbour_guard(boxes,current,x,y)
}

/// Metering and rendering must give the occlusion model the same context.
pub(crate) fn face_roi(image: &ImageF, [x,y,w,h]: [f32;4]) -> Option<[usize;4]> {
    let x0=((x-0.50*w)*image.w as f32).max(0.) as usize;
    let y0=((y-0.62*h)*image.h as f32).max(0.) as usize;
    let x1=(((x+1.50*w)*image.w as f32).ceil() as usize).min(image.w);
    let y1=(((y+1.46*h)*image.h as f32).ceil() as usize).min(image.h);
    if x1<=x0.saturating_add(7) || y1<=y0.saturating_add(7) {return None;}
    Some([x0,y0,x1-x0,y1-y0])
}

/// A tight crop sometimes classifies an occluded cheek as background.
/// Retry only near-empty masks with more shoulder and head context. The
/// fallback always stays behind the original face outline and neighbour guards.
pub(crate) fn visible_subject(image:&ImageF,roi:&ImageF,origin:[usize;2],face:[f32;4])
    ->Result<impl Fn(usize,usize)->f32+Sync,String>{
    let [ox,oy]=origin;
    let primary=crate::local::visible_face(roi)?;
    let [x,y,w,h]=face;
    let [left,top,width,height]=[x*image.w as f32,y*image.h as f32,w*image.w as f32,h*image.h as f32];
    let coverage=|at:&dyn Fn(usize,usize)->f32| {
        let mut hits=0;
        for j in 0..16{for i in 0..16{
            let a=(left+width*(i as f32+0.5)/16.) as usize;
            let b=(top+height*(j as f32+0.5)/16.) as usize;
            if at(a.saturating_sub(ox),b.saturating_sub(oy))>0.55 {hits+=1;}
        }}
        hits
    };
    let mut fallback=None;
    if coverage(&primary)<16 {
        let ax=(left-width*1.25).floor().max(0.);
        let ay=(top-height*1.355).floor().max(0.);
        let bw=(left+width*2.25).min(image.w as f32).floor()-ax;
        let bh=(top+height*2.355).min(image.h as f32).floor()-ay;
        if bw>=16. && bh>=16.{
            // Bound scratch space on full-resolution photographs.
            let (tw,th)=(bw.min(768.)as usize,bh.min(768.)as usize);
            let mut context=ImageF::new(tw,th);
            let (sx,sy)=(bw/tw as f32,bh/th as f32);
            for j in 0..th{ for i in 0..tw{
                context.set(j*tw+i,crate::liquify::sample(image,
                    ax+(i as f32+0.5)*sx-0.5,ay+(j as f32+0.5)*sy-0.5));
            }}
            let wide=crate::local::visible_face(&context)?;
            let sample=move |i:usize,j:usize| {
                let a=(((ox+i) as f32+0.5-ax)/sx)as usize;
                let b=(((oy+j) as f32+0.5-ay)/sy)as usize;
                crate::color::smoothstep(0.36,0.91,wide(a,b))
            };
            if (30..=222).contains(&coverage(&sample)){fallback=Some(sample);}
        }
    }
    Ok(move|x,y| match &fallback{Some(wide)=>wide(x,y),None=>primary(x,y)})
}

/// The exclusive owner of these cached detections is one short-lived set of
/// portrait trials. The image cannot change while this immutable borrow lives.
pub(crate) struct TrialFrame<'a>{
    image:&'a ImageF,
    detections:Option<Vec<[f32;4]>>,
    geometry:Vec<Geometry>,
}
struct Geometry{
    bbox:[f32;4],
    mesh:Vec<[f32;2]>,
    visible:Option<Box<dyn Fn(usize,usize)->f32+Sync>>,
    hands:Option<crate::hands::Guard>,
    glasses:Option<crate::eyewear::Guard>,
}
impl<'a> TrialFrame<'a>{
    pub(crate) fn new(image:&'a ImageF)->Self{Self{image,detections:None,geometry:vec![]}}
    pub(crate) fn apply(&mut self,faces:&[FaceEdit])->Result<Option<ImageF>,String>{
        self.draw(faces,true)
    }
    fn draw(&mut self,faces:&[FaceEdit],cache:bool)->Result<Option<ImageF>,String>{
    let image=self.image;
    if !faces.iter().any(FaceEdit::active) { return Ok(None); }
    let model = crate::facemesh::default_model().ok_or("分人精修缺少 facemesh.onnx")?;
    if self.detections.is_none(){
        self.detections=Some(if let Some(detector)=crate::face::default_model() {
            crate::face::detect_faces(&image.fit_within(1100),&detector)?.into_iter().map(|f|f.bbox).collect()
        }else{Vec::new()});
    }
    let mut boxes=self.detections.clone().unwrap_or_default();
    for edit in faces.iter().filter(|e|e.active()) {
        if !boxes.iter().any(|b|edit.matches(*b)){boxes.push(edit.bbox);}
    }
    let mut out=image.clone_par();
    for edit in faces.iter().filter(|e|e.active()) {
        let [x,y,w,h]=edit.bbox;
        if !edit.bbox.iter().all(|v| (0.0..=1.).contains(v)) || w<=0. || h<=0. {
            return Err("分人精修的人脸框无效，请重新选择人脸".into());
        }
        let Some([x0,y0,rw,rh])=face_roi(image, edit.bbox) else {continue;};
        let Some(id)=boxes.iter().position(|b|edit.matches(*b)) else {continue};
        let painted=if edit.shield.is_empty(){None}else{
            protection::View::for_frame(image.w,image.h,edit.bbox).map(|frame|protection::Mask::new(frame,&edit.shield))
        };
        let allowed=|i:usize| painted.as_ref().map_or(1.,|mask|1.-mask.amount(x0+i%rw,y0+i/rw));
        let expression = edit.smile!=0. || edit.teeth_detail!=0. || edit.teeth_even>0.
            || edit.blink_repair>0. || edit.eye_open>0.;
        let protect_edges=edit.slim==0. && edit.jaw==0. && edit.eye_size==0. && edit.hair_fill==0.
            && (edit.protect_occlusion || edit.forehead_lines>0. || edit.pore_balance>0. || edit.redness>0. || edit.teeth_yellow>0. || edit.lip_texture>0. || edit.catchlight>0.
                || edit.sclera_clear>0. || edit.iris_light!=0. || edit.sclera_light!=0. || edit.eyes_unlinked);
        let protection=|i:usize| {
            let x=(x0 as f32+(i%rw) as f32+0.5)/image.w as f32;
            let y=(y0 as f32+(i/rw) as f32+0.5)/image.h as f32;
            let guard=if protect_edges {detail_guard(edit.bbox,&boxes,id,x,y)} else {1.};
            allowed(i)*if boxes.len()==1 {guard} else {guard*ownership(&boxes,id,x,y)}
        };
        let mut roi=image.crop(x0,y0,rw,rh);
        let bbox=[(x*image.w as f32-x0 as f32)/rw as f32,(y*image.h as f32-y0 as f32)/rh as f32,
            w*image.w as f32/rw as f32,h*image.h as f32/rh as f32];
        let index=match self.geometry.iter().position(|entry|entry.bbox==edit.bbox){
            Some(i)=>i,
            None=>{
                if !cache {self.geometry.clear();}
                self.geometry.push(Geometry{bbox:edit.bbox,mesh:crate::facemesh::landmarks(&roi,bbox,&model)?,visible:None,hands:None,glasses:None});
                self.geometry.len()-1
            }
        };
        let data=&mut self.geometry[index];
        if edit.protect_occlusion && data.visible.is_none(){
            data.visible=Some(Box::new(visible_subject(image,&roi,[x0,y0],edit.bbox)?));
        }
        if edit.protect_hands && data.hands.is_none(){
            data.hands=Some(crate::hands::Guard::for_face(image,edit.bbox)?);
        }
        if edit.protect_glasses && data.glasses.is_none(){
            data.glasses=Some(crate::eyewear::Guard::detect(image,edit.bbox)?);
        }
        let glasses=data.glasses.as_ref().filter(|_|edit.protect_glasses);
        let lm=&data.mesh;
        let visible=data.visible.as_ref().filter(|_|edit.protect_occlusion);
        let hands=data.hands.as_ref().filter(|_|edit.protect_hands);
        let mut hull:Vec<_>=makeup::FACE_OVAL.iter().map(|&n| [lm[n][0]*rw as f32,lm[n][1]*rh as f32]).collect();
        let softness=(w*image.w as f32*0.027).max(0.7);
        let face_mask=makeup::polygon_mask(rw,rh,&hull,softness);
        let positive=|v:f32|v.clamp(0.,100.);
        crate::face_restore::restore(&mut roi,lm,edit.restore)?;
        if edit.hair_fill>0. {
            if let Some(filled)=crate::hair_fill::fill(&roi,lm,positive(edit.hair_fill))? {
                // The hair mask extends outside the oval, so composite it separately.
                for i in 0..rw*rh {
                    if filled.get(i)!=roi.get(i) {
                        let j=(y0+i/rw)*image.w+x0+i%rw;
                        let weight=protection(i);
                        if weight>0. {
                            let old=image.get(j);
                            out.set(j,std::array::from_fn(|c|old[c]+weight*(filled.get(i)[c]-old[c])));
                        }
                    }
                }
                roi=filled;
            }
        }
        if edit.hair_lift>0. || edit.hair_sides>0. || edit.hairline_fill>0. {
            // Protect both the sampled strand and its destination in a group.
            // Keep this independent of the tighter facial-detail clipping.
            let guard=|u:f32,v:f32| {
                if boxes.len()==1 { return 1.; }
                let x=(x0 as f32+u+0.5)/image.w as f32;
                let y=(y0 as f32+v+0.5)/image.h as f32;
                ownership(&boxes,id,x,y)*neighbour_guard(&boxes,id,x,y)
            };
            hair::shape(&roi,lm,&face_mask,edit,|i,sx,sy,weight| {
                let weight=weight*allowed(i)*guard((i%rw) as f32,(i/rw) as f32).min(guard(sx,sy));
                if weight<=0. {return;}
                let j=(y0+i/rw)*image.w+x0+i%rw;
                let old=out.get(j);
                let donor=crate::liquify::sample(&roi,sx,sy);
                out.set(j,std::array::from_fn(|c| old[c]+weight*(donor[c]-old[c])));
            })?;
        }
        let keep_eyes=(edit.protect_occlusion || edit.pore_balance>0.)
            && [edit.pore_balance,edit.smooth,edit.redness,edit.brighten,edit.shadow,edit.shine].iter().any(|&v|v>0.);
        let eyes=keep_eyes.then(||crate::texture::EyeGuard::capture(&roi,&lm));
        let mut params=Params::default();
        for (name,value) in [
            ("guided_filter_v",edit.smooth),("brightening_skin_tone_value",edit.brighten),
            ("portrait_shadow",edit.shadow),("portrait_shine",edit.shine),
            ("portrait_teeth",edit.teeth),("portrait_eye_detail",edit.eyes),("portrait_jaw",edit.jaw),
        ] {
            if value>0. {params.set_f32(name,positive(value));}
        }
        if edit.smooth>0. || edit.brighten>0. {
            if let Some(next)=skin::apply(&roi,&skin::Skin::from_params(&params)) {
                for (i,&weight) in face_mask.iter().enumerate() {
                    if weight<=0. {continue;}
                    let a=roi.get(i);
                    let b=next.get(i);
                    roi.set(i,std::array::from_fn(|c| a[c]+weight*(b[c]-a[c])));
                }
            }
        }
        if edit.pore_balance>0.{
            crate::texture::preserve_pores(&mut roi,lm,&face_mask,positive(edit.pore_balance)*0.01);
        }
        if edit.forehead_lines>0.{
            crate::texture::soften_forehead(&mut roi,lm,positive(edit.forehead_lines)*0.01);
        }
        if let Some(eyes)=eyes {
            if edit.redness>0. {
                detail::apply(&mut roi,lm,&FaceEdit{redness:edit.redness,..FaceEdit::default()});
            }
            if edit.shadow>0. || edit.shine>0. {
                let mut light=Params::default();
                light.set_f32("portrait_shadow",positive(edit.shadow));
                light.set_f32("portrait_shine",positive(edit.shine));
                if let Some(next)=crate::portrait::apply(&roi,lm,&light){roi=next;}
                params.set_f32("portrait_shadow",0.);
                params.set_f32("portrait_shine",0.);
            }
            eyes.restore(&mut roi);
            detail::apply(&mut roi,lm,&FaceEdit{redness:0.,..edit.clone()});
        }else{
            detail::apply(&mut roi,lm,edit);
        }
        if let Some(next)=crate::portrait::apply(&roi,lm,&params) {roi=next;}
        if edit.lips>0. {
            let mask=makeup::lips_mask_from(lm,rw,rh);
            if let Some(next)=makeup::apply_lipstick(&roi,&mask,10.,positive(edit.lips)){roi=next;}
        }
        if edit.blush>0. {
            let mask=makeup::blush_mask_from(lm,rw,rh);
            if let Some(next)=makeup::apply_blush(&roi,&mask,10.,positive(edit.blush)){roi=next;}
        }
        if edit.brows>0. {
            let mask=makeup::brows_mask_soft_from(lm,rw,rh);
            if let Some(next)=makeup::apply_brow(&roi,&mask,10.,positive(edit.brows)){roi=next;}
        }
        if expression {
            expression::apply(&mut roi,lm,edit,|i| {
                let x=(x0 as f32+(i%rw) as f32+0.5)/image.w as f32;
                let y=(y0 as f32+(i/rw) as f32+0.5)/image.h as f32;
                detail_guard(edit.bbox,&boxes,id,x,y)
            });
        }
        if edit.slim!=0. || edit.eye_size!=0. {
            if let Some(anchors)=reshape::Anchors::from_landmarks(&lm) {
                for (key,value) in [("thin_face_left",edit.slim),("thin_face_right",edit.slim),
                    ("left_eye_big_value",edit.eye_size),("right_eye_big_value",edit.eye_size)] {
                    params.set_f32(key,value.clamp(-100.,100.));
                }
                let pushes=reshape::strokes(&params,&anchors,[rw as f32,rh as f32]);
                let warp=crate::liquify::Liquify { pushes,..Default::default() };
                if let Some(next)=crate::liquify::apply(&roi,&warp){roi=next;}
            }
        }
        let mask=if edit.slim!=0. || edit.jaw>0. {
            for pt in &mut hull {
                pt[0]+=0.18*(pt[0]-lm[4][0]*rw as f32);
                if edit.jaw>0. && pt[1]>lm[14][1]*rh as f32 {
                    pt[1]+=0.32*(pt[1]-lm[14][1]*rh as f32);
                }
            }
            makeup::polygon_mask(rw,rh,&hull,softness)
        } else {face_mask};
        for (i,&weight) in mask.iter().enumerate() {
            if weight<=0. {continue;}
            let j=(y0+i/rw)*image.w+x0+i%rw;
            let old=image.get(j);
            let edited=roi.get(i);
            if old!=edited {
                let hand=hands.map_or(1.,|guard|guard.visibility(x0+i%rw,y0+i/rw));
                let frame=glasses.map_or(1.,|guard|guard.visibility(x0+i%rw,y0+i/rw));
                let weight=weight*frame*hand*protection(i)*visible.map_or(1.,|mask|mask(i%rw,i/rw));
                if weight<=0. {continue;}
                out.set(j,std::array::from_fn(|c| old[c]+weight*(edited[c]-old[c])));
            }
        }
        if edit.chin_crease>0. {
            // The fold lies below the face oval. Apply its own narrow mask,
            // and preserve adjacent faces even where neck and face overlap.
            expression::chin(&roi,lm,positive(edit.chin_crease)*0.01,|i,delta| {
                let x=(x0 as f32+(i%rw) as f32+0.5)/image.w as f32;
                let y=(y0 as f32+(i/rw) as f32+0.5)/image.h as f32;
                let hand=hands.map_or(1.,|guard|guard.visibility(x0+i%rw,y0+i/rw));
                let weight=ownership(&boxes,id,x,y)*neighbour_guard(&boxes,id,x,y)*hand*allowed(i);
                if weight<=0. {return;}
                let j=(y0+i/rw)*image.w+x0+i%rw;
                out.set(j,out.get(j).map(|v|crate::image::clamp01(v+delta*weight)));
            });
        }
    }
    Ok(Some(out))
    }
}

pub(crate) fn apply(image:&ImageF,faces:&[FaceEdit])->Result<Option<ImageF>,String>{
    TrialFrame::new(image).draw(faces,false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn facial_detail_does_not_colour_occluders_or_neighbouring_faces() {
        let boxes=[[0.38,0.20,0.14,0.20],[0.48,0.20,0.14,0.20]];
        assert_eq!(detail_guard(boxes[0],&boxes,0,0.35,0.27),0.);
        assert_eq!(detail_guard(boxes[1],&boxes,1,0.50,0.23),0.);
        assert_eq!(detail_guard(boxes[0],&boxes,0,0.49,0.31),0.);
        assert_eq!(detail_guard(boxes[0],&boxes,0,0.43,0.30),1.);
        let near=detail_guard(boxes[0],&boxes,0,0.384,0.30);
        assert!(near>0. && near<1.);
    }
    #[test]
    fn nearby_faces_never_both_contribute_at_one_pixel() {
        let boxes=[[0.44,0.14,0.069,0.118],[0.497,0.167,0.082,0.121]];
        for y in 140..290 {
            for x in 440..580 {
                let a=ownership(&boxes,0,x as f32/1000.,y as f32/1000.);
                let b=ownership(&boxes,1,x as f32/1000.,y as f32/1000.);
                assert_eq!(a*b,0.);
            }
        }
        assert_eq!(ownership(&boxes,0,0.47,0.20),1.);
        assert_eq!(ownership(&boxes,1,0.47,0.20),0.);
    }
    #[test]
    fn independent_faces_pause_on_reframe_and_survive_project_save() {
        let mut first=FaceEdit {bbox:[0.1,0.1,0.2,0.3],brighten:44.,..Default::default()};
        let second=FaceEdit {bbox:[0.6,0.1,0.2,0.3],slim:55.,hair_lift:47.,hair_sides:33.,hairline_fill:26.,..Default::default()};
        assert!(!first.matches(second.bbox));
        assert!(first.matches([0.11,0.1,0.2,0.3]));
        first.check_frame(Crop {flip_h:true,..Crop::FULL});
        assert!(!first.active());
        first.check_frame(Crop::FULL);
        assert!(first.active());
        let mut p=crate::project::Project::default();
        p.liquify.faces=vec![first,second];
        p.liquify.clear_warp();
        let s=serde_json::to_string(&p).unwrap();
        let q:crate::project::Project=serde_json::from_str(&s).unwrap();
        assert_eq!(q.liquify.faces,p.liquify.faces);
        assert!(!q.liquify.is_identity());
        assert!(apply(&ImageF::new(4,4),&[FaceEdit::default()]).unwrap().is_none());
    }
}

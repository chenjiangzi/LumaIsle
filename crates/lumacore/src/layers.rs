//! Image layers in post-crop coordinates. Keep the linked asset paths and
//! transforms in the project, without embedding pixel buffers in undo history.
use std::{borrow::Cow, path::PathBuf, sync::{Arc, Mutex}};
use serde::{Serialize,Deserialize};
use crate::image::{clamp01,ImageF};
use image::RgbaImage;

#[derive(Debug,Clone,Copy,Default,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum Blend {
    #[default]
    Normal, Multiply, Screen, Overlay, SoftLight, Darken, Lighten,
}
impl Blend {
    pub const ALL:[Self;7]=[Self::Normal,Self::Multiply,Self::Screen,Self::Overlay,Self::SoftLight,Self::Darken,Self::Lighten];
    pub fn label(self)->&'static str {
        match self {
            Self::Normal=>"正常",Self::Multiply=>"正片叠底",Self::Screen=>"滤色",Self::Overlay=>"叠加",
            Self::SoftLight=>"柔光",Self::Darken=>"变暗",Self::Lighten=>"变亮"
        }
    }
    pub(crate) fn psd(self)->&'static [u8;4] {
        match self { Self::Normal=>b"norm",Self::Multiply=>b"mul ",Self::Screen=>b"scrn",Self::Overlay=>b"over",
            Self::SoftLight=>b"sLit",Self::Darken=>b"dark",Self::Lighten=>b"lite" }
    }
    fn channel(self,b:f32,s:f32)->f32{
        match self{
            Self::Normal=>s,Self::Multiply=>b*s,Self::Screen=>1.-(1.-b)*(1.-s),
            Self::Overlay=>if b<=0.5{2.*b*s}else{1.-2.*(1.-b)*(1.-s)},
            Self::SoftLight=>if s<=0.5 { b-(1.-2.*s)*b*(1.-b) } else {
                let d=if b<=0.25 {((16.*b-12.)*b+4.)*b} else {b.sqrt()};
                b+(2.*s-1.)*(d-b)
            },
            Self::Lighten=>b.max(s),Self::Darken=>b.min(s),
        }
    }
}

/// Non-destructive correction of a single linked image or generated result.
/// The opacity mask is unchanged. PSD uses the same corrected sample as the canvas.
#[derive(Debug,Clone,Copy,Default,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct LayerGrade{
    pub exposure:f32,
    pub contrast:f32,
    pub temperature:f32,
    pub tint:f32,
    pub saturation:f32,
}
impl LayerGrade{
    pub fn neutral(&self)->bool{*self==Self::default()}
    fn prepare(self)->Option<LayerTransform>{
        if self.neutral(){return None;}
        let unit=|v:f32|v.clamp(-100.,100.)*0.01;
        let gain=(unit(self.exposure)*0.92).exp2();
        let (t,m)=(unit(self.temperature),unit(self.tint));
        let rgb=[1.+0.22*t+0.08*m,1.-0.13*m,1.-0.22*t+0.08*m].map(|k|gain*k);
        Some(LayerTransform{rgb,contrast:1.+unit(self.contrast)*0.8,saturation:1.+unit(self.saturation)})
    }
}
#[derive(Clone,Copy)]
struct LayerTransform{rgb:[f32;3],contrast:f32,saturation:f32}
impl LayerTransform{
    fn apply(&self,mut px:[u8;4])->[u8;4]{
        if px[3]==0{return px;}
        let c:[f32;3]=std::array::from_fn(|i|px[i] as f32/255.*self.rgb[i]);
        let y=crate::skin::luma(c);
        for i in 0..3{
            px[i]=crate::image::clamp255(0.5+(y+(c[i]-y)*self.saturation-0.5)*self.contrast) as u8;
        }
        px
    }
}

#[derive(Debug,Clone,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct ImageLayer {
    pub path: PathBuf,
    pub original: bool,
    #[serde(skip_serializing_if="LayerGrade::neutral")]
    pub grade:LayerGrade,
    pub enabled: bool,
    pub blend: Blend,
    pub opacity: f32,
    pub scale: f32,
    pub x: f32,
    pub y: f32,
}
impl Default for ImageLayer {
    fn default()->Self {Self{path:PathBuf::new(),original:false,grade:Default::default(),enabled:true,blend:Blend::Normal,opacity:100.,scale:60.,x:50.,y:50.}}
}

pub(crate) struct Raster {
    pub x:i32,pub y:i32,pub width:usize,pub height:usize,
    origin:[i32;2],size:[f32;2],src:Arc<LayerPixels>,transform:Option<LayerTransform>,
}

pub(crate) type Rgba16 = image::ImageBuffer<image::Rgba<u16>,Vec<u16>>;

pub(crate) enum LayerPixels {
    Eight(RgbaImage),
    Sixteen(Rgba16),
}
impl LayerPixels {
    pub(crate) fn width(&self)->u32 { match self {Self::Eight(p)=>p.width(), Self::Sixteen(p)=>p.width()} }
    pub(crate) fn height(&self)->u32 { match self {Self::Eight(p)=>p.height(), Self::Sixteen(p)=>p.height()} }
    fn bytes(&self)->usize { match self {Self::Eight(p)=>p.len(), Self::Sixteen(p)=>p.len()*2} }
    // Keep 8-bit input sampling and grading bit-compatible with version 2.0.
    fn sample(&self, u:f32, v:f32, transform:Option<LayerTransform>)->[u16;4] {
        match self {
            Self::Eight(src)=>{
                let pixel=sample_rgba(src,u,v).map(|x|x.min(255.) as u8);
                transform.map_or(pixel,|t|t.apply(pixel)).map(|v|v as u16*257)
            }
            Self::Sixteen(src)=>{
                let mut px=sample_rgba(src,u,v).map(|x|x as u16);
                if let Some(t)=transform.filter(|_|px[3]>0) {
                    let c:[f32;3]=std::array::from_fn(|i|px[i] as f32/65535.*t.rgb[i]);
                    let y=crate::skin::luma(c);
                    for i in 0..3 {
                        px[i]=(clamp01(0.5+(y+(c[i]-y)*t.saturation-0.5)*t.contrast)*65535.+0.5) as u16;
                    }
                }
                px
            }
        }
    }
    pub(crate) fn rgba(&self,u:f32,v:f32)->[f32;4] {
        self.sample(u,v,None).map(|n|n as f32 / 65535.)
    }
}

impl ImageLayer {
    pub(crate) fn source_in(&self,space:crate::io::ColorSpace)->Result<Arc<LayerPixels>,String> {
        type Entry=(PathBuf,std::time::SystemTime,u64,Arc<LayerPixels>,crate::io::ColorSpace);
        static RECENT:Mutex<Vec<Entry>>=Mutex::new(Vec::new());
        let err=|e:&dyn std::fmt::Display|format!("读取图片图层 {} 失败，{e}",self.path.display());
        let meta=std::fs::metadata(&self.path).map_err(|e|err(&e))?;
        if !meta.is_file() || meta.len()>512*1024*1024 {return Err("图层需要小于等于 512 MiB 的本地图片".into());}
        let stamp=meta.modified().map_err(|e|err(&e))?;
        if let Some((_,_,_,pic,_))=RECENT.lock().unwrap_or_else(|p|p.into_inner()).iter().find(
            |(p,t,n,_,s)|p==&self.path && *t==stamp && *n==meta.len() && *s==space
        ) {return Ok(Arc::clone(pic));}
        let bytes=std::fs::read(&self.path).map_err(|e|err(&e))?;
        let (width,height)=image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format()
            .map_err(|e|err(&e))?.into_dimensions().map_err(|e|err(&e))?;
        if u64::from(width)*u64::from(height)>60_000_000 {return Err("图层超过 6000 万像素".into());}
        use image::ImageDecoder;
        let mut decoder=image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format()
            .map_err(|e|err(&e))?.into_decoder().map_err(|e|err(&e))?;
        let profile=decoder.icc_profile().map_err(|e|err(&e))?;
        let icc=profile.as_deref().filter(|v|!v.is_empty()).or_else(||crate::io::tiff_profile(&bytes));
        let img=image::DynamicImage::from_decoder(decoder).map_err(|e|err(&e))?;
        let img=crate::io::orient(img,crate::io::read_orientation(&bytes).unwrap_or(1));
        let rgba=if img.color().bits_per_pixel()>8*img.color().channel_count() as u16 {
            let mut data=img.into_rgba16();
            crate::working_rgb::rgba16(&mut data,icc,space)?;
            LayerPixels::Sixteen(data)
        } else {
            let mut data=img.into_rgba8();
            crate::working_rgb::rgba(&mut data,icc,space,false)?;
            LayerPixels::Eight(data)
        };
        let rgba=Arc::new(rgba);
        if rgba.bytes()<=64*1024*1024 {
            let mut cache=RECENT.lock().unwrap_or_else(|p|p.into_inner());
            cache.retain(|(path,_,_,_,s)|path!=&self.path || *s!=space);
            while cache.len()>=4 || cache.iter().map(|e|e.3.bytes()).sum::<usize>()+rgba.bytes()>96*1024*1024 { cache.remove(0); }
            cache.push((self.path.clone(),stamp,meta.len(),Arc::clone(&rgba),space));
        }
        Ok(rgba)
    }

    pub(crate) fn raster_in(&self,width:usize,height:usize,space:crate::io::ColorSpace)->Result<Raster,String>{
        let src=self.source_in(space)?;
        let (sw,sh)=(src.width() as f32,src.height() as f32);
        let factor=(width as f32/sw).min(height as f32/sh)*self.scale.clamp(1.,300.)*0.01;
        let dw=(sw*factor).round().max(1.);
        let dh=(sh*factor).round().max(1.);
        let x=(self.x.clamp(0.,100.)*0.01*width as f32-dw*0.5).round() as i32;
        let y=(self.y.clamp(0.,100.)*0.01*height as f32-dh*0.5).round() as i32;
        let (x0,y0)=(x.max(0),y.max(0));
        let w=(x+dw as i32).min(width as i32).saturating_sub(x0).max(0) as usize;
        let h=(y+dh as i32).min(height as i32).saturating_sub(y0).max(0) as usize;
        Ok(Raster{x:x0,y:y0,width:w,height:h,origin:[x,y],size:[dw,dh],src,transform:self.grade.prepare()})
    }
}

/// Bilinear sampling in premultiplied alpha, in clamped pixel coordinates.
fn sample_rgba<T:image::Primitive+Into<f32>>(src: &image::ImageBuffer<image::Rgba<T>,Vec<T>>, r:f32,t:f32)->[f32;4]
where image::Rgba<T>:image::Pixel<Subpixel=T> {
    let v=t as u32;let b=t-v as f32;
    let u=r as u32;let a=r-u as f32;
    let mut alpha=0f32;let mut rgb=[0f32;3];
    for (sx,sy,k) in [(u,v,(1.-a)*(1.-b)),(u+1,v,a*(1.-b)),(u,v+1,(1.-a)*b),(u+1,v+1,a*b)] {
        let px=src.get_pixel(sx.min(src.width()-1),sy.min(src.height()-1)).0;
        let weight=px[3].into()*k;
        alpha+=weight;
        for c in 0..3 {rgb[c]+=px[c].into()*weight;}
    }
    let mut pixel=[0.;4];
    if alpha>0. {
        for c in 0..3 {pixel[c]=(rgb[c]/alpha).round();}
        pixel[3]=alpha.round();
    }
    pixel
}

impl Raster {
    /// Visit transformed pixels without storing a full-frame RGBA copy. The
    /// PSD writer sends these directly into its four destination planes.
    pub(crate) fn visit(&self,mut write:impl FnMut(usize,[u16;4])) {
        let src=&self.src;
        let (sw,sh)=(src.width() as f32,src.height() as f32);
        let [x,y]=self.origin;
        let [dw,dh]=self.size;
        let (x0,y0,w,h)=(self.x,self.y,self.width,self.height);
        // Bilinear interpolation in premultiplied alpha avoids dark PNG edges.
        for j in 0..h {
            let t=(((y0-y) as f32+j as f32+0.5)*sh/dh-0.5).clamp(0.,sh-1.);
            for i in 0..w {
                let r=(((x0-x) as f32+i as f32+0.5)*sw/dw-0.5).clamp(0.,sw-1.);
                write(j*w+i,src.sample(r,t,self.transform));
            }
        }
    }
}

pub(crate) fn apply(img:&mut Cow<'_,ImageF>,layers:&[ImageLayer])->Result<(),String>{
    apply_in(img,layers,crate::io::ColorSpace::Srgb)
}
pub(crate) fn apply_in(img:&mut Cow<'_,ImageF>,layers:&[ImageLayer],space:crate::io::ColorSpace)->Result<(),String>{
    for layer in layers.iter().filter(|s|s.enabled && s.opacity>0.) {
        let raster=layer.raster_in(img.w,img.h,space)?;
        let k=clamp01(layer.opacity/100.)/255.;
        if raster.width==0 || raster.height==0 {continue;}
        let dst=img.to_mut();
        raster.visit(|i,rgba|{
            let alpha=(rgba[3] as f32/257.)*k;
            if alpha==0. {return;}
            let j=(raster.y as usize+i/raster.width)*dst.w+raster.x as usize+i%raster.width;
            let base=dst.get(j);
            dst.set(j,std::array::from_fn(|c|{
                let b=base[c];
                clamp01(b+alpha*(layer.blend.channel(b,rgba[c] as f32/65535.)-b))
            }));
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grade_preserves_alpha_and_old_projects(){
        let old:ImageLayer=serde_json::from_str(r#"{"path":"a.png","opacity":70}"#).unwrap();
        assert!(old.grade.neutral());
        assert!(!serde_json::to_value(&old).unwrap().as_object().unwrap().contains_key("grade"));
        let g=LayerGrade{exposure:21.,saturation:-100.,..Default::default()};
        let t=g.prepare().unwrap();
        assert_eq!(t.apply([32,64,96,0]),[32,64,96,0]);
        let before=[75,110,162,127];
        let after=t.apply(before);
        assert_eq!(after[3],before[3]);
        assert!(after[0]>before[0] && after[0]==after[1] && after[1]==after[2]);
        let layer=ImageLayer{grade:g,..old};
        let result:ImageLayer=serde_json::from_value(serde_json::to_value(&layer).unwrap()).unwrap();
        assert_eq!(result,layer);
    }
    #[test]
    fn mode_identity_and_alpha_edges_are_preserved() {
        for m in Blend::ALL {
            for v in [0.,0.33,0.8,1.] { assert!((0.0..=1.).contains(&m.channel(v,0.48))); }
        }
        assert_eq!(Blend::Multiply.channel(0.9,0.5),0.45);
        assert_eq!(Blend::Screen.channel(0.51,1.),1.);
        let p=std::env::temp_dir().join(format!("overlay-{}.png",std::process::id()));
        let im=RgbaImage::from_raw(2,1,vec![255,0,0,255,0,0,0,0]).unwrap();
        im.save(&p).unwrap();
        let layer=ImageLayer{path:p.clone(),scale:100.,..Default::default()};
        let mut dst=Cow::Owned(ImageF::new(4,2));
        apply(&mut dst,&[layer]).unwrap();
        assert!((dst.get(1)[0]-0.75).abs()<0.003);
        assert_eq!(dst.get(3),[0.;3]);
        std::fs::remove_file(p).unwrap();
    }
}

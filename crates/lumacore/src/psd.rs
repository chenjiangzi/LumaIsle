//! Photoshop v1, RGB 8 bit, raw planar channel data. The merged image is
//! always the application's final export. Layer names include a Unicode tag.
use crate::{image::{ImageF,clamp255},layers::{Blend, ImageLayer}};

enum Source<'a> {
    Rgb(Vec<u8>),
    Overlay(&'a ImageLayer),
    Merged,
}

struct PlaneSet<'a>{
    name:String,rect:[i32;4],visible:bool,opacity:u8,blend:Blend,channels:usize,source:Source<'a>,
}

impl PlaneSet<'_> {
    fn area(&self)->usize {
        let [top,left,bottom,right]=self.rect;
        (bottom-top) as usize * (right-left) as usize
    }
}

const TOO_LARGE:&str="PSD 图层数据过大，请减少图层或缩小长边";

fn budget(total:usize,bytes:usize)->Result<usize,String>{
    // Includes raw plane markers, record and up to 120 UTF-16 surrogate pairs.
    total.checked_add(bytes).and_then(|n|n.checked_add(640))
        .filter(|&n|n<=1_500_000_000).ok_or_else(||TOO_LARGE.into())
}

fn write_rgb(out:&mut Vec<u8>,img:&ImageF,layer:bool) {
    for c in 0..3 {
        if layer {u16be(out,0);}
        out.extend(img.data[c..].iter().step_by(3).map(|&v|clamp255(v) as u8));
    }
}

fn u16be(out:&mut Vec<u8>,v:usize){out.extend((v as u16).to_be_bytes());}
fn u32be(out:&mut Vec<u8>,v:usize){out.extend((v as u32).to_be_bytes());}
fn length(out:&mut [u8],start:usize){
    let size=out.len()-start-4;
    out[start..start+4].copy_from_slice(&(size as u32).to_be_bytes());
}

pub(crate) fn encode(image:&ImageF,original:Option<Vec<u8>>,base:Option<Vec<u8>>,overlays:&[ImageLayer],post:bool)->Result<Vec<u8>,String>{
    let (w,h)=(image.w,image.h);
    if w.max(h)>30000 || w==0 || h==0 || image.n()>60_000_000 {
        return Err("PSD 单边上限 30000 像素，总像素上限 6000 万".into());
    }
    let merged_len=3*w*h;
    let rgb=|name:&str,source,visible| PlaneSet{name:name.into(),rect:[0,0,h as i32,w as i32],visible,opacity:255,blend:Blend::Normal,channels:3,source};
    if overlays.len()>8000 {return Err(TOO_LARGE.into());}
    let mut layers=Vec::new();
    let mut total=merged_len+64;
    if let Some(orig)=original {
        if orig.len()!=merged_len{return Err("PSD 基准图尺寸不一致".into());}
        total=budget(total,orig.len())?;
        layers.push(rgb("原片 · 裁切后",Source::Rgb(orig),false));
    }
    if let Some(edited)=base {
        if edited.len()!=merged_len{return Err("PSD 精修层尺寸不一致".into());}
        total=budget(total,edited.len())?;
        layers.push(rgb("光屿精修",Source::Rgb(edited),true));
        for layer in overlays {
            let r=layer.raster(w,h)?;
            if r.width==0 || r.height==0 {continue;}
            total=budget(total,4*r.width*r.height)?;
            let name=layer.path.file_stem().unwrap_or_default().to_string_lossy().chars().take(120).collect::<String>();
            layers.push(PlaneSet{name,rect:[r.y,r.x,r.y+r.height as i32,r.x+r.width as i32],visible:layer.enabled,
                opacity:(layer.opacity.clamp(0.,100.)*2.55).round() as u8,blend:layer.blend,channels:4,source:Source::Overlay(layer)});
        }
    }
    if post || !layers.iter().any(|l| l.visible) {
        total=budget(total,merged_len)?;
        layers.push(rgb(if post {"导出效果 · 含增强或水印"} else {"光屿精修"},Source::Merged,true));
    }
    let mut out=Vec::new();
    out.try_reserve_exact(total).map_err(|_|"内存不足，请缩小 PSD 导出尺寸")?;
    out.extend(b"8BPS");u16be(&mut out,1);out.extend([0;6]);u16be(&mut out,3);
    u32be(&mut out,h);u32be(&mut out,w);u16be(&mut out,8);u16be(&mut out,3);
    u32be(&mut out,0);u32be(&mut out,0);
    let group=out.len();u32be(&mut out,0);
    let records=out.len();u32be(&mut out,0);
    u16be(&mut out,layers.len());
    for (id,layer) in layers.iter().enumerate() {
        for n in layer.rect {out.extend(n.to_be_bytes());}
        u16be(&mut out,layer.channels);
        for c in 0..layer.channels {
            u16be(&mut out,if c==3 {65535}else{c});
            u32be(&mut out,2+layer.area());
        }
        out.extend(b"8BIM");out.extend(layer.blend.psd());
        out.extend([layer.opacity,0,if layer.visible{0}else{2},0]);
        let extra=out.len();u32be(&mut out,0);
        u32be(&mut out,0);u32be(&mut out,0);
        let fallback=format!("Layer {}",id+1);
        out.push(fallback.len() as u8);out.extend(fallback.as_bytes());
        while (out.len()-extra)%4!=0{out.push(0);}
        out.extend(b"8BIMluni");
        let name:Vec<_>=layer.name.encode_utf16().collect();
        let block=out.len();u32be(&mut out,0);
        u32be(&mut out,name.len());
        for ch in name {out.extend(ch.to_be_bytes());}
        while (out.len()-block)%4!=0 {out.push(0);}
        length(&mut out,block);
        length(&mut out,extra);
    }
    for layer in layers {
        match layer.source {
            Source::Rgb(bytes) => {
                for c in 0..3 {
                    u16be(&mut out,0);
                    out.extend(bytes[c..].iter().step_by(3).copied());
                }
            }
            Source::Merged => write_rgb(&mut out,image,true),
            Source::Overlay(overlay) => {
                let r=overlay.raster(w,h)?;
                if layer.rect!=[r.y,r.x,r.y+r.height as i32,r.x+r.width as i32] {
                    return Err("导出时图层尺寸发生变化，请重新导出".into());
                }
                let start=out.len();
                let stride=2+r.width*r.height;
                // Each plane starts with the two-byte raw-compression marker.
                out.resize(start+stride*4,0);
                r.visit(|i,rgba|{
                    for (c,value) in rgba.into_iter().enumerate() {
                        out[start+c*stride+2+i]=value;
                    }
                });
            }
        }
    }
    if out.len()%2!=0 {out.push(0);}
    length(&mut out,records);
    u32be(&mut out,0);
    length(&mut out,group);
    u16be(&mut out,0);
    write_rgb(&mut out,image,false);
    Ok(out)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn oversized_document_is_rejected_in_preflight(){
        assert!(budget(1_490_000_000,20_000_000).is_err());
        assert!(budget(usize::MAX,2).is_err());
        assert!(budget(1_499_999_900,1).is_err());
    }

    #[test]
    fn overlay_channels_are_planar_and_keep_alpha(){
        let path=std::env::temp_dir().join(format!("overlay-planar-{}.png",std::process::id()));
        let rgba=image::RgbaImage::from_raw(2,1,vec![17,19,21,255,51,52,53,127]).unwrap();
        rgba.save(&path).unwrap();
        let layer=ImageLayer{path:path.clone(),scale:100.,..Default::default()};
        let img=ImageF::from_vec(2,1,vec![1.,0.,0.,0.,1.,0.]);
        let doc=encode(&img,Some(vec![0;6]),Some(vec![2;6]),&[layer],false).unwrap();
        assert_eq!(&doc[42..44],&[0,3]);
        let records_end=42+u32::from_be_bytes(doc[38..42].try_into().unwrap()) as usize;
        assert_eq!(&doc[records_end-16..records_end],&[0,0,17,51,0,0,19,52,0,0,21,53,0,0,255,127]);
        assert_eq!(&doc[doc.len()-6..],&[255,0,0,255,0,0]);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn composite_and_layer_count_match_document(){
        let img=ImageF::from_vec(2,1,vec![1.,0.,0.,0.,1.,0.]);
        let doc=encode(&img,Some(vec![0;6]),None,&[],false).unwrap();
        assert_eq!(&doc[..6],b"8BPS\x00\x01");
        assert_eq!(&doc[42..44],&[0,2]);
        assert_eq!(&doc[doc.len()-6..],&[255,0,0,255,0,0]);
    }
}

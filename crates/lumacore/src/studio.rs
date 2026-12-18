//! One-shot inpainting and manual exchange. Only selected pixels are copied
//! from the result. The original document and its history are untouched.
use std::{borrow::Cow, fs, path::{Path,PathBuf}, process::{Command,Stdio},
    sync::atomic::{AtomicBool,AtomicU64,Ordering}, time::{Duration,Instant}};
use crate::{batch::{self,BatchOptions}, engine, image::ImageF, io, local};

pub mod exchange;
mod harmonize;
pub mod quality;
mod seam;

#[derive(Clone,Copy,Debug)]
pub enum Target {
    Selection(usize),
    /// Restrict a mask to this rectangle in cropped-frame coordinates (0..1).
    Bounded(usize, [f32;4]),
    Extend([u8;4]), // left, top, right, bottom as percentages of the working frame
}

pub struct Request {
    pub target: Target,
    pub prompt: String,
    pub seed: u32,
    pub steps: u8,
    pub fast: bool,
    /// Stable-diffusion.cpp's RNG family, independent of the execution device.
    pub legacy_noise:bool,
}

pub fn location() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.with_file_name("studio");
    (dir.join("sd-cli.exe").is_file() && dir.join("inpaint.gguf").is_file()).then_some(dir)
}

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self,String> {
        static NEXT: AtomicU64=AtomicU64::new(0);
        for _ in 0..64 {
            let path=std::env::temp_dir().join(format!("luma-fill-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("无法创建生成任务临时目录".into())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        for name in ["input.png","mask.png","result.png","run.log"] {
            let _=fs::remove_file(self.0.join(name));
        }
        let _=fs::remove_dir(&self.0);
    }
}

fn extend(img:&ImageF, margins:[u8;4]) -> Result<(ImageF,Vec<u8>),String> {
    if margins.iter().any(|&v|v>60) || margins==[0;4] { return Err("扩图请在至少一侧填写 1–60%".into()); }
    let px=|n:usize,k:u8|(n*k as usize).div_ceil(100);
    let [l,t,r,b]=margins;
    let (left,top)=(px(img.w,l),px(img.h,t));
    let (w,h)=(img.w+left+px(img.w,r),img.h+top+px(img.h,b));
    if w.saturating_mul(h)>60_000_000 {return Err("扩图后超过 6000 万像素，请降低工作分辨率或扩展比例".into());}
    let mut out=ImageF::new(w,h);
    let mut mask=vec![255;w*h];
    for y in 0..img.h {
        let start=(y+top)*w+left;
        out.data[3*start..3*(start+img.w)].copy_from_slice(img.row(y));
        mask[start..start+img.w].fill(0);
    }
    Ok((out,mask))
}

fn region(w:usize,h:usize,mask:&[u8])->Result<[usize;4],String> {
    let mut left=w;
    let mut top=h;
    let (mut right,mut bottom)=(0,0);
    let mut known=0;
    for (i,&a) in mask.iter().enumerate() {
        if a<128 {known+=1;}
        if a<4 {continue;}
        left=left.min(i%w);
        top=top.min(i/w);
        right=right.max(i%w+1);
        bottom=bottom.max(i/w+1);
    }
    if left>=right || top>=bottom {return Err("请先画出需要生成的区域".into());}
    if known<16 {return Err("请保留选区以外的图像作为生成参考".into());}
    let side=((right-left).max(bottom-top)*2).max(128);
    let frame=|a:usize,b:usize,n:usize| {
        let size=side.min(n);
        let start=((a+b)/2).saturating_sub(size/2).min(n-size);
        (start,size)
    };
    let (x,rw)=frame(left,right,w);
    let (y,rh)=frame(top,bottom,h);
    Ok([x,y,rw,rh])
}

fn check_cancel(cancel:&AtomicBool)->Result<(),String> {
    if cancel.load(Ordering::Relaxed) {Err("已取消生成".into())} else {Ok(())}
}

fn blend(img:&mut ImageF,mask:&[u8],generated:&ImageF,[x0,y0,w,h]:[usize;4],
    mut layer:Option<&mut [u8]>,cancel:&AtomicBool)->Result<(),String> {
    for y in 0..h {
        check_cancel(cancel)?;
        for x in 0..w {
            let i=(y+y0)*img.w+x+x0;
            let a=mask[i] as f32/255.;
            if a==0. {continue;}
            let sx=(x as f32+0.5)*generated.w as f32/w as f32-0.5;
            let sy=(y as f32+0.5)*generated.h as f32/h as f32-0.5;
            let src=crate::liquify::sample(generated,sx,sy);
            if let Some(pixels)=layer.as_deref_mut() {
                // Straight alpha: applying this layer once reproduces the blend.
                pixels[4*i..4*i+3].copy_from_slice(&src.map(|v|crate::image::clamp255(v) as u8));
                pixels[4*i+3]=mask[i];
            }
            let old=img.get(i);
            img.set(i,std::array::from_fn(|c|old[c]+(src[c]-old[c])*a));
        }
    }
    Ok(())
}

// Carry the colour difference at each original edge into the generated
// margin. Decay it smoothly, never changing pixels inside the original.
fn match_borders(img:&mut ImageF, keep:[usize;4]) {
    let [x0,y0,w,h]=keep;
    let (x1,y1)=(x0+w-1,y0+h-1);
    let radius=(w.min(h) as f32*0.045).clamp(4.,160.);
    let edge=|x:usize,y:usize| img.get(y*img.w+x);
    let mut sides=vec![[0.;3];2*(w+h)];
    let difference=|a:[f32;3],b:[f32;3]| std::array::from_fn(|i| a[i]-b[i]);
    for j in 0..h {
        if x0>0 {sides[j]=difference(edge(x0,j+y0),edge(x0-1,j+y0));}
        if x1+1<img.w {sides[h+j]=difference(edge(x1,j+y0),edge(x1+1,j+y0));}
    }
    for i in 0..w {
        if y0>0 {sides[2*h+i]=difference(edge(i+x0,y0),edge(i+x0,y0-1));}
        if y1+1<img.h {sides[2*h+w+i]=difference(edge(i+x0,y1),edge(i+x0,y1+1));}
    }
    for y in 0..img.h {
        for x in 0..img.w {
            let dx=x.abs_diff(x.clamp(x0,x1));
            let dy=y.abs_diff(y.clamp(y0,y1));
            if dx+dy==0 || dx.max(dy)>radius as usize {continue;}
            let a=sides[(if x<x0 {0} else {h}) + y.clamp(y0,y1)-y0];
            let b=sides[2*h+(if y<y0 {0} else {w}) + x.clamp(x0,x1)-x0];
            let k=(1.-crate::color::smoothstep(0.,radius,dx.max(dy) as f32))/(dx+dy) as f32;
            let i=y*img.w+x;
            let p=img.get(i);
            img.set(i,std::array::from_fn(|c| crate::image::clamp01(p[c]+k*(a[c]*dx as f32+b[c]*dy as f32))));
        }
    }
}

fn binary_mask(stride:usize,alpha:&[u8],[left,top,w,h]:[usize;4],tw:usize,th:usize,
    cancel:&AtomicBool)->Result<Vec<u8>,String> {
    let mut mask=vec![0u8;tw*th];
    // Max pool tiny selections, and also cover holes when the ROI is enlarged.
    for y in 0..h {
        check_cancel(cancel)?;
        for x in 0..w {
            let k=alpha[(y+top)*stride+x+left];
            if k<16 {continue;}
            for j in y*th/h..((y+1)*th).div_ceil(h) {
                mask[j*tw+x*tw/w..j*tw+((x+1)*tw).div_ceil(w)].fill(255);
            }
        }
    }
    if !mask.contains(&255) || !mask.contains(&0) { return Err("请选择更清晰的区域，并留出上下文".into()); }
    Ok(mask)
}

/// A uniform colour offset in a smooth area can change every pixel without
/// adding an object. Compare local contrast on *both* images so a successful
/// removal into a flat background is not misclassified as an empty result.
fn lacks_structure(before:&ImageF,after:&ImageF,mask:&[u8])->bool {
    let (w,h)=(before.w,before.h);
    if (w,h)!=(after.w,after.h) || mask.len()!=before.n() || w<16 || h<16 {return false;}
    let d=(w.max(h)/150).clamp(2,6);
    let mut valid=0usize;
    let mut details=0;
    for y in d..h-d {
        for x in d..w-d {
            let k=y*w+x;
            let neighbours=[k-d,k+d,k-d*w,k+d*w];
            if mask[k]<160 || neighbours.iter().any(|&i|mask[i]<160){continue;}
            valid+=1;
            if neighbours.iter().any(|&i| {
                let a=before.get(i); let b=after.get(i);
                let p=before.get(k); let q=after.get(k);
                (0..3).any(|c|(a[c]-p[c]).abs().max((b[c]-q[c]).abs())>0.032)
            }) {details+=1;}
        }
    }
    valid>=1536 && details*500<valid
}

#[derive(Debug,serde::Serialize)]
pub struct Generation {
    pub merged: PathBuf,
    pub layer: Option<PathBuf>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub warning:Option<&'static str>,
}

fn infer(img:&ImageF, alpha:&[u8], rect:[usize;4], spec:&Request, cancel:&AtomicBool) -> Result<(ImageF,bool),String> {
    let dir=location().ok_or("未找到本地生成组件，请保留 studio 目录中的程序和模型")?;
    let temp=Scratch::new()?;
    let [left,top,w,h]=rect;
    let scale=(if spec.fast {384.} else {512.}) / w.max(h) as f32;
    let dim=|n:usize|((n as f32*scale/64.).round() as usize).clamp(4,8)*64;
    let (tw,th)=(dim(w),dim(h));
    let mask=binary_mask(img.w,alpha,rect,tw,th,cancel)?;
    let small=img.crop(left,top,w,h).resize(tw,th);
    let save=|name:&str,data:&[u8],kind|image::save_buffer(temp.0.join(name),data,tw as u32,th as u32,kind)
        .map_err(|e|format!("写入生成输入失败，{e}"));
    save("input.png",&small.to_u8(),image::ColorType::Rgb8)?;
    save("mask.png",&mask,image::ColorType::L8)?;
    let log=fs::File::create(temp.0.join("run.log")).map_err(|e|e.to_string())?;
    let mut cmd=Command::new(dir.join("sd-cli.exe"));
    #[cfg(windows)] {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    // Arguments are passed directly to the CLI, never evaluated as shell code.
    let prompt=if spec.fast {
        if !dir.join("lcm.safetensors").is_file() {return Err("快速生成缺少 LCM 权重".into());}
        cmd.arg("--lora-model-dir").arg(&dir);
        format!("<lora:lcm:1> {}",spec.prompt.trim())
    } else { spec.prompt.trim().to_string() };
    let mut child=cmd.current_dir(&temp.0).arg("-m").arg(dir.join("inpaint.gguf"))
        .args(["-i","input.png","--mask","mask.png","-o","result.png",
            "-W",&tw.to_string(),"-H",&th.to_string(),"--steps",&spec.steps.to_string(),
            "--sampling-method",if spec.fast {"lcm"} else {"euler_a"},"--strength","1",
            "--cfg-scale",if spec.fast {"1"} else {"7"},"--seed",&spec.seed.to_string(),
            "-t","6","--rng",if spec.legacy_noise{"cpu"}else{"cuda"},"-p",&prompt,"-n","drawing, painting, text, watermark, deformed, blurry, low quality"])
        .stdin(Stdio::null()).stdout(Stdio::from(log.try_clone().map_err(|e|e.to_string())?))
        .stderr(Stdio::from(log)).spawn().map_err(|e|format!("无法启动本地生成引擎，{e}"))?;
    let start=Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) || start.elapsed()>Duration::from_secs(900) {
            let _=child.kill();
            let _=child.wait();
            return Err(if cancel.load(Ordering::Relaxed) {"已取消本地生成"} else {"本地生成已超时"}.into());
        }
        let status=child.try_wait().map_err(|e|{
            let _=child.kill();
            let _=child.wait();
            e.to_string()
        })?;
        if let Some(status)=status {
            if !status.success() || !temp.0.join("result.png").is_file() {
                let log=fs::read(temp.0.join("run.log")).unwrap_or_default();
                return Err(format!("生成失败 {status}，{}",String::from_utf8_lossy(&log[log.len().saturating_sub(350)..])));
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(180));
    }
    let result=io::load(&temp.0.join("result.png"))?.img;
    if (result.w,result.h)!=(tw,th) {return Err("生成结果分辨率异常".into());}
    let flat=lacks_structure(&small,&result,&mask);
    Ok((result,flat))
}

struct Prepared {
    canvas:ImageF,
    mask:Vec<u8>,
    rect:[usize;4],
    keep:Option<[usize;4]>,
}

/// Both paths select on the same pre-local input as the selection preview,
/// then render other edits into the canvas before generating its replacement.
/// No target means an edit of the entire working frame, including all layers.
fn prepare_frame(source:&Path,opts:&BatchOptions,target:Option<Target>,cancel:&AtomicBool)->Result<Prepared,String> {
    check_cancel(cancel)?;
    let mut img=io::load(source)?.img;
    check_cancel(cancel)?;
    if !opts.crop.is_identity() && opts.crop.fits(img.w as f32/img.h as f32) {img=opts.crop.apply(&img);}
    if img.w.max(img.h)>opts.working_px as usize {img=img.fit_within(opts.working_px.max(1) as usize);}
    if img.n()>60_000_000 {return Err("生成工作图须在 6000 万像素以内".into());}
    let mut params=opts.params.clone();
    let mut local=std::mem::take(&mut params.local_layers);
    let layers=std::mem::take(&mut params.image_layers);
    let assets=engine::Assets{cube:opts.cube.clone(),texture_model:opts.texture_model.clone(),hair_model:opts.hair_model.clone(),
        facemesh_model:opts.facemesh_model.clone(),bg_model:opts.bg_model.clone(),reference:opts.reference.clone()};
    let mut frame=engine::process_cow(Cow::Owned(img),&params,&assets,1.,&opts.liquify,opts.anchors.as_ref(),true)?;
    let model=opts.bg_model.as_deref().map(|p|p.as_path());
    check_cancel(cancel)?;
    let selected=if let Some(Target::Selection(index)|Target::Bounded(index,_))=target {
        if index>=local.len() {return Err("没有对应的局部蒙版".into());}
        let mut mask=local::selection_alpha(&frame,&local.remove(index),model)?;
        if let Some(Target::Bounded(_,bounds))=target {
            limit_to_box(&mut mask,frame.w,frame.h,bounds)?;
        }
        Some(mask)
    } else {None};
    local::apply_cow(&mut frame,&local,model,&mut None)?;
    crate::layers::apply(&mut frame,&layers)?;
    check_cancel(cancel)?;
    let Some(target)=target else {
        let rect=[0,0,frame.w,frame.h];
        let mask=vec![255;frame.n()];
        return Ok(Prepared{canvas:frame.into_owned(),mask,rect,keep:None});
    };
    let keep = if let Target::Extend([l,t,_,_])=target {
        Some([(frame.w*l as usize).div_ceil(100),(frame.h*t as usize).div_ceil(100),frame.w,frame.h])
    } else {None};
    let (canvas,mask)=match (target,selected) {
        (Target::Extend(sides),_)=>{
            let result=extend(&frame,sides)?;
            drop(frame);
            result
        }
        (_,Some(mask))=>(frame.into_owned(),mask),
        _=>unreachable!(),
    };
    let rect=region(canvas.w,canvas.h,&mask)?;
    check_cancel(cancel)?;
    Ok(Prepared{canvas,mask,rect,keep})
}

fn limit_to_box(alpha:&mut [u8],w:usize,h:usize,bounds:[f32;4])->Result<(),String>{
    let [x0,y0,x1,y1]=bounds;
    if !bounds.into_iter().all(|v|(0.0..=1.0).contains(&v)) || x0>=x1 || y0>=y1 {
        return Err("请框出需要修图的范围".into());
    }
    let (l,t,r,b)=(x0*w as f32,y0*h as f32,x1*w as f32,y1*h as f32);
    let feather=(w.min(h) as f32*0.002).clamp(1.,8.).min((r-l).min(b-t)*0.25);
    for (j,row) in alpha.chunks_exact_mut(w).enumerate() {
        let y=j as f32+0.5;
        if y<t || y>=b {row.fill(0);continue;}
        for (i,a) in row.iter_mut().enumerate(){
            if *a==0 {continue;}
            let x=i as f32+0.5;
            let distance=(x-l).min(r-x).min(y-t).min(b-y);
            *a=(*a as f32*crate::color::smoothstep(0.,feather,distance)).round() as u8;
        }
    }
    if !alpha.iter().any(|&a|a>=16){return Err("框内没有匹配区域。请重新框选，或切换为手绘。".into());}
    Ok(())
}

#[cfg(test)]
mod bounded_tests {
    use super::*;
    #[test]
    fn group_selection_never_expands_the_original_mask() {
        let mut alpha=vec![180;200*100];
        alpha[50*200+100]=0;
        limit_to_box(&mut alpha,200,100,[0.25,0.2,0.75,0.8]).unwrap();
        for (i,&v) in alpha.iter().enumerate(){
            if !(50..150).contains(&(i%200)) || !(20..80).contains(&(i/200)){assert_eq!(v,0);}
            assert!(v<=180);
        }
        assert_eq!(alpha[50*200+100],0);
        assert_eq!(alpha[50*200+90],180);
        assert!(alpha[50*200+50]<180);
        assert!(limit_to_box(&mut alpha,200,100,[0.,0.,0.1,0.1]).is_err());
        assert!(limit_to_box(&mut alpha,200,100,[0.1,0.,f32::NAN,1.]).is_err());
    }
}

/// Use a copy of the selected mask for a generation job. The renderer
/// consumes this copy and still renders the original adjustment exactly once.
pub fn preserve_grade(opts:&mut BatchOptions, target:Target)->Result<Target,String>{
    let i=match target{
        Target::Selection(i)|Target::Bounded(i,_)=>i,
        Target::Extend(_)=>return Err("扩图没有可保留的调色选区".into()),
    };
    let layers=&mut opts.params.local_layers;
    let selected=layers.get(i).ok_or("没有对应的生成选区")?;
    if !selected.enabled || selected.action!=local::Action::Grade {
        return Err("请先启用一个局部调色选区，再用此蒙版生成".into());
    }
    let copy=layers.len();
    layers.push(selected.clone());
    Ok(match target{
        Target::Bounded(_,bounds)=>Target::Bounded(copy,bounds),
        _=>Target::Selection(copy),
    })
}

pub fn generate(source:&Path, output:&Path, opts:&BatchOptions, spec:&Request, cancel:&AtomicBool) -> Result<PathBuf,String> {
    generate_result(source,output,opts,spec,false,cancel).map(|o|o.merged)
}

/// The layer carries straight alpha and uses the existing working-frame axes.
/// The optional local grade stays in the document, so it is never baked twice.
pub fn generate_result(source:&Path,output:&Path,opts:&BatchOptions,spec:&Request,layer:bool,cancel:&AtomicBool)->Result<Generation,String>{
    if layer && matches!(spec.target,Target::Extend(_)){return Err("扩图改变画布大小，请另存新图".into());}
    if io::Format::from_path(output)!=Some(io::Format::Png) {return Err("创意结果请另存为 PNG".into());}
    if spec.prompt.trim().is_empty() || spec.prompt.len()>1200 || !(2..=40).contains(&spec.steps) {
        return Err("请输入简短提示词，并将采样步数设为 2–40".into());
    }
    if spec.prompt.contains(['<','>','\0']) || spec.prompt.trim_start().starts_with('-') {
        return Err("提示词请使用普通文字，不能包含模型指令或命令行选项".into());
    }
    let mut owned;
    let (opts,target)=if layer{
        owned=opts.clone();
        let next=preserve_grade(&mut owned,spec.target)?;
        (&owned,next)
    }else{(opts,spec.target)};
    let Prepared{mut canvas,mask,rect,keep}=prepare_frame(source,opts,Some(target),cancel)?;
    let (generated,flat)=infer(&canvas,&mask,rect,spec,cancel)?;
    let warning=(flat && keep.is_none()).then_some("选区内仅检测到平滑色块，可能未生成目标。请检查另存的成片，尝试扩大取景或调整提示词。");
    let mut rgba=layer.then(||vec![0u8;canvas.n()*4]);
    blend(&mut canvas,&mask,&generated,rect,rgba.as_deref_mut(),cancel)?;
    drop(generated);
    if let Some(keep)=keep { match_borders(&mut canvas,keep); }
    let bytes=io::encode(&canvas,&io::ExportSettings{format:io::Format::Png,keep_exif:false,..Default::default()},None)?;
    if cancel.load(Ordering::Relaxed) {return Err("已取消生成".into());}
    let merged=batch::write_new_output(output,&bytes)?;
    drop(bytes);
    let layer=if let Some(pixels)=rgba {
        let make=||->Result<PathBuf,String>{
            check_cancel(cancel)?;
            let data=exchange::png(&pixels,canvas.w,canvas.h,image::ColorType::Rgba8)?;
            let mut name=merged.file_stem().ok_or("没有图层文件名")?.to_os_string();
            name.push("-layer.png");
            check_cancel(cancel)?;
            batch::write_new_output(&merged.with_file_name(name),&data)
        };
        match make(){
            Ok(path)=>Some(path),
            Err(e)=>{let _=fs::remove_file(&merged);return Err(e);}
        }
    }else{None};
    Ok(Generation{merged,layer,warning})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copying_a_grade_keeps_original_strength_and_bounds() {
        let mut doc=BatchOptions::default();
        let mut selected=local::LocalLayer::default();
        selected.exposure=17.;
        doc.params.local_layers.push(selected.clone());
        let bounds=[0.2,0.2,0.8,0.8];
        let target=preserve_grade(&mut doc,Target::Bounded(0,bounds)).unwrap();
        assert!(matches!(target,Target::Bounded(1,b) if b==bounds));
        assert_eq!(doc.params.local_layers.remove(1),selected);
        assert_eq!(doc.params.local_layers[0],selected);
        doc.params.local_layers[0].enabled=false;
        assert!(preserve_grade(&mut doc,Target::Selection(0)).is_err());
        assert!(preserve_grade(&mut doc,Target::Selection(1)).is_err());
        assert_eq!(doc.params.local_layers.len(),1);
    }
    #[test]
    fn smooth_cast_is_flagged_but_added_or_removed_structure_is_not() {
        let smooth=ImageF::from_vec(120,120,vec![0.45;120*120*3]);
        let mut other=ImageF::from_vec(120,120,vec![0.49;120*120*3]);
        let mask=vec![255;120*120];
        assert!(lacks_structure(&smooth,&other,&mask));
        assert!(!lacks_structure(&smooth,&other,&vec![0;120*120]));
        for y in 30..75 { for x in 33..83 { other.set(y*120+x,[0.2,0.1,0.1]); }}
        assert!(!lacks_structure(&smooth,&other,&mask));
        assert!(!lacks_structure(&other,&smooth,&mask));
    }
    #[test]
    fn outpaint_keeps_all_original_pixels_and_changes_only_requested_sides() {
        let src=ImageF::from_vec(40,20,vec![0.75;40*20*3]);
        let (mut dst,alpha)=extend(&src,[10,0,20,15]).unwrap();
        assert_eq!((dst.w,dst.h),(52,23));
        let rect=region(dst.w,dst.h,&alpha).unwrap();
        blend(&mut dst,&alpha,&ImageF::new(128,128),rect,None,&AtomicBool::new(false)).unwrap();
        match_borders(&mut dst,[4,0,40,20]);
        assert_eq!(dst.crop(4,0,40,20).data,src.data);
        assert!(dst.get(3)[0]>0.6);
        assert!(dst.get(44)[0]>0.6);
        assert_eq!(dst.get(0),[0.;3]);
        assert!(extend(&src,[0;4]).is_err());
        assert!(region(8,8,&[255;64]).is_err());
        assert!(region(8,8,&[0;64]).is_err());
    }
    #[test]
    fn selected_content_cannot_modify_zero_alpha_or_exceed_canvas() {
        let mut img=ImageF::from_vec(301,190,vec![1.;301*190*3]);
        let mut alpha=vec![0;img.n()];
        alpha[300]=255;
        alpha[299]=128;
        let rect=region(301,190,&alpha).unwrap();
        blend(&mut img,&alpha,&ImageF::new(512,512),rect,None,&AtomicBool::new(false)).unwrap();
        assert_eq!(img.get(300),[0.;3]);
        assert!((img.get(299)[0]-0.498).abs()<0.001);
        assert_eq!(img.get(298),[1.;3]);
    }
}

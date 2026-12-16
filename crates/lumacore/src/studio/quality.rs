use super::{check_cancel, exchange};
use image::{DynamicImage, GenericImageView, GrayImage, ImageDecoder, ImageFormat, ImageReader, RgbImage};
use std::{fs, path::Path, sync::atomic::AtomicBool};

fn returned_image(path:&Path)->Result<RgbImage,String>{
    let meta=fs::symlink_metadata(path).map_err(|error|format!("无法读取回图，{error}"))?;
    if !meta.is_file() || meta.len()==0 || meta.len()>256*1024*1024 {
        return Err("回图文件为空、类型无效或超过 256 MiB".into());
    }
    let reader=ImageReader::open(path).and_then(|reader|reader.with_guessed_format())
        .map_err(|error|format!("无法打开回图，{error}"))?;
    if !matches!(reader.format(),Some(ImageFormat::Png|ImageFormat::Jpeg|ImageFormat::WebP)){
        return Err("回图格式无效，需要 PNG、JPEG 或 WebP".into());
    }
    let decode_error=|error|format!("无法解码回图，{error}");
    let mut decoder=reader.into_decoder().map_err(decode_error)?;
    let (width,height)=decoder.dimensions();
    if width.min(height)==0 || u64::from(width)*u64::from(height)>60_000_000 {
        return Err("回图尺寸无效或超过 6000 万像素".into());
    }
    let orientation=decoder.orientation().map_err(decode_error)?;
    let mut image=DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    image.apply_orientation(orientation);
    if image.color().has_alpha() && image.pixels().any(|(_,_,pixel)|pixel[3]!=255){
        return Err("回图包含透明区域，请下载完整成片".into());
    }
    Ok(image.into_rgb8())
}

fn matching_shape(source:&RgbImage,output:&RgbImage)->bool{
    let ratio=output.width() as f64*source.height() as f64
        /(output.height() as f64*source.width() as f64);
    (0.98..=1.02).contains(&ratio)
}

fn nearly_unchanged(source:&RgbImage,output:&RgbImage,guide:Option<&GrayImage>,cancel:&AtomicBool)->Result<bool,String>{
    let mut count=0u64;
    let mut total=0u64;
    let mut changed=0u64;
    for (row,line) in source.rows().enumerate(){
        if row%32==0 {check_cancel(cancel)?;}
        for (col,pixel) in line.enumerate(){
            if guide.is_some_and(|mask|mask.get_pixel(col as u32,row as u32)[0]==0){continue;}
            let other=output.get_pixel(col as u32,row as u32);
            let delta=(0..3).map(|channel|pixel[channel].abs_diff(other[channel])).max().unwrap_or(0);
            total+=u64::from(delta);
            count+=1;
            changed+=u64::from(delta>8);
        }
    }
    Ok(count>0 && total<3*count && changed*250<=count)
}

fn resembles_mask(output:&RgbImage,mask:&GrayImage)->bool{
    let mut totals=[0u64;2];
    let mut matches=[0u64;2];
    for (pixel,value) in output.pixels().zip(mask.pixels()){
        let group=usize::from(value[0]>0);
        totals[group]+=1;
        if pixel.0.iter().all(|channel|channel.abs_diff(value[0])<16){matches[group]+=1;}
    }
    (0..2).all(|group|totals[group]>=16 && matches[group]*100>=totals[group]*96)
}

fn drift(source:&RgbImage,output:&RgbImage,mask:&GrayImage,cancel:&AtomicBool)->Result<Option<String>,String>{
    let longest=source.width().max(source.height());
    let scale=|value:u32| (value*128/longest).min(value).max(1);
    let (width,height)=(scale(source.width()),scale(source.height()));
    if width.min(height)<32 {return Ok(None);}
    let gray=|image:&RgbImage|image::imageops::grayscale(&image::imageops::thumbnail(image,width,height));
    let before=gray(source);
    let after=gray(output);
    let selection=image::imageops::thumbnail(mask,width,height);
    let margin_x=width/8;
    let margin_y=height/8;
    let mut samples=Vec::new();
    for row in margin_y..height-margin_y{
        for col in margin_x..width-margin_x{
            if selection.get_pixel(col,row)[0]!=0 {continue;}
            let position=(row*width+col) as usize;
            samples.push((position,before.as_raw()[position] as f64));
        }
    }
    if samples.len()<((width*height/6) as usize).max(250){return Ok(None);}
    let count=samples.len() as f64;
    let average=samples.iter().map(|(_,value)|value).sum::<f64>()/count;
    let mut variance=0.;
    for (_,value) in &mut samples {
        *value-=average;
        variance+=*value * *value;
    }
    if variance<count*15.*15. {return Ok(None);}
    let correlation=|offset:isize|{
        let (mut sum,mut squares,mut dot)=(0.,0.,0.);
        for &(position,value) in &samples {
            let compared=after.as_raw()[(position as isize+offset) as usize] as f64;
            sum+=compared;
            squares+=compared*compared;
            dot+=value*compared;
        }
        let residual=squares-sum*sum/count;
        if residual<count*6.*6. {0.} else {dot/(variance*residual).sqrt()}
    };
    let original=correlation(0);
    if original>=0.84{return Ok(None);}
    let mut best=original;
    let mut displacement=(0,0);
    for vertical in -(margin_y as isize)..=margin_y as isize {
        check_cancel(cancel)?;
        for horizontal in -(margin_x as isize)..=margin_x as isize {
            let aligned=correlation(vertical*width as isize+horizontal);
            if aligned>best {
                best=aligned;
                displacement=(horizontal,vertical);
            }
        }
    }
    let (dx,dy)=displacement;
    if best>0.80 && best-original>0.16 && dx.abs().max(dy.abs())>=3{
        return Ok(Some(format!("保留区疑似错位，水平约 {:+.1}%，垂直约 {:+.1}%。请核对回贴位置。",
            100.*dx as f64/width as f64,100.*dy as f64/height as f64)));
    }
    if best<0.35 {
        return Ok(Some("保留区结构与原图差异较大，请核对构图及回图是否属于此任务。".into()));
    }
    Ok(None)
}

pub fn inspect(task:&exchange::Task,returned:&Path,cancel:&AtomicBool)->Result<Vec<String>,String>{
    check_cancel(cancel)?;
    let files=exchange::uploads(task)?;
    check_cancel(cancel)?;
    let mut output=returned_image(returned)?;
    check_cancel(cancel)?;
    let decode=|bytes:&[u8]|image::load_from_memory_with_format(bytes,ImageFormat::Png)
        .map_err(|error|format!("无法读取任务预览，{error}"));
    let source=decode(&files[0])?.into_rgb8();
    let guide=files.get(1).map(|bytes|decode(bytes).map(DynamicImage::into_luma8)).transpose()?;
    if output==source {return Err("回图与输入图完全相同，未检测到编辑结果。".into());}
    if let Some(mask)=guide.as_ref(){
        if mask.dimensions()==output.dimensions() &&
            mask.pixels().zip(output.pixels()).all(|(value,pixel)|pixel.0==[value[0];3]){
            return Err("回图是黑白蒙版，请选择生成后的成片。".into());
        }
    }
    let mut warnings=Vec::new();
    if let Some(reference)=files.get(2){
        let sample=decode(reference)?.into_rgb8();
        if sample==output {return Err("回图是同组参考图，请核对下载内容。".into());}
        if matching_shape(&sample,&output){
            let resized=image::imageops::thumbnail(&output,sample.width(),sample.height());
            if nearly_unchanged(&sample,&resized,None,cancel)? {
                warnings.push("回图与同组参考图几乎一致，请确认未下载参考图。".into());
            }
        }
    }
    let (width,height)=output.dimensions();
    if width<source.width().min(64) || height<source.height().min(64){
        return Err("回图尺寸过小，请下载原尺寸图片。".into());
    }
    let first=output.get_pixel(0,0);
    if output.pixels().all(|pixel|pixel==first) {
        return Err("回图为单一颜色，疑似空白图或黑屏。".into());
    }
    let highlights=output.as_raw().iter().filter(|&&channel|channel>5).take(1+output.as_raw().len()/1000).count();
    let shadows=output.as_raw().iter().filter(|&&channel|channel<250).take(1+output.as_raw().len()/1000).count();
    if highlights<=output.as_raw().len()/1000 || shadows<=output.as_raw().len()/1000 {
        warnings.push("画面接近全黑或全白，请检查是否完整生成。".into());
    }
    if !matching_shape(&source,&output){
        warnings.push(format!("回图 {width}×{height} 与原预览 {}×{} 比例相差超过 2%，请核对裁切。",source.width(),source.height()));
        return Ok(warnings);
    }
    if source.dimensions()!=output.dimensions(){
        output=image::imageops::thumbnail(&output,source.width(),source.height());
    }
    if guide.as_ref().is_some_and(|mask|resembles_mask(&output,mask)){
        warnings.push("回图与黑白蒙版高度相似，请核对是否返回了选区图。".into());
    }
    if nearly_unchanged(&source,&output,guide.as_ref(),cancel)?{
        warnings.push(if task.is_extend{"扩图边缘几乎没有变化，请检查是否已补全。"}
            else if task.full{"整张回图几乎没有变化，请核对编辑要求。"}
            else{"选区内几乎没有变化，请核对编辑要求和蒙版。"}.into());
    }
    if let Some(mask)=guide{
        if let Some(warning)=drift(&source,&output,&mask,cancel)?{warnings.push(warning);}
    }
    check_cancel(cancel)?;
    Ok(warnings)
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{batch::BatchOptions,local::LocalLayer,studio::Target};
    use image::{Luma,Rgb};

    fn pattern(width:u32,height:u32)->RgbImage{
        RgbImage::from_fn(width,height,|column,row|{
            let value=((column/4*73+row/7*39+(column/5)*(row/8)*23)%170+20) as u8;
            Rgb([value,value+8,value+16])
        })
    }

    #[test]
    fn structure_check_rejects_drift_but_accepts_light_and_edited_area(){
        let cancel=AtomicBool::new(false);
        let source=pattern(128,96);
        let mask=GrayImage::from_fn(128,96,|column,row|{
            Luma([if (40..72).contains(&column)&&(31..70).contains(&row){255}else{0}])
        });
        let shifted=RgbImage::from_fn(128,96,|column,row|*source.get_pixel((column+10)%128,row));
        assert!(drift(&source,&shifted,&mask,&cancel).unwrap().unwrap().contains("错位"));
        let relit=RgbImage::from_fn(128,96,|column,row|{
            if mask.get_pixel(column,row)[0]>0 {Rgb([220,20,40])}
            else {Rgb(source.get_pixel(column,row).0.map(|value|value+12))}
        });
        assert!(drift(&source,&relit,&mask,&cancel).unwrap().is_none());
        assert!(!nearly_unchanged(&source,&relit,Some(&mask),&cancel).unwrap());
        let outside_only=RgbImage::from_fn(128,96,|column,row|{
            if mask.get_pixel(column,row)[0]==0 {*relit.get_pixel(column,row)}
            else{*source.get_pixel(column,row)}
        });
        assert!(nearly_unchanged(&source,&outside_only,Some(&mask),&cancel).unwrap());
        assert!(drift(&pattern(8,7),&pattern(8,7),&GrayImage::new(8,7),&cancel).unwrap().is_none());
    }

    #[test]
    fn inspect_recognizes_attachments_and_distinguishes_local_full_and_outpaint(){
        let cancel=AtomicBool::new(false);
        let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir=std::env::temp_dir().join(format!("luma-inspect-{}-{stamp}",std::process::id()));
        fs::create_dir(&dir).unwrap();
        let source=dir.join("source.png");
        let sample=dir.join("sample.png");
        let result=dir.join("returned.png");
        let original=pattern(160,120);
        original.save(&source).unwrap();
        pattern(84,62).save(&sample).unwrap();
        let mut opts=BatchOptions::default();
        opts.params.local_layers.push(LocalLayer{radius:16.,..Default::default()});
        let style=exchange::Reference::open(&sample,exchange::ReferenceKind::Outfit).unwrap();
        let local=exchange::prepare_series(&source,&dir,&opts,Target::Selection(0),"西装",&style,&cancel).unwrap();
        for (name,reason) in [("01-image.png","输入图"),("02-mask.png","蒙版"),("03-reference.png","参考图")]{
            let input=local.dir.join("upload").join(name);
            assert!(inspect(&local,&input,&cancel).unwrap_err().contains(reason));
        }
        RgbImage::new(160,120).save(&result).unwrap();
        assert!(inspect(&local,&result,&cancel).unwrap_err().contains("空白"));
        RgbImage::new(160,160).save(&result).unwrap();
        assert!(inspect(&local,&result,&cancel).unwrap_err().contains("空白"));
        pattern(80,80).save(&result).unwrap();
        assert!(inspect(&local,&result,&cancel).unwrap().iter().any(|note|note.contains("比例")));
        pattern(16,12).save(&result).unwrap();
        assert!(inspect(&local,&result,&cancel).unwrap_err().contains("过小"));
        let guide=image::open(local.dir.join("upload/02-mask.png")).unwrap().into_luma8();
        image::imageops::resize(&guide,320,240,image::imageops::FilterType::Nearest).save(&result).unwrap();
        assert!(inspect(&local,&result,&cancel).unwrap().iter().any(|note|note.contains("蒙版")));
        RgbImage::from_fn(160,120,|column,row|{
            if guide.get_pixel(column,row)[0]==0 {Rgb(original.get_pixel(column,row).0.map(|value|value+10))}
            else{*original.get_pixel(column,row)}
        }).save(&result).unwrap();
        assert!(inspect(&local,&result,&cancel).unwrap().iter().any(|note|note.contains("选区内")));
        let full=exchange::prepare_full(&source,&dir,&opts,"提亮",&cancel).unwrap();
        assert!(inspect(&full,&result,&cancel).unwrap().is_empty());
        RgbImage::from_fn(160,120,|col,row|Rgb([((col+row)%3) as u8;3])).save(&result).unwrap();
        assert!(inspect(&full,&result,&cancel).unwrap().iter().any(|note|note.contains("全黑")));
        let extended=exchange::prepare(&source,&dir,&opts,Target::Extend([25,0,0,0]),"扩图",&cancel).unwrap();
        let mut photograph=image::open(extended.dir.join("upload/01-image.png")).unwrap().into_rgb8();
        for row in 0..120 {
            for column in 0..40 {photograph.put_pixel(column,row,Rgb([30,95,140]));}
        }
        photograph.save(&result).unwrap();
        assert!(inspect(&extended,&result,&cancel).unwrap().is_empty());
        fs::write(&result,b"invalid").unwrap();
        assert!(inspect(&local,&result,&cancel).is_err());
        assert!(inspect(&local,&result,&AtomicBool::new(true)).unwrap_err().contains("取消"));
        fs::remove_dir_all(dir).unwrap();
    }
}

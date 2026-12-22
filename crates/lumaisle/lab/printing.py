"""Offline print preview and print-ready pages. No jobs are sent to a device."""
import io
from pathlib import Path
from PIL import Image,ImageCms,ImageFilter,ImageDraw,ImageOps
import numpy as np


def profile(path):
    f=Path(path)
    if not f.is_file() or f.stat().st_size>32*1024**2 or f.suffix.lower() not in ('.icc','.icm'):
        raise ValueError("请选择有效的 ICC/ICM 配置文件")
    try:
        p=ImageCms.ImageCmsProfile(io.BytesIO(f.read_bytes()))
    except Exception as e:
        raise ValueError("ICC 打印配置文件无法解析") from e
    if p.profile.xcolor_space.strip() not in ("RGB","CMYK","GRAY"):
        raise ValueError("暂不支持该打印配置文件的色彩通道")
    return p


def proof(r):
    src=ImageCms.createProfile("sRGB")
    paper=profile(r["icc"])
    intent=ImageCms.Intent.RELATIVE_COLORIMETRIC if r.get('relative',True) else ImageCms.Intent.PERCEPTUAL
    proof_intent=ImageCms.Intent.ABSOLUTE_COLORIMETRIC if r.get("paper",True) else ImageCms.Intent.RELATIVE_COLORIMETRIC
    flags=ImageCms.Flags.SOFTPROOFING|ImageCms.Flags.BLACKPOINTCOMPENSATION
    with Image.open(r['files'][0]) as source:
        im=source.convert("RGB")
    def apply(mark):
        opts=flags|ImageCms.Flags.GAMUTCHECK if mark else flags
        t=ImageCms.buildProofTransformFromOpenProfiles(src,src,paper,"RGB","RGB",intent,proof_intent,flags=opts)
        return ImageCms.applyTransform(im,t)
    preview=apply(False)
    ratio=None
    if r.get('gamut'):
        warn=apply(True)
        mask=np.any(np.asarray(warn)!=np.asarray(preview),axis=2)
        ratio=round(float(mask.mean())*100,2)
        preview.paste((255,0,162),(0,0,*preview.size),Image.fromarray(mask.astype('uint8')*217))
    result=Image.new('RGB',(preview.width*2+6,preview.height),(32,34,40))
    result.paste(im);result.paste(preview,(im.width+6,0))
    with open(r['out'],'xb')as stream:
        result.save(stream,'PNG',icc_profile=ImageCms.ImageCmsProfile(src).tobytes())
    return dict(profile=ImageCms.getProfileName(paper).strip()[:120],gamut_pct=ratio,size=list(result.size))


def contact(r):
    sheet={'a4':(210,297),'a3':(297,420),'6inch':(101.6,152.4),'letter':(215.9,279.4)}[r['sheet']]
    if r.get("landscape"):sheet=sheet[::-1]
    dpi=r['dpi'];cols,rows=r['columns'],r['rows']
    if dpi not in (150,240,300)or not (1<=rows<=10 and 1<=cols<=8):raise ValueError("纸张规格或行列设置无效")
    margin=round(r['margin']*dpi/25.4);gap=round(2*dpi/25.4)
    W,H=[round(x*dpi/25.4) for x in sheet]
    cw=(W-2*margin-gap*(cols-1))//cols;ch=(H-2*margin-gap*(rows-1))//rows
    if min(cw,ch)<52 or margin<0:raise ValueError("留白过大或行列过多")
    paths=r['files'];per=cols*rows
    if len(paths)>per*60:raise ValueError("每次最多导出 60 页，请减小选片范围")
    # Store page-sized JPEG intermediates on disk, not all pages in RAM.
    pages=[]
    try:
        for offset in range(0,len(paths),per):
            canvas=Image.new('RGB',(W,H),'white')
            draw=ImageDraw.Draw(canvas)
            label_height=round(4.2*dpi/25.4) if r.get("numbers") else 0
            for j,file in enumerate(paths[offset:offset+per]):
                x=margin+(j%cols)*(cw+gap);y=margin+(j//cols)*(ch+gap)
                size=(cw,ch-label_height)
                with Image.open(file)as src:
                    rgb=src.convert('RGB')
                    pic=(ImageOps.fit if r.get('fill') else ImageOps.contain)(rgb,size,Image.Resampling.LANCZOS)
                if r['sharpen']:
                    pic=pic.filter(ImageFilter.UnsharpMask(radius=max(0.65,dpi/215.),percent=r['sharpen'],threshold=3))
                canvas.paste(pic,(x+(cw-pic.width)//2,y+(size[1]-pic.height)//2))
                if label_height:
                    draw.text((x,y+size[1]),f"{offset+j+1:03d}",fill=(52,52,52),font_size=max(10,label_height*2//3))
            if Path(r['out']).suffix.lower()=='.jpg':
                if len(paths)>per:raise ValueError("多页排版请选择 PDF")
                with open(r['out'],"xb")as f:canvas.save(f,"JPEG",quality=96,subsampling=0,dpi=(dpi,dpi),icc_profile=ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes())
                return dict(pages=1,count=len(paths),size=[W,H],dpi=dpi)
            page=Path(r['out']).parent/f"print-{offset}.jpg"
            canvas.save(page,'JPEG',quality=96,subsampling=0)
            pages.append(Image.open(page))
        with open(r['out'],"xb")as f:
            pages[0].save(f,'PDF',resolution=dpi,save_all=True,append_images=pages[1:],quality=96,title="LumaIsle")
        return dict(pages=len(pages),count=len(paths),size=[W,H],dpi=dpi)
    finally:
        for p in pages:p.close()

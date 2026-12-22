"""Local merge engine. All source TIFFs are produced by the host renderer.
OpenCV runs on a bounded proxy for registration, then warps original pixels.
"""
from pathlib import Path
import math
import numpy as np
import cv2 as cv
cv.setNumThreads(4)
cv.ocl.setUseOpenCL(False)
cv.setRNGSeed(625)
LIMIT = 60000000


def size_ok(w, h):
    if min(w, h)<8 or max(w,h)>48000 or int(w)*int(h)>LIMIT:
        raise ValueError("输出画幅异常或超过 6000 万像素，请缩小处理长边或减少拼接照片")


def image(file):
    src = cv.imdecode(np.fromfile(file,dtype=np.uint8),cv.IMREAD_UNCHANGED)
    if src is None or src.ndim!=3 or src.shape[2]!=3 or src.dtype not in (np.uint8,np.uint16):
        raise ValueError("请使用三通道 8/16 位照片")
    size_ok(*src.shape[1::-1])
    return src if src.dtype == np.uint16 else src.astype(np.uint16)*257


def save(file, im):
    ext=Path(file).suffix.lower()
    size_ok(*im.shape[1::-1])
    if ext=='.hdr':
        if im.dtype!=np.float32 or not np.isfinite(im).all():
            raise ValueError("HDR 输出包含无效数据")
        ok,data=cv.imencode(".hdr",im)
    else:
        if im.dtype!=np.uint16:
            im=np.clip(np.rint(im*65535),0,65535).astype('uint16')
        if ext in ('.jpg','.jpeg'):
            ok,data=cv.imencode('.jpg',(im.astype(np.uint32)//257).astype(np.uint8),[cv.IMWRITE_JPEG_QUALITY,96])
        elif ext in ('.tif','.tiff'):
            ok,data=cv.imencode('.tif',im,[cv.IMWRITE_TIFF_COMPRESSION,1])
        elif ext=='.png':
            ok,data=cv.imencode('.png',im,[cv.IMWRITE_PNG_COMPRESSION,2])
        else:
            raise ValueError("支持 TIFF、PNG 和 JPEG")
    if not ok:
        raise ValueError("保存图片失败")
    with open(file,'xb') as f:
        f.write(memoryview(data))


def small(a, long=1450):
    scale=min(1.,long/max(a.shape[:2]))
    return (cv.resize(a,None,fx=scale,fy=scale,interpolation=cv.INTER_AREA) if scale<1 else a),scale


def gray(a):
    v=cv.cvtColor(a,cv.COLOR_BGR2GRAY)
    if v.dtype==np.uint16:
        v=cv.convertScaleAbs(v,alpha=1/257.)
    return v


def features(a):
    g=gray(a)
    g=cv.createCLAHE(2.5,(8,8)).apply(g)
    k,d=cv.SIFT_create(nfeatures=6500,contrastThreshold=0.018).detectAndCompute(g,None)
    return np.float32([p.pt for p in k]),d


def correspond(source,target):
    p,d=source
    q,e=target
    if d is None or e is None or min(len(d),len(e))<8:
        return None
    pairs=cv.BFMatcher(cv.NORM_L2).knnMatch(d,e,k=2)
    good=[a for a,b in pairs if a.distance<b.distance*0.75]
    if len(good)<8:
        return None
    return p[[m.queryIdx for m in good]],q[[m.trainIdx for m in good]]


def alignment(a,b,scale):
    # Map b onto a. A flat pair has no information for estimating motion.
    ga,gb=gray(a),gray(b)
    unit=np.eye(3)
    if max(ga.std(),gb.std())<1.5:
        return unit,0
    pairs=correspond(features(b),features(a))
    if pairs is not None:
        p,q=pairs
        affine,mask=cv.estimateAffinePartial2D(p,q,method=cv.RANSAC,ransacReprojThreshold=2.2,maxIters=3500,confidence=0.997)
        n=int(mask.sum()) if mask is not None else 0
        if affine is not None and n>=8 and n>=len(p)*0.24:
            zoom=np.linalg.norm(affine[:,0])
            if 0.94<=zoom<=1.06 and abs(affine[1,0])<0.15 and max(abs(affine[:,2]))<max(ga.shape)*0.22:
                affine[:,2]/=scale
                return np.vstack([affine,[0,0,1]]),n
    # Use relative gradients for low-feature translated frames, never chase
    # an offset using absolute luminance across a bracket.
    w=cv.createHanningWindow(ga.shape[::-1],cv.CV_32F)
    edge=lambda x:cv.Laplacian(cv.GaussianBlur(x,(5,5),0.9),cv.CV_32F)
    (x,y),score=cv.phaseCorrelate(edge(gb),edge(ga),w)
    if score>0.18 and abs(x)<a.shape[1]*0.18 and abs(y)<a.shape[0]*0.18:
        unit[:2,2]=np.array([x,y])/scale
        return unit,0
    if min(ga.std(),gb.std())<3 and max(ga.std(),gb.std())>18:
        raise ValueError("有曝光帧几乎没有可供对齐的细节，请移除该帧或固定机位后关闭自动对齐")
    raise ValueError("曝光组没有可靠对应点。请检查是否来自相同机位，三脚架拍摄可关闭自动对齐")


def linear(rgb):
    c=rgb.astype(np.float32)/65535.
    return np.where(c<=0.04045,c/12.92,((c+0.055)/1.055)**2.4)


def luminance(a):
    return a[:,:,0]*0.0722+a[:,:,1]*0.7152+a[:,:,2]*0.2126


def gamma(a):
    a=np.maximum(0,a)
    return np.where(a<0.0031308,12.92*a,1.055*np.power(a,1/2.4)-0.055)


def ratio(a,b):
    # Robust exposure ratio in common non-saturated areas.
    u,v=luminance(linear(a)),luminance(linear(b))
    ok=(u>0.009)&(v>0.009)&(u<0.89)&(v<0.89)
    if ok.sum()<max(12,ok.size*0.002):
        u,v=u[u>0.0001],v[v>0.0001]
        if len(u)<12 or len(v)<12:
            raise ValueError("曝光帧缺少有效信号")
        return float(np.median(v)/np.median(u))
    return float(np.median(v[ok]/u[ok]))


def response_curve(anchor, shot):
    # The same scene under two JPEG development curves may not be related by
    # a single gain. Model that monotone relation for motion detection only.
    a,b=gray(anchor).ravel(),gray(shot).ravel()
    joint=np.bincount(a.astype(np.int32)*256+b,minlength=65536).reshape(256,256)
    count=joint.sum(1)
    support=np.flatnonzero(count>=max(8,a.size//60000))
    if not len(support):
        return np.full(256,float(np.median(b)),np.float32)
    med=np.argmax(np.cumsum(joint,axis=1)>=(count[:,None]*0.5),axis=1)
    values=np.interp(np.arange(256),support,med[support])
    return cv.GaussianBlur(np.maximum.accumulate(values).astype(np.float32)[None,:],(7,1),1.4)[0]


def tone(values, strength):
    # Continuous shoulder keeps midtones close to the reference exposure.
    l=luminance(values)
    knee=0.84-0.48*strength
    high=np.maximum(0.,l-knee)
    compressed=knee+high/(1.+high/(1.-knee))
    y=np.where(l>knee,compressed,l)
    if strength>0:
        y=np.power(y,1.-0.13*strength)
    result=values*(y/np.maximum(l,1.e-7))[:,:,None]
    peak=np.max(result,axis=2)
    k=np.minimum(1.,(1.-y)/np.maximum(peak-y,1.e-6))
    result=y[:,:,None]+(result-y[:,:,None])*np.clip(k,0.,1.)[:,:,None]
    return np.clip(gamma(result),0.,1.)


def largest_rect(mask):
    # On a conservative, downscaled occupancy mask, largest all-true rectangle
    # by a monotone histogram stack. Refine exact edges on the original.
    step=max(1,math.ceil(max(mask.shape)/1050))
    h,w=mask.shape
    m=mask[:h//step*step,:w//step*step].reshape(h//step,step,w//step,step).min(axis=(1,3))
    bars=np.zeros(m.shape[1],dtype=int)
    best=(0,0,0,0,0)
    for y,row in enumerate(m):
        bars=(bars+1)*(row!=0)
        stack=[]
        for i,v in enumerate([*bars,0]):
            left=i
            while stack and stack[-1][1]>v:
                x,height=stack.pop()
                best=max(best,((i-x)*height,x,y+1-height,i,y+1))
                left=x
            if v and (not stack or stack[-1][1]<v):
                stack.append((left,v))
    _,x,y,r,b=best
    x,y,r,b=[int(v)*step for v in (x,y,r,b)]
    if r<=x or b<=y:
        raise ValueError("找不到可用公共画幅")
    while x and mask[y:b,x-1].all():x-=1
    while y and mask[y-1,x:r].all():y-=1
    while r<w and mask[y:b,r].all():r+=1
    while b<h and mask[b,x:r].all():b+=1
    return x,y,r,b


def hdr(files,work,align=True,deghost=65,strength=65,ev=None,crop=False,output_hdr=False):
    if not 2<=len(files)<=12:
        raise ValueError("每组包围曝光需要 2–12 张照片")
    views=[];shape=None;sc=1.
    for f in files:
        im=image(f)
        if shape is None:shape=im.shape
        if shape!=im.shape:raise ValueError("曝光组的像素尺寸和方向必须一致")
        v,sc=small(im,1250)
        views.append(v.copy() if v is im else v)
        del im
    h,w=shape[:2]
    levels=[float(np.median(gray(v))) for v in views]
    ref=sorted(range(len(views)),key=lambda i:levels[i])[len(views)//2]
    if ev:
        if len(ev)!=len(files) or not all(math.isfinite(x) and abs(x)<=20 for x in ev):
            raise ValueError("每张图片须对应一个 −20 至 20 的 EV")
        ref=sorted(range(len(ev)),key=lambda i:ev[i])[len(ev)//2]
    elif max(levels)-min(levels)<1 and all(float(gray(v).std())<1.5 for v in views):
        raise ValueError("曝光组没有亮度变化")
    a=views[ref]
    transforms=[];gains=[];points=[];curves=[]
    for i,v in enumerate(views):
        H,n=alignment(a,v,sc) if i!=ref and align else (np.eye(3),0)
        transforms.append(H);points.append(n)
        M=H.copy();M[:2,2]*=sc
        proxy=cv.warpPerspective(v,M,a.shape[1::-1],borderMode=cv.BORDER_REPLICATE)
        gain=2.**(ev[i]-ev[ref]) if ev else (ratio(a,proxy)if i!=ref else 1.)
        if not 1/4096<=gain<=4096:raise ValueError("曝光差距过大，请重新选择曝光组")
        gains.append(gain)
        curves.append(response_curve(a,proxy))
    del views
    # A mapped staging buffer keeps high-resolution imports bounded by one
    # decoded file and a narrow output stripe instead of n full float frames.
    aligned=[]
    for i,H in enumerate(transforms):
        arr=np.memmap(work/f"frame{i}.bin",mode="w+",shape=shape,dtype=np.uint16)
        src=image(files[i])
        if np.array_equal(H,np.eye(3)):arr[:]=src
        else:cv.warpPerspective(src,H,(w,h),dst=arr,borderMode=cv.BORDER_REFLECT_101)
        del src
        aligned.append(arr)
    overlap=np.ones((h,w),np.uint8)
    valid=[]
    for H in transforms:
        inv=np.linalg.inv(H);valid.append(inv)
        if crop:overlap&=cv.warpPerspective(np.ones((h,w),np.uint8),H,(w,h),flags=cv.INTER_NEAREST)
    result=np.empty(shape,dtype=np.float32 if output_hdr else np.uint16)
    rejected=0
    for top in range(0,h,96):
        left=max(top-6,0);right=min(top+102,h)
        anchor=aligned[ref][left:right]
        base=linear(anchor)
        y0=luminance(base)
        basegray=gray(anchor)
        weighted=np.zeros_like(base);weights=np.zeros_like(y0)
        xx=np.arange(w,dtype=np.float32)[None,:]
        yy=np.arange(left,right,dtype=np.float32)[:,None]
        moving=np.zeros_like(y0)
        for i,src in enumerate(aligned):
            pixels=src[left:right]
            lin=linear(pixels)
            y=luminance(lin)
            lin/=gains[i]
            signal=gray(pixels).astype(np.float32)/255.
            confidence=np.maximum(0.00003,1.-np.abs(2.*signal-1.))**1.65
            confidence[np.max(pixels,axis=2)>65200]*=0.002
            if i!=ref:
                M=valid[i]
                u=M[0,0]*xx+M[0,1]*yy+M[0,2]
                v=M[1,0]*xx+M[1,1]*yy+M[1,2]
                confidence*=(u>=0)&(v>=0)&(u<=w-1)&(v<=h-1)
                if deghost:
                    predicted=curves[i][basegray]
                    err=abs(predicted-signal*255.)
                    # Ignore clipped reference values, which carry little
                    # evidence of motion. Reject only coherent spatial blobs.
                    known=(basegray>8)&(basegray<246)
                    bad=(known&(err>50.-deghost*0.32)).astype(np.float32)
                    bad=(cv.boxFilter(bad,-1,(5,5))>0.46).astype(np.float32)
                    reject=cv.GaussianBlur(cv.dilate(bad,np.ones((5,5),np.uint8)),(9,9),1.65)
                    confidence*=1.-reject
                    moving=np.maximum(moving,reject)
            weighted+=lin*confidence[:,:,None]
            weights+=confidence
        scene=weighted/np.maximum(weights,1e-15)[:,:,None]
        if deghost:
            scene+=(base-scene)*moving[:,:,None]
        block=slice(top-left,min(h,top+96)-left)
        rejected+=int(np.count_nonzero(moving[block]>0.5))
        result[top:top+96]=scene[block] if output_hdr else np.rint(tone(scene[block],strength/100.)*65535.).astype(np.uint16)
    bounds=(0,0,w,h) if not crop else largest_rect(overlap)
    x,y,r,b=bounds
    report=dict(reference=ref+1,aligned=align,inliers=points,ev=[round(math.log2(g),3) for g in gains],
                motion_pct=round(rejected*100/(w*h),3),offsets=[[round(float(H[0,2]),2),round(float(H[1,2]),2)]for H in transforms],
                radiance=output_hdr,estimated=not bool(ev))
    return result[y:b,x:r],report


def projected(src,projection,focal):
    height,width=src.shape[:2]
    if projection=="plane":return src,np.full((height,width),255,np.uint8)
    if projection not in ("cylinder","sphere"):raise ValueError("不支持该投影")
    f=width*focal
    cx=(width-1)*0.5;cy=(height-1)*0.5
    half=int(f*math.atan(cx/f))
    result=np.zeros((height,2*half+1,3),np.uint16);mask=np.zeros(result.shape[:2],np.uint8)
    yaw=np.arange(-half,half+1,dtype=np.float32)[None,:]/f
    X=(cx+f*np.tan(yaw)).astype(np.float32)
    for j in range(0,height,160):
        pitch=(np.arange(j,min(height,j+160),dtype=np.float32)[:,None]-cy)/f
        if projection=="sphere":pitch=np.tan(pitch)
        Y=(cy+f*pitch/np.cos(yaw)).astype(np.float32)
        result[j:j+160]=cv.remap(src,np.broadcast_to(X,Y.shape).copy(),Y,cv.INTER_LINEAR)
        mask[j:j+160]=((Y>=0)&(Y<height-1)&(X>=0)&(X<width-1))*255
    return result,mask


def pair_matrix(first,second,w,h,plane):
    points=correspond(second,first)
    if points is None:raise ValueError("重叠纹理不足。请按拍摄顺序选择相邻照片，建议至少 30% 重叠")
    a,b=points
    if plane:
        H,inliers=cv.findHomography(a,b,cv.RANSAC,3.,maxIters=4500,confidence=0.998)
    else:
        affine,inliers=cv.estimateAffinePartial2D(a,b,method=cv.RANSAC,ransacReprojThreshold=3.2,maxIters=4500)
        H=np.vstack([affine,[0.,0.,1.]]) if affine is not None else None
    if H is None or inliers is None or inliers.sum()<10 or inliers.mean()<0.21:
        raise ValueError("匹配不稳定。请改用有明确共同参照物的相邻照片")
    corners=np.float32([[0,0],[w,0],[w,h],[0,h]])
    projected=cv.perspectiveTransform(corners[None],H)[0]
    if not np.isfinite(projected).all() or not cv.isContourConvex(projected) or not 0.24<abs(cv.contourArea(projected))/(w*h)<4.0:
        raise ValueError("透视变换不稳定，请更换投影方式")
    return H,int(inliers.sum())


def panorama(files,work,projection="plane",focal=0.9,crop=True):
    if not 2<=len(files)<=16 or not 0.35<=focal<=6:raise ValueError("请选择 2–16 张有重叠的照片和有效焦距")
    transforms=[np.eye(3)];counts=[];sizes=[];last=None;scale_prev=None
    for file in files:
        shot=image(file)
        h,w=shot.shape[:2]
        a,scale=small(shot,1650)
        a,mask=projected(a,projection,focal)
        pts=features(a)
        projected_width=w if projection=='plane' else int(w*focal*math.atan((w-1)/(2*w*focal)))*2+1
        sizes.append((projected_width,h))
        if last is not None:
            H,n=pair_matrix(last,pts,a.shape[1],a.shape[0],projection=='plane')
            transforms.append(transforms[-1]@np.diag([1./scale_prev,1./scale_prev,1.])@H@np.diag([scale,scale,1.]))
            counts.append(n)
        scale_prev=scale;last=pts
        del shot,a,mask
    middle=np.linalg.inv(transforms[len(files)//2])
    transforms=[middle@H for H in transforms]
    corners=[cv.perspectiveTransform(np.float32([[[0,0],[w,0],[w,h],[0,h]]]),H)[0]for (w,h),H in zip(sizes,transforms)]
    extent=np.concatenate(corners)
    if not np.isfinite(extent).all()or np.max(np.abs(extent))>200000:raise ValueError("全景投影越界，请缩小画面或分段拼接")
    x,y=np.floor(extent.min(axis=0)).astype(int)
    w,h=map(int,np.ceil(extent.max(axis=0)).astype(int)-[x,y])
    size_ok(w,h)
    if max(w,h)>=32500 or max(max(s)for s in sizes)>=32500:
        raise ValueError("全景单边超过 32499，请缩小处理长边")
    base=np.zeros((h,w,3),np.uint16);coverage=np.zeros((h,w),np.uint8)
    shift=np.array([[1,0,-x],[0,1,-y],[0,0,1]],np.float64)
    factors=[]
    for path,H,quad in zip(files,transforms,corners):
        src,mask=projected(image(path),projection,focal)
        dx,dy=np.maximum(0,np.floor(quad.min(axis=0)).astype(int)-[x,y])
        right,bottom=np.minimum([w,h],np.ceil(quad.max(axis=0)).astype(int)-[x,y])
        W,L=int(right-dx),int(bottom-dy)
        size_ok(W,L)
        M=np.array([[1,0,-dx],[0,1,-dy],[0,0,1]],np.float64)@shift@H
        new=cv.warpPerspective(src,M,(W,L),borderMode=cv.BORDER_REPLICATE)
        flag=cv.warpPerspective(mask,M,(W,L),flags=cv.INTER_NEAREST)
        del src,mask
        dest=base[dy:bottom,dx:right]; prior=coverage[dy:bottom,dx:right]
        if not factors:
            dest[:]=new;prior[:]=flag;factors.append(1.);continue
        shared=(flag>0)&(prior>0)
        if shared.sum()<min(W*L*0.025,45000):raise ValueError("拼接重叠过少，请调整顺序或焦距")
        joint=shared[::5,::5]
        v1=gray(dest[::5,::5])[joint].astype(np.float32)
        v2=gray(new[::5,::5])[joint].astype(np.float32)
        ok=(v1>10)&(v2>10)&(v1<246)&(v2<246)
        gain=float(np.clip(np.median(v1[ok]/v2[ok]),0.70,1.42)) if ok.any() else 1.
        factors.append(round(gain,4))
        # Distances measured in the overlap ROI, including a one-pixel border.
        dist=lambda m:cv.distanceTransform(cv.copyMakeBorder(m,1,1,1,1,cv.BORDER_CONSTANT,value=0),cv.DIST_L2,3)[1:-1,1:-1]
        old_d=dist(prior)
        new_d=dist(flag)
        for j in range(0,L,128):
            strip=slice(j,min(L,j+128))
            alpha=np.clip(0.5+(new_d[strip]-old_d[strip])/max(32.,min(W,L)*0.08),0.,1.)
            alpha=np.where(prior[strip]==0,1.,alpha)
            alpha=np.where(flag[strip]==0,0.,alpha)[:,:,None]
            value=dest[strip].astype(np.float32)
            value+=alpha*(new[strip]*np.float32(gain)-value)
            dest[strip]=np.clip(np.rint(value),0,65535).astype(np.uint16)
        prior[:]=np.maximum(prior,flag)
        del new,flag,old_d,new_d,shared
    base[coverage==0]=0
    x0,y0,x1,y1=largest_rect(coverage)if crop else (0,0,w,h)
    if (x1-x0)*(y1-y0)<0.45*max(a*b for a,b in sizes):raise ValueError("自动裁切后范围过小，请改用圆柱投影或关闭裁切")
    return base[y0:y1,x0:x1],dict(projection=projection,inliers=counts,gains=factors,uncropped=[w,h],cropped=crop)


def merge(request,work):
    files=request['files']
    operation=request['kind']
    output=Path(request['out'])
    hdr_file=output.suffix.lower()=='.hdr'
    if hdr_file and operation!='hdr':raise ValueError("仅单组 HDR 支持线性 .hdr")
    kwargs={'align':request.get('align',True),'deghost':request.get('deghost',65),'strength':request.get('strength',65)}
    if operation=='hdr':
        result,info=hdr(files,work,**kwargs,ev=request.get('ev'),crop=request.get('crop',False),output_hdr=hdr_file)
    else:
        notes=[]
        if operation=='hdr-pano':
            step=request['bracket']
            if step<2 or len(files)%step or len(files)<step*2:raise ValueError("HDR 全景需要至少两组且每组曝光张数一致")
            parts=[]
            for i in range(0,len(files),step):
                group=work/f"bracket{i}"
                group.mkdir()
                block,r=hdr(files[i:i+step],group,**kwargs)
                f=work/f"fused{i}.tif"
                save(f,block);parts.append(str(f));notes.append(r)
                del block
                for cache in group.glob("frame*.bin"):cache.unlink()
            files=parts
        result,info=panorama(files,work,request['projection'],request['focal'],request['crop'])
        info['brackets']=notes
    save(output,result)
    info['size']=list(result.shape[1::-1])
    return info

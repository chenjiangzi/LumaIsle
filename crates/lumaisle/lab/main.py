"""Private one-request bridge. Receives local paths via stdin only."""
import json
import os
from pathlib import Path
import sys

os.environ["OPENBLAS_NUM_THREADS"]="1"
os.environ["OPENCV_LOG_LEVEL"]="ERROR"


def perspective(r):
    """Estimate roll and vertical convergence on a bounded preview using line support."""
    from imaging import image,gray,small,cv,np
    a=gray(small(image(r['files'][0]),1250)[0])
    h,w=a.shape
    lines=cv.createLineSegmentDetector().detect(a)[0]
    if lines is None:raise ValueError("未找到清晰的水平或垂直参照线")
    segments=lines.reshape(-1,4)
    delta=segments[:,2:]-segments[:,:2]
    lengths=np.linalg.norm(delta,axis=1)
    valid=lengths>max(24,min(h,w)*0.08)
    mid=(segments[:,:2]+segments[:,2:])*0.5
    angles=(np.degrees(np.arctan2(delta[:,1],delta[:,0]))+90)%180-90
    near_h=(abs(angles)<16)&valid
    near_v=(abs(angles)>69)&valid
    values=np.r_[angles[near_h],((angles[near_v]+180)%180)-90]
    weights=np.r_[lengths[near_h],lengths[near_v]]
    if len(weights)<3 or weights.sum()<min(w,h)*0.33:
        raise ValueError("参照线不足，请使用引导线或手动校正")
    ix=np.argsort(values)
    roll=float(values[ix[np.searchsorted(weights[ix].cumsum(),weights.sum()/2)]])
    active=(abs(values-roll)<4.)
    if active.sum()>=2:roll=float(np.average(values[active],weights=weights[active]))
    correction=-roll
    v=0.
    if near_v.sum()>=4:
        x=(mid[near_v,0]-w*0.5)/(w*0.5)
        slopes=delta[near_v,0]/delta[near_v,1]
        keep=abs(slopes)<0.35
        for _ in range(3):
            if keep.sum()<3 or np.ptp(x[keep])<0.45:break
            k,b=np.polyfit(x[keep],slopes[keep],1,w=np.sqrt(lengths[near_v][keep]))
            keep=abs(slopes-(k*x+b))<0.043
            if keep.sum()>=3 and np.ptp(x[keep])>0.45:
                v=float(np.clip(-k*h/w/0.003,-75,75))
                if not near_h.any():correction=float(np.degrees(np.arctan(b)))
    return dict(angle=round(correction,2),vertical=round(v,1),horizontal_lines=int(near_h.sum()),vertical_lines=int(near_v.sum()))


def dispatch(r):
    kind=r.get('kind')
    if kind in ('collection','new-collection'):
        from collection import save,page
        return save(r) if kind=='new-collection' else page(r)
    if kind=='catalog':
        from catalog import inventory
        return inventory(r)
    if kind=='perspective':return perspective(r)
    if kind in ('hdr','pano','hdr-pano'):
        from imaging import merge
        return merge(r,Path(r['out']).parent)
    if kind in ('proof','print'):
        from printing import contact,proof
        return proof(r)if kind=='proof' else contact(r)
    raise ValueError("未识别的摄影工具")


if __name__=="__main__":
    import traceback
    try:
        request=json.loads(sys.stdin.buffer.read(2*1024*1024))
        response=dispatch(request)
        data=json.dumps(response,ensure_ascii=False,allow_nan=False)
        if len(data)>12*1024*1024:raise ValueError("本页数据过大，请降低每页照片数量")
        print(data)
    except Exception as err:
        print(json.dumps({"error":str(err)[:360]},ensure_ascii=False))
        sys.exit(1)

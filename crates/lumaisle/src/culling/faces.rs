//! Work previews for detection and sharpness. For distant groups, read one
//! original JPEG at a time to avoid judging a blink from a 3-pixel eye.
use lumacore::image::ImageF;
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Summary {
    pub detected: usize,
    pub open: usize,
    pub closed: usize,
    pub smiles: usize,
    pub soft: usize,
    pub sharpness: Option<f32>,
    pub blink_boxes: [[f32;4];8],
}

impl Summary {
    pub fn uncertain(self) -> usize {
        self.detected - self.open - self.closed
    }

    pub fn bonus(self) -> f32 {
        // Prefer a group with everyone visible and both eyes open.
        // A smile breaks close ties only. Neutral expressions are never flagged.
        if self.detected == 0 { return 0.; }
        let total = self.detected as f32;
        let eyes = self.open as f32 / total;
        let sharp = (self.sharpness.unwrap_or(0.) * 4.).min(0.9);
        0.30 * eyes + 0.50 * sharp + 0.08 * self.smiles as f32 / total
    }
}

pub(super) fn assess(img: &ImageF, detector: &Path, mesh: &Path,
                     original: Option<&Path>) -> Result<Summary, String> {
    let mut faces = lumacore::face::detect_faces(img, detector)?;
    // YuNet sorts by area. Distant spectators and tiny background detections
    // should not disqualify a foreground subject's otherwise usable frame.
    if let Some(main) = faces.first() {
        let minimum = 0.15 * main.bbox[2] * main.bbox[3];
        faces.retain(|f| f.bbox[2] * f.bbox[3] >= minimum);
    }
    let distant = faces.len() > 1 && faces.iter().any(|f| f.bbox[2]*(img.w as f32) < 70.);
    let full = original.filter(|_| distant).and_then(|path| lumacore::io::load(path).ok())
        .filter(|source| {
            let ratio = source.img.w as f64 * img.h as f64 / (source.img.h as f64 * img.w as f64);
            source.img.w > img.w && (ratio-1.).abs() < 0.005
        });
    let mut out = Summary { detected: faces.len(), ..Default::default() };
    for face in faces {
        let [x, y, w, h] = face.bbox;
        let work = full.as_ref().filter(|_| w*(img.w as f32)<70.).map_or(img,|s|&s.img);
        if w * (work.w as f32) < 28. || h * (work.h as f32) < 28. || x+w > 1.02 || y+h > 1.02 {
            continue;
        }
        let points = lumacore::facemesh::landmarks(work, face.bbox, mesh)?;
        let Some(m) = expression(&points, work.w, work.h) else { continue };
        let detail = face_detail(img, face.bbox);
        out.sharpness = Some(out.sharpness.map_or(detail, |old| old.min(detail)));
        if detail < 0.072 { out.soft += 1; }
        let count = out.closed;
        m.record(&mut out);
        if out.closed > count {
            out.blink_boxes[count] = face.bbox;
        }
    }
    Ok(out)
}

struct Expression {
    eyes: [f32; 2],
    lift: f32,
    width: f32,
}

impl Expression {
    fn record(&self, summary: &mut Summary) {
        let [left, right] = self.eyes;
        if left.max(right) <= 0.13 || left.min(right) < 0.09 {
            summary.closed += 1;
        } else if left.min(right) > 0.16 {
            summary.open += 1;
        }
        if self.lift > 0.08 && self.width > 0.78 {
            summary.smiles += 1;
        }
    }
}

// Work in pixels along the eye line. Correcting both roll and aspect is
// important for vertical captures and group shots near the frame edges.
fn expression(lm: &[[f32; 2]], width: usize, height: usize) -> Option<Expression> {
    if lm.len() < 468 { return None; }
    let point = |n: usize| [lm[n][0]*width as f32, lm[n][1]*height as f32];
    let delta = |i, j| {
        let (p, q) = (point(i), point(j));
        [p[0]-q[0],p[1]-q[1]]
    };
    let dist = |[x,y]: [f32;2]| x.hypot(y);
    let eye = |a,b,top,bottom| {
        let [x,y] = delta(b,a);
        let base = x*x + y*y;
        let gap = |i,j| {
            let [u,v] = delta(i,j);
            (x*v-y*u).abs()/base
        };
        let [a,b,c] = top;
        let [d,e,f] = bottom;
        (base.sqrt(), (gap(a,d)+gap(b,e)+gap(c,f))/3.)
    };
    let (l, le) = eye(33,133,[160,159,158],[144,145,153]);
    let (r, re) = eye(362,263,[385,386,387],[380,374,373]);
    let [dx,dy] = delta(263,33);
    let span = dx.hypot(dy);
    let mouth = dist(delta(291,61));
    let across = |i| {
        let [x,y] = delta(i,33);
        (x*dx+y*dy)/(span*span)
    };
    // Side views and obscured eyes can shrink a landmark span to a few
    // pixels. Leave these faces undecided, instead of calling them blinks.
    if l.min(r) < 6. || l.min(r) < 0.52*l.max(r) || span < 18.
        || !(0.24..=0.76).contains(&across(4)) || !(0.18..=1.0).contains(&(mouth/span))
        || !(0.0..=0.68).contains(&le) || !(0.0..=0.68).contains(&re) {
        return None;
    }
    let down = |i,j| {
        let [x,y] = delta(i,j);
        (y*dx-x*dy)/span
    };
    let lift = (down(13,61)+down(14,291))/(2.*mouth);
    Some(Expression{eyes:[le,re],lift,width:mouth/(span-0.5*(l+r))})
}

// A rapid change confined to the centre of an edge is sharper than one
// spread over several pixels. Measure within the face so a textured backdrop
// cannot give a soft portrait an artificially high ranking.
fn face_detail(img: &ImageF, [x,y,w,h]: [f32;4]) -> f32 {
    let range = |origin:f32, len:f32, size:usize| {
        let start = (((origin+0.12*len) * size as f32) as usize).max(2);
        let end = (((origin+0.88*len) * size as f32) as usize).min(size.saturating_sub(2));
        start..end
    };
    let cols = range(x,w,img.w);
    let rows = range(y,h,img.h);
    let mut fine = 0.;
    let mut broad = 0.;
    let luma = |idx| {
        let [r,g,b] = img.get(idx);
        0.213*r+0.715*g+0.072*b
    };
    for y in rows {
        for x in cols.clone() {
            let i = y*img.w+x;
            let p = luma(i);
            for step in [1,img.w] {
                let a = (2.*p-luma(i-step)-luma(i+step)).abs();
                let b = (p-luma(i-2*step)).abs()+(p-luma(i+2*step)).abs();
                if b < 0.055 { continue; }
                fine += a.min(b);
                broad += b;
            }
        }
    }
    if broad < 0.25 { 0. } else { fine/broad }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(tilt: f32, gap: f32) -> Vec<[f32;2]> {
        let mut points = vec![[0.5,0.5];478];
        let (s,c) = tilt.sin_cos();
        let mut set = |i:usize,u:f32,v:f32| {
            points[i]=[(150.+u*c-v*s)/300.,(230.+u*s+v*c)/460.];
        };
        for (i,x) in [(33,-54.),(133,-24.),(362,24.),(263,54.)] {set(i,x,0.);}
        for (i,x) in [(160,-47.),(159,-39.),(158,-31.),(385,31.),(386,39.),(387,47.)] {set(i,x,-gap/2.);}
        for (i,x) in [(144,-47.),(145,-39.),(153,-31.),(380,31.),(374,39.),(373,47.)] {set(i,x,gap/2.);}
        set(4,0.,27.);
        set(61,-36.,47.);
        set(291,36.,47.);
        set(13,0.,54.);
        set(14,0.,57.);
        points
    }

    #[test]
    fn eyelids_and_smile_follow_head_angle_and_frame_aspect() {
        for a in [-0.72, 0., 0.4] {
            let mut f=Summary { detected: 3, ..Default::default() };
            for d in [8.,4.5,0.5] {
                expression(&mesh(a,d),300,460).unwrap().record(&mut f);
            }
            assert_eq!((f.open,f.closed,f.uncertain(),f.smiles),(1,1,1,3));
        }
        assert!(expression(&mesh(0.,1.),26,38).is_none());
        assert!(expression(&[],300,460).is_none());
        let mut side=mesh(0.,1.);
        side[4][0]=0.67;
        assert!(expression(&side,300,460).is_none());
    }

    #[test]
    fn sharp_background_cannot_hide_loss_of_detail_in_face() {
        let mut img = ImageF::new(100,100);
        for i in 0..img.n() {img.set(i,[if (i%100)/8%2==0 {0.2}else{0.8};3]);}
        let rect=[0.25,0.25,0.5,0.5];
        let sharp=face_detail(&img,rect);
        for y in 25..75 {
            for x in 25..75 {img.set(y*100+x,[(x as f32-25.)/50.;3]);}
        }
        assert!(sharp > 0.05);
        assert!(face_detail(&img,rect)<0.03);
    }
}

//! Local retouching after geometry. Sample the unpainted layer so overlapping dabs
//! never copy pixels produced by the same stroke back into their own source.
use crate::{image::ImageF, liquify::sample};
use serde::{Deserialize, Serialize};

#[path = "inpaint.rs"]
mod fill;
pub use fill::{inpaint, inpaint_model};
pub(crate) use fill::composite as fill_selection;
#[path = "retouch_tone.rs"]
mod tone;
use tone::ToneRange;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Heal,
    Patch,
    Clone,
    Inpaint,
    Pedestrian,
    Dodge,
    DodgeShadows,
    DodgeHighlights,
    Burn,
    BurnShadows,
    BurnHighlights,
    Saturate,
    Desaturate,
}

impl Mode {
    pub fn tonal(self) -> bool {
        !matches!(self, Self::Heal | Self::Clone | Self::Patch | Self::Inpaint | Self::Pedestrian)
    }

    fn tone(self, c: [f32; 3], amount: f32) -> [f32; 3] {
        let range = match self {
            Self::DodgeShadows | Self::BurnShadows => ToneRange::Shadows,
            Self::DodgeHighlights | Self::BurnHighlights => ToneRange::Highlights,
            Self::Saturate | Self::Desaturate => return tone::sponge(c, amount, self == Self::Saturate, true),
            _ => ToneRange::Midtones,
        };
        let burn = matches!(self, Self::Burn | Self::BurnHighlights | Self::BurnShadows);
        tone::dodge_burn(c, amount, range, burn, true)
    }
}

// Use max-coverage within one stroke. Overlapping dabs should not build up
// exposure when the mouse slows down. Allocate only its bounding rectangle.
fn apply_tone(img: &mut ImageF, stroke: &Stroke) {
    let (w,h)=(img.w,img.h);
    let radius = (stroke.radius.min(0.12) * w.max(h) as f32).max(1.);
    let (mut x0,mut y0,mut x1,mut y1)=(w,h,0,0);
    for &[x,y] in &stroke.points {
        if !(0.0..=1.).contains(&x) || !(0.0..=1.).contains(&y) {continue;}
        x0=x0.min((x*w as f32-radius-1.) as usize);
        y0=y0.min((y*h as f32-radius-1.) as usize);
        x1=x1.max(((x*w as f32+radius+1.) as usize).min(w));
        y1=y1.max(((y*h as f32+radius+1.) as usize).min(h));
    }
    if x0>=x1 || y0>=y1 {return;}
    let mut mask=vec![0.;(x1-x0)*(y1-y0)];
    fill::paint_region(&mut mask, w,h,stroke,[x0,y0,x1,y1]);
    for (j,row) in mask.chunks_exact(x1-x0).enumerate() {
        for (i,&strength) in row.iter().enumerate() {
            if strength <= 0. {continue;}
            let index=(j+y0)*w+i+x0;
            img.set(index,stroke.mode.tone(img.get(index),strength));
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub mode: Mode,
    pub radius: f32,
    pub opacity: f32,
    pub feather: f32,
    /// Offset in fractions of image width and height, relative to the destination.
    #[serde(default)]
    pub offset: [f32; 2],
    pub points: Vec<[f32; 2]>,
}

// Pick a neighbouring clean patch by comparing its boundary with the target ring.
// The mean difference also lets a sampled patch follow the destination skin tone.
fn patch(img: &ImageF, x: f32, y: f32, r: f32, stroke: &Stroke) -> ([f32; 2], [f32; 3]) {
    let (w, h) = (img.w as f32, img.h as f32);
    let manual = [stroke.offset[0] * w, stroke.offset[1] * h];
    if stroke.mode == Mode::Clone {
        return (manual, [0.; 3]);
    }
    let mut best = (f32::INFINITY, [0.; 2], [0.; 3]);
    const N: usize = 16;
    let ring: [_; N] = std::array::from_fn(|i| {
        let a = std::f32::consts::TAU * i as f32 / N as f32;
        let (s, c) = a.sin_cos();
        let (u, v) = (x + 1.05 * r * c, y + 1.05 * r * s);
        (u, v, sample(img, u, v))
    });
    let candidates = if stroke.mode == Mode::Heal { N } else { 1 };
    for i in 0..candidates {
        let [dx, dy] = if stroke.mode == Mode::Heal {
            let (s, c) = (std::f32::consts::TAU * i as f32 / N as f32).sin_cos();
            [c * 2.35 * r, s * 2.35 * r]
        } else {
            manual
        };
        let mut sum = [0.0; 3];
        let mut error = 0.0;
        for (u, v, target) in ring {
            let (sx, sy) = (u + dx, v + dy);
            if sx < 0.0 || sx >= w || sy < 0.0 || sy >= h {
                error += 4.0;
            }
            let source = sample(img, sx, sy);
            for k in 0..3 {
                let d = target[k] - source[k];
                sum[k] += d;
                error += d * d;
            }
        }
        if error < best.0 {
            best = (error, [dx, dy], sum.map(|d| d / N as f32));
        }
    }
    (best.1, best.2)
}

pub(crate) fn apply(img: &ImageF, strokes: &[Stroke]) -> Result<ImageF, String> {
    let mut dst = img.clone_par();
    let (w, h) = (img.w as f32, img.h as f32);
    let mut mask = Vec::new();
    for stroke in strokes {
        if stroke.mode == Mode::Inpaint {
            if mask.is_empty() { mask.resize(img.n(), 0.0); }
            fill::paint(&mut mask, img.w, img.h, stroke);
            continue;
        }
        if !mask.is_empty() {
            fill::composite(&mut dst, &mask)?;
            mask.clear();
        }
        if stroke.mode==Mode::Pedestrian {
            if let Some(&point)=stroke.points.first() {
                let selection=crate::local::pedestrian(&dst,point)?;
                fill::composite(&mut dst,&selection)?;
            }
            continue;
        }
        if stroke.mode.tonal() {
            apply_tone(&mut dst, stroke);
            continue;
        }
        let r = (stroke.radius.clamp(0.0, 0.12) * w.max(h)).max(1.0);
        if stroke.radius <= 0.0 || stroke.opacity <= 0.0 {
            continue;
        }
        for &[nx, ny] in &stroke.points {
            if !(0.0..=1.).contains(&nx) || !(0.0..=1.).contains(&ny) {
                continue;
            }
            let (x, y) = (nx * w - 0.5, ny * h - 0.5);
            let ([dx, dy], bias) = patch(img, x, y, r, stroke);
            let fade = stroke.feather.clamp(0.01, 1.0);
            for j in (y - r).ceil().max(0.) as usize..((y + r).floor() + 1.).min(h) as usize {
                for i in (x - r).ceil().max(0.) as usize..((x + r).floor() + 1.).min(w) as usize {
                    let distance = ((i as f32 - x).powi(2) + (j as f32 - y).powi(2)).sqrt();
                    if distance >= r {
                        continue;
                    }
                    let (sx, sy) = (i as f32 + dx, j as f32 + dy);
                    if sx < 0.0 || sy < 0.0 || sx >= w || sy >= h {
                        continue;
                    }
                    let t = ((1.0 - distance / r) / fade).min(1.0);
                    let alpha = t * t * (3.0 - 2.0 * t) * stroke.opacity.clamp(0., 1.);
                    let patch = sample(img, sx, sy);
                    let idx = j * img.w + i;
                    let prev = dst.get(idx);
                    dst.set(idx, std::array::from_fn(|k| prev[k] + alpha * (patch[k] + bias[k] - prev[k])));
                }
            }
        }
    }
    if !mask.is_empty() { fill::composite(&mut dst, &mask)?; }
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::liquify::Liquify;
    use crate::project::Project;

    #[test]
    fn tone_brush_respects_coverage_range_and_paint_order() {
        let img=ImageF::from_vec(101,71,[0.54,0.38,0.31].repeat(101*71));
        let mut stroke=Stroke{mode:Mode::Dodge,radius:0.1,opacity:0.55,feather:0.5,offset:[0.;2],points:vec![[0.5,0.5]]};
        let run=|s:&Stroke|apply(&img,std::slice::from_ref(s)).unwrap();
        let mid=35*101+50;
        let bright=run(&stroke);
        assert!(bright.get(mid)[0]>img.get(mid)[0]);
        assert_eq!(bright.get(0),img.get(0));
        stroke.points.push([0.5,0.5]);
        assert_eq!(bright.data,run(&stroke).data);
        stroke.mode=Mode::Burn;
        assert!(run(&stroke).get(mid)[0]<img.get(mid)[0]);
        for (mode,more) in [(Mode::Saturate,true),(Mode::Desaturate,false)] {
            stroke.mode=mode;
            assert_eq!(tone::saturation(run(&stroke).get(mid))>tone::saturation(img.get(mid)),more);
        }
        let c=[0.15;3];
        assert!(Mode::DodgeShadows.tone(c,0.3)[0]>Mode::DodgeHighlights.tone(c,0.3)[0]);
        stroke.points=vec![[0.,0.],[1.,1.]];
        assert_ne!(run(&stroke).get(0),img.get(0));
    }

    #[test]
    fn spots_use_the_neighbourhood_and_survive_project_roundtrip() {
        let mut img = ImageF::new(101, 101);
        img.data.fill(0.4);
        img.set(5100, [0.9; 3]);
        let mut p = Project::default();
        p.liquify.repairs.push(Stroke {
            mode: Mode::Heal, radius: 0.05, opacity: 1.0, feather: 0.4,
            offset: [0.; 2], points: vec![[0.5; 2]],
        });
        let q = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(q.liquify, p.liquify);
        let result = crate::liquify::apply(&img, &q.liquify).unwrap();
        assert_eq!(img.get(5100), [0.9; 3]);
        assert!((result.get(5100)[0] - 0.4).abs() < 1e-5);
        assert_eq!(result.get(0), img.get(0));
        p.liquify.clear_warp();
        assert!(!p.liquify.is_identity());
        p.liquify.clear();
        assert_eq!(p.liquify, Liquify::default());
    }

    #[test]
    fn clone_obeys_offset_opacity_and_bounds() {
        let mut img = ImageF::new(20, 12);
        img.set(4 * 20 + 2, [1.0, 0.5, 0.0]);
        let stroke = Stroke {
            mode: Mode::Clone, radius: 0.08, opacity: 0.5, feather: 0.3,
            offset: [-0.5, 0.], points: vec![[12.5/20., 4.5/12.], [0., 0.]],
        };
        let result = apply(&img, &[stroke]).unwrap();
        assert_eq!(result.get(4 * 20 + 12), [0.5, 0.25, 0.0]);
        assert_eq!(result.get(0), [0.; 3]);
    }
}

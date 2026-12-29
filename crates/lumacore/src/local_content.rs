//! Content operations share the local selection, brush corrections and edge refinement.
//! All removal masks are combined on the unchanged local input, then grades and
//! backdrops are composited in layer order. Previewing a mask never runs LaMa.
use super::{ImageF, LocalLayer, Prepared, Shape};
use crate::{color::smoothstep, image::clamp01, layers::{ImageLayer, sample_rgba}};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    #[default]
    Grade,
    Remove,
    Strands,
    Replace,
    Sunset,
    Flare,
    Mist,
    Rain,
    Snow,
}

impl Action {
    pub(super) fn is_grade(&self) -> bool { *self == Self::Grade }
}

pub(super) enum Effect {
    Picture { src: Arc<image::RgbaImage>, step: f32, origin: [f32;2] },
    Flare { center: [f32;2], axis: [f32;2], unit: f32 },
    Weather { action: Action, center: [f32;2], unit: f32 },
}

impl Effect {
    pub(super) fn prepare(layer: &LocalLayer, w: usize, h: usize, working: crate::io::ColorSpace) -> Result<Option<Self>, String> {
        let width = w as f32;
        let height = h as f32;
        let x = clamp01(layer.offset_x / 100.);
        let y = clamp01(layer.offset_y / 100.);
        let zoom = layer.zoom.clamp(100., 300.) / 100.;
        Ok(match layer.action {
            Action::Grade | Action::Remove | Action::Strands => None,
            Action::Replace => {
                let path = layer.backdrop.clone().ok_or("未选择换景素材，请选择本地图片")?;
                let src = ImageLayer { path, ..Default::default() }.source_in(working)?;
                let (sw, sh) = (src.width() as f32, src.height() as f32);
                if sw == 0. || sh == 0. { return Err("换景素材尺寸无效".into()); }
                // Cover the output frame at every aspect ratio. The sliders pan
                // over only the available excess, so a gap cannot be exposed.
                let step = (sw/width).min(sh/height) / zoom;
                let origin = [(sw-width*step)*x, (sh-height*step)*y];
                Some(Self::Picture { src, step, origin })
            }
            Action::Flare => Some(Self::Flare {
                center: [x*width, y*height],
                axis: [(0.5-x)*width, (0.5-y)*height],
                unit: width.min(height) * zoom,
            }),
            action => Some(Self::Weather {
                action, center: [x*width, y*height],
                unit: width.min(height) * zoom,
            }),
        })
    }

    #[inline]
    pub(super) fn pixel(&self, x: usize, y: usize, base: [f32;3]) -> ([f32;3], f32) {
        let (x,y) = (x as f32+0.5, y as f32+0.5);
        match self {
            Self::Picture { src, step, origin } => {
                let u = (origin[0] + x*step - 0.5).clamp(0., (src.width()-1) as f32);
                let v = (origin[1] + y*step - 0.5).clamp(0., (src.height()-1) as f32);
                let [r,g,b,a] = sample_rgba(src, u, v);
                ([r,g,b].map(|c| c as f32/255.), a as f32/255.)
            }
            Self::Flare { center, axis, unit } => {
                // Optical axis and Screen blending adapted from PhotoCraft
                // crates/algo/src/lens_flare.rs at f58d30c04719237d61e2cfd0c93938de957e1221.
                // Copyright (c) 2026 ArtCraft Team and PhotoCraft contributors.
                // MIT, see ../licenses/PhotoCraft-MIT.txt. Custom radial light profiles.
                let u = (x-center[0])/unit;
                let v = (y-center[1])/unit;
                let r2 = u*u+v*v;
                let core = 1.1/(1.+4000.*r2);
                let glow = 0.48/(1.+42.*r2);
                let streak = 0.18/(1.+32.*u*u+45000.*v*v);
                let mut light = [core+glow+streak, core+0.78*glow+streak, core+0.50*glow+streak];
                for (t,r,tint) in [(0.68,0.028,[0.05,0.09,0.06]), (1.25,0.055,[0.04,0.08,0.12]),
                    (1.54,0.015,[0.09,0.11,0.05]), (1.82,0.10,[0.15,0.08,0.04])] {
                    let dx = u - t*axis[0]/unit;
                    let dy = v - t*axis[1]/unit;
                    let d = (dx*dx+dy*dy)/(r*r);
                    if d > 1.2 { continue; }
                    let k = (0.35+0.65*smoothstep(0.6,1.,d))*(1.-smoothstep(0.96,1.2,d));
                    for i in 0..3 { light[i] += tint[i]*k; }
                }
                (std::array::from_fn(|i| base[i]+clamp01(light[i])*(1.-base[i]).max(0.)), 1.)
            }
            Self::Weather { action, center, unit } => {
                let u = (x-center[0])/unit;
                let v = (y-center[1])/unit;
                let blend = |t: [f32;3], a: f32| std::array::from_fn(|i| base[i]+(t[i]-base[i])*a);
                let target = match action {
                    Action::Sunset => {
                        let d = u*u + v*v;
                        let glow = 0.50/(1.+12.*d) + 0.42/(1.+340.*d);
                        let warm = [1., 0.58, 0.22];
                        std::array::from_fn(|i| {
                            let c = base[i] * [1.03,0.94,0.84][i];
                            clamp01(c + (1.-c) * glow * warm[i])
                        })
                    }
                    Action::Mist => {
                        let horizon = 1. / (1. + 10.*v*v);
                        blend([0.91,0.94,0.98], 0.06 + 0.38*horizon)
                    }
                    Action::Snow | Action::Rain => {
                        // Work in image-relative coordinates so crop previews and
                        // full-size exports place the same flakes or streaks.
                        let rain = *action == Action::Rain;
                        let x = x/unit;
                        let y = y/unit;
                        let a = particle(x,y,39.,rain)*0.48 + particle(x,y,19.,rain)*0.78
                            + particle(x,y,8.,rain)*0.38;
                        let ambient = if rain {0.05} else {0.11*(1.-0.6*v.abs()).max(0.)};
                        let haze = if rain {[0.36,0.48,0.57]} else {[0.81,0.90,1.]};
                        let tinted = blend(haze, ambient);
                        std::array::from_fn(|i| tinted[i]+(1.-tinted[i])*clamp01(a))
                    }
                    _ => unreachable!(),
                };
                (target,1.)
            }
        }
    }
}

// Integer cell noise. A particle fits inside its cell including its soft edge.
#[inline]
fn particle(x:f32, y:f32, frequency:f32, rain:bool) -> f32 {
    let a = (if rain {x+0.23*y} else {x}) * frequency;
    let b = y * frequency;
    let mut bits = (a as u32).wrapping_mul(0x7feb352d) ^ (b as u32).wrapping_mul(0x846ca68b)
        ^ (frequency as u32).wrapping_mul(0xb5297a4d);
    bits ^= bits >> 16;
    bits = bits.wrapping_mul(0x45d9f3b);
    bits ^= bits >> 16;
    if bits & 3 == 0 { return 0.; }
    let r = 0.35 + 0.65*((bits>>24) as f32/255.);
    let dx = a.fract() - (0.10 + 0.80*((bits>>4)&1023) as f32/1023.);
    let dy = b.fract() - if rain {0.5} else {0.10 + 0.80*((bits>>14)&1023) as f32/1023.};
    if rain {
        (1.-smoothstep(0.,0.024*r,dx.abs())) * (1.-smoothstep(0.,0.45*r,dy.abs())) * 0.7
    } else {
        let radius = 0.085*r;
        1.-smoothstep(0.04,1.,(dx*dx+dy*dy)/(radius*radius))
    }
}

pub(super) fn remove(img: &mut ImageF, layers: &mut Vec<Prepared>, person: Option<&[f32]>) -> Result<(),String> {
    let w = img.w;
    let mut mask = vec![0f32; img.n()];
    for layer in layers.iter_mut() {
        let weight = |i:usize| layer.weight((i%w) as f32+0.5, (i/w) as f32+0.5,
            person.map_or(0., |m| m[i]), img.get(i));
        if layer.action == Action::Remove {
            mask.par_iter_mut().enumerate().for_each(|(i,a)| {
                let k = weight(i);
                // Ignore tiny segmentation tails. LaMa treats any nonzero
                // value as a hole when constructing its binary network input.
                if k >= 1./255. { *a = a.max(k * layer.opacity); }
            });
        } else if layer.coverage.is_empty() && matches!(layer.shape,Shape::ColorRange|Shape::LuminanceRange) {
            layer.coverage = (0..img.n()).into_par_iter().map(|i| (255.*weight(i)).round() as u8).collect();
        }
    }
    layers.retain(|l| l.action != Action::Remove);
    crate::repair::fill_selection(img, &mask)
}

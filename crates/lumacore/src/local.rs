//! Non-destructive local grading on the cropped image. Positions are percentages of the
//! frame, while distances use the shorter side to keep radial masks circular on any crop.

use std::{borrow::Cow, path::Path};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::image::{clamp01, ImageF};
mod advanced;
pub use advanced::{Advanced,Combine,Component};

#[path = "segmentation.rs"]
mod segmentation;
#[path="jacket.rs"]
mod jacket;
#[path="strand.rs"]
mod strand;
#[path = "person_selection.rs"]
mod person_selection;
pub use segmentation::{pet_model, segmentation_model, scene_model,wardrobe_model};
pub(crate) use segmentation::{portrait_alpha,visible_face,fabric_plane};
pub(crate) use segmentation::{pedestrian,survey_scene};
#[path = "selection.rs"]
mod selection;
#[path = "local_content.rs"]
mod content;
pub use content::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Full,
    Radial,
    Linear,
    Person,
    /// One connected person selected at the cropped frame's x/y percentage.
    Pedestrian,
    Matte,
    Brush,
    ColorRange,
    LuminanceRange,
    MagicWand,
    DepthRange,
    Rectangle,
    Ellipse,
    Lasso,
    FaceSkin,
    BodySkin,
    Hair,
    Clothes,
    Brows,
    Eyes,
    Iris,
    Lips,
    Sky,
    Grass,
    Ground,
    Building,
    Water,
    Sand,
    Mountain,
    Rock,
    Trees,
    Flowers,
    Vehicles,
    Pets,
}

/// Normalized inverse depth, on the same pre-local canvas as the mask.
pub fn sample_depth(img:&ImageF,u:f32,v:f32)->Result<f32,String>{
    Ok(crate::bg::predict_depth(img)?.at(u.clamp(0.,1.),v.clamp(0.,1.))*100.)
}

impl Shape {
    pub fn is_outline(self) -> bool {
        matches!(self,Self::Rectangle|Self::Ellipse|Self::Lasso)
    }

    pub fn is_range(self) -> bool {
        matches!(self, Self::ColorRange | Self::LuminanceRange | Self::MagicWand)
    }

    pub fn uses_segmentation(self) -> bool {
        matches!(self, Self::FaceSkin | Self::BodySkin | Self::Hair | Self::Clothes)
    }

    pub fn uses_mesh(self) -> bool {
        matches!(self, Self::FaceSkin | Self::Brows | Self::Eyes | Self::Iris | Self::Lips)
    }

    pub fn uses_scene(self) -> bool {
        matches!(self, Self::Sky | Self::Grass | Self::Ground | Self::Building |
            Self::Water | Self::Sand | Self::Mountain | Self::Rock | Self::Trees |
            Self::Flowers | Self::Vehicles | Self::Pets | Self::Pedestrian)
    }

    pub fn is_automatic(self) -> bool {
        matches!(self, Self::Full | Self::Person | Self::Matte | Self::DepthRange) || self.uses_segmentation() || self.uses_mesh() || self.uses_scene()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushStroke {
    pub radius: f32,
    pub feather: f32,
    #[serde(default)]
    pub erase: bool,
    pub points: Vec<[f32; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalLayer {
    #[serde(skip_serializing_if="String::is_empty")]
    pub name:String,
    #[serde(skip_serializing_if="String::is_empty")]
    pub folder:String,
    #[serde(skip_serializing_if="std::ops::Not::not")]
    pub folder_hidden:bool,
    /// Protect the refined mask from automatic style grades and block AI edits to this layer.
    #[serde(skip_serializing_if="std::ops::Not::not")]
    pub style_lock: bool,
    pub shape: Shape,
    #[serde(skip_serializing_if = "Action::is_grade")]
    pub action: Action,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<std::path::PathBuf>,
    #[serde(skip_serializing_if = "is_full")]
    pub zoom: f32,
    #[serde(skip_serializing_if = "is_centered")]
    pub offset_x: f32,
    #[serde(skip_serializing_if = "is_centered")]
    pub offset_y: f32,
    #[serde(skip_serializing_if = "is_full")]
    pub opacity: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub hue: f32,
    pub enabled: bool,
    #[serde(default,skip_serializing_if="std::ops::Not::not")]
    pub protect_hands:bool,
    #[serde(default,skip_serializing_if="std::ops::Not::not")]
    pub jacket:bool,
    /// Change existing fabric without sending a photo or synthesizing pixels.
    #[serde(skip_serializing_if="Option::is_none")]
    pub fabric:Option<crate::studio::Fabric>,
    pub invert: bool,
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub feather: f32,
    pub angle: f32,
    pub exposure: f32,
    pub temperature: f32,
    pub tint: f32,
    pub shadows: f32,
    pub highlights: f32,
    /// Pre-local sRGB sample. Magic Wand also stores x/y to seed a connected area on each image.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample: Option<[u8; 3]>,
    #[serde(skip_serializing_if="Advanced::default_value")]
    pub advanced:Advanced,
    /// Extra hue samples for colour ranges. Magic Wand uses a spatial seed.
    #[serde(default, skip_serializing_if="Vec::is_empty")]
    pub sample_points: Vec<[u8; 3]>,
    pub range: f32,
    /// Edge radii in pixels on a 3000 px long edge, normalized across renders.
    #[serde(skip_serializing_if = "is_zero")]
    pub edge_shift: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub edge_smooth: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub edge_feather: f32,
    pub brush_radius: f32,
    pub brush_feather: f32,
    pub saturation: f32,
    pub contrast: f32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub strokes: Vec<BrushStroke>,
    /// Cropped-frame percentages. Optional seeds partition the foreground
    /// for clothing or precise matte selections only.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub include_points: Vec<[f32;2]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exclude_points: Vec<[f32;2]>,
    /// Geometry in percentages of the cropped image, independent of brush corrections.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<[f32;2]>,
    /// Transient preview-only overlay. Never serialized in recipes or exports.
    #[serde(skip)]
    pub preview_mask: bool,
    #[serde(skip)]
    pub preview_depth:bool,
}

fn is_zero(v: &f32) -> bool { *v == 0. }
fn is_full(v: &f32) -> bool { *v == 100. }
fn is_centered(v: &f32) -> bool { *v == 50. }

impl Default for LocalLayer {
    fn default() -> Self {
        Self {
            name:String::new(),folder:String::new(),folder_hidden:false,style_lock:false,preview_depth:false,shape: Shape::Radial, enabled: true, protect_hands:false, jacket:false, fabric:None, invert: false, x: 50.0, y: 50.0,
            action: Action::Grade, backdrop: None, zoom: 100., offset_x: 50., offset_y: 50.,
            opacity: 100., hue: 0.,
            radius: 35.0, feather: 65.0, angle: 90.0, exposure: 0.0,
            tint: 0.0, shadows: 0.0, highlights: 0.0, sample: None, sample_points: Vec::new(), advanced:Default::default(), range: 15.0,
            brush_radius: 6.0, brush_feather: 65.0,
            edge_shift: 0., edge_smooth: 0., edge_feather: 0.,
            include_points:Vec::new(), exclude_points:Vec::new(),
            temperature: 0.0, saturation: 0.0, contrast: 0.0, strokes: Vec::new(), outline:Vec::new(), preview_mask:false,
        }
    }
}

impl LocalLayer {
    fn active(&self) -> bool {
        self.enabled && (!self.folder_hidden || self.preview_mask) && (self.shape != Shape::Brush || !self.strokes.is_empty())
            && (!self.shape.is_outline() || self.outline.len()>=if self.shape==Shape::Lasso {3}else{2})
            && (!self.shape.is_range() || self.sample.is_some() || self.shape==Shape::ColorRange && !self.sample_points.is_empty())
            && (self.preview_mask || self.opacity > 0. && (self.action != Action::Grade || self.hue != 0.
            || (self.shape==Shape::Clothes && !self.invert && self.fabric.is_some_and(|f|f.amount>0))
            || self.exposure != 0.0 || self.temperature != 0.0
            || self.tint != 0.0 || self.shadows != 0.0 || self.highlights != 0.0
            || self.saturation != 0.0 || self.contrast != 0.0 || self.advanced.graded()))
    }
}

// Rasterize each stroke once at the render size. Allocate only the rows that
// contain paint. Overlapping dabs do not build up opacity inside the feather.
// Each touched pixel stores lower/upper bounds for the original mask. Painting
// raises both bounds and erasing lowers both, preserving order at intersections.
pub(crate) fn paint_rows(strokes: &[BrushStroke], w: usize, h: usize) -> Vec<Vec<[u8; 2]>> {
    let mut rows = vec![Vec::new(); h];
    let pixel = |[x, y]: [f32; 2]| [x.clamp(0., 100.) * w as f32 * 0.01, y.clamp(0., 100.) * h as f32 * 0.01];
    for stroke in strokes {
        let radius = (stroke.radius.clamp(0.2, 30.) * w.min(h) as f32 * 0.01).max(1.);
        let fade = (radius * stroke.feather.clamp(0., 100.) * 0.01).max(0.001);
        let Some(&first) = stroke.points.first() else { continue };
        let mut a = pixel(first);
        for &point in &stroke.points {
            let b = pixel(point);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let inv_len2 = (dx * dx + dy * dy).max(0.0001).recip();
            let top = (a[1].min(b[1]) - radius).max(0.) as usize;
            let bottom = (a[1].max(b[1]) + radius).ceil().min(h as f32) as usize;
            for (y, row) in rows.iter_mut().enumerate().take(bottom).skip(top) {
                if row.is_empty() {
                    row.resize(w, [0, 255]);
                }
                // Clip the segment to this scanline's radius before iterating x.
                let py = y as f32 + 0.5 - a[1];
                let (lo, hi) = if dy.abs() > 0.0001 {
                    let t1 = ((py - radius) / dy).clamp(0., 1.);
                    let t2 = ((py + radius) / dy).clamp(0., 1.);
                    (a[0] + dx * t1, a[0] + dx * t2)
                } else { (a[0], b[0]) };
                let left = (lo.min(hi) - radius).max(0.) as usize;
                let right = (lo.max(hi) + radius).ceil().min(w as f32) as usize;
                for (x, alpha) in row.iter_mut().enumerate().take(right).skip(left) {
                    let px = x as f32 + 0.5 - a[0];
                    let t = ((px * dx + py * dy) * inv_len2).clamp(0., 1.);
                    let distance = ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt();
                    let k = clamp01((radius - distance) / fade);
                    let value = (255. * k * k * (3. - 2. * k)).round() as u8;
                    for bound in alpha {
                        *bound = if stroke.erase { (*bound).min(255 - value) } else { (*bound).max(value) };
                    }
                }
            }
            a = b;
        }
    }
    rows
}

/// Share the cached clothing plane with group 1 without upscaling a full-size mask.
pub(crate) fn hair_and_background(img:&ImageF)->Result<impl Fn(f32,f32)->[f32;2]+Sync,String>{
    let mut parts=[Shape::Hair,Shape::Clothes].map(|shape|Prepared::new(&LocalLayer{shape,..Default::default()},img.w,img.h));
    segmentation::prepare(img,&mut parts)?;
    let [a,b]=parts;
    let hair=a.part.ok_or("没有得到头发分区")?;
    let cloth=b.part.ok_or("没有得到衣物分区")?;
    Ok(move|x,y|[hair.at(x,y),cloth.at(x,y)])
}

/// A bounded semantic protection map for export denoising. Retain more
/// fine structure around lashes and hair than on flat skin.
pub(crate) fn denoise_detail(img:&ImageF)->Result<impl Fn(f32,f32)->f32+Sync,String>{
    let mut parts=[Shape::Hair,Shape::FaceSkin,Shape::Eyes,Shape::Brows]
        .map(|shape|Prepared::new(&LocalLayer{shape,..Default::default()},img.w,img.h));
    segmentation::prepare(img,&mut parts)?;
    let [hair,skin,eyes,brows]=parts;
    let hair=hair.part.ok_or("缺少头发分区")?;
    let skin=skin.part.ok_or("缺少面部分区")?;
    let eyes=eyes.part.ok_or("缺少眼睛分区")?;
    let brows=brows.part.ok_or("缺少眉毛分区")?;
    Ok(move |x,y| (0.44*hair.at(x,y)).max(0.25*skin.at(x,y)).max(0.72*eyes.at(x,y)).max(0.62*brows.at(x,y)))
}

pub(crate) fn hair_zone(img:&ImageF)->Result<impl Fn(f32,f32)->f32+Sync,String>{
    let mut part=Prepared::new(&LocalLayer{shape:Shape::Hair,..Default::default()},img.w,img.h);
    segmentation::prepare(img,std::slice::from_mut(&mut part))?;
    let plane=part.part.ok_or("未得到头发分区")?;
    Ok(move|x,y|plane.at(x,y))
}

pub(crate) fn clothing_mask(img: &ImageF) -> Result<impl Fn(f32, f32) -> f32 + Sync, String> {
    let layer = LocalLayer { shape: Shape::Clothes, ..Default::default() };
    let mut part = Prepared::new(&layer, img.w, img.h);
    segmentation::prepare(img, std::slice::from_mut(&mut part))?;
    let plane = part.part.ok_or("未得到衣服分区")?;
    Ok(move |x, y| plane.at(x, y))
}

/// Share the face (eyes, brows and mouth excluded) and body planes in group 2.
/// Fade out ambiguous pixels at the boundary rather than editing them twice.
pub(crate) fn skin_regions(img: &ImageF) -> Result<impl Fn(usize, usize) -> [f32; 2] + Sync, String> {
    let mut parts = [Shape::FaceSkin, Shape::BodySkin].map(|shape| {
        Prepared::new(&LocalLayer { shape, ..Default::default() }, img.w, img.h)
    });
    segmentation::prepare(img, &mut parts)?;
    let [face, body] = parts;
    let face = face.part.ok_or("未得到面部皮肤分区")?;
    let body = body.part.ok_or("未得到身体皮肤分区")?;
    Ok(move |x, y| {
        let (u, v) = (x as f32 + 0.5, y as f32 + 0.5);
        let f = face.at(u, v);
        let b = body.at(u, v);
        let alpha = crate::color::smoothstep(0.45, 0.85, f.max(b))
            * crate::color::smoothstep(0., 0.35, (f - b).abs());
        if f > b { [alpha, 0.] } else { [0., alpha] }
    })
}

struct Prepared {
    shape: Shape,
    fabric:Option<(crate::studio::Fabric,f32)>,
    opacity: f32,
    hue: f32,
    action: Action,
    effect: Option<content::Effect>,
    preview_mask: bool,
    coverage: Vec<u8>,
    width: usize,
    part: Option<std::sync::Arc<segmentation::Plane>>,
    invert: bool,
    rows: Vec<Vec<[u8; 2]>>,
    center: [f32; 2],
    direction: [f32; 2],
    radius: f32,
    transition: f32,
    gain: [f32; 3],
    samples: Vec<[f32; 3]>,
    sample_strength:Vec<f32>,
    preview_depth:bool,
    point:Option<[f32;3]>,height:usize,
    depth:Option<std::sync::Arc<crate::bg::Depth>>,band:[f32;2],
    fine:Option<advanced::Fine>,
    sample_luma: f32,
    range: f32,
    shadows: f32,
    highlights: f32,
    contrast: f32,
    saturation: f32,
}

impl Prepared {
    fn new(layer: &LocalLayer, w: usize, h: usize) -> Self {
        let unit = w.min(h) as f32 * 0.01;
        let radius = unit * layer.radius.clamp(1.0, 100.0);
        let feather = layer.feather.clamp(0.0, 100.0) * 0.01;
        let range = layer.range.clamp(1.0, 100.0) * 0.01;
        let sample = layer.sample.unwrap_or_default().map(|v| v as f32 / 255.0);
        let mut samples=layer.sample_points.iter().take(11).map(|v|v.map(|x|x as f32/255.0)).collect::<Vec<_>>();
        if layer.sample.is_some() && !samples.iter().any(|v|v==&sample){samples.push(sample);}
        let transition = match layer.shape {
            Shape::Linear => unit * 100.0,
            Shape::ColorRange | Shape::LuminanceRange => range,
            _ => radius,
        };
        let (sin, cos) = layer.angle.clamp(-180.0, 180.0).to_radians().sin_cos();
        // -100..100 maps to +/-2 stops on the approximately gamma-2.2 RGB working buffer.
        let exposure = (layer.exposure.clamp(-100.0, 100.0) / 110.0).exp2();
        let warmth = layer.temperature.clamp(-100.0, 100.0) * 0.003;
        let tint = layer.tint.clamp(-100.0, 100.0) * 0.0015;
        Self {
            shape: layer.shape,
            opacity: clamp01(layer.opacity * 0.01),
            hue: layer.hue.clamp(-180., 180.),
            fabric:None,
            action: if layer.preview_mask {Action::Grade} else {layer.action},
            effect: None,
            preview_mask: layer.preview_mask,
            coverage: Vec::new(),
            width: w,
            part: None,
            invert: layer.invert,
            rows: if layer.strokes.is_empty() { Vec::new() } else { paint_rows(&layer.strokes, w, h) },
            center: [layer.x.clamp(0.0, 100.0) * w as f32 * 0.01, layer.y.clamp(0.0, 100.0) * h as f32 * 0.01],
            direction: [cos, sin],
            radius,
            transition: (transition * feather).max(0.001),
            sample_strength:(0..samples.len()).map(|k|layer.advanced.sample_strength.get(k).copied().unwrap_or(100).min(100)as f32*0.01).collect(),
            samples,
            preview_depth:layer.preview_mask&&layer.preview_depth,
            point:layer.advanced.point.then_some(layer.advanced.tolerance),
            depth:None,band:layer.advanced.depth.map(|v|clamp01(v/100.)),height:h,fine:None,
            sample_luma: luminance(&sample),
            range,
            shadows: layer.shadows.clamp(-100., 100.) * 0.005,
            highlights: layer.highlights.clamp(-100., 100.) * 0.005,
            gain: [exposure * (1.0 + warmth + tint), exposure * (1.0 - tint), exposure * (1.0 - warmth + tint)],
            contrast: 1.0 + layer.contrast.clamp(-100.0, 100.0) * 0.01,
            saturation: 1.0 + layer.saturation.clamp(-100.0, 100.0) * 0.01,
        }
    }

    #[inline]
    fn weight(&self, x: f32, y: f32, person: f32, source: [f32; 3]) -> f32 {
        if !self.coverage.is_empty() {
            return self.coverage[y as usize * self.width + x as usize] as f32 / 255.;
        }
        let dx = x - self.center[0];
        let dy = y - self.center[1];
        let smooth = |t: f32| {
            let t = clamp01(t);
            t * t * (3.0 - 2.0 * t)
        };
        let weight = match self.shape {
            Shape::Full => 1.,
            Shape::Radial => smooth((self.radius - (dx * dx + dy * dy).sqrt()) / self.transition),
            Shape::Linear => smooth(0.5 - (dx * self.direction[0] + dy * self.direction[1]) / self.transition),
            Shape::Person => clamp01(person),
            Shape::DepthRange=>{
                let d=self.depth.as_ref().map_or(0.,|m|m.at(x/self.width as f32,y/self.height as f32));
                let [a,b]=self.band;
                let width=(self.transition/self.radius*0.18).max(0.001);
                smooth((d-a.min(b)+width)/width)*smooth((a.max(b)+width-d)/width)
            }
            Shape::ColorRange if self.point.is_some()=>{
                self.samples.iter().zip(&self.sample_strength).map(|(s,weight)| {
                    let delta=advanced::point_distance(source,*s,self.point.unwrap());
                    smooth((1.-delta)*self.range/self.transition)*weight
                }).fold(0.,f32::max)
            }
            Shape::ColorRange => {
                let nearest=self.samples.iter().map(|s|((source[0]-s[0]).powi(2)+(source[1]-s[1]).powi(2)+(source[2]-s[2]).powi(2)).sqrt()).fold(f32::INFINITY,f32::min);
                smooth((self.range - (nearest / 3.0_f32.sqrt())) / self.transition)
            }
            Shape::LuminanceRange => smooth((self.range - (luminance(&source) - self.sample_luma).abs()) / self.transition),
            Shape::MagicWand => unreachable!("wand coverage is prepared before rendering"),
            Shape::Brush => 0.0,
            // Like garment retouching, avoid tinting uncertain skin/collar
            // pixels. Brush corrections below can still bring an edge back.
            Shape::Clothes => self.part.as_ref().map_or(0., |plane|
                crate::color::smoothstep(0.48, 0.88, plane.at(x,y))),
            _ => self.part.as_ref().map_or(0., |plane| plane.at(x, y)),
        };
        self.correct(x, y, weight)
    }

    #[inline]
    fn correct(&self, x: f32, y: f32, weight: f32) -> f32 {
        let invert = |a| if self.invert { 1.0 - a } else { a };
        let paint = |a: f32| match self.rows.get(y as usize).and_then(|row| row.get(x as usize)) {
            Some(&[lo, hi]) => a.clamp(lo as f32 / 255., hi as f32 / 255.),
            None => a,
        };
        // Invert a legacy brush after its strokes. Corrections to a generated
        // mask act on the visible selection (including inverted backgrounds).
        if self.shape == Shape::Brush { invert(paint(weight)) } else { paint(invert(weight)) }
    }

    #[inline]
    fn apply(&self, p: &mut [f32], weight: f32, x: usize, y: usize) {
        if self.preview_depth {
            if let Some(depth)=&self.depth {
                let d=depth.at((x as f32+0.5)/self.width as f32,(y as f32+0.5)/self.height as f32);
                p.copy_from_slice(&[d,d,d]);
                return;
            }
        }
        if weight <= 0.0 { return; }
        if self.preview_mask {
            for (channel,tint) in p.iter_mut().zip([1.,0.06,0.21]) {
                *channel += (tint-*channel)*weight*0.61;
            }
            return;
        }
        let weight = weight * self.opacity;
        let mut base = [p[0], p[1], p[2]];
        if let Some(effect) = &self.effect {
            let (rgb, alpha) = effect.pixel(x, y, base);
            for (c, value) in p.iter_mut().zip(rgb) {
                *c += (value - *c) * (weight * alpha);
            }
            return;
        }
        if let Some((fabric,reference))=self.fabric{
            base=crate::studio::fabric_tone(base,reference,fabric,1.);
        }
        if self.hue != 0. {
            let [h,l,s] = crate::color::rgb_to_hls(base);
            base = crate::color::hls_to_rgb([(h+self.hue).rem_euclid(360.),l,s]);
        }
        let luma = luminance(&base);
        // Smooth rolloff towards both endpoints keeps true black and white fixed.
        let tone = if luma < 0.5 { self.shadows } else { self.highlights };
        let shift = if tone == 0.0 { 0.0 } else {
            tone * (2.0 * luma - 1.0).powi(2) * 4.0 * luma * (1.0 - luma)
        };
        if let Some(fine)=&self.fine {
            let rgb=std::array::from_fn(|k| {
                let value=(luma+(base[k]-luma)*self.saturation+shift)*self.gain[k];
                clamp01((value-0.5)*self.contrast+0.5)
            });
            let target=fine.apply(rgb,(x as f32+0.5)/self.width as f32,(y as f32+0.5)/self.height as f32);
            for (c,t) in p.iter_mut().zip(target) {*c+=(t-*c)*weight;}
            return;
        }
        for ((c, channel), gain) in p.iter_mut().zip(base).zip(self.gain) {
            let value = (luma + (channel - luma) * self.saturation + shift) * gain;
            let target = clamp01((value - 0.5) * self.contrast + 0.5);
            *c += (target - *c) * weight;
        }
    }
}

#[inline]
fn luminance(pixel: &[f32]) -> f32 {
    0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2]
}

fn prepare_layers(
    working:crate::io::ColorSpace, img: &ImageF, layers: &[LocalLayer], model: Option<&Path>,
    cached_person: &mut Option<Vec<f32>>,
) -> Result<Vec<Prepared>, String> {
    let (w, h) = (img.w, img.h);
    let mut prepared: Vec<_> = layers.iter().filter(|l| l.active()).map(|l| Prepared::new(l, w, h)).collect();
    if prepared.iter().any(|l| l.shape.is_automatic() && !matches!(l.shape, Shape::Person | Shape::Full)) {
        segmentation::prepare(img, &mut prepared)?;
    }
    if prepared.iter().any(|l| l.shape == Shape::Person) {
        if cached_person.is_none() {
            let model = model.ok_or("人物蒙版缺少 bgclxc.onnx，请安装模型或停用该图层")?;
            // Use the same subject scale for both preview and export. At full
            // resolution the model can classify large parts of a face as background.
            *cached_person = Some(crate::bg::person_mask(img, model)
                .map_err(|e| format!("人物蒙版识别失败：{e}"))?);
        }
    } else {
        *cached_person = None;
    }
    let person = cached_person.as_deref();
    let hands=if layers.iter().any(|l|l.active()&&l.protect_hands) {
        Some(crate::hands::Guard::all(img)?)
    }else{None};
    let mut defog_field = None;
    for (layer, settings) in prepared.iter_mut().zip(layers.iter().filter(|l| l.active())) {
        if settings.shape==Shape::DepthRange { layer.depth=Some(crate::bg::predict_depth(img)?); }
        if !settings.preview_mask && settings.action==Action::Grade && settings.advanced.graded(){
            layer.fine = Some(advanced::Fine::new(img, &settings.advanced, &mut defog_field));
        }
        if settings.fabric.is_some() && settings.shape==Shape::Clothes && !settings.invert &&
            settings.action==Action::Grade && settings.include_points.is_empty(){
            // A colour-only change never extends on to bare shoulders.
            let fine=segmentation::fabric_plane(img)?;
            let (fw,fh) = if w.max(h)>1000 {
                let ratio=1000./w.max(h)as f32;
                (((w as f32*ratio).round()as usize).max(1),((h as f32*ratio).round()as usize).max(1))
            }else{(w,h)};
            let mut mask=vec![0;fw*fh];
            for (i,m) in mask.iter_mut().enumerate(){
                let x=((i%fw)as f32+0.5)*w as f32/fw as f32;
                let y=((i/fw)as f32+0.5)*h as f32/fh as f32;
                *m=crate::image::clamp255(fine(x,y)) as u8;
            }
            layer.part=Some(std::sync::Arc::new(segmentation::Plane::new(mask,fw,fh,img)));
        }else if settings.jacket && settings.shape==Shape::Clothes{
            if !settings.include_points.is_empty()||!settings.exclude_points.is_empty(){
                return Err("单人点选与肩袖扩展不能同时启用，请改用画笔补充".into());
            }
            jacket::extend(img,layer)?;
        }
        if settings.include_points.is_empty() && settings.exclude_points.is_empty() {
            selection::prepare(img, layer, settings, person);
        } else {
            person_selection::prepare(img, layer, settings)?;
        }
        advanced::compose(img,layer,&settings.advanced.components,model,person)?;
        // The same alpha is used for red overlay, local grading and export.
        // Protect the fingers after all feathering and brush operations.
        if let Some(guard)=hands.as_ref().filter(|h|settings.protect_hands&&!h.is_empty()) {
            if layer.coverage.is_empty() {
                layer.coverage=(0..img.n()).into_par_iter().map(|i|{
                    let p=person.as_ref().map_or(0.,|values|values[i]);
                    let weight=layer.weight((i%w)as f32+0.5,(i/w)as f32+0.5,p,img.get(i));
                    crate::image::clamp255(weight)as u8
                }).collect();
            }
            layer.coverage.par_iter_mut().enumerate().for_each(|(i,v)|{
                if *v>0{*v=(*v as f32*guard.visibility(i%w,i/w)).round() as u8;}
            });
        }
        if !settings.preview_mask && settings.action==Action::Grade && settings.shape==Shape::Clothes && !settings.invert{
            if let Some(fabric)=settings.fabric.filter(|f|f.amount>0){
                let step=w.max(h).div_ceil(360).max(1);
                let mut lumas=vec![];
                for y in (0..h).step_by(step){
                    for x in (0..w).step_by(step){
                        let pixel=img.get(y*w+x);
                        if layer.weight(x as f32+0.5,y as f32+0.5,0.,pixel)>0.63{
                            lumas.push(crate::skin::luma(pixel));
                        }
                    }
                }
                let mid=lumas.len()/2;
                if !lumas.is_empty(){
                    let value=lumas.select_nth_unstable_by(mid,f32::total_cmp).1.clamp(0.06,0.93);
                    layer.fabric=Some((fabric,value));
                }
            }
        }
        if !settings.preview_mask {
            layer.effect = content::Effect::prepare(settings, w, h, working)?;
        }
    }
    Ok(prepared)
}

/// Export exactly the refined selection shown by the mask preview. Effects
/// (including replacement paths and removal) must not enter the mask.
pub(crate) fn selection_alpha(img: &ImageF, layer: &LocalLayer, model: Option<&Path>) -> Result<Vec<u8>, String> {
    let alpha=rasterize(img,layer,model)?;
    if alpha.iter().all(|&a|a==0){return Err("选区为空，请检查蒙版或用画笔添加区域".into());}
    Ok(alpha)
}

#[derive(Debug)]
pub struct MaskStats {
    pub coverage:f32,
    pub feather:f32,
    pub histograms:[[f32;64];4],
    pub width:usize,
    pub height:usize,
    pub preview:Vec<u8>,
}
/// Weight each sample by coverage. The four distributions correspond to
/// luminance, hue (weighted by chroma), saturation, and HSL lightness.
pub fn mask_stats(img:&ImageF,layer:&LocalLayer,model:Option<&Path>)->Result<MaskStats,String>{
    let mask=rasterize(img,layer,model)?;
    let (mut sum,mut partial)=(0u64,0usize);
    let mut histograms=[[0f32;64];4];
    for(i,&v)in mask.iter().enumerate().filter(|(_,v)|**v!=0){
        sum+=v as u64;
        partial+=usize::from(v<255);
        let rgb=img.get(i).map(crate::image::clamp01);
        let [h,l,s]=crate::color::rgb_to_hls(rgb);
        let y=rgb[0]*0.2126+rgb[1]*0.7152+rgb[2]*0.0722;
        for (k,value)in [y,h/360.,s,l].iter().enumerate(){
            let weight=if k==1{s}else{1.};
            histograms[k][((*value*64.)as usize).min(63)]+=weight*v as f32/255.;
        }
    }
    let step=img.w.max(img.h).div_ceil(400).max(1);
    let preview=mask.chunks(img.w).step_by(step).flat_map(|row|row.iter().step_by(step).copied()).collect();
    Ok(MaskStats{coverage:sum as f32/(255.*img.n()as f32),feather:partial as f32/img.n()as f32,
        histograms,width:img.w.div_ceil(step),height:img.h.div_ceil(step),preview})
}

fn rasterize(img:&ImageF,layer:&LocalLayer,model:Option<&Path>)->Result<Vec<u8>,String>{
    let mut preview = layer.clone();
    preview.enabled = true;
    preview.preview_mask = true;
    let mut person = None;
    let mask = prepare_layers(crate::io::ColorSpace::Srgb, img, &[preview], model, &mut person)?.pop().ok_or("请先完成选区绘制或取样")?;
    let alpha = if !mask.coverage.is_empty() { mask.coverage } else {
        (0..img.n()).into_par_iter().map(|i| {
            let p = person.as_ref().map_or(0., |values| values[i]);
            let a = mask.weight((i%img.w) as f32 + 0.5, (i/img.w) as f32 + 0.5, p, img.get(i));
            crate::image::clamp255(a) as u8
        }).collect()
    };
    Ok(alpha)
}

pub(crate) fn apply_cow(
    img: &mut Cow<'_, ImageF>, layers: &[LocalLayer], model: Option<&Path>,
    cached_person: &mut Option<Vec<f32>>,
) -> Result<(), String> {
    apply_in(img,layers,model,cached_person,crate::io::ColorSpace::Srgb)
}

pub(crate) fn apply_in(
    img: &mut Cow<'_, ImageF>, layers: &[LocalLayer], model: Option<&Path>,
    cached_person: &mut Option<Vec<f32>>, working:crate::io::ColorSpace,
) -> Result<(), String> {
    let w = img.w;
    let mut prepared = prepare_layers(working, img, layers, model, cached_person)?;
    if prepared.is_empty() { return Ok(()); }
    let person = cached_person.as_deref();
    if let Cow::Borrowed(src) = img {
        *img = Cow::Owned(src.clone_par());
    }
    if prepared.iter().any(|l|l.action==Action::Strands){
        strand::repair(img.to_mut(),&mut prepared,person)?;
        if prepared.is_empty(){return Ok(());}
    }
    if prepared.iter().any(|l| l.action == Action::Remove) {
        content::remove(img.to_mut(), &mut prepared, person)?;
        if prepared.is_empty() { return Ok(()); }
    }
    img.to_mut().par_rows_mut().enumerate().for_each(|(y, row)| {
        for (x, p) in row.chunks_exact_mut(3).enumerate() {
            let mask = person.map_or(0.0, |m| m[y * w + x]);
            // All layers select the same ungraded local input, even when earlier
            // layers alter the colours of the selected pixels.
            let source = [p[0], p[1], p[2]];
            for layer in &prepared {
                layer.apply(p, layer.weight(x as f32 + 0.5, y as f32 + 0.5, mask, source), x, y);
            }
        }
    });
    Ok(())
}

#[cfg(test)]
pub(crate) fn apply(
    img: &ImageF, layers: &[LocalLayer], model: Option<&Path>, cached_person: &mut Option<Vec<f32>>,
) -> Result<Option<ImageF>, String> {
    let mut out = Cow::Borrowed(img);
    apply_cow(&mut out, layers, model, cached_person)?;
    Ok(match out {
        Cow::Owned(image) => Some(image),
        Cow::Borrowed(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::{self, Engine, Assets}, liquify::Liquify, params::Params, project::Project};

    #[test]
    fn full_mask_defog_agrees_with_global_at_original_resolution() {
        // 1 px branches are narrower than the detail proxy and the meter.
        let mut source = ImageF::new(3029, 51);
        for i in 0..source.n() {
            let v = if (i % source.w) % 37 == 0 { 0.075 } else { 0.63 };
            source.set(i, [v, v + 0.04, v + 0.07]);
        }
        let mut global = source.clone();
        crate::lighting::defog::apply(&mut global, 78.);
        let mut mask = LocalLayer { shape: Shape::Full, ..Default::default() };
        mask.advanced.defog = 78.;
        let local = apply(&source, &[mask.clone()], None, &mut None).unwrap().unwrap();
        assert_ne!(source.to_u8(), global.to_u8());
        assert!(local.data.iter().zip(&global.data).all(|(a,b)| (a-b).abs() < 1e-5));
        mask.invert = true;
        let excluded = apply(&source, &[mask], None, &mut None).unwrap();
        assert!(excluded.is_none_or(|im| im.data == source.data));
    }

    #[test]
    fn weighted_point_colors_can_be_muted_and_components_toggled_independently(){
        let img=ImageF::from_vec(3,1,vec![1.,0.,0., 0.,0.,1., 0.,1.,0.]);
        let mut mask=LocalLayer{shape:Shape::ColorRange,sample:Some([255,0,0]),sample_points:vec![[0,0,255]],..Default::default()};
        mask.advanced.point=true;
        mask.advanced.sample_strength=vec![35,100];
        assert_eq!(selection_alpha(&img,&mask,None).unwrap(),[255,89,0]);
        let part=LocalLayer{shape:Shape::ColorRange,sample:Some([255,0,0]),..Default::default()};
        mask.advanced.combine(&part,Combine::Subtract).unwrap();
        assert_eq!(selection_alpha(&img,&mask,None).unwrap(),[0,89,0]);
        mask.advanced.components[0].mask.enabled=false;
        assert_eq!(selection_alpha(&img,&mask,None).unwrap(),[255,89,0]);
        mask.advanced.sample_strength[0]=0;
        assert_eq!(selection_alpha(&img,&mask,None).unwrap(),[255,0,0]);
    }

    #[test]
    fn local_hue_and_strength_preserve_the_rest_of_the_frame() {
        let src = ImageF::from_vec(2, 1, vec![1.,0.,0., 1.,0.,0.]);
        let mut layer = LocalLayer { shape:Shape::Rectangle, outline:vec![[0.,0.],[50.,100.]],
            hue:120., opacity:50., ..Default::default() };
        let result = apply(&src, &[layer.clone()], None, &mut None).unwrap().unwrap();
        assert_eq!(result.get(1),src.get(1));
        assert_eq!(result.get(0),[0.5,0.5,0.]);
        layer.opacity = 0.;
        assert!(apply(&src, &[layer], None, &mut None).unwrap().is_none());
    }

    #[test]
    fn replacement_fits_by_cover_and_keeps_alpha_and_mask_boundaries() {
        let dir=std::env::temp_dir().join(format!("luma-replace-{}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path=dir.join("背景.png");
        image::RgbaImage::from_fn(4,2,|x,_| image::Rgba([x as u8 * 80,0,0,128])).save(&path).unwrap();
        let mut project=Project::default();
        let layer=LocalLayer {shape:Shape::Rectangle, outline:vec![[0.,0.],[50.,100.]],
            action:Action::Replace, backdrop:Some("背景.png".into()), offset_x:100., ..Default::default()};
        project.params.local_layers.push(layer);
        let doc=dir.join("test.json");
        project.save(&doc).unwrap();
        let (mut loaded,_)=Project::load_for_render(&doc).unwrap();
        assert_eq!(loaded.params.local_layers[0].backdrop.as_ref(),Some(&path));
        let src=ImageF::new(2,2);
        let result=apply(&src,&loaded.params.local_layers,None,&mut None).unwrap().unwrap();
        assert!((result.get(0)[0]-160.*128./(255.*255.)).abs()<0.0001);
        assert_eq!(result.get(1),[0.;3]);
        std::fs::remove_file(path).unwrap();
        assert!(apply(&src,&loaded.params.local_layers,None,&mut None).is_err());
        loaded.params.local_layers[0].preview_mask=true;
        assert!(apply(&src,&loaded.params.local_layers,None,&mut None).is_ok());
        std::fs::remove_file(doc).unwrap();
        // On Windows a just-deleted file may still be pending final close.
        // Do not recurse: only remove our own directory when truly empty.
        for attempt in 0..6 {
            match std::fs::remove_dir(&dir){
                Ok(())=>break,
                Err(e) if e.kind()==std::io::ErrorKind::DirectoryNotEmpty && attempt<5=>
                    std::thread::sleep(std::time::Duration::from_millis(20)),
                Err(e)=>panic!("temporary fixture cleanup: {e}"),
            }
        }
    }

    #[test]
    fn weather_is_deterministic_and_brush_protection_works_on_full_frame() {
        let src=ImageF::from_vec(100,100,vec![0.28;30000]);
        for action in [Action::Mist,Action::Snow,Action::Rain,Action::Sunset,Action::Flare] {
            let layer=LocalLayer {shape:Shape::Full, action, offset_x:12.,
                strokes:vec![BrushStroke{radius:8.,feather:10.,erase:true,points:vec![[50.,50.]]}],
                ..Default::default()};
            let saved:LocalLayer=serde_json::from_str(&serde_json::to_string(&layer).unwrap()).unwrap();
            assert_eq!(layer,saved);
            let out=apply(&src,&[saved],None,&mut None).unwrap().unwrap();
            assert_eq!(out.get(5050),src.get(5050));
            assert_ne!(out.data,src.data);
            assert_eq!(out.data,apply(&src,&[layer],None,&mut None).unwrap().unwrap().data);
            assert!(out.data.iter().all(|c|(0.0..=1.).contains(c)));
        }
    }

    #[test]
    fn removal_requires_context_but_preview_and_empty_selections_do_not_infer() {
        let src=ImageF::new(28,16);
        let mut layer=LocalLayer { shape:Shape::Full, action:Action::Remove, ..Default::default() };
        assert!(apply(&src,&[layer.clone()],None,&mut None).unwrap_err().contains("缩小消除范围"));
        layer.preview_mask=true;
        let preview=apply(&src,&[layer.clone()],None,&mut None).unwrap().unwrap();
        assert!(preview.get(80)[0]>0.5);
        layer.preview_mask=false;
        layer.invert=true;
        assert_eq!(apply(&src,&[layer],None,&mut None).unwrap().unwrap().data,src.data);
    }

    #[test]
    fn weighted_statistics_follow_final_alpha_and_folder_switches(){
        let image=ImageF::from_vec(71,42,[0.9,0.1,0.1].repeat(71*42));
        let mut layer=LocalLayer{shape:Shape::Full,exposure:20.,folder:"第一组".into(),folder_hidden:true,..Default::default()};
        assert!(!layer.active());
        let stats=mask_stats(&image,&layer,None).unwrap();
        assert_eq!(stats.coverage,1.);
        assert_eq!(stats.feather,0.);
        assert_eq!(stats.histograms[0].iter().sum::<f32>(),image.n()as f32);
        assert!(stats.histograms[1][0]>0.);
        assert!(stats.preview.iter().all(|&v|v==255));
        layer.folder_hidden=false;
        assert!(layer.active());
        layer.invert=true;
        assert_eq!(mask_stats(&image,&layer,None).unwrap().coverage,0.);
    }
    #[test]
    fn mask_preview_is_transient_and_uses_the_refined_geometry() {
        let mask=LocalLayer{shape:Shape::Rectangle,outline:vec![[25.,25.],[75.,75.]],preview_mask:true,..Default::default()};
        let image=ImageF::new(40,40);
        let result=apply(&image,std::slice::from_ref(&mask),None,&mut None).unwrap().unwrap();
        assert_eq!(result.get(0),[0.;3]);
        assert!(result.get(20*40+20)[0]>0.5);
        let saved:LocalLayer=serde_json::from_str(&serde_json::to_string(&mask).unwrap()).unwrap();
        assert!(!saved.preview_mask);
        assert!(apply(&image,&[saved],None,&mut None).unwrap().is_none());
    }

    #[test]
    fn range_masks_are_inert_before_sampling_and_use_pre_local_colours() {
        let img = ImageF::from_vec(2, 1, vec![0.6, 0.1, 0.1, 0.1, 0.6, 0.1]);
        let mut layer = LocalLayer { shape: Shape::ColorRange, tint: 50., ..Default::default() };
        assert!(apply(&img, &[layer.clone()], None, &mut None).unwrap().is_none());
        layer.sample = Some([153, 26, 26]);
        let first = LocalLayer { shape: Shape::Radial, radius: 100., feather: 0., exposure: 85., ..Default::default() };
        let base = apply(&img, &[first.clone()], None, &mut None).unwrap().unwrap();
        let graded = apply(&img, &[first, layer.clone()], None, &mut None).unwrap().unwrap();
        assert!(graded.get(0)[1] < base.get(0)[1]);
        assert_eq!(graded.get(1), base.get(1));
        layer.invert = true;
        let inv = apply(&img, &[layer], None, &mut None).unwrap().unwrap();
        assert_eq!(inv.get(0), img.get(0));
        assert!(inv.get(1)[1] < img.get(1)[1]);
    }

    #[test]
    fn luminance_and_tone_controls_isolate_shadows_and_highlights() {
        let img = ImageF::from_vec(3, 1, vec![0.2, 0.2, 0.2, 0.5, 0.5, 0.5, 0.8, 0.8, 0.8]);
        let mut low = LocalLayer {
            shape: Shape::LuminanceRange, sample: Some([51; 3]), range: 40., feather: 50.,
            shadows: 60., highlights: -60., ..Default::default()
        };
        let mask = Prepared::new(&low, 3, 1);
        assert!((mask.weight(1., 0., 0., [0.5; 3]) - 0.5).abs() < 1e-4);
        let out = apply(&img, &[low.clone()], None, &mut None).unwrap().unwrap();
        assert!(out.get(0)[0] > 0.2);
        assert_eq!(out.get(1), img.get(1));
        assert_eq!(out.get(2), img.get(2));
        low.sample = Some([204; 3]);
        let out = apply(&img, &[low], None, &mut None).unwrap().unwrap();
        assert!(out.get(2)[0] < 0.8);
        assert_eq!(out.get(0), img.get(0));
    }

    #[test]
    fn background_corrections_support_subtract_add_and_repaint() {
        let dab = |x, erase| BrushStroke { radius: 6., feather: 0., erase, points: vec![[x, 50.]] };
        let layer = LocalLayer {
            shape: Shape::Person, invert: true, exposure: 20.,
            strokes: vec![dab(20., true), dab(50., false), dab(80., true), dab(80., false)],
            ..Default::default()
        };
        let mask = Prepared::new(&layer, 100, 100);
        assert_eq!(mask.weight(20., 50., 0., [0.; 3]), 0.);
        assert_eq!(mask.weight(50., 50., 1., [0.; 3]), 1.);
        assert_eq!(mask.weight(80., 50., 0., [0.; 3]), 1.);
        assert_eq!(mask.weight(40., 50., 0.25, [0.; 3]), 0.75);
    }

    #[test]
    fn brush_mask_paints_an_unbroken_path_and_erases_only_the_overlap() {
        let paint = BrushStroke { radius: 12., feather: 50., erase: false, points: vec![[10., 50.], [90., 50.]] };
        let erase = BrushStroke { radius: 3., feather: 0., erase: true, points: vec![[50., 50.]] };
        let layer = LocalLayer { shape: Shape::Brush, exposure: 25., strokes: vec![paint, erase], ..Default::default() };
        let mask = Prepared::new(&layer, 201, 101);
        assert_eq!(mask.weight(50.5, 50.5, 0., [0.; 3]), 1.);
        assert_eq!(mask.weight(100.5, 50.5, 0., [0.; 3]), 0.);
        assert_eq!(mask.weight(50.5, 0.5, 0., [0.; 3]), 0.);
        assert!((0.1..0.9).contains(&mask.weight(50.5, 59.5, 0., [0.; 3])));
        let saved = serde_json::to_string(&layer).unwrap();
        assert_eq!(layer, serde_json::from_str::<LocalLayer>(&saved).unwrap());
    }

    #[test]
    fn masks_preserve_excluded_pixels_and_feather_in_cropped_coordinates() {
        let layer = LocalLayer { radius: 40.0, feather: 50.0, ..Default::default() };
        let radial = Prepared::new(&layer, 200, 100);
        assert_eq!(radial.weight(100.0, 50.0, 0.0, [0.; 3]), 1.0);
        assert_eq!(radial.weight(100.0, 9.0, 0.0, [0.; 3]), 0.0);
        assert!((radial.weight(130.0, 50.0, 0.0, [0.; 3]) - 0.5).abs() < 1e-5);
        let linear = Prepared::new(&LocalLayer { shape: Shape::Linear, invert: true, ..layer }, 200, 100);
        assert_eq!(linear.weight(50.0, 0.0, 0.0, [0.; 3]), 0.0);
        assert_eq!(linear.weight(50.0, 100.0, 0.0, [0.; 3]), 1.0);
    }

    #[test]
    fn cached_segmentation_separates_person_and_background_and_missing_model_is_explicit() {
        let img = ImageF::from_vec(2, 1, vec![0.4; 6]);
        let mut layer = LocalLayer { shape: Shape::Person, exposure: 50.0, ..Default::default() };
        let mut cached = Some(vec![1.0, 0.0]);
        let fg = apply(&img, std::slice::from_ref(&layer), None, &mut cached).unwrap().unwrap();
        assert!(fg.get(0)[0] > 0.4 && fg.get(1) == img.get(1));
        layer.invert = true;
        let bg = apply(&img, std::slice::from_ref(&layer), None, &mut cached).unwrap().unwrap();
        assert!(bg.get(1)[0] > 0.4 && bg.get(0) == img.get(0));
        assert!(apply(&img, std::slice::from_ref(&layer), None, &mut None).is_err());
        layer.enabled = false;
        assert!(apply(&img, &[layer], None, &mut None).unwrap().is_none());
    }

    #[test]
    fn layer_edit_reuses_earlier_stages_and_round_trips_with_preview_export_parity() {
        let img = ImageF::from_vec(61, 33, vec![0.4; 61 * 33 * 3]);
        let assets = Assets::default();
        let mut engine = Engine::new();
        engine.set_source(img.clone());
        let mut params = Params { exposure_c: 11.0, ..Default::default() };
        assert!(!params.to_map().contains_key("local_layers"));
        let base = engine.render(&params, &assets, 1.0).unwrap();
        params.local_layers = vec![
            LocalLayer { exposure: 35.0, temperature: 14.0, ..Default::default() },
            LocalLayer { shape: Shape::Linear, contrast: -18.0, saturation: 42.0, ..Default::default() },
            LocalLayer { shape: Shape::ColorRange, sample: Some([104; 3]), range: 40., tint: 12., ..Default::default() },
            LocalLayer { shape: Shape::LuminanceRange, sample: Some([110; 3]), shadows: 28., ..Default::default() },
        ];
        let project = Project { params: params.clone(), ..Default::default() };
        let back = Project::from_json(&project.to_json().unwrap()).unwrap();
        assert_eq!(params, back.params);
        assert_eq!(params.changed_processed_group(engine.params()), Some(22));
        let preview = engine.render(&params, &assets, 1.0).unwrap();
        assert_ne!(preview.data, base.data);
        assert!(std::sync::Arc::ptr_eq(&engine.cached(21).unwrap(), &base));
        let out = engine::process(&img, &back.params, &assets, 1.0, &Liquify::default(), None).unwrap();
        assert_eq!(preview.data, out.data);
        params.local_layers.clear();
        assert_eq!(engine.render(&params, &assets, 1.0).unwrap().data, base.data);
    }
}

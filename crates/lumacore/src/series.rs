//! Measure the current edit, not the orientation or filename. Corrections
//! are small, independent adjustments with no face-shape or identity edits.
use crate::{
    batch::BatchOptions,
    engine,
    image::ImageF,
    local::{LocalLayer, Shape},
    params::Params,
};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Reading {
    pub light: f32,
    pub clipping: f32,
    pub skin: Option<[f32; 3]>,
    pub scene: [f32; 8],
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Match {
    pub exposure: f32,
    pub warmth: f32,
    pub tint: f32,
    pub skin_exposure: f32,
}
impl Match {
    pub fn active(&self) -> bool {
        self.exposure != 0. || self.warmth != 0. || self.tint != 0. || self.skin_exposure != 0.
    }
    pub fn apply(&self, params: &mut Params, strength: f32) {
        let t = strength.clamp(0., 1.);
        if t == 0. {
            return;
        }
        if self.exposure != 0. {
            params.exposure_c = (params.exposure_c + t * self.exposure).clamp(-100., 100.);
        }
        if self.warmth != 0. || self.tint != 0. || self.skin_exposure != 0. {
            for shape in [Shape::FaceSkin, Shape::BodySkin] {
                let layer = LocalLayer {
                    shape,
                    name: if shape == Shape::FaceSkin {
                        "组照 · 面部肤色"
                    } else {
                        "组照 · 身体肤色"
                    }
                    .into(),
                    temperature: self.warmth * t,
                    tint: self.tint * t,
                    exposure: self.skin_exposure * t,
                    ..Default::default()
                };
                params.local_layers.push(layer);
            }
        }
    }
}

fn quantile(hist: &[usize; 256], frac: f32) -> f32 {
    let total: usize = hist.iter().sum();
    if total == 0 {
        return 0.;
    }
    let idx = (frac * (total - 1) as f32).round() as usize;
    let mut n = 0;
    for (i, f) in hist.iter().enumerate() {
        n += f;
        if n > idx {
            return i as f32 / 255.;
        }
    }
    1.
}
fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

impl Reading {
    pub fn from_image(img: &ImageF, use_skin: bool) -> Result<Self, String> {
        if img.w == 0 || img.h == 0 {
            return Err("无法测量空照片".into());
        }
        let mut y = [0usize; 256];
        let mut regions = [0.; 4];
        let mut counts = [0usize; 4];
        let mut clipped = 0;
        let mut means = [0.; 3];
        for i in 0..img.n() {
            let rgb = img.get(i).map(crate::image::clamp01);
            let l = luminance(rgb);
            y[(l * 255.).round() as usize] += 1;
            let j = usize::from(i % img.w >= img.w / 2) + 2 * usize::from(i / img.w >= img.h / 2);
            regions[j] += l;
            counts[j] += 1;
            if rgb.iter().any(|&v| v > 0.993) {
                clipped += 1;
            }
            for k in 0..3 {
                means[k] += rgb[k];
            }
        }
        let avg = means.map(|v| v / img.n() as f32);
        let m = luminance(avg);
        let mut scene = [0.; 8];
        for j in 0..4 {
            scene[j] = regions[j] / counts[j].max(1) as f32 - m;
        }
        scene[4] = avg[0] - avg[2];
        scene[5] = avg[1] - m;
        scene[6] = quantile(&y, 0.85) - quantile(&y, 0.15);
        scene[7] = m * 0.4;
        let mut light = 0.5 * quantile(&y, 0.5) + 0.25 * (quantile(&y, 0.25) + quantile(&y, 0.75));
        let skin = if use_skin {
            let masks = crate::local::skin_regions(img)?;
            let mut channels = [[0usize; 256]; 3];
            let mut n = 0;
            for i in 0..img.n() {
                let [face, _] = masks(i % img.w, i / img.w);
                if face < 0.65 {
                    continue;
                }
                let c = img.get(i);
                if c.iter().any(|v| *v < 0.055 || *v > 0.975) {
                    continue;
                }
                for j in 0..3 {
                    channels[j][(c[j] * 255.).round() as usize] += 1;
                }
                n += 1;
            }
            (n >= 72).then(|| channels.map(|h| quantile(&h, 0.5)))
        } else {
            None
        };
        if !light.is_finite() {
            light = 0.;
        }
        Ok(Self {
            light,
            clipping: clipped as f32 / img.n() as f32,
            skin,
            scene,
        })
    }

    pub fn rendered(base: &ImageF, options: &BatchOptions, use_skin: bool) -> Result<Self, String> {
        let img = if options.crop.is_identity() {
            base.fit_within(800)
        } else {
            options.crop.apply(base).fit_within(800)
        };
        let assets = engine::Assets {
            working_space:options.raw.working_space,
            cube: options.cube.clone(),
            texture_model: options.texture_model.clone(),
            hair_model: options.hair_model.clone(),
            facemesh_model: options.facemesh_model.clone(),
            bg_model: options.bg_model.clone(),
            reference: options.reference.clone(),
        };
        let scale = (img.w.max(img.h) as f32 / options.working_px.clamp(1, 6000) as f32).min(1.);
        let mut out = engine::process(
            &img,
            &options.params,
            &assets,
            scale,
            &options.liquify,
            options.anchors.as_ref(),
        )?;
        crate::working_rgb::convert(&mut out,options.raw.working_space,crate::io::ColorSpace::Srgb)?;
        Self::from_image(&out, use_skin)
    }
    pub fn distance(&self, r: &Self) -> f32 {
        self.scene
            .iter()
            .zip(r.scene)
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f32>()
            .sqrt()
    }
    pub fn correction(&self, target: &Self, exposure: bool, skin: bool) -> Match {
        let mut v = Match::default();
        if exposure && self.light.min(target.light) > 0.055 && self.light.max(target.light) < 0.945
        {
            let delta = (target.light / self.light).log2();
            // Basic exposure operates on gamma-encoded data (0.95 stops
            // per 100 units). Keep some of the original exposure variation.
            v.exposure = (delta * 90.)
                .clamp(
                    -42.,
                    if self.clipping > target.clipping + 0.01 {
                        0.
                    } else {
                        42.
                    },
                )
                .round();
        }
        if let (true, Some(a), Some(b)) = (skin, self.skin, target.skin) {
            let relative = |x: [f32; 3]| [(x[0] / x[2]).ln(), ((x[0] * x[2]).sqrt() / x[1]).ln()];
            let (left, right) = (relative(a), relative(b));
            let limit = |n: f32| n.clamp(-16., 16.).round();
            // Avoid compensating naturally different complexions aggressively.
            v.warmth = limit((right[0] - left[0]) * 0.55 / 0.006);
            v.tint = limit((right[1] - left[1]) * 0.55 / 0.003);
            let remaining = (luminance(b) / luminance(a)).log2() - v.exposure * 0.0095;
            v.skin_exposure = (remaining * 40.).clamp(-9., 9.).round();
        }
        v
    }
}

// The basic exposure control multiplies gamma-encoded pixels by 2^(0.0095*x).
// Convert a nominal linear-light stop to this slider, then re-measure the render.
const SLIDER_PER_EV: f32 = 1. / (2.2 * 0.0095);
pub fn effective_ev(
    capture: &crate::capture::Capture,
    settings: &BatchOptions,
    raw: bool,
) -> Option<f32> {
    let ev = capture.capture_stops()?
        + settings.raw.linear_ev
        + settings.params.exposure_c / SLIDER_PER_EV
        + if raw { settings.raw.exposure_ev } else { 0. };
    ev.is_finite().then_some(ev)
}

#[derive(Default)]
pub struct Proposal {
    pub change: Match,
    pub measured: Option<Reading>,
}
impl Reading {
    pub(crate) fn skin_distance(&self, target: &Self) -> Option<f32> {
        let diff = |[r, g, b]: [f32; 3]| [(r / g).ln(), (b / g).ln(), g.log2() * 0.28];
        let (a, b) = (diff(self.skin?), diff(target.skin?));
        Some(((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt())
    }
    /// Re-render using the requested strength. Skip corrections that make
    /// the target less consistent or clip a significant new region.
    pub fn trial(
        &self,
        standard: &Self,
        base: &ImageF,
        options: &BatchOptions,
        exposure: bool,
        skin: bool,
        strength: u8,
    ) -> Result<Proposal, String> {
        let change = self.correction(standard, exposure, skin);
        self.check_trial(standard, base, options, change, exposure, skin, strength)
    }

    /// EXIF matching is explicit. Missing values never fall back to visual
    /// metering. Skin corrections can be requested independently.
    pub fn camera_trial(
        &self,
        standard: &Self,
        base: &ImageF,
        options: &BatchOptions,
        delta: Option<f32>,
        skin: bool,
        strength: u8,
    ) -> Result<Proposal, String> {
        let mut change = self.correction(standard, false, skin);
        if let Some(stops) = delta.filter(|n| n.is_finite()) {
            let slider = options.params.exposure_c;
            change.exposure =
                (slider + (stops * SLIDER_PER_EV).clamp(-75., 75.)).clamp(-100., 100.) - slider;
            if change.exposure.abs() < 0.1 {
                change.exposure = 0.;
            }
            if skin && self.skin.is_some() && standard.skin.is_some() {
                change.skin_exposure = (change.skin_exposure - 0.38 * change.exposure)
                    .clamp(-9., 9.)
                    .round();
            }
        }
        self.check_trial(
            standard,
            base,
            options,
            change,
            delta.is_some(),
            skin,
            strength,
        )
    }
    fn check_trial(
        &self,
        standard: &Self,
        base: &ImageF,
        options: &BatchOptions,
        change: Match,
        exposure: bool,
        skin: bool,
        strength: u8,
    ) -> Result<Proposal, String> {
        if !change.active() || strength == 0 {
            return Ok(Proposal::default());
        }
        let mut trial = options.clone();
        change.apply(&mut trial.params, strength as f32 * 0.01);
        let after = Self::rendered(base, &trial, skin)?;
        let light_err = |r: &Self| {
            if exposure {
                (r.light - standard.light).abs()
            } else {
                0.
            }
        };
        let face_err = |r: &Self| {
            if skin {
                r.skin_distance(standard)
            } else {
                None
            }
        };
        let before_face = face_err(self);
        let after_face = face_err(&after);
        let worse = after.clipping > self.clipping + 0.01
            || light_err(&after) > light_err(self) + 0.006
            || (before_face.is_some() && after_face.is_none())
            || after_face.unwrap_or(0.) > before_face.unwrap_or(0.) + 0.015;
        let score = |r: &Self| light_err(r) + 0.3 * face_err(r).unwrap_or(0.);
        if worse || score(&after) + 0.0002 >= score(self) {
            return Ok(Proposal::default());
        }
        Ok(Proposal {
            change,
            measured: Some(after),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_match_includes_existing_edits_and_rechecks_actual_brightness() {
        let cap = crate::capture::Capture {
            iso: Some(400),
            exposure_s: Some(0.004),
            f_number: Some(4.),
            ..Default::default()
        };
        let mut opt = BatchOptions::default();
        let ev = effective_ev(&cap, &opt, false).unwrap();
        opt.raw.exposure_ev = 1.;
        opt.params.exposure_c = -SLIDER_PER_EV;
        assert!((effective_ev(&cap, &opt, true).unwrap() - ev).abs() < 0.00001);
        assert!((effective_ev(&cap, &opt, false).unwrap() - ev + 1.).abs() < 0.00001);
        let opt = BatchOptions::default();
        let src = ImageF::from_vec(64, 64, vec![0.3; 64 * 64 * 3]);
        let from = Reading::rendered(&src, &opt, false).unwrap();
        let target = gray(0.411);
        for delta in [None, Some(-1.), Some(0.), Some(f32::NAN)] {
            assert!(!from
                .camera_trial(&target, &src, &opt, delta, false, 100)
                .unwrap()
                .change
                .active());
        }
        let p = from
            .camera_trial(&target, &src, &opt, Some(1.), false, 100)
            .unwrap();
        assert!((p.change.exposure - SLIDER_PER_EV).abs() < 0.1);
        assert!(p.measured.unwrap().light > from.light);
    }
    fn gray(y: f32) -> Reading {
        Reading::from_image(&ImageF::from_vec(12, 18, vec![y; 12 * 18 * 3]), false).unwrap()
    }
    #[test]
    fn exposure_moves_in_the_right_direction_and_respects_clipping() {
        let a = gray(0.35);
        let b = gray(0.5);
        assert!(a.correction(&b, true, false).exposure > 0.);
        assert!(b.correction(&a, true, false).exposure < 0.);
        assert!(!a.correction(&a, true, true).active());
        let mut clipped = a;
        clipped.clipping = 0.06;
        assert_eq!(clipped.correction(&b, true, false).exposure, 0.);
        assert!(!gray(0.).correction(&b, true, true).active());
    }
    #[test]
    fn skin_needs_two_reliable_readings_and_leaves_other_masks_in_place() {
        let mut a = gray(0.4);
        let mut b = a.clone();
        a.skin = Some([0.6, 0.4, 0.3]);
        assert!(!a.correction(&b, false, true).active());
        b.skin = Some([0.52, 0.4, 0.38]);
        let correction = a.correction(&b, false, true);
        assert!(correction.warmth < 0.);
        let mut p = Params::default();
        p.local_layers.push(Default::default());
        correction.apply(&mut p, 0.);
        assert_eq!(p.local_layers.len(), 1);
        correction.apply(&mut p, 1.);
        assert_eq!(p.local_layers.len(), 3);
        assert_eq!(p.local_layers[0], LocalLayer::default());
        assert_eq!(p.local_layers[1].shape, Shape::FaceSkin);
        assert_eq!(p.local_layers[2].shape, Shape::BodySkin);
        assert_eq!(p.exposure_c, 0.);
    }
}

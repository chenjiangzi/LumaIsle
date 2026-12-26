//! Offline scene-adaptive grades, learned from explicit paired comparisons.
//! The saved grade is immutable until the user changes it. A later preference
//! update can sort the next set differently, never re-grade an existing project.
use crate::{image::ImageF, local::LocalLayer};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, path::Path};

const N: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    Natural,
    Airy,
    Warm,
    Deep,
    Cool,
    Soft,
}
impl Style {
    pub const ALL: [Style; 6] = [
        Self::Natural,
        Self::Airy,
        Self::Warm,
        Self::Deep,
        Self::Cool,
        Self::Soft,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Natural => "自然平衡",
            Self::Airy => "明净通透",
            Self::Warm => "暖调胶片",
            Self::Deep => "沉静浓郁",
            Self::Cool => "青蓝冷调",
            Self::Soft => "柔和低反差",
        }
    }
    /// Relative to the measured starting point. Controls are EV, contrast,
    /// warm/cool, saturation, toe lift and split-toning.
    fn direction(self) -> [f32; N] {
        match self {
            Self::Natural => [0., 0., 0., 0., 0., 0.],
            Self::Airy => [0.85, -0.32, 0.12, -0.15, 0.72, -0.14],
            Self::Warm => [0.12, 0.24, 0.93, -0.24, 0.45, 0.76],
            Self::Deep => [-0.62, 0.88, 0.10, 0.83, -0.44, 0.12],
            Self::Cool => [-0.1, 0.44, -0.82, 0.08, 0.18, 0.77],
            Self::Soft => [0.21, -0.83, 0.27, -0.57, 0.86, -0.16],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Grade {
    pub style: Style,
    pub strength: u8,
    pub controls: [f32; N],
}
impl Grade {
    pub fn validate(&self) -> Result<(), String> {
        if self.strength > 100
            || self
                .controls
                .iter()
                .any(|x| !x.is_finite() || x.abs() > 1.0)
        {
            return Err("智能调色参数超出范围，请移除该效果或重选候选".into());
        }
        Ok(())
    }

    fn measured(style: Style, m: &Reading) -> Self {
        let d = style.direction();
        let dynamic = m.p90 - m.p10;
        let base = (0.47 - m.p50).clamp(-0.20, 0.22) * 1.55;
        let controls = [
            base + 0.34 * d[0],
            (0.63 - dynamic).clamp(-0.18, 0.24) * 0.58 + 0.21 * d[1],
            d[2] * 0.92,
            (0.24 - m.chroma).clamp(-0.14, 0.15) * 0.34 + 0.21 * d[3],
            (0.14 - m.p10).clamp(0., 0.12) * 1.7 + 0.5 * d[4],
            d[5],
        ];
        Self {
            style,
            strength: 85,
            controls,
        }
    }

    /// Normalized RGB. Bounded rational tone mapping preserves black and white;
    /// scale chroma along the neutral axis instead of clipping channels separately.
    pub fn apply(&self, image: &mut ImageF, lock: Option<&[u8]>) -> Result<(), String> {
        self.validate()?;
        if lock.is_some_and(|alpha| alpha.len() != image.n()) {
            return Err("保护选区与画面尺寸不符".into());
        }
        if self.strength == 0 {
            return Ok(());
        }
        let [ev, contrast, warm, sat, lift, split] = self.controls;
        let gain = 2f32.powf(ev);
        let mix = self.strength as f32 / 100.;
        image
            .data
            .par_chunks_exact_mut(3)
            .enumerate()
            .for_each(|(i, p)| {
                let amount = mix * lock.map_or(1., |a| (255 - a[i]) as f32 / 255.);
                if amount == 0. {
                    return;
                }
                let rgb = [p[0], p[1], p[2]];
                let y = luma(rgb).clamp(0., 1.);
                let tone = y * gain / (1. + y * (gain - 1.));
                let shadow = (1. - tone).powi(3);
                let target = (tone
                    + contrast * 4. * (tone - 0.46) * tone * (1. - tone)
                    + lift * 0.105 * shadow)
                    .clamp(0., 1.);
                let tint = (warm * 0.043 + split * 0.061 * (2. * target - 1.))
                    * 4.
                    * target
                    * (1. - target);
                let chroma = (1. + sat) * (0.6 + 0.4 * (target + 0.08) / (y + 0.08));
                let delta = [
                    (rgb[0] - y) * chroma + tint,
                    (rgb[1] - y) * chroma - tint * 0.2,
                    (rgb[2] - y) * chroma - tint * 0.965,
                ];
                let mut k = 1.0f32;
                for v in delta {
                    if v > 1. - target {
                        k = k.min((1. - target) / v)
                    }
                    if v < -target {
                        k = k.min(-target / v)
                    }
                }
                for c in 0..3 {
                    p[c] += amount * ((target + delta[c] * k).clamp(0., 1.) - p[c]);
                }
            });
        Ok(())
    }
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// A protected matte is always computed from the same ungraded, pre-local source
/// as the mask editor. Independent masks combine by union. A broken selection is
/// an error rather than permission to retouch the protected area.
pub fn protection(
    image: &ImageF,
    layers: &[LocalLayer],
    model: Option<&Path>,
) -> Result<Option<Vec<u8>>, String> {
    let mut result: Option<Vec<u8>> = None;
    for (i, layer) in layers.iter().enumerate().filter(|(_, l)| l.style_lock) {
        let alpha = crate::local::selection_alpha(image, layer, model)
            .map_err(|e| format!("保护选区 {} 无法计算 · {e}", i + 1))?;
        match &mut result {
            None => result = Some(alpha),
            Some(values) => values
                .par_iter_mut()
                .zip(alpha)
                .for_each(|(a, b)| *a = (*a).max(b)),
        }
    }
    Ok(result)
}

pub(crate) fn finish(
    image: &mut Cow<'_, ImageF>,
    grade: Option<&Grade>,
    mask: Option<&[u8]>,
) -> Result<(), String> {
    if let Some(g) = grade.filter(|g| g.strength > 0) {
        g.apply(image.to_mut(), mask)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Reading {
    pub p10: f32,
    pub p50: f32,
    pub p90: f32,
    pub chroma: f32,
    pub clipped: f32,
}
impl Reading {
    /// Weighted statistics ignore protected pixels so a large locked sky cannot
    /// dominate the exposure proposed for the subject.
    fn measure(im: &ImageF, lock: Option<&[u8]>) -> Result<Self, String> {
        if im.n() == 0 || lock.is_some_and(|m| m.len() != im.n()) {
            return Err("图像或保护选区无效".into());
        }
        let mut hist = [0u64; 256];
        let (mut total, mut clipped, mut chroma) = (0u64, 0u64, 0f64);
        for i in 0..im.n() {
            let weight = lock.map_or(255, |a| 255 - a[i]) as u64;
            if weight == 0 {
                continue;
            }
            let c = im.get(i);
            let y = luma(c);
            let hi = c[0].max(c[1]).max(c[2]);
            let lo = c[0].min(c[1]).min(c[2]);
            if y < 0.009 || y > 0.991 {
                clipped += weight;
            }
            hist[(y.clamp(0., 1.) * 255.).round() as usize] += weight;
            total += weight;
            chroma += (hi - lo) as f64 * weight as f64;
        }
        if total == 0 {
            return Err("选区已覆盖全图，请先解锁部分区域".into());
        }
        let percentile = |percent: u64| {
            let mut sum = 0;
            for (idx, w) in hist.iter().enumerate() {
                sum += w;
                if sum * 100 >= percent * total {
                    return idx as f32 / 255.;
                }
            }
            1.
        };
        Ok(Self {
            p10: percentile(10),
            p50: percentile(50),
            p90: percentile(90),
            chroma: (chroma / total as f64) as f32,
            clipped: clipped as f32 / total as f32,
        })
    }
    fn scene(&self) -> usize {
        if self.p50 < 0.32 {
            0
        } else if self.p50 > 0.65 {
            2
        } else {
            1
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Taste {
    votes: u32,
    weights: [f32; N],
    by_light: [[f32; N]; 3],
}
impl Taste {
    pub fn count(&self) -> u32 {
        self.votes
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let p: Self = serde_json::from_slice(&bytes).map_err(|_| "本机风格偏好文件无法读取")?;
        if p.weights
            .iter()
            .chain(p.by_light.iter().flatten())
            .any(|x| !x.is_finite() || x.abs() > 1.5)
        {
            return Err("本机偏好值无效，请重置偏好".into());
        }
        Ok(p)
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        crate::batch::write_file(path, &serde_json::to_vec(self).map_err(|e| e.to_string())?)
    }
    fn bonus(&self, style: Style, scene: usize) -> f32 {
        let d = style.direction();
        let dot = (0..N)
            .map(|i| (self.weights[i] + 0.65 * self.by_light[scene][i]) * d[i])
            .sum::<f32>();
        0.23 * dot.tanh()
    }
    /// One explicit pairwise vote. Only the light bucket and coefficients are
    /// retained. Neither image descriptors nor file names leave this call.
    pub fn vote(&mut self, winner: Style, other: Style, before: Reading) -> Result<(), String> {
        if winner == other {
            return Err("请比较两种不同风格".into());
        }
        let a = winner.direction();
        let b = other.direction();
        let scene = before.scene();
        let diff: [f32; N] = std::array::from_fn(|i| a[i] - b[i]);
        let dot = (0..N)
            .map(|i| (self.weights[i] + self.by_light[scene][i]) * diff[i])
            .sum::<f32>();
        let grad = 0.30 / (1. + dot.exp());
        for (i, d) in diff.iter().enumerate() {
            self.weights[i] = (self.weights[i] * 0.997 + grad * d).clamp(-1.5, 1.5);
            self.by_light[scene][i] = (self.by_light[scene][i] * 0.995 + grad * d).clamp(-1.5, 1.5);
        }
        self.votes = self.votes.saturating_add(1);
        Ok(())
    }
}

pub struct Candidate {
    pub grade: Grade,
    pub image: ImageF,
    pub measured: Reading,
    pub score: f32,
    pub bonus: f32,
}
pub struct Suggestions {
    pub before: Reading,
    pub options: Vec<Candidate>,
    pub protected: f32,
}

pub fn suggest(image: &ImageF, mask: Option<&[u8]>, taste: &Taste) -> Result<Suggestions, String> {
    let before = Reading::measure(image, mask)?;
    let mut options = Vec::new();
    for style in Style::ALL {
        let mut grade = Grade::measured(style, &before);
        let mut trial = image.clone();
        grade.apply(&mut trial, mask)?;
        let mut measured = Reading::measure(&trial, mask)?;
        // Reduce the effect rather than accepting avoidable new clipping.
        if measured.clipped > before.clipped + 0.014 {
            grade.strength = 45;
            trial.clone_from(image);
            grade.apply(&mut trial, mask)?;
            measured = Reading::measure(&trial, mask)?;
        }
        let target = before.p50.clamp(0.37, 0.60);
        let penalty = (measured.p50 - target).abs() * 0.55
            + ((measured.p90 - measured.p10) - 0.66).abs() * 0.25
            + (measured.chroma - 0.26).abs() * 0.21
            + (measured.clipped - before.clipped).max(0.) * 4.;
        let bonus = taste.bonus(style, before.scene());
        let score = 1. - penalty + bonus;
        options.push(Candidate {
            grade,
            image: trial,
            measured,
            score,
            bonus,
        });
    }
    options.sort_by(|a, b| {
        a.measured
            .clipped
            .gt(&(before.clipped + 0.02))
            .cmp(&b.measured.clipped.gt(&(before.clipped + 0.02)))
            .then_with(|| b.score.total_cmp(&a.score))
    });
    let protected = mask.map_or(0., |m| {
        m.iter().map(|&x| u64::from(x)).sum::<u64>() as f32 / (255. * m.len() as f32)
    });
    Ok(Suggestions {
        before,
        options,
        protected,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chart() -> ImageF {
        let mut im = ImageF::new(120, 80);
        for i in 0..im.n() {
            let v = 0.18 + 0.65 * (i % 120) as f32 / 120.;
            im.set(i, [v, v * 0.8 + 0.07, 0.7 * v + 0.14]);
        }
        im
    }
    #[test]
    fn local_training_reorders_real_renders_without_modifying_old_grade() {
        let image = chart();
        let mut taste = Taste::default();
        let a = suggest(&image, None, &taste).unwrap();
        assert_eq!(a.options.len(), 6);
        let last = a.options.last().unwrap().grade.style;
        let winner = if last == Style::Natural {
            Style::Warm
        } else {
            last
        };
        let other = if a.options[0].grade.style == winner {
            Style::Cool
        } else {
            a.options[0].grade.style
        };
        let old = a.options[0].grade.clone();
        let bytes = serde_json::to_vec(&old).unwrap();
        for _ in 0..25 {
            taste.vote(winner, other, a.before).unwrap();
        }
        let b = suggest(&image, None, &taste).unwrap();
        let score = |style| {
            b.options
                .iter()
                .find(|c| c.grade.style == style)
                .unwrap()
                .score
        };
        assert!(score(winner) > score(other));
        assert!(taste.vote(other, other, a.before).is_err());
        let mut next = image.clone();
        serde_json::from_slice::<Grade>(&bytes)
            .unwrap()
            .apply(&mut next, None)
            .unwrap();
        assert_eq!(next.data, a.options[0].image.data);
        let j = serde_json::to_string(&taste).unwrap();
        assert!(!j.contains("style") && !j.contains("path") && !j.contains("photo"));
        assert_eq!(serde_json::from_str::<Taste>(&j).unwrap(), taste);
    }
    #[test]
    fn mask_lock_preserves_pixels_in_preview_and_export_with_feathering() {
        use crate::{
            engine::{Assets, Engine},
            liquify::Liquify,
            params::Params,
        };
        let img = chart();
        let layers = [LocalLayer {
            style_lock: true,
            radius: 32.,
            feather: 30.,
            ..Default::default()
        }];
        let mask = protection(&img, &layers, None).unwrap().unwrap();
        assert!(mask.contains(&255) && mask.contains(&0) && mask.iter().any(|&a| a > 0 && a < 255));
        let candidate = suggest(&img, Some(&mask), &Taste::default())
            .unwrap()
            .options
            .into_iter()
            .find(|c| c.grade.style == Style::Cool)
            .unwrap();
        let mut p = Params::default();
        p.local_layers = layers.to_vec();
        p.smart_grade = Some(candidate.grade);
        let assets = Assets::default();
        let out = crate::engine::process(&img, &p, &assets, 1., &Liquify::default(), None).unwrap();
        let mut e = Engine::new();
        e.set_source(img.clone());
        let preview = e.render(&p, &assets, 1.).unwrap();
        assert_eq!(preview.data, out.data);
        assert_eq!(candidate.image.data, out.data);
        assert_ne!(out.data, img.data);
        for (i, alpha) in mask.iter().enumerate() {
            if *alpha == 255 {
                assert_eq!(out.get(i), img.get(i))
            }
        }
        p.smart_grade = None;
        assert_eq!(e.render(&p, &assets, 1.).unwrap().data, img.data);
    }
    #[test]
    fn invalid_masks_strengths_and_full_protection_do_not_change_pixels() {
        let mut im = chart();
        let copy = im.clone();
        let lock = vec![255; im.n()];
        assert!(suggest(&im, Some(&lock), &Taste::default()).is_err());
        let mut grade = Grade {
            style: Style::Deep,
            strength: 100,
            controls: [0.3; N],
        };
        grade.apply(&mut im, Some(&lock)).unwrap();
        assert_eq!(im.data, copy.data);
        grade.strength = 101;
        assert!(grade.apply(&mut im, None).is_err());
        grade.strength = 70;
        grade.controls[1] = f32::NAN;
        assert!(grade.apply(&mut im, None).is_err());
        assert_eq!(im.data, copy.data);
    }
}

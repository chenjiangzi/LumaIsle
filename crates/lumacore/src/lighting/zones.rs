//! Meter a bounded RGB preview. Persist only illumination statistics, never a
//! filename, a face descriptor or the pixels of the reference.
use super::Map;
use crate::{
    color::smoothstep,
    image::{clamp01, ImageF},
    params::Params,
    skin::blur_plane_mono,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Reading {
    // 15th, 50th and 85th percentiles in display space.
    levels: [u8; 3],
    // Robust red-minus-blue bias of near-neutral pixels. None if unreliable.
    tint: Option<i16>,
    // Screen coordinates, right minus left, bottom minus top.
    slope: [i16; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LightProfile {
    all: Reading,
    split: Option<[Reading; 2]>,
}

pub(super) fn active(p: &Params) -> bool {
    p.light_recover > 0. || p.light_match_strength > 0. || needs_split(p)
}

fn needs_split(p: &Params) -> bool {
    p.subject_light_strength != 0.
        || p.background_light_strength != 0.
        || p.subject_light_warmth != 0.
        || p.background_light_warmth != 0.
        || p.light_balance > 0.
        || (p.light_match_strength > 0. && p.light_match_regions > 0.)
}

fn luma(rgb: [f32; 3]) -> f32 {
    rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722
}

fn quantile(hist: &[u32; 256], count: u32, pct: u32) -> u8 {
    let mut cumul = 0;
    for (i, h) in hist.iter().enumerate() {
        cumul += *h;
        if cumul * 100 >= pct * count {
            return i as u8;
        }
    }
    255
}

impl Reading {
    fn measure(im: &ImageF, keep: impl Fn(usize) -> bool) -> Option<Self> {
        let mut hist = [0u32; 256];
        let mut neutrals = [0u32; 256];
        let mut halves = [[0u32; 256]; 4];
        let (mut n, mut gray) = (0u32, 0u32);
        for i in 0..im.n() {
            if !keep(i) {
                continue;
            }
            let c = im.get(i);
            let y = (clamp01(luma(c)) * 255.).round() as usize;
            hist[y] += 1;
            n += 1;
            halves[usize::from(i % im.w >= im.w / 2)][y] += 1;
            halves[2 + usize::from(i / im.w >= im.h / 2)][y] += 1;
            let spread = c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
            if (32..=225).contains(&y) && spread < 0.18 {
                let bin = ((c[0] - c[2]) * 255.).round().clamp(-100., 100.) + 128.;
                neutrals[bin as usize] += 1;
                gray += 1;
            }
        }
        if n == 0 || (n as usize) * 200 < im.n() {
            return None;
        }
        let half = |idx: usize| {
            let count = halves[idx].iter().sum::<u32>();
            if count * 10 < n {
                return None;
            }
            // Trim the tails so light sources and black frames do not set the direction.
            Some(
                [25, 50, 75]
                    .iter()
                    .map(|q| quantile(&halves[idx], count, *q) as i16)
                    .sum::<i16>()
                    / 3,
            )
        };
        let axis = |i| half(i).zip(half(i + 1)).map_or(0, |(a, b)| b - a);
        Some(Self {
            levels: [15, 50, 85].map(|v| quantile(&hist, n, v)),
            tint: (gray >= 4 && gray * 40 >= n).then(|| quantile(&neutrals, gray, 50) as i16 - 128),
            slope: [axis(0), axis(2)],
        })
    }
    fn valid(&self) -> bool {
        self.levels.is_sorted()
            && self.slope.iter().all(|v| (-255..=255).contains(v))
            && self.tint.is_none_or(|v| (-100..=100).contains(&v))
    }
}

impl LightProfile {
    /// A monochrome or landscape reference is still useful without a matte.
    pub fn measure(image: &ImageF, model: Option<&Path>) -> Result<Self, String> {
        if image.n() == 0 {
            return Err("参考图没有像素".into());
        }
        let small = image.fit_within(768);
        let mask = if let Some(path) = model {
            Some(matte(&small, path)?)
        } else {
            None
        };
        Self::from_work(&small, mask.as_deref())
    }

    fn from_work(im: &ImageF, alpha: Option<&[f32]>) -> Result<Self, String> {
        let all = Reading::measure(im, |_| true).ok_or("无法测量图像亮度")?;
        let split = alpha.and_then(|mask| {
            Some([
                Reading::measure(im, |i| mask[i] > 0.8)?,
                Reading::measure(im, |i| mask[i] < 0.2)?,
            ])
        });
        Ok(Self { all, split })
    }

    pub fn has_regions(&self) -> bool {
        self.split.is_some()
    }
    pub fn levels(&self) -> [u8; 3] {
        self.all.levels
    }
    pub fn region_medians(&self) -> Option<[u8; 2]> {
        self.split.map(|s| s.map(|v| v.levels[1]))
    }
    pub fn direction(&self) -> &'static str {
        let [x, y] = self.all.slope.map(i32::from);
        if x.abs().max(y.abs()) < 14 {
            "明暗较均匀"
        } else if x.abs() >= y.abs() {
            if x > 0 {
                "右侧较亮"
            } else {
                "左侧较亮"
            }
        } else if y > 0 {
            "下方较亮"
        } else {
            "上方较亮"
        }
    }
    pub fn has_neutral(&self) -> bool {
        self.all.tint.is_some()
    }
    fn valid(&self) -> bool {
        self.all.valid() && self.split.is_none_or(|a| a.iter().all(Reading::valid))
    }
}

fn matte(im: &ImageF, model: &Path) -> Result<Vec<f32>, String> {
    let mask = crate::bg::person_mask(im, model)?;
    if mask.len() != im.n() || mask.iter().any(|v| !v.is_finite()) {
        return Err("人物蒙版无效".into());
    }
    Ok(mask)
}

fn pct(x: f32) -> f32 {
    clamp01(x / 100.)
}

#[derive(Default, Copy, Clone)]
struct Adjustment {
    lift: f32,
    warm: f32,
    axis: [f32; 2],
    contrast: f32,
}
impl Adjustment {
    fn between(a: Reading, b: Reading, p: &Params) -> Self {
        let strength = pct(p.light_match_strength);
        let delta = |i: usize| (b.levels[i] as f32 - a.levels[i] as f32) / 255.;
        let spread = |s: Reading| (s.levels[2] as f32 - s.levels[0] as f32) / 255.;
        let da = spread(a);
        let contrast = if da < 0.08 {
            0.
        } else {
            ((spread(b) - da) / da).clamp(-0.34, 0.42)
        };
        let mid = a.levels[1] as f32 / 255.;
        let warm = match (a.tint, b.tint) {
            (Some(x), Some(y)) => ((y - x) as f32 / 255.).clamp(-0.14, 0.14),
            _ => 0.,
        };
        Self {
            lift: strength
                * ((delta(0) + 2. * delta(1) + delta(2)) * 0.25 + (0.5 - mid) * contrast)
                    .clamp(-0.23, 0.23),
            warm: strength * pct(p.light_match_warmth) * warm,
            axis: std::array::from_fn(|i| {
                strength
                    * pct(p.light_match_direction)
                    * ((b.slope[i] - a.slope[i]) as f32 / 255.).clamp(-0.16, 0.16)
            }),
            contrast: strength * contrast,
        }
    }
    fn values(self, y: f32, x: f32, v: f32) -> [f32; 2] {
        [
            self.lift + self.contrast * (y - 0.5) + self.axis[0] * x + self.axis[1] * v,
            self.warm,
        ]
    }
}

// A bounded luminance change with a highlight shoulder, plus a near-iso-luminant
// warm/cool shift. Exact black and white are anchors. Keep RGB ratios on a lift.
pub(super) fn shade(c: [f32; 3], y: f32, light: f32, warm: f32) -> [f32; 3] {
    if light == 0. && warm == 0. {
        return c;
    }
    let scale = 4. * y * (1. - y);
    let peak = c[0].max(c[1]).max(c[2]);
    let lift = light.clamp(-0.28, 0.28) * scale;
    let gain = if lift > 0. {
        (lift / y.max(0.05)).min((1. - peak) * 0.96 / peak.max(0.01))
    } else {
        (lift / y.max(0.05)).max(-0.82)
    };
    let bias = warm.clamp(-0.16, 0.16) * scale;
    let mut result = c.map(|k| k * (1. + gain));
    if bias != 0. {
        let diff = [0.52 * bias, -0.106 * bias, -0.48 * bias];
        for k in 0..3 {
            // Limit colour shifts already close to the edge of the gamut.
            let room = if diff[k] > 0. {
                1. - result[k]
            } else {
                result[k]
            };
            result[k] += diff[k] * smoothstep(0., 0.18, room);
        }
    }
    result.map(clamp01)
}

fn mix(a: [f32; 2], b: [f32; 2], w: f32) -> [f32; 2] {
    [a[0] + w * (b[0] - a[0]), a[1] + w * (b[1] - a[1])]
}

fn feather(mut alpha: Vec<f32>, w: usize, h: usize, amount: f32) -> Map {
    // Only soften the transition. A confident interior remains exactly opaque
    // or transparent and increasing the slider never erodes the subject.
    let amount = pct(amount);
    if amount > 0. {
        let blur = blur_plane_mono(&alpha, w, h, (w.min(h) as f32 * amount * 0.009).max(0.55));
        for (v, b) in alpha.iter_mut().zip(blur) {
            let a = clamp01(*v);
            *v = clamp01(a + amount * 4. * a * (1. - a) * (b - a));
        }
    }
    Map {
        values: alpha,
        w,
        h,
    }
}

pub(super) fn apply(
    img: &mut ImageF,
    p: &Params,
    model: Option<&Path>,
    reference: Option<&ImageF>,
) -> Result<(), String> {
    let split = needs_split(p);
    let separate = p.light_match_strength > 0. && p.light_match_regions > 0.;
    let meter = p.light_match_strength > 0. || p.light_recover > 0. || p.light_balance > 0.;
    let target = if p.light_match_strength > 0. {
        let t = match p.light_profile {
            Some(profile) => profile,
            None => LightProfile::measure(
                reference.ok_or("请先选择光线参考图，或关闭光线匹配")?,
                if separate { model } else { None },
            )?,
        };
        if !t.valid() {
            return Err("参考光线数据无效，请重新测光".into());
        }
        if separate && !t.has_regions() {
            return Err("参考图未分出足够的人物与背景，请将分区匹配设为 0".into());
        }
        Some(t)
    } else {
        None
    };
    let small = img.fit_within(768);
    let matte = if split {
        let mask = matte(&small, model.ok_or("人物与背景分光需要人物蒙版模型")?)?;
        if !mask.iter().any(|&w| w >= 0.6) {
            return Err("未识别到清晰人物，请关闭分光或改用手绘选区".into());
        }
        Some(mask)
    } else {
        None
    };
    let source = if meter {
        Some(LightProfile::from_work(&small, matte.as_deref())?)
    } else {
        None
    };
    let alpha = matte.map(|a| feather(a, small.w, small.h, p.subject_background_feather));
    draw(img, p, source, target, alpha.as_ref())
}

fn draw(
    img: &mut ImageF,
    p: &Params,
    source: Option<LightProfile>,
    target: Option<LightProfile>,
    alpha: Option<&Map>,
) -> Result<(), String> {
    let (w, h) = (img.w as f32, img.h as f32);

    let zones = source.and_then(|s| s.split);
    let regions = if target.is_some() {
        pct(p.light_match_regions)
    } else {
        0.
    };
    if (regions > 0. || p.light_balance > 0.) && zones.is_none() {
        return Err("当前图人物或背景面积不足，请关闭逆光平衡和分区匹配".into());
    }
    let mut main = Adjustment::default();
    let mut per_zone = [Adjustment::default(); 2];
    if let Some((a, b)) = source.zip(target) {
        main = Adjustment::between(a.all, b.all, p);
        if let Some((s, t)) = zones.zip(b.split) {
            per_zone = std::array::from_fn(|k| Adjustment::between(s[k], t[k], p));
        }
    }
    let stops = |f: f32| f.clamp(-100., 100.) * 0.00235;
    let temp = |f: f32| f.clamp(-100., 100.) * 0.00115;
    let backlit = zones.map_or(0., |s| {
        ((s[1].levels[1] as f32 - s[0].levels[1] as f32) / 255. - 0.04).clamp(0., 0.4)
            * pct(p.light_balance)
    });
    let subject = [
        stops(p.subject_light_strength) + backlit * 0.48,
        temp(p.subject_light_warmth),
    ];
    let background = [
        stops(p.background_light_strength) - backlit * 0.18,
        temp(p.background_light_warmth),
    ];
    let recover = source.map_or([0., 0.], |s| {
        let [lo, _, hi] = s.all.levels.map(|v| v as f32 / 255.);
        [
            pct(p.light_recover) * (0.34 - lo).clamp(0., 0.24) * 0.52,
            pct(p.light_recover) * (hi - 0.65).clamp(0., 0.26) * 0.42,
        ]
    });
    img.par_rows_mut().enumerate().for_each(|(j, row)| {
        let v = (j as f32 + 0.5) / h;
        for (i, c) in row.chunks_exact_mut(3).enumerate() {
            let u = (i as f32 + 0.5) / w;
            let rgb = [c[0], c[1], c[2]];
            let y = luma(rgb);
            let (x, d) = (u * 2. - 1., v * 2. - 1.);
            let mut adj = main.values(y, x, d);
            if let Some(m) = alpha {
                let a = clamp01(m.at(u * m.w as f32 - 0.5, v * m.h as f32 - 0.5));
                if regions > 0. {
                    let zone = mix(per_zone[1].values(y, x, d), per_zone[0].values(y, x, d), a);
                    adj = mix(adj, zone, regions);
                }
                let manual = mix(background, subject, a);
                adj[0] += manual[0];
                adj[1] += manual[1];
            }
            adj[0] += recover[0] * (1. - smoothstep(0.1, 0.56, y))
                - recover[1] * smoothstep(0.46, 0.92, y);
            c.copy_from_slice(&shade(rgb, y, adj[0], adj[1]));
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(dark: bool) -> (ImageF, Map, LightProfile) {
        let mut img = ImageF::new(100, 80);
        let mut v = vec![0.; img.n()];
        for (i, m) in v.iter_mut().enumerate() {
            let face = (i % img.w) < 50;
            *m = f32::from(u8::from(face));
            img.set(i, [if face == dark { 0.28 } else { 0.69 }; 3]);
        }
        let reading = LightProfile::from_work(&img, Some(&v)).unwrap();
        let mask = feather(v, img.w, img.h, 80.);
        (img, mask, reading)
    }
    #[test]
    fn isolated_exposures_cannot_leak_into_the_other_zone() {
        let (im, mask, m) = fixture(true);
        assert_eq!(m.region_medians(), Some([71, 176]));
        let mut p = Params::default();
        for subject in [true, false] {
            p.subject_light_strength = if subject { 25. } else { 0. };
            p.background_light_strength = if subject { 0. } else { -28. };
            let mut lit = im.clone();
            draw(&mut lit, &p, Some(m), None, Some(&mask)).unwrap();
            for i in 0..im.n() {
                assert_eq!(lit.get(i) != im.get(i), (i % im.w < 50) == subject);
            }
        }
    }
    #[test]
    fn balance_uses_the_gap_and_keeps_normally_lit_subjects_unchanged() {
        let p = Params {
            light_balance: 88.,
            ..Default::default()
        };
        for dark in [true, false] {
            let (mut im, mask, m) = fixture(dark);
            let before = im.clone();
            draw(&mut im, &p, Some(m), None, Some(&mask)).unwrap();
            if dark {
                assert!(im.get(22)[0] > 0.34 && im.get(88)[0] < 0.69);
                assert!(im.get(22)[0] < im.get(88)[0]);
            } else {
                assert_eq!(im.data, before.data);
            }
        }
    }
    #[test]
    fn split_measurements_and_reference_gain_are_independent() {
        let (img, mask, m) = fixture(true);
        let (_, _, reference) = fixture(false);
        let mut out = img.clone();
        let mut p = Params {
            light_match_strength: 80.,
            light_match_direction: 0.,
            ..Default::default()
        };
        draw(&mut out, &p, Some(m), Some(reference), Some(&mask)).unwrap();
        assert_eq!(out.data, img.data);
        p.light_match_regions = 100.;
        draw(&mut out, &p, Some(m), Some(reference), Some(&mask)).unwrap();
        assert!(out.get(20)[0] > img.get(20)[0] && out.get(85)[0] < img.get(85)[0]);
    }
    #[test]
    fn neutral_light_ignores_strong_pigments_and_preserves_hues_when_disabled() {
        let mut im = ImageF::from_vec(40, 12, [0.4; 3].repeat(40 * 12));
        let ref_im = ImageF::from_vec(40, 12, [0.55, 0.5, 0.44].repeat(40 * 12));
        let p = Params {
            light_match_strength: 80.,
            light_match_warmth: 86.,
            ..Default::default()
        };
        apply(&mut im, &p, None, Some(&ref_im)).unwrap();
        assert!(im.get(1)[0] > im.get(1)[2] + 0.03);
        let red = ImageF::from_vec(20, 15, [0.8, 0.1, 0.2].repeat(300));
        assert!(!LightProfile::measure(&red, None).unwrap().has_neutral());
        let mut grey = ImageF::from_vec(40, 12, [0.4; 3].repeat(40 * 12));
        apply(&mut grey, &p, None, Some(&red)).unwrap();
        assert_eq!(grey.get(1)[0], grey.get(1)[2]);
    }
}

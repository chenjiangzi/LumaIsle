//! AI 仿色（第 3 组）：把参考图的影调与颜色分布迁移到目标图。
//!
//! 原版这一组吃一张参考图（`setReferenceImage` / `reference_image`），按四个滑杆控制：
//! `color_match_strength`（总强度）、`color_match_tone`（影调）、
//! `color_match_color`（颜色）、`color_match_use_regions`（分区）。
//!
//! 实现是经典的统计量迁移（Reinhard 等人的做法）：在 Oklab 里把目标图的均值/标准差
//! 往参考图靠，再按三个权重分别作用在 L（影调）与 a/b（颜色）上。
//! 分区模式先用肤色蒙版分开「皮肤 / 非皮肤」，各自迁移一套统计量。

use crate::{io::ColorSpace,working_rgb::Coordinates};
use crate::image::{clamp01, ImageF};

/// 一组统计量：每通道的均值与标准差。
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Stats {
    mean: [f32; 3],
    std: [f32; 3],
}

fn stats_of(img: &ImageF, coords:Coordinates, keep: impl Fn(usize) -> bool) -> Option<Stats> {
    let mut n = 0f64;
    let mut sum = [0f64; 3];
    let mut sum2 = [0f64; 3];
    for i in 0..img.w * img.h {
        if !keep(i) {
            continue;
        }
        let lab = coords.lab(img.get(i));
        for c in 0..3 {
            let v = lab[c] as f64;
            sum[c] += v;
            sum2[c] += v * v;
        }
        n += 1.0;
    }
    if n < 16.0 {
        return None;
    }
    let mean = [sum[0] / n, sum[1] / n, sum[2] / n];
    let mut std = [1.0f32; 3];
    for c in 0..3 {
        let var = (sum2[c] / n - mean[c] * mean[c]).max(0.0);
        std[c] = (var.sqrt() as f32).max(1e-4);
    }
    Some(Stats {
        mean: [mean[0] as f32, mean[1] as f32, mean[2] as f32],
        std,
    })
}

/// Versioned Oklab statistics. Keep the optional skin sample even with regions
/// disabled so changing the switch after reopening does not require any pixels.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    version: u8,
    all: Stats,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skin: Option<Stats>,
}

impl Profile {
    pub fn measure(reference: &ImageF) -> Result<Self, String> {
        let display=Coordinates::new(ColorSpace::Srgb);
        let profile = Self {
            version: 1,
            all: stats_of(reference, display, |_| true).ok_or("仿色参考图至少需要 16 个像素")?,
            skin: stats_of(reference, display, |i| is_skin(reference.get(i))),
        };
        profile.validate()?;
        Ok(profile)
    }

    fn validate(&self) -> Result<(), String> {
        let valid = |s: Stats| s.mean.iter().all(|v| v.is_finite() && v.abs() <= 4.)
            && s.std.iter().all(|v| v.is_finite() && *v > 0. && *v <= 4.);
        if self.version != 1 || !valid(self.all) || self.skin.is_some_and(|s| !valid(s)) {
            return Err("仿色数据损坏或版本不受支持，请重新选择参考图或关闭仿色".into());
        }
        Ok(())
    }
}

/// 仿色参数。
#[derive(Clone, Copy, Debug)]
pub struct Match {
    /// 0..100，总强度
    pub strength: f32,
    /// 0..100，影调（L）
    pub tone: f32,
    /// 0..100，颜色（a/b）
    pub color: f32,
    /// 0/1，是否分区（皮肤 / 非皮肤分别迁移）
    pub regions: bool,
}

impl Match {
    pub fn is_identity(&self) -> bool {
        self.strength <= 0.0 || (self.tone <= 0.0 && self.color <= 0.0)
    }
}

/// 把参考图的分布迁移到 `img` 上；参考图为空时返回 None。
pub fn apply(img: &ImageF, reference: &ImageF, m: &Match) -> Option<ImageF> {
    if m.is_identity() { return None; }
    let profile = Profile::measure(reference).ok()?;
    transfer_profile(img, &profile, m, Coordinates::new(ColorSpace::Srgb))
}

pub fn render(img: &ImageF, saved: Option<&Profile>, reference: Option<&ImageF>, m: &Match)
    -> Result<Option<ImageF>, String>
{
    render_in(img,saved,reference,m,ColorSpace::Srgb)
}

pub(crate) fn render_in(img:&ImageF,saved:Option<&Profile>,reference:Option<&ImageF>,m:&Match,working:ColorSpace)
    ->Result<Option<ImageF>,String>
{
    if m.is_identity() { return Ok(None); }
    let measured;
    let profile = if let Some(profile) = saved {
        profile.validate()?;
        profile
    } else {
        let reference = reference.ok_or("工程缺少仿色数据，请重新选择参考图或把仿色强度调为 0")?;
        measured = Profile::measure(reference)?;
        &measured
    };
    Ok(transfer_profile(img, profile, m, Coordinates::new(working)))
}

fn transfer_profile(img: &ImageF, profile: &Profile, m: &Match, coords:Coordinates) -> Option<ImageF> {
    let s = (m.strength / 100.0).clamp(0.0, 1.0);
    let w_tone = s * (m.tone / 100.0).clamp(0.0, 1.0);
    let w_colour = s * (m.color / 100.0).clamp(0.0, 1.0);

    let ref_all = profile.all;
    let ref_skin = profile.skin;

    // 目标图统计量
    let tgt_all = stats_of(img, coords, |_| true)?;
    let tgt_skin = if m.regions {
        stats_of(img, coords, |i| is_skin(coords.screen(img.get(i))))
    } else {
        None
    };

    let transfer = |src: Stats, dst: Stats, lab: [f32; 3], weights: [f32; 3]| -> [f32; 3] {
        let mut out = lab;
        for c in 0..3 {
            if weights[c] <= 0.0 {
                continue;
            }
            let ratio = (dst.std[c] / src.std[c]).clamp(0.25, 4.0);
            let mapped = (lab[c] - src.mean[c]) * ratio + dst.mean[c];
            out[c] = lab[c] + (mapped - lab[c]) * weights[c];
        }
        out
    };

    let mut out = img.clone();
    for i in 0..img.w * img.h {
        let p = img.get(i);
        let lab = coords.lab(p);
        // 分区：皮肤用皮肤统计量，其余用整图统计量
        let (src, dst) = match (&tgt_skin, &ref_skin) {
            (Some(ts), Some(rs)) if is_skin(coords.screen(p)) => (*ts, *rs),
            _ => (tgt_all, ref_all),
        };
        let mapped = transfer(src, dst, lab, [w_tone, w_colour, w_colour]);
        let c = coords.rgb(mapped);
        out.set(i, [clamp01(c[0]), clamp01(c[1]), clamp01(c[2])]);
    }
    Some(out)
}

/// 粗判肤色（与 `skin::skin_weight` 同源的 YCbCr 盒子，这里只要一个布尔）。
fn is_skin(p:[f32;3]) -> bool {
    let (r, g, b) = (p[0] * 255.0, p[1] * 255.0, p[2] * 255.0);
    let cb = 128.0 - 0.168736 * r - 0.331264 * g + 0.5 * b;
    let cr = 128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b;
    (52.0..126.0).contains(&cb) && (136.0..173.0).contains(&cr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_statistics_render_both_region_modes_and_override_stale_references() {
        let mut target = ImageF::new(12, 10);
        let mut reference = target.clone();
        for i in 0..target.n() {
            target.set(i, if i < 60 { [0.73, 0.56, 0.45] } else { [0.1, 0.5, 0.2] });
            reference.set(i, if i < 60 { [0.81, 0.63, 0.46] } else { [0.2, 0.4, 0.8] });
        }
        let profile = Profile::measure(&reference).unwrap();
        assert!(profile.skin.is_some());
        let mut params = crate::params::Params::default();
        params.color_profile = Some(profile);
        let bytes = serde_json::to_vec(&params).unwrap();
        let saved: crate::params::Params = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved.color_profile, Some(profile));
        let mut other = crate::params::Params::default();
        assert_eq!(saved.changed_group(&other), Some(3));
        other.sync_groups(&saved, &[3]);
        assert_eq!(saved.color_profile, other.color_profile);
        assert!(saved.for_native_apply().get("color_profile").is_none());
        for regions in [false, true] {
            let m = Match { strength: 80., tone: 85., color: 85., regions };
            let live = apply(&target, &reference, &m).unwrap();
            assert_ne!(target.data, live.data);
            for old in [None, Some(&target)] {
                let opened = render(&target, saved.color_profile.as_ref(), old, &m).unwrap().unwrap();
                assert_eq!(opened.data, live.data);
            }
            assert!(render(&target, None, None, &m).is_err());
            let invalid = Profile { version: 2, ..profile };
            assert!(render(&target, Some(&invalid), None, &m).is_err());
            assert!(render(&target, None, None, &Match { strength: 0., ..m }).unwrap().is_none());
        }
    }
}

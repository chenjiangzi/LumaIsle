//! Score actual candidate renders, without transmitting images or identifiers.
//! Generic NIMA ratings are a weak tie breaker. The local pairwise model is
//! updated only on an explicit choice and cannot override a safety decision.

use super::{Assessment, Candidate, Meter, Recipe, Style};
use crate::{image::ImageF, onnx};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

const N: usize = 9;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    pub choices: u32,
    weights: [f32; N],
}

impl Preferences {
    pub fn load(path: &Path) -> Result<Self, String> {
        let info = match path.metadata() {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("无法读取偏好设置。{e}")),
        };
        if info.len() > 512 * 1024 || !info.is_file() {
            return Err("人像偏好文件无效".into());
        }
        let contents = std::fs::read(path).map_err(|e| e.to_string())?;
        let contents = contents.strip_prefix(&[239, 187, 191]).unwrap_or(&contents);
        if contents.iter().copied().find(|c| !c.is_ascii_whitespace()) == Some(b'[') {
            return Self::from_ballots(contents);
        }
        let p: Self =
            serde_json::from_slice(contents).map_err(|_| "无法解析人像偏好，请检查文件或重置")?;
        if p.weights.iter().any(|w| !w.is_finite() || w.abs() > 1.)
            || (p.choices == 0 && p.weights != [0.; N])
        {
            return Err("人像偏好权重超出有效范围".into());
        }
        Ok(p)
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        crate::batch::write_file(path, &serde_json::to_vec(self).map_err(|e| e.to_string())?)
    }
    fn score(&self, descriptor: &[f32; N]) -> f32 {
        self.weights
            .iter()
            .zip(descriptor)
            .map(|(w, x)| w * x)
            .sum::<f32>()
    }
    /// Online Bradley–Terry logistic update. Bounded and regularized so a
    /// single choice does not swamp the measured differences.
    pub fn remember(&mut self, winner: &Assessment, other: &Assessment) -> Result<(), String> {
        if winner.recipe == other.recipe || !same_targets(winner, other) || winner.faces.is_empty()
        {
            return Err("仅可记录同一批人物的两种不同试修".into());
        }
        let a = features(winner);
        let b = features(other);
        let delta: [f32; N] = std::array::from_fn(|i| a[i] - b[i]);
        self.update(delta);
        Ok(())
    }

    /// Import A/B decisions from the offline gallery. Image paths, person
    /// numbers, identifiers and source-specific geometry are not retained.
    /// Build a fresh model so re-importing an identical file is idempotent.
    pub fn from_ballots(contents: &[u8]) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Vote {
            #[serde(rename = "A")]
            a: String,
            #[serde(rename = "B")]
            b: String,
            choice: String,
        }
        let rows: Vec<Vote> =
            serde_json::from_slice(contents).map_err(|_| "需要光屿盲选页导出的 JSON 数组")?;
        if rows.len() > 2048 {
            return Err("一次最多导入 2048 组盲选".into());
        }
        let mut p = Self::default();
        for vote in rows {
            let (a, b) = (Style::parse(&vote.a)?, Style::parse(&vote.b)?);
            if a == b {
                return Err("盲选记录的两种风格相同".into());
            }
            let gain = match vote.choice.as_str() {
                "A" => 1.,
                "B" => -1.,
                "原片" | "都可以" | "保留原片" | "tie" | "skip" => continue,
                _ => return Err("盲选记录的选择应为 A、B、都可以或原片".into()),
            };
            let mut delta = [0.; N];
            delta[style_slot(a)] = gain;
            delta[style_slot(b)] = -gain;
            p.update(delta);
        }
        if p.choices == 0 {
            return Err("没有有效的 A 或 B 选择，原有偏好未改变".into());
        }
        Ok(p)
    }

    fn update(&mut self, delta: [f32; N]) {
        let step = 0.36 / (1. + self.score(&delta).clamp(-8., 8.).exp());
        for (w, x) in self.weights.iter_mut().zip(delta) {
            *w = (*w * 0.987 + step * x).clamp(-1., 1.);
        }
        self.choices = self.choices.saturating_add(1);
    }
    pub fn influence(&self, report: &Assessment) -> f32 {
        if self.choices == 0 {
            return 0.;
        }
        (self.score(&features(report)) * 0.29).clamp(-0.32, 0.32)
    }
}

pub(crate) fn same_targets(a: &Assessment, b: &Assessment) -> bool {
    a.faces
        .iter()
        .map(|f| f.index)
        .eq(b.faces.iter().map(|f| f.index))
}

fn style_slot(style: Style) -> usize {
    match style {
        Style::Natural => 0,
        Style::Airy => 1,
        Style::Editorial => 2,
    }
}
fn features(a: &Assessment) -> [f32; N] {
    let mut v = [0.; N];
    v[style_slot(a.recipe.style)] = 1.;
    v[3] = (a.recipe.intensity as f32 - 50.) / 38.;
    for face in &a.faces {
        let (b, c) = (&face.before, &face.after);
        let n = a.faces.len().max(1) as f32;
        v[4] += ((c.median - b.median) / 4.).clamp(-1., 1.) / n;
        v[5] += ((b.variation - c.variation) / 0.45).clamp(-1., 1.) / n;
        v[6] += ((c.eye_detail - b.eye_detail) / 0.8).clamp(-1., 1.) / n;
        v[7] += ((b.highlight - c.highlight) / 4.).clamp(-1., 1.) / n;
        v[8] += v[3] * ((b.cheek_gap - 10.) / 32.).clamp(-1., 1.) / n;
    }
    v
}

#[derive(Clone, Copy, Debug, Serialize, Default)]
pub struct Quality {
    pub aesthetic: f32,
    pub technical: f32,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Comparison {
    pub automatic: bool,
    pub candidates: usize,
    pub before: Option<Quality>,
    pub after: Option<Quality>,
    pub local_preference: bool,
    pub reasoning: String,
    pub notice: String,
}

fn rating(p: &[f32]) -> Result<f32, String> {
    if p.len() != 10
        || p.iter().any(|v| !v.is_finite() || *v < 0. || *v > 1.)
        || (p.iter().sum::<f32>() - 1.).abs() > 0.005
    {
        return Err("评分输出不符合十档分布".into());
    }
    Ok(p.iter().enumerate().map(|(i, p)| (i + 1) as f32 * p).sum())
}

fn scores(model: &Path, input: Vec<f32>, batch: usize) -> Result<Vec<f32>, String> {
    let out = onnx::run(model, [batch as i64, 3, 224, 224], input)?;
    let (_, values, _) = out
        .iter()
        .find(|(_, v, d)| v.len() == batch * 10 && d.as_slice() == [batch, 10])
        .ok_or("评分模型输出尺寸不匹配")?;
    values.chunks_exact(10).map(rating).collect()
}

fn evaluate(
    images: &[&ImageF],
    boxes: &[[f32; 4]],
    cancel: &AtomicBool,
) -> Result<Vec<Quality>, String> {
    let find =
        |var: &str, path: &str| onnx::find_model(var, &[path], &[]).ok_or("未安装完整 NIMA 模型");
    let aes = find("LUMAISLE_NIMA_AESTHETIC", "models/nima_aesthetic.onnx")?;
    let tech = find("LUMAISLE_NIMA_TECHNICAL", "models/nima_technical.onnx")?;
    let mut result = vec![Quality::default(); images.len()];
    let mut count = 0;
    // Each pass contains the identical crop of the reference and all
    // candidates. Cap the batch at seven and the number of crops at three.
    for &[x, y, w, h] in boxes.iter().take(3) {
        if cancel.load(Ordering::Relaxed) {
            return Err("已停止试修".into());
        }
        let (width, height) = (images[0].w, images[0].h);
        let side = ((w * width as f32).max(h * height as f32) * 1.53).round() as usize;
        let side = side.min(width).min(height);
        if side < 58 {
            continue;
        }
        let left =
            (((x + 0.50 * w) * width as f32 - side as f32 * 0.50) as usize).min(width - side);
        let top =
            (((y + 0.43 * h) * height as f32 - side as f32 * 0.50) as usize).min(height - side);
        let mut batch = Vec::with_capacity(3 * 224 * 224 * images.len());
        for im in images {
            let patch = im.crop(left, top, side, side);
            batch.extend(onnx::to_nchw(&patch, 224, 224, [127.5; 3], [127.5; 3]));
        }
        let aesthetics = scores(&aes, batch.clone(), images.len())?;
        if cancel.load(Ordering::Relaxed) {
            return Err("已停止试修".into());
        }
        let technical = scores(&tech, batch, images.len())?;
        for ((q, a), t) in result.iter_mut().zip(aesthetics).zip(technical) {
            q.aesthetic += a;
            q.technical += t;
        }
        count += 1;
    }
    if count == 0 {
        return Err("人脸太小，未使用 NIMA".into());
    }
    for item in &mut result {
        item.aesthetic /= count as f32;
        item.technical /= count as f32;
    }
    Ok(result)
}

fn quality_delta(before: Quality, after: Quality) -> f32 {
    // Do not promote tiny score fluctuations. Aesthetic and technical
    // metrics were trained for very different distributions of images.
    let deadband = |n: f32| n.signum() * (n.abs() - 0.025).max(0.);
    (deadband(after.aesthetic - before.aesthetic) * 1.1
        + deadband(after.technical - before.technical) * 0.85)
        .clamp(-0.15, 0.08)
}

fn fit(m: &Meter, style: Style) -> f32 {
    let low = ((158. - m.median) / 56.).clamp(0., 1.);
    let relief = ((m.cheek_gap - 17.) / 44.).clamp(0., 1.);
    let hot = ((m.highlight - 209.) / 28.).clamp(0., 1.);
    let detail = ((m.micro - 1.25) / 2.0).clamp(0., 1.);
    match style {
        Style::Natural => 0.11,
        Style::Airy => 0.21 * low + 0.055 * relief - 0.23 * hot,
        Style::Editorial => 0.16 * detail + 0.16 * hot + 0.025 * relief,
    }
}

/// Distinguish filling shadows from simply raising the whole histogram.
/// The reference is the unedited face and its own highlight headroom.
fn local_gain(a: &Meter, b: &Meter) -> f32 {
    let lift = b.median - a.median;
    let demand =
        ((160. - a.median) / 7.).clamp(0., 6.) * ((234. - a.highlight) / 48.).clamp(0., 1.);
    let closer = demand - (demand - lift).abs();
    let opening = (b.shadows - a.shadows - lift).clamp(-2., 3.);
    let gloss = (a.highlight - b.highlight + lift).clamp(-2., 3.);
    let spill = (b.highlight - a.highlight - 0.6 * demand - 0.4).max(0.);
    let eye_gain = (b.eye_detail - a.eye_detail).clamp(-2., 1.);
    let gentle_texture = (a.variation - b.variation).clamp(-0.5, 0.45);
    let lost = (a.micro - b.micro - 0.025).max(0.);
    (0.063 * closer + 0.08 * opening + 0.064 * gloss - 0.045 * spill
        + 0.18 * eye_gain
        + 0.21 * gentle_texture
        - 0.75 * lost
        + 0.043 * (a.redness - b.redness).clamp(-1., 2.)
        + 0.06 * (a.cheek_gap - b.cheek_gap).clamp(-2., 2.)
        - 1.8 * (b.clipping - a.clipping).max(0.))
    .clamp(-0.7, 0.7)
}

fn ranking(c: &Candidate, auto: bool, light: u8, quality: f32, taste: f32) -> f32 {
    let report = &c.assessment;
    let n = report.faces.len().max(1) as f32;
    let margin = match report.recipe.style {
        Style::Natural => 0.16,
        Style::Airy => 0.11,
        Style::Editorial => 0.20,
    };
    let gentle = if report.recipe.intensity == light {
        margin
    } else {
        0.
    };
    // Use the same meter objective for all styles when comparing across
    // styles. A style-specific score cannot be compared between styles.
    if auto {
        let common = report
            .faces
            .iter()
            .map(|r| local_gain(&r.before, &r.after) + fit(&r.before, report.recipe.style))
            .sum::<f32>()
            / n;
        common + gentle * 0.35 + quality + taste
    } else {
        c.score / n + gentle + quality + taste
    }
}

pub(super) fn choose(
    before: &ImageF,
    mut candidates: Vec<Candidate>,
    boxes: &[[f32; 4]],
    recipe: Recipe,
    automatic: bool,
    preferences: &Preferences,
    cancel: &AtomicBool,
) -> Result<(Option<Candidate>, Candidate, bool), String> {
    if candidates.is_empty() {
        return Err("试修没有可见改善或纹理风险偏高，已保留当前照片".into());
    }
    let max_faces = candidates
        .iter()
        .map(|v| v.calls.len())
        .max()
        .unwrap_or_default();
    let mut images = vec![before];
    images.extend(candidates.iter().map(|v| &v.image));
    let (measures, notice) = match evaluate(&images, boxes, cancel) {
        Ok(m) => (Some(m), String::new()),
        Err(e) if cancel.load(Ordering::Relaxed) => return Err(e),
        Err(_) => (None, "本次未用到 NIMA，按面部测量与细节保护选档".into()),
    };
    let mut ranks = Vec::new();
    let light = ((recipe.intensity as f32 * 0.55).round() as u8).max(1);
    let number = candidates.len();
    for (index, c) in candidates.iter_mut().enumerate() {
        let original = measures.as_ref().map(|s| s[0]);
        let revised = measures.as_ref().map(|s| s[index + 1]);
        let quality = original
            .zip(revised)
            .map_or(0., |(a, b)| quality_delta(a, b));
        let taste = preferences.influence(&c.assessment);
        let score = ranking(c, automatic, light, quality, taste);
        let mut reasons = Vec::new();
        if automatic {
            let avg = c
                .assessment
                .faces
                .iter()
                .map(|f| f.before.median)
                .sum::<f32>()
                / c.assessment.faces.len().max(1) as f32;
            reasons.push(if avg < 144. {
                "面颊偏暗"
            } else if c.assessment.faces.iter().any(|f| f.before.highlight > 215.) {
                "亮部余量有限"
            } else {
                "比较面颊和眼部细节"
            });
        }
        if taste.abs() >= 0.02 {
            reasons.push("参考本机偏好");
        }
        if quality < 0. {
            reasons.push("质量评分下降");
        }
        if reasons.is_empty() {
            reasons.push("比较亮度、眼部与纹理保留");
        }
        c.assessment.comparison = Some(Comparison {
            automatic,
            candidates: number,
            before: original,
            after: revised,
            local_preference: preferences.choices > 0,
            reasoning: reasons.join(" · "),
            notice: notice.clone(),
        });
        if c.calls.len() == max_faces {
            ranks.push((index, score));
        }
    }
    ranks.sort_by(|a, b| b.1.total_cmp(&a.1));
    let best = ranks[0].0;
    let eligible = |i: usize| same_targets(&candidates[i].assessment, &candidates[best].assessment);
    // For automatic mode show a meaningful alternative style, rather than
    // two near-identical variants of the same look where possible.
    let alternate = ranks
        .iter()
        .skip(1)
        .find(|(i, _)| {
            eligible(*i)
                && (!automatic
                    || candidates[*i].assessment.recipe.style
                        != candidates[best].assessment.recipe.style)
        })
        .or_else(|| ranks.iter().skip(1).find(|(i, _)| eligible(*i)))
        .map(|r| r.0);
    let Some(alt) = alternate else {
        return Ok((None, candidates.swap_remove(best), false));
    };
    let (first, last) = (best.min(alt), best.max(alt));
    let b = candidates.swap_remove(last);
    let a = candidates.swap_remove(first);
    Ok((Some(a), b, best == first))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::guided::portrait::Reading;
    fn case(style: Style, intensity: u8) -> Assessment {
        Assessment {
            recipe: Recipe { style, intensity },
            detected: 1,
            skipped: vec![],
            suggested: false,
            comparison: None,
            preview_edge: 1600,
            faces: vec![Reading {
                index: 1,
                before: Meter::default(),
                after: Meter::default(),
                changes: serde_json::json!({}),
            }],
        }
    }
    #[test]
    fn import_blind_comparisons_is_reversible_and_excludes_identifiers() {
        let contents = r#"[{"sample":"private-001","person":2,"A":"自然","B":"质感","choice":"B"},
                          {"A":"明透","B":"质感","choice":"原片"},
                          {"A":"质感","B":"明透","choice":"A"}]"#;
        let p = Preferences::from_ballots(contents.as_bytes()).unwrap();
        assert_eq!(p.choices, 2);
        assert_eq!(p, Preferences::from_ballots(contents.as_bytes()).unwrap());
        assert!(p.influence(&case(Style::Editorial, 60)) > p.influence(&case(Style::Natural, 60)));
        assert!(!serde_json::to_string(&p).unwrap().contains("private"));
        assert!(Preferences::from_ballots(b"[]").is_err());
        assert!(Preferences::from_ballots(contents.replace("质感", "typo").as_bytes()).is_err());
    }
    #[test]
    fn choices_are_bounded_local_and_reversible() {
        let a = case(Style::Editorial, 40);
        let b = case(Style::Airy, 70);
        let mut p = Preferences::default();
        assert_eq!(p.influence(&a), 0.);
        for _ in 0..12 {
            p.remember(&a, &b).unwrap();
        }
        assert!(p.influence(&a) > 0. && p.influence(&b) < 0.);
        assert!(p.influence(&a) <= 0.32);
        let mut bad = b.clone();
        bad.faces[0].index = 2;
        assert!(p.remember(&a, &bad).is_err());
        assert_eq!(p.choices, 12);
        let tree = serde_json::to_value(&p).unwrap();
        assert_eq!(tree.as_object().unwrap().len(), 2);
        assert_eq!(tree["weights"].as_array().unwrap().len(), N);
        for _ in 0..60 {
            p.remember(&b, &a).unwrap();
        }
        assert!(p.influence(&b) > p.influence(&a));
    }
    #[test]
    fn a_uniform_lift_only_helps_when_there_is_a_light_deficit() {
        let a = Meter {
            median: 195.,
            shadows: 165.,
            highlight: 219.,
            ..Default::default()
        };
        let b = Meter {
            median: 198.,
            shadows: 168.,
            highlight: 222.,
            ..a.clone()
        };
        assert!(local_gain(&a, &b) < 0.);
        let dark = Meter {
            median: 110.,
            shadows: 84.,
            highlight: 140.,
            ..Default::default()
        };
        let lifted = Meter {
            median: 114.,
            shadows: 88.,
            highlight: 144.,
            ..dark.clone()
        };
        assert!(local_gain(&dark, &lifted) > 0.);
    }
    #[test]
    fn score_check_guards_noise_and_invalid_predictions() {
        assert!(rating(&[0.; 10]).is_err());
        assert!(rating(&[f32::NAN; 10]).is_err());
        assert!((rating(&[0.1; 10]).unwrap() - 5.5).abs() < 1e-4);
        let a = Quality {
            aesthetic: 5.11,
            technical: 6.45,
        };
        assert_eq!(
            quality_delta(
                a,
                Quality {
                    aesthetic: 5.12,
                    ..a
                }
            ),
            0.
        );
        assert!(
            quality_delta(
                a,
                Quality {
                    technical: 6.15,
                    ..a
                }
            ) < 0.
        );
    }
}

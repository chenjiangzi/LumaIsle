//! Local portrait metering. Pixel samples and geometry are transient; only
//! aggregate measurements and visible slider values leave this module.
use super::{
    change_area, measure,
    tools::{self, Call},
    Outcome, Session, Turn, Variant,
};
use crate::{
    batch::BatchOptions, face::FaceDetection, image::ImageF, people::FaceEdit, skin::luma,
    texture::Frame,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};

mod rank;
pub use rank::{Comparison, Preferences, Quality};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    #[default]
    Natural,
    Airy,
    Editorial,
}
impl Style {
    pub const ALL: [Self; 3] = [Self::Natural, Self::Airy, Self::Editorial];
    pub fn label(self) -> &'static str {
        match self {
            Self::Natural => "自然",
            Self::Airy => "明透",
            Self::Editorial => "质感",
        }
    }
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "natural" | "自然" => Ok(Self::Natural),
            "airy" | "明透" => Ok(Self::Airy),
            "editorial" | "质感" => Ok(Self::Editorial),
            _ => Err("未知人像风格，可用 natural、airy 或 editorial".into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub style: Style,
    pub intensity: u8,
}
impl Default for Recipe {
    fn default() -> Self {
        Self {
            style: Style::Natural,
            intensity: 65,
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Meter {
    pub median: f32,
    pub shadows: f32,
    pub highlight: f32,
    pub clipping: f32,
    pub cheek_gap: f32,
    pub micro: f32,
    pub variation: f32,
    pub redness: f32,
    pub eye_detail: f32,
    pub forehead: f32,
}
#[derive(Debug, Clone, Serialize)]
pub struct Reading {
    pub index: usize,
    pub before: Meter,
    pub after: Meter,
    pub changes: Value,
}
#[derive(Debug, Clone, Serialize)]
pub struct Assessment {
    pub recipe: Recipe,
    pub detected: usize,
    pub skipped: Vec<String>,
    pub faces: Vec<Reading>,
    pub suggested: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison: Option<Comparison>,
    /// Maximum working edge for a reproducible recipe, including replays.
    pub preview_edge: usize,
}

impl Assessment {
    pub(super) fn warning(&self) -> String {
        self.skipped.first().map_or_else(String::new, |first| {
            format!("{} 个候选未参与本次精修。{}", self.skipped.len(), first)
        })
    }
}
struct Subject {
    index: usize,
    region: Vec<(usize, i8)>,
    eyes: Vec<usize>,
    forehead: Vec<usize>,
    step: usize,
    before: Meter,
}
fn percentile(values: &mut [f32], q: f32) -> f32 {
    if values.is_empty() {
        return 0.;
    }
    let i = ((values.len() - 1) as f32 * q).round() as usize;
    *values.select_nth_unstable_by(i, f32::total_cmp).1
}
fn round(n: f32) -> f32 {
    (n * 100.).round() / 100.
}
fn detail(image: &ImageF, i: usize, d: usize) -> f32 {
    let y = |n| luma(image.get(n)) * 255.;
    y(i) - 0.25 * (y(i - d) + y(i + d) + y(i - image.w * d) + y(i + image.w * d))
}
fn center(lm: &[[f32; 2]], ids: &[usize], im: &ImageF) -> [f32; 2] {
    let mut pt = [0., 0.];
    for &n in ids {
        pt[0] += lm[n][0] * im.w as f32;
        pt[1] += lm[n][1] * im.h as f32;
    }
    pt.map(|x| x / ids.len() as f32)
}

impl Subject {
    fn sample(
        im: &ImageF,
        det: &FaceDetection,
        lm: &[[f32; 2]],
        index: usize,
    ) -> Result<Self, &'static str> {
        let f = Frame::new(im, lm).ok_or("脸部太小")?;
        if f.span < 24. {
            return Err("眼间距太小");
        }
        if !det.score.is_finite() || det.score < 0.73 {
            return Err("检测置信度低，可能有遮挡");
        }
        let nose = f.uv(lm[1][0] * im.w as f32, lm[1][1] * im.h as f32);
        let det_nose = det.landmarks[2];
        let drift =
            ((lm[1][0] - det_nose[0]) * im.w as f32).hypot((lm[1][1] - det_nose[1]) * im.h as f32);
        if drift > 0.28 * f.span || !(-0.16..0.72).contains(&nose[1]) || nose[0].abs() > 0.37 {
            return Err("侧脸或网格定位不稳");
        }
        let [x, y, w, h] = det.bbox;
        let [ox, oy, rw, rh] = crate::people::face_roi(im, det.bbox).ok_or("可见区域太小")?;
        let visible = if crate::local::segmentation_model().is_some() {
            let crop = im.crop(ox, oy, rw, rh);
            Some(
                crate::people::visible_subject(im, &crop, [ox, oy], det.bbox)
                    .map_err(|_| "可见皮肤分区失败")?,
            )
        } else {
            None
        };
        let forehead_y = |id: usize| f.uv(lm[id][0] * im.w as f32, lm[id][1] * im.h as f32)[1];
        let top = forehead_y(10) + 0.045;
        let brow = [70, 63, 105, 66, 107, 336, 296, 334, 293, 300]
            .into_iter()
            .map(forehead_y)
            .fold(f32::INFINITY, f32::min)
            - 0.055;
        let mut forehead_area = 0;
        let step = (f.span / 72.).round().clamp(1., 6.) as usize;
        let pad = step.max(2);
        let mut s = Self {
            index,
            region: vec![],
            eyes: vec![],
            forehead: vec![],
            step,
            before: Meter::default(),
        };
        let mut side = [0usize; 2];
        // Cheek samples avoid the nostrils, eye sockets, lipstick and temples.
        // Use actual mesh anchors for head roll and side-facing portraits.
        let cheeks = [
            center(lm, &[50, 101, 205, 118, 123], im),
            center(lm, &[280, 330, 425, 347, 352], im),
        ];
        let eyes = [
            center(lm, &[33, 133, 159, 145], im),
            center(lm, &[263, 362, 386, 374], im),
        ];
        let bounds = |p: f32, n: usize| ((p * n as f32) as usize).clamp(pad, n - pad);
        if im.w <= 2 * pad || im.h <= 2 * pad {
            return Err("图像太小");
        }
        let stride = (f.span / 190.).floor().max(1.) as usize;
        for row in (bounds(y, im.h)..bounds(y + h, im.h)).step_by(stride) {
            for col in (bounds(x, im.w)..bounds(x + w, im.w)).step_by(stride) {
                let (px, py) = (col as f32 + 0.5, row as f32 + 0.5);
                let i = row * im.w + col;
                let inside = |c: [f32; 2], rx: f32, ry: f32| {
                    let [a, b] = f.uv(px - c[0] + f.origin[0], py - c[1] + f.origin[1]);
                    (a / rx).powi(2) + (b / ry).powi(2) < 1.
                };
                if eyes.iter().any(|&c| inside(c, 0.145, 0.063)) {
                    s.eyes.push(i);
                    continue;
                }
                let [u, v] = f.uv(px, py);
                let skin = visible
                    .as_ref()
                    .map_or(1., |at| at(col.saturating_sub(ox), row.saturating_sub(oy)));
                if v < brow && v > top && u.abs() < 0.34 {
                    forehead_area += 1;
                    if skin > 0.75 && crate::skin::skin_weight(im.get(i)) > 0.23 {
                        s.forehead.push(i);
                    }
                }
                if skin < 0.42 {
                    continue;
                }
                if v < 0.08 || v > 0.57 || u.abs() > 0.54 {
                    continue;
                }
                let which = if u < nose[0] * 0.6 { 0 } else { 1 };
                if !inside(cheeks[which], 0.137, 0.124) {
                    continue;
                }
                let c = im.get(i);
                if luma(c) < 0.055 || c[2] - c[0] > 0.16 || c[1] - c[0] > 0.13 {
                    continue;
                }
                side[which] += 1;
                s.region.push((i, which as i8));
            }
        }
        if s.region.len() < 36 || side[0].min(side[1]) * 9 < s.region.len() || s.eyes.len() < 8 {
            return Err("可见皮肤不足");
        }
        // A tiny gap in a fringe is not a representative forehead sample.
        if s.forehead.len() < 30 || s.forehead.len() * 2 < forehead_area {
            s.forehead.clear();
        }
        s.before = s.measure(im);
        if s.before.clipping > 38.
            || s.before.median < 32.
            || s.before.median > 246.
            || s.before.cheek_gap > 93.
        {
            return Err("曝光或遮挡需人工判断");
        }
        Ok(s)
    }

    fn measure(&self, im: &ImageF) -> Meter {
        let mut ys = Vec::new();
        let mut cheeks = [Vec::new(), Vec::new()];
        let mut high = Vec::new();
        let mut mid = Vec::new();
        let mut red = Vec::new();
        let mut clip = 0;
        for &(i, side) in &self.region {
            let c = im.get(i);
            let y = luma(c) * 255.;
            ys.push(y);
            cheeks[side as usize].push(y);
            high.push(detail(im, i, 1).abs());
            mid.push(detail(im, i, self.step).abs());
            red.push((c[0] - c[1]) * 255.);
            if c.iter().any(|&v| v >= 0.998 || v <= 0.002) {
                clip += 1;
            }
        }
        let mut eyes: Vec<_> = self.eyes.iter().map(|&i| detail(im, i, 1).abs()).collect();
        let mut fh: Vec<_> = self
            .forehead
            .iter()
            .map(|&i| (-detail(im, i, self.step)).max(0.))
            .collect();
        let n = ys.len().max(1) as f32;
        Meter {
            median: round(percentile(&mut ys, 0.50)),
            shadows: round(percentile(&mut ys, 0.10)),
            highlight: round(percentile(&mut ys, 0.95)),
            clipping: round(clip as f32 * 100. / n),
            cheek_gap: round(
                (percentile(&mut cheeks[0], 0.5) - percentile(&mut cheeks[1], 0.5)).abs(),
            ),
            micro: round(percentile(&mut high, 0.72)),
            variation: round(percentile(&mut mid, 0.80)),
            redness: round(percentile(&mut red, 0.9) - percentile(&mut red, 0.5)),
            eye_detail: round(percentile(&mut eyes, 0.80)),
            forehead: round(percentile(&mut fh, 0.92)),
        }
    }
}

struct Survey {
    count: usize,
    skipped: Vec<String>,
    subjects: Vec<Subject>,
}

fn survey(
    session: &Session<'_>,
    image: &ImageF,
    opts: &mut BatchOptions,
) -> Result<Survey, String> {
    let detector = crate::face::default_model().ok_or("人像诊断需要 YuNet 模型")?;
    let mesh = crate::facemesh::default_model().ok_or("人像诊断需要人脸网格模型")?;
    let base = session.base.as_ref().ok_or("请先打开照片")?;
    let faces = crate::face::detect_faces(base, &detector)?;
    let count = faces.len();
    let mut skipped = Vec::new();
    let mut subjects = Vec::new();
    let manual = !opts.liquify.faces.is_empty();
    let mut used = std::collections::BTreeSet::new();
    let largest = faces
        .iter()
        .map(|f| f.bbox[2] * f.bbox[3])
        .fold(0., f32::max);
    for (id, face) in faces.iter().enumerate() {
        let [u, v, w, h] = face.bbox;
        if session.excluded_people.iter().any(|&bbox| {
            FaceEdit {
                bbox,
                ..Default::default()
            }
            .matches(face.bbox)
        }) {
            skipped.push(format!("检测框 {} 已由你排除", id + 1));
            continue;
        }
        // A tiny person at the frame edge is often a spectator, especially
        // in sports photography. An explicit selection always takes priority.
        if !manual
            && (w * h < largest * 0.12
                || (count > 1
                    && w * h < largest * 0.72
                    && (u < 0.015 || v < 0.015 || u + w > 0.985 || v + h > 0.985)))
        {
            skipped.push(format!("检测框 {} 位于边缘或远景，需手动选择", id + 1));
            continue;
        }
        let index =
            if manual {
                let Some((i, _)) = opts.liquify.faces.iter().enumerate().find(|(i, f)| {
                    f.enabled && !f.paused && !used.contains(i) && f.matches(face.bbox)
                }) else {
                    skipped.push(format!("检测框 {} 未选中或已停用", id + 1));
                    continue;
                };
                i
            } else {
                opts.liquify.faces.len()
            };
        if subjects.len() >= 12 {
            skipped.push("单次最多处理 12 人".into());
            break;
        }
        if crate::people::face_roi(base, face.bbox).is_none() {
            skipped.push(format!("检测框 {} 太小，需手动选择", id + 1));
            continue;
        }
        let landmarks = crate::facemesh::landmarks(base, face.bbox, &mesh)?;
        match Subject::sample(image, face, &landmarks, index) {
            Ok(subject) => {
                // An underexposed, nearly featureless eye area in a crowd
                // often belongs to a distant spectator or an occluded camera.
                if session.preview_edge > 1100
                    && !manual
                    && count > 1
                    && subject.before.eye_detail < 1.25
                    && subject.before.median < 90.
                {
                    skipped.push(format!("检测框 {} 眼部细节不足，请手动选择", id + 1));
                    continue;
                }
                if !manual {
                    opts.liquify.faces.push(FaceEdit {
                        bbox: face.bbox,
                        frame: opts.crop,
                        ..Default::default()
                    });
                }
                used.insert(index);
                subjects.push(subject);
            }
            Err(e) => skipped.push(format!("检测框 {} · {e}", id + 1)),
        }
    }
    // When all larger foreground faces failed, don't silently switch to a
    // small, incidental bystander. An explicit selection takes precedence.
    if session.preview_edge > 1100
        && !manual
        && session.excluded_people.is_empty()
        && subjects.len() == 1
        && count >= 3
        && largest < 0.025
    {
        let selected = opts.liquify.faces[subjects[0].index].bbox;
        let area = selected[2] * selected[3];
        if area < largest * 0.60
            && faces
                .iter()
                .filter(|f| f.bbox[2] * f.bbox[3] > area * 1.25)
                .count()
                >= 2
        {
            subjects.clear();
            skipped.insert(0, "仅远处的较小人物可识别，请手选主角后再试".into());
        }
    }
    if manual && used.is_empty() {
        skipped.push("现有人物未能可靠匹配，请重新选脸".into());
    }
    Ok(Survey {
        count,
        skipped,
        subjects,
    })
}

// Use relative face measurements instead of a fixed "ideal" skin tone.
fn propose(m: &Meter, existing: &FaceEdit, recipe: Recipe) -> Value {
    let v = recipe.intensity as f32 / 100.;
    let (lift, matte, detail, polish) = match recipe.style {
        Style::Natural => (1., 1., 1., 1.),
        Style::Airy => (1.55, 1.12, 0.78, 1.15),
        Style::Editorial => (0.54, 0.72, 1.37, 0.52),
    };
    let low = (m.median - m.shadows).max(0.);
    let hot = (m.highlight - m.median).max(0.);
    let mut fields = json!({});
    let mut add = |key: &str, base: f32, amount: f32| {
        if base.abs() > 0.0001 {
            return;
        }
        let n = (amount * v).round().clamp(0., 65.);
        if n >= 2. {
            fields[key] = json!(n);
        }
    };
    let room = ((241. - m.highlight) / 34.).clamp(0., 1.);
    add(
        "brighten",
        existing.brighten,
        room * lift
            * (if recipe.style == Style::Airy { 8. } else { 0. }
                + ((164. - m.median) * 0.38).clamp(0., 24.)),
    );
    add(
        "shadow",
        existing.shadow,
        lift * ((low - 7.) * 1.05 + m.cheek_gap * 0.28).clamp(0., 44.),
    );
    add(
        "shine",
        existing.shine,
        matte * ((hot - 18.) * 0.78 + (m.highlight - 213.).max(0.) * 0.60).clamp(0., 50.),
    );
    add(
        "redness",
        existing.redness,
        ((m.redness - 7.) * 1.15).clamp(0., 28.),
    );
    add(
        "pore_balance",
        existing.pore_balance,
        polish * ((m.variation - 0.6) * 8.4).clamp(0., 53.),
    );
    add(
        "forehead_lines",
        existing.forehead_lines,
        polish * ((m.forehead - 1.4) * 9.2).clamp(0., 54.),
    );
    if m.eye_detail > 1.3 {
        add(
            "eyes",
            existing.eyes,
            detail * (22. - m.eye_detail * 0.65).clamp(4., 20.),
        );
    }
    fields
}

fn risk(a: &Meter, b: &Meter) -> bool {
    b.clipping > a.clipping + 0.6
        || (a.micro > 1.3 && b.micro < a.micro * 0.72)
        || (a.eye_detail > 2. && b.eye_detail < a.eye_detail * 0.80)
        || b.cheek_gap > a.cheek_gap + 6.
        || (b.median - a.median).abs() > 15.
}

fn benefit(a: &Meter, b: &Meter, style: Style) -> f32 {
    let light = (b.median - a.median).clamp(-4., if style == Style::Airy { 10. } else { 5. });
    let shadow = (b.shadows - a.shadows).clamp(-6., 7.);
    let shine = (a.highlight - b.highlight).clamp(-4., 6.);
    let relief = (a.variation - b.variation).clamp(-1., 1.5);
    let retention = (a.micro - b.micro).max(0.);
    light * (if style == Style::Airy { 0.34 } else { 0.08 })
        + shadow * 0.16
        + shine * 0.13
        + (a.cheek_gap - b.cheek_gap) * 0.12
        + relief * 0.36
        + (b.eye_detail - a.eye_detail).clamp(-2., 2.) * 0.35
        + (a.redness - b.redness) * 0.10
        - retention * (if style == Style::Editorial { 1.2 } else { 0.43 })
        - (b.clipping - a.clipping).max(0.) * 3.
}

struct Candidate {
    edits: BatchOptions,
    image: ImageF,
    assessment: Assessment,
    calls: Vec<Call>,
    score: f32,
    changed: usize,
    bounds: Option<[f32; 4]>,
}

impl Candidate {
    fn turn(&self) -> Turn {
        Turn {
            model: "光屿本机人像".into(),
            transport: "local".into(),
            images: 0,
            actions: self.calls.clone(),
            stats: Some(measure(&self.image)),
            changed_pixels: Some(self.changed),
            changed_bounds_pct: self.bounds,
            adjusted_selection: false,
        }
    }
    fn label(&self) -> String {
        let r = self.assessment.recipe;
        format!(
            "{} · 力度 {} · 已调整 {} 人，未修改脸型和五官比例",
            r.style.label(),
            r.intensity,
            self.calls.len()
        )
    }
}

impl Session<'_> {
    pub fn diagnosis(&self) -> Result<Value, String> {
        if self.only_layer.is_some() {
            return Err("限定图片图层时不能诊断整张照片".into());
        }
        let rendered = self.render(&self.initial)?.ok_or("人像诊断需要照片")?;
        let mut opts = self.initial.clone();
        let state = survey(self, &rendered, &mut opts)?;
        Ok(json!({"detected":state.count,"skipped":state.skipped,
          "faces":state.subjects.iter().map(|s|json!({"index":s.index+1,"readings":s.before})).collect::<Vec<_>>() }))
    }

    /// Only concise numerical observations, never a name, raw landmarks or
    /// biometric embedding. Disallow this optional context in text-only mode.
    pub(super) fn portrait_hint(&self, before: &ImageF, after: Option<&ImageF>) -> Option<String> {
        if self.context.face != Some(true) {
            return None;
        }
        let mut opts = self.initial.clone();
        let state = survey(self, before, &mut opts).ok()?;
        if state.subjects.is_empty() {
            return Some("人脸置信度或可见面积不足，避免自动磨皮和变形。".into());
        }
        let selected = !self.initial.liquify.faces.is_empty();
        let mut text=String::from("本机人像测光，按两颊 0–255 亮度、亮部、两侧差、纹理、眼部细节排列。仅作为观察依据，避免统一肤色亮度。");
        for (id, f) in state.subjects.iter().take(6).enumerate() {
            let vals = |m: &Meter| {
                format!(
                    "[{:.0},{:.0},{:.0},{:.1},{:.1}]",
                    m.median, m.highlight, m.cheek_gap, m.micro, m.eye_detail
                )
            };
            let name = if selected {
                format!("已选人物 #{}", f.index + 1)
            } else {
                format!("观察区 {}（未选人）", id + 1)
            };
            text.push_str(&format!("\n{name} {}", vals(&f.before)));
            if let Some(image) = after {
                let b = f.measure(image);
                text.push_str(&format!(" → {}", vals(&b)));
                if risk(&f.before, &b) {
                    text.push_str(" 请减少过强的人像改动，保护纹理与高光。");
                }
            }
        }
        Some(text)
    }

    fn portrait_variant(
        &self,
        before: &ImageF,
        opts: &BatchOptions,
        survey: &Survey,
        shared: &mut Option<crate::people::TrialFrame<'_>>,
        recipe: Recipe,
    ) -> Result<Option<Candidate>, String> {
        let mut calls = Vec::new();
        let mut faces = Vec::new();
        for subject in &survey.subjects {
            let changes = propose(&subject.before, &opts.liquify.faces[subject.index], recipe);
            if changes.as_object().is_none_or(|o| o.is_empty()) {
                continue;
            }
            calls.push(Call {
                name: "retouch_face".into(),
                arguments: json!({"index":subject.index+1,"params":changes}),
            });
            faces.push((subject, changes));
        }
        let mut skipped = survey.skipped.clone();
        // If one face fails review, restore that face and render the others
        // once more. Never cascade retries through a crowd.
        for pass in 0..2 {
            if calls.is_empty() {
                return Ok(None);
            }
            let mut edits = tools::execute(opts, self.catalog, &calls, false)?;
            if crate::local::segmentation_model().is_some() {
                for (subject, _) in &faces {
                    edits.liquify.faces[subject.index].protect_occlusion = true;
                    if self.preview_edge > 1100 && crate::hands::available() {
                        edits.liquify.faces[subject.index].protect_hands = true;
                    }
                    if self.preview_edge > 1100 && crate::eyewear::available() {
                        edits.liquify.faces[subject.index].protect_glasses = true;
                    }
                }
            }
            let image = if let Some(frame) = shared.as_mut() {
                frame
                    .apply(&edits.liquify.faces)?
                    .ok_or("本机试修没有生效的分人参数")?
            } else {
                self.render(&edits)?.ok_or("本机试修未得到画面")?
            };
            let (changed, bounds) = change_area(before, &image);
            if changed == 0 {
                return Ok(None);
            }
            let mut score = 0.;
            let mut readings = Vec::new();
            let mut unsafe_people = Vec::new();
            for (f, changes) in &faces {
                let after = f.measure(&image);
                if risk(&f.before, &after) {
                    if pass == 1 {
                        return Ok(None);
                    }
                    skipped.push(format!(
                        "人物 {} 回看时高光或细节风险较高，保留原设置",
                        f.index + 1
                    ));
                    unsafe_people.push(f.index);
                    continue;
                }
                score += benefit(&f.before, &after, recipe.style);
                readings.push(Reading {
                    index: f.index + 1,
                    before: f.before.clone(),
                    after,
                    changes: changes.clone(),
                });
            }
            if !unsafe_people.is_empty() {
                faces.retain(|(f, _)| !unsafe_people.contains(&f.index));
                calls.retain(|c| {
                    !unsafe_people.contains(&(c.arguments["index"].as_u64().unwrap() as usize - 1))
                });
                continue;
            }
            let assessment = Assessment {
                recipe,
                detected: survey.count,
                skipped,
                faces: readings,
                suggested: false,
                comparison: None,
                preview_edge: self.preview_edge,
            };
            return Ok(Some(Candidate {
                edits,
                image,
                assessment,
                calls,
                score,
                changed,
                bounds,
            }));
        }
        Ok(None)
    }

    pub fn portrait(&self, recipe: Recipe, cancel: &AtomicBool) -> Result<Outcome, String> {
        self.ranked_portrait(recipe, false, &Preferences::default(), cancel)
    }

    pub fn ranked_portrait(
        &self,
        recipe: Recipe,
        automatic: bool,
        preferences: &Preferences,
        cancel: &AtomicBool,
    ) -> Result<Outcome, String> {
        self.evaluate_portrait(recipe, cancel, Some((automatic, preferences)))
    }
    pub(super) fn portrait_exact(
        &self,
        recipe: Recipe,
        cancel: &AtomicBool,
    ) -> Result<Outcome, String> {
        self.evaluate_portrait(recipe, cancel, None)
    }
    fn evaluate_portrait(
        &self,
        recipe: Recipe,
        cancel: &AtomicBool,
        policy: Option<(bool, &Preferences)>,
    ) -> Result<Outcome, String> {
        if self.only_layer.is_some() {
            return Err("限定图片图层时不能自动精修人像".into());
        }
        if !(1..=100).contains(&recipe.intensity) {
            return Err("人像力度范围为 1 到 100".into());
        }
        let check = || {
            if cancel.load(Ordering::Relaxed) {
                Err("已停止试修")
            } else {
                Ok(())
            }
        };
        check()?;
        let before = self.render(&self.initial)?.ok_or("本机人像试修需要照片")?;
        let mut opts = self.initial.clone();
        let state = survey(self, &before, &mut opts)?;
        if state.subjects.is_empty() {
            return Err(if state.count == 0 {
                "未检测到人脸，保留原有编辑".into()
            } else {
                format!(
                    "未找到可安全调整的目标。{}",
                    state
                        .skipped
                        .iter()
                        .take(2)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" · ")
                )
            });
        }
        // A default development with face-only changes needs no other
        // engine stage. Existing grading, deformation and repair take the
        // normal pipeline, so trial and export order remain identical.
        let mut shape = opts.liquify.clone();
        shape.faces.clear();
        let mut shared = if policy.is_some()
            && shape.is_identity()
            && opts.params == crate::params::Params::default()
        {
            self.base.as_ref().map(crate::people::TrialFrame::new)
        } else {
            None
        };
        let automatic = policy.is_some_and(|s| s.0);
        let styles = if automatic {
            Style::ALL.as_slice()
        } else {
            std::slice::from_ref(&recipe.style)
        };
        let mut variants = Vec::new();
        for &style in styles {
            for intensity in [
                (recipe.intensity as f32 * 0.55).round().max(1.) as u8,
                recipe.intensity,
            ]
            .into_iter()
            .skip(usize::from(policy.is_none()))
            {
                check()?;
                if let Some(candidate) = self.portrait_variant(
                    &before,
                    &opts,
                    &state,
                    &mut shared,
                    Recipe { intensity, style },
                )? {
                    if !variants
                        .iter()
                        .any(|v: &Candidate| v.image.data == candidate.image.data)
                    {
                        variants.push(candidate);
                    }
                }
            }
        }
        check()?;
        let (first, mut second, prefer_first) = if let Some((auto, prefs)) = policy {
            let boxes = state
                .subjects
                .iter()
                .map(|s| opts.liquify.faces[s.index].bbox)
                .collect::<Vec<_>>();
            rank::choose(&before, variants, &boxes, recipe, auto, prefs, cancel)?
        } else {
            (
                None,
                variants
                    .pop()
                    .ok_or("配方在当前照片上没有可见改善或纹理风险偏高")?,
                false,
            )
        };
        check()?;
        second.assessment.suggested = !prefer_first;
        let mut turns = Vec::new();
        let other = first.map(|mut v| {
            v.assessment.suggested = prefer_first;
            turns.push(v.turn());
            Variant {
                summary: v.label(),
                model: "光屿本机人像".into(),
                changes: vec![],
                edits: v.edits,
                image: Some(v.image),
                second: None,
                portrait: Some(v.assessment),
            }
        });
        turns.push(second.turn());
        let assessment = second.assessment.clone();
        let summary = second.label();
        let mut result = Outcome {
            edits: second.edits,
            changes: vec![],
            summary,
            model: "光屿本机人像".into(),
            original: Some(measure(&before)),
            before: Some(before),
            after: Some(second.image),
            turns,
            other,
            warning: assessment.warning(),
            portrait: Some(assessment),
            landscape:None,
        };
        if prefer_first {
            result.select_pass(true);
        }
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_recipe_preserves_manual_values_and_never_changes_identity() {
        let reading = Meter {
            median: 120.,
            shadows: 88.,
            highlight: 212.,
            eye_detail: 6.,
            variation: 7.,
            forehead: 8.,
            redness: 19.,
            ..Default::default()
        };
        let face = FaceEdit {
            brighten: 25.,
            pore_balance: 14.,
            ..Default::default()
        };
        let vals = propose(&reading, &face, Recipe::default());
        for k in [
            "brighten",
            "pore_balance",
            "slim",
            "eye_size",
            "jaw",
            "smile",
            "restore",
            "skin_tone",
        ] {
            assert!(vals.get(k).is_none());
        }
        assert!(
            vals["shadow"].as_f64().unwrap() > 0. && vals["forehead_lines"].as_f64().unwrap() > 0.
        );
        let sunny = Meter {
            median: 196.,
            highlight: 239.,
            ..reading.clone()
        };
        assert!(propose(&sunny, &FaceEdit::default(), Recipe::default())
            .get("brighten")
            .is_none());
    }
    #[test]
    fn quality_guard_checks_texture_shadows_and_clipping() {
        let a = Meter {
            median: 128.,
            micro: 5.,
            clipping: 0.,
            eye_detail: 10.,
            ..Default::default()
        };
        assert!(!risk(&a, &a));
        assert!(risk(
            &a,
            &Meter {
                micro: 2.,
                ..a.clone()
            }
        ));
        assert!(risk(
            &a,
            &Meter {
                clipping: 1.,
                ..a.clone()
            }
        ));
        assert!(risk(
            &a,
            &Meter {
                eye_detail: 3.,
                ..a.clone()
            }
        ));
    }
}

//! Offline scene metering, conservative correction and measured review.
//! Actions use the same typed executor as the interactive assistant and replay.
use super::{change_area, measure, tools, Call, Outcome, Session, Stats, Turn};
use crate::{image::ImageF, lighting::defog, local::Shape, params::Params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    #[default]
    Auto,
    Natural,
    Clear,
    Golden,
    TealOrange,
    Forest,
    BlueHour,
    Mono,
    Dehaze,
}
impl Style {
    pub const ALL: [Style; 8] = [
        Self::Auto,
        Self::Natural,
        Self::Clear,
        Self::Forest,
        Self::Golden,
        Self::BlueHour,
        Self::TealOrange,
        Self::Mono,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Natural => "自然风光",
            Self::Clear => "清透山水",
            Self::Golden => "金色日落",
            Self::TealOrange => "青橙电影",
            Self::Forest => "林间青绿",
            Self::BlueHour => "蓝调夜景",
            Self::Mono => "黑白地貌",
            Self::Dehaze => "一键祛雾",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "自动" => Some(Self::Auto),
            "natural" | "自然" | "自然风光" => Some(Self::Natural),
            "clear" | "清透" | "清透山水" => Some(Self::Clear),
            "golden" | "日落" | "金色日落" => Some(Self::Golden),
            "teal-orange" | "tealorange" | "青橙" | "青橙电影" => Some(Self::TealOrange),
            "forest" | "林间青绿" => Some(Self::Forest),
            "blue-hour" | "蓝调夜景" => Some(Self::BlueHour),
            "mono" | "黑白地貌" => Some(Self::Mono),
            "dehaze" | "defog" | "祛雾" | "去雾" | "一键祛雾" => Some(Self::Dehaze),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub requested: Style,
    pub selected: Style,
    pub intensity: u8,
    pub haze_index: u8,
    pub regions: Vec<String>,
    pub sky_pct: f32,
    pub reviewed: u8,
    pub scene_model: bool,
    pub tone_only: bool,
}
struct Scene {
    stats: Stats,
    air: defog::Meter,
    warm: f32,
    green: f32,
    parts: Vec<(Shape, f32, f32)>,
    model: bool,
}

impl Scene {
    fn new(image: &ImageF, parts: Option<Vec<(Shape, f32, f32)>>) -> Self {
        let mut warm = 0;
        let mut green = 0;
        let work = image.fit_within(420);
        for i in 0..work.n() {
            let [r, g, b] = work.get(i);
            if r > 0.51 && r - b > 0.21 && r - g > 0.038 && g > b {
                warm += 1
            }
            if g - r > 0.018 && g - b > 0.042 {
                green += 1
            }
        }
        Self {
            air: defog::estimate(image),
            stats: measure(image),
            warm: warm as f32 / work.n().max(1) as f32,
            green: green as f32 / work.n().max(1) as f32,
            model: parts.is_some(),
            parts: parts.unwrap_or_default(),
        }
    }
    fn part(&self, shape: Shape) -> f32 {
        self.parts
            .iter()
            .find(|(s, ..)| *s == shape)
            .map(|(_, f, _)| *f)
            .unwrap_or(0.)
    }
    fn choose(&self, style: Style) -> Style {
        if style != Style::Auto {
            return style;
        }
        if self.stats.mean_y < 81. && self.stats.p05 < 48 {
            return Style::BlueHour;
        }
        if self.warm > 0.10 && self.part(Shape::Trees) < 0.26 {
            return Style::Golden;
        }
        if self.air.haze > 0.47 {
            return Style::Clear;
        }
        if self.green > 0.21 || self.part(Shape::Trees) + self.part(Shape::Grass) > 0.35 {
            return Style::Forest;
        }
        if self.part(Shape::Water) + self.part(Shape::Mountain) > 0.29 {
            return Style::Clear;
        }
        Style::Natural
    }
    fn actions(&self, p: &Params, style: Style, amount: u8) -> (Vec<Call>, Vec<String>) {
        let t = amount as f32 / 100.;
        let mut edited = p.clone();
        let mut regions = Vec::new();
        let mut calls = Vec::new();
        if style == Style::Dehaze {
            // This single-purpose option never changes WB, contrast, LUT,
            // selection geometry, face controls or previously drawn strokes.
            let proposed = (amount as f32 * (0.29 + 0.71 * self.air.haze))
                .round()
                .max(1.);
            edited.light_defog = proposed.max(p.light_defog);
        } else {
            let haze = self.air.haze;
            let stats = &self.stats;
            let night = style == Style::BlueHour;
            let span = stats.p95.saturating_sub(stats.p05) as f32;
            let high =
                ((stats.p95 as f32 - 191.) * 0.34 + stats.highlights_pct * 1.25).clamp(0., 33.);
            let shadow = ((68. - stats.p05 as f32) * 0.31).clamp(0., 18.);
            let add = |old: f32, v: f32| (old + v * t).clamp(-100., 100.);
            if p.light_dehaze == 0. && p.light_defog == 0. && haze > 0.14 {
                let cap = match style {
                    Style::Clear => 83.,
                    Style::BlueHour => 14.,
                    Style::Golden => 28.,
                    Style::Mono => 55.,
                    _ => 41.,
                };
                edited.light_defog = (cap * haze * t).round();
            }
            let shift = if night {
                (76. - stats.mean_y) * 0.22
            } else {
                (122. - stats.mean_y) * 0.125
            };
            edited.exposure_c = add(
                p.exposure_c,
                shift.clamp(-10., if stats.highlights_pct > 3. { 1. } else { 11. }),
            );
            edited.highlight_c = add(p.highlight_c, -high);
            edited.shadow_c = add(p.shadow_c, if night { 0.47 * shadow } else { shadow });
            edited.contrast_c = add(p.contrast_c, ((196. - span) * 0.066).clamp(-4., 11.));
            let contrast = match style {
                Style::Clear => 13.,
                Style::Mono => 15.,
                Style::BlueHour => 3.,
                _ => 7.,
            };
            edited.light_clarity = add(p.light_clarity, contrast + 5. * self.air.flat);
            let sat = match style {
                Style::Natural => 6.,
                Style::Forest => 4.,
                Style::Golden => 9.,
                Style::BlueHour => 6.,
                Style::Mono => 0.,
                _ => 8.,
            };
            edited.natural_saturation_c = add(p.natural_saturation_c, sat);
            match style {
                Style::Golden => {
                    edited.sewn_c = add(p.sewn_c, if self.warm > 0.32 { 6. } else { 16. });
                    warm_highlights(&mut edited, 39., 13. * t);
                }
                Style::TealOrange => {
                    cool_shadows(&mut edited, 193., 14. * t);
                    warm_highlights(&mut edited, 33., 14. * t);
                }
                Style::BlueHour => {
                    edited.sewn_c = add(p.sewn_c, -6.);
                    cool_shadows(&mut edited, 222., 11. * t);
                    edited.light_clarity = add(p.light_clarity, 4.);
                }
                Style::Clear => {
                    edited.md_blue = add(p.md_blue, -6.);
                }
                Style::Forest => {
                    edited.bhd_green = add(p.bhd_green, 6.);
                    edited.md_green = add(p.md_green, 7.);
                    edited.bhd_yellow = add(p.bhd_yellow, -5.);
                }
                Style::Mono => {
                    edited.saturation_c = p.saturation_c + (-100. - p.saturation_c) * t;
                    edited.contrast_c = add(p.contrast_c, 12.);
                }
                _ => {}
            }
            let mut ranked = self.parts.clone();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (shape, fraction, light) in ranked {
                if calls.len() >= 3 || p.local_layers.len() + calls.len() >= 64 {
                    break;
                }
                if p.local_layers.iter().any(|l| l.shape == shape) {
                    continue;
                }
                let (name, exposure, detail, vibrance) = match shape {
                    Shape::Sky if light > 0.48 => (
                        "天空",
                        -(light - 0.46) * 18.,
                        -11.,
                        if style == Style::Mono { 0. } else { 4. },
                    ),
                    Shape::Water if light > 0.11 => ("水面", 0., 5., 6.),
                    Shape::Mountain => ("山体", if light < 0.31 { 5. } else { 0. }, 11., 2.),
                    Shape::Trees | Shape::Grass if style == Style::Forest || light < 0.31 => (
                        if shape == Shape::Trees {
                            "林木"
                        } else {
                            "草地"
                        },
                        if light < 0.36 { 7. } else { 1. },
                        4.,
                        if self.green > 0.35 { -3. } else { 3. },
                    ),
                    Shape::Building if night || light < 0.31 => ("建筑", 4., 4., 0.),
                    _ => continue,
                };
                let scaled = |v: f32| (v * t * 10.).round() / 10.;
                let mut params = json!({"exposure":scaled(exposure),"edge_feather":4});
                if shape == Shape::Sky {
                    params["highlights"] = json!(scaled(detail))
                } else {
                    params["contrast"] = json!(scaled(detail))
                }
                if style != Style::Mono {
                    params["saturation"] = json!(scaled(vibrance));
                }
                if scaled(detail) == 0. && scaled(exposure) == 0. {
                    continue;
                }
                calls.push(Call {
                    name: "grade_region".into(),
                    arguments: json!({"shape":shape,"params":params}),
                });
                regions.push(format!("{name} {:.0}%", fraction * 100.));
            }
        }
        let mut params = json!({});
        for change in tools::changes(p, &edited) {
            params[&change.name] = json!(change.after);
        }
        if params.as_object().is_some_and(|m| !m.is_empty()) {
            calls.insert(
                0,
                Call {
                    name: "adjust_photo".into(),
                    arguments: json!({"params":params}),
                },
            );
        }
        (calls, regions)
    }
}
fn cool_shadows(p: &mut Params, h: f32, s: f32) {
    if p.cg_shadows_s == 0. {
        p.cg_shadows_h = h;
        p.cg_shadows_s = s;
    }
}
fn warm_highlights(p: &mut Params, h: f32, s: f32) {
    if p.cg_highlights_s == 0. {
        p.cg_highlights_h = h;
        p.cg_highlights_s = s;
    }
}
fn risk(orig: &Stats, new: &Stats, style: Style) -> bool {
    let dark_limit = if style == Style::Dehaze { 1.1 } else { 0.6 };
    new.shadows_pct > orig.shadows_pct + dark_limit
        || new.highlights_pct > orig.highlights_pct + 0.8
        || new.clipped_channels_pct > orig.clipped_channels_pct + 1.4
        || (new.mean_y - orig.mean_y).abs() > if style == Style::Dehaze { 42. } else { 33. }
}

impl Session<'_> {
    pub fn landscape_trial(
        &self,
        requested: Style,
        amount: u8,
        regions: bool,
        cancel: &AtomicBool,
    ) -> Result<Outcome, String> {
        if self.only_layer.is_some() {
            return Err("限定图层时不能使用全图风光试修".into());
        }
        if !(1..=100).contains(&amount) {
            return Err("力度应为 1 到 100".into());
        }
        let check = || {
            if cancel.load(Ordering::Relaxed) {
                Err("风光试修已停止")
            } else {
                Ok(())
            }
        };
        check()?;
        let before = self.render(&self.initial)?.ok_or("风光试修需要照片")?;
        check()?;
        let model = regions && requested != Style::Dehaze;
        let (parts, mut warning) = if model {
            if crate::local::scene_model().is_some() {
                match crate::local::survey_scene(&before) {
                    Ok(v) => (Some(v), String::new()),
                    Err(_) => (None, "场景模型不可用，已仅试修全局光色。".to_owned()),
                }
            } else {
                (None, "未安装场景分区模型，使用全局光色。".to_owned())
            }
        } else {
            (None, String::new())
        };
        let scene = Scene::new(&before, parts);
        let style = scene.choose(requested);
        let name = if style == Style::Dehaze {
            "光屿本机祛雾"
        } else {
            "光屿本机风光"
        };
        for (i, factor) in [1., 0.65, 0.36, 0.17, 0.42].into_iter().enumerate() {
            check()?;
            let current = ((amount as f32 * factor).round() as u8).max(1);
            let tone_only = i == 4;
            if tone_only && style == Style::Dehaze {
                break;
            }
            let (mut actions, selected) = if tone_only {
                // Saturated sunsets and silhouettes can fail the colour pass
                // even at low intensity. Do not force a destructive colour edit.
                let mut p = self.initial.params.clone();
                let t = current as f32 * 0.01;
                p.highlight_c = (p.highlight_c - t * 22.).max(-100.);
                p.shadow_c = (p.shadow_c + t * 12.).min(100.);
                p.contrast_c = (p.contrast_c - t * 8.).max(-100.);
                let mut values = json!({});
                for edit in tools::changes(&self.initial.params, &p) {
                    values[&edit.name] = json!(edit.after);
                }
                if values.as_object().is_none_or(|a| a.is_empty()) {
                    break;
                }
                (
                    vec![Call {
                        name: "adjust_photo".into(),
                        arguments: json!({"params":values}),
                    }],
                    vec![],
                )
            } else {
                scene.actions(&self.initial.params, style, current)
            };
            if actions.is_empty() {
                return Err(
                    "已达到建议力度，保留现有照片。可在「色彩 → 智能祛雾」手动调整。".into(),
                );
            }
            let report = Report {
                requested,
                selected: if tone_only { Style::Natural } else { style },
                tone_only,
                intensity: current,
                haze_index: (scene.air.haze * 100.).round() as u8,
                regions: selected,
                sky_pct: (scene.part(Shape::Sky) * 1000.).round() / 10.,
                reviewed: (i + 1) as u8,
                scene_model: scene.model,
            };
            let summary = format!(
                "{} · 力度 {} · 雾感指数 {}{}{}",
                if tone_only {
                    "仅平衡明暗"
                } else {
                    style.label()
                },
                current,
                report.haze_index,
                if report.regions.is_empty() {
                    ""
                } else {
                    " · "
                },
                report.regions.join("、")
            );
            actions[0].arguments["summary"] = json!(&summary);
            let mut edits = tools::execute_pass(
                &self.initial,
                self.catalog,
                &actions,
                false,
                self.initial.params.local_layers.len(),
            )?;
            edits.freeze_light()?;
            let after = self.render(&edits)?.ok_or("未得到试修预览")?;
            check()?;
            let stats = measure(&after);
            let (n, bounds) = change_area(&before, &after);
            if n == 0 {
                if i == 0 {
                    return Err("没有可见变化，保留现有照片".into());
                }
                continue;
            }
            if risk(&scene.stats, &stats, style) {
                continue;
            }
            if tone_only {
                warning.push_str("风格调色会增加高光或暗部损失，当前仅提供明暗平衡备选。");
            } else if i > 0 {
                warning.push_str("为控制高光、阴影或明度变化，已降低力度。");
            }
            if self.context.face == Some(true) {
                warning.push_str("画面含人物，请留意脸部明暗与肤色。");
            }
            let turn = Turn {
                model: name.into(),
                transport: "offline".into(),
                images: 0,
                actions,
                stats: Some(stats),
                changed_pixels: Some(n),
                adjusted_selection: false,
                changed_bounds_pct: bounds,
            };
            let changes = tools::changes(&self.initial.params, &edits.params);
            return Ok(Outcome {
                edits,
                changes,
                summary,
                model: name.into(),
                original: Some(scene.stats),
                before: Some(before),
                after: Some(after),
                turns: vec![turn],
                other: None,
                warning,
                portrait: None,
                landscape: Some(report),
            });
        }
        Err("试修会造成明显亮度损失或裁切，已保留原图。请降低力度。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{batch::BatchOptions, pack::Catalog};
    fn view() -> ImageF {
        let mut image = ImageF::new(151, 88);
        for i in 0..image.n() {
            let v = (i % 151) as f32 / 290.;
            image.set(i, [v + 0.18, v + 0.3, v + 0.25]);
        }
        image
    }
    #[test]
    fn scene_meter_adapts_and_uses_only_present_regions() {
        let scene = Scene::new(
            &view(),
            Some(vec![
                (Shape::Mountain, 0.31, 0.27),
                (Shape::Sky, 0.29, 0.72),
            ]),
        );
        let p = Params::default();
        let (actions, parts) = scene.actions(&p, Style::Clear, 80);
        assert_eq!(parts.len(), 2);
        let o = tools::execute(
            &BatchOptions::default(),
            &Catalog::default(),
            &actions,
            false,
        )
        .unwrap();
        assert_eq!(o.params.local_layers.len(), 2);
        assert!(o.params.local_layers[0].contrast > 0.);
        let (_, parts) = scene.actions(&o.params, Style::Clear, 80);
        assert!(parts.is_empty());
        let dark = ImageF::from_vec(50, 20, vec![0.15; 3000]);
        assert_eq!(Scene::new(&dark, None).choose(Style::Auto), Style::BlueHour);
    }
    #[test]
    fn all_offline_styles_replay_and_preserve_unrelated_controls() {
        let img = view();
        let mut o = BatchOptions::default();
        o.params.set_f32("guided_filter_v", 0.);
        o.params.sx_red = 7.;
        o.params.cube_intensity = 37.;
        let catalog = Catalog::default();
        let ses = Session::prepare(o, Some(&img), &catalog).unwrap();
        for style in Style::ALL.into_iter().chain([Style::Dehaze]) {
            let trial = ses
                .landscape_trial(style, 67, false, &false.into())
                .unwrap();
            assert_eq!(trial.edits.params.sx_red, 7.);
            assert_eq!(trial.edits.params.cube_intensity, 37.);
            assert!(!trial.turns[0].actions.is_empty());
            let rec = trial.report();
            let replayed = ses
                .replay(&[json!({"content":rec["turns"][0]["actions"].to_string()})])
                .unwrap();
            assert_eq!(trial.after.unwrap().data, replayed.after.unwrap().data);
            assert_eq!(trial.edits.params, replayed.edits.params);
            if style == Style::TealOrange {
                assert_eq!(trial.edits.params.cg_shadows_h, 193.)
            }
            if style == Style::Dehaze {
                assert_eq!(trial.changes.len(), 1);
                assert_eq!(trial.changes[0].name, "light_defog");
            }
        }
        assert!(ses
            .landscape_trial(Style::Auto, 0, false, &false.into())
            .is_err());
        assert!(ses
            .landscape_trial(Style::Clear, 80, false, &true.into())
            .is_err());
    }
}

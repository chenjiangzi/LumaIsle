//! LumaIsle portrait recipes. Values not listed in a preset are preserved.

use std::{collections::BTreeMap, sync::OnceLock};

use serde::{Deserialize, Serialize};

use crate::params::Params;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    /// Slider key and absolute value.
    pub params: BTreeMap<String, f32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub alias: String,
    /// Semantic regions are evaluated against the destination frame, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<crate::local::LocalLayer>,
}

const PORTRAIT_JSON: &str = include_str!("../assets/presets/portrait.json");
const PORTRAIT_STUDY_JSON: &str = include_str!("../assets/presets/portrait-study.json");

/// Portrait looks, in gallery order.
pub fn portrait() -> &'static [Preset] {
    static PRESETS: OnceLock<Vec<Preset>> = OnceLock::new();
    PRESETS.get_or_init(|| {
        let mut presets: Vec<Preset> = serde_json::from_str(PORTRAIT_JSON)
            .expect("assets/presets/portrait.json is valid JSON");
        let study: Vec<Preset> = serde_json::from_str(PORTRAIT_STUDY_JSON)
            .expect("assets/presets/portrait-study.json is valid JSON");
        debug_assert_eq!(study.len(), 55);
        presets.extend(study);
        presets
    })
}

impl Preset {
    pub fn matches(&self, key: &str) -> bool {
        self.id == key || self.name == key || !self.alias.is_empty() && self.alias == key
    }
    pub fn group(&self) -> &str {
        self.name.split_once(" · ").map_or("经典", |s| s.0)
    }
    pub fn short_name(&self) -> &str {
        self.name.split_once(" · ").map_or(&self.name, |s| s.1)
    }
    pub fn append_regions(&self, p: &mut Params, t: f32) -> Result<(), String> {
        if self.regions.is_empty() || t == 0. {
            return Ok(());
        }
        let mut layers = self.regions.clone();
        for l in &mut layers {
            if l.action != crate::local::Action::Grade
                || l.backdrop.is_some()
                || l.preview_mask
                || !l.strokes.is_empty()
            {
                return Err("内置预设只接受局部调色".into());
            }
            l.opacity *= t;
        }
        if !p.local_layers.ends_with(&layers) {
            if p.local_layers.len() + layers.len() > 64 {
                return Err("局部蒙版超过 64 个，未应用任何更改".into());
            }
            p.local_layers.extend(layers);
        }
        Ok(())
    }
}
impl Params {
    pub fn apply_preset(&mut self, preset: &Preset) -> Result<(), String> {
        self.apply_preset_amount(preset, 100.)
    }
    pub fn apply_preset_amount(&mut self, preset: &Preset, amount: f32) -> Result<(), String> {
        if !amount.is_finite() || !(0.0..=100.).contains(&amount) {
            return Err("预设强度范围为 0 至 100".into());
        }
        let t = amount / 100.;
        if t == 0. {
            return Ok(());
        }
        let mut p = self.clone();
        #[cfg(feature = "ai")]
        if preset.params.keys().any(|k| k.starts_with("cg_")) {
            crate::ai::tools::flatten_grade(&mut p)?;
        }
        for (key, &value) in &preset.params {
            let old = crate::spec::current(&p, key);
            let fixed = key.ends_with("_h")
                || key.ends_with("_choice")
                || key.ends_with("_threshold")
                || key.ends_with("_radius")
                || crate::spec::choices(key).is_some();
            let value = if fixed || t == 1. {
                value
            } else {
                old + (value - old) * t
            };
            if !p.set_f32(key, value) {
                return Err(format!("预设字段无效 {key}"));
            }
        }
        preset.append_regions(&mut p, t)?;
        *self = p;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portrait_presets_change_only_the_listed_sliders() {
        let all = portrait();
        assert_eq!(all.len(), 69);
        assert_eq!(
            all.iter().filter(|p| p.id.starts_with("study-")).count(),
            55
        );
        let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            &names[..6],
            ["特写", "近景", "清纯", "纯欲", "通用", "奶油肌"]
        );
        let mut params = Params {
            exposure_c: 5.0,
            ..Default::default()
        };
        let chosen = all.iter().find(|p| p.name == "特写").unwrap();
        params.apply_preset(chosen).unwrap();
        assert_eq!(params.basic().exposure, 6.0);
        assert_eq!(
            params.other["High_frequency_abrasion"],
            serde_json::json!(14.0)
        );
        assert_eq!(params.other["whitening_eyes"], serde_json::json!(0.0));
        params.apply_preset(&all[3]).unwrap();
        assert_eq!(
            (
                params.basic().brightness,
                params.basic().contrast,
                params.basic().shadows
            ),
            (6.0, -9.0, 14.0)
        );
        assert_eq!(
            params.other["Low_frequency_abrasion"],
            serde_json::json!(28.0)
        );
    }

    #[test]
    fn study_presets_are_bundled_and_have_unique_ids() {
        let all = portrait();
        let study: Vec<&Preset> = all.iter().filter(|p| p.id.starts_with("study-")).collect();
        assert_eq!(study.len(), 55);
        assert!(study
            .iter()
            .all(|p| !p.name.is_empty() && !p.params.is_empty()));
        for preset in study {
            let mut params = Params::default();
            params
                .apply_preset(preset)
                .expect("bundled study preset applies");
        }
        let ids: std::collections::BTreeSet<&str> = all.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids.len(), all.len());
    }

    #[test]
    fn study_regions_are_ordered_adaptive_and_atomic() {
        let styles = &portrait()[14..];
        assert_eq!(styles.iter().filter(|p| !p.regions.is_empty()).count(), 45);
        assert_eq!(styles.iter().map(|p| p.regions.len()).sum::<usize>(), 86);
        let s = &styles[33];
        assert!(s.matches("星海Photo · 星海 · 赛博蓝红"));
        let mut p = Params::default();
        p.local_layers.push(Default::default());
        let base = p.clone();
        p.apply_preset_amount(s, 0.).unwrap();
        assert_eq!(base, p);
        p.apply_preset_amount(s, 50.).unwrap();
        assert_eq!(p.local_layers.len(), 3);
        assert_eq!(p.local_layers[1].opacity, 50.);
        assert!(p.local_layers[2].invert);
        assert_eq!(p.cg_shadows_h, 190.);
        p.apply_preset_amount(s, 50.).unwrap();
        assert_eq!(p.local_layers.len(), 3);
        p.local_layers.resize(63, Default::default());
        let old = p.clone();
        assert!(p.apply_preset(s).is_err());
        assert_eq!(p, old);
    }

    #[test]
    fn a_preset_leaves_sliders_it_does_not_mention_alone() {
        let mut params = Params::default();
        params
            .other
            .insert("stray_hairs".into(), serde_json::json!(70));
        let small = Preset {
            id: "x".into(),
            name: "只调曝光".into(),
            alias: String::new(),
            regions: vec![],
            params: [("exposure_c".to_string(), 1.5)].into_iter().collect(),
        };
        params.apply_preset(&small).unwrap();
        assert_eq!(params.basic().exposure, 1.5);
        assert_eq!(params.other["stray_hairs"], serde_json::json!(70));
    }
}

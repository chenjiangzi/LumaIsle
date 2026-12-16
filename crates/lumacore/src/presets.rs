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
}

const PORTRAIT_JSON: &str = include_str!("../assets/presets/portrait.json");

/// Portrait looks, in gallery order.
pub fn portrait() -> &'static [Preset] {
    static PRESETS: OnceLock<Vec<Preset>> = OnceLock::new();
    PRESETS.get_or_init(|| serde_json::from_str(PORTRAIT_JSON).expect("assets/presets/portrait.json is valid JSON"))
}

impl Params {
    /// Apply only the sliders declared in this preset.
    pub fn apply_preset(&mut self, preset: &Preset) -> Result<(), String> {
        let mut map = self.to_map();
        for (name, value) in &preset.params {
            map.insert(name.clone(), serde_json::json!(*value));
        }
        *self = serde_json::from_value(serde_json::Value::Object(map.into_iter().collect())).map_err(|e| format!("预设 {}：{e}", preset.name))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portrait_presets_change_only_the_listed_sliders() {
        let all = portrait();
        assert_eq!(all.len(), 14);
        let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(&names[..6], ["特写", "近景", "清纯", "纯欲", "通用", "奶油肌"]);
        let mut params = Params { exposure_c: 5.0, ..Default::default() };
        let chosen = all.iter().find(|p| p.name == "特写").unwrap();
        params.apply_preset(chosen).unwrap();
        assert_eq!(params.basic().exposure, 6.0);
        assert_eq!(params.other["High_frequency_abrasion"], serde_json::json!(14.0));
        assert_eq!(params.other["whitening_eyes"], serde_json::json!(0.0));
        params.apply_preset(&all[3]).unwrap();
        assert_eq!((params.basic().brightness, params.basic().contrast, params.basic().shadows), (6.0, -9.0, 14.0));
        assert_eq!(params.other["Low_frequency_abrasion"], serde_json::json!(28.0));
    }

    #[test]
    fn a_preset_leaves_sliders_it_does_not_mention_alone() {
        let mut params = Params::default();
        params.other.insert("stray_hairs".into(), serde_json::json!(70));
        let small = Preset { id: "x".into(), name: "只调曝光".into(), params: [("exposure_c".to_string(), 1.5)].into_iter().collect() };
        params.apply_preset(&small).unwrap();
        assert_eq!(params.basic().exposure, 1.5);
        assert_eq!(params.other["stray_hairs"], serde_json::json!(70));
    }
}

//! User-saved presets for「人像预设 → 我的」and the「保存预设」action.
//!
//! Stored atomically in `%APPDATA%\lumaisle\user-presets.json`. Also supports importing/exporting
//! standalone preset JSON files (both Rust `Params` format and legacy slider-id JSON format).

use std::path::{Path, PathBuf};

use lumacore::params::Params;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct UserPreset {
    pub id: String,
    pub name: String,
    pub params: Params,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidecar:Option<lumacore::xmp::Edit>,
    // Keep catalogue metadata such as the original category and source when
    // saving a different preset. Only the fields above can affect rendering.
    #[serde(flatten)]
    labels: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserPresetStore {
    pub version: u32,
    pub presets: Vec<UserPreset>,
}

pub fn default_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("lumaisle").join("user-presets.json"))
}

impl UserPresetStore {
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.try_exists().map_err(|e|format!("无法读取预设库，{e}"))? {
            return Ok(Self { version: 1, presets: Vec::new() });
        }
        let text = std::fs::read_to_string(path).map_err(|e| format!("读取用户预设失败：{e}"))?;
        let val: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("用户预设格式错误：{e}"))?;
        let version = val.get("version").and_then(Value::as_u64).unwrap_or(1).max(1) as u32;
        let entries = val.get("presets").and_then(Value::as_array).ok_or("缺少预设列表")?;
        let mut presets = Vec::with_capacity(entries.len());
        let mut ids = std::collections::HashSet::new();
        for item in entries {
            let id = item.get("id").and_then(Value::as_str)
                .filter(|id| !id.is_empty() && ids.insert(*id)).ok_or("预设编号缺失或重复")?;
            let name = item.get("name").and_then(Value::as_str).unwrap_or("自定义预设").to_string();
            let params = match item.get("params") {
                Some(pv) => serde_json::from_value(pv.clone()).map_err(|e| format!("用户预设参数错误：{e}"))?,
                None => Params::default(),
            };
            let sidecar = item.get("sidecar").filter(|v| !v.is_null())
                .map(|v| serde_json::from_value(v.clone())).transpose()
                .map_err(|e|format!("XMP 预设格式错误，{e}"))?;
            let labels = item.as_object().into_iter().flatten()
                .filter(|(key, _)| !matches!(key.as_str(), "id" | "name" | "params" | "sidecar"))
                .map(|(key, value)| (key.clone(), value.clone())).collect();
            presets.push(UserPreset { id: id.to_owned(), name, params, sidecar, labels });
        }
        Ok(Self { version, presets })
    }

    /// A second running version may share this library. Avoid silently
    /// replacing a changed or unreadable file with the current window's list.
    pub fn save_if_current(&self, path: &Path, previous: &Self) -> Result<(), String> {
        if &Self::load(path)? != previous {
            return Err("磁盘上的预设库已更改。请重新打开光屿后再保存。".into());
        }
        self.save(path)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::json!({
            "version": self.version.max(1),
            "presets": self.presets,
        });
        let text = serde_json::to_string_pretty(&json).map_err(|e| format!("序列化预设失败：{e}"))?;
        crate::export::write_atomic(path, text.as_bytes())
    }

    pub fn add(&mut self, name: String, params: Params) -> &UserPreset {
        let clean = name.trim();
        let final_name = if clean.is_empty() {
            format!("自定义预设 {}", self.presets.len() + 1)
        } else {
            clean.to_string()
        };
        let mut idx = self.presets.len() + 1;
        let id = loop {
            let candidate = format!("user-{idx}");
            if !self.presets.iter().any(|p| p.id == candidate) {
                break candidate;
            }
            idx += 1;
        };
        self.presets.push(UserPreset {
            id, name: final_name, params, sidecar: None, labels: Default::default(),
        });
        self.presets.last().expect("just pushed")
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.presets.len();
        self.presets.retain(|p| p.id != id);
        self.presets.len() != before
    }
}

/// Parses either a `UserPreset` JSON, a full `Project` JSON, a bare `Params` JSON, or a
/// legacy slider-id JSON map (e.g. `{"1c": "10", "135": "80"}`) into `(name, Params)`.
pub fn parse_preset_json(text: &str, fallback_name: &str) -> Result<(String, Params), String> {
    let mut val: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("不是有效的 JSON：{e}"))?;
    let Some(obj) = val.as_object_mut() else {
        return Err("预设 JSON 必须是对象".into());
    };
    if let Some(params_val) = obj.get("params") {
        let params: Params = serde_json::from_value(params_val.clone()).map_err(|e| format!("解析参数失败：{e}"))?;
        let name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_name)
            .to_string();
        return Ok((name, params));
    }
    // Normalize only the legacy slider fields. Preserve layers, curves and other
    // structured values, even when both formats are present in one preset.
    let mut aliases = Vec::new();
    for (key, value) in obj.iter_mut() {
        let Some(name) = crate::panel::slider_suffix_to_param(key) else { continue };
        if let Some(num) = value.as_str().and_then(|s| s.parse().ok()).and_then(serde_json::Number::from_f64) {
            *value = serde_json::Value::Number(num);
        }
        if name != key {
            aliases.push((key.clone(), name));
        }
    }
    for (key, name) in aliases {
        if let Some(value) = obj.remove(&key).filter(|v| v.is_number()) {
            // Params also accepts the original Rust spelling of the temperature key.
            if name == "sewen_c" && obj.contains_key("sewn_c") { continue; }
            obj.entry(name).or_insert(value);
        }
    }
    let params: Params = serde_json::from_value(val).map_err(|e| format!("解析参数表失败：{e}"))?;
    Ok((fallback_name.to_string(), params))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_numeric_strings_preserve_native_layers_and_prefer_explicit_keys() {
        let (_, simple) = parse_preset_json(r#"{"detail_sharp_amount":"80"}"#, "旧版").unwrap();
        assert_eq!(simple.detail_sharp_amount, 80.);
        let (_, mixed) = parse_preset_json(r#"{
            "detail_sharp_amount":"80", "1c":"12", "25":"30", "sewn_c":9,
            "local_layers":[{"shape":"brush","exposure":20}]
        }"#, "混合").unwrap();
        assert_eq!(mixed.local_layers.len(), 1);
        assert_eq!(mixed.detail_sharp_amount, 80.);
        assert_eq!(mixed.sewn_c, 9.);
        let (_, canonical) = parse_preset_json(r#"{"1c":"12","sewen_c":7}"#, "色温").unwrap();
        assert_eq!(canonical.sewn_c, 7.);
        assert_eq!(mixed.get_f32("whilening_skin_value"), 30.);
        assert!(!mixed.other.contains_key("25"));
    }

    #[test]
    fn do_not_overwrite_other_windows_or_damaged_preset_files() {
        let dir = std::env::temp_dir().join(format!("lumaisle-preset-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("presets.json");
        let original = UserPresetStore::load(&file).unwrap();
        let mut newer = original.clone();
        newer.add("新窗口的修改".into(), Params::default());
        newer.save_if_current(&file, &original).unwrap();
        assert!(original.save_if_current(&file, &original).is_err());
        assert_eq!(UserPresetStore::load(&file).unwrap(), newer);
        for bad in ["{", "{}", r#"{"presets":[{"id":"a"},{"id":"a"}]}"#] {
            std::fs::write(&file, bad).unwrap();
            assert!(newer.save_if_current(&file, &original).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), bad);
        }
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn editing_another_preset_preserves_catalogue_information() {
        let dir = std::env::temp_dir().join(format!("lumaisle-catalogue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("user-presets.json");
        let source = serde_json::json!({"version": 2, "presets": [{
            "id": "one", "name": "午后", "category": "人像", "source": "练习册",
            "params": {"exposure_c": 6}
        }]});
        std::fs::write(&file, source.to_string()).unwrap();
        let mut store = UserPresetStore::load(&file).unwrap();
        let other = store.add("新建".into(), Params::default()).id.clone();
        store.save(&file).unwrap();
        let mut back = UserPresetStore::load(&file).unwrap();
        assert!(back.remove(&other));
        back.save(&file).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["version"], source["version"]);
        for field in ["id", "name", "category", "source"] {
            assert_eq!(saved["presets"][0][field], source["presets"][0][field]);
        }
        assert_eq!(back.presets[0].params.exposure_c, 6.);
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn user_preset_store_round_trips_and_imports_452_slider_json() {
        let dir = std::env::temp_dir().join(format!("lumaisle-user-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("user-presets.json");

        let mut store = UserPresetStore::load(&file).expect("empty load");
        assert!(store.presets.is_empty());

        let mut params = Params::default();
        params.exposure_c = 22.0;
        params.set_f32("whilening_skin_value", 35.0);
        let id = store.add("清透棚拍".into(), params.clone()).id.clone();
        store.save(&file).expect("save");

        let back = UserPresetStore::load(&file).expect("reload");
        assert_eq!(back.presets.len(), 1);
        assert_eq!(back.presets[0].name, "清透棚拍");
        assert_eq!(back.presets[0].params.exposure_c, 22.0);
        assert_eq!(back.presets[0].params.get_f32("whilening_skin_value"), 35.0);

        // legacy slider-id JSON import (as produced by bcys_saksjde.js)
        let (name, imported) = parse_preset_json(r#"{"1c": "15", "135": "80", "25": "30"}"#, "导入预设").expect("452 json");
        assert_eq!(name, "导入预设");
        assert_eq!(imported.sewn_c, 15.0);
        assert_eq!(imported.get_f32("High_low_sliderA_value"), 80.0);
        assert_eq!(imported.get_f32("whilening_skin_value"), 30.0);

        let mut mut_store = back;
        assert!(mut_store.remove(&id));
        assert!(mut_store.presets.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

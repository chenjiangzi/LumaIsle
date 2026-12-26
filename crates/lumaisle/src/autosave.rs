//! Debounced session autosave.
//!
//! Only the light recipe is written: paths, parameters, crop, liquify strokes and anchors.
//! **No pixels are ever written.** The file is produced through a same-directory `.tmp` plus an
//! atomic rename, so an interrupted write never leaves a truncated session behind.
//!
//! The default location is `%APPDATA%\lumaisle\autosave\session.json`. Tests always pass an explicit
//! path so the real user profile is never touched.

use std::path::{Path, PathBuf};

use lumacore::{crop::Crop, framepick::FramepickPhotoMeta, liquify::Liquify, params::Params, reshape::Anchors};
use serde_json::Value;

/// One photo's recipe, without any pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionPhoto {
    pub path: PathBuf,
    pub params: Params,
    pub edit_versions: Vec<lumacore::project::EditVersion>,
    pub raw:lumacore::raw::Settings,
    pub crop: Crop,
    pub liquify: Liquify,
    pub anchors: Option<Anchors>,
    pub cube_name: String,
    pub rating: u8,
    pub variant:u32,
    pub metadata:lumacore::xmp::Metadata,
    pub color_tag: Option<String>,
    pub framepick: Option<FramepickPhotoMeta>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub photos: Vec<SessionPhoto>,
}

/// `%APPDATA%\lumaisle\autosave\session.json`, or `None` when the variable is not set.
pub fn default_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("lumaisle").join("autosave").join("session.json"))
}

impl Session {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "version": 1,
            "photos": self.photos.iter().map(|p| serde_json::json!({
                "path": p.path.to_string_lossy(),
                "edit_versions":p.edit_versions, "raw":p.raw, "params": p.params, "crop": p.crop, "liquify": p.liquify,
                "anchors": p.anchors, "cube_name": p.cube_name,
                "metadata":p.metadata,"variant":p.variant,"rating": p.rating, "color_tag": p.color_tag,
                "framepick": p.framepick,
            })).collect::<Vec<_>>(),
        })
    }

    pub fn from_json(value: &Value) -> Result<Session, String> {
        let list = value.get("photos").and_then(Value::as_array).ok_or("会话文件缺少 photos 数组")?;
        macro_rules! field {
            ($item:expr, $key:literal) => {
                match $item.get($key) {
                    None | Some(Value::Null) => Default::default(),
                    Some(v) => serde_json::from_value(v.clone()).map_err(|e| format!("{} 解析失败：{e}", $key))?,
                }
            };
        }
        let mut photos = Vec::with_capacity(list.len());
        for item in list {
            let path = item.get("path").and_then(Value::as_str).ok_or("会话条目缺少 path")?;
            photos.push(SessionPhoto {
                path: PathBuf::from(path),
                params: field!(item, "params"),
                edit_versions: field!(item, "edit_versions"),
                raw:field!(item, "raw"),
                crop: field!(item, "crop"),
                liquify: field!(item, "liquify"),
                anchors: field!(item, "anchors"),
                cube_name: item.get("cube_name").and_then(Value::as_str).unwrap_or_default().to_string(),
                variant:field!(item,"variant"),
                metadata:field!(item,"metadata"),
                rating: item.get("rating").and_then(Value::as_u64).unwrap_or(0).min(5) as u8,
                color_tag: item.get("color_tag").and_then(Value::as_str).map(String::from),
                framepick: field!(item, "framepick"),
            });
        }
        Ok(Session { photos })
    }
}

/// Writes the session atomically: same-directory `.tmp` first, then rename into place.
pub fn save(path: &Path, session: &Session) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&session.to_json()).map_err(|e| format!("会话序列化失败：{e}"))?;
    crate::export::write_atomic(path, text.as_bytes())
}

/// Reads a session back. A missing file is not an error: it simply means "nothing to restore".
pub fn load(path: &Path) -> Result<Option<Session>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("会话文件损坏：{e}"))?;
    Session::from_json(&value).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dsh-autosave-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        dir
    }

    fn sample() -> Session {
        let mut params = Params::default();
        params.exposure_c = 33.0;
        params.set_f32("whilening_skin_value", 60.0);
        Session {
            photos: vec![SessionPhoto {
                path: PathBuf::from("C:/photos/a.jpg"),
                params,
                edit_versions: Vec::new(),
                raw:Default::default(),
                crop: Crop { x: 0.1, y: 0.2, w: 0.7, h: 0.6, rotation: 90, flip_h: true, flip_v: false, ..Crop::FULL },
                liquify: Liquify::default(),
                anchors: None,
                cube_name: "1.日系薄荷色.cube".to_string(),
                variant:0,
                metadata:Default::default(),
                rating: 4,
                color_tag: Some("green".to_string()),
                framepick: None,
            }],
        }
    }

    #[test]
    fn autosave_writes_atomically_and_round_trips() {
        let dir = scratch("roundtrip");
        let file = dir.join("nested").join("session.json");
        let session = sample();
        save(&file, &session).expect("save");

        // The temp file must be gone: only the final file may remain.
        let mut tmp = file.as_os_str().to_os_string();
        tmp.push(".tmp");
        assert!(!PathBuf::from(tmp).exists(), "no .tmp may remain after a successful save");
        assert!(file.is_file());

        let back = load(&file).expect("load").expect("session must exist");
        assert_eq!(back.photos.len(), 1);
        let a = &back.photos[0];
        assert_eq!(a.path, PathBuf::from("C:/photos/a.jpg"));
        assert_eq!(a.params.get_f32("exposure_c"), 33.0);
        assert_eq!(a.params.get_f32("whilening_skin_value"), 60.0);
        assert_eq!(a.crop, session.photos[0].crop);
        assert_eq!(a.cube_name, "1.日系薄荷色.cube");
        assert_eq!(back, session, "full round trip must be lossless");

        // The file must carry no pixel data, only the light recipe.
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(text.contains("\"params\""));
        assert!(!text.contains("pixels"), "autosave must never contain pixels");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loading_a_missing_file_is_not_an_error() {
        let dir = scratch("missing");
        let file = dir.join("nope.json");
        assert!(load(&file).expect("load").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_file_is_reported_instead_of_panicking() {
        let dir = scratch("corrupt");
        let file = dir.join("session.json");
        std::fs::write(&file, b"{ not json").expect("write");
        assert!(load(&file).is_err(), "corrupt session must be reported, never panic");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prop_b26_partial_and_null_session_fields_default_gracefully() {
        let dir = scratch("prop_b26");
        let file = dir.join("session.json");
        let variants = [
            r#"{"version":1,"photos":[{"path":"a.jpg"}]}"#,
            r#"{"version":1,"photos":[{"path":"a.jpg","params":null,"crop":null,"liquify":null,"anchors":null,"cube_name":null}]}"#,
            r#"{"version":1,"photos":[{"path":"a.jpg","params":{"exposure_c":12.5}}]}"#,
        ];
        for (i, json) in variants.iter().enumerate() {
            std::fs::write(&file, json).unwrap();
            let loaded = load(&file).unwrap_or_else(|e| panic!("variant {i} failed: {e}")).expect("some");
            assert_eq!(loaded.photos.len(), 1);
            assert_eq!(loaded.photos[0].path, PathBuf::from("a.jpg"));
            assert_eq!(loaded.photos[0].crop, Crop::FULL);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

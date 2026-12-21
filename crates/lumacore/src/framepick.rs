//! Read-only import of a Framepick selection manifest.
//!
//! The manifest is deliberately kept as metadata.  Pixels are loaded by the
//! normal photo loader, so RAW support, caching and error handling stay in one
//! place.  No function in this module writes to the manifest.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FramepickManifest {
    pub schema_version: u32,
    pub source_app: String,
    pub source_version: String,
    pub exported_at_unix: u64,
    pub source_dir: String,
    pub count: usize,
    pub items: Vec<FramepickItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FramepickItem {
    pub id: String,
    pub file_name: String,
    pub edit_path: String,
    pub preview_path: String,
    pub raw_path: Option<String>,
    pub rel_edit_path: String,
    pub rel_preview_path: String,
    pub is_raw_only: bool,
    pub size: u64,
    pub mtime_ns: u64,
    pub group: usize,
    pub best: bool,
    pub pick_reason: Option<String>,
    pub ai: Option<FramepickAi>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FramepickAi {
    pub category: String,
    pub scene: String,
    pub has_face: bool,
    pub eyes: String,
    pub exposure: String,
    pub pose: String,
    pub sharp: bool,
    pub quality: u8,
    pub reason: String,
    pub model: String,
}

/// Metadata stored beside an imported photo in a LumaIsle project/autosave.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FramepickPhotoMeta {
    pub manifest_path: PathBuf,
    pub id: String,
    pub file_name: String,
    pub group: usize,
    pub best: bool,
    pub pick_reason: Option<String>,
    pub ai: Option<FramepickAi>,
}

impl FramepickPhotoMeta {
    pub fn from_item(item: &FramepickItem, manifest_path: &Path) -> Self {
        Self {
            manifest_path: manifest_path.to_path_buf(),
            id: item.id.clone(),
            file_name: item.file_name.clone(),
            group: item.group,
            best: item.best,
            pick_reason: item.pick_reason.clone(),
            ai: item.ai.clone(),
        }
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.group > 0 {
            parts.push(format!("组 {}", self.group));
        }
        if self.best {
            parts.push("推荐".to_string());
        }
        if let Some(ai) = &self.ai {
            if !ai.category.is_empty() {
                parts.push(ai.category.clone());
            }
            if ai.quality > 0 {
                parts.push(format!("质量 {}", ai.quality));
            }
        }
        parts.join(" · ")
    }
}

impl FramepickItem {
    /// Resolve the edit source.  An existing RAW path wins over a JPG/PNG edit
    /// path, then the manifest-relative and source-directory-relative paths are
    /// tried.  This keeps the import RAW-first even when an older exporter put
    /// the preview in `edit_path`.
    pub fn resolve_edit_path(&self, manifest_path: &Path, source_dir: &str) -> Option<PathBuf> {
        if let Some(raw) = self.raw_path.as_deref().filter(|p| !p.is_empty()) {
            if let Some(path) = resolve_relative(raw, manifest_path, source_dir) {
                return Some(path);
            }
        }
        let mut candidates = Vec::new();
        if let Some(raw) = self.raw_path.as_deref().filter(|p| !p.is_empty()) {
            candidates.push(raw);
        }
        if !self.edit_path.is_empty() {
            candidates.push(self.edit_path.as_str());
        }
        if !self.rel_edit_path.is_empty() {
            candidates.push(self.rel_edit_path.as_str());
        }
        resolve_candidates(&candidates, &self.rel_edit_path, manifest_path, source_dir)
    }

    pub fn resolve_preview_path(&self, manifest_path: &Path, source_dir: &str) -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if !self.preview_path.is_empty() {
            candidates.push(self.preview_path.as_str());
        }
        if !self.rel_preview_path.is_empty() {
            candidates.push(self.rel_preview_path.as_str());
        }
        resolve_candidates(
            &candidates,
            &self.rel_preview_path,
            manifest_path,
            source_dir,
        )
    }
}

fn resolve_candidates(
    candidates: &[&str],
    relative: &str,
    manifest_path: &Path,
    source_dir: &str,
) -> Option<PathBuf> {
    for candidate in candidates {
        let path = PathBuf::from(candidate);
        if !candidate.is_empty() && path.is_file() {
            return Some(path);
        }
    }
    if !relative.is_empty() {
        if let Some(dir) = manifest_path.parent() {
            let path = dir.join(relative);
            if path.is_file() {
                return Some(path);
            }
        }
        if !source_dir.is_empty() {
            let path = Path::new(source_dir).join(relative);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn resolve_relative(value: &str, manifest_path: &Path, source_dir: &str) -> Option<PathBuf> {
    let path = Path::new(value);
    if path.is_absolute() {
        return None;
    }
    if let Some(dir) = manifest_path.parent() {
        let near = dir.join(path);
        if near.is_file() {
            return Some(near);
        }
    }
    if !source_dir.is_empty() {
        let from_src = Path::new(source_dir).join(path);
        if from_src.is_file() {
            return Some(from_src);
        }
    }
    None
}

impl FramepickManifest {
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("无法读取选片清单 {}：{e}", path.display()))?;
        let manifest: Self =
            serde_json::from_slice(&bytes).map_err(|e| format!("选片清单不是有效 JSON：{e}"))?;
        if manifest.schema_version != 1 {
            return Err(format!(
                "不支持的 Framepick 清单版本 {}，当前只支持 schema_version=1",
                manifest.schema_version
            ));
        }
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lumacore-framepick-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_schema_one_and_preserves_requested_diagnostics() {
        let dir = temp_dir("parse");
        let path = dir.join("select.framepick.json");
        fs::write(
            &path,
            r#"{
          "schema_version":1,"source_dir":".","count":1,
          "items":[{"id":"a","edit_path":"a.jpg","group":2,"best":true,
            "pick_reason":"表情自然","ai":{"category":"portrait","scene":"窗边",
            "exposure":"under","quality":91,"reason":"保留逆光"}}]
        }"#
            .as_bytes(),
        )
        .unwrap();
        let m = FramepickManifest::load(&path).unwrap();
        assert_eq!(m.items[0].group, 2);
        assert!(m.items[0].best);
        assert_eq!(m.items[0].ai.as_ref().unwrap().quality, 91);
        assert_eq!(m.items[0].pick_reason.as_deref(), Some("表情自然"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn resolves_raw_before_edit_and_then_relative_fallbacks() {
        let dir = temp_dir("resolve");
        let raw = dir.join("a.RW2");
        let jpg = dir.join("a.jpg");
        fs::write(&raw, b"raw").unwrap();
        fs::write(&jpg, b"jpg").unwrap();
        let manifest_path = dir.join("pick.framepick.json");
        let item = FramepickItem {
            edit_path: jpg.to_string_lossy().into_owned(),
            raw_path: Some(raw.to_string_lossy().into_owned()),
            rel_edit_path: "a.jpg".into(),
            ..Default::default()
        };
        assert_eq!(
            item.resolve_edit_path(&manifest_path, "").as_deref(),
            Some(raw.as_path())
        );
        fs::remove_file(&raw).unwrap();
        assert_eq!(
            item.resolve_edit_path(&manifest_path, "").as_deref(),
            Some(jpg.as_path())
        );
        fs::remove_file(&jpg).unwrap();
        fs::write(dir.join("a.jpg"), b"near").unwrap();
        assert_eq!(
            item.resolve_edit_path(&manifest_path, "").unwrap(),
            dir.join("a.jpg")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_other_schema_without_touching_the_file() {
        let dir = temp_dir("version");
        let path = dir.join("pick.framepick.json");
        let bytes = br#"{"schema_version":2,"items":[]}"#;
        fs::write(&path, bytes).unwrap();
        assert!(FramepickManifest::load(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let _ = fs::remove_dir_all(dir);
    }
}

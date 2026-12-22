//! Read-only import of a Framepick selection manifest.
//!
//! The manifest is deliberately kept as metadata.  Pixels are loaded by the
//! normal photo loader, so RAW support, caching and error handling stay in one
//! place.  No function in this module writes to the manifest.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FramepickManifest {
    pub schema_version: u32,
    #[serde(default)]
    pub source_app: String,
    #[serde(default)]
    pub source_version: String,
    #[serde(default)]
    pub exported_at_unix: u64,
    #[serde(default)]
    pub source_dir: String,
    #[serde(default)]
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
    #[serde(skip_serializing_if="Option::is_none")]
    pub exif: Option<crate::capture::Capture>,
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
    pub exported_at_unix: u64,
    pub used_preview: bool,
    pub id: String,
    pub file_name: String,
    pub group: usize,
    pub best: bool,
    pub pick_reason: Option<String>,
    pub ai: Option<FramepickAi>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub exif: Option<crate::capture::Capture>,
}

impl FramepickPhotoMeta {
    pub fn from_item(item: &FramepickItem, manifest_path: &Path) -> Self {
        Self {
            manifest_path: manifest_path.to_path_buf(),
            exported_at_unix: 0,
            used_preview: false,
            id: item.id.clone(),
            file_name: item.file_name.clone(),
            group: item.group,
            best: item.best,
            pick_reason: item.pick_reason.clone(),
            ai: item.ai.clone(),
            exif: item.exif.clone(),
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
            parts.push(format!("质量 {}", ai.quality));
        }
        if self.used_preview {
            parts.push("已回退至预览图".into());
        }
        parts.join(" · ")
    }

    pub fn same_group(&self, other: &Self) -> bool {
        self.group != 0
            && self.group == other.group
            && !self.manifest_path.as_os_str().is_empty()
            && self.manifest_path == other.manifest_path
            && self.exported_at_unix == other.exported_at_unix
    }

    pub fn detail(&self) -> String {
        let mut text = vec![format!("拾帧  {}", self.summary())];
        if let Some(ai) = &self.ai {
            for (label, value) in [
                ("场景", &ai.scene),
                ("曝光", &ai.exposure),
                ("诊断", &ai.reason),
            ] {
                if !value.is_empty() {
                    text.push(format!("{label}  {value}"));
                }
            }
        }
        if let Some(reason) = self.pick_reason.as_deref().filter(|r| !r.is_empty()) {
            text.push(format!("推荐理由  {reason}"));
        }
        text.join("\n")
    }

    /// Only allow enumerated values in suggestions. Free-form descriptions
    /// from the file stay in the local inspector, even in preview mode.
    pub fn suggestion(&self) -> Option<String> {
        let ai = self.ai.as_ref()?;
        let subject = match ai.category.as_str() {
            "portrait" => "人像",
            "landscape" => "风景",
            "food" => "美食",
            "architecture" => "建筑",
            "street" => "街头",
            "still_life" => "静物",
            "pet" => "宠物",
            _ => "照片",
        };
        let exposure = match ai.exposure.as_str() {
            "over" => "可能偏亮，请检查高光并适当压低亮部",
            "under" => "可能偏暗，请核对主体亮度，适当提亮阴影",
            _ => "请保留画面原有的明暗关系",
        };
        Some(format!(
            "拾帧建议 · {subject}，质量 {} 分。{exposure}，以当前画面为准。",
            ai.quality.min(100)
        ))
    }
}

pub fn is_manifest(path: &Path) -> bool {
    path.file_name()
        .and_then(|p| p.to_str())
        .is_some_and(|s| s.to_ascii_lowercase().ends_with(".framepick.json"))
}

fn raster(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
        matches!(
            s.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "tif" | "tiff" | "webp" | "bmp"
        )
    })
}

fn resolve(
    abs: &str,
    rel: &str,
    list: &Path,
    base: &str,
    supported: fn(&Path) -> bool,
) -> Option<PathBuf> {
    let direct = Path::new(abs);
    let eligible = |path: &Path| supported(path) && path.is_file();
    if direct.is_absolute() && eligible(direct) {
        return Some(direct.to_owned());
    }
    let parent = list.parent()?;
    let source = parent.join(base);
    // Never try a relative filename against the process working directory.
    for name in [rel, abs] {
        let name = Path::new(name);
        if !name.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            continue;
        }
        if name.as_os_str().is_empty() {
            continue;
        }
        let near = parent.join(name);
        if eligible(&near) {
            return Some(near);
        }
        if !base.is_empty() {
            let candidate = source.join(name);
            if eligible(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

impl FramepickItem {
    pub fn resolve_edit_path(&self, list: &Path, base: &str) -> Option<PathBuf> {
        // V1 puts the RAW in edit_path. Older producers might put a JPEG
        // there and specify the preferred original only in raw_path.
        let raw = crate::io::is_raw_path;
        resolve(&self.edit_path, "", list, base, raw)
            .or_else(|| {
                self.raw_path
                    .as_deref()
                    .and_then(|p| resolve(p, "", list, base, raw))
            })
            .or_else(|| resolve("", &self.rel_edit_path, list, base, raw))
            .or_else(|| resolve(&self.edit_path, &self.rel_edit_path, list, base, raster))
    }
    pub fn resolve_raster(&self, list: &Path, base: &str) -> Option<PathBuf> {
        resolve(&self.edit_path, &self.rel_edit_path, list, base, raster).or_else(|| {
            resolve(
                &self.preview_path,
                &self.rel_preview_path,
                list,
                base,
                raster,
            )
        })
    }
    pub fn resolve_preview_path(&self, list: &Path, base: &str) -> Option<PathBuf> {
        resolve(
            &self.preview_path,
            &self.rel_preview_path,
            list,
            base,
            |p| raster(p) || crate::io::is_raw_path(p),
        )
    }
    pub fn expects_raw(&self) -> bool {
        self.is_raw_only
            || self.raw_path.as_ref().is_some_and(|p| !p.is_empty())
            || [&self.edit_path, &self.rel_edit_path]
                .iter()
                .any(|p| !p.is_empty() && !raster(Path::new(p)))
    }
}

impl FramepickManifest {
    pub fn load(path: &Path) -> Result<Self, String> {
        use std::io::Read;
        const LIMIT: u64 = 64 * 1024 * 1024;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("无法读取选片清单 {}，{e}", path.display()))?;
        if bytes.len() as u64 > LIMIT {
            return Err("清单超过 64 MiB，请拆分后导入".into());
        }
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let manifest: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("选片清单解析失败，{e}"))?;
        if manifest.schema_version != 1 {
            return Err(format!(
                "不支持的拾帧清单版本 {}，当前支持版本 1",
                manifest.schema_version
            ));
        }
        if !manifest.source_app.is_empty() && !manifest.source_app.eq_ignore_ascii_case("framepick")
        {
            return Err("清单来源不属于拾帧".into());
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
    fn capture_metadata_survives_manifest_and_project_roundtrip(){
        let doc:FramepickManifest=serde_json::from_str(r#"{"schema_version":1,"source_app":"framepick","items":[{"best":true,"group":42,
           "exif":{"taken_at_unix":1700000000,"iso":800,"exposure_s":0.004,"f_number":2.8,"camera":"DC-S5","focal_mm":28.0},
           "ai":{"category":"portrait","reason":"逆光","exposure":"under","scene":"窗边","quality":83},"pick_reason":"清晰"}]}"#).unwrap();
        let meta=FramepickPhotoMeta::from_item(&doc.items[0],Path::new("旅拍.framepick.json"));
        let mut project=crate::project::Project::default();
        project.framepick=Some(meta.clone());
        let serialized=serde_json::to_vec(&project).unwrap();
        let decoded:crate::project::Project=serde_json::from_slice(&serialized).unwrap();
        let back=decoded.framepick.unwrap();
        assert_eq!(back,meta);
        assert!(back.best&&back.group==42);
        assert!(back.exif.unwrap().capture_stops().is_some());
        assert_eq!(back.ai.unwrap().scene,"窗边");
        assert_eq!(back.pick_reason.as_deref(),Some("清晰"));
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

    #[test]
    fn relocated_album_never_resolves_through_unrelated_working_files() {
        let dir = temp_dir("moved");
        let path = dir.join("选片.framepick.json");
        let src = dir.join("相册");
        fs::create_dir_all(&src).unwrap();
        let mut i = FramepickItem {
            edit_path: "gone.RW2".into(),
            rel_edit_path: "x.RW2".into(),
            rel_preview_path: "x.jpg".into(),
            ..Default::default()
        };
        fs::write(src.join("x.RW2"), b"master").unwrap();
        fs::write(src.join("x.jpg"), b"preview").unwrap();
        assert_eq!(i.resolve_edit_path(&path, "相册"), Some(src.join("x.RW2")));
        assert_eq!(
            i.resolve_preview_path(&path, "相册"),
            Some(src.join("x.jpg"))
        );
        fs::write(dir.join("x.RW2"), b"near").unwrap();
        assert_eq!(i.resolve_edit_path(&path, "相册"), Some(dir.join("x.RW2")));
        i.raw_path = Some("相册/x.RW2".into());
        assert_eq!(i.resolve_edit_path(&path, ""), Some(src.join("x.RW2")));
        i.raw_path = None;
        i.rel_edit_path = "../x.RW2".into();
        i.edit_path = "test-photos/portrait.png".into();
        assert!(i.resolve_edit_path(&path, "相册").is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn diagnostic_text_and_paths_are_not_treated_as_ai_instructions() {
        let meta = FramepickPhotoMeta {
            manifest_path: "private/list.framepick.json".into(),
            group: 2,
            pick_reason: Some("private reason".into()),
            ai: Some(FramepickAi {
                category: "portrait".into(),
                exposure: "under".into(),
                quality: 84,
                reason: "private diagnostic".into(),
                scene: "private scene".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let hint = meta.suggestion().unwrap();
        assert!(!hint.contains("private") && hint.contains("人像") && hint.contains("偏暗"));
        assert!(meta.detail().contains("private diagnostic"));
        let other = FramepickPhotoMeta {
            exported_at_unix: 23,
            ..meta.clone()
        };
        assert!(!meta.same_group(&other));
    }

    #[test]
    fn handles_utf8_bom_unknown_fields_and_fails_closed_on_unrelated_documents() {
        let root = temp_dir("bom");
        let path = root.join("选片.framepick.json");
        fs::write(
            &path,
            "\u{feff}{\"schema_version\":1,\"extra\":true,\"items\":[]}",
        )
        .unwrap();
        assert!(FramepickManifest::load(&path).is_ok());
        for v in [
            r#"{"schema_version":1}"#,
            r#"{"schema_version":1,"source_app":"notFramepick","items":[]}"#,
            r#"{"items":[]}"#,
        ] {
            fs::write(&path, v).unwrap();
            assert!(FramepickManifest::load(&path).is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }
}

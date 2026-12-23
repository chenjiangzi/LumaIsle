//! The project file: photo, crop, parameters, colour table and export settings in one JSON.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{crop::Crop, cube::CubeLut, framepick::FramepickPhotoMeta, io::ExportSettings, liquify::Liquify, params::Params, reshape::Anchors};

/// Longest edge of the working image while editing; the default of the original app.
pub const DEFAULT_WORKING_PX: u32 = 3000;
/// The working resolutions the original offers (longest edge in pixels).
pub const WORKING_PX_CHOICES: [u32; 3] = [2000, 3000, 4000];
/// The longest possible edge of a source admitted by the 60 MP render limit.
pub const ORIGINAL_SIZE: u32 = 60_000_000;

fn zero_variant(v:&u32)->bool{*v==0}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub version: u32,
    /// The photo, as it was opened
    pub source: PathBuf,
    pub working_px: u32,
    #[serde(default, skip_serializing_if="crate::raw::Settings::neutral")]
    pub raw:crate::raw::Settings,
    pub crop: Crop,
    pub params: Params,
    /// 液化 (group 13): the brush strokes, in normalised image coordinates
    pub liquify: Liquify,
    /// 五官重塑 anchors; None turns the group off
    pub anchors: Option<Anchors>,
    /// The colour table of 滤镜 (a .cube file)
    pub cube: Option<PathBuf>,
    /// 保存时启用着的扩展包（id + 版本）。换台机器少了包或版本对不上，加载时能提醒。
    pub packs: Vec<PackRef>,
    pub export: ExportSettings,
    /// 选片星级 0..=5（向后兼容旧工程，0 时不序列化）
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub rating: u8,
    /// 选片色标（red/yellow/green/blue/purple，空时不序列化）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_tag: Option<String>,
    /// Optional metadata imported from a Framepick selection manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framepick: Option<FramepickPhotoMeta>,
    #[serde(default,skip_serializing_if="zero_variant")]
    pub variant:u32,
    #[serde(default,skip_serializing_if="crate::xmp::Metadata::empty")]
    pub metadata:crate::xmp::Metadata,
}

/// 工程文件里记下的一个扩展包。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackRef {
    pub id: String,
    #[serde(default)]
    pub version: String,
}

impl Default for Project {
    fn default() -> Self {
        Self { version: 1, raw:Default::default(), source: PathBuf::new(), working_px: DEFAULT_WORKING_PX, crop: Crop::default(), params: Params::default(), liquify: Liquify::default(), anchors: None, cube: None, packs: Vec::new(), export: ExportSettings::default(), rating: 0, color_tag: None, framepick: None, variant:0,metadata:Default::default() }
    }
}

impl Project {
    pub fn new(source: impl Into<PathBuf>) -> Self {
        Self { source: source.into(), ..Self::default() }
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("无法生成工程文件内容：{e}"))
    }

    /// Accepts a project file, or a bare parameter map in the wire format of the original app.
    pub fn from_json(text: &str) -> Result<Project, String> {
        Self::parse_document(text).map(|(project, _)| project)
    }

    fn parse_document(text: &str) -> Result<(Project, bool), String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("不是有效的 JSON：{e}"))?;
        // Spatial-only documents are valid even when all global controls are neutral.
        // Keep bare slider maps distinct so an imported preset cannot reset the crop.
        let structured = ["crop","liquify","anchors","export","raw"].iter()
            .any(|k|value.get(k).is_some_and(serde_json::Value::is_object));
        if value.get("params").is_some() || structured {
            let project = serde_json::from_value(value).map_err(|e| format!("无法读取工程文件：{e}"))?;
            Ok((project, false))
        } else {
            let params: Params = serde_json::from_value(value).map_err(|e| format!("无法读取参数表：{e}"))?;
            Ok((Project { params, ..Project::default() }, true))
        }
    }

    /// Read for editing/rendering. A bare parameter map must not reset crop or export settings.
    /// Prefer paths relative to the document, with a fallback for older cwd-relative projects.
    pub fn load_for_render(path: &Path) -> Result<(Project, bool), String> {
        let text = fs::read_to_string(path).map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
        let (mut project, params_only) = Self::parse_document(&text)?;
        if let Some(root) = path.parent() {
            let logo = project.export.watermark.as_mut().and_then(|mark| mark.config.logo.as_mut());
            for asset in std::iter::once(&mut project.source).chain(project.cube.iter_mut().filter(|v|!crate::cube::classic::is_reference(v))).chain(project.raw.dcp.iter_mut()).chain(logo)
                .chain(project.params.image_layers.iter_mut().map(|layer| &mut layer.path))
                .chain(project.params.local_layers.iter_mut().filter_map(|layer| layer.backdrop.as_mut())) {
                if !asset.as_os_str().is_empty() && asset.is_relative() {
                    let local = root.join(&*asset);
                    if local.is_file() || !asset.is_file() {
                        *asset = local;
                    }
                }
            }
        }
        Ok((project, params_only))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        crate::batch::write_file(path, self.to_json()?.as_bytes())
    }

    pub fn load(path: &Path) -> Result<Project, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
        Project::from_json(&text)
    }

    /// 记下当前启用着的扩展包（保存工程时调用）。
    ///
    /// `pack` 模块挂在 `ai` feature 下，所以这两个方法也跟着 gate：
    /// 不带 `ai` 时（`cargo test -p lumacore --features ort`）`crate::pack` 不存在。
    #[cfg(feature = "ai")]
    pub fn record_packs(&mut self, catalog: &crate::pack::Catalog) {
        self.packs = catalog
            .packs
            .iter()
            .filter(|p| p.enabled)
            .map(|p| PackRef { id: p.id.clone(), version: p.version.clone() })
            .collect();
    }

    /// 工程里记的包和现在的环境对不上时给出提醒（缺包 / 版本不同）。
    #[cfg(feature = "ai")]
    pub fn stale_packs(&self, catalog: &crate::pack::Catalog) -> Vec<String> {
        let mut out = Vec::new();
        for reference in &self.packs {
            match catalog.packs.iter().find(|p| p.id == reference.id) {
                None => out.push(format!("工程用了扩展包 {}，这台机器上没有", reference.id)),
                Some(pack) if !reference.version.is_empty() && pack.version != reference.version => {
                    out.push(format!("扩展包 {} 的版本从 {} 变成 {}，效果可能不同", reference.id, reference.version, pack.version))
                }
                Some(pack) if !pack.enabled => out.push(format!("扩展包 {} 被关掉了，工程里的效果可能不同", reference.id)),
                Some(_) => {}
            }
        }
        out
    }

    /// The colour table to use: §override_path§ when given, else the one of the project.
    pub fn load_cube(&self, override_path: Option<&Path>) -> Result<Option<Arc<CubeLut>>, String> {
        match override_path.or(self.cube.as_deref()) {
            Some(path) => CubeLut::load(path).map(|c| Some(Arc::new(c))),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn partial_project_keeps_face_locations_and_crop_without_params() {
        let (doc, bare)=super::Project::parse_document(r#"{"liquify":{"faces":[{"bbox":[0.2,0.1,0.3,0.5],"brighten":15}]}}"#).unwrap();
        assert!(!bare);
        assert_eq!(doc.liquify.faces.len(),1);
        assert_eq!(doc.liquify.faces[0].brighten,15.);
        let (doc,bare)=super::Project::parse_document(r#"{"crop":{"w":0.75}}"#).unwrap();
        assert!(!bare);
        assert_eq!(doc.crop.w,0.75);
        let (doc,bare)=super::Project::parse_document(r#"{"exposure_c":12}"#).unwrap();
        assert!(bare);
        assert_eq!(doc.params.exposure_c,12.);
    }
    use super::*;

    #[test]
    #[cfg(feature = "ai")]
    fn packs_are_recorded_and_stale_ones_reported() {
        let mut catalog = crate::pack::Catalog::default();
        catalog.packs.push(crate::pack::LoadedPack {
            id: "a".into(),
            name: "A".into(),
            version: "2".into(),
            path: PathBuf::from("a.json"),
            skills: Vec::new(),
            presets: Vec::new(),
            textures: Vec::new(),
            enabled: true,
        });
        catalog.packs.push(crate::pack::LoadedPack {
            id: "off".into(),
            name: "Off".into(),
            version: "1".into(),
            path: PathBuf::from("off.json"),
            skills: Vec::new(),
            presets: Vec::new(),
            textures: Vec::new(),
            enabled: false,
        });
        let mut project = Project::default();
        project.record_packs(&catalog);
        assert_eq!(project.packs.len(), 1, "只有启用着的包写进工程");
        assert_eq!(project.packs[0].id, "a");

        project.packs = vec![
            PackRef { id: "a".into(), version: "1".into() },
            PackRef { id: "gone".into(), version: "1".into() },
        ];
        let notes = project.stale_packs(&catalog);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("版本从 1 变成 2")));
        assert!(notes.iter().any(|n| n.contains("gone")));
    }

    #[test]
    #[cfg(feature = "ai")]
    fn a_disabled_pack_is_reported_as_turned_off() {
        let mut catalog = crate::pack::Catalog::default();
        catalog.packs.push(crate::pack::LoadedPack {
            id: "a".into(),
            name: "A".into(),
            version: "1".into(),
            path: PathBuf::from("a.json"),
            skills: Vec::new(),
            presets: Vec::new(),
            textures: Vec::new(),
            enabled: false,
        });
        let project = Project { packs: vec![PackRef { id: "a".into(), version: "1".into() }], ..Project::default() };
        let notes = project.stale_packs(&catalog);
        assert!(notes.iter().any(|n| n.contains("被关掉")), "{notes:?}");
    }

    #[test]
    fn round_trips_and_reads_a_bare_parameter_map() {
        let mut p = Project::default();
        p.source = PathBuf::from("photos/a.jpg");
        p.params.exposure_c = 0.5;
        p.crop = Crop::centred(1.0, 1.5);
        p.cube = Some(PathBuf::from("looks/warm.cube"));
        p.export.quality = 90;
        let json = p.to_json().unwrap();
        assert_eq!(Project::from_json(&json).unwrap(), p);

        let bare = r#"{"exposure_c": 10, "Remove_acne": 80}"#;
        let q = Project::from_json(bare).unwrap();
        assert_eq!(q.params.basic().exposure, 10.0);
        assert_eq!(q.params.other["Remove_acne"], serde_json::json!(80));
        assert_eq!(q.working_px, DEFAULT_WORKING_PX);
        assert!(Project::from_json("[1, 2]").is_err());
        assert!(Project::from_json("{").is_err());
    }

    #[test]
    fn saves_to_and_loads_from_a_file() {
        let dir = std::env::temp_dir().join(format!("lumacore-project-{}", std::process::id()));
        let path = dir.join("nested").join("portrait.json");
        let p = Project::new("photos/a.jpg");
        p.save(&path).unwrap();
        assert_eq!(Project::load(&path).unwrap(), p);
        assert!(Project::load(&dir.join("missing.json")).is_err());
    }
}

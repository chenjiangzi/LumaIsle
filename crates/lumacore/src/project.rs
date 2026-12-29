//! The project file: photo, crop, parameters, colour table and export settings in one JSON.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{crop::Crop, cube::CubeLut, framepick::FramepickPhotoMeta, io::ExportSettings, liquify::Liquify, params::Params, reshape::Anchors};

/// New projects keep every cropped pixel. Explicit caps in saved projects still apply.
pub const DEFAULT_WORKING_PX: u32 = ORIGINAL_SIZE;
/// The working resolutions the original offers (longest edge in pixels).
pub const WORKING_PX_CHOICES: [u32; 3] = [2000, 3000, 4000];
/// The longest possible edge of a source admitted by the 60 MP render limit.
pub const ORIGINAL_SIZE: u32 = 60_000_000;

/// Named versions save the rendering recipe only. Ratings and asset identity
/// belong to the photo, not to a particular grade.
pub const MAX_VERSIONS: usize = 12;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditVersion {
    pub name: String,
    pub params: Params,
    pub raw: crate::raw::Settings,
    pub crop: Crop,
    pub liquify: Liquify,
    pub anchors: Option<Anchors>,
    pub cube: Option<PathBuf>,
}

impl EditVersion {
    pub fn assets_mut(&mut self) -> Vec<&mut PathBuf> {
        let mut paths = Vec::new();
        if let Some(p) = self.cube.as_mut().filter(|p| !crate::cube::classic::is_reference(p)) {
            paths.push(p);
        }
        paths.extend(self.raw.dcp.iter_mut());
        paths.extend(self.params.image_layers.iter_mut().map(|l| &mut l.path));
        paths.extend(self.params.local_layers.iter_mut().filter_map(|l| l.backdrop.as_mut()));
        paths.retain(|p| !p.as_os_str().is_empty());
        paths
    }
}

fn zero_variant(v:&u32)->bool{*v==0}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edit_versions: Vec<EditVersion>,
    /// The photo, as it was opened
    pub source: PathBuf,
    /// Written only on explicit project saves. Never copy the actual source into JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// New relative paths are strictly document-relative, even if a namesake exists in cwd.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub document_paths: bool,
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
        Self { version: 1, edit_versions: Vec::new(), raw:Default::default(), source: PathBuf::new(), source_sha256: None, document_paths: false, working_px: DEFAULT_WORKING_PX, crop: Crop::default(), params: Params::default(), liquify: Liquify::default(), anchors: None, cube: None, packs: Vec::new(), export: ExportSettings::default(), rating: 0, color_tag: None, framepick: None, variant:0,metadata:Default::default() }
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
            let project: Project = serde_json::from_value(value).map_err(|e| format!("无法读取工程文件：{e}"))?;
            project.raw.validate_rgb()?;
            if project.edit_versions.len() > MAX_VERSIONS {
                return Err(format!("单张工程最多保留 {MAX_VERSIONS} 个命名版本"));
            }
            Ok((project, false))
        } else {
            let params: Params = serde_json::from_value(value).map_err(|e| format!("无法读取参数表：{e}"))?;
            Ok((Project { params, ..Project::default() }, true))
        }
    }

    /// Paths shared by portability, missing-file diagnostics and manual relinking.
    /// An embedded LUT identifier is a logical name and must never be resolved on disk.
    pub fn asset_paths_mut(&mut self) -> Vec<(&'static str, &mut PathBuf)> {
        self.asset_paths(false)
    }

    fn asset_paths(&mut self, include_versions: bool) -> Vec<(&'static str, &mut PathBuf)> {
        let mut assets = vec![("原图", &mut self.source)];
        if let Some(path) = self.cube.as_mut().filter(|p| !crate::cube::classic::is_reference(p)) {
            assets.push(("滤镜", path));
        }
        if let Some(path) = &mut self.raw.dcp { assets.push(("DCP", path)); }
        if let Some(path) = self.export.watermark.as_mut().and_then(|w| w.config.logo.as_mut()) {
            assets.push(("水印", path));
        }
        for layer in &mut self.params.image_layers { assets.push(("图层", &mut layer.path)); }
        for layer in &mut self.params.local_layers {
            if let Some(path) = &mut layer.backdrop { assets.push(("背景", path)); }
        }
        if include_versions {
            for version in &mut self.edit_versions {
                assets.extend(version.assets_mut().into_iter().map(|p| ("历史版本", p)));
            }
        }
        assets.retain(|(_, p)| !p.as_os_str().is_empty());
        assets
    }

    // Resolve archived recipes relative to the document, but only ask for their
    // missing dependencies when the user actually restores a named version.
    fn all_assets_mut(&mut self) -> Vec<(&'static str, &mut PathBuf)> {
        self.asset_paths(true)
    }

    pub fn select_version(&mut self, name: &str) -> Result<(), String> {
        let mut iter = self.edit_versions.iter().filter(|v| v.name == name);
        let mut version = iter.next().ok_or_else(|| format!("找不到命名版本「{name}」"))?.clone();
        if iter.next().is_some() { return Err("工程包含重名版本，请明确指定唯一版本名".into()); }
        for asset in version.assets_mut() {
            if !asset.is_file() { return Err(format!("版本素材缺失 · {}", asset.display())); }
        }
        version.raw.validate_rgb()?;
        self.params = version.params;
        self.raw = version.raw;
        self.crop = version.crop;
        self.liquify = version.liquify;
        self.anchors = version.anchors;
        self.cube = version.cube;
        Ok(())
    }

    pub fn source_digest(path: &Path) -> Result<String, String> {
        use sha2::{Digest, Sha256};
        let mut file = fs::File::open(path).map_err(|e| format!("无法打开原图 {}：{e}", path.display()))?;
        let mut digest = Sha256::new();
        std::io::copy(&mut file, &mut digest).map_err(|e| format!("无法核对原图 {}：{e}", path.display()))?;
        Ok(format!("{:x}", digest.finalize()))
    }

    pub fn verify_source(&self, path: &Path) -> Result<(), String> {
        if let Some(expected) = &self.source_sha256 {
            if Self::source_digest(path)? != *expected {
                return Err(format!("原图内容与工程记录不符，请重新关联原始文件：{}", path.display()));
            }
        }
        Ok(())
    }

    /// Read for editing/rendering. Preserve the cwd fallback only for legacy documents.
    pub fn load_for_render(path: &Path) -> Result<(Project, bool), String> {
        let text = fs::read_to_string(path).map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
        let (mut project, params_only) = Self::parse_document(&text)?;
        let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
        if let Some(root) = absolute.parent() {
            let strict = project.document_paths;
            for (_, asset) in project.all_assets_mut() {
                if asset.is_relative() {
                    let local = root.join(&*asset);
                    *asset = if strict || local.is_file() || !asset.is_file() {
                        local
                    } else {
                        std::path::absolute(&*asset).map_err(|e| e.to_string())?
                    };
                }
            }
        }
        Ok((project, params_only))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
        let root = absolute.parent().ok_or("工程路径缺少目录")?;
        let mut disk = self.clone();
        let mut relative = false;
        for (_, asset) in disk.all_assets_mut() {
            let full = if asset.is_relative() && (root.join(&*asset).is_file() || !asset.is_file()) {
                root.join(&*asset)
            } else {
                std::path::absolute(&*asset).map_err(|e| e.to_string())?
            };
            crate::batch::ensure_output_not_source(&full, &absolute)?;
            if full.is_file() {
                *asset = match full.strip_prefix(root) {
                    Ok(local) => { relative = true; local.to_owned() }
                    Err(_) => full,
                };
            }
        }
        disk.document_paths |= relative;
        if !disk.source.as_os_str().is_empty() {
            let source = root.join(&disk.source);
            if source.is_file() { disk.source_sha256 = Some(Self::source_digest(&source)?); }
        }
        crate::batch::write_file(path, disk.to_json()?.as_bytes())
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
    fn explicit_save_keeps_the_project_portable_without_mutating_open_paths() {
        let root = std::env::temp_dir().join(format!("lumaisle-project-move-{}", std::process::id()));
        let original = root.join("原相册");
        let moved = root.join("移动后");
        fs::create_dir_all(original.join("assets")).unwrap();
        let photo = original.join("原图.jpg");
        let lut = original.join("assets/test.cube");
        let dcp = original.join("assets/camera.dcp");
        for path in [&photo, &lut, &dcp] { fs::write(path, b"original").unwrap(); }
        let mut project = Project::new(&photo);
        project.cube = Some(lut.clone());
        project.raw.dcp = Some(dcp.clone());
        project.edit_versions.push(EditVersion {
            name: "校色前".into(), params:Params::default(), raw:project.raw.clone(),
            crop:Crop::FULL, liquify:Liquify::default(), anchors:None, cube:Some(lut.clone()),
        });
        assert!(project.save(&photo).is_err());
        assert!(project.save(&lut).is_err());
        project.save(&original.join("edit.json")).unwrap();
        assert_eq!(project.source, photo);
        assert_eq!(project.cube.as_ref(), Some(&lut));
        fs::rename(&original, &moved).unwrap();
        let path = moved.join("edit.json");
        let disk = Project::load(&path).unwrap();
        assert_eq!(disk.source, Path::new("原图.jpg"));
        assert!(disk.document_paths);
        assert_eq!(disk.edit_versions[0].cube.as_deref(), Some(Path::new("assets/test.cube")));
        let (loaded, bare) = Project::load_for_render(&path).unwrap();
        assert!(!bare);
        assert_eq!(loaded.source, moved.join("原图.jpg"));
        assert_eq!(loaded.cube, Some(moved.join("assets/test.cube")));
        assert_eq!(loaded.raw.dcp, Some(moved.join("assets/camera.dcp")));
        assert_eq!(loaded.edit_versions[0].cube, loaded.cube);
        assert_eq!(loaded.edit_versions[0].raw.dcp, loaded.raw.dcp);
        loaded.verify_source(&loaded.source).unwrap();
        fs::write(&loaded.source, b"namesake").unwrap();
        assert!(loaded.verify_source(&loaded.source).is_err());
        fs::remove_dir_all(&root).unwrap();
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

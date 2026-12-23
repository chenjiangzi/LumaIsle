//! Portable 3D photo looks. A project stores a stable virtual reference,
//! so loading a preset never depends on the installation or working directory.
use super::CubeLut;
use serde::{Deserialize, Serialize};
use std::{
    fmt::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub const PACK: &str = "builtin-luts";
const PREFIX: &str = "lumaisle-lut:";
const MANIFEST: &str = include_str!("../../assets/luts/catalog.json");

#[derive(Debug, Deserialize, Serialize)]
pub struct Look {
    pub id: String,
    pub name: String,
    pub family: String,
    pub intensity: u8,
    pub description: String,
    pub source: String,
    pub source_sha256: String,
    pub sha256: String,
    pub license: String,
    pub size: usize,
}

pub fn looks() -> &'static [Look] {
    static LIST: OnceLock<Vec<Look>> = OnceLock::new();
    LIST.get_or_init(|| serde_json::from_str(MANIFEST).expect("validated embedded LUT manifest"))
}
pub fn by_id(id: &str) -> Option<&'static Look> {
    looks().iter().find(|v| v.id.eq_ignore_ascii_case(id))
}
pub fn from_path(path: &Path) -> Option<&'static Look> {
    by_id(path.to_str()?.strip_prefix(PREFIX)?)
}
pub fn is_reference(path: &Path) -> bool {
    path.to_str().is_some_and(|name| name.starts_with(PREFIX))
}
pub fn saved_path(path: &Path) -> PathBuf {
    if is_reference(path) {
        path.to_owned()
    } else {
        std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
    }
}
impl Look {
    pub fn path(&self) -> PathBuf {
        PathBuf::from(format!("{PREFIX}{}", self.id))
    }
    fn bytes(&self) -> Result<&'static [u8], String> {
        macro_rules! builtins {
            ($($id:literal),* $(,)?) => {
                match self.id.as_str() {
                    $($id=>Ok(include_bytes!(concat!("../../assets/luts/",$id,".lut16")).as_slice()),)*
                    _=>Err("未识别的内置色表".into())
                }
            };
        }
        builtins!(
            "velvia-50",
            "provia-100f",
            "astia-100f",
            "kodachrome-64",
            "ektachrome-100vs",
            "fortia-50",
            "sensia-100",
            "portra-160",
            "portra-400",
            "gold-200",
            "ektar-100",
            "superia-400",
            "pro-400h",
            "vista-200",
            "ultramax-400",
            "colorplus-200",
            "tri-x-400",
            "hp5-400",
            "acros-100",
            "delta-3200",
            "open-teal-orange",
            "open-soft-light",
            "open-exposure",
            "gtg-color-science",
            "gtg-color-science-v2",
            "gtg-warm"
        )
    }
    pub fn table(&self) -> Result<CubeLut, String> {
        let bytes = self.bytes()?;
        if !(2..=65).contains(&self.size) || bytes.len() != 6 * self.size.pow(3) {
            return Err("内置色表尺寸异常".into());
        }
        let data = bytes
            .chunks_exact(6)
            .map(|rgb| {
                std::array::from_fn(|k| {
                    u16::from_le_bytes([rgb[2 * k], rgb[2 * k + 1]]) as f32 / 65535.
                })
            })
            .collect();
        Ok(CubeLut {
            builtin: Some(self.id.clone()),
            size: self.size,
            title: self.name.clone(),
            domain_min: [0.; 3],
            domain_max: [1.; 3],
            data,
            is_1d: false,
        })
    }
    pub fn export(&self, path: &Path) -> Result<PathBuf, String> {
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("cube"))
        {
            return Err("请选择 .cube 扩展名".into());
        }
        let lut = self.table()?;
        let mut text = format!(
            "TITLE \"{}\"\n# LumaIsle · {}\n# Source: {}\n# License: {}\n",
            self.name, self.id, self.source, self.license
        );
        if self.license == "MIT" {
            for line in include_str!("../../licenses/t3mujinpack-MIT.txt").lines() {
                writeln!(text, "# {line}").unwrap();
            }
        }
        writeln!(text, "LUT_3D_SIZE {}", lut.size).unwrap();
        for [r, g, b] in lut.data {
            writeln!(text, "{r:.8} {g:.8} {b:.8}").unwrap();
        }
        crate::batch::write_new_output(path, text.as_bytes())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_tables_are_distinct_and_available_without_files() {
        let mut ids = std::collections::BTreeSet::new();
        let mut signatures = std::collections::BTreeSet::new();
        assert_eq!(looks().len(), 26);
        for look in looks() {
            assert!(ids.insert(&look.id));
            assert!(signatures.insert(&look.sha256));
            let path = look.path();
            assert_eq!(saved_path(&path), path);
            let lut = CubeLut::load(&path).unwrap();
            assert_eq!(lut.size.pow(3), lut.data.len());
            assert!(!lut.is_identity());
            let rgb = lut.lookup([0.64, 0.2, 0.44]);
            assert!(rgb.iter().all(|v| (0.0..=1.).contains(v)));
            if look.family == "黑白" {
                assert!((rgb[0] - rgb[2]).abs() < 0.015);
            }
        }
        assert!(CubeLut::load(Path::new("lumaisle-lut:missing")).is_err());
    }
    #[test]
    fn saved_project_survives_moving_to_another_directory() {
        let look = by_id("velvia-50").unwrap();
        let mut p = crate::project::Project::default();
        p.cube = Some(look.path());
        let path =
            std::env::temp_dir().join(format!("lumaisle-classic-{}.json", std::process::id()));
        p.save(&path).unwrap();
        let recovered = crate::project::Project::load_for_render(&path).unwrap().0;
        std::fs::remove_file(path).unwrap();
        assert_eq!(recovered.cube, p.cube);
        assert_eq!(
            recovered.load_cube(None).unwrap().unwrap().data,
            look.table().unwrap().data
        );
    }
}

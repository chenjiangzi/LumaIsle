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
    pub brand: String,
    pub aliases: Vec<String>,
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
// Do not normalize paths or reinterpret a missing external file as a film.
fn key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn split_brand(s: &str) -> (Option<&'static str>, &str) {
    for (prefix, brand) in [
        ("fujifilm", "Fujifilm"),
        ("fuji", "Fujifilm"),
        ("富士", "Fujifilm"),
        ("kodak", "Kodak"),
        ("柯达", "Kodak"),
        ("伊尔福", "Ilford"),
        ("爱克发", "Agfa"),
        ("ilford", "Ilford"),
        ("agfa", "Agfa"),
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return (Some(brand), rest);
        }
    }
    (None, s)
}

/// Names and nicknames are accepted at user-facing entry points only.
/// Project files and the tool protocol continue to use canonical stable IDs.
pub fn resolve(name: &str) -> Option<&'static Look> {
    let name = name.trim();
    if let Some(look) = by_id(name) {
        return Some(look);
    }
    // A displayed film pair has a spaced slash, e.g. "250D / 2383".
    if name.replace(" / ", " ").contains(['/', '\\', ':'])
        || name.to_ascii_lowercase().ends_with(".cube")
    {
        return None;
    }
    let query = key(name);
    let (brand, needle) = split_brand(&query);
    if needle.is_empty() {
        return None;
    }
    let mut found = looks().iter().filter(|l| {
        brand.is_none_or(|b| b == l.brand)
            && (key(&l.name) == needle
                || key(&l.id) == needle
                || l.aliases.iter().any(|a| key(a) == needle))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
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
    pub fn matches(&self, search: &str) -> bool {
        let query = key(search);
        let (brand, needle) = split_brand(&query);
        if !brand.is_none_or(|b| b == self.brand) {
            return false;
        }
        if needle.is_empty() {
            return true;
        }
        // "NC" by itself names Classic Neg. "Kodak NC" names Portra NC.
        if matches!(needle, "cc" | "nc" | "nn" | "ra") && brand != Some("Kodak") {
            return self.aliases.iter().any(|s| s.eq_ignore_ascii_case(needle));
        }
        [
            &self.name,
            &self.id,
            &self.description,
            &self.family,
            &self.brand,
        ]
        .into_iter()
        .chain(&self.aliases)
        .any(|s| key(s).contains(needle))
    }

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
            "fuji-classic-chrome",
            "fuji-classic-neg",
            "fuji-nostalgic-neg",
            "fuji-eterna",
            "fuji-reala-ace",
            "fuji-pro-neg-std",
            "fuji-pro-neg-hi",
            "vision3-250d-2383",
            "vision3-500t-2383",
            "vision3-50d-2383",
            "vision3-200t-2383",
            "vision3-250d-2393",
            "vision3-500t-2393",
            "eterna-500-3513",
            "portra-800",
            "portra-160-nc",
            "portra-160-vc",
            "portra-400-nc",
            "portra-400-vc",
            "portra-400-uc",
            "kodachrome-25",
            "kodachrome-200",
            "ektachrome-100g",
            "ektachrome-100gx",
            "t-max-3200",
            "velvia-100",
            "superia-100",
            "superia-200",
            "superia-800",
            "superia-1600",
            "pro-160c",
            "pro-800z",
            "neopan-1600",
            "double-x-5222",
            "t-max-100",
            "t-max-400",
            "ektachrome-e100",
            "industrial-100",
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
            "gtg-warm",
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
        writeln!(
            text,
            "# Display sRGB / {} / Mix suggestion {}%",
            self.brand, self.intensity
        )
        .unwrap();
        let notice = match self.license.as_str() {
            "MIT" if self.family == "电影" => {
                writeln!(text, "# Generated with Jan Lohse's Spectral Film LUT. LumaIsle display tone adjustment.").unwrap();
                include_str!("../../licenses/Spectral-Film-LUT-MIT.txt")
            }
            "MIT" => include_str!("../../licenses/t3mujinpack-MIT.txt"),
            "CC-BY-4.0" => "Film simulations from GlassMeter by Glass Works (glass-works.ai)\nhttps://creativecommons.org/licenses/by/4.0/\nRe-encoded via 16-bit RGB samples by LumaIsle.",
            "LicenseRef-MITNC-1.0" => {
                writeln!(text, "# Independent LumaIsle interpretation. Not an official Fujifilm profile.").unwrap();
                include_str!("../../../../LICENSE")
            }
            "CC0-1.0" => "https://creativecommons.org/publicdomain/zero/1.0/",
            _ => return Err("未知色表授权，未导出".into()),
        };
        for line in notice.lines() {
            writeln!(text, "# {line}").unwrap();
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
        assert_eq!(looks().len(), 64);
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
    fn abbreviations_brand_and_external_paths_are_unambiguous() {
        for (q, id) in [
            ("CC", "fuji-classic-chrome"),
            ("富士 cc", "fuji-classic-chrome"),
            ("FujiFilm Classic Neg.", "fuji-classic-neg"),
            ("经典负片", "fuji-classic-neg"),
            ("富士NN", "fuji-nostalgic-neg"),
            ("NC", "fuji-classic-neg"),
            ("柯达 Portra 400 NC", "portra-400-nc"),
            ("Kodak 5219", "vision3-500t-2383"),
            ("柯达 250D / 2393", "vision3-250d-2393"),
            ("Gold 200", "gold-200"),
        ] {
            let v = resolve(q).unwrap_or_else(|| panic!("missing {q}"));
            assert_eq!(v.id, id);
            assert!(v.matches(q), "{q}");
        }
        for invalid in [
            "C:\\cc.cube",
            "cc.cube",
            "../nc",
            "lumaisle-lut:CC",
            "柯达 NC",
            "Portra",
            "fuji",
            "",
            "/",
        ] {
            assert!(resolve(invalid).is_none(), "{invalid}");
        }
        let count = |q| looks().iter().filter(|v| v.matches(q)).count();
        assert_eq!(count("NC"), 1);
        assert_eq!(count("柯达NC"), 2);
        assert_eq!(count("富士"), 25);
        assert_eq!(count("Kodak"), 30);
        for look in looks() {
            assert_eq!(resolve(&look.id).unwrap().id, look.id);
        }
    }
    #[test]
    fn camera_interpretations_keep_grey_ramps_monotone_and_have_distinct_tints() {
        for look in looks()
            .iter()
            .filter(|l| l.family == "机内拟色" || l.family == "电影")
        {
            let lut = look.table().unwrap();
            let mut last = -1.;
            for i in 0..=255 {
                let c = lut.lookup([i as f32 / 255.; 3]);
                let y = c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722;
                assert!(y >= last, "{} {i}", look.id);
                last = y;
            }
        }
        let sample = |s, y| resolve(s).unwrap().table().unwrap().lookup([y; 3]);
        let cc = sample("CC", 0.24);
        let nc = sample("NC", 0.21);
        let nn = sample("NN", 0.78);
        assert!(cc[2] > cc[0] && nc[1] > nc[0] && nn[0] > nn[2]);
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

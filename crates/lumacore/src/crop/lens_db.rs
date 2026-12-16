//! Lensfun contributors, CC BY-SA 3.0. lensfun-db.txt includes the source
//! revision, attribution, changes and SHA-256 of the upstream XML documents.
//! Only rectilinear PTLens and poly3 distortion models are loaded here.
use super::lens_profile::Profile;
use serde::{Deserialize, Serialize};
use std::{fs::File, io::Read, path::Path, sync::OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    pub id: u32,
    pub mm: f32,
    #[serde(default)]
    pub automatic: bool,
}

#[derive(Deserialize)]
pub struct Lens(
    u32, String, Vec<String>, Vec<String>, f32, f32, Vec<(f32, [f32; 3])>,
);

#[derive(Deserialize)]
struct Catalog {
    profiles: Vec<Lens>,
    cameras: Vec<(String, String, String, f32)>,
}

fn catalog() -> &'static Catalog {
    static DB: OnceLock<Catalog> = OnceLock::new();
    DB.get_or_init(|| serde_json::from_str(include_str!("lensfun-db.txt")).expect("embedded Lensfun data"))
}

pub fn lenses() -> &'static [Lens] { &catalog().profiles }

pub fn find(id: u32) -> Option<&'static Lens> {
    lenses().iter().find(|lens| lens.id() == id)
}

impl Lens {
    pub fn id(&self) -> u32 { self.0 }
    pub fn maker(&self) -> &str { &self.1 }
    pub fn name(&self) -> &str { &self.2[0] }
    pub fn crop_factor(&self) -> f32 { self.4 }
    pub fn range(&self) -> (f32, f32) { (self.6[0].0, self.6.last().unwrap().0) }
    pub fn label(&self) -> String {
        format!("{} · {}×", self.name(), self.crop_factor())
    }

    fn coefficients(&self, mm: f32) -> Option<[f32; 3]> {
        if !mm.is_finite() { return None; }
        let table = &self.6;
        match table.binary_search_by(|row| row.0.total_cmp(&mm)) {
            Ok(i) => Some(table[i].1),
            Err(i) if i > 0 && i < table.len() => {
                let (a, left) = table[i-1];
                let (b, right) = table[i];
                Some(std::array::from_fn(|k| left[k] + (right[k]-left[k]) * ((mm-a)/(b-a))))
            }
            _ => None,
        }
    }

    pub fn manual(&self, mm: f32) -> Option<Setting> {
        self.coefficients(mm)?;
        Some(Setting { id: self.0, mm, automatic: false })
    }
}

impl Setting {
    pub(super) fn profile(self, w: usize, h: usize) -> Option<Profile> {
        let lens = find(self.id)?;
        Profile::rectilinear(lens.coefficients(self.mm)?, w, h, Some(lens.5))
    }
}

fn key(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && *c != '/').map(|c| c.to_ascii_lowercase()).collect()
}

fn maker(s: &str) -> String {
    let value = key(s);
    match value.as_str() {
        "nikoncorporation" => "nikon".into(),
        "olympuscorporation" | "olympusimagingcorp." => "olympus".into(),
        "pentaxcorporation" | "ricohimagingcompany,ltd." => "pentax".into(),
        "leicacameraag" => "leica".into(),
        _ => value,
    }
}

// Reject ambiguous names, unknown bodies, mismatched mounts and sensor
// formats. Do not guess a lens from a focal length or camera brand alone.
fn lookup(make: &str, model: &str, lens_make: Option<&str>, name: &str, mm: f32) -> Option<Setting> {
    let brand = maker(make);
    let camera = key(model);
    let (_,_,mount,crop) = catalog().cameras.iter().find(|(m,c,_,_)| maker(m)==brand && key(c)==camera)?;
    let name = key(name);
    let lens_make = lens_make.map(maker).filter(|s| !s.is_empty());
    let mut matches = lenses().iter().filter(|l| {
        if (l.4/crop-1.).abs() > 0.025 || !l.3.contains(mount) || l.coefficients(mm).is_none() { return false; }
        let lens_brand = maker(l.maker());
        if lens_make.as_ref().is_some_and(|m| *m != lens_brand) { return false; }
        l.2.iter().any(|alias| {
            let normalized = key(alias);
            normalized == name || normalized.strip_prefix(&lens_brand) == Some(name.as_str())
                || name.strip_prefix(&lens_brand) == Some(normalized.as_str())
        })
    });
    let lens = matches.next()?;
    if matches.next().is_some() { return None; }
    Some(Setting {id: lens.id(), mm, automatic:true})
}

fn metadata(data: Vec<u8>) -> Option<Setting> {
    use exif::{In, Tag, Value};
    let exif = exif::Reader::new().read_raw(data).ok()?;
    let field = |tag| exif.get_field(tag, In::PRIMARY).map(|f| &f.value);
    let text = |tag| match field(tag)? {
        Value::Ascii(v) => std::str::from_utf8(v.first()?).ok().map(str::trim),
        _ => None,
    };
    let Value::Rational(v) = field(Tag::FocalLength)? else { return None; };
    let mm = v.first()?.to_f64() as f32;
    lookup(text(Tag::Make)?,text(Tag::Model)?,text(Tag::LensMake),text(Tag::LensModel)?,mm)
}

pub fn detect(path: &Path) -> Option<Setting> {
    if !crate::io::is_raw_path(path) { return None; }
    let mut header = Vec::new();
    File::open(path).ok()?.take(2*1024*1024).read_to_end(&mut header).ok()?;
    match header.get(..4)? {
        b"II*\0" | b"MM\0*" => (),
        b"IIU\0" | b"IIRO" | b"IIRS" => header[2..4].copy_from_slice(b"*\0"),
        _ => return None,
    }
    metadata(header)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_match_requires_lens_body_mount_crop_and_calibrated_focal() {
        let sony = |camera, lens, mm| lookup("SONY",camera,None,lens,mm);
        let gm = sony("ILCE-7M3","FE 24-70mm F2.8 GM",33.5).unwrap();
        assert_eq!(gm.id,569735920);
        assert!(gm.automatic);
        assert!(sony("ILCE-7M3","FE 24-70mm F2.8 GM",71.).is_none());
        assert!(sony("ILCE-7M3","FE 24-70mm",35.).is_none());
        assert!(sony("unlisted","FE 24-70mm F2.8 GM",35.).is_none());
        assert!(sony("ILCE-7M3","Canon EF 50mm f/1.4 USM",50.).is_none());
        assert!(sony("ILCE-6000","FE 24-70mm f/2.8 GM",35.).is_none());
        assert!(lookup("Canon","Canon EOS 5D Mark III",None,"EF50mm f/1.4 USM",50.).is_some());
        assert!(lookup("Fujifilm","X-T5",None,"XF18-55mmF2.8-4 R LM OIS",23.6).is_some());
        assert!(detect(Path::new("test.jpeg")).is_none());
    }

    #[test]
    fn standard_exif_matches_only_an_unambiguous_camera_and_lens() {
        // Minimal little-endian TIFF with EXIF focal length and lens model.
        let mut tiff = b"II*\0\x08\0\0\0".to_vec();
        let tag = |out:&mut Vec<u8>, id:u16, typ:u16, count:u32, value:u32| {
            out.extend(id.to_le_bytes());
            out.extend(typ.to_le_bytes());
            out.extend(count.to_le_bytes());
            out.extend(value.to_le_bytes());
        };
        tiff.extend(3u16.to_le_bytes());
        tag(&mut tiff,0x10f,2,5,80);
        tag(&mut tiff,0x110,2,9,85);
        tag(&mut tiff,0x8769,4,1,50);
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(2u16.to_le_bytes());
        let name = b"FE 24-70mm F2.8 GM\0";
        tag(&mut tiff,0x920a,5,1,94);
        tag(&mut tiff,0xa434,2,name.len() as u32,102);
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(b"SONY\0ILCE-7M3\0");
        tiff.extend(335u32.to_le_bytes());
        tiff.extend(10u32.to_le_bytes());
        tiff.extend(name);
        let s = metadata(tiff.clone()).unwrap();
        assert_eq!((s.id,s.mm),(569735920,33.5));
        tiff.truncate(110);
        assert!(metadata(tiff).is_none());
    }

    #[test]
    fn catalog_covers_brands_without_folding_or_extrapolating() {
        assert!(lenses().len() >= 900);
        for lens in lenses() {
            let (lo,hi) = lens.range();
            assert!(lens.manual(hi+1.).is_none());
            assert!(lens.manual(f32::NAN).is_none());
            let p = lens.manual((lo+hi)*0.5).unwrap().profile(600,400).unwrap();
            let mut prev=0.;
            for i in 1..=100 {
                let x=299.5*i as f32/100.;
                let s=p.scale(x,x/1.5);
                assert!(s*x>prev && s*x<300.1,"{}",lens.name());
                prev=s*x;
            }
        }
    }
}

//! Capture data for local filtering, per-camera defaults and exposure matching.
//! EXIF is optional. Invalid and missing values must not act as real exposure data.
use exif::{In, Tag, Value};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufReader, Read},
    path::Path,
};

#[derive(Default, Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Capture {
    pub taken_at_unix: Option<i64>,
    pub iso: Option<u32>,
    pub exposure_s: Option<f64>,
    pub f_number: Option<f32>,
    pub focal_mm: Option<f32>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub date: Option<String>,
}
impl Capture {
    /// Prefer headers on the original, filling gaps only from the imported record.
    pub fn with_fallback(mut self, other: Option<&Self>) -> Self {
        if let Some(d) = other {
            self.taken_at_unix = self.taken_at_unix.or(d.taken_at_unix);
            self.iso = self.iso.or(d.iso);
            self.exposure_s = self.exposure_s.or(d.exposure_s);
            self.f_number = self.f_number.or(d.f_number);
            self.focal_mm = self.focal_mm.or(d.focal_mm);
            self.camera = self.camera.or_else(|| d.camera.clone());
            self.lens = self.lens.or_else(|| d.lens.clone());
            self.date = self.date.or_else(|| d.date.clone());
        }
        self
    }
    pub fn read(path: &Path) -> Self {
        Self::parse(path).unwrap_or_default()
    }
    fn parse(path: &Path) -> Option<Self> {
        let mut f = std::fs::File::open(path).ok()?;
        let mut panasonic=false;
        let ex = if path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("rw2") || x.eq_ignore_ascii_case("rwl"))
        {
            let mut header = vec![];
            f.take(2 * 1024 * 1024).read_to_end(&mut header).ok()?;
            if header.starts_with(b"IIU\0") {
                panasonic=true;
                header[2] = 42;
            }
            exif::Reader::new()
                .continue_on_error(true)
                .read_raw(header)
                .or_else(|e| e.distill_partial_result(|_| {}))
                .ok()?
        } else {
            let mut file = BufReader::new(&mut f);
            exif::Reader::new()
                .continue_on_error(true)
                .read_from_container(&mut file)
                .or_else(|e| e.distill_partial_result(|_| {}))
                .ok()?
        };
        let tag = |t| ex.get_field(t, In::PRIMARY).map(|v| &v.value);
        let text = |t| match tag(t)? {
            Value::Ascii(v) => {
                let val = String::from_utf8_lossy(v.first()?)
                    .trim()
                    .chars()
                    .filter(|v| !v.is_control())
                    .take(120)
                    .collect::<String>();
                (!val.is_empty()).then_some(val)
            }
            _ => None,
        };
        let positive = |t| match tag(t)? {
            Value::Rational(v) => Some(v.first()?.to_f64()).filter(|v| v.is_finite() && *v > 0.),
            v => v.get_uint(0).filter(|n| *n > 0).map(f64::from),
        };
        let iso = [
            Tag::ISOSpeed,
            Tag::PhotographicSensitivity,
            Tag::StandardOutputSensitivity,
            Tag::RecommendedExposureIndex,
        ]
        .into_iter()
        .filter_map(|t| tag(t)?.get_uint(0))
        .find(|&v| v > 0 && v != 65535)
        // RW2 primary IFD has a separate ISO tag, absent from standard EXIF
        // on the DC-S5. The same tag ID in other IFDs has unrelated meanings.
        .or_else(||{
            if panasonic{
                tag(Tag(exif::Context::Tiff,0x17))?.get_uint(0).filter(|&v|v>0&&v!=65535)
            }else{None}
        });
        Some(Self {
            iso,
            exposure_s: positive(Tag::ExposureTime),
            f_number: positive(Tag::FNumber).map(|v| v as f32),
            focal_mm: positive(Tag::FocalLength).map(|v| v as f32),
            camera: text(Tag::Model),
            lens: text(Tag::LensModel).or_else(||{
                if panasonic && crate::crop::lens_profile::detect_details(path).is_some(){
                    Some("LUMIX S 20-60/F3.5-5.6".into())
                }else{None}
            }),
            date: text(Tag::DateTimeOriginal).or_else(|| text(Tag::DateTime)),
            ..Self::default()
        })
    }
    /// log2 of relative recorded brightness for the same incident light.
    pub fn capture_stops(&self) -> Option<f32> {
        let (s, iso, f) = (self.exposure_s?, self.iso?, self.f_number?);
        if !(0.000001..=7200.).contains(&s)
            || !(1..=10_000_000).contains(&iso)
            || !(0.3..=512.).contains(&f)
        {
            return None;
        }
        Some((s * f64::from(iso) / 100. / f64::from(f).powi(2)).log2() as f32)
    }
    /// Estimated increase in noise with ISO, long exposures and exposure lift.
    /// A suggested starting value only. Never silently enabled.
    pub fn denoise_hint(&self, lift_ev: f32) -> Option<u8> {
        let iso = self.iso.filter(|x| (1..=10_000_000).contains(x))?;
        let time = self
            .exposure_s
            .filter(|v| (0.000001..=7200.).contains(v))
            .unwrap_or(0.1);
        let stops = (iso as f32 / 100.).log2().max(0.) + lift_ev.clamp(0., 4.);
        let slow = (time.max(1.).log2() as f32 * 1.6).min(10.);
        Some((6. + stops * 7. + slow).round().clamp(5., 78.) as u8)
    }
    pub fn description(&self) -> String {
        let mut out = Vec::new();
        if let Some(m) = &self.camera {
            out.push(m.clone());
        }
        if let Some(m) = &self.lens {
            out.push(m.clone());
        }
        if let Some(n) = self.focal_mm {
            out.push(format!("{n:.0} mm"))
        }
        if let Some(n) = self.f_number {
            out.push(format!("ƒ/{n:.1}"))
        }
        if let Some(t) = self.exposure_s.filter(|n| n.is_finite() && *n > 0.) {
            out.push(if t <= 0.25 {
                format!("1/{:.0} s", 1. / t)
            } else {
                format!("{t:.2} s")
            })
        }
        if let Some(n) = self.iso {
            out.push(format!("ISO {n}"))
        }
        out.join("  ·  ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rw2_iso_in_the_primary_ifd_does_not_leak_to_tiff(){
        let root=std::env::temp_dir().join(format!("lumaisle-rw2-tag-{}",std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let src=root.join("test.RW2");
        let mut data=[73u8,73,85,0,8,0,0,0,1,0,23,0,3,0,1,0,0,0,0,25,0,0,0,0,0,0];
        std::fs::write(&src,data).unwrap();
        assert_eq!(Capture::read(&src).iso,Some(6400));
        data[2]=42;
        std::fs::write(&src,data).unwrap();
        assert_eq!(Capture::read(&src).iso,None);
        std::fs::remove_file(src).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn total_exposure_uses_all_three_camera_controls() {
        let a = Capture {
            iso: Some(400),
            f_number: Some(4.),
            exposure_s: Some(0.004),
            ..Default::default()
        };
        for (iso, aperture, time, expected) in [
            (800, 4., 0.004, 1.),
            (400, 2., 0.004, 2.),
            (800, 4., 0.002, 0.),
            (400, 4., 0.002, -1.),
        ] {
            let b = Capture {
                iso: Some(iso),
                f_number: Some(aperture),
                exposure_s: Some(time),
                ..Default::default()
            };
            assert!(
                (b.capture_stops().unwrap() - a.capture_stops().unwrap() - expected).abs()
                    < 0.00001
            );
        }
        assert!(Capture::default().capture_stops().is_none());
        assert!(Capture {
            exposure_s: Some(f64::NAN),
            ..a.clone()
        }
        .capture_stops()
        .is_none());
        assert!(Capture {
            f_number: Some(0.),
            ..a.clone()
        }
        .capture_stops()
        .is_none());
        assert!(a.denoise_hint(2.) > a.denoise_hint(0.));
        assert_eq!(
            Capture {
                iso: Some(200),
                ..Default::default()
            }
            .with_fallback(Some(&a))
            .iso,
            Some(200)
        );
    }
}

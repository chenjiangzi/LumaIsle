//! Cropping: a rectangle in fractions of the upright source plus quarter turns and flips.
//! Fractions travel between the small working image and the full size export unchanged.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::image::ImageF;
use crate::color;

pub mod lens_profile;
pub mod lens_db;

fn no_profile(mm: &u16) -> bool {
    *mm == 0
}

fn disabled(flag: &bool) -> bool {
    !*flag
}

fn neutral_geometry(values: &[f32; 3]) -> bool {
    *values == [0.0; 3]
}

fn neutral_lens(values: &[f32; 4]) -> bool {
    *values == [0.0; 4]
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Crop {
    /// left edge, top edge, width and height as fractions of the upright source (0..1)
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// quarter turns to the right, applied after the cut: 0..=3
    pub rotation: u8,
    pub flip_h: bool,
    pub flip_v: bool,
    /// width / height of the photo the rectangle was drawn on; 0 fits any
    pub source_aspect: f32,
    /// Horizontal and vertical perspective (-100..100) and clockwise angle (degrees).
    #[serde(skip_serializing_if = "neutral_geometry")]
    pub geometry: [f32; 3],
    /// Manual distortion, red/cyan and blue/yellow radial shifts, corner light (-100..100).
    #[serde(skip_serializing_if = "neutral_lens")]
    pub lens: [f32; 4],
    /// Opt-in DC-S5 / Lumix S 20-60mm correction, in whole millimetres.
    #[serde(skip_serializing_if = "no_profile")]
    pub lumix_mm: u16,
    /// Optional lateral chromatic aberration correction, requires lumix_mm.
    #[serde(skip_serializing_if = "disabled")]
    pub lumix_tca: bool,
    /// F-number in tenths for vignetting correction, zero disables it.
    #[serde(skip_serializing_if = "no_profile")]
    pub lumix_aperture: u16,
    /// Generic RAW lens calibration. None keeps the previous rendering path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens_db: Option<lens_db::Setting>,
}

impl Default for Crop {
    fn default() -> Self {
        Self::FULL
    }
}

impl Crop {
    pub const FULL: Crop = Crop { x: 0.0, y: 0.0, w: 1.0, h: 1.0, rotation: 0, flip_h: false, flip_v: false, source_aspect: 0.0, geometry: [0.0; 3], lens: [0.0; 4], lumix_mm: 0, lumix_tca: false, lumix_aperture: 0, lens_db: None };

    pub fn bind_lens(&mut self, path: &std::path::Path) {
        if self.lumix_mm == 0 && self.lens_db.is_none() { return; }
        if self.lens_db.is_some_and(|s| !s.automatic) {
            self.select_lens(self.lens_db.filter(|s| crate::io::is_raw_path(path)
                && lens_db::find(s.id).and_then(|l| l.manual(s.mm)).is_some()));
            return;
        }
        self.lens_db = None;
        if self.lumix_mm == 0 { self.lumix_mm = u16::MAX; }
        self.resolve_lumix(lens_profile::detect_details(path));
        if self.lumix_mm == 0 { self.lens_db = lens_db::detect(path); }
    }

    pub fn select_lens(&mut self, setting: Option<lens_db::Setting>) {
        self.lumix_mm = 0;
        self.lumix_tca = false;
        self.lumix_aperture = 0;
        self.lens_db = setting;
    }

    /// Rebind an enabled profile after switching files, preserving the chosen
    /// corrections but never borrowing another photograph's focal or aperture.
    pub fn resolve_lumix(&mut self, detected: Option<(u16, u16)>) {
        if self.lumix_mm == 0 { return; }
        let (mm, aperture) = detected.unwrap_or_default();
        self.lumix_mm = mm;
        self.lumix_tca &= mm != 0;
        if self.lumix_aperture != 0 { self.lumix_aperture = aperture; }
    }

    pub fn is_identity(&self) -> bool {
        self.rotation % 4 == 0
            && neutral_geometry(&self.geometry)
            && neutral_lens(&self.lens)
            && no_profile(&self.lumix_mm)
            && self.lens_db.is_none()
            && !self.flip_h
            && !self.flip_v
            && self.x.abs() < 1e-6
            && self.y.abs() < 1e-6
            && (self.w - 1.0).abs() < 1e-6
            && (self.h - 1.0).abs() < 1e-6
    }

    /// The rectangle in pixels on an image of §width§ × §height§, kept inside and at least one
    /// pixel in each direction: (left, top, width, height).
    pub fn pixel_rect(&self, width: usize, height: usize) -> (usize, usize, usize, usize) {
        if width == 0 || height == 0 {
            return (0, 0, 0, 0);
        }
        let (fw, fh) = (width as f32, height as f32);
        let cx = if self.x.is_finite() { self.x } else { 0.0 };
        let cy = if self.y.is_finite() { self.y } else { 0.0 };
        let cw = if self.w.is_finite() { self.w } else { 1.0 };
        let ch = if self.h.is_finite() { self.h } else { 1.0 };
        let x0 = (cx.max(0.0) * fw).round().clamp(0.0, fw - 1.0);
        let y0 = (cy.max(0.0) * fh).round().clamp(0.0, fh - 1.0);
        let x1 = ((cx + cw).min(1.0) * fw).round().clamp(x0 + 1.0, fw);
        let y1 = ((cy + ch).min(1.0) * fh).round().clamp(y0 + 1.0, fh);
        (x0 as usize, y0 as usize, (x1 - x0) as usize, (y1 - y0) as usize)
    }

    /// The cut-out part of §img§, mirrored and turned as asked.
    pub fn apply(&self, img: &ImageF) -> ImageF {
        if self.is_identity() {
            return img.clone();
        }
        let (x, y, w, h) = self.pixel_rect(img.w, img.h);
        let out = if (neutral_lens(&self.lens) && no_profile(&self.lumix_mm) && self.lens_db.is_none()) || img.n() <= 1 {
            img.crop(x, y, w, h)
        } else {
            self.lens_crop(img, x, y, w, h)
        };
        let out = if self.flip_h { fliph(&out) } else { out };
        let out = if self.flip_v { flipv(&out) } else { out };
        let out = match self.rotation % 4 {
            1 => rotate90(&out),
            2 => rotate180(&out),
            3 => rotate270(&out),
            _ => out,
        };
        if neutral_geometry(&self.geometry) || out.w < 2 || out.h < 2 {
            return out;
        }
        self.rectify(&out)
    }

    /// Compute the lens mapping in full source coordinates. Changing the crop
    /// must not move the optical centre. Only allocate the retained pixels.
    fn lens_crop(&self, img: &ImageF, left: usize, top: usize, w: usize, h: usize) -> ImageF {
        let [distortion, red, blue, light] = self.lens.map(|v| v.clamp(-100., 100.) * 0.01);
        let (cx, cy) = ((img.w - 1) as f32 * 0.5, (img.h - 1) as f32 * 0.5);
        let inv_radius_sq = (cx * cx + cy * cy).recip();
        let profile = lens_profile::Profile::new(
            self.lumix_mm, img.w, img.h, self.lumix_tca, self.lumix_aperture,
        ).or_else(|| self.lens_db.and_then(|s| s.profile(img.w,img.h)));
        let vignette = profile.as_ref().and_then(|p| p.vignette).map(|k| {
            (k, color::srgb_to_lin_lut(), color::lin_to_srgb_sqrt_lut())
        });
        // r' = r(1 + k r²) stays monotone for k > -1/3. Scale to fit when
        // sampling outward so the corners never require an empty border.
        let k = -0.24 * distortion;
        let fit = (1.0 + k.max(0.)).recip();
        let mut out = ImageF::new(w, h);
        out.par_rows_mut().enumerate().for_each(|(y, row)| {
            let dy = (top + y) as f32 - cy;
            for (x, pixel) in row.chunks_exact_mut(3).enumerate() {
                let dx = (left + x) as f32 - cx;
                let r2 = ((dx * dx + dy * dy) * inv_radius_sq).min(1.);
                let scale = (1.0 + k * r2) * fit;
                // Compose both inverse maps, avoiding a second full-frame resampling.
                let map = |s: f32| profile.as_ref().map_or(s, |p| s * p.scale(dx * s, dy * s));
                let sample = |s: f32| crate::liquify::sample(img, cx + dx * s, cy + dy * s);
                let source = map(scale);
                let mut rgb = if k == 0.0 && profile.is_none() { img.get((top + y) * img.w + left + x) } else { sample(source) };
                let [r, b] = profile.as_ref().map_or([1.; 2], |p| p.chromatic_scale(dx * source, dy * source));
                // Keep green fixed. At full strength the colour planes change
                // magnification by 0.4%, independently of preview resolution.
                let plane = |offset: f32| if offset == 0. { source } else { map(scale * (1. + offset * 0.004)) };
                if red != 0.0 || r != 1. { rgb[0] = sample(plane(red) * r)[0]; }
                if blue != 0.0 || b != 1. { rgb[2] = sample(plane(blue) * b)[2]; }
                if let Some(([k1, k2, k3], linear, srgb)) = vignette {
                    // PA uses the source corner as unit radius. RawDevelop has
                    // already applied sRGB gamma, so compensate in linear light.
                    let t = (r2 * source * source).min(1.);
                    let gain = (1. + t * (k1 + t * (k2 + t * k3))).recip();
                    if gain > 1. {
                        for v in &mut rgb {
                            let corrected = color::srgb_to_lin_with(linear, *v) * gain;
                            *v = color::lin_to_srgb_with(srgb, corrected.clamp(0., 1.));
                        }
                    }
                }
                if light != 0.0 {
                    for v in &mut rgb {
                        *v += light * r2 * *v * (1.0 - *v);
                    }
                }
                pixel.copy_from_slice(&rgb);
            }
        });
        out
    }

    /// Inverse homography in centred coordinates. Bound the scale at all four
    /// corners to keep the whole output inside the image without black edges.
    fn rectify(&self, img: &ImageF) -> ImageF {
        let [horizontal, vertical, angle] = self.geometry;
        let kx = horizontal.clamp(-100., 100.) * 0.003;
        let ky = vertical.clamp(-100., 100.) * 0.003;
        let (s, c) = angle.clamp(-45., 45.).to_radians().sin_cos();
        let (cx, cy) = ((img.w - 1) as f32 * 0.5, (img.h - 1) as f32 * 0.5);
        let transform = |x: f32, y: f32| (c * x + s * y, c * y - s * x, kx * x / cx + ky * y / cy);
        let mut scale = 1.0_f32;
        for x in [-cx, cx] {
            for y in [-cy, cy] {
                let (u, v, z) = transform(x, y);
                scale = scale.max((u.abs() / cx).max(v.abs() / cy) - z);
            }
        }
        let mut out = ImageF::new(img.w, img.h);
        out.data.par_chunks_mut(3 * img.w).enumerate().for_each(|(y, row)| {
            for (x, pixel) in row.chunks_exact_mut(3).enumerate() {
                let (u, v, z) = transform(x as f32 - cx, y as f32 - cy);
                let inv = (scale + z).recip();
                pixel.copy_from_slice(&crate::liquify::sample(img, cx + u * inv, cy + v * inv));
            }
        });
        out
    }

    /// width / height of the result
    pub fn output_aspect(&self) -> f32 {
        let source = if self.source_aspect > 0.0 { self.source_aspect } else { 1.0 };
        let aspect = (self.w.max(1e-6) * source) / self.h.max(1e-6);
        if self.rotation % 2 == 1 {
            1.0 / aspect
        } else {
            aspect
        }
    }

    /// Whether the crop was drawn on a photo with this width / height.
    pub fn fits(&self, aspect: f32) -> bool {
        self.source_aspect <= 0.0 || (self.source_aspect - aspect).abs() <= 0.01 * aspect.max(1e-6)
    }

    /// The largest centred rectangle with width / height §aspect§ on a photo with width /
    /// height §source_aspect§.
    pub fn centred(aspect: f32, source_aspect: f32) -> Crop {
        if !aspect.is_finite() || !source_aspect.is_finite() || aspect <= 0.0 || source_aspect <= 0.0 {
            return Crop { source_aspect: source_aspect.max(0.0), ..Crop::FULL };
        }
        let (x, y, w, h) = if aspect >= source_aspect {
            (0.0, (1.0 - source_aspect / aspect) / 2.0, 1.0, source_aspect / aspect)
        } else {
            ((1.0 - aspect / source_aspect) / 2.0, 0.0, aspect / source_aspect, 1.0)
        };
        Crop { x, y, w, h, source_aspect, ..Crop::FULL }
    }
}

/// Crop ratios of the original app: 自由, 原图 (Some(0.0)), the common ratios and the ID photo
/// sizes in millimetres.
pub const ASPECTS: &[(&str, Option<f32>)] = &[
    ("自由", None),
    ("原图", Some(0.0)),
    ("1:1", Some(1.0)),
    ("4:3", Some(4.0 / 3.0)),
    ("3:4", Some(3.0 / 4.0)),
    ("3:2", Some(3.0 / 2.0)),
    ("2:3", Some(2.0 / 3.0)),
    ("16:9", Some(16.0 / 9.0)),
    ("9:16", Some(9.0 / 16.0)),
    ("1寸 25×35", Some(25.0 / 35.0)),
    ("2寸 35×49", Some(35.0 / 49.0)),
    ("小2寸 35×45", Some(35.0 / 45.0)),
    ("大1寸 33×48", Some(33.0 / 48.0)),
];

/// A quarter turn to the right.
pub fn rotate90(img: &ImageF) -> ImageF {
    let (w, h) = (img.w, img.h);
    let mut out = ImageF::new(h, w);
    out.par_rows_mut().enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(3).enumerate() {
            o.copy_from_slice(&img.get((h - 1 - x) * w + y));
        }
    });
    out
}

/// Three quarter turns to the right, that is one to the left.
pub fn rotate270(img: &ImageF) -> ImageF {
    let (w, h) = (img.w, img.h);
    let mut out = ImageF::new(h, w);
    out.par_rows_mut().enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(3).enumerate() {
            o.copy_from_slice(&img.get(x * w + (w - 1 - y)));
        }
    });
    out
}

pub fn rotate180(img: &ImageF) -> ImageF {
    let (w, h) = (img.w, img.h);
    let mut out = ImageF::new(w, h);
    out.par_rows_mut().enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(3).enumerate() {
            o.copy_from_slice(&img.get((h - 1 - y) * w + (w - 1 - x)));
        }
    });
    out
}

/// Left and right exchanged.
pub fn fliph(img: &ImageF) -> ImageF {
    let mut out = img.clone();
    let n = out.w;
    out.par_rows_mut().for_each(|row| {
        for i in 0..n / 2 {
            for c in 0..3 {
                row.swap(i * 3 + c, (n - 1 - i) * 3 + c);
            }
        }
    });
    out
}

/// Top and bottom exchanged.
pub fn flipv(img: &ImageF) -> ImageF {
    let mut out = img.clone();
    let stride = out.w * 3;
    for y in 0..out.h / 2 {
        let split = (out.h - 1 - y) * stride;
        let (front, back) = out.data.split_at_mut(split);
        front[y * stride..y * stride + stride].swap_with_slice(&mut back[..stride]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(w: usize, h: usize) -> ImageF {
        ImageF::from_vec(w, h, (0..w * h).flat_map(|i| [i as f32, (i % 7) as f32, 0.5]).collect())
    }

    fn at(img: &ImageF, x: usize, y: usize) -> [f32; 3] {
        img.get(y * img.w + x)
    }

    #[test]
    fn generic_lens_profiles_are_raw_only_crop_aligned_and_persistent() {
        let image = ramp(181,121);
        let mut crop = Crop::FULL;
        let setting = lens_db::find(569735920).unwrap().manual(32.5).unwrap();
        crop.select_lens(Some(setting));
        assert!(!crop.is_identity());
        let corrected = crop.apply(&image);
        assert_ne!(corrected.data,image.data);
        assert_eq!(at(&corrected,90,60),at(&image,90,60));
        let cut = Crop {x:0.11,y:0.07,w:0.58,h:0.70,rotation:1, ..Crop::FULL};
        assert_eq!(cut.apply(&corrected).data,Crop {lens_db:Some(setting),..cut}.apply(&image).data);
        assert_eq!(serde_json::from_str::<Crop>(&serde_json::to_string(&crop).unwrap()).unwrap(),crop);
        crop.bind_lens(std::path::Path::new("existing.jpeg"));
        assert_eq!(crop,Crop::FULL);
        assert!(!serde_json::to_string(&crop).unwrap().contains("lens_db"));
    }

    #[test]
    fn lumix_profile_roundtrips_and_stays_in_source_space() {
        let img = ramp(151, 101);
        let profile = Crop { lumix_mm: 30, ..Crop::FULL };
        let full = profile.apply(&img);
        assert_ne!(full.data, img.data);
        assert_eq!(at(&full, 75, 50), at(&img, 75, 50));
        let cut = Crop { x: 0.1, w: 0.55, rotation: 1, ..Crop::FULL };
        assert_eq!(Crop { lumix_mm: 30, ..cut }.apply(&img).data, cut.apply(&full).data);
        assert!(!serde_json::to_string(&cut).unwrap().contains("lumix_mm"));
        assert_eq!(serde_json::from_str::<Crop>(&serde_json::to_string(&profile).unwrap()).unwrap(),profile);
    }

    #[test]
    fn lumix_correction_rebinds_on_sync_and_preserves_legacy_projects() {
        let mut crop: Crop = serde_json::from_str(r#"{"lumix_mm":30}"#).unwrap();
        crop.resolve_lumix(Some((20, 90)));
        assert_eq!(crop, Crop { lumix_mm: 20, ..Crop::FULL });
        let old = serde_json::to_string(&crop).unwrap();
        assert!(!old.contains("lumix_tca") && !old.contains("lumix_aperture"));
        crop.lumix_tca = true;
        crop.lumix_aperture = 90;
        crop.resolve_lumix(Some((60, 56)));
        assert_eq!(crop.lumix_mm, 60);
        assert_eq!(crop.lumix_aperture, 56);
        assert!(crop.lumix_tca);
        assert_eq!(serde_json::from_str::<Crop>(&serde_json::to_string(&crop).unwrap()).unwrap(), crop);
        crop.resolve_lumix(None);
        assert_eq!(crop, Crop::FULL);
    }

    #[test]
    fn lumix_separates_channels_and_corrects_falloff_in_linear_light() {
        let img = ImageF::from_vec(151, 101, (0..151 * 101).flat_map(|i| [(i % 151) as f32 / 300.; 3]).collect());
        let profile = Crop { lumix_mm: 30, ..Crop::FULL };
        let base = profile.apply(&img);
        let tca = Crop { lumix_tca: true, ..profile }.apply(&img);
        let [r, g, b] = at(&tca, 110, 50);
        assert_eq!(g, at(&base, 110, 50)[1]);
        assert!(r > g && g > b);
        let flat = ImageF::from_vec(151, 101, vec![0.3; 151 * 101 * 3]);
        let full = Crop { lumix_tca: true, lumix_aperture: 42, ..profile };
        let result = full.apply(&flat);
        assert_eq!(at(&result, 75, 50), [0.3; 3]);
        let s = lens_profile::Profile::new(30, 151, 101, false, 0).unwrap().scale(75., 50.);
        let t = s*s;
        let expected = color::srgb_to_linear(0.3) / (1. - 0.7321753*t + 0.3448017*t*t - 0.1303305*t*t*t);
        let corner = at(&result, 150, 100);
        assert!((color::srgb_to_linear(corner[0]) - expected).abs() < 1e-5);
        assert_eq!(corner, [corner[0]; 3]);
        let cut = Crop { x: 0.25, w: 0.4, rotation: 1, flip_h: true, ..Crop::FULL };
        assert_eq!(Crop { x: cut.x, w: cut.w, rotation: 1, flip_h: true, ..full }.apply(&img).data,
                   cut.apply(&full.apply(&img)).data);
    }

    #[test]
    fn manual_lens_correction_preserves_centre_and_separates_colour_planes() {
        let input = ImageF::from_vec(101, 61, (0..101 * 61).flat_map(|i| [(i % 101) as f32 / 100.; 3]).collect());
        let apply = |lens| Crop { lens, ..Crop::FULL }.apply(&input);
        let pixel = at(&input, 80, 30);
        let shifts = apply([0., 100., -100., 0.]);
        let [r, g, b] = at(&shifts, 80, 30);
        assert!(r > g && g > b);
        assert_eq!(g, pixel[1]);
        assert_eq!(at(&shifts, 50, 30), at(&input, 50, 30));
        assert!(at(&apply([100., 0., 0., 0.]), 100, 60)[0] < 0.9);
        assert!(at(&apply([-100., 0., 0., 0.]), 80, 30)[0] < pixel[0]);
        let lifted = apply([0., 0., 0., 80.]);
        assert_eq!(at(&lifted, 50, 30), at(&input, 50, 30));
        assert!(at(&lifted, 80, 30)[0] > pixel[0]);
        assert!(lifted.data.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn lens_mapping_precedes_crop_flip_rotation_and_perspective_and_round_trips() {
        let mut img = ramp(91, 73);
        for v in &mut img.data { *v /= 91. * 73.; }
        let lens = [48., -50., 31., 28.];
        let correction = Crop { lens, ..Crop::FULL };
        let frame = Crop { x: 0.13, y: 0.31, w: 0.4, h: 0.6, flip_h: true, rotation: 1,
            geometry: [-18., 12., 3.], ..Crop::FULL };
        let combined = Crop { lens, ..frame };
        let json = serde_json::to_string(&combined).unwrap();
        assert_eq!(serde_json::from_str::<Crop>(&json).unwrap(), combined);
        assert!(!serde_json::to_string(&frame).unwrap().contains("lens"));
        let old: Crop = serde_json::from_str("{}").unwrap();
        assert_eq!(old.lens, [0.; 4]);
        assert_eq!(old.apply(&img).data, img.data);
        assert_eq!(combined.apply(&img).data, frame.apply(&correction.apply(&img)).data);
        let single = ramp(1, 1);
        assert_eq!(correction.apply(&single).data, single.data);
    }

    #[test]
    fn geometry_has_no_border_and_keeps_centre_and_legacy_json() {
        let original = ramp(17, 11);
        let old = serde_json::to_string(&Crop::FULL).unwrap();
        assert!(!old.contains("geometry"));
        let mut crop: Crop = serde_json::from_str(&old).unwrap();
        assert!(crop.is_identity());
        crop.geometry = [-48., 72., 11.];
        let result = crop.apply(&original);
        assert_eq!((result.w, result.h), (17, 11));
        assert_eq!(result.get(5 * 17 + 8), original.get(5 * 17 + 8));
        assert_ne!(result.get(0), original.get(0));
        let mut white = ImageF::new(23, 51);
        white.data.fill(1.);
        assert!(crop.apply(&white).data.iter().all(|v| *v == 1.0));
    }

    #[test]
    fn quarter_turns_and_mirrors_follow_their_definitions() {
        // 4 wide, 2 high; each pixel carries its index
        let img = ramp(4, 2);
        let r = rotate90(&img);
        assert_eq!((r.w, r.h), (2, 4));
        assert_eq!(at(&r, 1, 0), at(&img, 0, 0), "the top row of the source becomes the right column");
        assert_eq!(at(&r, 0, 3), at(&img, 3, 1));
        let l = rotate270(&img);
        assert_eq!((l.w, l.h), (2, 4));
        assert_eq!(at(&l, 0, 0), at(&img, 3, 0), "the top row of the source becomes the left column");
        assert_eq!(at(&l, 1, 3), at(&img, 0, 1));
        let half = rotate180(&img);
        assert_eq!((half.w, half.h), (4, 2));
        assert_eq!(at(&half, 3, 1), at(&img, 0, 0));
        let h = fliph(&img);
        assert_eq!(at(&h, 0, 0), at(&img, 3, 0));
        assert_eq!(at(&h, 1, 1), at(&img, 2, 1));
        let v = flipv(&img);
        assert_eq!(at(&v, 1, 1), at(&img, 1, 0));
    }

    #[test]
    fn crop_takes_the_rectangle_then_turns_it() {
        let img = ramp(6, 4);
        assert!(Crop::FULL.is_identity());
        assert_eq!(Crop::FULL.apply(&img).data, img.data);
        let c = Crop { x: 0.5, y: 0.5, w: 0.5, h: 0.5, ..Crop::FULL };
        assert_eq!(c.pixel_rect(6, 4), (3, 2, 3, 2));
        let out = c.apply(&img);
        assert_eq!((out.w, out.h), (3, 2));
        assert_eq!(at(&out, 0, 0), at(&img, 3, 2));
        let turned = Crop { rotation: 1, ..c }.apply(&img);
        assert_eq!((turned.w, turned.h), (2, 3));
        assert_eq!(at(&turned, 1, 0), at(&img, 3, 2));
        // a rectangle reaching past the edge stops at it, one pixel at least
        let edge = Crop { x: 0.9, y: -0.5, w: 0.5, h: 0.2, ..Crop::FULL };
        assert_eq!(edge.pixel_rect(10, 10), (9, 0, 1, 1));
    }

    #[test]
    fn aspect_presets_are_centred_and_only_fit_their_own_photo() {
        let square = Crop::centred(1.0, 1.5);
        assert!((square.w - 2.0 / 3.0).abs() < 1e-6 && square.h == 1.0, "{square:?}");
        assert!((square.x - 1.0 / 6.0).abs() < 1e-6);
        let wide = Crop::centred(2.0, 1.5);
        assert!(wide.w == 1.0 && (wide.h - 0.75).abs() < 1e-6);
        assert!((square.output_aspect() - 1.0).abs() < 1e-6);
        assert!((wide.output_aspect() - 2.0).abs() < 1e-6);
        assert!(square.fits(1.5) && !square.fits(1.0));
        assert!(Crop::FULL.fits(1.0) && Crop::FULL.fits(2.0));
        let turned = Crop { rotation: 1, ..wide };
        assert!((turned.output_aspect() - 0.5).abs() < 1e-6, "a quarter turn swaps the ratio");
    }
}

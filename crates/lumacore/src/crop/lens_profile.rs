//! Optional full-frame Panasonic DC-S5 + LUMIX S 20-60/F3.5-5.6 corrections.
//! The coefficient tables are adaptations of the Lensfun contributors'
//! mil-panasonic.xml, rows 2843–2920, CC BY-SA 3.0, extracted as Rust constants.
//! https://github.com/lensfun/lensfun/blob/master/data/db/mil-panasonic.xml#L2843
//! https://creativecommons.org/licenses/by-sa/3.0/
//! Source SHA-256 eb5f01f33e65721f3900786d5970c7e220dd042aaa56968be33c009a358ff3c5.

use std::{fs::File, io::Read, path::Path};

const CALIBRATION: &[(u16, [f32; 3])] = &[
    (20, [ 0.02161, -0.03781, -0.08584]),
    (22, [ 0.01670, -0.03241, -0.05843]),
    (26, [ 0.00766, -0.01190, -0.04346]),
    (28, [ 0.00868, -0.01378, -0.03002]),
    (30, [ 0.00649, -0.00331, -0.03731]),
    (32, [ 0.00319,  0.00809, -0.04183]),
    (34, [ 0.00519, -0.00482, -0.00339]),
    (36, [ 0.00091,  0.01028, -0.01714]),
    (48, [-0.00407,  0.02318, -0.01600]),
    (50, [-0.00208,  0.01335, -0.00090]),
    (52, [-0.00309,  0.01833, -0.00661]),
    (54, [-0.00502,  0.02335, -0.01118]),
    (56, [-0.00280,  0.01349,  0.00276]),
    (58, [-0.00635,  0.02512, -0.00841]),
    (60, [ 0.00073,  0.00283,  0.01141]),
];

// Lensfun poly3: focal length, [br, vr, bb, vb]. Both c terms are zero.
const TCA: &[(u16, [f32; 4])] = &[
    (20, [-0.0002213,  1.0005613,  0.0002051,  0.9996489]),
    (30, [-0.0001574,  1.0004476,  0.0001663,  0.9996304]),
    (40, [-0.0001217,  1.0003879,  0.0001076,  0.9996851]),
    (50, [-0.0000349,  1.0001625,  0.0000365,  0.9998303]),
    (60, [-0.0000051,  0.9999464, -0.0000079,  1.0000343]),
];

// Lensfun PA: focal length, ten times F-number, [k1, k2, k3]. The two
// calibration distances (10 and 1000 metres) have identical coefficients.
const VIGNETTE: &[(u16, u16, [f32; 3])] = &[
    (20,  35, [-0.8703127,  0.1721043, -0.1557695]),
    (20,  50, [-0.8195091,  0.8025340, -0.7204811]),
    (20,  71, [-0.8282593,  0.7631383, -0.5829489]),
    (20, 100, [-0.7517780,  0.4712262, -0.3202889]),
    (20, 220, [-0.6579222,  0.1155808, -0.0009902]),
    (30,  42, [-0.7321753,  0.3448017, -0.1303305]),
    (30,  56, [-0.4431010,  0.0490695, -0.0241170]),
    (30,  80, [-0.4364995, -0.0049824,  0.0703873]),
    (30, 110, [-0.4327368, -0.0107871,  0.0729477]),
    (30, 220, [-0.4321739, -0.0120603,  0.0743597]),
    (40,  48, [-0.5983906,  0.3110024, -0.1356595]),
    (40,  63, [-0.3217003,  0.0320797, -0.0412779]),
    (40,  90, [-0.3025164, -0.0628662,  0.0767406]),
    (40, 130, [-0.3009036, -0.0635887,  0.0755175]),
    (40, 220, [-0.2981672, -0.0685754,  0.0778481]),
    (50,  53, [-0.4966025,  0.2767030, -0.1281888]),
    (50,  71, [-0.2457469,  0.0347697, -0.0381128]),
    (50, 100, [-0.2206242, -0.0659870,  0.0597023]),
    (50, 140, [-0.2175223, -0.0715140,  0.0620776]),
    (50, 220, [-0.2186720, -0.0707804,  0.0619401]),
    (60,  56, [-0.4282362,  0.2649966, -0.1307513]),
    (60,  80, [-0.1615113, -0.0559183,  0.0349449]),
    (60, 110, [-0.1526323, -0.0862390,  0.0606892]),
    (60, 160, [-0.1495149, -0.0935028,  0.0647148]),
    (60, 220, [-0.1460733, -0.1014652,  0.0696847]),
];

fn interpolate<const N: usize>(table: &[(u16, [f32; N])], mm: u16) -> Option<[f32; N]> {
    match table.binary_search_by_key(&mm, |p| p.0) {
        Ok(i) => Some(table[i].1),
        Err(i) if i > 0 && i < table.len() => {
            let (a, l) = table[i-1];
            let (b, r) = table[i];
            let f = (mm - a) as f32 / (b - a) as f32;
            Some(std::array::from_fn(|k| l[k] + f * (r[k] - l[k])))
        }
        _ => None,
    }
}

fn coefficients(mm: u16) -> Option<[f32; 3]> {
    interpolate(CALIBRATION, mm)
}

// Inverse-distance weighting in focal length and reciprocal aperture, as
// described by Lensfun's lfLens::InterpolateVignetting. Collapse the duplicate
// distance axis because this profile has no measured distance dependence.
fn vignette(mm: u16, aperture: u16) -> Option<[f32; 3]> {
    if !(20..=60).contains(&mm) || !(35..=220).contains(&aperture) { return None; }
    let mut sum = [0.; 3];
    let mut total = 0.;
    for &(f, a, terms) in VIGNETTE {
        if (f, a) == (mm, aperture) { return Some(terms); }
        let df = (f as f32 - mm as f32) / 40.;
        let da = 40. / a as f32 - 40. / aperture as f32;
        let weight = (df*df + da*da).powf(-1.75);
        for i in 0..3 { sum[i] += weight * terms[i]; }
        total += weight;
    }
    Some(sum.map(|v| v / total))
}

pub(super) struct Profile {
    abc: [f32; 3],
    inv_radius: f32,
    fit: f32,
    tca: Option<[f32; 4]>,
    pub(super) vignette: Option<[f32; 3]>,
}

impl Profile {
    // Hugin normalization: radius one reaches the midpoint of the long edge.
    // https://lensfun.github.io/manual/latest/group__Lens.html
    fn factor(&self, r: f32) -> f32 {
        let [a,b,c] = self.abc;
        ((a*r + b)*r + c)*r + (1. - a - b - c)
    }

    pub(super) fn new(mm: u16, w: usize, h: usize, tca: bool, aperture: u16) -> Option<Self> {
        let abc = coefficients(mm)?;
        let mut p = Self::rectilinear(abc, w, h, None)?;
        if tca { p.tca = interpolate(TCA, mm); }
        p.vignette = vignette(mm, aperture);
        Some(p)
    }

    pub(super) fn rectilinear(abc: [f32;3], w: usize, h: usize, aspect: Option<f32>) -> Option<Self> {
        let (short,long) = (w.min(h) as f32, w.max(h) as f32);
        if short < 2. || long > short * 1.6 { return None; }
        let corner = ((long - 1.) / (short - 1.)).hypot(1.);
        let ratio = aspect.map_or(1., |a| a.hypot(1.) / corner);
        let mut p = Self {
            abc, inv_radius: 2. / (short - 1.) * ratio, fit: 1.,
            tca: None, vignette: None,
        };
        // Zoom just enough to keep the outermost corrected pixels in frame.
        let fits = |s: f32| (0..=128).all(|i| {
            let r = 1. + (corner - 1.) * i as f32 / 128.;
            s * p.factor(r*s*ratio) <= 1.
        });
        if !fits(1.) {
            let (mut lo, mut hi) = (0.5,1.);
            for _ in 0..18 {
                let mid = (lo + hi) * 0.5;
                if fits(mid) { lo = mid; } else { hi = mid; }
            }
            p.fit = lo;
        }
        Some(p)
    }

    #[inline]
    pub(super) fn scale(&self, x: f32, y: f32) -> f32 {
        let r = (x*x + y*y).sqrt() * self.inv_radius * self.fit;
        self.fit * self.factor(r)
    }

    /// Like distortion, poly3 uses half the image's short side as unit
    /// radius. Apply to source coordinates after distortion.
    #[inline]
    pub(super) fn chromatic_scale(&self, x: f32, y: f32) -> [f32; 2] {
        let Some([br, vr, bb, vb]) = self.tca else { return [1.; 2]; };
        let r2 = (x*x + y*y) * self.inv_radius * self.inv_radius;
        [br*r2 + vr, bb*r2 + vb]
    }
}

fn u32le(bytes: &[u8], pos: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(pos..pos.checked_add(4)?)?.try_into().ok()?))
}

// Read only the little-endian TIFF data types used by this camera. Offset
// values remain relative to their own TIFF header, including in the JPEG.
fn field(data: &[u8], ifd: usize, tag: u16, kind: u16) -> Option<&[u8]> {
    let src = data.get(ifd..)?;
    let n = u16::from_le_bytes(src.get(..2)?.try_into().ok()?) as usize;
    let entry = src.get(2..2 + n * 12)?.chunks_exact(12).find(|v| v[..2] == tag.to_le_bytes())?;
    if entry[2..4] != kind.to_le_bytes() {return None;}
    let count = u32le(entry,4)? as usize;
    let size = count.checked_mul(match kind { 2 | 7 => 1, 4 => 4, 5 => 8, _ => return None })?;
    if size <= 4 { return entry.get(8..8+size); }
    let start = u32le(entry,8)? as usize;
    data.get(start..start.checked_add(size)?)
}

fn aperture_tenths(value: &[u8]) -> Option<u16> {
    let numerator = u64::from(u32le(value, 0)?) * 10;
    let denominator = u64::from(u32le(value, 4)?);
    if denominator == 0 || numerator % denominator != 0 { return None; }
    let aperture = u16::try_from(numerator / denominator).ok()?;
    (35..=220).contains(&aperture).then_some(aperture)
}

fn metadata(data: &[u8]) -> Option<(u16, u16)> {
    if !data.starts_with(b"II\x55\0") {return None;}
    let root = u32le(data,4)? as usize;
    if field(data,root,0x10f,2)? != b"Panasonic\0" || field(data,root,0x110,2)? != b"DC-S5\0" {return None;}
    let exif = u32le(field(data,root,0x8769,4)?,0)? as usize;
    let focal = field(data,exif,0x920a,5)?;
    let (num,den) = (u32le(focal,0)?,u32le(focal,4)?);
    if den == 0 || num % den != 0 {return None;}
    let mm = u16::try_from(num / den).ok()?;
    coefficients(mm)?;
    let jpeg = field(data,root,0x2e,7)?;
    if !jpeg.starts_with(&[0xff,0xd8,0xff,0xe1]) || jpeg.get(6..12)? != b"Exif\0\0" {return None;}
    let end = 4 + u16::from_be_bytes(jpeg[4..6].try_into().ok()?) as usize;
    let tiff = jpeg.get(12..end)?;
    if !tiff.starts_with(b"II*\0") {return None;}
    let offset = u32le(field(tiff,u32le(tiff,4)? as usize,0x8769,4)?,0)? as usize;
    let maker = field(tiff,offset,0x927c,7)?;
    if !maker.starts_with(b"Panasonic\0\0\0") {return None;}
    let maker_ifd = (maker.as_ptr() as usize - tiff.as_ptr() as usize) + 12;
    let lens = std::str::from_utf8(field(tiff,maker_ifd,0x51,2)?).ok()?;
    if lens.trim_end_matches(['\0',' ']) != "LUMIX S 20-60/F3.5-5.6" { return None; }
    let aperture = field(data, exif, 0x829d, 5).and_then(aperture_tenths).unwrap_or(0);
    Some((mm, aperture))
}

/// Never infer the lens from a filename, body alone or a previously edited image.
pub fn detect(path: &Path) -> Option<u16> {
    detect_details(path).map(|(mm, _)| mm)
}

/// Matching focal length in mm and F-number in tenths (0 when unavailable).
pub fn detect_details(path: &Path) -> Option<(u16, u16)> {
    if !path.extension()?.eq_ignore_ascii_case("rw2") {return None;}
    let mut header = Vec::new();
    File::open(path).ok()?.take(2 * 1024 * 1024).read_to_end(&mut header).ok()?;
    metadata(&header)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recover_aperture_only_from_valid_rational() {
        let value = |n: u32, d: u32| aperture_tenths(&[n.to_le_bytes(), d.to_le_bytes()].concat());
        assert_eq!(value(42, 10), Some(42));
        assert_eq!(value(9, 1), Some(90));
        assert_eq!(value(56, 0), None);
        assert_eq!(value(0, 10), None);
        assert_eq!(value(350, 100), Some(35));
        assert_eq!(value(u32::MAX, 1), None);
        assert_eq!(aperture_tenths(&[0; 7]), None);
    }

    #[test]
    fn chromatic_and_corner_coefficients_follow_calibration() {
        let p = Profile::new(30, 301, 201, true, 42).unwrap();
        let [r, b] = p.chromatic_scale(0., 100.);
        assert!((r - 1.0002902).abs() < 2e-7 && (b - 0.9997967).abs() < 2e-7);
        assert_eq!(p.vignette, Some([-0.7321753, 0.3448017, -0.1303305]));
        let q = Profile::new(30, 2001, 3001, true, 42).unwrap();
        assert_eq!(q.chromatic_scale(1000., 0.), [r, b]);
        assert_eq!(vignette(30, 0), None);
        assert_eq!(vignette(61, 56), None);
        for mm in 20..=60 {
            for aperture in [35, 47, 56, 80, 90, 220] {
                let [a, b, c] = vignette(mm, aperture).unwrap();
                for step in 0..=100 {
                    let t = step as f32 / 100.;
                    let attenuation = 1. + t * (a + t * (b + t*c));
                    assert!((0.14..=1.).contains(&attenuation));
                }
            }
        }
    }

    #[test]
    fn profile_keeps_scale_across_orientations_and_rejects_unknown_focals() {
        assert!(coefficients(0).is_none() && coefficients(19).is_none() && coefficients(61).is_none());
        assert!((coefficients(29).unwrap()[0] - 0.007585).abs() < 1e-6);
        for mm in 20..=60 {
            let small = Profile::new(mm,301,201,false,0).unwrap();
            let portrait = Profile::new(mm,2001,3001,false,0).unwrap();
            assert!((small.factor(1.)-1.).abs()<1e-6);
            assert!((small.scale(80.,40.)-portrait.scale(400.,800.)).abs()<1e-5);
            assert!(small.scale(150.,100.)<=1.00001);
        }
        assert_eq!(metadata(b"II\x55\0\xff\xff\xff\xff"),None);
    }
}

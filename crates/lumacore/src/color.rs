//! Colour-space conversions. Values are in 0..1 unless noted.
use std::sync::OnceLock;

const LUT_N: usize = 4096;

pub(crate) fn srgb_to_lin_lut() -> &'static [f32; LUT_N + 1] {
    static LUT: OnceLock<Box<[f32; LUT_N + 1]>> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = Box::new([0.0f32; LUT_N + 1]);
        for i in 0..=LUT_N {
            let c = i as f32 / LUT_N as f32;
            t[i] = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        }
        t
    })
}

pub(crate) fn lin_to_srgb_sqrt_lut() -> &'static [f32; LUT_N + 1] {
    static LUT: OnceLock<Box<[f32; LUT_N + 1]>> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = Box::new([0.0f32; LUT_N + 1]);
        for i in 0..=LUT_N {
            let u = i as f32 / LUT_N as f32;
            let c = u * u;
            t[i] = if c <= 0.0031308 { c * 12.92 } else { c.powf(1.0 / 2.4) * 1.055 - 0.055 };
        }
        t
    })
}

#[inline(always)]
pub(crate) fn srgb_to_lin_with(lut: &[f32; LUT_N + 1], c: f32) -> f32 {
    if (0.0..=1.0).contains(&c) {
        let t = c * LUT_N as f32;
        let i = (t as usize).min(LUT_N - 1);
        let f = t - i as f32;
        return lut[i] + (lut[i + 1] - lut[i]) * f;
    }
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

#[inline(always)]
pub(crate) fn lin_to_srgb_with(lut: &[f32; LUT_N + 1], c: f32) -> f32 {
    if c <= 0.0031308 {
        return c * 12.92;
    }
    if c <= 1.0 {
        let t = c.sqrt() * LUT_N as f32;
        let i = (t as usize).min(LUT_N - 1);
        let f = t - i as f32;
        return lut[i] + (lut[i + 1] - lut[i]) * f;
    }
    c.powf(1.0 / 2.4) * 1.055 - 0.055
}

#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    srgb_to_lin_with(srgb_to_lin_lut(), c)
}

#[inline]
pub fn linear_to_srgb(c: f32) -> f32 {
    lin_to_srgb_with(lin_to_srgb_sqrt_lut(), c)
}

#[inline(always)]
fn cbrt_fast(x: f32) -> f32 {
    let ax = x.abs();
    if !ax.is_normal() {
        return x.cbrt();
    }
    let y = f32::from_bits(ax.to_bits() / 3 + 0x2a51_7d47);
    let y3 = y * y * y;
    (y * ((y3 + 2.0 * ax) / (2.0 * y3 + ax))).copysign(x)
}

#[inline(always)]
pub(crate) fn rgb_to_oklab_with(lut: &[f32; LUT_N + 1], c: [f32; 3]) -> [f32; 3] {
    linear_to_oklab([srgb_to_lin_with(lut, c[0]), srgb_to_lin_with(lut, c[1]), srgb_to_lin_with(lut, c[2])])
}

#[inline(always)]
pub(crate) fn oklab_to_rgb_with(lut: &[f32; LUT_N + 1], lab: [f32; 3]) -> [f32; 3] {
    let l = oklab_to_linear(lab);
    [
        lin_to_srgb_with(lut, l[0].max(0.0)),
        lin_to_srgb_with(lut, l[1].max(0.0)),
        lin_to_srgb_with(lut, l[2].max(0.0)),
    ]
}

pub const LUMA601: [f32; 3] = [0.299, 0.587, 0.114];
pub const LUMA709: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// OpenCV-style HLS (H in degrees 0..360, L and S in 0..1).
#[inline]
pub fn rgb_to_hls(c: [f32; 3]) -> [f32; 3] {
    let (r, g, b) = (c[0], c[1], c[2]);
    let max = r.max(g.max(b));
    let min = r.min(g.min(b));
    let delta = max - min;
    let l = (max + min) * 0.5;
    if delta <= 1e-7 {
        return [0.0, l, 0.0];
    }
    let denom = (if l < 0.5 { max + min } else { 2.0 - max - min }).max(1e-7);
    let s = (delta / denom).clamp(0.0, 1.0);
    let inv_d = 1.0 / delta;
    let mut h = if max == r {
        (g - b) * inv_d
    } else if max == g {
        2.0 + (b - r) * inv_d
    } else {
        4.0 + (r - g) * inv_d
    };
    h *= 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    [h, l, s]
}

#[inline]
fn chroma_sector(h_deg: f32, c: f32) -> [f32; 3] {
    let h = if (0.0..360.0).contains(&h_deg) { h_deg } else { h_deg.rem_euclid(360.0) };
    let hp = h * (1.0 / 60.0);
    if hp < 1.0 {
        [c, c * hp, 0.0]
    } else if hp < 2.0 {
        [c * (2.0 - hp), c, 0.0]
    } else if hp < 3.0 {
        [0.0, c, c * (hp - 2.0)]
    } else if hp < 4.0 {
        [0.0, c * (4.0 - hp), c]
    } else if hp < 5.0 {
        [c * (hp - 4.0), 0.0, c]
    } else {
        [c, 0.0, c * (6.0 - hp)]
    }
}

#[inline]
pub fn hls_to_rgb(hls: [f32; 3]) -> [f32; 3] {
    let (h, l, s) = (hls[0], hls[1], hls[2]);
    if s < 1e-7 {
        return [l, l, l];
    }
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let m = l - c * 0.5;
    let rgb = chroma_sector(h, c);
    [rgb[0] + m, rgb[1] + m, rgb[2] + m]
}

#[inline]
pub fn rgb_to_hsv(c: [f32; 3]) -> [f32; 3] {
    let (r, g, b) = (c[0], c[1], c[2]);
    let max = r.max(g.max(b));
    let min = r.min(g.min(b));
    let delta = max - min;
    let mut h = 0.0;
    if delta != 0.0 {
        let inv_d = 1.0 / delta;
        h = if max == r {
            60.0 * ((g - b) * inv_d)
        } else if max == g {
            60.0 * ((b - r) * inv_d + 2.0)
        } else {
            60.0 * ((r - g) * inv_d + 4.0)
        };
        if h < 0.0 {
            h += 360.0;
        }
    }
    let s = if max == 0.0 { 0.0 } else { delta / max };
    [h, s, max]
}

#[inline]
pub fn hsv_to_rgb(hsv: [f32; 3]) -> [f32; 3] {
    let (h, s, v) = (hsv[0], hsv[1], hsv[2]);
    let c = v * s;
    let m = v - c;
    let rgb = chroma_sector(h, c);
    [rgb[0] + m, rgb[1] + m, rgb[2] + m]
}

/// HSL used by the colour-grading wheel (H in 0..1, same code path as the original).
pub fn hsl_to_rgb2(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s == 0.0 {
        return [l, l, l];
    }
    let f = |p: f32, q: f32, t: f32| -> f32 {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 { return p + (q - p) * 6.0 * t; }
        if t < 0.5 { return q; }
        if t < 2.0 / 3.0 { return p + (q - p) * (2.0 / 3.0 - t) * 6.0; }
        p
    };
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = l * 2.0 - q;
    [f(p, q, h + 1.0 / 3.0), f(p, q, h), f(p, q, h - 1.0 / 3.0)]
}

/// Digital Rec.601 YCbCr, all channels in 0..1.
#[inline]
pub fn rgb_to_ycc(c: [f32; 3]) -> [f32; 3] {
    let y = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let cb = -0.168736 * c[0] - 0.331264 * c[1] + 0.5 * c[2] + 0.5;
    let cr = 0.5 * c[0] - 0.418688 * c[1] - 0.081312 * c[2] + 0.5;
    [y, cb, cr]
}

#[inline]
pub fn ycc_to_rgb(ycc: [f32; 3]) -> [f32; 3] {
    let (y, cb, cr) = (ycc[0], ycc[1] - 0.5, ycc[2] - 0.5);
    [y + 1.402 * cr, y - 0.344136 * cb - 0.714136 * cr, y + 1.772 * cb]
}

/// Oklab from linear sRGB.
#[inline]
pub fn linear_to_oklab(c: [f32; 3]) -> [f32; 3] {
    linear_to_oklab_using(c, cbrt_fast)
}

// A gamma-only encoding (Adobe RGB / ProPhoto) amplifies small errors near
// zero. Use full-precision roots for wide-gamut edits near the primaries.
#[inline]
pub(crate) fn wide_linear_to_oklab(c: [f32; 3]) -> [f32; 3] {
    linear_to_oklab_using(c, f32::cbrt)
}

#[inline]
fn linear_to_oklab_using(c: [f32; 3], root: impl Fn(f32) -> f32) -> [f32; 3] {
    let l = 0.4122214708 * c[0] + 0.5363325363 * c[1] + 0.0514459929 * c[2];
    let m = 0.2119034982 * c[0] + 0.6806995451 * c[1] + 0.1073969566 * c[2];
    let s = 0.0883024619 * c[0] + 0.2817188376 * c[1] + 0.6299787005 * c[2];
    let l_ = root(l);
    let m_ = root(m);
    let s_ = root(s);
    [
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
    ]
}

#[inline]
pub fn oklab_to_linear(lab: [f32; 3]) -> [f32; 3] {
    let l_ = lab[0] + 0.3963377774 * lab[1] + 0.2158037573 * lab[2];
    let m_ = lab[0] - 0.1055613458 * lab[1] - 0.0638541728 * lab[2];
    let s_ = lab[0] - 0.0894841775 * lab[1] - 1.2914855480 * lab[2];
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ]
}

#[inline]
pub fn rgb_to_oklab(c: [f32; 3]) -> [f32; 3] {
    linear_to_oklab([srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2])])
}

#[inline]
pub fn oklab_to_rgb(lab: [f32; 3]) -> [f32; 3] {
    let l = oklab_to_linear(lab);
    [linear_to_srgb(l[0].max(0.0)), linear_to_srgb(l[1].max(0.0)), linear_to_srgb(l[2].max(0.0))]
}

#[inline]
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hls_round_trip() {
        for c in [[0.8, 0.3, 0.1], [0.1, 0.9, 0.4], [0.2, 0.3, 0.95], [0.5, 0.5, 0.5], [0.0, 0.0, 0.0]] {
            let back = hls_to_rgb(rgb_to_hls(c));
            for i in 0..3 {
                assert!((back[i] - c[i]).abs() < 1e-5, "{c:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn hsv_round_trip() {
        for c in [[0.8, 0.3, 0.1], [0.1, 0.9, 0.4], [0.2, 0.3, 0.95]] {
            let back = hsv_to_rgb(rgb_to_hsv(c));
            for i in 0..3 {
                assert!((back[i] - c[i]).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn oklab_round_trip() {
        let c = [0.7, 0.45, 0.3];
        let back = oklab_to_rgb(rgb_to_oklab(c));
        for i in 0..3 {
            assert!((back[i] - c[i]).abs() < 1e-4, "{back:?}");
        }
    }

    #[test]
    fn ycc_round_trip() {
        let c = [0.62, 0.48, 0.40];
        let back = ycc_to_rgb(rgb_to_ycc(c));
        for i in 0..3 {
            assert!((back[i] - c[i]).abs() < 1e-5);
        }
    }

    #[test]
    fn srgb_matches_reference_values() {
        assert!((srgb_to_linear(0.5) - 0.21404114).abs() < 1e-5);
        assert!((linear_to_srgb(0.21404114) - 0.5).abs() < 1e-5);
    }
}

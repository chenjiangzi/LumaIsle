//! RGB profile boundaries for native, unquantised working pixels.
//! Only the fixed built-in pairs are cached. Arbitrary embedded profiles
//! are parsed once per decode and never kept in application-global state.
use crate::{
    image::{clamp01, ImageF},
    io::ColorSpace,
};
use moxcms::{ColorProfile, Layout, TransformF32Executor};
use rayon::prelude::*;
use std::{
    borrow::Cow,
    sync::{Arc, OnceLock},
};

impl ColorSpace {
    pub const ALL: [Self; 4] = [
        Self::Srgb,
        Self::DisplayP3,
        Self::AdobeRgb,
        Self::ProPhotoRgb,
    ];

    pub(crate) fn profile(self) -> ColorProfile {
        match self {
            Self::Srgb => ColorProfile::new_srgb(),
            Self::DisplayP3 => ColorProfile::new_display_p3(),
            Self::AdobeRgb => ColorProfile::new_adobe_rgb(),
            Self::ProPhotoRgb => ColorProfile::new_pro_photo_rgb(),
        }
    }

    // These transfer functions match the profiles used for export.
    #[inline]
    pub(crate) fn linear(self, v: f32) -> f32 {
        let x = clamp01(v);
        match self {
            Self::AdobeRgb => x.powf(563. / 256.),
            Self::ProPhotoRgb => x.powf(1.8),
            _ => crate::color::srgb_to_linear(x),
        }
    }

    #[inline]
    pub(crate) fn encoded(self, v: f32) -> f32 {
        let x = clamp01(v);
        match self {
            Self::AdobeRgb => x.powf(256. / 563.),
            Self::ProPhotoRgb => x.powf(1. / 1.8),
            _ => crate::color::linear_to_srgb(x),
        }
    }

    /// Relative luminance of linear RGB in this space.
    pub(crate) fn y(self) -> [f32; 3] {
        match self {
            Self::Srgb => [0.212639, 0.715169, 0.072192],
            Self::DisplayP3 => [0.228975, 0.691739, 0.079286],
            Self::AdobeRgb => [0.297345, 0.627364, 0.075291],
            Self::ProPhotoRgb => [0.28804, 0.71186, 0.0001],
        }
    }
}

type Map = Arc<TransformF32Executor>;
fn build(from: &ColorProfile, to: ColorSpace) -> Result<Map, String> {
    from.create_transform_f32(Layout::Rgb, &to.profile(), Layout::Rgb, Default::default())
        .map_err(|e| format!("无法转换到 {}，{e}", to.label()))
}

fn fixed(from: ColorSpace, to: ColorSpace) -> Result<Map, String> {
    static MAPS: [OnceLock<Result<Map, String>>; 16] = [const { OnceLock::new() }; 16];
    MAPS[from as usize * 4 + to as usize]
        .get_or_init(|| build(&from.profile(), to))
        .clone()
}

// Work on aligned RGB slices. A full second float frame would cost 288 MB
// for a 24 MP decode. The temporary buffer here is at most 96 KiB per job.
fn apply(image: &mut ImageF, map: &TransformF32Executor) -> Result<(), String> {
    let n = (8192 * 3).min(image.data.len());
    if n == 0 {
        return Ok(());
    }
    image.data.par_chunks_mut(n).try_for_each_init(
        || vec![0f32; n],
        |tmp, chunk| {
            let out = &mut tmp[..chunk.len()];
            map.transform(chunk, out)
                .map_err(|e| format!("ICC 像素转换失败，{e}"))?;
            for (x, y) in chunk.iter_mut().zip(out.iter()) {
                *x = clamp01(*y);
            }
            Ok(())
        },
    )
}

pub fn convert(image: &mut ImageF, from: ColorSpace, to: ColorSpace) -> Result<(), String> {
    if from != to {
        apply(image, fixed(from, to)?.as_ref())?;
    }
    Ok(())
}

/// Read-only presentation for sRGB devices. Never clip the editable buffer.
pub fn for_display(image: &ImageF, working: ColorSpace) -> Result<Cow<'_, ImageF>, String> {
    if working == ColorSpace::Srgb {
        return Ok(Cow::Borrowed(image));
    }
    let mut tmp = image.clone_par();
    convert(&mut tmp, working, ColorSpace::Srgb)?;
    Ok(Cow::Owned(tmp))
}

pub(crate) fn input(
    image: &mut ImageF,
    icc: Option<&[u8]>,
    working: ColorSpace,
) -> Result<(), String> {
    if let Some(map) = input_map(icc, working)? {
        apply(image, map.as_ref())?;
    }
    Ok(())
}

fn input_map(icc: Option<&[u8]>, working: ColorSpace) -> Result<Option<Map>, String> {
    let built_in = |space| {
        if space == working {
            Ok(None)
        } else {
            fixed(space, working).map(Some)
        }
    };
    // Grey and CMYK data have already been expanded by the codec. Do not
    // apply a CMYK/grey profile to a decoded triple of RGB values.
    let Some(icc) = icc.filter(|v| v.get(16..20) == Some(b"RGB ")) else {
        return built_in(ColorSpace::Srgb);
    };
    // The ICC creation time (header bytes 24..36) changes between runs.
    // Ignore only that metadata. A match preserves even out-of-gamut 16-bit
    // steps without an unnecessary resampling of the transfer curves.
    static STANDARD: [OnceLock<Result<Vec<u8>, String>>; 4] = [const { OnceLock::new() }; 4];
    if icc.len() >= 128 {
        for space in ColorSpace::ALL {
            let known = STANDARD[space as usize]
                .get_or_init(|| space.icc())
                .as_ref()
                .map_err(Clone::clone)?;
            if icc.len() == known.len() && icc[..24] == known[..24] && icc[36..] == known[36..] {
                return built_in(space);
            }
        }
    }
    let profile =
        ColorProfile::new_from_slice(icc).map_err(|e| format!("图像 ICC 配置无效，{e}"))?;
    build(&profile, working).map(Some)
}

/// Convert straight-alpha layer data or a premultiplied watermark. The
/// separate alpha plane is coverage and is never passed through an ICC curve.
pub(crate) fn rgba(
    image: &mut image::RgbaImage,
    icc: Option<&[u8]>,
    working: ColorSpace,
    premultiplied: bool,
) -> Result<(), String> {
    let Some(map) = input_map(icc, working)? else {
        return Ok(());
    };
    let n = (image.len() / 4).min(4096);
    if n == 0 {
        return Ok(());
    }
    image.as_mut().par_chunks_mut(4 * n).try_for_each_init(
        || (vec![0f32; 3 * n], vec![0f32; 3 * n]),
        |(src, dst), block| {
            let count = block.len() / 4 * 3;
            for (pixel, rgb) in block.chunks_exact(4).zip(src.chunks_exact_mut(3)) {
                let divisor = if premultiplied {
                    pixel[3].max(1) as f32
                } else {
                    255.
                };
                for i in 0..3 {
                    rgb[i] = clamp01(pixel[i] as f32 / divisor);
                }
            }
            map.transform(&src[..count], &mut dst[..count])
                .map_err(|e| format!("图层 ICC 转换失败，{e}"))?;
            for (pixel, rgb) in block.chunks_exact_mut(4).zip(dst.chunks_exact(3)) {
                let scale = if premultiplied { pixel[3] as f32 } else { 255. };
                for c in 0..3 {
                    pixel[c] = (clamp01(rgb[c]) * scale + 0.5) as u8;
                }
            }
            Ok(())
        },
    )
}

type Matrix = [[f32; 3]; 3];
fn mat(m: Matrix, rgb: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * rgb[0] + r[1] * rgb[1] + r[2] * rgb[2])
}

/// Native working RGB ↔ unbounded linear sRGB. The latter is a change of
/// basis for Oklab, not a restriction to displayable sRGB colours.
#[derive(Clone, Copy)]
pub(crate) struct Coordinates {
    space: ColorSpace,
    forward: Matrix,
    reverse: Matrix,
}
impl Coordinates {
    pub fn new(space: ColorSpace) -> Self {
        static BASES: [OnceLock<Coordinates>; 4] = [const { OnceLock::new() }; 4];
        *BASES[space as usize].get_or_init(|| {
            let src = space.profile();
            let dst = ColorSpace::Srgb.profile();
            let reduced = |m: [[f64; 3]; 3]| m.map(|r| r.map(|x| x as f32));
            Self {
                space,
                forward: reduced(src.transform_matrix(&dst).v),
                reverse: reduced(dst.transform_matrix(&src).v),
            }
        })
    }
    pub fn lab(&self, rgb: [f32; 3]) -> [f32; 3] {
        if self.space == ColorSpace::Srgb {
            return crate::color::rgb_to_oklab(rgb);
        }
        crate::color::wide_linear_to_oklab(mat(self.forward, rgb.map(|v| self.space.linear(v))))
    }
    pub fn rgb(&self, lab: [f32; 3]) -> [f32; 3] {
        if self.space == ColorSpace::Srgb {
            return crate::color::oklab_to_rgb(lab);
        }
        mat(self.reverse, crate::color::oklab_to_linear(lab)).map(|v| self.space.encoded(v))
    }
    pub fn screen(&self, rgb: [f32; 3]) -> [f32; 3] {
        if self.space == ColorSpace::Srgb {
            return rgb;
        }
        mat(self.forward, rgb.map(|v| self.space.linear(v))).map(|v| ColorSpace::Srgb.encoded(v))
    }
    // An sRGB LUT has no data beyond the unit cube. Carry its linear
    // correction back into the working gamut, keeping the out-of-gamut
    // remainder. In particular an identity cube can never desaturate a P3 red.
    pub fn lut(&self, rgb: [f32; 3], cube: &crate::cube::CubeLut, t: f32) -> [f32; 3] {
        if self.space == ColorSpace::Srgb {
            return cube.apply_pixel(rgb, t);
        }
        let linear = rgb.map(|v| self.space.linear(v));
        let display = mat(self.forward, linear).map(|v| ColorSpace::Srgb.encoded(v));
        let graded = cube.apply_pixel(display, t);
        let change = mat(
            self.reverse,
            std::array::from_fn(|i| {
                ColorSpace::Srgb.linear(graded[i]) - ColorSpace::Srgb.linear(display[i])
            }),
        );
        std::array::from_fn(|i| self.space.encoded(linear[i] + change[i]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_is_read_only_and_chunk_boundary_does_not_change_values() {
        let mut sample = ImageF::from_vec(1, 1, vec![0.78, 0.4, 0.1]);
        let image = ImageF::from_vec(101, 173, sample.data.repeat(101 * 173));
        let screen = for_display(&image, ColorSpace::DisplayP3).unwrap();
        assert_ne!(screen.data, image.data);
        convert(&mut sample, ColorSpace::DisplayP3, ColorSpace::Srgb).unwrap();
        assert!(screen.data.chunks_exact(3).all(|v| v
            .iter()
            .zip(&sample.data)
            .all(|(x, y)| (x - y).abs() < 0.0001)));
        assert_eq!(image.get(0), [0.78, 0.4, 0.1]);
        assert!(matches!(
            for_display(&image, ColorSpace::Srgb).unwrap(),
            Cow::Borrowed(_)
        ));
    }
    #[test]
    fn icc_creation_time_cannot_change_a_reopened_edit() {
        for space in ColorSpace::ALL {
            let mut icc = space.icc().unwrap();
            for year in [2009u16, 2021, 2033] {
                icc[24..26].copy_from_slice(&year.to_be_bytes());
                assert!(input_map(Some(&icc), space).unwrap().is_none());
            }
            let other = if space == ColorSpace::Srgb {
                ColorSpace::AdobeRgb
            } else {
                ColorSpace::Srgb
            };
            assert!(input_map(Some(&icc), other).unwrap().is_some());
            assert!(input_map(Some(&icc[..29]), space).is_err());
        }
    }

    #[test]
    fn wide_primaries_survive_identity_lut_and_oklab() {
        let table = crate::cube::CubeLut::parse(
            "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
        )
        .unwrap();
        for space in ColorSpace::ALL {
            let c = Coordinates::new(space);
            for p in [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.97, 0.04, 0.6]] {
                for r in [c.rgb(c.lab(p)), c.lut(p, &table, 1.)] {
                    let err = r
                        .iter()
                        .zip(p)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0., f32::max);
                    assert!(err < 0.0025, "{space:?} {p:?} => {r:?}");
                }
            }
        }
    }
    #[test]
    fn alpha_and_straight_layer_colours_agree() {
        let mut straight =
            image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 128, 0, 0, 0, 0]).unwrap();
        let mut weighted =
            image::RgbaImage::from_raw(2, 1, vec![128, 0, 0, 128, 0, 0, 0, 0]).unwrap();
        rgba(&mut straight, None, ColorSpace::DisplayP3, false).unwrap();
        rgba(&mut weighted, None, ColorSpace::DisplayP3, true).unwrap();
        assert_eq!(straight[(0, 0)][3], 128);
        assert_eq!(weighted[(0, 0)][3], 128);
        assert_eq!(weighted[(1, 0)].0, [0; 4]);
        assert!(straight[(0, 0)][1] > 0);
        for j in 0..3 {
            assert!(
                (weighted[(0, 0)][j] as f32 - straight[(0, 0)][j] as f32 * 128. / 255.).abs() < 1.
            );
        }
    }
    #[test]
    fn built_in_transfers_round_trip_and_preserve_neutral() {
        for space in ColorSpace::ALL {
            for i in 0..=1000 {
                let x = i as f32 / 1000.;
                assert!((space.encoded(space.linear(x)) - x).abs() < 0.00006);
            }
            assert!((space.y().iter().sum::<f32>() - 1.).abs() < 0.00001);
            let mut im = ImageF::from_vec(1, 1, vec![0.55; 3]);
            convert(&mut im, ColorSpace::Srgb, space).unwrap();
            convert(&mut im, space, ColorSpace::Srgb).unwrap();
            assert!(im.data.iter().all(|&v| (v - 0.55).abs() < 0.001));
        }
    }
}

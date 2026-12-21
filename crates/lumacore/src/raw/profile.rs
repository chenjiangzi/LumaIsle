//! Three-colour DNG camera profiles. Matrices map through D50, tables use
//! the ProPhoto primaries and HSV ordering defined by DNG (saturation fastest).
use super::Settings;
use crate::color::{hsv_to_rgb, rgb_to_hsv};
use exif::{Context, In, Tag, Value};
use rawler::imgop::{
    chromatic_adaption::bradford_adaption_matrix,
    matrix::{multiply, multiply_row1, normalize, pseudo_inverse},
    srgb::{srgb_apply_gamma, srgb_invert_gamma},
    xyz::{Illuminant, SRGB_TO_XYZ_D65, XYZ_TO_PROFOTORGB_D50},
};
use std::{io::Read, path::Path};

pub(super) type Matrix = [[f32; 3]; 3];
fn field(ex: &exif::Exif, tag: u16) -> Option<&Value> {
    ex.get_field(Tag(Context::Tiff, tag), In::PRIMARY)
        .map(|f| &f.value)
}
fn number(ex: &exif::Exif, tag: u16) -> Option<u32> {
    field(ex, tag)?.get_uint(0)
}
fn name(ex: &exif::Exif, tag: u16) -> Option<String> {
    let Value::Ascii(v) = field(ex, tag)? else {
        return None;
    };
    let s = String::from_utf8_lossy(v.first()?)
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect::<String>();
    (!s.is_empty()).then_some(s)
}
fn floats(ex: &exif::Exif, tag: u16) -> Result<Option<Vec<f32>>, String> {
    let Some(input) = field(ex, tag) else {
        return Ok(None);
    };
    let out = match input {
        Value::Float(v) => v.clone(),
        Value::SRational(v) => v.iter().map(|n| n.to_f32()).collect(),
        Value::Rational(v) => v.iter().map(|n| n.to_f32()).collect(),
        _ => return Err(format!("DCP 标签 {tag} 的数据类型无效")),
    };
    if out.iter().any(|v| !v.is_finite()) {
        return Err(format!("DCP 标签 {tag} 包含无效数据"));
    }
    Ok(Some(out))
}
fn matrix(ex: &exif::Exif, tag: u16) -> Result<Option<Matrix>, String> {
    let Some(v) = floats(ex, tag)? else {
        return Ok(None);
    };
    if v.len() != 9 || v.iter().any(|n| n.abs() > 16.) {
        return Err("仅支持 RGB 三通道 DCP 矩阵".into());
    }
    let m = std::array::from_fn(|i| [v[3 * i], v[3 * i + 1], v[3 * i + 2]]);
    validate(&m)?;
    Ok(Some(m))
}
fn validate(m: &Matrix) -> Result<(), String> {
    let [a, b, c] = m;
    let det = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - c[0] * b[2])
        + a[2] * (b[0] * c[1] - c[0] * b[1]);
    if !det.is_finite() || det.abs() < 1e-6 {
        Err("相机色彩矩阵无效".into())
    } else {
        Ok(())
    }
}
fn interpolate(first: Matrix, second: Option<Matrix>, t: f32) -> Matrix {
    if let Some(b) = second {
        std::array::from_fn(|i| std::array::from_fn(|j| first[i][j] + t * (b[i][j] - first[i][j])))
    } else {
        first
    }
}

#[derive(Clone)]
struct Map {
    dim: [usize; 3],
    values: Vec<f32>,
    encoded: bool,
}
impl Map {
    fn new(ex: &exif::Exif, dim_tag: u16, tag: u16, encoding: u16) -> Result<Option<Self>, String> {
        let Some(values) = floats(ex, tag)? else {
            return Ok(None);
        };
        let Some(Value::Long(d)) = field(ex, dim_tag) else {
            return Err("DCP 色表缺少维度".into());
        };
        if d.len() != 3
            || d[0] == 0
            || d[1] < 2
            || d[2] == 0
            || d.iter().any(|&n| n > 1024)
            || values.len() != 3 * d[0] as usize * d[1] as usize * d[2] as usize
            || values
                .chunks_exact(3)
                .any(|v| v[0].abs() > 360. || v[1].abs() > 50. || v[2].abs() > 50.)
        {
            return Err("DCP 色表尺寸或调整量无效".into());
        }
        let mode = number(ex, encoding).unwrap_or(0);
        if mode > 1 {
            return Err("暂不支持该 DCP 色表编码".into());
        }
        Ok(Some(Self {
            dim: [d[0] as usize, d[1] as usize, d[2] as usize],
            values,
            encoded: mode == 1,
        }))
    }
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let [h, s, v] = rgb_to_hsv(rgb);
        if v < 1e-7 {
            return rgb;
        }
        let [nh, ns, nv] = self.dim;
        let val = if self.encoded { srgb_apply_gamma(v) } else { v };
        let x = h.rem_euclid(360.) * nh as f32 / 360.;
        let y = s.clamp(0., 1.) * (ns - 1) as f32;
        let z = val.clamp(0., 1.) * (nv - 1) as f32;
        let (a, b, c) = (x as usize, y as usize, z as usize);
        let mut delta = [0.; 3];
        for zz in 0..=usize::from(nv > 1) {
            let wz = if zz == 0 { 1. - z.fract() } else { z.fract() };
            for xx in 0..=1 {
                let wx = if xx == 0 { 1. - x.fract() } else { x.fract() };
                for yy in 0..=1 {
                    let wy = if yy == 0 { 1. - y.fract() } else { y.fract() };
                    let base = 3
                        * (((c + zz).min(nv - 1) * nh + (a + xx) % nh) * ns + (b + yy).min(ns - 1));
                    for (k, delta) in delta.iter_mut().enumerate() {
                        *delta += self.values[base + k] * wz * wx * wy;
                    }
                }
            }
        }
        let value = (val * delta[2]).max(0.);
        hsv_to_rgb([
            (h + delta[0]).rem_euclid(360.),
            (s * delta[1]).clamp(0., 1.),
            if self.encoded {
                srgb_invert_gamma(value)
            } else {
                value
            },
        ])
    }
}

#[derive(Default)]
pub(super) struct Profile {
    camera: String,
    title: String,
    colors: [Option<Matrix>; 2],
    forward: [Option<Matrix>; 2],
    lights: [f32; 2],
    maps: [Option<Map>; 2],
    look: Option<Map>,
    curve: Vec<f32>,
}

fn light(n: Option<u32>) -> f32 {
    match n {
        Some(3 | 17 | 24) => 2856.,
        Some(18) => 4874.,
        Some(19) => 6774.,
        Some(23) => 5003.,
        Some(4 | 9 | 20) => 5503.,
        Some(22 | 11) => 7504.,
        _ => 6504.,
    }
}

fn normalize_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Profile {
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("dcp"))
        {
            return Err("请选择 .dcp 相机配置文件".into());
        }
        const LIMIT: u64 = 16 * 1024 * 1024;
        let mut b = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut b))
            .map_err(|e| format!("DCP 读取失败，{e}"))?;
        if b.len() < 8 || b.len() as u64 > LIMIT {
            return Err("DCP 文件大小无效".into());
        }
        // Extended Camera Profile IFD shares TIFF field encoding.
        match &b[..4] {
            b"IIRC" => b[2..4].copy_from_slice(&[42, 0]),
            b"MMCR" => b[2..4].copy_from_slice(&[0, 42]),
            b"II*\x00" | b"MM\x00*" => {}
            _ => return Err("无法识别 DCP 文件头".into()),
        }
        let ex = exif::Reader::new()
            .read_raw(b)
            .map_err(|e| format!("DCP 标签无法读取，{e}"))?;
        if field(&ex, 52531).is_some() {
            return Err("暂不支持三光源 DCP".into());
        }
        let colors = [matrix(&ex, 50721)?, matrix(&ex, 50722)?];
        if colors[0].is_none() {
            return Err("该 DCP 缺少 ColorMatrix1".into());
        }
        let curve = floats(&ex, 50940)?.unwrap_or_default();
        if curve.len() % 2 != 0
            || curve.len() > 131072
            || curve
                .chunks_exact(2)
                .zip(curve.chunks_exact(2).skip(1))
                .any(|(a, b)| a[0] >= b[0])
            || curve.iter().any(|v| !(0.0..=1.0).contains(v))
        {
            return Err("DCP 影调曲线无效".into());
        }
        let lights = [light(number(&ex, 50778)), light(number(&ex, 50779))];
        Ok(Self {
            camera: name(&ex, 50708).unwrap_or_default(),
            title: name(&ex, 50936).unwrap_or_else(|| "自定义 DCP".into()),
            colors,
            forward: [matrix(&ex, 50964)?, matrix(&ex, 50965)?],
            lights,
            maps: [
                Map::new(&ex, 50937, 50938, 51107)?,
                Map::new(&ex, 50937, 50939, 51107)?,
            ],
            look: Map::new(&ex, 50981, 50982, 51108)?,
            curve,
        })
    }
    pub fn description(&self) -> String {
        format!(
            "{} · {} · {}光源{}{}{}",
            self.title,
            if self.camera.is_empty() {
                "未标注机型"
            } else {
                &self.camera
            },
            if self.colors[1].is_some() {
                "双"
            } else {
                "单"
            },
            if self.maps[0].is_some() {
                " · 校色表"
            } else {
                ""
            },
            if self.look.is_some() {
                " · 风格表"
            } else {
                ""
            },
            if self.curve.len() >= 4 {
                " · 曲线"
            } else {
                ""
            }
        )
    }
    fn check_model(&self, raw: &rawler::RawImage) -> Result<(), String> {
        let expected = normalize_name(&self.camera);
        if expected.is_empty() {
            return Ok(());
        }
        let names = [
            raw.model.clone(),
            raw.clean_model.clone(),
            format!("{} {}", raw.make, raw.model),
            format!("{} {}", raw.clean_make, raw.clean_model),
        ];
        if names.iter().any(|x| normalize_name(x) == expected) {
            Ok(())
        } else {
            Err(format!(
                "配置文件适用 {}，与当前 {} {} 不符",
                self.camera, raw.make, raw.model
            ))
        }
    }
    fn mix(&self, temp: f32) -> f32 {
        let d = 1. / self.lights[1] - 1. / self.lights[0];
        if self.colors[1].is_none() || d.abs() < 1e-8 {
            0.
        } else {
            ((1. / temp - 1. / self.lights[0]) / d).clamp(0., 1.)
        }
    }
    fn colour(&self, temp: f32) -> Matrix {
        interpolate(self.colors[0].unwrap(), self.colors[1], self.mix(temp))
    }
}

/// Daylight locus above 4000 K, Planckian locus at lower temperatures.
fn white(t: f32) -> [f32; 3] {
    let u = 1000. / t;
    let (x, y) = if t >= 4000. {
        let x = if t < 7000. {
            -4.607 * u.powi(3) + 2.9678 * u * u + 0.09911 * u + 0.244063
        } else {
            -2.0064 * u.powi(3) + 1.9018 * u * u + 0.24748 * u + 0.23704
        };
        (x, -3. * x * x + 2.87 * x - 0.275)
    } else {
        let x = -0.2661239 * u.powi(3) - 0.2343589 * u * u + 0.8776956 * u + 0.179910;
        (
            x,
            -0.9549476 * x.powi(3) - 1.37418593 * x * x + 2.09137 * x - 0.16748867,
        )
    };
    [x / y, 1., (1. - x - y) / y]
}
fn wb(m: &Matrix, t: f32) -> [f32; 3] {
    let v = multiply_row1(m, &white(t));
    v.map(|x| (v[1] / x.max(0.01)).clamp(0.05, 12.))
}

pub(super) struct Calibrate {
    pub gains: [f32; 3],
    pub to_pro: Matrix,
    map: Option<Map>,
    look: Option<Map>,
    curve: Vec<f32>,
}
impl Calibrate {
    pub fn new(raw: &rawler::RawImage, settings: &Settings) -> Result<Self, String> {
        let mut profile = if let Some(path) = &settings.dcp {
            let p = Profile::load(path)?;
            p.check_model(raw)?;
            p
        } else {
            let lights = [
                Illuminant::D65,
                Illuminant::D50,
                Illuminant::A,
                Illuminant::D55,
                Illuminant::D75,
                Illuminant::B,
                Illuminant::C,
                Illuminant::Daylight,
            ];
            let m = lights
                .iter()
                .find_map(|i| raw.color_matrix.get(i).filter(|v| v.len() == 9))
                .ok_or("该机身缺少支持的三通道相机矩阵，可另选匹配的 DCP")?;
            let mat = std::array::from_fn(|i| [m[i * 3], m[i * 3 + 1], m[i * 3 + 2]]);
            validate(&mat)?;
            Profile {
                colors: [Some(mat), None],
                lights: [6504., 6504.],
                ..Default::default()
            }
        };
        let mut gains = [raw.wb_coeffs[0], raw.wb_coeffs[1], raw.wb_coeffs[2]];
        if gains.iter().any(|v| !v.is_finite() || *v <= 0.) {
            gains = [1.; 3];
        }
        let t = if settings.kelvin != 0 {
            settings.kelvin as f32
        } else {
            (2500..=12000)
                .step_by(50)
                .map(|t| t as f32)
                .min_by(|&a, &b| {
                    let error = |k| {
                        let target = wb(&profile.colour(k), k);
                        (target[0] / gains[0] * gains[1]).ln().powi(2)
                            + (target[2] / gains[2] * gains[1]).ln().powi(2)
                    };
                    error(a).total_cmp(&error(b))
                })
                .unwrap_or(5500.)
        };
        if settings.kelvin != 0 {
            gains = wb(&profile.colour(t), t);
        }
        let tint = (settings.tint as f32 * 0.002).exp2();
        gains[0] *= tint;
        gains[1] /= tint;
        gains[2] *= tint;
        let mix = profile.mix(t);
        let to_pro = if let Some(f) = profile.forward[0] {
            let f = interpolate(f, profile.forward[1], mix);
            validate(&f)?;
            normalize(multiply(&XYZ_TO_PROFOTORGB_D50, &f))
        } else {
            let adapt = bradford_adaption_matrix(&Illuminant::D65, &Illuminant::D50);
            let m = normalize(multiply(&profile.colour(t), &SRGB_TO_XYZ_D65));
            validate(&m)?;
            let to_xyz = multiply(&adapt, &SRGB_TO_XYZ_D65);
            multiply(
                &XYZ_TO_PROFOTORGB_D50,
                &multiply(&to_xyz, &pseudo_inverse(m)),
            )
        };
        validate(&to_pro)?;
        let [mut map, second] = profile.maps;
        if let (Some(a), Some(b)) = (&mut map, second) {
            if a.dim != b.dim || a.encoded != b.encoded {
                return Err("双光源校色表尺寸不匹配".into());
            }
            for (v, other) in a.values.iter_mut().zip(b.values) {
                *v += mix * (other - *v);
            }
        }
        // Pre-sample nonuniform curve points once, outside the pixel loop.
        let mut curve = Vec::new();
        if settings.look && profile.curve.len() >= 4 {
            let mut k = 0;
            for j in 0..=4096 {
                let x = j as f32 / 4096.;
                while k + 4 < profile.curve.len() && profile.curve[k + 2] < x {
                    k += 2;
                }
                let p = &profile.curve[k..];
                curve.push(p[1] + (p[3] - p[1]) * ((x - p[0]) / (p[2] - p[0])).clamp(0., 1.));
            }
        }
        Ok(Self {
            gains,
            to_pro,
            map,
            look: if settings.look {
                profile.look.take()
            } else {
                None
            },
            curve,
        })
    }
    pub fn profile(&self, mut p: [f32; 3]) -> [f32; 3] {
        if let Some(m) = &self.map {
            p = m.apply(p);
        }
        if let Some(m) = &self.look {
            p = m.apply(p);
        }
        if !self.curve.is_empty() {
            let top = p[0].max(p[1]).max(p[2]);
            let bot = p[0].min(p[1]).min(p[2]);
            let table = |v: f32| {
                let x = v.clamp(0., 1.) * 4096.;
                let i = (x as usize).min(4095);
                self.curve[i] + (x - i as f32) * (self.curve[i + 1] - self.curve[i])
            };
            let (l, r) = (table(bot), table(top));
            p = p.map(|v| l + (r - l) * (v - bot) / (top - bot).max(1e-8));
        }
        p
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temperature_and_hue_wrap_are_continuous() {
        let d65 = white(6504.);
        assert!((d65[0] - 0.95047).abs() < 0.001 && (d65[2] - 1.08883).abs() < 0.002);
        let m = Map {
            dim: [2, 2, 1],
            values: [0., 1., 1.].repeat(4),
            encoded: false,
        };
        for c in [[1., 0., 0.0001], [0.2, 0.3, 0.4], [0.1; 3]] {
            let a = m.apply(c);
            assert!((0..3).all(|k| (c[k] - a[k]).abs() < 1e-5));
        }
    }
    #[test]
    fn rejects_truncated_or_invalid_profile() {
        let path = std::env::temp_dir().join(format!("bad-luma-{}.dcp", std::process::id()));
        std::fs::write(&path, b"IIRC\x08\x00\x00\x00\x05\x00").unwrap();
        assert!(Profile::load(&path).is_err());
        assert!(validate(&[[1.; 3]; 3]).is_err());
        std::fs::remove_file(path).unwrap();
    }
}

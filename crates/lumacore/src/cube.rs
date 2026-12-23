//! .cube colour lookup tables (filters, group 14).
pub mod classic;
use crate::image::{clamp01, ImageF};
use rayon::prelude::*;

#[derive(Clone, Debug)]
pub struct CubeLut {
    pub title: String,
    /// Assigned only by the embedded library. A file TITLE is not a look ID.
    pub builtin:Option<String>,
    pub size: usize,
    /// 3-D tables: size^3 entries, red fastest. 1-D tables: size entries.
    pub data: Vec<[f32; 3]>,
    pub domain_min: [f32; 3],
    pub domain_max: [f32; 3],
    pub is_1d: bool,
}

impl CubeLut {
    pub fn parse(text: &str) -> Result<CubeLut, String> {
        let mut title = String::new();
        let mut size = 0usize;
        let mut is_1d = false;
        let mut dmin = [0.0f32; 3];
        let mut dmax = [1.0f32; 3];
        let mut data: Vec<[f32; 3]> = Vec::new();
        for (no, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let tokens: Vec<&str> = line.split_whitespace().collect();
            // data lines start with a number; keyword lines start with a word
            if tokens[0].parse::<f32>().is_ok() {
                let v: Vec<f32> = tokens.iter().map(|t| t.parse::<f32>().map_err(|_| format!("line {}: not a number", no + 1))).collect::<Result<_, _>>()?;
                if v.len() == 3 {
                    data.push([v[0], v[1], v[2]]);
                } else if v.len() == 6 {
                    // floating-point format: three domain values followed by r g b
                    data.push([v[3], v[4], v[5]]);
                } else {
                    return Err(format!("line {}: expected 3 values", no + 1));
                }
                continue;
            }
            let head = tokens[0];
            let nums: Result<Vec<f32>, _> = tokens[1..].iter().map(|t| t.parse::<f32>()).collect();
            match head.to_ascii_uppercase().as_str() {
                "TITLE" => title = line[5..].trim().trim_matches('"').to_string(),
                "LUT_1D_SIZE" => {
                    size = nums.ok().and_then(|v| v.first().copied()).map(|v| v as usize).ok_or("bad LUT_1D_SIZE")?;
                    is_1d = true;
                }
                "LUT_3D_SIZE" => {
                    size = nums.ok().and_then(|v| v.first().copied()).map(|v| v as usize).ok_or("bad LUT_3D_SIZE")?;
                    is_1d = false;
                }
                "DOMAIN_MIN" | "DOMAIN_MAX" => {
                    let v = nums.map_err(|_| "bad DOMAIN range")?;
                    if v.len() != 3 {
                        return Err(format!("line {}: DOMAIN expects 3 values", no + 1));
                    }
                    let t = if head.to_ascii_uppercase() == "DOMAIN_MIN" { &mut dmin } else { &mut dmax };
                    t.copy_from_slice(&v);
                }
                _ => return Err(format!("line {}: unknown keyword {head}", no + 1)),
            }
        }
        let expected = if is_1d {
            Some(size)
        } else {
            size.checked_mul(size).and_then(|v| v.checked_mul(size))
        };
        if size < 2 || expected != Some(data.len()) {
            return Err(format!("table is incomplete: declared {size}, found {}", data.len()));
        }
        if data.iter().flatten().any(|x|!x.is_finite()) || (0..3).any(|k|!dmin[k].is_finite()||!dmax[k].is_finite()||dmin[k]>=dmax[k]) {
            return Err("色表存在无效值或输入范围".into());
        }
        Ok(CubeLut { builtin:None,title, size, data, domain_min: dmin, domain_max: dmax, is_1d })
    }

    /// Reads a .cube file.
    pub fn load(path: &std::path::Path) -> Result<CubeLut, String> {
        if classic::is_reference(path){
            return classic::from_path(path).ok_or("此版本没有工程指定的内置 LUT")?.table();
        }
        let text = std::fs::read_to_string(path).map_err(|err| format!("无法读取 {}：{err}", path.display()))?;
        CubeLut::parse(&text).map_err(|err| format!("{} 不是可用的 .cube 色表：{err}", path.display()))
    }

    pub fn is_identity(&self) -> bool {
        self.data.iter().enumerate().all(|(i, c)| {
            let t = i as f32 / (self.size - 1).max(1) as f32;
            let (r, g, b) = if self.is_1d { (t, t, t) } else {
                let s = self.size;
                ((i % s) as f32 / (s - 1) as f32, ((i / s) % s) as f32 / (s - 1) as f32, (i / (s * s)) as f32 / (s - 1) as f32)
            };
            (c[0] - r).abs() < 1e-4 && (c[1] - g).abs() < 1e-4 && (c[2] - b).abs() < 1e-4
        })
    }

    /// Look up one colour (trilinear for 3-D tables, linear per channel for 1-D tables).
    #[inline]
    pub fn lookup(&self, c: [f32; 3]) -> [f32; 3] {
        let s = self.size;
        if s < 2 || self.data.is_empty() {
            return c.map(clamp01);
        }
        let norm = |k: usize| -> f32 {
            let span = self.domain_max[k] - self.domain_min[k];
            let u = if span.abs() > 1e-12 { (c[k] - self.domain_min[k]) / span } else { 0.0 };
            clamp01(u) * (s - 1) as f32
        };
        if self.is_1d {
            let mut o = [0.0f32; 3];
            for k in 0..3 {
                let t = norm(k);
                let i = (t as usize).min(s - 2);
                let f = t - i as f32;
                o[k] = self.data[i][k] * (1.0 - f) + self.data[i + 1][k] * f;
            }
            return o;
        }
        let t = [norm(0), norm(1), norm(2)];
        let i = t.map(|v| (v as usize).min(s - 2));
        let f = [t[0] - i[0] as f32, t[1] - i[1] as f32, t[2] - i[2] as f32];
        let base = (i[2] * s + i[1]) * s + i[0];
        let c000 = self.data[base];
        let c100 = self.data[base + 1];
        let c010 = self.data[base + s];
        let c110 = self.data[base + s + 1];
        let c001 = self.data[base + s * s];
        let c101 = self.data[base + s * s + 1];
        let c011 = self.data[base + s * s + s];
        let c111 = self.data[base + s * s + s + 1];
        let mut acc = [0.0f32; 3];
        for k in 0..3 {
            let c00 = c000[k] + (c100[k] - c000[k]) * f[0];
            let c10 = c010[k] + (c110[k] - c010[k]) * f[0];
            let c01 = c001[k] + (c101[k] - c001[k]) * f[0];
            let c11 = c011[k] + (c111[k] - c011[k]) * f[0];
            let c0 = c00 + (c10 - c00) * f[1];
            let c1 = c01 + (c11 - c01) * f[1];
            acc[k] = c0 + (c1 - c0) * f[2];
        }
        acc
    }

    #[inline]
    pub(crate) fn apply_pixel(&self, p: [f32; 3], t: f32) -> [f32; 3] {
        let c = self.lookup(p);
        [
            clamp01(p[0] + (c[0] - p[0]) * t),
            clamp01(p[1] + (c[1] - p[1]) * t),
            clamp01(p[2] + (c[2] - p[2]) * t),
        ]
    }

    pub fn apply(&self, img: &ImageF, strength: f32) -> ImageF {
        let t = clamp01(strength);
        let mut out = img.clone();
        out.par_px_mut().for_each(|p| p.copy_from_slice(&self.apply_pixel([p[0], p[1], p[2]], t)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_cube(n: usize) -> String {
        let mut s = format!("TITLE \"test\"\nLUT_3D_SIZE {n}\n");
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    let d = (n - 1) as f32;
                    s.push_str(&format!("{:.6} {:.6} {:.6}\n", r as f32 / d, g as f32 / d, b as f32 / d));
                }
            }
        }
        s
    }

    #[test]
    fn identity_cube_round_trips() {
        let lut = CubeLut::parse(&identity_cube(17)).unwrap();
        assert!(lut.is_identity());
        for c in [[0.1, 0.5, 0.9], [0.33, 0.33, 0.33], [0.0, 1.0, 0.4]] {
            let o = lut.lookup(c);
            for k in 0..3 {
                assert!((o[k] - c[k]).abs() < 1e-4, "{c:?} -> {o:?}");
            }
        }
    }

    #[test]
    fn incomplete_table_is_rejected() {
        assert!(CubeLut::parse("LUT_3D_SIZE 2\n0 0 0\n").is_err());
    }

    #[test]
    fn one_dimensional_lut_doubles() {
        let lut = CubeLut::parse("LUT_1D_SIZE 3\n0 0 0\n0.5 0.25 0.25\n1 1 1\n").unwrap();
        let o = lut.lookup([0.25, 0.25, 0.25]);
        assert!((o[0] - 0.25).abs() < 1e-6 && (o[1] - 0.125).abs() < 1e-6);
    }
}

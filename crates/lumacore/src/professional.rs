//! User-supplied chart calibration in linear working RGB. A chart profile is
//! self-contained so moving or deleting its JSON does not invalidate edits.
//! It supplements the RAW camera/DCP transform, never changes sensor data.
use crate::{
    capture::Capture,
    image::ImageF,
    io::{self, ColorSpace},
    raw::Settings,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

const ID: [[f32; 3]; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
const MIN_PATCHES: usize = 6;
const MAX_PATCHES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraProfile {
    pub version: u8,
    pub name: String,
    pub space: ColorSpace,
    /// If the measured file has camera metadata, enforce it on replay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<String>,
    pub matrix: [[f32; 3]; 3],
    pub strength: u8,
    pub samples: usize,
    /// Fit errors, linear RGB, evaluated at full strength.
    pub rms_before: f32,
    pub rms_after: f32,
    /// A second measured anchor, never inferred from the photo's colours.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub dual:Option<Box<DualLight>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DualLight {
    pub warm_kelvin:u16,
    pub cool_kelvin:u16,
    pub scene_kelvin:u16,
    pub cool_name:String,
    pub cool_matrix:[[f32;3];3],
    pub cool_samples:usize,
    pub cool_rms_before:f32,
    pub cool_rms_after:f32,
}

fn valid_matrix(matrix:[[f32;3];3])->bool {
    let d=det(matrix.map(|row|row.map(f64::from)));
    (0.01..=16.).contains(&d) && matrix.iter().all(|row|
        row.iter().all(|x|x.is_finite() && x.abs()<=4.) && (0.10..=4.).contains(&row.iter().sum::<f32>()))
}

fn valid_measurement(name:&str,samples:usize,before:f32,after:f32)->bool {
    label_ok(name) && (MIN_PATCHES..=MAX_PATCHES).contains(&samples)
        && (0.0..=1.0).contains(&before) && (0.0..=0.12).contains(&after) && after<=before+1e-6
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    /// Encoded 0..1 values in the declared working space.
    pub measured: [f32; 3],
    pub target: [f32; 3],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    pub name: String,
    pub space: ColorSpace,
    #[serde(default)]
    pub camera: Option<String>,
    pub patches: Vec<Patch>,
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("无法读取色卡或相机配置，{e}"))?;
    if bytes.len() as u64 > limit {
        return Err("色卡或相机配置超过大小限制".into());
    }
    serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))
        .map_err(|e| format!("色卡或相机配置 JSON 无效，{e}"))
}
fn label_ok(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 128 && !s.chars().any(char::is_control)
}
fn det(m: [[f64; 3]; 3]) -> f64 {
    let [[a, b, c], [d, e, f], [g, h, i]] = m;
    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
}
#[inline]
fn dot(row: [f32; 3], x: [f32; 3]) -> f32 {
    row[0] * x[0] + row[1] * x[1] + row[2] * x[2]
}

impl CameraProfile {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != if self.dual.is_some(){2}else{1}
            || self.camera.as_deref().is_some_and(|s|!label_ok(s))
            || self.strength > 100
            || !valid_measurement(&self.name,self.samples,self.rms_before,self.rms_after)
            || !valid_matrix(self.matrix)
        {
            return Err("相机标定参数无效或拟合误差过大，请核对色卡、曝光与工作空间".into());
        }
        if let Some(d)=&self.dual {
            if !(1500..=25000).contains(&d.warm_kelvin) || !(1500..=25000).contains(&d.cool_kelvin)
                || d.warm_kelvin>=d.cool_kelvin
                || !(d.warm_kelvin..=d.cool_kelvin).contains(&d.scene_kelvin)
                || !valid_measurement(&d.cool_name,d.cool_samples,d.cool_rms_before,d.cool_rms_after)
                || !valid_matrix(d.cool_matrix) || !valid_matrix(self.effective_matrix()) {
                return Err("双光源标定无效。请按由暖到冷选用两个不同的光源，并将色温设在两者之间".into());
            }
        }
        Ok(())
    }

    pub fn pair(mut self,warm_kelvin:u16,cool:&Self,cool_kelvin:u16,scene_kelvin:u16)->Result<Self,String>{
        self.validate()?;
        cool.validate()?;
        if self.dual.is_some() || cool.dual.is_some() {
            return Err("请选择两份单光源标定".into());
        }
        if self.space!=cool.space || self.camera.is_some()!=cool.camera.is_some() {
            return Err("两份标定的工作空间和机身绑定必须一致".into());
        }
        self.check_camera(cool.camera.as_deref())?;
        self.version=2;
        self.dual=Some(Box::new(DualLight{
            warm_kelvin,cool_kelvin,scene_kelvin,
            cool_name:cool.name.clone(),cool_matrix:cool.matrix,cool_samples:cool.samples,
            cool_rms_before:cool.rms_before,cool_rms_after:cool.rms_after,
        }));
        self.validate()?;
        Ok(self)
    }

    pub fn set_light(&mut self,kelvin:u16)->Result<(),String>{
        let d=self.dual.as_mut().ok_or("仅双光源标定可选择光源色温")?;
        let prev=d.scene_kelvin;
        d.scene_kelvin=kelvin;
        if let Err(e)=self.validate() {
            self.dual.as_mut().unwrap().scene_kelvin=prev;
            return Err(e);
        }
        Ok(())
    }

    /// Linear interpolation in reciprocal temperature. The endpoints are
    /// returned verbatim. Camera white balance is an independent RAW control.
    pub fn effective_matrix(&self)->[[f32;3];3]{
        let Some(d)=&self.dual else {return self.matrix;};
        if d.scene_kelvin<=d.warm_kelvin{return self.matrix;}
        if d.scene_kelvin>=d.cool_kelvin{return d.cool_matrix;}
        let inv=|x:u16|1_000_000.0f64/f64::from(x);
        let k=((inv(d.warm_kelvin)-inv(d.scene_kelvin))/(inv(d.warm_kelvin)-inv(d.cool_kelvin))) as f32;
        std::array::from_fn(|r|std::array::from_fn(|c|self.matrix[r][c]+(d.cool_matrix[r][c]-self.matrix[r][c])*k))
    }
    pub fn check_camera(&self, camera: Option<&str>) -> Result<(), String> {
        if let Some(expected) = self.camera.as_deref() {
            if !camera.is_some_and(|s| s.trim().eq_ignore_ascii_case(expected.trim())) {
                return Err(format!(
                    "当前照片的机身为「{}」，该标定适用于「{expected}」",
                    camera.unwrap_or("未知")
                ));
            }
        }
        Ok(())
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let p: Self = read_json(path, 64 * 1024)?;
        p.validate()?;
        Ok(p)
    }
    pub fn save_new(&self, path: &Path) -> Result<PathBuf, String> {
        self.validate()?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            || crate::framepick::is_manifest(path)
        {
            return Err("请保存为新的 .json 相机配置文件".into());
        }
        let data = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::batch::write_new_output(path, &data)
    }
}

// Solve a three-variable normal equation with partial pivoting. Check
// rank on the unregularised Gram matrix before the identity prior is added.
fn solve(mut g: [[f64; 3]; 3], mut y: [f64; 3]) -> Result<[f32; 3], String> {
    for col in 0..3 {
        let mut best = col;
        for i in col + 1..3 {
            if g[i][col].abs() > g[best][col].abs() {
                best = i;
            }
        }
        g.swap(col, best);
        y.swap(col, best);
        let pivot = g[col][col];
        if !pivot.is_finite() || pivot.abs() < 1e-11 {
            return Err("色卡颜色不足，无法解出标定矩阵".into());
        }
        for x in &mut g[col] {
            *x /= pivot;
        }
        y[col] /= pivot;
        for i in 0..3 {
            if i == col {
                continue;
            }
            let t = g[i][col];
            for j in 0..3 {
                g[i][j] -= t * g[col][j];
            }
            y[i] -= t * y[col];
        }
    }
    Ok(y.map(|v| v as f32))
}

impl Chart {
    pub fn load(path: &Path) -> Result<Self, String> {
        read_json(path, 2 * 1024 * 1024)
    }
    pub fn fit(&self) -> Result<CameraProfile, String> {
        let n = self.patches.len();
        if !(MIN_PATCHES..=MAX_PATCHES).contains(&n) {
            return Err("请提供 6 至 4096 个色卡样本".into());
        }
        let mut gram = [[0f64; 3]; 3];
        let mut rhs = [[0f64; 3]; 3];
        let mut pairs = Vec::with_capacity(n);
        for p in &self.patches {
            if p.measured
                .iter()
                .chain(&p.target)
                .any(|v| !(0.0..=1.0).contains(v))
            {
                return Err("每个色块的 RGB 分量必须是 0 到 1 之间的有限小数".into());
            }
            let x = p.measured.map(|v| self.space.linear(v));
            let y = p.target.map(|v| self.space.linear(v));
            for i in 0..3 {
                for j in 0..3 {
                    gram[i][j] += x[i] as f64 * x[j] as f64;
                    rhs[i][j] += y[i] as f64 * x[j] as f64;
                }
            }
            pairs.push((x, y));
        }
        let trace = gram[0][0] + gram[1][1] + gram[2][2];
        if trace < 1e-5 * n as f64 || det(gram) <= 1e-6 * trace.powi(3) {
            return Err("色卡过暗或缺少独立的红绿蓝样本，请核对色块顺序和取样范围".into());
        }
        // Bias towards identity for noisy charts. Identity input stays neutral.
        let lambda = trace * 1e-6;
        for i in 0..3 {
            gram[i][i] += lambda;
            rhs[i][i] += lambda;
        }
        let matrix = [
            solve(gram, rhs[0])?,
            solve(gram, rhs[1])?,
            solve(gram, rhs[2])?,
        ];
        let rms = |m: [[f32; 3]; 3]| {
            let mut s = 0f64;
            for &(x, y) in &pairs {
                for j in 0..3 {
                    s += (dot(m[j], x) as f64 - y[j] as f64).powi(2);
                }
            }
            (s / (3 * n) as f64).sqrt() as f32
        };
        let profile = CameraProfile {
            version: 1,
            name: self.name.trim().to_owned(),
            space: self.space,
            camera: self.camera.clone(),
            matrix,
            strength: 100,
            samples: n,
            rms_before: rms(ID),
            rms_after: rms(matrix),
            dual:None,
        };
        profile.validate()?;
        if profile.rms_before > 1e-5 && profile.rms_after >= profile.rms_before {
            return Err("色卡误差未改善，请检查拍摄光源、网格方向与参考图".into());
        }
        Ok(profile)
    }
}

/// Average only the centre 40% of each cell, in linear light. Charts may
/// have different dimensions. Both must be cropped to their grid, in the
/// same orientation. No ideal colour values are guessed by the program.
fn sample_grid(
    image: &ImageF,
    space: ColorSpace,
    cols: usize,
    rows: usize,
) -> Result<Vec<[f32; 3]>, String> {
    if !(2..=64).contains(&cols)
        || !(2..=64).contains(&rows)
        || cols * rows < MIN_PATCHES
        || image.w < cols * 8
        || image.h < rows * 8
    {
        return Err("网格每边需 2 至 64 格，总数至少 6 格，每格至少 8×8 像素".into());
    }
    let range = |i: usize, n: usize, edge: usize| {
        ((10 * i + 3) * edge / (10 * n))..((10 * i + 7) * edge / (10 * n))
    };
    let mut result = Vec::with_capacity(cols * rows);
    for row in 0..rows {
        for col in 0..cols {
            let mut count = 0;
            let mut sum = [0f64; 3];
            for y in range(row, rows, image.h) {
                for x in range(col, cols, image.w) {
                    let rgb = image.get(y * image.w + x);
                    for c in 0..3 {
                        sum[c] += space.linear(rgb[c]) as f64;
                    }
                    count += 1;
                }
            }
            result.push(sum.map(|s| space.encoded((s / count as f64) as f32)));
        }
    }
    Ok(result)
}

pub fn fit_images(
    measured: &Path,
    reference: &Path,
    settings: &Settings,
    cols: usize,
    rows: usize,
    name: &str,
) -> Result<CameraProfile, String> {
    crate::batch::ensure_output_not_source(measured, reference)
        .map_err(|_| "拍摄色卡与标准色卡图需选择不同文件")?;
    let mut camera = settings.clone();
    camera.camera_profile = None;
    camera.linear_ev = 0.;
    camera.linear_chroma = 0;
    let space = camera.working_space;
    let a = sample_grid(&io::load_edit(measured, &camera)?.img, space, cols, rows)?;
    let b = sample_grid(
        &io::load_edit(
            reference,
            &Settings {
                working_space: space,
                ..Default::default()
            },
        )?
        .img,
        space,
        cols,
        rows,
    )?;
    Chart {
        name: name.to_owned(),
        space,
        camera: Capture::read(measured).camera,
        patches: a
            .into_iter()
            .zip(b)
            .map(|(measured, target)| Patch { measured, target })
            .collect(),
    }
    .fit()
}

/// Fuse camera correction, exposure and chroma. Clamp only at the working
/// space boundary, after all three linear operations.
pub(crate) fn develop(image: &mut ImageF, settings: &Settings, path: &Path) -> Result<(), String> {
    let mut m = ID;
    if let Some(p) = settings.camera_profile.as_ref().filter(|p| p.strength > 0) {
        if p.camera.is_some() {
            p.check_camera(Capture::read(path).camera.as_deref())?;
        }
        let matrix=p.effective_matrix();
        let t = p.strength as f32 * 0.01;
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += t * (matrix[i][j] - m[i][j]);
            }
        }
    }
    if m == ID && settings.linear_ev == 0. && settings.linear_chroma == 0 {
        return Ok(());
    }
    let space = settings.working_space;
    let gain = settings.linear_ev.exp2();
    let chroma = 1. + settings.linear_chroma as f32 * 0.01;
    let weights = space.y();
    image.par_px_mut().for_each(|pixel| {
        let x = [pixel[0], pixel[1], pixel[2]].map(|v| space.linear(v));
        let y = m.map(|r| dot(r, x));
        let l = dot(weights, y);
        for j in 0..3 {
            pixel[j] = space.encoded(gain * (l + (y[j] - l) * chroma));
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const M: [[f32; 3]; 3] = [[0.91, 0.03, 0.01], [0.02, 0.96, 0.01], [0.03, 0.03, 1.08]];
    fn fixture(space: ColorSpace) -> Chart {
        let patches = [
            [0.72, 0.11, 0.04],
            [0.04, 0.57, 0.17],
            [0.14, 0.03, 0.66],
            [0.23, 0.23, 0.23],
            [0.06, 0.25, 0.58],
            [0.45, 0.37, 0.15],
            [0.15, 0.44, 0.17],
            [0.60, 0.51, 0.42],
        ]
        .map(|x| Patch {
            measured: x.map(|v| space.encoded(v)),
            target: M.map(|r| space.encoded(dot(r, x))),
        });
        Chart {
            name: "室内闪光".into(),
            space,
            camera: None,
            patches: patches.to_vec(),
        }
    }
    #[test]
    fn recovers_a_linear_matrix_and_predicts_a_held_out_colour() {
        for space in ColorSpace::ALL {
            let chart = fixture(space);
            let profile = chart.fit().unwrap();
            assert!(profile.rms_after < 1e-5 && profile.rms_before > 0.01);
            let mut settings = Settings {
                camera_profile: Some(profile),
                working_space: space,
                ..Default::default()
            };
            let x = [0.63, 0.28, 0.08];
            let mut patch = ImageF::from_vec(1, 1, x.map(|v| space.encoded(v)).to_vec());
            let unedited = patch.data.clone();
            for strength in [0, 50, 100] {
                settings.camera_profile.as_mut().unwrap().strength = strength;
                patch.data.clone_from(&unedited);
                develop(&mut patch, &settings, Path::new("synthetic")).unwrap();
                for c in 0..3 {
                    let y = x[c] + (dot(M[c], x) - x[c]) * strength as f32 / 100.;
                    assert!((space.linear(patch.get(0)[c]) - y).abs() < 3e-5);
                }
            }
        }
    }
    #[test]
    fn invalid_inputs_cannot_silently_produce_a_profile() {
        let chart = fixture(ColorSpace::Srgb);
        let mut bad = chart.clone();
        bad.patches.truncate(5);
        assert!(bad.fit().is_err());
        for v in [f32::NAN, 1.1, -0.1] {
            let mut bad = chart.clone();
            bad.patches[0].target[1] = v;
            assert!(bad.fit().is_err());
        }
        let mut grey = chart.clone();
        for (i, p) in grey.patches.iter_mut().enumerate() {
            p.measured = [0.1 * i as f32; 3];
        }
        assert!(grey.fit().is_err());
        let mut p = chart.fit().unwrap();
        p.camera = Some("camera A".into());
        assert!(p.check_camera(None).is_err());
        assert!(p.check_camera(Some("Camera B")).is_err());
        assert!(p.check_camera(Some(" camera a ")).is_ok());
        p.matrix[0] = p.matrix[1];
        assert!(p.validate().is_err());
        assert!(serde_json::from_str::<CameraProfile>(r#"{"samples":24}"#).is_err());
    }
    #[test]
    fn chart_grid_ignores_borders_and_rejects_too_small_or_bad_grids() {
        let mut im = ImageF::new(96, 64);
        for y in 0..64 {
            for x in 0..96 {
                if (7..25).contains(&(x % 32)) && (7..25).contains(&(y % 32)) {
                    im.set(y * 96 + x, [(x / 32 + y / 32 * 3) as f32 / 6.; 3]);
                }
            }
        }
        for (i, p) in sample_grid(&im, ColorSpace::DisplayP3, 3, 2)
            .unwrap()
            .iter()
            .enumerate()
        {
            assert!((p[0] - i as f32 / 6.).abs() < 0.00001);
        }
        for (cols, rows) in [(0, 3), (2, 2), (20, 3), (usize::MAX, 8)] {
            assert!(sample_grid(&im, ColorSpace::Srgb, cols, rows).is_err());
        }
    }
    #[test]
    fn non_raw_restore_preserves_only_development_for_rgb() {
        let raw = Settings {
            denoise: 40,
            working_space: ColorSpace::DisplayP3,
            linear_ev: 1.,
            linear_chroma: -100,
            ..Default::default()
        };
        assert_eq!(raw.clone().for_source(true), raw);
        let s = raw.for_source(false);
        assert_eq!(s.denoise, 0);
        assert!(!s.neutral());
        let mut im = ImageF::from_vec(1, 1, vec![0.6, 0.23, 0.06]);
        let expected = dot(
            s.working_space.y(),
            im.get(0).map(|v| s.working_space.linear(v)),
        ) * 2.;
        develop(&mut im, &s, Path::new("unused")).unwrap();
        assert!(im
            .data
            .iter()
            .all(|&v| (v - s.working_space.encoded(expected)).abs() < 1e-5));
        let mut doc = crate::project::Project::default();
        doc.raw = s;
        assert_eq!(
            crate::project::Project::from_json(&doc.to_json().unwrap())
                .unwrap()
                .raw,
            doc.raw
        );
    }
    #[test]
    fn paired_calibration_interpolates_in_mireds_without_changing_raw_white_balance() {
        let warm=fixture(ColorSpace::DisplayP3).fit().unwrap();
        let mut cool=warm.clone();
        cool.matrix=ID;
        cool.name="日光".into();
        let mut profile=warm.clone().pair(3000,&cool,6000,3000).unwrap();
        assert_eq!(profile.effective_matrix(),warm.matrix);
        profile.set_light(6000).unwrap();
        assert_eq!(profile.effective_matrix(),cool.matrix);
        profile.set_light(4000).unwrap();
        for (j,row) in profile.effective_matrix().iter().enumerate(){
            for (i,v) in row.iter().enumerate(){
                assert!((*v-(warm.matrix[j][i]+cool.matrix[j][i])*0.5).abs()<1e-6);
            }
        }
        let saved=serde_json::to_string(&profile).unwrap();
        let restored:CameraProfile=serde_json::from_str(&saved).unwrap();
        assert_eq!(profile,restored);
        assert!(profile.set_light(2000).is_err());
        assert_eq!(profile,restored);
        assert!(warm.clone().pair(3000,&cool,3000,3000).is_err());
        assert!(warm.clone().pair(3000,&profile,6000,4200).is_err());
        let mut mismatch=cool.clone();
        mismatch.camera=Some("Other".into());
        assert!(warm.clone().pair(3000,&mismatch,6000,4000).is_err());
        mismatch=cool.clone();
        mismatch.space=ColorSpace::Srgb;
        assert!(warm.pair(3000,&mismatch,6000,4000).is_err());
        let settings=Settings{kelvin:5400,camera_profile:Some(profile.clone()),working_space:ColorSpace::DisplayP3,..Default::default()};
        let mut img=ImageF::from_vec(1,1,vec![0.4,0.54,0.6]);
        let input=img.get(0).map(|n|settings.working_space.linear(n));
        develop(&mut img,&settings,Path::new("unbound")).unwrap();
        let expected=profile.effective_matrix().map(|row|settings.working_space.encoded(dot(row,input)));
        for (a,b) in img.get(0).into_iter().zip(expected){assert!((a-b).abs()<1e-5);}
        assert_eq!(settings.kelvin,5400);
    }
}

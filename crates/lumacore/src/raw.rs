//! Sensor-domain development. The default path stays with Rawler so reopening
//! photos without a recipe continues to reproduce the previous rendition.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    /// 0 uses the as-shot white balance. Kelvin is an approximate illuminant.
    pub kelvin: u16,
    pub tint: i16,
    pub exposure_ev: f32,
    pub recovery: u8,
    pub denoise: u8,
    pub neural: u8,
    /// Signed offsets from camera levels, in original sensor code values.
    pub black_offset: i16,
    pub white_offset: i16,
    pub bilinear: bool,
    pub dcp: Option<PathBuf>,
    /// Optional profile look table and tone curve, separate from calibration.
    pub look: bool,
    /// Linear development is also available for ICC-tagged RGB files.
    pub linear_ev: f32,
    pub linear_chroma: i16,
    pub working_space: crate::io::ColorSpace,
    /// The profile travels with the recipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_profile: Option<crate::professional::CameraProfile>,
}
impl Settings {
    pub fn neutral(&self) -> bool {
        self == &Self::default()
    }
    /// Avoid applying sensor controls to an RGB photo when copying a recipe.
    pub fn for_source(self, is_raw: bool) -> Self {
        if is_raw { return self; }
        Self {
            working_space: self.working_space,
            camera_profile: self.camera_profile,
            linear_ev: self.linear_ev,
            linear_chroma: self.linear_chroma,
            ..Default::default()
        }
    }
    pub fn sensor_only(&self) -> Self {
        Self { working_space: Default::default(), camera_profile: None,
            linear_ev: 0., linear_chroma: 0, ..self.clone() }
    }
    pub fn validate_rgb(&self) -> Result<(), String> {
        if !(-5.0..=5.0).contains(&self.linear_ev) || !(-100..=100).contains(&self.linear_chroma) {
            return Err("线性曝光或色度超出范围".into());
        }
        if let Some(p) = &self.camera_profile {
            p.validate()?;
            if p.space != self.working_space {
                return Err(format!("标定需要 {} 工作空间，请切换空间或移除标定", p.space.label()));
            }
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<(), String> {
        self.validate_rgb()?;
        if self.kelvin != 0 && !(2500..=12000).contains(&self.kelvin)
            || !(-100..=100).contains(&self.tint)
            || !(-5.0..=5.0).contains(&self.exposure_ev)
            || self.recovery > 100
            || self.denoise > 100
            || self.neural > 100
        {
            return Err("RAW 参数超出范围".into());
        }
        if self.neural != 0 && self.denoise != 0 {
            return Err("快速 RAW 降噪与 RawNIND 请只选一种".into());
        }
        if !(-512..=512).contains(&self.black_offset) || !(-8192..=8192).contains(&self.white_offset) {
            return Err("感光黑白电平偏移超出范围".into());
        }
        if self.look && self.dcp.is_none() {
            return Err("请先选择 DCP 相机配置".into());
        }
        Ok(())
    }
}

#[cfg(feature = "raw")]
mod neural;
#[cfg(feature = "raw")]
mod profile;
pub fn neural_model() -> Option<PathBuf> {
    #[cfg(feature = "ort")]
    {
        crate::onnx::find_model("LUMA_RAWNIND_MODEL", &["models/rawnind-bayer.onnx"], &[])
    }
    #[cfg(not(feature = "ort"))]
    {
        None
    }
}
#[cfg(feature = "raw")]
mod sensor;
#[cfg(feature = "raw")]
pub(crate) use sensor::develop;

#[cfg(feature = "raw")]
pub fn profile_info(path: &std::path::Path) -> Result<String, String> {
    profile::Profile::load(path).map(|v| v.description())
}
#[cfg(not(feature = "raw"))]
pub fn profile_info(_path: &std::path::Path) -> Result<String, String> {
    Err("此构建未启用 RAW".into())
}

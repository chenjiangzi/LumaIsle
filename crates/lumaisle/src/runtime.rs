//! One place for the pieces every entry point needs: the model paths and the two render
//! entry points. `gui`, `cli`, `serve`, `export` and `preview` all go through here, so the
//! four models are probed once per process instead of once per call site.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use lumacore::batch::{self, BatchOptions};
#[cfg(test)]
use lumacore::io;

pub(crate) fn taste_file()->Option<PathBuf>{
    directories::BaseDirs::new().map(|dirs|dirs.config_dir().join("lumaisle").join("portrait-taste-v1.json"))
}
fn preference() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|dirs| dirs.config_dir().join("lumaisle").join("directml-1.5"))
}

pub fn prefer_gpu() -> bool {
    preference().is_some_and(|p| p.is_file())
}

fn denoise_preference() -> Option<PathBuf> {
    preference().map(|p| p.with_file_name("cpu-rgb-denoise-v1"))
}
pub fn cpu_denoise() -> bool {
    denoise_preference().is_some_and(|p|p.is_file())
}
pub fn set_gpu(enabled:bool)->Result<(),String>{
    set_flag(preference(),enabled,b"DirectML")
}
pub fn set_cpu_denoise(enabled:bool)->Result<(),String>{
    set_flag(denoise_preference(),enabled,b"1")
}
fn set_flag(path:Option<PathBuf>,enabled:bool,token:&[u8])->Result<(),String>{
    let path=path.ok_or("找不到配置目录")?;
    if enabled { batch::write_file(&path,token) }
    else if path.exists() { std::fs::remove_file(path).map_err(|e|e.to_string()) }
    else { Ok(()) }
}

/// The four vendor model paths, probed once per process.
pub struct ModelRegistry {
    pub texture_model: Option<Arc<PathBuf>>,
    pub hair_model: Option<Arc<PathBuf>>,
    pub facemesh_model: Option<Arc<PathBuf>>,
    pub bg_model: Option<Arc<PathBuf>>,
}

impl ModelRegistry {
    /// The process-wide registry. The first call probes the disk; later calls reuse it.
    pub fn global() -> &'static ModelRegistry {
        static REGISTRY: OnceLock<ModelRegistry> = OnceLock::new();
        REGISTRY.get_or_init(|| ModelRegistry {
            texture_model: lumacore::zrdn::default_model().map(Arc::new),
            hair_model: lumacore::hair::default_model().map(Arc::new),
            facemesh_model: lumacore::facemesh::default_model().map(Arc::new),
            bg_model: lumacore::bg::default_model().map(Arc::new),
        })
    }

    /// Writes the four model paths into `options`.
    pub fn apply_to(&self, options: &mut BatchOptions) {
        options.texture_model = self.texture_model.clone();
        options.hair_model = self.hair_model.clone();
        options.facemesh_model = self.facemesh_model.clone();
        options.bg_model = self.bg_model.clone();
    }
}

pub use lumacore::batch::render as render_one;

/// Processes every image in `input` into `output` with the built-in engine, passing the
/// progress callback and the `--max-in-flight` limit straight through.
pub fn render_batch_rust(
    input: &Path,
    output: &Path,
    options: &BatchOptions,
    overwrite: bool,
    max_in_flight: usize,
    on_progress: &(dyn Fn(usize, usize, &str) + Sync),
) -> batch::BatchReport {
    batch::run_folder_limited(input, output, options, overwrite, max_in_flight, on_progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumacore::image::ImageF;

    #[test]
    fn model_registry_singleton_populates_batch_options_consistently() {
        let a = ModelRegistry::global();
        let b = ModelRegistry::global();
        assert!(std::ptr::eq(a, b), "the registry must be a process-wide singleton");

        let mut options = BatchOptions::default();
        ModelRegistry::global().apply_to(&mut options);
        assert_eq!(options.texture_model.is_some(), a.texture_model.is_some());
        assert_eq!(options.hair_model.is_some(), a.hair_model.is_some());
        assert_eq!(options.facemesh_model.is_some(), a.facemesh_model.is_some());
        assert_eq!(options.bg_model.is_some(), a.bg_model.is_some());

        // Applying twice must be idempotent.
        let mut again = BatchOptions::default();
        ModelRegistry::global().apply_to(&mut again);
        assert_eq!(again.texture_model, options.texture_model);
        assert_eq!(again.facemesh_model, options.facemesh_model);

    }

    #[test]
    fn render_one_rust_matches_batch_render_byte_for_byte() {
        let mut img = ImageF::new(64, 48);
        for (i, v) in img.data.iter_mut().enumerate() {
            *v = ((i % 97) as f32) / 97.0;
        }
        let source = io::Source { img, exif_segment: None, orientation: 1, format: None };

        let mut options = BatchOptions::default();
        options.working_px = 300;
        options.jobs = 1;
        ModelRegistry::global().apply_to(&mut options);

        let direct = batch::render(&source, &options).expect("direct render");
        let through = render_one(&source, &options).expect("runtime render");

        assert_eq!(through.width, direct.width);
        assert_eq!(through.height, direct.height);
        assert_eq!(
            through.bytes, direct.bytes,
            "runtime::render_one must not change a single output byte"
        );
    }
}

//! Asynchronous background thumbnail renderer for real-photo preset & LUT preview cards.
//!
//! Renders tiny (`96px` long-edge) previews of the active photo through each workspace portrait
//! preset and catalog `.cube` LUT off the UI thread so switching photos never stalls frames
//! and preset tiles display genuine live previews of the user's own photo (zero external assets).

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
};

use lumacore::{
    cube::CubeLut,
    engine::{self, Assets},
    image::ImageF,
    params::Params,
};

use crate::{
    export::OnUpdate,
    preview::{PhotoId, PreviewFrame, PreviewRequest},
};

pub const PRESET_THUMB_EDGE: usize = 96;
// Two-column film cards need more detail than the compact portrait presets.
const LUT_THUMB_EDGE: usize = 256;

pub enum ThumbItem {
    Original { key: String },
    Preset { key: String, params: Params },
    Lut { key: String, path: PathBuf, intensity: f32 },
}

pub struct ThumbBatchRequest {
    pub screen:crate::monitor::Profile,
    pub working_space:lumacore::io::ColorSpace,
    pub photo_id: PhotoId,
    pub base: Arc<ImageF>,
    /// A LUT replaces group 14 in the current edit, just as a hover preview does.
    pub edit: Option<PreviewRequest>,
    pub items: Vec<ThumbItem>,
}

pub struct ThumbReady {
    pub generation: u64,
    pub photo_id: PhotoId,
    pub key: String,
    pub frame: PreviewFrame,
}

enum WorkerMsg {
    Run(u64, ThumbBatchRequest),
    Shutdown,
}

pub struct PresetThumbWorker {
    tx: mpsc::Sender<WorkerMsg>,
    rx: mpsc::Receiver<ThumbReady>,
    gen: Arc<AtomicU64>,
    handle: Option<JoinHandle<()>>,
}

impl PresetThumbWorker {
    pub fn new(on_update: Option<OnUpdate>) -> Self {
        let (tx, job_rx) = mpsc::channel::<WorkerMsg>();
        let (res_tx, rx) = mpsc::channel::<ThumbReady>();
        let gen = Arc::new(AtomicU64::new(0));
        let gen_worker = Arc::clone(&gen);

        let handle = std::thread::Builder::new()
            .name("preset-thumb-worker".into())
            .spawn(move || {
                while let Ok(msg) = job_rx.recv() {
                    let (job_gen, mut req) = match msg {
                        WorkerMsg::Shutdown => break,
                        WorkerMsg::Run(g, r) => (g, r),
                    };
                    // Drain any superseded batch already waiting in queue
                    let mut latest_gen = job_gen;
                    let mut stop = false;
                    while let Ok(next) = job_rx.try_recv() {
                        match next {
                            WorkerMsg::Shutdown => {
                                stop = true;
                                break;
                            }
                            WorkerMsg::Run(g, r) => {
                                latest_gen = g;
                                req = r;
                            }
                        }
                    }
                    if stop {
                        break;
                    }
                    if gen_worker.load(Ordering::Acquire) != latest_gen {
                        continue;
                    }

                    let models = crate::runtime::ModelRegistry::global();
                    let mut assets = Assets {
                        working_space:req.working_space,
                        bg_model: models.bg_model.clone(),
                        facemesh_model: models.facemesh_model.clone(),
                        ..Default::default()
                    };
                    let mut engine = engine::Engine::new();
                    let mut params = Params::default();
                    let render_scale = if let Some(edit) = req.edit {
                        let cropped = if edit.crop.is_identity() {
                            edit.base
                        } else {
                            Arc::new(edit.crop.apply(&edit.base))
                        };
                        let tiny = cropped.fit_within(LUT_THUMB_EDGE);
                        let ratio = tiny.w.max(tiny.h) as f32 / cropped.w.max(cropped.h).max(1) as f32;
                        engine.set_source(tiny);
                        engine.set_liquify(edit.liquify);
                        engine.set_anchors(edit.anchors);
                        params = edit.params;
                        assets.reference = edit.reference;
                        assets.texture_model = models.texture_model.clone();
                        assets.hair_model = models.hair_model.clone();
                        edit.scale * ratio
                    } else {
                        let tiny = req.base.fit_within(PRESET_THUMB_EDGE);
                        let scale = tiny.w.max(tiny.h) as f32 / 3000.;
                        engine.set_source(tiny);
                        scale
                    };
                    // Cache the expensive stages before the LUT across the whole batch.
                    let stale = || gen_worker.load(Ordering::Acquire) != latest_gen;
                    for item in req.items {
                        if stale() { break; }
                        let key = match item {
                            ThumbItem::Original { key } => {
                                assets.cube = None;
                                key
                            }
                            ThumbItem::Preset { key, params: p } => {
                                params = p;
                                key
                            }
                            ThumbItem::Lut { key, path, intensity } => {
                                let Ok(lut) = CubeLut::load(&path) else { continue };
                                assets.cube = Some(Arc::new(lut));
                                params.cube_intensity = intensity;
                                key
                            }
                        };
                        if let Ok(Some(rendered)) = engine.render_cancellable(&params, &assets, render_scale, stale) {
                            if stale() { break; }
                            let Ok(frame)=crate::monitor::frame(&rendered,req.working_space,&req.screen) else {continue;};
                            if res_tx
                                .send(ThumbReady {
                                    generation: latest_gen,
                                    photo_id: req.photo_id,
                                    key,
                                    frame,
                                })
                                .is_err()
                            {
                                return;
                            }
                            if let Some(cb) = &on_update {
                                cb();
                            }
                        }
                    }
                }
            })
            .ok();

        Self { tx, rx, gen, handle }
    }

    pub fn submit(&self, req: ThumbBatchRequest) {
        let g = self.gen.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(WorkerMsg::Run(g, req));
    }

    pub fn cancel(&self) {
        self.gen.fetch_add(1, Ordering::AcqRel);
    }

    pub fn current(&self, ready: &ThumbReady) -> bool {
        ready.generation == self.gen.load(Ordering::Acquire)
    }

    pub fn drain(&self) -> Vec<ThumbReady> {
        let mut out = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            if self.current(&item) { out.push(item); }
        }
        out
    }

    pub fn shutdown(&mut self) {
        self.gen.fetch_add(1, Ordering::AcqRel);
        let _ = self.tx.send(WorkerMsg::Shutdown);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for PresetThumbWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn lut_cards_replace_existing_lut_and_keep_crop_exposure_and_revision() {
        use crate::preview::RenderSpec;
        let base = Arc::new(ImageF::from_vec(80, 60, vec![0.3; 80 * 60 * 3]));
        let spec = RenderSpec {
            photo_id: PhotoId(27), source_rev: 1, crop_rev: 2, recipe_gen: 3, working_px: 80,
        };
        let path = std::env::temp_dir().join(format!("lumaisle-thumbs-{}.cube", std::process::id()));
        std::fs::write(&path, "LUT_1D_SIZE 2\n0 0 0\n0.7 0.8 1\n").unwrap();
        let edit = PreviewRequest {
            screen:None,
            working_space:Default::default(),
            spec, base: base.clone(),
            crop: lumacore::crop::Crop { w: 0.5, rotation: 1, ..Default::default() },
            params: Params { exposure_c: 45., ..Default::default() },
            cube: Some(Arc::new(CubeLut::parse("LUT_1D_SIZE 2\n0 0 0\n0.05 0.05 0.05\n").unwrap())),
            liquify: Default::default(), anchors: None, scale: 1.,
            need_untouched: false, reference: None, interactive_max_edge: None,
        };
        let mut worker = PresetThumbWorker::new(None);
        worker.submit(ThumbBatchRequest {
            screen:None,
            working_space:Default::default(),
            photo_id: spec.photo_id, base, edit: Some(edit.clone()),
            items: vec![
                ThumbItem::Original { key: "clean".into() },
                ThumbItem::Lut { key: "look".into(), path: path.clone(), intensity: 63. },
            ],
        });
        let mut frames = Vec::new();
        let start = Instant::now();
        while frames.len() < 2 && start.elapsed() < Duration::from_secs(10) {
            frames.extend(worker.drain());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(frames.len(), 2);
        let cropped = edit.crop.apply(&edit.base);
        for (n, cube) in [None, Some(Arc::new(CubeLut::load(&path).unwrap()))].into_iter().enumerate() {
            let mut p = edit.params.clone();
            if cube.is_some() { p.cube_intensity = 63.; }
            let expected = engine::process(&cropped, &p, &Assets { cube, ..Default::default() },
                edit.scale, &edit.liquify, None).unwrap();
            assert_eq!(frames[n].frame.pixels, PreviewFrame::from_image_f(&expected).pixels);
            assert!(worker.current(&frames[n]));
        }
        assert_ne!(frames[0].frame.pixels, frames[1].frame.pixels);
        worker.cancel();
        assert!(!worker.current(&frames[0]));
        worker.shutdown();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn worker_generates_real_photo_preset_thumbnails_off_thread() {
        let mut worker = PresetThumbWorker::new(None);
        let mut base = ImageF::new(160, 120);
        for i in 0..base.n() {
            base.set(i, [0.45, 0.35, 0.30]);
        }
        let mut warm = Params::default();
        warm.exposure_c = 30.0;
        warm.sewn_c = 25.0;

        worker.submit(ThumbBatchRequest {
            screen:None,
            working_space:Default::default(),
            photo_id: PhotoId(42),
            base: Arc::new(base),
            edit: None,
            items: vec![
                ThumbItem::Original { key: "original".into() },
                ThumbItem::Preset { key: "warm".into(), params: warm },
            ],
        });

        let start = Instant::now();
        let mut got = Vec::new();
        while got.len() < 2 && start.elapsed() < Duration::from_secs(5) {
            got.extend(worker.drain());
            std::thread::sleep(Duration::from_millis(5));
        }
        worker.shutdown();
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|r| r.photo_id == PhotoId(42)));
        assert!(got.iter().all(|r| r.frame.width == PRESET_THUMB_EDGE));
        let orig = got.iter().find(|r| r.key == "original").unwrap();
        let warm_f = got.iter().find(|r| r.key == "warm").unwrap();
        assert_ne!(orig.frame.pixels, warm_f.frame.pixels, "preset thumbnail must visually differ from original");
    }
}

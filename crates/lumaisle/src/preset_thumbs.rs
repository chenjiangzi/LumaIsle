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
    liquify::Liquify,
    params::Params,
};

use crate::{
    export::OnUpdate,
    preview::{PhotoId, PreviewFrame},
};

pub const PRESET_THUMB_EDGE: usize = 96;

pub enum ThumbItem {
    Original { key: String },
    Preset { key: String, params: Params },
    Lut { key: String, path: PathBuf, intensity: f32 },
}

pub struct ThumbBatchRequest {
    pub photo_id: PhotoId,
    pub base: Arc<ImageF>,
    pub items: Vec<ThumbItem>,
}

pub struct ThumbReady {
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

                    // Downscale once to 96px long edge (~96x64 = 6k pixels)
                    let long = req.base.w.max(req.base.h).max(1);
                    let tiny = if long <= PRESET_THUMB_EDGE {
                        (*req.base).clone()
                    } else {
                        let scale = PRESET_THUMB_EDGE as f32 / long as f32;
                        let tw = ((req.base.w as f32 * scale).round() as usize).max(1);
                        let th = ((req.base.h as f32 * scale).round() as usize).max(1);
                        req.base.resize(tw, th)
                    };
                    let render_scale = tiny.w.max(tiny.h) as f32 / 3000.0;

                    let models=crate::runtime::ModelRegistry::global();
                    let assets=Assets {bg_model:models.bg_model.clone(),facemesh_model:models.facemesh_model.clone(),..Default::default()};
                    for item in req.items {
                        if gen_worker.load(Ordering::Acquire) != latest_gen {
                            break;
                        }
                        let (key, img_opt) = match item {
                            ThumbItem::Original { key } => (key, Some(tiny.clone())),
                            ThumbItem::Preset { key, params } => {
                                let out = engine::process(
                                    &tiny,
                                    &params,
                                    &assets,
                                    render_scale,
                                    &Liquify::default(),
                                    None,
                                )
                                .ok();
                                (key, out)
                            }
                            ThumbItem::Lut { key, path, intensity } => {
                                let out = CubeLut::load(&path).ok().map(|lut| {
                                    lut.apply(&tiny, (intensity / 100.0).clamp(0.0, 1.0))
                                });
                                (key, out)
                            }
                        };
                        if let Some(rendered) = img_opt {
                            let frame = PreviewFrame::from_image_f(&rendered);
                            if res_tx
                                .send(ThumbReady {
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

    pub fn drain(&self) -> Vec<ThumbReady> {
        let mut out = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            out.push(item);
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
            photo_id: PhotoId(42),
            base: Arc::new(base),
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

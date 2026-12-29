//! Asynchronous preview rendering pipeline for the egui frontend (P0).
//!
//! Design invariants:
//! - The egui UI thread never runs `lumacore::engine::Engine::render` or preview cropping.
//! - Exactly one background worker thread owns a single `Engine` initialized inside that thread
//!   (no `unsafe`, no cross-thread `Engine` transfer).
//! - Pending work is strictly capacity-1 latest-only: rapid mutations overwrite the unstarted job
//!   in place without queuing a backlog.
//! - Completed results live in a strictly capacity-1 bounded slot (latest-only overwrite) so memory
//!   never grows unboundedly even if the UI pauses polling.
//! - Enqueuing passes `Arc<ImageF>` by pointer clone — never copies whole preview images to queue.
//! - Every job carries a stable `PhotoId` plus `(source_rev, crop_rev, recipe_gen, working_px,
//!   request_gen)` so stale frames from photo switches, crop changes, or superseded recipes are
//!   rejected both in the worker and on the UI thread.
//! - Texture creation/updates (`egui::TextureHandle`) happen exclusively on the UI thread.
//! - Preview low-resolution buffers never feed export.

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
};

use eframe::egui;
use lumacore::{
    crop::Crop,
    cube::CubeLut,
    engine::{Assets, Engine},
    image::ImageF,
    liquify::Liquify,
    params::Params,
    reshape::Anchors,
};

/// Stable monotonic identity assigned to each opened photo (never reuses a Vec index).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhotoId(pub u64);

/// Identifies a specific cropped preview source inside the worker's `Engine`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceKey {
    pub photo_id: PhotoId,
    pub source_rev: u64,
    pub crop_rev: u64,
}

/// Content specification of a preview render (independent of submission sequence number).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RenderSpec {
    pub photo_id: PhotoId,
    pub source_rev: u64,
    pub crop_rev: u64,
    pub recipe_gen: u64,
    pub working_px: u32,
}

impl RenderSpec {
    pub fn source_key(&self) -> SourceKey {
        SourceKey {
            photo_id: self.photo_id,
            source_rev: self.source_rev,
            crop_rev: self.crop_rev,
        }
    }
}

/// Full identity + generation key carried by each submitted preview job and outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderKey {
    pub spec: RenderSpec,
    /// Globally monotonic request generation inside a `PreviewWorker`.
    pub request_gen: u64,
}

impl RenderKey {
    pub fn photo_id(&self) -> PhotoId {
        self.spec.photo_id
    }

    pub fn source_key(&self) -> SourceKey {
        self.spec.source_key()
    }
}

/// One preview render request sent from the UI thread to the worker.
///
/// `base` is shared via `Arc<ImageF>` so queuing never copies pixel buffers.
#[derive(Clone)]
pub struct PreviewRequest {
    pub screen:crate::monitor::Profile,
    pub working_space: lumacore::io::ColorSpace,
    pub spec: RenderSpec,
    /// Preview-resolution base image (long edge <= PREVIEW_EDGE). Never used for export.
    pub base: Arc<ImageF>,
    pub crop: Crop,
    pub params: Params,
    pub cube: Option<Arc<CubeLut>>,
    pub liquify: Liquify,
    pub anchors: Option<Anchors>,
    /// Preview resolution relative to `working_px`.
    pub scale: f32,
    /// True when the UI does not yet hold the untouched A/B texture for `spec.source_key()`.
    pub need_untouched: bool,
    /// 第 3 组「AI 仿色」的参考图；None 时与基线逐字节一致。
    pub reference: Option<Arc<ImageF>>,
    /// Interactive fast preview: when `Some(edge)` the finished frame is downsampled to `edge`
    /// before it is handed to the UI. The engine still renders from the full preview base and
    /// the same `RenderKey`, so the frame that settles after a drag is always the full 1100px
    /// one. Never affects export.
    pub interactive_max_edge: Option<usize>,
}

struct QueuedJob {
    key: RenderKey,
    request: PreviewRequest,
}

/// CPU-side RGBA8 image converted on the worker thread; uploaded to GPU on the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewFrame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<egui::Color32>,
}

impl PreviewFrame {
    /// Display conversion must not modify the engine cache used by the next edit.
    pub fn from_working(img:&ImageF,working:lumacore::io::ColorSpace)->Result<Self,String>{
        Ok(Self::from_image_f(lumacore::working_rgb::for_display(img,working)?.as_ref()))
    }
    /// Converts `ImageF` directly into `Color32` pixels using parallel u8 quantization.
    pub fn from_image_f(img: &ImageF) -> Self {
        let rgb = img.to_u8();
        let mut pixels = Vec::with_capacity(img.n());
        for c in rgb.chunks_exact(3) {
            pixels.push(egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 255));
        }
        Self { width: img.w, height: img.h, pixels }
    }

    /// Moves the pixel buffer into an `egui::ColorImage` without copying.
    pub fn into_color_image(self) -> egui::ColorImage {
        egui::ColorImage {
            size: [self.width, self.height],
            pixels: self.pixels,
        }
    }
}

/// Companion update for the A/B comparison ("原图") texture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UntouchedUpdate {
    /// UI already has the matching cropped original texture.
    Unchanged,
    /// Cropped original pixels are identical to `rendered` (passthrough render).
    SameAsRendered,
    /// Fresh cropped original frame matching the new crop/photo.
    Frame(PreviewFrame),
}

/// Successful worker output ready for UI-thread texture upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewOutput {
    /// Metering and scopes remain independent of a machine-specific ICC.
    pub analysis:Option<PreviewFrame>,
    pub rendered: PreviewFrame,
    pub untouched: UntouchedUpdate,
}

/// Completed outcome returned from the worker to the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewOutcome {
    pub key: RenderKey,
    pub result: Result<PreviewOutput, String>,
}

/// Explicit state of the capacity-1 pending queue and single worker thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueState {
    /// Pending slot is empty and worker is idle.
    Empty,
    /// Worker is rendering one job (or waking to pick up a job) with no queued replacement.
    Running,
    /// Worker is rendering one job and 1 latest-only job waits in the pending slot.
    RunningWithPending,
    /// Worker has shut down (or failed to start).
    Stopped,
}

/// High-level status of the preview pipeline for UI display and diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewStatus {
    /// Queue empty and no active error.
    Idle,
    /// Active render in progress (optionally with 1 latest-only replacement waiting).
    Rendering { key: RenderKey, has_pending: bool },
    /// Active target rendered cleanly and is displayed.
    Ready { key: RenderKey },
    /// Active target failed to render; UI preserves the previous good frame if any.
    Failed { key: RenderKey, error: String },
    /// Worker has shut down cleanly.
    Shutdown,
}

/// Deterministic counters for observability and automated regression tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreviewMetrics {
    pub submitted: u64,
    pub coalesced: u64,
    pub cancelled_pending: u64,
    pub executed: u64,
    pub completed: u64,
    pub stale_dropped: u64,
    pub result_overwritten: u64,
    pub errors: u64,
    /// Worker time of successful current frames, excluding queueing and screen refresh.
    pub timed: u64,
    pub last_us: u64,
    pub total_us: u64,
    pub peak_us: u64,
}

/// Freshness probe shared with the worker renderer.
#[derive(Clone)]
pub struct StaleProbe {
    request_gen: u64,
    shared: Arc<Shared>,
}

impl StaleProbe {
    pub fn is_stale(&self) -> bool {
        self.shared.shutdown_atomic.load(Ordering::Acquire)
            || self.request_gen < self.shared.latest_gen_atomic.load(Ordering::Acquire)
    }
}

struct SharedState {
    /// Strictly capacity-1 latest-only pending slot.
    pending: Option<QueuedJob>,
    /// Key of the single job currently executing in the worker.
    in_flight: Option<RenderKey>,
    /// Strictly capacity-1 bounded result slot (latest completed outcome only).
    result: Option<PreviewOutcome>,
    /// Weak link to the engine's cached image before local grading, never an extra copy.
    range_input: Option<(RenderKey, std::sync::Weak<ImageF>)>,
    /// Monotonic latest valid generation; outcomes with `request_gen < latest_gen` are stale.
    latest_gen: u64,
    /// Signals worker exit.
    shutdown: bool,
    metrics: PreviewMetrics,
}

struct Shared {
    state: Mutex<SharedState>,
    wake_worker: Condvar,
    latest_gen_atomic: AtomicU64,
    shutdown_atomic: AtomicBool,
}

/// Worker-local state for the real `lumacore::engine::Engine`.
/// Initialized and used exclusively inside the single worker thread.
/// How many per-source light feature sets the preview worker keeps. No pixels are stored.
const MAX_FEATURE_CACHE: usize = 4;

struct EngineWorkerState {
    engine: Engine,
    draft_engine: Engine,
    draft_source: Option<(SourceKey, usize, Arc<ImageF>)>,
    loaded_source: Option<SourceKey>,
    /// Bounded LRU of light features, keyed by source. Least recently used first.
    feature_cache: std::collections::VecDeque<(SourceKey, lumacore::engine::PreviewFeatures)>,
    loaded_cropped: Option<Arc<ImageF>>,
    texture_model: Option<Arc<PathBuf>>,
    hair_model: Option<Arc<PathBuf>>,
    facemesh_model: Option<Arc<PathBuf>>,
    bg_model: Option<Arc<PathBuf>>,
}

impl EngineWorkerState {
    fn new() -> Self {
        Self {
            engine: Engine::new(),
            draft_engine: Engine::new(),
            draft_source: None,
            loaded_source: None,
            feature_cache: std::collections::VecDeque::new(),
            loaded_cropped: None,
            texture_model: crate::runtime::ModelRegistry::global().texture_model.clone(),
            hair_model: crate::runtime::ModelRegistry::global().hair_model.clone(),
            facemesh_model: crate::runtime::ModelRegistry::global().facemesh_model.clone(),
            bg_model: crate::runtime::ModelRegistry::global().bg_model.clone(),
        }
    }

    /// Keeps the light features of the photo we are leaving, evicting past `MAX_FEATURE_CACHE`.
    fn stash_features(&mut self, key: SourceKey) {
        let features = self.engine.export_features();
        self.feature_cache.retain(|(k, _)| *k != key);
        self.feature_cache.push_back((key, features));
        while self.feature_cache.len() > MAX_FEATURE_CACHE {
            self.feature_cache.pop_front();
        }
    }

    /// Restores previously kept features for `key` and refreshes its recency.
    /// Returns whether a cached entry was found.
    fn restore_features(&mut self, key: SourceKey) -> bool {
        let Some(pos) = self.feature_cache.iter().position(|(k, _)| *k == key) else {
            return false;
        };
        let entry = self.feature_cache.remove(pos).expect("entry");
        self.engine.import_features(entry.1.clone());
        self.feature_cache.push_back(entry);
        true
    }

    fn render(
        &mut self,
        key: RenderKey,
        req: &PreviewRequest,
        probe: &StaleProbe,
    ) -> Result<PreviewOutput, String> {
        let source_key = key.source_key();
        let cropped = if self.loaded_source == Some(source_key) {
            self.loaded_cropped
                .as_ref()
                .cloned()
                .ok_or_else(|| "预览源缓存缺失".to_string())?
        } else {
            let next: Arc<ImageF> = if req.crop.is_identity() {
                // Zero-copy sharing when no crop/rotation/flip is active.
                Arc::clone(&req.base)
            } else {
                Arc::new(req.crop.apply(&req.base))
            };
            if let Some(old_key) = self.loaded_source {
                if old_key != source_key {
                    self.stash_features(old_key);
                }
            }
            self.engine.set_source_arc(Arc::clone(&next));
            self.draft_source = None;
            self.restore_features(source_key);
            self.loaded_source = Some(source_key);
            self.loaded_cropped = Some(Arc::clone(&next));
            next
        };

        if probe.is_stale() {
            return Err("预览请求已过期".to_string());
        }

        let assets = Assets {
            working_space: req.working_space,
            cube: req.cube.clone(),
            texture_model: self.texture_model.clone(),
            hair_model: self.hair_model.clone(),
            facemesh_model: self.facemesh_model.clone(),
            bg_model: self.bg_model.clone(),
            reference: req.reference.clone(),
        };
        let (shown, engine) = match req.interactive_max_edge {
            Some(edge) if edge > 0 && cropped.w.max(cropped.h) > edge => {
                let draft = match &self.draft_source {
                    Some((k, e, img)) if *k == source_key && *e == edge => Arc::clone(img),
                    _ => {
                        let d = Arc::new(cropped.fit_within(edge));
                        self.draft_engine.set_source_arc(Arc::clone(&d));
                        self.draft_source = Some((source_key, edge, Arc::clone(&d)));
                        d
                    }
                };
                let ratio = draft.w.max(draft.h) as f32 / cropped.w.max(cropped.h).max(1) as f32;
                self.draft_engine.set_liquify(req.liquify.clone());
                self.draft_engine.set_anchors(req.anchors);
                let Some(img) = self
                    .draft_engine
                    .render_cancellable(&req.params, &assets, req.scale * ratio, || probe.is_stale())?
                else {
                    return Err("预览请求已过期".to_string());
                };
                (img, &self.draft_engine)
            }
            _ => {
                self.engine.set_liquify(req.liquify.clone());
                self.engine.set_anchors(req.anchors);
                let Some(img) = self
                    .engine
                    .render_cancellable(&req.params, &assets, req.scale, || probe.is_stale())?
                else {
                    return Err("预览请求已过期".to_string());
                };
                (img, &self.engine)
            }
        };

        if probe.is_stale() {
            return Err("预览请求已过期".to_string());
        }
        let rendered = crate::monitor::frame(&shown,req.working_space,&req.screen)?;
        let analysis = if req.screen.is_some() {
            Some(PreviewFrame::from_working(&shown,req.working_space)?)
        } else { None };
        if !req.params.local_layers.is_empty() {
            let input = engine.cached(lumacore::groups::LOCAL_ADJUSTMENTS - 1);
            let mut state = probe.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.range_input = input.as_ref().map(|img| (key, Arc::downgrade(img)));
        }
        let untouched = if !req.need_untouched {
            UntouchedUpdate::Unchanged
        } else if Arc::ptr_eq(&shown, &cropped) {
            UntouchedUpdate::SameAsRendered
        } else {
            // The untouched A/B companion is generated once per source key and cached, so it
            // must always stay at full preview resolution: downsampling it here would leave the
            // A/B comparison permanently blurry.
            UntouchedUpdate::Frame(crate::monitor::frame(&cropped,req.working_space,&req.screen)?)
        };

        Ok(PreviewOutput { rendered, untouched, analysis })
    }
}

/// UI-owned handle to the single background preview worker.
pub struct PreviewWorker {
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
    active_photo: Option<PhotoId>,
    expected_key: Option<RenderKey>,
    next_request_gen: u64,
    status: PreviewStatus,
    spawn_error: Option<String>,
}

impl PreviewWorker {
    /// Starts the production preview worker owning a worker-local `lumacore::engine::Engine`.
    pub fn new_engine(on_ready: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        Self::spawn_with(
            on_ready,
            EngineWorkerState::new,
            |state, key, req, probe| state.render(key, req, probe),
        )
    }

    /// Starts a preview worker with a custom worker-local initializer and renderer.
    /// Used both by production (`new_engine`) and deterministic unit tests.
    pub fn spawn_with<S, I, F>(
        on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
        init_state: I,
        mut render_fn: F,
    ) -> Self
    where
        I: Fn() -> S + Send + 'static,
        F: FnMut(&mut S, RenderKey, &PreviewRequest, &StaleProbe) -> Result<PreviewOutput, String>
            + Send
            + 'static,
    {
        let shared = Arc::new(Shared {
            state: Mutex::new(SharedState {
                pending: None,
                in_flight: None,
                result: None,
                range_input: None,
                latest_gen: 0,
                shutdown: false,
                metrics: PreviewMetrics::default(),
            }),
            wake_worker: Condvar::new(),
            latest_gen_atomic: AtomicU64::new(0),
            shutdown_atomic: AtomicBool::new(false),
        });

        let worker_shared = Arc::clone(&shared);
        let spawned = thread::Builder::new()
            .name("lumaisle-preview-worker".to_string())
            .spawn(move || {
                let mut state = init_state();
                loop {
                    let job = {
                        let mut guard = worker_shared
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        loop {
                            if guard.shutdown {
                                guard.in_flight = None;
                                return;
                            }
                            if let Some(next) = guard.pending.take() {
                                guard.in_flight = Some(next.key);
                                guard.metrics.executed += 1;
                                break next;
                            }
                            guard.in_flight = None;
                            guard = worker_shared
                                .wake_worker
                                .wait(guard)
                                .unwrap_or_else(|e| e.into_inner());
                        }
                    };

                    let probe = StaleProbe {
                        request_gen: job.key.request_gen,
                        shared: Arc::clone(&worker_shared),
                    };

                    let started=std::time::Instant::now();
                    let outcome_result = match std::panic::catch_unwind(
                        std::panic::AssertUnwindSafe(|| {
                            render_fn(&mut state, job.key, &job.request, &probe)
                        }),
                    ) {
                        Ok(res) => res,
                        Err(_) => {
                            // Re-initialize worker state cleanly so future renders can recover.
                            state = init_state();
                            Err("预览渲染发生内部异常，已重置渲染器状态".to_string())
                        }
                    };

                    let elapsed=started.elapsed().as_micros().min(u64::MAX as u128) as u64;
                    let (should_notify, dropped_old) = {
                        let mut guard = worker_shared
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.in_flight = None;
                        guard.metrics.completed += 1;

                        if guard.shutdown {
                            (false, None)
                        } else if job.key.request_gen < guard.latest_gen {
                            guard.metrics.stale_dropped += 1;
                            (false, None)
                        } else {
                            if outcome_result.is_ok() {
                                let m=&mut guard.metrics;
                                m.timed+=1;
                                m.last_us=elapsed;
                                m.total_us=m.total_us.saturating_add(elapsed);
                                m.peak_us=m.peak_us.max(elapsed);
                            }
                            let outcome = PreviewOutcome {
                                key: job.key,
                                result: outcome_result,
                            };
                            let old = guard.result.replace(outcome);
                            if old.is_some() {
                                guard.metrics.result_overwritten += 1;
                            }
                            (true, old)
                        }
                    };

                    // Drop heavy buffers outside the lock.
                    drop(dropped_old);
                    drop(job);

                    if should_notify {
                        if let Some(cb) = &on_ready {
                            cb();
                        }
                    }
                }
            });

        match spawned {
            Ok(handle) => Self {
                shared,
                handle: Some(handle),
                active_photo: None,
                expected_key: None,
                next_request_gen: 0,
                status: PreviewStatus::Idle,
                spawn_error: None,
            },
            Err(err) => {
                let reason = format!("无法启动预览后台线程：{err}");
                {
                    let mut guard = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.shutdown = true;
                    guard.metrics.errors += 1;
                }
                shared.shutdown_atomic.store(true, Ordering::Release);
                Self {
                    shared,
                    handle: None,
                    active_photo: None,
                    expected_key: None,
                    next_request_gen: 0,
                    status: PreviewStatus::Shutdown,
                    spawn_error: Some(reason),
                }
            }
        }
    }

    /// Submits a latest-only preview request, overwriting any unstarted pending job.
    /// Returns the assigned `RenderKey`, or `Err` if the worker is stopped/unavailable.
    pub fn submit(&mut self, request: PreviewRequest) -> Result<RenderKey, String> {
        if let Some(reason) = &self.spawn_error {
            return Err(reason.clone());
        }

        let (key, has_pending, old_pending, old_result) = {
            let mut guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.shutdown {
                return Err("预览工作线程已退出".to_string());
            }
            self.next_request_gen += 1;
            let key = RenderKey {
                spec: request.spec,
                request_gen: self.next_request_gen,
            };
            guard.latest_gen = key.request_gen;
            self.shared
                .latest_gen_atomic
                .store(key.request_gen, Ordering::Release);
            guard.metrics.submitted += 1;

            let old_pending = guard.pending.replace(QueuedJob { key, request });
            if old_pending.is_some() {
                guard.metrics.coalesced += 1;
            }
            // Evict any unread stale outcome from the capacity-1 result slot.
            let old_result = guard.result.take();
            if old_result.is_some() {
                guard.metrics.stale_dropped += 1;
            }
            let has_pending = guard.in_flight.is_some();
            self.shared.wake_worker.notify_one();
            (key, has_pending, old_pending, old_result)
        };

        drop(old_pending);
        drop(old_result);

        self.active_photo = Some(key.photo_id());
        self.expected_key = Some(key);
        self.status = PreviewStatus::Rendering { key, has_pending };
        Ok(key)
    }

    /// Updates the active photo identity and invalidates any pending or unread work from the
    /// previous photo/state.
    pub fn invalidate_for_photo(&mut self, active_photo: Option<PhotoId>) {
        self.active_photo = active_photo;
        self.expected_key = None;

        let (old_pending, old_result) = {
            let mut guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.shutdown {
                return;
            }
            self.next_request_gen += 1;
            guard.latest_gen = self.next_request_gen;
            self.shared
                .latest_gen_atomic
                .store(guard.latest_gen, Ordering::Release);

            let old_pending = guard.pending.take();
            if old_pending.is_some() {
                guard.metrics.cancelled_pending += 1;
            }
            let old_result = guard.result.take();
            if old_result.is_some() {
                guard.metrics.stale_dropped += 1;
            }
            (old_pending, old_result)
        };

        drop(old_pending);
        drop(old_result);

        if !matches!(self.status, PreviewStatus::Shutdown) {
            self.status = PreviewStatus::Idle;
        }
    }

    /// Non-blocking UI-thread poll of the capacity-1 result slot.
    /// Stale outcomes (mismatched photo, source, crop, recipe, or request_gen) are rejected.
    pub fn poll(&mut self) -> Option<PreviewOutcome> {
        let outcome = {
            let mut guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.result.take()
        }?;

        let accepted = self.expected_key == Some(outcome.key)
            && self.active_photo == Some(outcome.key.photo_id());
        if !accepted {
            let mut guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.metrics.stale_dropped += 1;
            return None;
        }

        match &outcome.result {
            Ok(_) => {
                self.status = PreviewStatus::Ready { key: outcome.key };
            }
            Err(reason) => {
                {
                    let mut guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.metrics.errors += 1;
                }
                self.status = PreviewStatus::Failed {
                    key: outcome.key,
                    error: reason.clone(),
                };
            }
        }
        Some(outcome)
    }

    /// Only the accepted frame can supply a colour, never a queued or obsolete render.
    pub(crate) fn range_input(&self, spec: RenderSpec) -> Option<Arc<ImageF>> {
        let PreviewStatus::Ready { key } = self.status() else { return None };
        if key.spec != spec { return None; }
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let (rendered, image) = state.range_input.as_ref()?;
        if rendered != key { return None; }
        image.upgrade()
    }

    /// Current queue occupancy state.
    pub fn queue_state(&self) -> QueueState {
        let guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.shutdown {
            QueueState::Stopped
        } else if guard.in_flight.is_some() && guard.pending.is_some() {
            QueueState::RunningWithPending
        } else if guard.in_flight.is_some() || guard.pending.is_some() {
            QueueState::Running
        } else {
            QueueState::Empty
        }
    }

    /// True if there is in-flight work, a queued job, or an unread outcome waiting to be polled.
    pub fn is_busy(&self) -> bool {
        let guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        !guard.shutdown
            && (guard.in_flight.is_some() || guard.pending.is_some() || guard.result.is_some())
    }

    pub fn status(&self) -> &PreviewStatus {
        &self.status
    }

    pub fn metrics(&self) -> PreviewMetrics {
        let guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.metrics
    }

    /// Idempotent clean shutdown: drops any pending job & buffered frame, wakes the worker,
    /// and joins the background thread so no orphaned thread outlives the window.
    pub fn shutdown(&mut self) {
        let (old_pending, old_result) = {
            let mut guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.shutdown {
                guard.shutdown = true;
                self.next_request_gen += 1;
                guard.latest_gen = self.next_request_gen;
                self.shared
                    .latest_gen_atomic
                    .store(guard.latest_gen, Ordering::Release);
                self.shared.shutdown_atomic.store(true, Ordering::Release);
            }
            let old_pending = guard.pending.take();
            if old_pending.is_some() {
                guard.metrics.cancelled_pending += 1;
            }
            let old_result = guard.result.take();
            if old_result.is_some() {
                guard.metrics.stale_dropped += 1;
            }
            self.shared.wake_worker.notify_all();
            (old_pending, old_result)
        };

        drop(old_pending);
        drop(old_result);

        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.expected_key = None;
        self.status = PreviewStatus::Shutdown;
    }
}

impl Drop for PreviewWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn solid_image(w: usize, h: usize, rgb: [f32; 3]) -> Arc<ImageF> {
        let mut img = ImageF::new(w, h);
        for i in 0..img.n() {
            img.set(i, rgb);
        }
        Arc::new(img)
    }

    fn req_for(
        photo_id: u64,
        source_rev: u64,
        crop_rev: u64,
        recipe_gen: u64,
        base: Arc<ImageF>,
        crop: Crop,
        exposure: f32,
        need_untouched: bool,
    ) -> PreviewRequest {
        let mut params = Params::default();
        params.exposure_c = exposure;
        PreviewRequest {
            screen:None,
            working_space:Default::default(),
            reference: None,
            interactive_max_edge: None,
            spec: RenderSpec {
                photo_id: PhotoId(photo_id),
                source_rev,
                crop_rev,
                recipe_gen,
                working_px: 3000,
            },
            base,
            crop,
            params,
            cube: None,
            liquify: Liquify::default(),
            anchors: None,
            scale: 1.0,
            need_untouched,
        }
    }

    fn wait_until<F: FnMut() -> bool>(timeout: Duration, mut pred: F) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if pred() {
                return true;
            }
            thread::sleep(Duration::from_millis(2));
        }
        pred()
    }

    fn poll_within(worker: &mut PreviewWorker, timeout: Duration) -> Option<PreviewOutcome> {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if let Some(outcome) = worker.poll() {
                return Some(outcome);
            }
            thread::sleep(Duration::from_millis(2));
        }
        worker.poll()
    }

    #[test]
    fn burst_mutations_coalesce_to_latest_only_and_never_copy_base_on_enqueue() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let base = solid_image(16, 12, [0.4, 0.5, 0.6]);
        let base_ptr = Arc::as_ptr(&base) as usize;
        let seen_gens = Arc::new(Mutex::new(Vec::<u64>::new()));
        let seen_ptrs_match = Arc::new(AtomicBool::new(true));

        let seen_gens_w = Arc::clone(&seen_gens);
        let seen_ptrs_w = Arc::clone(&seen_ptrs_match);
        let release_rx_w = Arc::clone(&release_rx);

        let mut worker = PreviewWorker::spawn_with(
            None,
            || (),
            move |_state, key, req, _probe| {
                seen_gens_w.lock().unwrap().push(key.spec.recipe_gen);
                if Arc::as_ptr(&req.base) as usize != base_ptr {
                    seen_ptrs_w.store(false, Ordering::SeqCst);
                }
                if key.spec.recipe_gen == 1 {
                    let _ = entered_tx.send(());
                    let _ = release_rx_w.lock().unwrap().recv_timeout(Duration::from_secs(3));
                }
                Ok(PreviewOutput {
                    analysis:None,
                    rendered: PreviewFrame {
                        width: req.base.w,
                        height: req.base.h,
                        pixels: vec![egui::Color32::from_rgb(key.spec.recipe_gen as u8, 0, 0); 1],
                    },
                    untouched: UntouchedUpdate::Unchanged,
                })
            },
        );

        assert_eq!(worker.queue_state(), QueueState::Empty);
        assert_eq!(worker.status(), &PreviewStatus::Idle);

        // First mutation starts running on the single worker.
        let k1 = worker
            .submit(req_for(1, 1, 1, 1, Arc::clone(&base), Crop::FULL, 1.0, false))
            .unwrap();
        assert_eq!(k1.request_gen, 1);
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker should start first job");

        // Burst 49 more mutations while job #1 is in flight.
        let mut last_key = k1;
        for g in 2..=50u64 {
            last_key = worker
                .submit(req_for(
                    1,
                    1,
                    1,
                    g,
                    Arc::clone(&base),
                    Crop::FULL,
                    g as f32,
                    false,
                ))
                .unwrap();
            assert_eq!(worker.queue_state(), QueueState::RunningWithPending);
            // Bounded Arc strong count: UI `base` + in-flight job #1 + capacity-1 pending job = 3.
            assert!(
                Arc::strong_count(&base) <= 3,
                "strong_count grew beyond bounded capacity: {}",
                Arc::strong_count(&base)
            );
        }

        // Release job #1; worker must discard stale job #1 and run only job #50 next.
        release_tx.send(()).unwrap();

        let outcome = poll_within(&mut worker, Duration::from_secs(3))
            .expect("latest burst outcome must arrive");
        assert_eq!(outcome.key, last_key);
        assert_eq!(outcome.key.spec.recipe_gen, 50);
        let out = outcome.result.expect("latest render should succeed");
        assert_eq!(out.rendered.pixels[0], egui::Color32::from_rgb(50, 0, 0));

        assert!(wait_until(Duration::from_secs(1), || {
            worker.queue_state() == QueueState::Empty
        }));
        assert_eq!(worker.status(), &PreviewStatus::Ready { key: last_key });

        let metrics = worker.metrics();
        assert_eq!(metrics.submitted, 50);
        assert_eq!(metrics.coalesced, 48);
        assert_eq!(metrics.executed, 2);
        assert_eq!(metrics.completed, 2);
        assert_eq!(metrics.stale_dropped, 1);
        assert_eq!(seen_gens.lock().unwrap().as_slice(), &[1, 50]);
        assert!(
            seen_ptrs_match.load(Ordering::SeqCst),
            "base Arc pointer must stay identical (zero full-image copy on enqueue)"
        );
    }

    #[test]
    fn photo_switch_and_crop_change_discard_stale_results() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let release_rx_w = Arc::clone(&release_rx);

        let img_a = solid_image(20, 10, [0.2, 0.2, 0.2]);
        let img_b = solid_image(12, 18, [0.8, 0.1, 0.1]);

        let mut worker = PreviewWorker::spawn_with(
            None,
            || (),
            move |_state, key, req, _probe| {
                let _ = entered_tx.send(key);
                if key.spec.photo_id == PhotoId(1) && key.spec.crop_rev == 1 {
                    let _ = release_rx_w.lock().unwrap().recv_timeout(Duration::from_secs(3));
                }
                let cropped = if req.crop.is_identity() {
                    Arc::clone(&req.base)
                } else {
                    Arc::new(req.crop.apply(&req.base))
                };
                Ok(PreviewOutput {
                    analysis:None,
                    rendered: PreviewFrame::from_image_f(&cropped),
                    untouched: if req.need_untouched {
                        UntouchedUpdate::Frame(PreviewFrame::from_image_f(&cropped))
                    } else {
                        UntouchedUpdate::Unchanged
                    },
                })
            },
        );

        // 1) Photo A starts rendering; user switches to Photo B before A finishes.
        let _ka = worker
            .submit(req_for(1, 1, 1, 1, Arc::clone(&img_a), Crop::FULL, 0.0, true))
            .unwrap();
        let started = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(started.photo_id(), PhotoId(1));

        // Switch to Photo B (which invalidates Photo A and submits Photo B).
        worker.invalidate_for_photo(Some(PhotoId(2)));
        let kb = worker
            .submit(req_for(2, 1, 1, 1, Arc::clone(&img_b), Crop::FULL, 0.0, true))
            .unwrap();

        // Release Photo A; its stale frame must never be returned by poll().
        release_tx.send(()).unwrap();

        let outcome_b = poll_within(&mut worker, Duration::from_secs(3))
            .expect("Photo B outcome must arrive");
        assert_eq!(outcome_b.key, kb);
        assert_eq!(outcome_b.key.photo_id(), PhotoId(2));
        let out_b = outcome_b.result.unwrap();
        assert_eq!((out_b.rendered.width, out_b.rendered.height), (12, 18));
        assert!(worker.metrics().stale_dropped >= 1);

        // 2) Switch to Photo A (crop_rev=1) while blocking, then change crop to 90deg rotation (crop_rev=2).
        let _ka_c1 = worker
            .submit(req_for(1, 1, 1, 2, Arc::clone(&img_a), Crop::FULL, 0.0, true))
            .unwrap();
        // Wait for worker to start A crop_rev=1 (skipping the earlier Photo B notification).
        loop {
            let k = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            if k.photo_id() == PhotoId(1) && k.spec.crop_rev == 1 {
                break;
            }
        }

        let rotated = Crop {
            rotation: 1,
            ..Crop::FULL
        };
        let ka_c2 = worker
            .submit(req_for(1, 1, 2, 3, Arc::clone(&img_a), rotated, 0.0, true))
            .unwrap();

        // Release stale crop_rev=1; only rotated crop_rev=2 (10x20) may be accepted.
        release_tx.send(()).unwrap();
        let outcome_c2 = poll_within(&mut worker, Duration::from_secs(3))
            .expect("rotated crop outcome must arrive");
        assert_eq!(outcome_c2.key, ka_c2);
        let out_c2 = outcome_c2.result.unwrap();
        assert_eq!((out_c2.rendered.width, out_c2.rendered.height), (10, 20));
        match out_c2.untouched {
            UntouchedUpdate::Frame(u) => assert_eq!((u.width, u.height), (10, 20)),
            other => panic!("expected fresh untouched frame after crop change, got {other:?}"),
        }

        // 3) Switching away to an already-cached photo without submitting must still discard
        //    any in-flight result from the old photo.
        let _ka_late = worker
            .submit(req_for(1, 1, 1, 4, Arc::clone(&img_a), Crop::FULL, 0.0, false))
            .unwrap();
        loop {
            let k = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            if k.spec.recipe_gen == 4 {
                break;
            }
        }
        worker.invalidate_for_photo(Some(PhotoId(2)));
        release_tx.send(()).unwrap();
        assert!(wait_until(Duration::from_secs(2), || {
            worker.queue_state() == QueueState::Empty
        }));
        assert!(worker.poll().is_none(), "stale frame from Photo A must be rejected");
        assert_eq!(worker.status(), &PreviewStatus::Idle);
    }

    #[test]
    fn feature_lru_retains_four_most_recent_sources_and_restores_on_switch() {
        let mut state = EngineWorkerState::new();
        let key = |n: u64| SourceKey {
            photo_id: PhotoId(n),
            source_rev: 1,
            crop_rev: 1,
        };
        let mut features = lumacore::engine::PreviewFeatures::default();
        features.derived_anchors = Some(None);

        // Fill the cache with five distinct sources: only the four most recent may remain.
        for n in 1..=5u64 {
            state.engine.import_features(features.clone());
            state.stash_features(key(n));
        }
        assert_eq!(state.feature_cache.len(), MAX_FEATURE_CACHE, "cache must stay bounded");
        let kept: Vec<u64> = state.feature_cache.iter().map(|(k, _)| k.photo_id.0).collect();
        assert_eq!(kept, vec![2, 3, 4, 5], "the oldest entry must be evicted");

        // Touching an entry refreshes it, so it survives the next eviction.
        assert!(state.restore_features(key(2)), "an evicted-then-present key must restore");
        state.engine.import_features(features.clone());
        state.stash_features(key(6));
        let kept2: Vec<u64> = state.feature_cache.iter().map(|(k, _)| k.photo_id.0).collect();
        assert_eq!(kept2, vec![4, 5, 2, 6], "the refreshed key 2 survives; key 3 became LRU and is dropped");
        assert!(kept2.contains(&2), "touching an entry must keep it alive");
        assert!(!kept2.contains(&3), "the least recently used entry is the one dropped");

        // A key that was never stored must not restore anything.
        assert!(!state.restore_features(key(99)), "unknown source must not hit the cache");
    }

    #[test]
    fn error_fallback_panic_recovery_and_stale_error_discard() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let release_rx_w = Arc::clone(&release_rx);
        let base = solid_image(8, 8, [0.5, 0.5, 0.5]);

        let mut worker = PreviewWorker::spawn_with(
            None,
            || (),
            move |_state, key, req, _probe| match key.spec.recipe_gen {
                1 | 4 | 5 => Ok(PreviewOutput {
                    analysis:None,
                    rendered: PreviewFrame::from_image_f(&req.base),
                    untouched: UntouchedUpdate::SameAsRendered,
                }),
                2 => Err("模拟渲染失败".to_string()),
                3 => panic!("simulated worker panic"),
                6 => {
                    let _ = entered_tx.send(());
                    let _ = release_rx_w.lock().unwrap().recv_timeout(Duration::from_secs(3));
                    Err("过期错误不应污染最新状态".to_string())
                }
                _ => Ok(PreviewOutput {
                    analysis:None,
                    rendered: PreviewFrame::from_image_f(&req.base),
                    untouched: UntouchedUpdate::Unchanged,
                }),
            },
        );

        // Good frame establishes baseline.
        let k1 = worker
            .submit(req_for(1, 1, 1, 1, Arc::clone(&base), Crop::FULL, 0.0, true))
            .unwrap();
        let o1 = poll_within(&mut worker, Duration::from_secs(2)).unwrap();
        assert_eq!(o1.key, k1);
        assert!(o1.result.is_ok());

        // Explicit Err transitions to Failed cleanly while queue returns to Empty.
        let k2 = worker
            .submit(req_for(1, 1, 1, 2, Arc::clone(&base), Crop::FULL, 5.0, false))
            .unwrap();
        let o2 = poll_within(&mut worker, Duration::from_secs(2)).unwrap();
        assert_eq!(o2.key, k2);
        assert_eq!(o2.result.unwrap_err(), "模拟渲染失败");
        assert!(matches!(worker.status(), PreviewStatus::Failed { key, .. } if *key == k2));
        assert!(wait_until(Duration::from_secs(1), || {
            worker.queue_state() == QueueState::Empty
        }));

        // Worker panic is caught and reported as Err without killing the worker thread.
        let k3 = worker
            .submit(req_for(1, 1, 1, 3, Arc::clone(&base), Crop::FULL, 6.0, false))
            .unwrap();
        let o3 = poll_within(&mut worker, Duration::from_secs(2)).unwrap();
        assert_eq!(o3.key, k3);
        assert!(o3.result.is_err());

        // Subsequent valid render recovers cleanly from Failed -> Ready.
        let k4 = worker
            .submit(req_for(1, 1, 1, 4, Arc::clone(&base), Crop::FULL, 0.0, false))
            .unwrap();
        let o4 = poll_within(&mut worker, Duration::from_secs(2)).unwrap();
        assert_eq!(o4.key, k4);
        assert!(o4.result.is_ok());
        assert_eq!(worker.status(), &PreviewStatus::Ready { key: k4 });

        // Stale error from gen 6 must not overwrite gen 7's success.
        let _k6 = worker
            .submit(req_for(1, 1, 1, 6, Arc::clone(&base), Crop::FULL, 10.0, false))
            .unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let k7 = worker
            .submit(req_for(1, 1, 1, 7, Arc::clone(&base), Crop::FULL, 12.0, false))
            .unwrap();
        release_tx.send(()).unwrap();
        let o7 = poll_within(&mut worker, Duration::from_secs(2)).unwrap();
        assert_eq!(o7.key, k7);
        assert!(o7.result.is_ok());
        assert_eq!(worker.metrics().errors, 2); // only gen 2 and gen 3 counted as active errors
    }

    #[test]
    fn shutdown_joins_cleanly_and_enforces_resource_bounds() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let release_rx_w = Arc::clone(&release_rx);
        let executed = Arc::new(AtomicU64::new(0));
        let executed_w = Arc::clone(&executed);

        let base_in_flight = solid_image(10, 10, [0.3, 0.3, 0.3]);
        let base_pending = solid_image(10, 10, [0.7, 0.7, 0.7]);

        let mut worker = PreviewWorker::spawn_with(
            None,
            || (),
            move |_state, _key, req, _probe| {
                executed_w.fetch_add(1, Ordering::SeqCst);
                let _ = entered_tx.send(());
                let _ = release_rx_w.lock().unwrap().recv_timeout(Duration::from_secs(3));
                Ok(PreviewOutput {
                    analysis:None,
                    rendered: PreviewFrame::from_image_f(&req.base),
                    untouched: UntouchedUpdate::Unchanged,
                })
            },
        );

        // Start in-flight job #1 and queue pending job #2.
        worker
            .submit(req_for(1, 1, 1, 1, Arc::clone(&base_in_flight), Crop::FULL, 0.0, false))
            .unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        worker
            .submit(req_for(2, 1, 1, 1, Arc::clone(&base_pending), Crop::FULL, 0.0, false))
            .unwrap();
        assert_eq!(Arc::strong_count(&base_pending), 2);
        assert_eq!(worker.queue_state(), QueueState::RunningWithPending);

        // Release in-flight job shortly after shutdown begins so join completes promptly.
        let releaser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            let _ = release_tx.send(());
        });

        let started_shutdown = Instant::now();
        worker.shutdown();
        let elapsed = started_shutdown.elapsed();
        let _ = releaser.join();

        assert!(
            elapsed < Duration::from_secs(2),
            "shutdown should finish promptly, took {elapsed:?}"
        );
        assert_eq!(worker.queue_state(), QueueState::Stopped);
        assert_eq!(worker.status(), &PreviewStatus::Shutdown);
        // Pending job must have been dropped immediately and never executed.
        assert_eq!(executed.load(Ordering::SeqCst), 1);
        assert_eq!(Arc::strong_count(&base_pending), 1);
        assert_eq!(Arc::strong_count(&base_in_flight), 1);
        // Submitting after shutdown fails cleanly instead of panicking or blocking.
        assert!(worker
            .submit(req_for(3, 1, 1, 1, Arc::clone(&base_pending), Crop::FULL, 0.0, false))
            .is_err());
        // Calling shutdown a second time is idempotent.
        worker.shutdown();
    }

    #[test]
    fn range_picker_uses_pre_local_pixels_of_only_the_accepted_preview() {
        use lumacore::local::{LocalLayer, Shape};
        let mut worker = PreviewWorker::new_engine(None);
        let mut req = req_for(1, 1, 1, 1, solid_image(16, 12, [0.4; 3]), Crop::FULL, 0., true);
        req.params.local_layers = vec![LocalLayer {
            shape: Shape::ColorRange, sample: Some([102; 3]), exposure: 50., ..Default::default()
        }];
        let key = worker.submit(req).unwrap();
        assert!(worker.range_input(key.spec).is_none());
        let out = poll_within(&mut worker, Duration::from_secs(5)).unwrap().result.unwrap();
        let sample = worker.range_input(key.spec).unwrap();
        assert_eq!(sample.get(0), [0.4; 3]);
        assert!(out.rendered.pixels[0].r() > 102);
        assert!(worker.range_input(RenderSpec { recipe_gen: 99, ..key.spec }).is_none());
        worker.invalidate_for_photo(Some(PhotoId(2)));
        assert!(worker.range_input(key.spec).is_none());
    }

    #[test]
    fn wide_preview_ab_is_srgb_without_changing_working_pixels() {
        let mut worker = PreviewWorker::new_engine(None);
        let colour = [0.85,0.32,0.19];
        let base = solid_image(43,17,colour);
        let working = lumacore::io::ColorSpace::DisplayP3;
        let display = PreviewFrame::from_working(&base,working).unwrap();
        assert_ne!(display,PreviewFrame::from_image_f(&base));
        for (generation,ev) in [(1,0.),(2,-40.)] {
            let mut req = req_for(19,1,1,generation,base.clone(),Crop::FULL,ev,true);
            req.working_space=working;
            worker.submit(req).unwrap();
            let out=poll_within(&mut worker,Duration::from_secs(5)).unwrap().result.unwrap();
            if ev==0. {
                assert_eq!(out.rendered,display);
                assert_eq!(out.untouched,UntouchedUpdate::SameAsRendered);
            } else {
                assert_ne!(out.rendered,display);
                assert_eq!(out.untouched,UntouchedUpdate::Frame(display.clone()));
            }
        }
        assert_eq!(base.get(0),colour);
        let stats=worker.metrics();
        assert_eq!(stats.timed,2);
        assert!(stats.peak_us>=stats.last_us && stats.total_us>=stats.peak_us);
    }

    #[test]
    fn real_engine_worker_renders_exposure_crop_and_preserves_untouched_ab() {
        let ready_hits = Arc::new(AtomicU64::new(0));
        let ready_hits_w = Arc::clone(&ready_hits);
        let mut worker = PreviewWorker::new_engine(Some(Arc::new(move || {
            ready_hits_w.fetch_add(1, Ordering::SeqCst);
        })));

        let base = solid_image(16, 12, [0.4, 0.4, 0.4]);

        // 1) Default params passthrough: rendered == untouched, zero copy into Engine.
        let k1 = worker
            .submit(req_for(1, 1, 1, 1, Arc::clone(&base), Crop::FULL, 0.0, true))
            .unwrap();
        let o1 = poll_within(&mut worker, Duration::from_secs(5))
            .expect("real engine passthrough render should complete");
        assert_eq!(o1.key, k1);
        let out1 = o1.result.unwrap();
        assert_eq!((out1.rendered.width, out1.rendered.height), (16, 12));
        assert_eq!(out1.untouched, UntouchedUpdate::SameAsRendered);
        let neutral_r = out1.rendered.pixels[0].r();

        // 2) Positive exposure brightens rendered frame while untouched stays unrequested.
        let k2 = worker
            .submit(req_for(1, 1, 1, 2, Arc::clone(&base), Crop::FULL, 60.0, false))
            .unwrap();
        let o2 = poll_within(&mut worker, Duration::from_secs(5))
            .expect("real engine exposure render should complete");
        assert_eq!(o2.key, k2);
        let out2 = o2.result.unwrap();
        assert!(
            out2.rendered.pixels[0].r() > neutral_r,
            "exposure +60 should brighten preview: {} vs {}",
            out2.rendered.pixels[0].r(),
            neutral_r
        );
        assert_eq!(out2.untouched, UntouchedUpdate::Unchanged);

        // 3) Crop + 90deg rotation updates dimensions for BOTH rendered and untouched A/B frame.
        let rotated_crop = Crop {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 1.0,
            rotation: 1,
            flip_h: false,
            flip_v: false,
            source_aspect: 16.0 / 12.0,
            ..Crop::FULL
        };
        let k3 = worker
            .submit(req_for(1, 1, 2, 3, Arc::clone(&base), rotated_crop, 60.0, true))
            .unwrap();
        let o3 = poll_within(&mut worker, Duration::from_secs(5))
            .expect("real engine cropped+rotated render should complete");
        assert_eq!(o3.key, k3);
        let out3 = o3.result.unwrap();
        // Cropped 8x12 then rotated 90deg => 12x8.
        assert_eq!((out3.rendered.width, out3.rendered.height), (12, 8));
        match out3.untouched {
            UntouchedUpdate::Frame(u) => {
                assert_eq!((u.width, u.height), (12, 8));
                assert_eq!(u.pixels[0].r(), neutral_r);
            }
            other => panic!("expected cropped untouched frame for A/B compare, got {other:?}"),
        }
        assert!(ready_hits.load(Ordering::SeqCst) >= 3);
        worker.shutdown();
        assert_eq!(worker.queue_state(), QueueState::Stopped);
    }

    #[test]
    fn bounded_result_slot_evicts_unread_older_frame_when_superseded() {
        let base = solid_image(10, 10, [0.5, 0.5, 0.5]);
        let mut worker = PreviewWorker::spawn_with(
            None,
            || (),
            |_state, key, req, _probe| {
                Ok(PreviewOutput {
                    analysis:None,
                    rendered: PreviewFrame {
                        width: req.base.w,
                        height: req.base.h,
                        pixels: vec![egui::Color32::from_rgb(key.spec.recipe_gen as u8, 1, 2); 1],
                    },
                    untouched: UntouchedUpdate::Unchanged,
                })
            },
        );

        // Submit job #1 and wait until worker completes it WITHOUT polling from UI.
        let _k1 = worker
            .submit(req_for(1, 1, 1, 1, Arc::clone(&base), Crop::FULL, 1.0, false))
            .unwrap();
        assert!(wait_until(Duration::from_secs(2), || {
            worker.metrics().completed == 1
        }));

        // Submit job #2 before polling job #1: unread job #1 in the capacity-1 result slot is evicted.
        let k2 = worker
            .submit(req_for(1, 1, 1, 2, Arc::clone(&base), Crop::FULL, 2.0, false))
            .unwrap();
        let o2 = poll_within(&mut worker, Duration::from_secs(2))
            .expect("second outcome should arrive");
        assert_eq!(o2.key, k2);
        assert_eq!(o2.result.unwrap().rendered.pixels[0].r(), 2);
        assert!(worker.metrics().stale_dropped >= 1);
    }

    #[test]
    fn screen_change_does_not_change_analysis_pixels_or_edit_history() {
        let mut worker=PreviewWorker::new_engine(None);
        let base=solid_image(43,17,[0.85,0.32,0.19]);
        let space=lumacore::io::ColorSpace::DisplayP3;
        let screen=Arc::new(lumacore::working_rgb::DisplayProfile::parse(&space.icc().unwrap()).unwrap());
        let analytic=PreviewFrame::from_working(&base,space).unwrap();
        let native=PreviewFrame::from_image_f(&base);
        let mut req=req_for(11,1,1,1,base.clone(),Crop::FULL,0.,true);
        req.working_space=space;
        req.screen=Some(screen.clone());
        worker.submit(req.clone()).unwrap();
        let out=poll_within(&mut worker,Duration::from_secs(8)).unwrap().result.unwrap();
        assert_eq!(out.rendered,native);
        assert_eq!(out.analysis.as_ref(),Some(&analytic));
        assert_eq!(out.untouched,UntouchedUpdate::SameAsRendered);
        worker.invalidate_for_photo(Some(PhotoId(11)));
        req.screen=None;
        worker.submit(req).unwrap();
        let out=poll_within(&mut worker,Duration::from_secs(8)).unwrap().result.unwrap();
        assert_eq!(out.rendered,analytic);
        assert!(out.analysis.is_none());
        let mut req=req_for(11,1,1,2,base,Crop::FULL,-40.,true);
        req.working_space=space;
        req.screen=Some(screen);
        worker.submit(req).unwrap();
        let out=poll_within(&mut worker,Duration::from_secs(8)).unwrap().result.unwrap();
        assert_eq!(out.untouched,UntouchedUpdate::Frame(native));
        assert_ne!(out.analysis.as_ref(),Some(&out.rendered));
    }

}

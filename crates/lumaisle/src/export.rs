//! Background export queue, physically separate from the preview worker.
//!
//! A job is snapshotted the moment it is queued: later slider moves or photo switches in the UI
//! can never change what an already queued export renders.
//!
//! Export never reads the 1100px preview base. It always consumes a full-size `io::Source`,
//! either the one held by the bounded cache or one re-decoded from `source_path`.
//!
//! The preview and export use the same processing pipeline.
//! reserve each name exclusively and number conflicts, including on retry.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use lumacore::batch::{write_new_output, BatchOptions};
pub use lumacore::batch::write_file as write_atomic;
use lumacore::io;

/// Callback used to wake the UI when progress changes.
pub type OnUpdate = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Scope {
    #[default]
    All,
    Visible,
    Selected,
}

pub struct BatchExport {
    pub scope: Scope,
    pub rename: bool,
    pub prefix: String,
    pub start: u32,
    pub web:bool,
    pub proof:bool,
}

impl Default for BatchExport {
    fn default() -> Self {
        Self { scope: Scope::All, rename: false, prefix: "LumaIsle_".into(), start: 1,web:false,proof:false }
    }
}

impl BatchExport {
    pub fn expand(&self,job:ExportJob,dir:&std::path::Path,stem:&str,jobs:&mut Vec<ExportJob>){
        for (enabled,folder,edge,quality)in [(self.web,"网络版",2048,90),(self.proof,"小样",960,82)] {
            if !enabled {continue;}
            let mut extra=job.clone();
            extra.output_path=dir.join(folder).join(format!("{stem}.jpg"));
            extra.display_name=format!("{} · {folder}",job.display_name);
            let export=&mut extra.options.export;
            export.format=io::Format::Jpg;
            export.color_space=io::ColorSpace::Srgb;
            export.quality=quality;
            export.keep_exif=false;
            export.super_resolution=false;
            export.realplksr=false;
            if export.output_sharpen!=io::OutputSharpen::Off {export.output_sharpen=io::OutputSharpen::Screen;}
            export.tiff_16_bit=false;
            export.long_edge=Some(edge);
            jobs.push(extra);
        }
        jobs.push(job);
    }
    pub fn stem(&self, source: &std::path::Path, position: usize) -> String {
        if !self.rename {
            return source.file_stem().map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("photo{}", position + 1));
        }
        let prefix = self.prefix.trim().replace(
            |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c), "_",
        );
        format!("{prefix}{:04}", self.start as usize + position)
    }
}

/// Stages an export job passes through.
///
/// `Encoding` exists for API completeness. The export contract mandates a single
/// `batch::render` call, and those fuse processing and encoding, so the
/// worker reports `Rendering` for the duration of that call and never claims `Encoding`
/// separately. Reporting it would be a fabricated stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportStage {
    Queued,
    Decoding,
    Rendering,
    #[allow(dead_code)]
    Encoding,
    Writing,
}

/// Snapshot of one queued export.
#[derive(Clone)]
pub struct ExportJob {
    pub photo_id: u64,
    pub display_name: String,
    pub source_path: PathBuf,
    /// Full-size source already in memory, when the cache still holds it.
    pub cached_source: Option<Arc<io::Source>>,
    pub output_path: PathBuf,
    pub options: BatchOptions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportMark {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// What the UI shows while a batch runs.
#[derive(Clone, Debug, Default)]
pub struct ExportProgress {
    #[allow(dead_code)]
    pub batch_id: u64,
    pub done: usize,
    pub total: usize,
    pub current_name: String,
    pub stage: Option<ExportStage>,
    pub succeeded: usize,
    pub failed: usize,
    pub cancelled: bool,
    pub active: bool,
    /// (display name, reason)
    pub failures: Vec<(String, String)>,
    /// Positions within the current batch, even when multiple photos have the same name.
    pub failed_indices: Vec<usize>,
}

impl ExportProgress {
    fn queued(batch_id: u64, total: usize) -> Self {
        Self { batch_id, total, stage: Some(ExportStage::Queued), active: true, ..Default::default() }
    }
}

enum Request {
    Run { jobs: Vec<ExportJob>, overwrite: bool },
    Retry,
}

struct Command {
    request: Request,
    progress: Arc<Mutex<ExportProgress>>,
    cancel: Arc<AtomicBool>,
}

fn notify(on_update: &Option<OnUpdate>) {
    if let Some(f) = on_update {
        f();
    }
}

/// Owns the export thread. Dropping it cancels and joins.
pub struct ExportWorker {
    tx: Option<Sender<Command>>,
    progress: Arc<Mutex<ExportProgress>>,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    next_batch_id: u64,
    marks: Receiver<(u64, ExportMark)>,
    on_update: Option<OnUpdate>,
}

impl ExportWorker {
    pub fn new() -> ExportWorker {
        ExportWorker::with_update(None)
    }

    pub fn with_update(on_update: Option<OnUpdate>) -> ExportWorker {
        let (tx, rx) = mpsc::channel::<Command>();
        let progress = Arc::new(Mutex::new(ExportProgress::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let (mark_tx, marks) = mpsc::channel();
        let cb = on_update.clone();
        let handle = std::thread::spawn(move || worker_loop(rx, mark_tx, cb));
        ExportWorker {
            tx: Some(tx),
            progress,
            cancel,
            handle: Some(handle),
            next_batch_id: 1,
            marks,
            on_update,
        }
    }

    pub fn progress(&self) -> ExportProgress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }

    pub fn is_active(&self) -> bool {
        self.progress.lock().is_ok_and(|p| p.active)
    }

    pub fn take_marks(&self) -> impl Iterator<Item = (u64, ExportMark)> + '_ {
        self.marks.try_iter()
    }

    /// Marks the batch as running **before** the worker thread picks the message up, so the very
    /// first UI frame (in particular `--export --quit`) never sees `is_active() == false`.
    fn enqueue(&mut self, total: usize, request: Request) -> u64 {
        let batch_id = self.next_batch_id;
        self.next_batch_id += 1;
        // Earlier commands must not reset the next one's progress or resume after cancellation.
        self.progress = Arc::new(Mutex::new(ExportProgress::queued(batch_id, total)));
        if self.cancel.load(Ordering::SeqCst) {
            self.cancel = Arc::new(AtomicBool::new(false));
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command { request, progress: self.progress.clone(), cancel: self.cancel.clone() });
        }
        notify(&self.on_update);
        batch_id
    }

    /// Explicit file chosen in the save dialog or on the command line.
    pub fn submit(&mut self, jobs: Vec<ExportJob>) -> u64 {
        self.enqueue(jobs.len(), Request::Run { jobs, overwrite: true })
    }

    /// A folder selection does not imply approval to overwrite a file inside it.
    pub fn submit_new(&mut self, jobs: Vec<ExportJob>) -> u64 {
        self.enqueue(jobs.len(), Request::Run { jobs, overwrite: false })
    }

    /// Re-queues only the jobs that failed in the last batch.
    pub fn retry_failed(&mut self) -> Option<u64> {
        let p = self.progress.lock().ok()?;
        if p.active || p.failed == 0 {
            return None;
        }
        let count = p.failed;
        drop(p);
        Some(self.enqueue(count, Request::Retry))
    }

    /// Asks the running batch to stop; jobs that have not started are skipped.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Blocks until the worker has gone idle. Used by tests and by unattended runs.
    #[cfg(test)]
    pub fn wait_idle(&self, timeout: std::time::Duration) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < timeout {
            if !self.is_active() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }

    /// Cancels and joins the worker thread.
    pub fn shutdown(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Default for ExportWorker {
    fn default() -> Self {
        ExportWorker::new()
    }
}

impl Drop for ExportWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(
    rx: Receiver<Command>,
    marks: Sender<(u64, ExportMark)>,
    on_update: Option<OnUpdate>,
) {
    let mut retry = Vec::new();
    let mut overwrite = false;
    while let Ok(Command { request, progress, cancel }) = rx.recv() {
        if let Request::Run { jobs, overwrite: replace } = request {
            retry = jobs;
            overwrite = replace;
        }
        // Keep only failures, in order. A second retry must refer to the preceding
        // retry, and successful jobs should immediately release full-size images.
        retry = run_batch(retry, overwrite, &progress, &cancel, &on_update, &marks);
    }
}

fn run_batch(
    jobs: Vec<ExportJob>,
    overwrite: bool,
    progress: &Arc<Mutex<ExportProgress>>,
    cancel: &Arc<AtomicBool>,
    on_update: &Option<OnUpdate>,
    marks: &Sender<(u64, ExportMark)>,
) -> Vec<ExportJob> {
    let mut failed = Vec::new();
    let mut remaining=std::collections::HashMap::<u64,usize>::new();
    let mut failed_photos=std::collections::HashSet::new();
    for job in &jobs {*remaining.entry(job.photo_id).or_default()+=1;}
    notify(on_update);
    for (idx, job) in jobs.into_iter().enumerate() {
        let id = job.photo_id;
        if cancel.load(Ordering::SeqCst) {
            progress.lock().unwrap().cancelled = true;
            let _ = marks.send((id, ExportMark::Cancelled));
            continue;
        }
        let _ = marks.send((id, ExportMark::Running));
        let outcome = run_one(&job, overwrite, progress, cancel, on_update);
        let mark = {
            let mut p = progress.lock().unwrap();
            match outcome {
                Ok(()) => {
                    p.done += 1;
                    p.succeeded += 1;
                    ExportMark::Succeeded
                }
                Err(_) if cancel.load(Ordering::SeqCst) => {
                    p.cancelled = true;
                    ExportMark::Cancelled
                }
                Err(reason) => {
                    p.done += 1;
                    p.failed += 1;
                    p.failures.push((job.display_name.clone(), reason));
                    p.failed_indices.push(idx);
                    failed.push(job);
                    ExportMark::Failed
                }
            }
        };
        if mark==ExportMark::Failed {failed_photos.insert(id);}
        let n=remaining.get_mut(&id).expect("queued export");
        *n-=1;
        let aggregate=if failed_photos.contains(&id){ExportMark::Failed}
            else if *n>0&&mark==ExportMark::Succeeded{ExportMark::Running}else{mark};
        let _ = marks.send((id, aggregate));
        notify(on_update);
    }
    let mut p = progress.lock().unwrap();
    p.active = false;
    p.stage = None;
    p.current_name.clear();
    drop(p);
    notify(on_update);
    failed
}

fn set_stage(
    progress: &Arc<Mutex<ExportProgress>>,
    name: &str,
    stage: ExportStage,
    on_update: &Option<OnUpdate>,
) {
    if let Ok(mut p) = progress.lock() {
        p.current_name = name.to_string();
        p.stage = Some(stage);
    }
    notify(on_update);
}

fn run_one(
    job: &ExportJob,
    overwrite: bool,
    progress: &Arc<Mutex<ExportProgress>>,
    cancel: &Arc<AtomicBool>,
    on_update: &Option<OnUpdate>,
) -> Result<(), String> {
    if overwrite {
        lumacore::batch::ensure_output_not_source(&job.source_path, &job.output_path)?;
    }
    let name = job.display_name.as_str();
    let source = if let Some(cached) = &job.cached_source {
        std::borrow::Cow::Borrowed(cached.as_ref())
    } else {
        set_stage(progress, name, ExportStage::Decoding, on_update);
        std::borrow::Cow::Owned(io::load_edit(&job.source_path,&job.options.raw)
            .map_err(|e| format!("无法读取 {}：{e}", job.source_path.display()))?)
    };
    if cancel.load(Ordering::SeqCst) {
        return Err("已取消".to_string());
    }
    set_stage(progress, name, ExportStage::Rendering, on_update);
    let rendered = match source {
        std::borrow::Cow::Owned(owned) => lumacore::batch::render_owned(owned, &job.options),
        std::borrow::Cow::Borrowed(cached) => lumacore::batch::render(cached, &job.options),
    }
    .map_err(|e| format!("渲染失败：{e}"))?;
    if cancel.load(Ordering::SeqCst) {
        return Err("已取消".to_string());
    }
    set_stage(progress, name, ExportStage::Writing, on_update);
    if overwrite {
        write_atomic(&job.output_path, &rendered.bytes)
    } else {
        write_new_output(&job.output_path, &rendered.bytes).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumacore::batch;
    use lumacore::io::ExportSettings;
    use std::path::Path;

    fn photo(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-photos").join(name)
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dsh-export-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn job(name: &str, src: PathBuf, out: PathBuf) -> ExportJob {
        ExportJob {
            photo_id: 1,
            display_name: name.to_string(),
            source_path: src,
            cached_source: None,
            output_path: out,
            options: BatchOptions {
                export: ExportSettings { long_edge: Some(64), ..Default::default() },
                working_px: 300,
                jobs: 1,
                ..Default::default()
            },
        }
    }

    #[test]
    fn snapshot_isolation_and_progress_transitions() {
        let dir = scratch("snapshot");
        let out = dir.join("a.jpg");

        // The UI keeps its own params and mutates them right after queueing.
        let mut live = lumacore::params::Params::default();
        live.exposure_c = 30.0;
        let queued = job("a", photo("portrait.png"), out.clone());
        let mut queued = queued;
        queued.options.params = live.clone();
        let snapshot = queued.clone();
        live.exposure_c = -80.0;
        assert_eq!(snapshot.options.params.get_f32("exposure_c"), 30.0, "snapshot must not follow later edits");

        let progress = Arc::new(Mutex::new(ExportProgress::queued(7, 1)));
        let cancel = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::<ExportStage>::new()));
        let seen_cb = Arc::clone(&seen);
        let p_cb = Arc::clone(&progress);
        let on_update: Option<OnUpdate> = Some(Arc::new(move || {
            if let Ok(p) = p_cb.lock() {
                if let Some(s) = p.stage {
                    let mut g = seen_cb.lock().unwrap();
                    if g.last() != Some(&s) {
                        g.push(s);
                    }
                }
            }
        }));
        run_batch(vec![snapshot], true, &progress, &cancel, &on_update, &mpsc::channel().0);

        let stages = seen.lock().unwrap().clone();
        assert!(stages.contains(&ExportStage::Decoding), "stages seen: {stages:?}");
        assert!(stages.contains(&ExportStage::Rendering), "stages seen: {stages:?}");
        assert!(stages.contains(&ExportStage::Writing), "stages seen: {stages:?}");
        assert!(!stages.contains(&ExportStage::Encoding), "Encoding is never reported");

        let p = progress.lock().unwrap().clone();
        assert_eq!(p.batch_id, 7);
        assert_eq!((p.done, p.total), (1, 1));
        assert_eq!((p.succeeded, p.failed), (1, 0));
        assert!(!p.active);
        assert!(out.is_file(), "output must exist");
        assert!(!dir.join("a.jpg.tmp").exists(), "no temp file may remain");

        // Rendering with the mutated params gives a different picture, proving the snapshot won.
        let mut other = job("b", photo("portrait.png"), dir.join("b.jpg"));
        other.options.params = live.clone();
        let src = io::load(&photo("portrait.png")).expect("load");
        let snap_render = batch::render(&src, &queued.options).expect("snapshot render");
        let live_render = batch::render(&src, &other.options).expect("live render");
        assert_ne!(snap_render.bytes, live_render.bytes, "snapshot and later params must differ");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_stops_remaining_jobs_and_leaves_no_partial_file() {
        let dir = scratch("cancel");
        let jobs = vec![
            job("a", photo("portrait.png"), dir.join("a.jpg")),
            job("b", photo("chart.png"), dir.join("b.jpg")),
        ];
        let progress = Arc::new(Mutex::new(ExportProgress::queued(1, jobs.len())));
        let cancel = Arc::new(AtomicBool::new(true));
        let (tx, rx) = mpsc::channel();
        run_batch(jobs, true, &progress, &cancel, &None, &tx);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![(1, ExportMark::Cancelled); 2]);

        let p = progress.lock().unwrap().clone();
        assert!(p.cancelled, "batch must report cancellation");
        assert_eq!(p.done, 0, "no job may have started");
        assert!(!p.active);
        assert!(!dir.join("a.jpg").exists() && !dir.join("b.jpg").exists(), "no output may be written");
        assert!(!dir.join("a.jpg.tmp").exists() && !dir.join("b.jpg.tmp").exists(), "no temp file may remain");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn retry_failed_items_only_reruns_failures() {
        let dir = scratch("retry");
        let good = job("good", photo("portrait.png"), dir.join("good.jpg"));
        let bad = job("bad", dir.join("missing.png"), dir.join("bad.jpg"));

        let mut worker = ExportWorker::new();
        worker.submit(vec![good, bad]);
        assert!(worker.is_active(), "submit must mark the batch active synchronously");
        assert_eq!(worker.progress().total, 2);
        assert!(worker.wait_idle(std::time::Duration::from_secs(60)));

        let first = worker.progress();
        assert_eq!((first.succeeded, first.failed), (1, 1));
        assert_eq!(first.failures.len(), 1);
        assert_eq!(first.failures[0].0, "bad");
        assert!(dir.join("good.jpg").is_file());

        let id = worker.retry_failed().expect("retry must be offered");
        assert_eq!(id, 2);
        assert_eq!(worker.progress().total, 1, "only the failed job is re-queued");
        assert!(worker.wait_idle(std::time::Duration::from_secs(60)));
        let second = worker.progress();
        assert_eq!(second.total, 1);
        assert_eq!(second.failed, 1, "the still-missing file fails again");
        std::fs::copy(photo("chart.png"), dir.join("missing.png")).unwrap();
        std::fs::write(dir.join("good.jpg"), b"keep").unwrap();
        assert!(worker.retry_failed().is_some(), "still failed, still retryable");
        assert!(worker.wait_idle(std::time::Duration::from_secs(60)));
        assert_eq!(worker.progress().succeeded, 1);
        assert_eq!(std::fs::read(dir.join("good.jpg")).unwrap(), b"keep");
        assert!(dir.join("bad.jpg").is_file(), "the second retry must still target the failed job");
        assert!(worker.retry_failed().is_none());
        worker.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_export_keeps_same_names_and_releases_successful_sources() {
        use std::{fs, time::Duration};
        let dir = scratch("same-name");
        let out = dir.join("same.jpg");
        fs::write(&out, b"original").unwrap();
        let cached = Arc::new(io::load(&photo("portrait.png")).unwrap());
        let weak = Arc::downgrade(&cached);
        let mut first = job("same.png", dir.join("cache-only.png"), out.clone());
        first.cached_source = Some(cached);
        let mut second = job("same.png", photo("chart.png"), out.clone());
        second.photo_id = 2;
        let missing = dir.join("missing.png");
        let mut third = job("same.png", missing.clone(), out.clone());
        third.photo_id = 3;

        let mut worker = ExportWorker::new();
        worker.submit_new(vec![first, second, third]);
        assert!(worker.wait_idle(Duration::from_secs(60)));
        assert!(weak.upgrade().is_none(), "successful images must not be kept for retry");
        assert_eq!(worker.take_marks().collect::<Vec<_>>(), vec![
            (1, ExportMark::Running), (1, ExportMark::Succeeded),
            (2, ExportMark::Running), (2, ExportMark::Succeeded),
            (3, ExportMark::Running), (3, ExportMark::Failed),
        ]);
        let a = fs::read(dir.join("same (1).jpg")).unwrap();
        let b = fs::read(dir.join("same (2).jpg")).unwrap();
        fs::copy(photo("chart.png"), &missing).unwrap();
        worker.retry_failed().unwrap();
        assert!(worker.wait_idle(Duration::from_secs(60)));
        assert_eq!(worker.progress().succeeded, 1);
        assert_eq!(fs::read(out).unwrap(), b"original");
        assert_eq!(fs::read(dir.join("same (1).jpg")).unwrap(), a);
        assert_eq!(fs::read(dir.join("same (2).jpg")).unwrap(), b);
        assert_eq!(fs::read(dir.join("same (3).jpg")).unwrap(), b);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn shutdown_joins_cleanly() {
        let dir = scratch("shutdown");
        let mut worker = ExportWorker::new();
        worker.submit(vec![job("a", photo("portrait.png"), dir.join("a.jpg"))]);
        let start = std::time::Instant::now();
        worker.shutdown();
        assert!(start.elapsed() < std::time::Duration::from_secs(30), "shutdown must join promptly");
        assert!(!worker.is_active() || worker.progress().done <= 1);
        // A second shutdown must be a no-op rather than a panic.
        worker.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prop_b25_duplicate_names_retry_only_failed_index_and_cancel_flag() {
        let dir = scratch("prop_b25");
        // Two jobs with identical display_name: index 0 succeeds, index 1 fails.
        let good = job("dup.png", photo("portrait.png"), dir.join("ok.jpg"));
        let bad = job("dup.png", dir.join("missing.png"), dir.join("bad.jpg"));
        let progress = Arc::new(Mutex::new(ExportProgress::queued(11, 2)));
        let cancel = Arc::new(AtomicBool::new(false));
        run_batch(vec![good, bad.clone()], true, &progress, &cancel, &None, &mpsc::channel().0);
        let p = progress.lock().unwrap().clone();
        assert_eq!(p.succeeded, 1);
        assert_eq!(p.failed, 1);
        assert_eq!(p.failed_indices, vec![1], "only index 1 should be marked failed despite duplicate display_name");

        // Mid-job cancel: set cancel on Decoding callback and verify cancelled=true, failed=0.
        let progress2 = Arc::new(Mutex::new(ExportProgress::queued(12, 1)));
        let cancel2 = Arc::new(AtomicBool::new(false));
        let c_cb = Arc::clone(&cancel2);
        let on_upd: Option<OnUpdate> = Some(Arc::new(move || {
            c_cb.store(true, Ordering::SeqCst);
        }));
        run_batch(vec![bad], true, &progress2, &cancel2, &on_upd, &mpsc::channel().0);
        let p2 = progress2.lock().unwrap().clone();
        assert!(p2.cancelled && p2.failed == 0, "mid-job cancel must report cancelled=true, failed=0: {p2:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

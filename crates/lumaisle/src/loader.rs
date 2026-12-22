//! Asynchronous photo opening plus a bounded cache of full-size `io::Source` values.
//!
//! The window keeps only the 1100px preview base, the dimensions, a thumbnail and the path for
//! every opened photo. Full-size sources live in [`SourceCache`], a bounded LRU, so opening many
//! large photos cannot grow memory without limit.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use lumacore::image::ImageF;
use lumacore::framepick::{FramepickManifest, FramepickPhotoMeta};
use lumacore::io;

use crate::export::OnUpdate;
use crate::preview::PreviewFrame;

/// How many full-size sources the cache keeps by default.
pub const MAX_CACHED_SOURCES: usize = 2;
/// Upper bound on the pixels held by the cache (about 600 MiB of f32 RGB).
pub const MAX_CACHED_PIXELS: usize = 50_000_000;
/// Long edge of the filmstrip thumbnail.
pub const THUMB_EDGE: usize = 144;

/// One photo finished loading on the background thread.
pub struct LoadedPhoto {
    pub path: PathBuf,
    pub framepick: Option<FramepickPhotoMeta>,
    pub capture: lumacore::capture::Capture,
    pub catalog: Option<Box<lumacore::project::Project>>,
    pub catalog_lut:Option<Arc<lumacore::cube::CubeLut>>,
    /// Preview-resolution base image (long edge <= the preview edge). Never used for export.
    pub base: Arc<ImageF>,
    pub source_dims: (usize, usize),
    pub thumbnail: PreviewFrame,
    pub is_raw: bool,
    /// Full-size source, handed to the cache by the caller.
    pub cached_source: Arc<io::Source>,
}

/// What the loader thread reports back.
pub enum LoadEvent {
    Loaded(Box<LoadedPhoto>),
    Failed { path: PathBuf, reason: String },
    Finished,
    ManifestFinished(String),
    CatalogFinished(usize,usize),
}

enum Batch {
    Photos(Vec<PathBuf>),
    Manifest(PathBuf),
    Catalog(Vec<lumacore::project::Project>),
}

/// Bounded LRU of full-size sources. At least one entry is always kept, so the active photo
/// stays cached even when a single image exceeds the pixel budget.
pub struct SourceCache {
    cap: usize,
    max_pixels: usize,
    /// Least recently used first.
    entries: Vec<(PathBuf, Arc<io::Source>)>,
}

impl SourceCache {
    pub fn new() -> SourceCache {
        SourceCache::with_limits(MAX_CACHED_SOURCES, MAX_CACHED_PIXELS)
    }

    pub fn with_limits(cap: usize, max_pixels: usize) -> SourceCache {
        SourceCache { cap: cap.max(1), max_pixels, entries: Vec::new() }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn pixels(&self) -> usize {
        self.entries.iter().map(|(_, s)| s.img.n()).sum()
    }

    #[cfg(test)]
    pub fn contains(&self, path: &Path) -> bool {
        self.entries.iter().any(|(p, _)| p == path)
    }

    /// Returns the cached source and marks it most recently used.
    pub fn get(&mut self, path: &Path) -> Option<Arc<io::Source>> {
        let idx = self.entries.iter().position(|(p, _)| p == path)?;
        let entry = self.entries.remove(idx);
        let src = Arc::clone(&entry.1);
        self.entries.push(entry);
        Some(src)
    }

    /// Inserts a source, evicting least recently used entries until both limits hold.
    pub fn insert(&mut self, path: PathBuf, source: Arc<io::Source>) {
        if let Some(idx) = self.entries.iter().position(|(p, _)| *p == path) {
            self.entries.remove(idx);
        }
        self.entries.push((path, source));
        self.evict_if_needed();
    }

    /// Drops the entry for `path`, if any.
    pub fn remove(&mut self, path: &Path) {
        self.entries.retain(|(p, _)| p != path);
    }

    fn evict_if_needed(&mut self) {
        while self.entries.len() > 1 && (self.entries.len() > self.cap || self.pixels() > self.max_pixels) {
            self.entries.remove(0);
        }
    }
}

impl Default for SourceCache {
    fn default() -> Self {
        SourceCache::new()
    }
}

/// Single-threaded sequential decoder. A bad file is reported and the queue keeps going.
pub struct PhotoLoader {
    tx: Option<Sender<Batch>>,
    rx: Option<Receiver<LoadEvent>>,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    progress: Arc<Mutex<(usize, usize)>>,
    on_update: Option<OnUpdate>,
}

fn notify(on_update: &Option<OnUpdate>) {
    if let Some(f) = on_update {
        f();
    }
}

impl PhotoLoader {
    pub fn new() -> PhotoLoader {
        PhotoLoader::with_update(None)
    }

    /// Same as `new`, with a callback that wakes the UI whenever a photo finishes loading.
    pub fn with_update(on_update: Option<OnUpdate>) -> PhotoLoader {
        let (tx, rx) = mpsc::channel::<Batch>();
        // Each result owns a full-resolution float image. Bound the backlog even
        // when the UI is paused in a file dialog during a large import.
        let (etx, erx) = mpsc::sync_channel::<LoadEvent>(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new((0usize, 0usize)));
        let c = Arc::clone(&cancel);
        let p = Arc::clone(&progress);
        let cb = on_update.clone();
        let handle = std::thread::spawn(move || loader_loop(rx, etx, p, c, cb));
        PhotoLoader { tx: Some(tx), rx: Some(erx), cancel, handle: Some(handle), progress, on_update }
    }

    /// Queues a batch of paths. They are decoded one after another off the UI thread.
    pub fn submit(&mut self, paths: Vec<PathBuf>) {
        if let Ok(mut p) = self.progress.lock() {
            if p.0 == p.1 {
                *p = (0, 0);
            }
            p.1 += paths.len();
        }
        notify(&self.on_update);
        if let Some(tx) = &self.tx {
            let _ = tx.send(Batch::Photos(paths));
        }
    }

    /// Resolve paths on the same worker as decoding so large or disconnected
    /// albums do not block painting or reorder requests.
    pub fn submit_catalog(&mut self,records:Vec<lumacore::project::Project>){
        if let Some(tx)=&self.tx{
            let _=tx.send(Batch::Catalog(records));
        }
        notify(&self.on_update);
    }

    pub fn submit_manifest(&mut self, path: PathBuf) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Batch::Manifest(path));
        }
        notify(&self.on_update);
    }

    /// (finished, total) including batches queued during an import.
    pub fn progress(&self) -> (usize, usize) {
        self.progress.lock().map(|p| *p).unwrap_or((0, 0))
    }

    /// Non-blocking drain of everything the loader has produced so far.
    pub fn drain(&self) -> Vec<LoadEvent> {
        self.rx.iter().flat_map(Receiver::try_iter).collect()
    }

    /// Blocks until the loader has finished the current batch. Used by tests and by
    /// unattended runs.
    #[cfg(test)]
    pub fn wait_idle(&self, timeout: std::time::Duration) -> Vec<LoadEvent> {
        let mut out = Vec::new();
        let Some(rx) = &self.rx else { return out };
        let start = std::time::Instant::now();
        loop {
            match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(LoadEvent::Finished) => {
                    out.push(LoadEvent::Finished);
                    break;
                }
                Ok(ev) => out.push(ev),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if start.elapsed() > timeout {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        out
    }

    pub fn shutdown(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.tx.take();
        // Disconnect before joining: a sender can be waiting on the full slot.
        self.rx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Default for PhotoLoader {
    fn default() -> Self {
        PhotoLoader::new()
    }
}

impl Drop for PhotoLoader {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn loader_loop(
    rx: Receiver<Batch>,
    tx: mpsc::SyncSender<LoadEvent>,
    progress: Arc<Mutex<(usize, usize)>>,
    cancel: Arc<AtomicBool>,
    on_update: Option<OnUpdate>,
) {
    while let Ok(batch) = rx.recv() {
        let paths = match batch {
            Batch::Photos(files) => files,
            Batch::Catalog(records)=>{
                let mut imported=0;
                let n=records.len();
                if let Ok(mut p)=progress.lock(){if p.0==p.1{*p=(0,0);}p.1+=n;}
                for doc in records {
                    if cancel.load(Ordering::Acquire){return;}
                    let path=doc.source.clone();
                    if let Ok(Ok(mut photo))=std::panic::catch_unwind(||{
                        let lut=doc.cube.as_deref().map(lumacore::cube::CubeLut::load).transpose()?;
                        let mut photo=load_one(&path)?;
                        photo.catalog_lut=lut.map(Arc::new);
                        Ok::<_,String>(photo)
                    }){
                        photo.catalog=Some(Box::new(doc));
                        if tx.send(LoadEvent::Loaded(Box::new(photo))).is_err(){return;}
                        imported+=1;
                    }
                    if let Ok(mut p)=progress.lock(){p.0+=1;}
                    notify(&on_update);
                }
                if tx.send(LoadEvent::CatalogFinished(imported,n-imported)).is_err(){return;}
                notify(&on_update);
                continue;
            }
            Batch::Manifest(file) => {
                if cancel.load(Ordering::SeqCst) { return; }
                let summary = import_manifest(&file, &tx, &progress, &cancel, &on_update)
                    .unwrap_or_else(|reason| format!("拾帧清单导入失败，{reason}"));
                if tx.send(LoadEvent::ManifestFinished(summary)).is_err() { return; }
                notify(&on_update);
                continue;
            }
        };
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        for path in paths {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            match load_one(&path) {
                Ok(photo) => {
                    if tx.send(LoadEvent::Loaded(Box::new(photo))).is_err() {
                        return;
                    }
                }
                Err(reason) => {
                    if tx.send(LoadEvent::Failed { path, reason }).is_err() {
                        return;
                    }
                }
            }
            if let Ok(mut p) = progress.lock() {
                p.0 += 1;
            }
            notify(&on_update);
        }
        if tx.send(LoadEvent::Finished).is_err() {
            return;
        }
        notify(&on_update);
    }
}

fn import_manifest(
    file: &Path,
    tx: &mpsc::SyncSender<LoadEvent>,
    progress: &Mutex<(usize,usize)>,
    cancel: &AtomicBool,
    update: &Option<OnUpdate>,
) -> Result<String,String> {
    let file = std::path::absolute(file).map_err(|e|e.to_string())?;
    let list = FramepickManifest::load(&file)?;
    let total = list.items.len();
    if total == 0 { return Ok("拾帧清单为空，未添加照片".into()); }
    if let Ok(mut p) = progress.lock() {
        if p.0==p.1 { *p=(0,0); }
        p.1 += total;
    }
    let (mut loaded,mut failed,mut fallback)=(0,0,0);
    let decode = |path:&Path| std::panic::catch_unwind(||load_one(path))
        .map_err(|_|"原片解码异常".to_owned()).and_then(|x|x);
    for item in list.items {
        if cancel.load(Ordering::Relaxed) {return Err("导入已取消".into());}
        let edit=item.resolve_edit_path(&file,&list.source_dir);
        let preview_only=edit.is_none();
        if let Some(source)=edit.or_else(||item.resolve_preview_path(&file,&list.source_dir)) {
            let result=decode(&source).or_else(|err|{
                // Some cameras share an extension but not a supported codec.
                let preview=item.resolve_raster(&file,&list.source_dir).filter(|p|p!=&source)
                    .ok_or(err)?;
                decode(&preview)
            });
            if let Ok(mut photo)=result {
                let mut meta=FramepickPhotoMeta::from_item(&item,&file);
                meta.exported_at_unix=list.exported_at_unix;
                meta.used_preview= !photo.is_raw && (preview_only || item.expects_raw() || photo.path!=source);
                fallback+=usize::from(meta.used_preview);
                photo.framepick=Some(meta);
                tx.send(LoadEvent::Loaded(Box::new(photo))).map_err(|_|"窗口已关闭")?;
                loaded+=1;
            } else { failed+=1; }
        }
        if let Ok(mut p)=progress.lock(){p.0+=1;}
        notify(update);
    }
    let missing=total-loaded-failed;
    let mut summary=format!("拾帧 · 已导入 {loaded} 张");
    if missing+failed>0 {summary.push_str(&format!("，跳过 {} 张（缺失或不支持 {missing}，解码失败 {failed}）",missing+failed));}
    if fallback>0 {summary.push_str(&format!("，改用预览图 {fallback} 张"));}
    if list.count!=0 && list.count!=total {summary.push_str(&format!("，清单标注 {} 张，实际 {total} 条",list.count));}
    Ok(summary)
}

/// Decodes one photo and derives everything the window keeps for it.
pub fn load_one(path: &Path) -> Result<LoadedPhoto, String> {
    let source = io::load(path).map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
    Ok(prepare_photo(path.to_path_buf(), Arc::new(source)))
}

pub fn prepare_photo(path: PathBuf, source: Arc<io::Source>) -> LoadedPhoto {
    let dims = (source.img.w, source.img.h);
    let base = Arc::new(source.working(crate::gui::PREVIEW_EDGE));
    let thumbnail = PreviewFrame::from_image_f(&base.fit_within(THUMB_EDGE));
    let is_raw = io::is_raw_path(&path);
    LoadedPhoto {
        capture: lumacore::capture::Capture::read(&path),
        path,
        framepick: None,
        catalog: None,
        catalog_lut:None,
        base,
        source_dims: dims,
        thumbnail,
        is_raw,
        cached_source: source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn photo(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-photos").join(name)
    }

    #[test]
    fn source_lru_enforces_capacity_and_releases_arc_on_eviction() {
        let p1 = photo("portrait.png");
        let p2 = photo("chart.png");
        let s1 = Arc::new(io::load(&p1).expect("load portrait"));
        let s2 = Arc::new(io::load(&p2).expect("load chart"));

        let mut cache = SourceCache::with_limits(2, MAX_CACHED_PIXELS);
        assert!(cache.is_empty());
        cache.insert(p1.clone(), Arc::clone(&s1));
        cache.insert(p2.clone(), Arc::clone(&s2));
        assert_eq!(cache.len(), 2);

        // Touch p1 so p2 becomes least recently used, then insert a third entry.
        assert!(cache.get(&p1).is_some());
        let s3 = Arc::new(io::load(&p1).expect("reload"));
        cache.insert(PathBuf::from("third.png"), Arc::clone(&s3));
        assert_eq!(cache.len(), 2, "capacity must hold");
        assert!(cache.contains(&p1), "recently used entry must survive");
        assert!(!cache.contains(&p2), "least recently used entry must be evicted");
        // The cache dropped its clone of s2; only the test still holds one.
        assert_eq!(Arc::strong_count(&s2), 1, "evicted Arc must be released");
        // s1 is still cached, so the cache plus our clone make two.
        assert_eq!(Arc::strong_count(&s1), 2);

        // Re-reading the evicted path gives byte-identical export input again.
        let again = Arc::new(io::load(&p2).expect("reload chart"));
        assert_eq!(again.img.w, s2.img.w);
        assert_eq!(again.img.h, s2.img.h);
        assert_eq!(again.img.data, s2.img.data, "re-decoded pixels must match");
    }

    #[test]
    fn source_lru_keeps_one_entry_even_over_the_pixel_budget() {
        let p1 = photo("portrait.png");
        let s1 = Arc::new(io::load(&p1).expect("load"));
        let mut cache = SourceCache::with_limits(2, 1);
        cache.insert(p1.clone(), Arc::clone(&s1));
        assert_eq!(cache.len(), 1, "the active photo must never be evicted");
        assert!(cache.contains(&p1));
    }

    #[test]
    fn shutdown_disconnects_a_full_result_queue() {
        let (tx, rx) = mpsc::channel();
        let mut loader = PhotoLoader::with_update(Some(Arc::new(move || { let _ = tx.send(()); })));
        loader.submit(vec![PathBuf::from("missing-1.jpg"), PathBuf::from("missing-2.jpg")]);
        // One notification on submission and one when the first result fills the slot.
        for _ in 0..2 {
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        }
        loader.shutdown();
        assert!(loader.drain().is_empty());
    }

    #[test]
    fn async_batch_load_reports_errors_without_stopping_valid_files_and_exits_cleanly() {
        let good1 = photo("portrait.png");
        let good2 = photo("chart.png");
        let bad = PathBuf::from("definitely-missing-file.png");

        let mut loader = PhotoLoader::new();
        loader.submit(vec![good1.clone(), bad.clone(), good2.clone()]);
        let events = loader.wait_idle(std::time::Duration::from_secs(60));

        let loaded: Vec<&PathBuf> = events
            .iter()
            .filter_map(|e| match e {
                LoadEvent::Loaded(p) => Some(&p.path),
                _ => None,
            })
            .collect();
        let failed: Vec<&PathBuf> = events
            .iter()
            .filter_map(|e| match e {
                LoadEvent::Failed { path, .. } => Some(path),
                _ => None,
            })
            .collect();

        assert_eq!(loaded.len(), 2, "both valid files must load");
        assert!(loaded.contains(&&good1) && loaded.contains(&&good2));
        assert_eq!(failed.len(), 1, "the bad file must be reported");
        assert_eq!(failed[0], &bad);
        assert!(events.iter().any(|e| matches!(e, LoadEvent::Finished)));

        for e in &events {
            if let LoadEvent::Loaded(p) = e {
                assert!(p.base.w.max(p.base.h) <= crate::gui::PREVIEW_EDGE);
                assert_eq!(p.thumbnail.width.max(p.thumbnail.height), THUMB_EDGE.min(p.source_dims.0.max(p.source_dims.1)));
                assert_eq!(p.source_dims, (p.cached_source.img.w, p.cached_source.img.h));
            }
        }

        loader.shutdown();
    }
}

//! Session-only folder import. Directory I/O and stability checks stay off the UI thread.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, SystemTime};

use eframe::egui;
use crate::gui::App;
use crate::theme;

pub(crate) const PLAIN: &[&str] = &["jpg", "jpeg", "png", "tif", "tiff", "webp", "bmp", "psd", "psb","hdr"];

fn supported(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|ext| PLAIN.iter().any(|p| ext.eq_ignore_ascii_case(p)))
        || lumacore::io::is_raw_path(path)
}

#[derive(Default)]
struct Scanner {
    ready: bool,
    seen: HashSet<PathBuf>,
    writing: HashMap<PathBuf, (u64, SystemTime)>,
}

impl Scanner {
    fn scan(&mut self, dir: &Path) -> std::io::Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        let mut writing = HashMap::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if self.seen.contains(&path) || !supported(&path) || !entry.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            if !self.ready {
                self.seen.insert(path);
                continue;
            }
            let Ok(info) = entry.metadata() else {continue};
            let Ok(modified) = info.modified() else {continue};
            let stamp = (info.len(), modified);
            if stamp.0 == 0 || self.writing.get(&path) != Some(&stamp) {
                writing.insert(path, stamp);
                continue;
            }
            // On Windows, don't decode while the tethering application still has a writer open.
            let mut options = fs::OpenOptions::new();
            options.read(true);
            #[cfg(windows)]
            std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1);
            if options.open(&path).is_err() {
                writing.insert(path, stamp);
                continue;
            }
            self.seen.insert(path.clone());
            files.push(path);
        }
        self.writing = writing;
        self.ready = true;
        files.sort();
        Ok(files)
    }
}

struct Session {
    dir: PathBuf,
    ready: bool,
    changes: Receiver<Result<Vec<PathBuf>, String>>,
    // Dropping both endpoints wakes a sleeping worker or one waiting to send results.
    _stop: Sender<()>,
}

impl Session {
    fn start(dir: PathBuf, ctx: egui::Context) -> std::io::Result<Self> {
        let (send, changes) = mpsc::sync_channel(1);
        let (stop, running) = mpsc::channel();
        let root = dir.clone();
        std::thread::Builder::new().name("folder-import".into()).spawn(move || {
            let mut scanner = Scanner::default();
            loop {
                let initial = !scanner.ready;
                let result = scanner.scan(&root).map_err(|e| e.to_string());
                let failed = result.is_err();
                if initial || result.as_ref().map_or(true, |paths| !paths.is_empty()) {
                    if send.send(result).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
                if failed || running.recv_timeout(Duration::from_secs(1)) != Err(mpsc::RecvTimeoutError::Timeout) {
                    break;
                }
            }
        })?;
        Ok(Self {dir, ready: false, changes, _stop: stop})
    }
}

#[derive(Default)]
pub(crate) struct FolderWatch {
    session: Option<Session>,
    // Photos already submitted to the shared loader can finish after the watch is stopped.
    queued: HashSet<PathBuf>,
    error: Option<String>,
}

impl FolderWatch {
    pub(crate) fn stop(&mut self) {
        self.session = None;
    }

    pub(crate) fn take(&mut self, path: &Path) -> bool {
        self.queued.remove(path)
    }

    pub(crate) fn show(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        ui.horizontal(|ui| {
            ui.strong("监看文件夹");
            if self.session.is_some() {
                if ui.button("停止监看").on_hover_text("已加入队列的照片会继续导入").clicked() {
                    self.stop();
                }
            } else if ui.button("选择目录并开始…").clicked() {
                if let Some(dir) = rfd::FileDialog::new().set_title("选择相机拍摄文件夹").pick_folder() {
                    self.error = None;
                    match Session::start(dir, ui.ctx().clone()) {
                        Ok(session) => self.session = Some(session),
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
            }
        });
        if let Some(session) = &self.session {
            let label = if session.ready {"监看中"} else {"正在记录已有文件…"};
            let path = session.dir.display().to_string();
            ui.add(egui::Label::new(egui::RichText::new(format!("{label}  {path}")).color(pal.status_ok)).truncate())
                .on_hover_text(path);
        }
        if let Some(error) = &self.error {
            ui.colored_label(pal.status_err, format!("监看已停止，{error}"));
        }
        ui.label(egui::RichText::new("仅本次运行。开始监看后自动导入当前目录新增的照片，建议将成片导出到其他目录。").size(11.0).color(pal.text_muted));
    }
}

fn path_key(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    #[cfg(windows)]
    if let Some(s) = absolute.to_str() {
        return PathBuf::from(s.trim_start_matches(r"\\?\").to_lowercase());
    }
    absolute
}

impl App {
    pub(crate) fn poll_folder(&mut self) {
        let Some(session) = self.folder_watch.session.as_mut() else {return};
        if self.loading.1 > 0 || self.culling.is_some() {
            return;
        }
        let event = match session.changes.try_recv() {
            Ok(event) => event,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("目录读取任务已结束".to_owned()),
        };
        match event {
            Ok(paths) => {
                session.ready = true;
                if !paths.is_empty() {
                    self.enqueue_watched(paths);
                }
            }
            Err(e) => {
                self.status = format!("监看已停止，{e}");
                self.folder_watch.error = Some(e);
                self.folder_watch.stop();
            }
        }
    }

    pub(crate) fn enqueue_watched(&mut self, paths: Vec<PathBuf>) {
        let mut existing: HashSet<_> = self.photos.iter().map(|p| path_key(&p.path)).collect();
        let new: Vec<_> = paths.into_iter().filter(|path| existing.insert(path_key(path))
            && self.folder_watch.queued.insert(path.clone())).collect();
        if !new.is_empty() {
            self.loader.submit(new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_scan_ignores_existing_items_and_waits_for_stable_photos() {
        let dir = std::env::temp_dir().join(format!("lumaisle-watch-{}-{:?}", std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let old = dir.join("old.JPG");
        let new = dir.join("shot.PNG");
        fs::write(&old, b"old").unwrap();
        let mut scanner = Scanner::default();
        assert!(scanner.scan(&dir).unwrap().is_empty());
        fs::write(&old, b"overwritten").unwrap();
        fs::write(dir.join("notes.txt"), b"text").unwrap();
        fs::write(dir.join("empty.jpg"), []).unwrap();
        fs::create_dir(dir.join("folder.png")).unwrap();
        fs::write(&new, b"partial").unwrap();
        assert!(scanner.scan(&dir).unwrap().is_empty());
        fs::write(&new, b"completed").unwrap();
        assert!(scanner.scan(&dir).unwrap().is_empty());
        assert_eq!(scanner.scan(&dir).unwrap(), vec![new]);
        assert!(scanner.scan(&dir).unwrap().is_empty());
        assert!(supported(Path::new("img.NEF")));
        fs::remove_dir_all(dir).unwrap();
    }
}

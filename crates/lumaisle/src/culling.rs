//! Local, non-destructive culling. Group on thumbnails and inspect faces on
//! the original work previews in a single cancellable background pass.

use std::collections::BTreeSet;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use crate::gui::{App, FilmFilter, Photo, ThumbPool};
use crate::preview::{PhotoId, PreviewFrame};
use crate::{theme, widgets};
mod faces;
use faces::Summary;

#[derive(Debug)]
struct Quality {
    brightness: f32,
    detail: f32,
    clipped: f32,
}

impl Quality {
    fn warning(&self) -> Option<&'static str> {
        if self.brightness < 0.12 {
            Some("偏暗")
        } else if self.brightness > 0.9 {
            Some("偏亮")
        } else if self.clipped > 0.45 {
            Some("明暗溢出")
        } else if self.detail < 2.0 {
            Some("细节较少")
        } else {
            None
        }
    }

    fn score(&self) -> f32 {
        // Exposure only breaks near ties in sharpness. Never promote a flagged shot.
        self.detail.ln_1p() - (self.brightness - 0.5).abs() * 0.6 - self.clipped
    }
}

struct Signature {
    aspect: f32,
    edges: u64,
    colors: [u8; 8 * 8 * 3],
}

impl Signature {
    fn similar(&self, other: &Self) -> bool {
        if (self.aspect / other.aspect - 1.0).abs() > 0.03
            || (self.edges ^ other.edges).count_ones() > 9
        {
            return false;
        }
        // Reject distinct compositions or colours even when coarse edges agree.
        let error: u32 = self.colors.iter().zip(other.colors).map(|(a, b)| a.abs_diff(b) as u32).sum();
        error < self.colors.len() as u32 * 14
    }
}

fn luminance(p: Color32) -> u32 {
    (54 * p.r() as u32 + 183 * p.g() as u32 + 19 * p.b() as u32) >> 8
}

fn measure(frame: &PreviewFrame) -> Option<(Quality, Signature)> {
    let (w, h) = (frame.width, frame.height);
    if w < 8 || h < 8 || w.checked_mul(h)? != frame.pixels.len() {
        return None;
    }
    let mut bins = [[0u32; 4]; 64];
    let mut total = 0;
    let mut clipped = 0;
    let mut detail = 0;
    for (i, &p) in frame.pixels.iter().enumerate() {
        let (x, y) = (i % w, i / w);
        let light = luminance(p);
        total += light;
        clipped += u32::from(!(4..=251).contains(&light));
        if x > 0 && y > 0 && x + 1 < w && y + 1 < h {
            let neighbors = [i - 1, i + 1, i - w, i + w].map(|j| luminance(frame.pixels[j]));
            detail += (4 * light).abs_diff(neighbors.into_iter().sum()).min(255);
        }
        let b = &mut bins[(y * 8 / h) * 8 + x * 8 / w];
        b[0] += p.r() as u32;
        b[1] += p.g() as u32;
        b[2] += p.b() as u32;
        b[3] += 1;
    }
    let mut signature = Signature { aspect: w as f32 / h as f32, edges: 0, colors: [0; 192] };
    let mut previous = 0;
    for (i, [r, g, b, n]) in bins.into_iter().enumerate() {
        let rgb = [r, g, b].map(|v| (v / n) as u8);
        signature.colors[3 * i..3 * i + 3].copy_from_slice(&rgb);
        let light = luminance(Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
        if i % 8 != 0 && light > previous + 3 {
            signature.edges |= 1u64 << i;
        }
        previous = light;
    }
    let count = frame.pixels.len() as f32;
    let quality = Quality {
        brightness: total as f32 / (255.0 * count),
        detail: detail as f32 / ((w - 2) * (h - 2)) as f32,
        clipped: clipped as f32 / count,
    };
    Some((quality, signature))
}

struct Shot {
    index: usize,
    id: PhotoId,
    quality: Quality,
    faces: Option<Summary>,
    group: usize,
    recommended: bool,
}

impl Shot {
    fn warning(&self) -> Option<&'static str> {
        if self.faces.is_some_and(|f| f.closed > 0) { return Some("疑似闭眼"); }
        if self.faces.is_some_and(|f| f.soft > 0) { return Some("脸部偏软"); }
        self.quality.warning()
    }

    fn score(&self) -> f32 {
        self.quality.score() + self.faces.map_or(0., Summary::bonus)
    }

    fn face_label(&self) -> String {
        match self.faces {
            None => "仅画面分析".into(),
            Some(s) if s.detected == 0 => "未检出人脸".into(),
            Some(s) => format!("睁眼 {}/{}  ·  微笑 {}",s.open,s.detected,s.smiles),
        }
    }
}

struct FaceScan {
    rx: mpsc::Receiver<(usize, PhotoId, Result<Summary, String>)>,
    total: usize,
    done: usize,
}

struct Group {
    sample: Signature,
    members: Vec<usize>,
}

#[derive(Default)]
pub(crate) struct Review {
    pending: Vec<(usize, PhotoId)>,
    shots: Vec<Shot>,
    groups: Vec<Group>,
    tabs: [Vec<usize>; 4],
    skipped: usize,
    tab: usize,
    checked: BTreeSet<PhotoId>,
    stars: u8,
    scan: Option<FaceScan>,
    scan_notice: Option<String>,
}

impl Review {
    pub(crate) fn new(photos: &[Photo], visible: &[usize]) -> Self {
        let pending = visible.iter().rev().map(|&i| (i, photos[i].id)).collect();
        Self { pending, ..Self::default() }
    }

    fn add(&mut self, index: usize, id: PhotoId, (quality, sample): (Quality, Signature)) {
        let group = self.groups.iter().position(|g| g.sample.similar(&sample)).unwrap_or_else(|| {
            self.groups.push(Group { sample, members: Vec::new() });
            self.groups.len() - 1
        });
        self.groups[group].members.push(self.shots.len());
        self.shots.push(Shot { index, id, quality, faces: None, group, recommended: false });
    }

    // Budget thumbnail work across frames. No source files are re-opened or cloned.
    fn advance(&mut self, photos: &[Photo]) {
        let start = Instant::now();
        while let Some((index, id)) = self.pending.pop() {
            let measured = photos.get(index).filter(|p| p.id == id)
                .and_then(|p| p.thumbnail.as_ref()).and_then(measure);
            if let Some(data) = measured {
                self.add(index, id, data);
            } else {
                self.skipped += 1;
            }
            if start.elapsed() >= Duration::from_millis(2) {
                break;
            }
        }
        if self.pending.is_empty() {
            self.finish();
            self.start_scan(photos);
        }
    }

    pub(crate) fn busy(&self) -> bool {
        !self.pending.is_empty() || self.scan.is_some()
    }

    fn start_scan(&mut self, photos: &[Photo]) {
        if self.shots.is_empty() { return; }
        let (Some(detector), Some(mesh)) = (lumacore::face::default_model(), lumacore::facemesh::default_model()) else {
            self.scan_notice = Some("缺少人脸模型，仅按画质推荐".into());
            return;
        };
        let work: Vec<_> = self.shots.iter().enumerate().filter_map(|(i,shot)| {
            let p = photos.get(shot.index).filter(|p| p.id == shot.id)?;
            let original = (p.source_dims.0 > p.base.w && p.source_dims.0.saturating_mul(p.source_dims.1) <= 60_000_000
                && p.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg")))
                .then(|| p.path.clone());
            Some((i,p.id,Arc::downgrade(&p.base),original))
        }).collect();
        let total = work.len();
        if total == 0 { return; }
        let (tx,rx) = mpsc::sync_channel(4);
        // A dismissed review drops its receiver. No queued preview, source
        // image or ONNX output stays alive after the current shot completes.
        std::thread::spawn(move || {
            for (i,id,preview,original) in work {
                let Some(base) = preview.upgrade() else { break };
                let result = faces::assess(&base,&detector,&mesh,original.as_deref());
                let failed = result.is_err();
                if tx.send((i,id,result)).is_err() || failed { break; }
            }
        });
        self.scan = Some(FaceScan {rx,total,done:0});
    }

    fn poll_scan(&mut self) -> bool {
        let Some(scan) = &mut self.scan else { return false };
        while scan.done < scan.total {
            match scan.rx.try_recv() {
                Ok((i,id,Ok(summary))) => {
                    if let Some(shot) = self.shots.get_mut(i).filter(|s| s.id == id) {
                        shot.faces = Some(summary);
                    }
                    scan.done += 1;
                }
                Ok((_,_,Err(error))) => {
                    self.scan_notice = Some(format!("人脸分析失败，已按画质推荐。{error}"));
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scan_notice = Some("人脸分析已中断，已按画质推荐".into());
                    break;
                }
            }
        }
        self.scan = None;
        if self.scan_notice.is_some() {
            for shot in &mut self.shots { shot.faces = None; }
        }
        self.finish();
        true
    }

    fn finish(&mut self) {
        for tab in &mut self.tabs { tab.clear(); }
        for shot in &mut self.shots { shot.recommended = false; }
        for group in &self.groups {
            let best = group.members.iter().copied().filter(|&i| self.shots[i].warning().is_none())
                .max_by(|&a, &b| self.shots[a].score().total_cmp(&self.shots[b].score())
                    .then(b.cmp(&a)));
            if let Some(i) = best {
                self.shots[i].recommended = true;
                self.tabs[0].push(i);
            }
            if group.members.len() > 1 {
                self.tabs[2].extend_from_slice(&group.members);
            }
            for &i in &group.members {
                if self.shots[i].warning().is_some() || self.shots[i].faces.is_some_and(|s| s.uncertain() > 0) {
                    self.tabs[1].push(i);
                }
                self.tabs[3].push(i);
            }
        }
        if self.tab == 0 && self.tabs[0].is_empty() {
            self.tab = 1;
        }
    }
}

const CARD_H: f32 = 164.0;
const COLS: usize = 4;

impl Review {
    fn gallery(&mut self, ui: &mut egui::Ui, photos: &[Photo], pool: &mut ThumbPool) {
        let pal = theme::current(ui.ctx());
        let labels = ["推荐", "需复核", "相似", "全部"];
        let titles: [String; 4] = std::array::from_fn(|i| format!("{}  {}", labels[i], self.tabs[i].len()));
        widgets::segmented_tabs(ui, &titles.each_ref().map(String::as_str), &mut self.tab);
        let list = &self.tabs[self.tab];
        ui.horizontal(|ui| {
            let hint = [
                "每组最多推荐一张，兼顾睁眼、清晰度和曝光。",
                "检查疑似闭眼、难辨人脸、清晰度和曝光。",
                "相似的照片按组号排列，每组最多推荐一张。",
                "按相似组排列，点击照片勾选或取消，切换分类会保留勾选。",
            ][self.tab];
            ui.label(RichText::new(hint).size(11.5).color(pal.text_secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("清空勾选").clicked() {
                    self.checked.clear();
                }
                if ui.add_enabled(!list.is_empty(), egui::Button::new("仅选此栏")).clicked() {
                    self.checked = list.iter().map(|&i| self.shots[i].id).collect();
                }
            });
        });
        if list.is_empty() {
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), CARD_H),
                egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| ui.label(["没有合适的推荐照片", "没有需复核的照片", "没有发现相似照片", "没有可分析的缩略图"][self.tab]));
            return;
        }
        let height = (ui.ctx().screen_rect().height() - 282.0).clamp(CARD_H, CARD_H * 3.0 + 2.0 * theme::GAP);
        egui::ScrollArea::vertical().id_salt(("cull-list", self.tab)).max_height(height)
            .show_rows(ui, CARD_H, list.len().div_ceil(COLS), |ui, rows| {
                let w = (ui.available_width() - (COLS - 1) as f32 * theme::GAP - 6.0) / COLS as f32;
                for row in rows {
                    ui.horizontal(|ui| {
                        for &i in list.iter().skip(row * COLS).take(COLS) {
                            let shot = &self.shots[i];
                            let Some(photo) = photos.get(shot.index).filter(|p| p.id == shot.id) else {continue};
                            let (rect, click) = ui.allocate_exact_size(Vec2::new(w, CARD_H), Sense::click());
                            if click.clicked() && !self.checked.remove(&photo.id) {
                                self.checked.insert(photo.id);
                            }
                            let selected = self.checked.contains(&photo.id);
                            let p = ui.painter_at(rect.shrink(0.5));
                            let bg = if selected {pal.accent_glass} else if click.hovered() {pal.glass_card_hover} else {pal.glass_well_bg};
                            p.rect_filled(rect, theme::RADIUS, bg);
                            if let Some(texture) = App::thumbnail_texture(ui.ctx(), pool, photo) {
                                let src = texture.size_vec2();
                                let size = src * ((w - 10.0) / src.x).min(96.0 / src.y);
                                let center = rect.center_top() + Vec2::new(0.0, 53.0);
                                let bounds = Rect::from_center_size(center, size);
                                egui::Image::from_texture((texture.id(), size)).corner_radius(theme::INNER_RADIUS)
                                    .paint_at(ui, bounds);
                                if let Some(f) = &shot.faces {
                                    for &[x,y,w,h] in f.blink_boxes.iter().take(f.closed) {
                                        let area = Rect::from_min_size(bounds.min+size*Vec2::new(x,y),size*Vec2::new(w,h));
                                        p.rect_stroke(area.expand(1.), 2.0_f32, Stroke::new(1.0_f32, pal.status_warn), StrokeKind::Outside);
                                    }
                                }
                            }
                            if selected {
                                p.rect_stroke(rect, theme::RADIUS, Stroke::new(1.5_f32, pal.accent_border), StrokeKind::Inside);
                            }
                            let check = rect.left_top() + Vec2::splat(14.0);
                            p.circle_filled(check, 8.0, if selected {pal.accent} else {Color32::from_black_alpha(100)});
                            p.circle_stroke(check, 8.0, Stroke::new(1.0_f32, Color32::WHITE));
                            if selected {
                                let points = [(-4.0, 0.0), (-1.0, 3.0), (4.0, -3.0)];
                                p.add(egui::Shape::line(points.map(|(x,y)| check + Vec2::new(x,y)).to_vec(), Stroke::new(1.6_f32, Color32::WHITE)));
                            }
                            let name = photo.path.file_name().unwrap_or_default().to_string_lossy();
                            let caption: String = name.chars().take(12).collect();
                            let label = if name.len() == caption.len() {caption} else {format!("{caption}…")};
                            let center = rect.center_bottom();
                            p.text(center - Vec2::new(0.0, 50.0), Align2::CENTER_CENTER, label, FontId::proportional(11.5), pal.text_primary);
                            let (mut state, color) = if let Some(warn) = shot.warning() {
                                (warn.to_owned(), pal.status_warn)
                            } else if shot.faces.is_some_and(|f| f.uncertain()>0) {
                                (if shot.recommended {"推荐 · 待确认"} else {"人脸待确认"}.to_owned(), pal.status_warn)
                            } else if shot.recommended {
                                ("推荐".to_owned(), pal.accent_hover)
                            } else {
                                ("候选".to_owned(), pal.text_muted)
                            };
                            if self.groups[shot.group].members.len() > 1 {
                                state = format!("组 {}  ·  {state}", shot.group + 1);
                            }
                            if photo.rating > 0 {
                                state.push_str(&format!("  ·  {} 星", photo.rating));
                            }
                            p.text(center - Vec2::new(0.0, 31.0), Align2::CENTER_CENTER, state, FontId::proportional(10.5), color);
                            let progress = self.scan.is_some() && shot.faces.is_none();
                            let eyes = if progress { "待分析".into() } else { shot.face_label() };
                            p.text(center - Vec2::new(0.,13.), Align2::CENTER_CENTER, eyes, FontId::proportional(10.5), pal.text_secondary);
                            let mut tip = format!("{}\n亮度 {:.0}%   边缘强度 {:.1}", photo.path.display(), shot.quality.brightness * 100.0, shot.quality.detail);
                            if let Some(f) = shot.faces.filter(|s| s.detected>0) {
                                tip.push_str(&format!("\n人脸 {}   睁眼 {}   疑似闭眼 {}   待确认 {}\n微笑 {}   脸部偏软 {}",f.detected,f.open,f.closed,f.uncertain(),f.smiles,f.soft));
                                tip.push_str("\n小脸、侧脸、眯眼或遮挡会影响判断，请查看原图。");
                            }
                            click.on_hover_text(tip);
                        }
                    });
                }
            });
    }
}

impl App {
    pub(crate) fn culling_dialog(&mut self, ctx: &egui::Context) -> Option<usize> {
        let mut review = self.culling.take()?;
        let mut cancel = false;
        let mut apply = false;
        let pal = theme::current(ctx);
        if !review.pending.is_empty() {
            review.advance(&self.photos);
        }
        if review.poll_scan() && self.live.is_some() && self.auto_screenshot.is_some() {
            for shot in &review.shots {
                if let Some(f) = shot.faces {
                    self.note(format!("挑片 #{} 人脸 {} 睁眼 {} 疑似闭眼 {} 待确认 {} 微笑 {} 偏软 {} 推荐 {}",
                        shot.index+1,f.detected,f.open,f.closed,f.uncertain(),f.smiles,f.soft,shot.recommended));
                }
            }
        }
        let modal = egui::Modal::new(egui::Id::new("local-culling"))
            .frame(egui::Frame::window(&ctx.style()).inner_margin(16))
            .show(ctx, |ui| {
                ui.set_width(672.0);
                ui.spacing_mut().item_spacing = Vec2::splat(theme::GAP);
                ui.spacing_mut().interact_size.y = theme::CONTROL_H;
                ui.horizontal(|ui| {
                    ui.heading("辅助挑片");
                    ui.label(RichText::new("本地分析 · 每张最多 8 人 · 结果请复核").size(11.5).color(pal.text_muted));
                    if review.skipped > 0 {
                        ui.colored_label(pal.status_warn, format!("跳过 {} 张缺失或过小的缩略图", review.skipped));
                    }
                });
                if !review.pending.is_empty() {
                    let done = review.shots.len() + review.skipped;
                    let total = done + review.pending.len();
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).text(format!("分析中  {done} / {total}")));
                    cancel = ui.button("取消").clicked();
                    ctx.request_repaint();
                    return;
                }
                if let Some(scan) = &review.scan {
                    let (done,total) = (scan.done,scan.total);
                    ui.horizontal(|ui| {
                        ui.add(egui::ProgressBar::new(done as f32 / total as f32)
                            .desired_width(480.).text(format!("分析人脸  {done} / {total}  ·  完成后更新推荐，保留勾选")));
                        if ui.button("仅用画质").clicked() {
                            review.scan = None;
                            for shot in &mut review.shots { shot.faces = None; }
                            review.scan_notice = Some("已停止人脸分析，仅按画质推荐".into());
                        }
                    });
                    ctx.request_repaint_after(Duration::from_millis(80));
                } else if let Some(text) = &review.scan_notice {
                    ui.add(egui::Label::new(RichText::new(text).color(pal.status_warn)).truncate()).on_hover_text(text);
                }
                review.gallery(ui, &self.photos, &mut self.thumb_pool);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("未评分照片");
                    let rating = |n: u8| if n == 0 {"保持原样".to_owned()} else {format!("设为 {n} 星")};
                    egui::ComboBox::from_id_salt("cull-stars").selected_text(rating(review.stars)).width(102.0)
                        .show_ui(ui, |ui| {
                            for n in 0..=5 {
                                ui.selectable_value(&mut review.stars, n, rating(n));
                            }
                        });
                    let tip = if review.stars > 0 && self.film_filter == FilmFilter::Unrated {
                        "评分后将显示全部图片"
                    } else {
                        "保留已有评分，不删除照片"
                    };
                    ui.label(RichText::new(tip).size(11.5).color(pal.text_muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let text = format!("仅选勾选项  ({})", review.checked.len());
                        apply = ui.add_enabled(!review.checked.is_empty(),
                            egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(pal.accent))
                            .on_hover_text("替换选片栏的当前选择，包括隐藏的已选项").clicked();
                        cancel = ui.button("取消").clicked();
                    });
                });
            });
        if cancel || modal.should_close() {
            return None;
        }
        if !apply {
            self.culling = Some(review);
            return None;
        }
        self.commit_culling(review.checked, review.stars)
    }

    pub(crate) fn commit_culling(&mut self, checked: BTreeSet<PhotoId>, stars: u8) -> Option<usize> {
        // Resolve stable IDs once at commit time. Never apply a stale index to a different photo.
        let mut first = None;
        let mut rated = 0;
        let mut selected = BTreeSet::new();
        for (i, photo) in self.photos.iter_mut().enumerate() {
            if checked.contains(&photo.id) {
                selected.insert(photo.id);
                first.get_or_insert(i);
                if photo.rating == 0 && stars > 0 {
                    photo.rating = stars.min(5);
                    rated += 1;
                }
            }
        }
        if selected.is_empty() {
            self.status = "所选照片已移除，未更改选择".into();
            return None;
        }
        self.selected = selected;
        if rated > 0 {
            self.mark_autosave_dirty();
            if self.film_filter == FilmFilter::Unrated {
                self.set_film_filter(FilmFilter::All);
            }
        }
        self.status = format!("已选中 {} 张，新增评分 {rated} 张", self.selected.len());
        first
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(f: impl Fn(usize, usize) -> Color32) -> PreviewFrame {
        PreviewFrame {
            width: 64,
            height: 48,
            pixels: (0..64 * 48).map(|i| f(i % 64, i / 64)).collect(),
        }
    }

    #[test]
    fn local_review_flags_extremes_and_low_detail_without_recommending_them() {
        let mut review = Review::default();
        for (i, (value, warning)) in [(8, "偏暗"), (245, "偏亮"), (128, "细节较少")].into_iter().enumerate() {
            let data = measure(&frame(|_, _| Color32::from_gray(value))).unwrap();
            assert_eq!(data.0.warning(), Some(warning));
            review.add(i, PhotoId(i as u64), data);
        }
        review.finish();
        assert!(review.tabs[0].is_empty());
        assert_eq!(review.tabs[1], [0, 1, 2]);
        assert!(review.tabs[2].is_empty());
        assert_eq!(review.tab, 1);
    }

    #[test]
    fn local_review_groups_similar_frames_and_keeps_the_sharper_one() {
        let mut review = Review::default();
        for (i, (contrast, red)) in [(20, 0), (44, 0), (44, 0), (44, 76)].into_iter().enumerate() {
            let data = measure(&frame(|x, y| {
                let v = if (x / 2 + y / 2) % 2 == 0 {128 + contrast} else {128 - contrast};
                Color32::from_rgb(v + red, v, v)
            })).unwrap();
            review.add(i, PhotoId(i as u64), data);
        }
        review.finish();
        assert_eq!(review.tabs[0], [1, 3]);
        assert_eq!(review.tabs[2], [0, 1, 2]);
        assert_eq!(review.tabs[3].len(), 4);
        assert!(review.checked.is_empty());
    }

    #[test]
    fn completed_face_scan_reranks_a_group_without_replacing_manual_checks() {
        let mut review = Review::default();
        for i in 0..4 {
            let sample=frame(|x,y|Color32::from_gray(if (x/2+y/2)%2==0 {164}else{92}));
            review.add(i,PhotoId(i as u64),measure(&sample).unwrap());
        }
        review.finish();
        assert_eq!(review.tabs[0],[0]);
        review.tab=2;
        review.checked.insert(PhotoId(0));
        let (tx,rx)=mpsc::channel();
        review.scan=Some(FaceScan{rx,total:4,done:0});
        let base=Summary{detected:2,open:2,sharpness:Some(0.055),..Default::default()};
        for (i,summary) in [
            Summary{open:1,closed:1,..base},base,Summary{smiles:2,..base},Summary{soft:1,..base},
        ].into_iter().enumerate(){
            tx.send((i,PhotoId(i as u64),Ok(summary))).unwrap();
            assert_eq!(review.poll_scan(),i==3);
        }
        assert_eq!(review.tabs[0],[2]);
        assert_eq!(review.tabs[1],[0,3]);
        assert_eq!(review.tabs[2],[0,1,2,3]);
        assert_eq!(review.tab,2);
        assert_eq!(review.checked,[PhotoId(0)].into());
        assert!(!review.busy());
    }

    #[test]
    fn incomplete_face_pass_falls_back_to_quality_without_partial_decisions() {
        let mut review=Review::default();
        for i in 0..2 {
            let sample=frame(|x,y|Color32::from_gray(if (x/2+y/2)%2==0 {164}else{92}));
            review.add(i,PhotoId(i as u64),measure(&sample).unwrap());
        }
        let (tx,rx)=mpsc::channel();
        review.scan=Some(FaceScan{rx,total:2,done:0});
        tx.send((0,PhotoId(0),Ok(Summary{detected:1,closed:1,..Default::default()}))).unwrap();
        drop(tx);
        assert!(review.poll_scan());
        assert_eq!(review.tabs[0],[0]);
        assert!(review.scan_notice.is_some());
        assert!(review.shots.iter().all(|s|s.faces.is_none()));
    }

    #[test]
    fn local_review_skips_tiny_or_incomplete_thumbnails() {
        let mut data = frame(|_, _| Color32::WHITE);
        data.pixels.pop();
        assert!(measure(&data).is_none());
        data.height = 1;
        data.pixels.truncate(data.width);
        assert!(measure(&data).is_none());
    }
}

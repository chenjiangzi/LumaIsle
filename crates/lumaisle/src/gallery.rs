//! A browsing session previews every recipe on the same pre-selection edit.
//! Manual changes, undo or a source change end that session.
use crate::{gui::App, preview::PhotoId};
use eframe::egui;
use lumacore::{params::Params, presets::Preset};
use std::path::{Path, PathBuf};

struct Baseline {
    id: PhotoId,
    src: u64,
    generation: u64,
    params: Params,
}
pub(crate) struct Gallery {
    group: String,
    query: String,
    pub amount: u8,
    base: Option<Baseline>,
    marks: Vec<String>,
    recent: Vec<String>,
    path: Option<PathBuf>,
}
impl Gallery {
    pub fn load(path: Option<&Path>) -> Self {
        let path = path.map(|p| p.with_file_name("gallery.json"));
        let data = path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .unwrap_or_default();
        let keys = |key: &str| serde_json::from_value(data[key].clone()).unwrap_or_default();
        Self {
            group: "全部".into(),
            query: String::new(),
            amount: 100,
            base: None,
            marks: keys("stars"),
            recent: keys("recent"),
            path,
        }
    }
    fn save(&self) -> Result<(), String> {
        if let Some(p) = &self.path {
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            crate::export::write_atomic(
                p,
                serde_json::json!({"stars":self.marks,"recent":self.recent})
                    .to_string()
                    .as_bytes(),
            )?;
        }
        Ok(())
    }
    pub fn visible(&self, items: &[Preset]) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        let mut indices: Vec<_> = items
            .iter()
            .enumerate()
            .filter_map(|(idx, p)| {
                let ok = match self.group.as_str() {
                    "全部" => true,
                    "收藏" => self.marks.contains(&p.id),
                    "最近" => self.recent.contains(&p.id),
                    g => p.group() == g,
                };
                (ok && (q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.id.to_lowercase().contains(&q)))
                .then_some(idx)
            })
            .collect();
        if self.group == "最近" {
            indices.sort_by_key(|&i| self.recent.iter().position(|r| *r == items[i].id));
        }
        indices
    }
}
impl App {
    pub(crate) fn gallery_current(&self) -> Option<&str> {
        self.gallery
            .base
            .as_ref()
            .filter(|b| {
                self.photo().is_some_and(|p| {
                    (p.id, p.source_rev, p.recipe_gen) == (b.id, b.src, b.generation)
                })
            })
            .and(self.active_portrait_preset.as_deref())
    }
    pub(crate) fn gallery_params(&self, preset: &Preset, amount: u8) -> Result<Params, String> {
        let p = self.photo().ok_or("请先打开一张照片")?;
        let mut params = if self.gallery_current().is_some() {
            self.gallery.base.as_ref().unwrap().params.clone()
        } else {
            p.params.clone()
        };
        params.apply_preset_amount(preset, amount as f32)?;
        Ok(params)
    }
    pub(crate) fn gallery_apply(&mut self, idx: usize) {
        let preset = &self.catalog.presets[idx];
        let params = match self.gallery_params(preset, self.gallery.amount) {
            Ok(p) => p,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let id = preset.id.clone();
        let name = preset.name.clone();
        let continuing = self.gallery_current().is_some();
        let photo = &mut self.photos[self.current];
        if !continuing {
            self.gallery.base = Some(Baseline {
                id: photo.id,
                src: photo.source_rev,
                generation: photo.recipe_gen,
                params: photo.params.clone(),
            });
        }
        self.clear_hover_preview();
        if self.photos[self.current].params != params {
            self.edit_current(&name, false, |photo| photo.params = params);
        }
        self.gallery.base.as_mut().unwrap().generation = self.photos[self.current].recipe_gen;
        self.active_portrait_preset = Some(id.clone());
        self.gallery.recent.retain(|s| *s != id);
        self.gallery.recent.insert(0, id);
        self.gallery.recent.truncate(16);
        self.status = format!("已应用「{name}」 · {}%", self.gallery.amount);
        if let Err(e) = self.gallery.save() {
            self.status = format!("预设已应用，最近记录写入失败 · {e}");
        }
    }
    pub(crate) fn gallery_controls(&mut self, ui: &mut egui::Ui) -> Vec<usize> {
        let current = self.gallery_current().map(str::to_owned);
        let mut groups = vec!["全部", "收藏", "最近"];
        for item in &self.catalog.presets {
            if !groups.contains(&item.group()) {
                groups.push(item.group());
            }
        }
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("preset-family")
                .width(91.)
                .selected_text(&self.gallery.group)
                .show_ui(ui, |ui| {
                    for group in groups {
                        ui.selectable_value(&mut self.gallery.group, group.to_string(), group);
                    }
                });
            ui.add(
                egui::TextEdit::singleline(&mut self.gallery.query)
                    .hint_text("搜索风格")
                    .desired_width(ui.available_width()),
            );
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 109.).max(50.);
            ui.label("强度");
            let r = ui.add(egui::Slider::new(&mut self.gallery.amount, 0..=100).suffix("%"));
            if r.drag_stopped() || r.changed() && !r.dragged() {
                self.preset_thumbs_for = None;
                if let Some(i) = self
                    .catalog
                    .presets
                    .iter()
                    .position(|s| current.as_ref() == Some(&s.id))
                {
                    self.gallery_apply(i);
                }
            }
            if let Some(id) = current {
                let star = self.gallery.marks.contains(&id);
                if ui
                    .small_button(if star { "★" } else { "☆" })
                    .on_hover_text("收藏或取消收藏当前风格")
                    .clicked()
                {
                    if star {
                        self.gallery.marks.retain(|k| *k != id);
                    } else {
                        self.gallery.marks.push(id);
                    }
                    if let Err(e) = self.gallery.save() {
                        self.status = e;
                    }
                }
            }
        });
        let v = self.gallery.visible(&self.catalog.presets);
        if v.is_empty() {
            ui.weak("没有匹配项，可切回全部或清空搜索。");
        }
        v
    }
}

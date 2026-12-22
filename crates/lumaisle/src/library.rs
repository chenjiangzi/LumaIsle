//! Local smart collections. Persist predicates only, never file inventories.
use crate::gui::{App, Photo};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Filter {
    terms: String,
    camera: String,
    lens: String,
    extension: String,
    min_iso: u32,
    max_iso: u32,
    stars: u8,
    best: bool,
    edited: bool,
    reject_hidden: bool,
    group: usize,
    raw: bool,
    copies: bool,
    geotagged: bool,
    comments: bool,
}
fn contains(haystack: &str, needle: &str) -> bool {
    needle.trim().is_empty()
        || haystack
            .to_lowercase()
            .contains(&needle.trim().to_lowercase())
}
impl Filter {
    pub(crate) fn active(&self) -> bool {
        *self != Self::default()
    }
    pub(crate) fn accepts(&self, p: &Photo) -> bool {
        if !self.active() {
            return true;
        }
        if self.geotagged && p.metadata.coordinates.is_none()
            || self.comments && p.metadata.customer_note.is_empty()
            || (self.raw && !p.is_raw)
            || (self.copies && p.variant == 0)
            || p.rating < self.stars
            || (self.edited && !p.is_edited())
            || (self.reject_hidden && p.metadata.rejected)
            || (self.best && !p.framepick.as_ref().is_some_and(|x| x.best))
            || (self.group > 0 && !p.framepick.as_ref().is_some_and(|x| x.group == self.group))
        {
            return false;
        }
        let format = self.extension.trim().trim_start_matches('.');
        if !format.is_empty()
            && !p
                .path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(format))
        {
            return false;
        }
        let ex = p.shooting();
        if self.min_iso > 0 && !ex.iso.is_some_and(|n| n >= self.min_iso)
            || self.max_iso > 0 && !ex.iso.is_some_and(|n| n <= self.max_iso)
        {
            return false;
        }
        if !contains(ex.camera.as_deref().unwrap_or_default(), &self.camera)
            || !contains(ex.lens.as_deref().unwrap_or_default(), &self.lens)
        {
            return false;
        }
        let m = &p.metadata;
        self.terms.split_whitespace().all(|term| {
            let file = p.path.file_name().unwrap_or_default().to_string_lossy();
            [
                &*file,
                &m.title,
                &m.creator,
                &m.copyright,
                &m.city,
                &m.description,
                &m.country,
                &m.job,
                &m.client,
                &m.customer_note,
                &m.captured,
                ex.date.as_deref().unwrap_or_default(),
            ]
            .into_iter()
            .any(|s| contains(s, term))
                || m.keywords
                    .iter()
                    .chain(&m.hierarchical)
                    .chain(&m.collection)
                    .any(|s| contains(s, term))
                || p.framepick
                    .as_ref()
                    .and_then(|v| v.ai.as_ref())
                    .is_some_and(|a| contains(&a.category, term) || contains(&a.scene, term))
        })
    }
}

#[derive(Default)]
pub(crate) struct Library {
    pub active: Filter,
    pub draft: Filter,
    saved: Option<BTreeMap<String, Filter>>,
    name: String,
    message: String,
}

fn store_path() -> Option<std::path::PathBuf> {
    crate::user_presets::default_path().map(|v| v.with_file_name("smart-collections.json"))
}
fn load() -> Result<BTreeMap<String, Filter>, String> {
    let path = store_path().ok_or("未找到用户配置目录")?;
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e.to_string()),
        Ok(v) => {
            serde_json::from_slice(&v).map_err(|e| format!("收藏文件无法解析，原文件已保留。{e}"))
        }
    }
}

impl App {
    pub(crate) fn library_panel(&mut self, ui: &mut egui::Ui) {
        let mut update = false;
        let tab = &mut self.library;
        if tab.saved.is_none() {
            match load() {
                Ok(data) => tab.saved = Some(data),
                Err(e) => {
                    tab.saved = Some(Default::default());
                    tab.message = e;
                }
            }
        }
        let saved = tab.saved.as_ref().unwrap();
        ui.strong("智能收藏");
        ui.weak("按已导入照片筛选，保留各自的编辑。与底片栏的星级和色标筛选叠加。");
        if !saved.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (key, filter) in saved {
                    if ui.selectable_label(*filter == tab.active, key).clicked() {
                        tab.draft = filter.clone();
                        tab.name = key.to_owned();
                        update = true;
                    }
                }
            });
        }
        let filter = &mut tab.draft;
        ui.add(
            egui::TextEdit::singleline(&mut filter.terms)
                .hint_text(
                    "文件名、标题、关键词、收藏集、城市、拍摄日期或拾帧场景，空格连接多个条件",
                )
                .desired_width(f32::INFINITY),
        );
        ui.add_space(4.);
        let field=|ui:&mut egui::Ui,label:&str|{
            ui.add_sized([74.,24.],egui::Label::new(label).halign(egui::Align::Min));
        };
        let size=[(ui.available_width()*0.5-100.).max(96.),25.];
        ui.columns(2,|cols|{
            cols[0].horizontal(|ui|{
                field(ui,"相机");
                ui.add_sized(size,egui::TextEdit::singleline(&mut filter.camera).hint_text("机身型号"));
            });
            cols[1].horizontal(|ui|{
                field(ui,"镜头");
                ui.add_sized(size,egui::TextEdit::singleline(&mut filter.lens).hint_text("镜头名称"));
            });
        });
        ui.columns(2,|cols|{
            cols[0].horizontal(|ui|{
                field(ui,"扩展名");
                ui.add_sized(size,egui::TextEdit::singleline(&mut filter.extension).hint_text("例如 RW2"));
            });
            cols[1].horizontal(|ui|{
                field(ui,"拾帧组号");
                ui.add_sized(size,egui::DragValue::new(&mut filter.group).range(0..=999999));
            });
        });
        ui.columns(2,|cols|{
            cols[0].horizontal(|ui|{
                field(ui,"最低 ISO");
                ui.add_sized(size,egui::DragValue::new(&mut filter.min_iso).range(0..=10000000));
            });
            cols[1].horizontal(|ui|{
                field(ui,"最高 ISO");
                ui.add_sized(size,egui::DragValue::new(&mut filter.max_iso).range(0..=10000000));
            });
        });
        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut filter.best, "拾帧推荐");
            ui.checkbox(&mut filter.raw, "RAW");
            ui.checkbox(&mut filter.copies, "虚拟副本");
            ui.checkbox(&mut filter.edited, "已调色");
            ui.checkbox(&mut filter.geotagged, "含位置");
            ui.checkbox(&mut filter.comments, "客户有意见");
            ui.checkbox(&mut filter.reject_hidden, "隐藏拒选");
            ui.label("最低星级");
            ui.add(egui::DragValue::new(&mut filter.stars).range(0..=5));
        });
        let mut tree = BTreeMap::<String, usize>::new();
        for p in &self.photos {
            let mut keys = std::collections::BTreeSet::new();
            for word in p.metadata.hierarchical.iter().chain(&p.metadata.keywords) {
                let mut path = String::new();
                for piece in word
                    .split('|')
                    .take(12)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    if !path.is_empty() {
                        path.push('|');
                    }
                    path.push_str(piece);
                    keys.insert(path.clone());
                }
            }
            for k in keys {
                *tree.entry(k).or_default() += 1;
            }
        }
        if !tree.is_empty() {
            ui.collapsing("关键词树", |ui| {
                egui::ScrollArea::vertical()
                    .max_height(170.)
                    .show(ui, |ui| {
                        for (path, count) in &tree {
                            let depth = path.matches('|').count();
                            ui.horizontal(|ui| {
                                ui.add_space(depth as f32 * 14.);
                                if ui
                                    .selectable_label(
                                        filter.terms == *path,
                                        format!(
                                            "{}  ·  {}",
                                            path.rsplit('|').next().unwrap(),
                                            count
                                        ),
                                    )
                                    .on_hover_text(path)
                                    .clicked()
                                {
                                    filter.terms = path.clone();
                                }
                            });
                        }
                    });
            });
        }
        ui.weak(
            "数字 0 为不限。组号可能来自不同清单，筛选不会自动同步调色。保存的收藏只记录条件。",
        );
        let valid = filter.max_iso == 0 || filter.min_iso <= filter.max_iso;
        let count = self
            .photos
            .iter()
            .filter(|p| filter.accepts(p) && self.film_filter.matches(p.rating, p.color_tag))
            .count();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(valid, egui::Button::new(format!("筛选  ·  {count} 张")))
                .clicked()
            {
                update = true;
            }
            if ui.button("清空组合条件").clicked() {
                *filter = Filter::default();
                update = true;
            }
            if !valid {
                ui.label("最低 ISO 大于最高 ISO");
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut tab.name)
                    .hint_text("智能收藏名")
                    .char_limit(40)
                    .desired_width(155.),
            );
            let name = tab.name.trim();
            let exists = tab.saved.as_ref().is_some_and(|map| map.contains_key(name));
            let set = ui
                .add_enabled(
                    valid && !name.is_empty() && filter.active(),
                    egui::Button::new(if exists {
                        "更新此收藏"
                    } else {
                        "保存收藏"
                    }),
                )
                .clicked();
            let clear = ui
                .add_enabled(exists, egui::Button::new("移除此收藏"))
                .clicked();
            if set || clear {
                let result = load().and_then(|mut map| {
                    if set {
                        map.insert(name.into(), filter.clone());
                    } else {
                        map.remove(name);
                    }
                    let path = store_path().ok_or("未找到用户目录")?;
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    crate::export::write_atomic(
                        &path,
                        &serde_json::to_vec_pretty(&map).map_err(|e| e.to_string())?,
                    )?;
                    Ok(map)
                });
                match result {
                    Ok(map) => {
                        tab.saved = Some(map);
                        tab.message = "收藏条件已更新".into();
                    }
                    Err(e) => tab.message = e,
                }
            }
        });
        ui.label(&tab.message);
        if update {
            tab.active = filter.clone();
            self.show_filmstrip = true;
            self.reconcile_current_with_filter();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compound_filter_keeps_selection_and_respects_missing_fields() {
        let mut app = crate::gui::tests::app_with_two_photos();
        app.photos[1].capture.camera = Some("DC-S5".into());
        app.photos[1].capture.iso = Some(640);
        app.photos[1]
            .metadata
            .hierarchical
            .push("旅拍|广州|夏天".into());
        app.photos[1].rating = 3;
        app.selected.insert(app.photos[0].id);
        let filter = Filter {
            terms: "广州 夏天".into(),
            camera: "dc-s".into(),
            min_iso: 400,
            max_iso: 900,
            stars: 2,
            ..Default::default()
        };
        app.library.active = serde_json::from_slice(&serde_json::to_vec(&filter).unwrap()).unwrap();
        assert_eq!(app.visible_indices(), vec![1]);
        assert_eq!(app.hidden_selected_count(), 1);
        app.photos[1].capture.iso = None;
        assert!(app.visible_indices().is_empty());
        app.library.active = Filter::default();
        assert_eq!(app.visible_indices().len(), 2);
    }
}

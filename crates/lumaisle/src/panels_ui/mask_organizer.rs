//! Folders affect visibility, never the original stack order. Copies append
//! independent masks to each destination and do not replace existing layers.
use super::local_adjustments::layer_name;
use crate::gui::App;
use eframe::egui;
use lumacore::local::LocalLayer;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
struct Selection {
    marked: BTreeSet<usize>,
    folder: String,
}

fn organize(layers: &mut [LocalLayer], indices: &BTreeSet<usize>, new_folder: &str) {
    let new_folder = new_folder.trim();
    let hidden = !new_folder.is_empty()
        && layers
            .iter()
            .any(|l| l.folder == new_folder && l.folder_hidden);
    for i in indices {
        if let Some(layer) = layers.get_mut(*i) {
            layer.folder = new_folder.to_owned();
            layer.folder_hidden = hidden;
        }
    }
}

impl App {
    fn append_masks(&mut self, marked: &BTreeSet<usize>) -> usize {
        let Some(source) = self.photo() else { return 0 };
        let src = source.id;
        let mut copies: Vec<_> = marked
            .iter()
            .filter_map(|&i| source.params.local_layers.get(i).cloned())
            .collect();
        if copies.is_empty() {
            return 0;
        }
        for mask in &mut copies {
            mask.preview_depth = false;
            mask.preview_mask = false;
        }
        let mut changed = 0;
        for p in &mut self.photos {
            if p.id == src || !self.selected.contains(&p.id) {
                continue;
            }
            let before = p.snapshot("追加选定蒙版");
            for mut copy in copies.iter().cloned() {
                if !copy.folder.is_empty() {
                    if let Some(other) = p
                        .params
                        .local_layers
                        .iter()
                        .find(|l| l.folder == copy.folder)
                    {
                        copy.folder_hidden = other.folder_hidden;
                    }
                }
                p.params.local_layers.push(copy);
            }
            p.history.push(before);
            p.mark_recipe_dirty();
            changed += 1;
        }
        if changed > 0 {
            self.mark_autosave_dirty();
        }
        changed
    }

    pub(super) fn mask_organizer(
        &mut self,
        ui: &mut egui::Ui,
        selection: egui::Id,
        index: usize,
    ) -> bool {
        let Some(photo) = self.photo() else {
            return false;
        };
        let layers = &photo.params.local_layers;
        let id = selection.with(("organize", photo.recipe_gen));
        let n_dest = self.selected.iter().filter(|&&id| id != photo.id).count();
        let mut state = ui
            .ctx()
            .data(|d| d.get_temp::<Selection>(id))
            .unwrap_or_default();
        let mut go = None;
        let mut toggle = None;
        let mut move_to = None;
        let mut append = false;
        egui::CollapsingHeader::new(format!("蒙版管理  ·  {} 层", layers.len()))
            .id_salt(selection.with("organizer"))
            .default_open(false)
            .show(ui, |ui| {
                let mut tree = BTreeMap::<&str, Vec<usize>>::new();
                for (i, l) in layers.iter().enumerate() {
                    tree.entry(&l.folder).or_default().push(i);
                }
                egui::ScrollArea::vertical()
                    .id_salt("mask-folders")
                    .max_height(218.)
                    .show(ui, |ui| {
                        for (name, group) in tree {
                            let hidden = group.iter().any(|&i| layers[i].folder_hidden);
                            let all = group.iter().all(|i| state.marked.contains(i));
                            ui.horizontal(|ui| {
                                if ui.small_button(if all { "取消" } else { "全选" }).clicked()
                                {
                                    if all {
                                        state.marked.retain(|i| !group.contains(i));
                                    } else {
                                        state.marked.extend(group.iter().copied());
                                    }
                                }
                                if !name.is_empty()
                                    && ui
                                        .small_button(if hidden {
                                            "显示组"
                                        } else {
                                            "隐藏组"
                                        })
                                        .clicked()
                                {
                                    toggle = Some((name.to_owned(), !hidden))
                                }
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(if name.is_empty() {
                                            "未分组"
                                        } else {
                                            name
                                        })
                                        .strong(),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(name);
                            });
                            ui.indent(("folder", name), |ui| {
                                for &i in &group {
                                    ui.horizontal(|ui| {
                                        let l = &layers[i];
                                        let mut tick = state.marked.contains(&i);
                                        if ui.checkbox(&mut tick, "").changed() {
                                            if tick {
                                                state.marked.insert(i);
                                            } else {
                                                state.marked.remove(&i);
                                            }
                                        }
                                        let label = if l.name.trim().is_empty() {
                                            layer_name(l)
                                        } else {
                                            l.name.as_str()
                                        };
                                        let title = format!(
                                            "{} · {}{}",
                                            i + 1,
                                            label,
                                            if l.enabled { "" } else { "（关）" }
                                        );
                                        if ui
                                            .add(
                                                egui::Label::new(if index == i {
                                                    egui::RichText::new(&title).strong()
                                                } else {
                                                    egui::RichText::new(&title)
                                                })
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_text(&title)
                                            .clicked()
                                        {
                                            go = Some(i);
                                        }
                                    });
                                }
                            });
                        }
                    });
                ui.add(
                    egui::TextEdit::singleline(&mut state.folder)
                        .char_limit(36)
                        .hint_text("组名 · 可使用已有名称")
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !state.marked.is_empty() && !state.folder.trim().is_empty(),
                            egui::Button::new("移入组"),
                        )
                        .clicked()
                    {
                        move_to = Some(state.folder.clone())
                    }
                    if ui
                        .add_enabled(!state.marked.is_empty(), egui::Button::new("取消分组"))
                        .clicked()
                    {
                        move_to = Some(String::new())
                    }
                    if ui.small_button("清空勾选").clicked() {
                        state.marked.clear();
                    }
                });
                append = ui
                    .add_enabled(
                        !state.marked.is_empty() && n_dest > 0,
                        egui::Button::new(format!(
                            "追加 {} 层到 {} 张已选照片",
                            state.marked.len(),
                            n_dest
                        )),
                    )
                    .on_hover_text("按原顺序追加。人物和场景会重新识别，手绘笔触按相对位置复制。")
                    .on_disabled_hover_text("先勾选蒙版，再在底片栏按 Ctrl 选中目标照片")
                    .clicked();
                ui.weak("分组保留原顺序。隐藏组时保留每一层的独立开关。");
            });
        if let Some(i) = go {
            self.clear_local_canvas(ui.ctx());
            ui.ctx().data_mut(|d| d.insert_temp(selection, i));
            return true;
        }
        if let Some((name, hide)) = toggle {
            self.clear_local_canvas(ui.ctx());
            self.edit_current("切换蒙版组可见性", false, |p| {
                for layer in &mut p.params.local_layers {
                    if layer.folder == name {
                        layer.folder_hidden = hide;
                    }
                }
            });
            return true;
        }
        if let Some(name) = move_to {
            self.edit_current("整理蒙版组", false, |p| {
                organize(&mut p.params.local_layers, &state.marked, &name)
            });
            return true;
        }
        if append {
            let n = self.append_masks(&state.marked);
            self.status = format!(
                "已向 {n} 张照片追加 {} 个蒙版，可逐张撤销",
                state.marked.len()
            );
        }
        ui.ctx().data_mut(|d| d.insert_temp(id, state));
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folders_keep_individual_switches_and_copy_selected_in_order() {
        let mut app = crate::gui::tests::app_with_two_photos();
        app.current = 0;
        let mut layers: Vec<_> = (1..=3)
            .map(|n| LocalLayer {
                name: n.to_string(),
                enabled: n != 3,
                ..Default::default()
            })
            .collect();
        let marked = BTreeSet::from([2, 0]);
        organize(&mut layers, &marked, " 人像 ");
        assert_eq!(layers[2].folder, "人像");
        assert!(!layers[2].enabled);
        assert_eq!(layers[1].folder, "");
        app.photos[0].params.local_layers = layers.clone();
        app.photos[1].params.local_layers = vec![Default::default()];
        assert_eq!(app.append_masks(&marked), 0);
        app.selected.insert(app.photos[1].id);
        assert_eq!(app.append_masks(&marked), 1);
        assert_eq!(app.photos[0].params.local_layers, layers);
        assert_eq!(
            app.photos[1].params.local_layers[1..],
            [layers[0].clone(), layers[2].clone()]
        );
        app.current = 1;
        app.do_undo();
        assert_eq!(app.photos[1].params.local_layers.len(), 1);
    }
}

//! Per-photo timeline. Undo steps are session-local, named grades travel with the document.
use crate::{gui::App, history::MAX_HISTORY, theme};
use eframe::egui::{self, RichText};
use lumacore::project::{EditVersion, MAX_VERSIONS};
use std::sync::Arc;

enum Action {
    Move(usize),
    Save,
    Restore(usize),
    Remove(usize),
}

impl App {
    fn move_to_edit(&mut self, index: usize) -> Result<String, String> {
        let photo = self.photos.get_mut(self.current).ok_or("请先打开照片")?;
        let mut current = photo.snapshot("");
        current.curation = Some((photo.rating, photo.color_tag));
        let restored = photo
            .history
            .seek(index, current)
            .ok_or("当前已经在这一步")?;
        photo.apply_snapshot(restored);
        self.crop_before_edit = self.crop_overlay.then_some(photo.crop);
        let name = photo.history.timeline()[index].1.to_owned();
        self.mark_autosave_dirty();
        Ok(format!("已转到第 {index} 步 · {name}"))
    }

    fn save_edit_version(&mut self) -> Result<String, String> {
        let photo = self.photos.get_mut(self.current).ok_or("请先打开照片")?;
        let history = &photo.history;
        if history.versions.len() >= MAX_VERSIONS {
            return Err("版本已满，请先移除一个旧版本".into());
        }
        let mut name = history.version_name.trim().to_owned();
        if name.is_empty() {
            for n in 1..=MAX_VERSIONS {
                name = format!("版本 {n}");
                if !history.versions.iter().any(|v| v.name == name) {
                    break;
                }
            }
        }
        if name.chars().count() > 32 || name.chars().any(char::is_control) {
            return Err("请使用不超过 32 个字符的单行版本名".into());
        }
        if history.versions.iter().any(|v| v.name == name) {
            return Err("已经有同名版本，请换一个名字".into());
        }
        let params = photo.params_for_save();
        if params.color_profile.is_none()
            && crate::gui::effective_param(&params, "color_match_strength") > 0.
        {
            return Err("请先补回参考图，或关闭仿色".into());
        }
        let version = EditVersion {
            name: name.clone(),
            params,
            raw: photo.raw.clone(),
            crop: photo.crop,
            liquify: photo.liquify.clone(),
            anchors: photo.anchors,
            cube: photo
                .cube_path
                .as_deref()
                .map(lumacore::cube::classic::saved_path),
        };
        photo.history.versions.push(version);
        photo.history.version_name.clear();
        photo.history.pending_delete = None;
        self.mark_autosave_dirty();
        Ok(format!("已记下「{name}」，保存工程后可跨会话恢复"))
    }

    fn restore_edit_version(&mut self, index: usize) -> Result<String, String> {
        let mut version = self
            .photos
            .get(self.current)
            .and_then(|p| p.history.versions.get(index))
            .cloned()
            .ok_or("版本已移除")?;
        // Validate before touching either the live state or its redo branch.
        for file in version.assets_mut() {
            if !file.is_file() {
                return Err(format!(
                    "版本素材缺失，请恢复文件后再试 · {}",
                    file.display()
                ));
            }
        }
        let cube = version
            .cube
            .as_deref()
            .map(lumacore::cube::CubeLut::load)
            .transpose()?
            .map(Arc::new);
        let cube_name = version
            .cube
            .as_deref()
            .and_then(lumacore::cube::classic::from_path)
            .map(|x| x.name.clone())
            .unwrap_or_else(|| self.cube_label(version.cube.as_deref()));
        let p = &mut self.photos[self.current];
        let before = p.snapshot(&format!("恢复「{}」", version.name));
        let mut after = before.clone();
        after.params = version.params;
        version.raw.validate_rgb()?;
        if let Some(profile) = version.raw.camera_profile.as_ref().filter(|p|p.strength>0) {
            profile.check_camera(p.capture.camera.as_deref())?;
        }
        after.raw = version.raw.for_source(p.is_raw);
        after.crop = version.crop;
        after.anchors = version.anchors;
        after.liquify = version.liquify;
        after.cube_path = version.cube;
        after.cube_name = cube_name;
        after.cube = cube;
        after.reference_name.clear();
        after.reference = None;
        if before.same_as(&after) {
            return Ok("当前效果已与该版本一致".into());
        }
        p.history.push(before);
        p.apply_snapshot(after);
        self.crop_before_edit = self.crop_overlay.then_some(p.crop);
        self.mark_autosave_dirty();
        Ok(format!("已恢复「{}」，可撤销", version.name))
    }

    fn remove_edit_version(&mut self, index: usize) -> Result<String, String> {
        let h = &mut self
            .photos
            .get_mut(self.current)
            .ok_or("请先打开照片")?
            .history;
        if h.pending_delete.take() != Some(index) || index >= h.versions.len() {
            return Err("请先确认要移除的版本".into());
        }
        let v = h.versions.remove(index);
        self.mark_autosave_dirty();
        Ok(format!("已移除「{}」，当前效果不变", v.name))
    }

    pub(crate) fn history_panel(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        let Some(photo) = self.photos.get_mut(self.current) else {
            ui.label("打开一张照片即可查看编辑历史");
            return;
        };
        let h = &mut photo.history;
        let mut action = None;
        ui.horizontal(|ui| {
            ui.strong("命名版本");
            ui.weak(format!("{} / {MAX_VERSIONS}", h.versions.len()));
        });
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut h.version_name)
                    .hint_text("例如  柔和暖调")
                    .char_limit(32)
                    .desired_width((ui.available_width() - 76.).max(80.)),
            );
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui
                .add_enabled(
                    h.versions.len() < MAX_VERSIONS,
                    egui::Button::new("记下当前"),
                )
                .clicked()
                || enter
            {
                action = Some(Action::Save);
            }
        });
        ui.label(
            RichText::new("随工程保存调色与构图，恢复不改变星级和标签。")
                .size(11.)
                .color(pal.text_muted),
        );
        for (index, v) in h.versions.iter().enumerate().rev() {
            ui.horizontal(|ui| {
                if h.pending_delete == Some(index) {
                    ui.label("移除这个版本？").on_hover_text(&v.name);
                    if ui.button("取消").clicked() {
                        h.pending_delete = None;
                    }
                    if ui.button("确认移除").clicked() {
                        action = Some(Action::Remove(index))
                    }
                } else {
                    let name = egui::Button::new(&v.name)
                        .truncate()
                        .min_size(egui::vec2(ui.available_width() - 50., 27.));
                    if ui
                        .add(name)
                        .on_hover_text(format!("恢复「{}」 · 可撤销", v.name))
                        .clicked()
                    {
                        action = Some(Action::Restore(index));
                    }
                    if ui.small_button("移除").clicked() {
                        h.pending_delete = Some(index);
                    }
                }
            });
        }
        ui.add_space(6.);
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("本次编辑");
            ui.weak(format!("最多保留 {MAX_HISTORY} 步"));
        });
        ui.label(
            RichText::new("点击跳转。回退后继续编辑会替换后续步骤。")
                .size(11.)
                .color(pal.text_muted),
        );
        let active = h.len();
        let rows = h.timeline();
        for (i, label) in rows.into_iter().rev() {
            let end = if active == i {
                "当前"
            } else if i > active {
                "可重做"
            } else {
                ""
            };
            let color = if active == i {
                pal.accent_hover
            } else if i > active {
                pal.text_muted
            } else {
                pal.text_primary
            };
            let fill = if active == i {
                pal.accent_glass
            } else {
                egui::Color32::TRANSPARENT
            };
            egui::Frame::new()
                .fill(fill)
                .corner_radius(5)
                .inner_margin(4)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{i:02}"))
                                .monospace()
                                .size(11.)
                                .color(color),
                        );
                        let width = (ui.available_width() - 54.).max(64.);
                        let button = egui::Button::new(RichText::new(label).color(color))
                            .frame(false)
                            .truncate()
                            .min_size(egui::vec2(width, 22.));
                        if ui.add(button).on_hover_text(label).clicked() && i != active {
                            action = Some(Action::Move(i));
                        }
                        ui.label(RichText::new(end).size(11.).color(color));
                    });
                });
        }
        let result = match action {
            Some(Action::Move(i)) => self.move_to_edit(i),
            Some(Action::Save) => self.save_edit_version(),
            Some(Action::Restore(i)) => self.restore_edit_version(i),
            Some(Action::Remove(i)) => self.remove_edit_version(i),
            None => return,
        };
        self.note(result.unwrap_or_else(|e| e));
    }

    pub(crate) fn history_footer(&mut self, ui: &mut egui::Ui) {
        let Some(p) = self.photos.get(self.current) else {
            return;
        };
        let index = p.history.len();
        let last = p.history.timeline().len() - 1;
        let mut go = None;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.;
            for (name, target) in [("最早状态", 0), ("最新状态", last)] {
                if ui
                    .add_enabled(
                        index != target,
                        egui::Button::new(name).min_size(egui::vec2(width, theme::CONTROL_H)),
                    )
                    .clicked()
                {
                    go = Some(target);
                }
            }
        });
        if let Some(i) = go {
            let message = self.move_to_edit(i).unwrap_or_else(|e| e);
            self.note(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::gui::tests::app_with_two_photos;

    #[test]
    fn history_jump_preserves_labels_redo_and_curation() {
        let mut app = app_with_two_photos();
        let p = &mut app.photos[0];
        p.history.push(p.snapshot("曝光"));
        p.params.exposure_c = 17.;
        let mut before = p.snapshot("星级");
        before.curation = Some((p.rating, p.color_tag));
        p.history.push(before);
        p.rating = 4;
        p.history.push(p.snapshot("再次调色"));
        p.params.exposure_c = 34.;
        app.move_to_edit(0).unwrap();
        assert_eq!(app.photos[0].rating, 0);
        assert_eq!(app.photos[0].params.exposure_c, 0.);
        assert_eq!(app.photos[0].history.redo_label(), Some("曝光"));
        assert_eq!(app.photos[0].history.timeline()[2].1, "星级");
        assert!(app.move_to_edit(4).is_err());
        app.move_to_edit(3).unwrap();
        assert_eq!(app.photos[0].rating, 4);
        assert_eq!(app.photos[0].params.exposure_c, 34.);
        app.move_to_edit(1).unwrap();
        assert_eq!(app.photos[0].rating, 0);
        assert_eq!(app.photos[0].params.exposure_c, 17.);
        let p = &mut app.photos[0];
        p.history.push(p.snapshot("改用另一版"));
        assert!(!p.history.can_redo());
        assert!(app.photos[1].history.is_empty());
    }

    #[test]
    fn versions_are_portable_undoable_and_bad_assets_never_replace_current_edits() {
        let mut app = app_with_two_photos();
        app.photos[0].params.exposure_c = 21.;
        app.photos[0].history.version_name = "晨光".into();
        app.save_edit_version().unwrap();
        app.photos[0].history.version_name = "晨光".into();
        assert!(app.save_edit_version().is_err());
        assert!(app.photos[0].history.is_empty());
        app.photos[0].params.exposure_c = -9.;
        app.photos[0].rating = 3;
        let doc = app.project_snapshot(&app.photos[0]);
        let loaded = lumacore::project::Project::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(loaded.edit_versions, doc.edit_versions);
        app.photos[0].history.versions = loaded.edit_versions;
        app.restore_edit_version(0).unwrap();
        assert_eq!(app.photos[0].params.exposure_c, 21.);
        assert_eq!(app.photos[0].rating, 3);
        app.do_undo();
        assert_eq!(app.photos[0].params.exposure_c, -9.);
        app.photos[0].history.versions[0].cube = Some("does-not-exist.cube".into());
        assert!(app.restore_edit_version(0).is_err());
        assert!(app.photos[0].history.can_redo());
        assert_eq!(app.photos[0].params.exposure_c, -9.);
        assert!(app.remove_edit_version(0).is_err());
        app.photos[0].history.pending_delete = Some(0);
        app.remove_edit_version(0).unwrap();
        assert!(app.photos[0].history.versions.is_empty());
    }
}

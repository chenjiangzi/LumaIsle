//! Right-rail parameter panels, docked「人像预设」drawer (推荐 / 我的), floating Settings window,
//! and「保存预设」dialog — aligned with legacy structure, parameter ordering, sparse defaults,
//! and linked darkboxes.

use std::sync::Arc;

pub(crate) mod local_adjustments;
mod local_pro;
mod mask_organizer;
pub(crate) mod mask_stats;
mod people;
pub(crate) mod portrait_light;
pub(crate) mod light_review;
mod assistant;
mod layers;

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Vec2};
use lumacore::{
    crop::Crop,
    cube::CubeLut,
    io::Format,
    liquify::BrushKind,
    params::Params,
    project::WORKING_PX_CHOICES,
    reshape::Anchors,
};

use crate::{
    glass,
    gui::{
        App, RailTab, changed_in_group, curve_sliders, effective_param, matching_group_preset,
        reset_group, set_curve_sliders, set_param,
    },
    motion::{self, SpringConfig},
    panel::{self, FacialItem},
    theme::{self, Icon},
    widgets::{self, BadgeKind, TrackStyle},
};

const ID_PHOTO_SIZES: &[(&str, u32, u32)] = &[
    ("1寸", 295, 413),
    ("2寸", 413, 579),
    ("小2寸", 413, 531),
    ("大1寸", 390, 567),
];

const PRESET_CAPTION_H: f32 = 21.0;

fn paint_thumbnail(ui: &egui::Ui, tex: &egui::TextureHandle, rect: Rect, corners: CornerRadius) {
    paint_thumbnail_at(ui, tex, rect, corners, 0.5);
}

fn paint_thumbnail_at(ui: &egui::Ui, tex: &egui::TextureHandle, rect: Rect, corners: CornerRadius, anchor_y: f32) {
    let aspect = tex.aspect_ratio() / rect.aspect_ratio();
    let uv_size = Vec2::new(aspect.recip().min(1.0), aspect.min(1.0));
    let offset = Pos2::new((1. - uv_size.x) * 0.5, (1. - uv_size.y) * anchor_y);
    egui::Image::from_texture((tex.id(), rect.size()))
        .corner_radius(corners)
        .uv(Rect::from_min_size(offset, uv_size))
        .paint_at(ui, rect);
}

/// Both docks share the same title baseline and content edges, with or without overflow.
fn panel_heading(ui: &mut egui::Ui, title: &str, actions: impl FnOnce(&mut egui::Ui)) {
    let pal = theme::current(ui.ctx());
    ui.spacing_mut().item_spacing = Vec2::splat(theme::GAP);
    ui.spacing_mut().scroll = egui::style::ScrollStyle {
        bar_width: 4.0,
        floating_width: 4.0,
        bar_outer_margin: -(theme::PANEL_INSET as f32 + 4.0) * 0.5,
        handle_min_length: theme::CONTROL_H,
        dormant_handle_opacity: 0.22,
        active_handle_opacity: 0.45,
        ..egui::style::ScrollStyle::floating()
    };
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), theme::CONTROL_H),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_height(theme::CONTROL_H);
            ui.label(egui::RichText::new(title).size(14.5).strong().color(pal.text_primary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
        },
    );
}

impl App {
    /// Applies a single slider outcome with proper drag-coalesced or discrete undo recording.
    pub(crate) fn apply_slider_outcome(
        &mut self,
        key: &str,
        label: &str,
        new_value: f32,
        outcome: &widgets::SliderOutcome,
    ) {
        let Some(photo) = self.photos.get_mut(self.current) else { return };
        if outcome.drag_started {
            let before = photo.snapshot(label);
            photo.history.begin_drag(before);
        }
        if outcome.changed {
            if outcome.discrete_change {
                let before = photo.snapshot(label);
                photo.history.push(before);
            }
            set_param(&mut photo.params, key, new_value);
            photo.mark_recipe_dirty();
            self.last_edit_at = Some(std::time::Instant::now());
            self.autosave_dirty_at = Some(std::time::Instant::now());
        }
        if outcome.drag_stopped {
            let now = photo.snapshot(label);
            photo.history.end_drag(&now);
        }
        if self.auto_sync.is_some()&&self.rail_tab==RailTab::Color{
            if outcome.changed{self.sync_slider_draft=Some((key.to_string(),new_value));}
            if outcome.discrete_change||outcome.drag_stopped{
                if let Some((_,v))=self.sync_slider_draft.take().filter(|(k,_)|k==key){
                    self.finish_sync_slider(key,label,v);
                }
            }
        }
    }

    /// Renders a single parameter slider by wire name with automatic metadata, sparse default,
    /// track style, badge, tooltip, double-click reset, and undo history.
    pub(crate) fn param_slider(&mut self, ui: &mut egui::Ui, key: &str) -> bool {
        let Some(photo) = self.photos.get(self.current) else { return false };
        let (label, min, max) = panel::describe(key);
        let default = panel::default_of(key);
        let badge = panel::badge_of(key);
        let tip = panel::tooltip_of(key);
        let style = panel::track_style_of(key);
        let mut value = effective_param(&photo.params, key);
        let outcome = widgets::precision_slider(ui, key, label, badge, tip, &mut value, min, max, default, style);
        let changed = outcome.changed;
        self.apply_slider_outcome(key, label, value, &outcome);
        changed
    }

    /// Renders a single parameter slider with a custom short display label (e.g. inside darkboxes).
    pub(crate) fn param_slider_labeled(&mut self, ui: &mut egui::Ui, key: &str, custom_label: &str) -> bool {
        let Some(photo) = self.photos.get(self.current) else { return false };
        let (_, min, max) = panel::describe(key);
        let default = panel::default_of(key);
        let badge = panel::badge_of(key);
        let tip = panel::tooltip_of(key);
        let style = panel::track_style_of(key);
        let mut value = effective_param(&photo.params, key);
        let outcome = widgets::precision_slider(ui, key, custom_label, badge, tip, &mut value, min, max, default, style);
        let changed = outcome.changed;
        self.apply_slider_outcome(key, custom_label, value, &outcome);
        changed
    }

    /// Renders a legacy symmetric dual-slider (5 pairs in 五官重塑) with Link/Unlink button.
    fn facial_dual_slider(
        &mut self,
        ui: &mut egui::Ui,
        title: &str,
        left_key: &str,
        right_key: &str,
        link_idx: usize,
    ) {
        let Some(photo) = self.photos.get(self.current) else { return };
        let mut left_val = effective_param(&photo.params, left_key);
        let mut right_val = effective_param(&photo.params, right_key);
        let linked = self.facial_links[link_idx];

        let pal = theme::current(ui.ctx());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(title).size(12.0).color(pal.text_primary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut lk = self.facial_links[link_idx];
                widgets::dual_link_button(ui, &mut lk);
                self.facial_links[link_idx] = lk;
                ui.label(
                    egui::RichText::new(format!("左 {:.0}  右 {:.0}", left_val, right_val))
                        .monospace()
                        .size(10.5)
                        .color(pal.text_muted),
                );
            });
        });

        let half_w = ((ui.available_width() - 8.0) * 0.5).max(60.0);
        let mut left_out = None;
        let mut right_out = None;
        ui.horizontal(|ui| {
            ui.allocate_ui(Vec2::new(half_w, 38.0), |ui| {
                left_out = Some(widgets::precision_slider(
                    ui,
                    left_key,
                    "左",
                    None,
                    None,
                    &mut left_val,
                    -100.0,
                    100.0,
                    0.0,
                    TrackStyle::Standard,
                ));
            });
            ui.allocate_ui(Vec2::new(half_w, 38.0), |ui| {
                right_out = Some(widgets::precision_slider(
                    ui,
                    right_key,
                    "右",
                    None,
                    None,
                    &mut right_val,
                    -100.0,
                    100.0,
                    0.0,
                    TrackStyle::Standard,
                ));
            });
        });

        if let Some(lo) = left_out {
            if lo.drag_started {
                if let Some(p) = self.photos.get_mut(self.current) {
                    let b = p.snapshot(title);
                    p.history.begin_drag(b);
                }
            }
            if lo.changed {
                if let Some(p) = self.photos.get_mut(self.current) {
                    if lo.discrete_change {
                        let b = p.snapshot(title);
                        p.history.push(b);
                    }
                    set_param(&mut p.params, left_key, left_val);
                    if linked {
                        set_param(&mut p.params, right_key, left_val);
                    }
                    p.mark_recipe_dirty();
                    self.last_edit_at = Some(std::time::Instant::now());
                    self.autosave_dirty_at = Some(std::time::Instant::now());
                }
            }
            if lo.drag_stopped {
                if let Some(p) = self.photos.get_mut(self.current) {
                    let now = p.snapshot(title);
                    p.history.end_drag(&now);
                }
            }
        }
        if let Some(ro) = right_out {
            if ro.drag_started {
                if let Some(p) = self.photos.get_mut(self.current) {
                    let b = p.snapshot(title);
                    p.history.begin_drag(b);
                }
            }
            if ro.changed {
                if let Some(p) = self.photos.get_mut(self.current) {
                    if ro.discrete_change {
                        let b = p.snapshot(title);
                        p.history.push(b);
                    }
                    set_param(&mut p.params, right_key, right_val);
                    if linked {
                        set_param(&mut p.params, left_key, right_val);
                    }
                    p.mark_recipe_dirty();
                    self.last_edit_at = Some(std::time::Instant::now());
                    self.autosave_dirty_at = Some(std::time::Instant::now());
                }
            }
            if ro.drag_stopped {
                if let Some(p) = self.photos.get_mut(self.current) {
                    let now = p.snapshot(title);
                    p.history.end_drag(&now);
                }
            }
        }
    }

    fn key_matches(key: &str, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        key.to_lowercase().contains(query) || panel::describe(key).0.to_lowercase().contains(query)
    }

    /// Main right parameter sidebar matching legacy density, header, search, scrollable sections,
    /// and pinned bottom「同步 / 复位」footer bar.
    pub(crate) fn sidebar(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        panel_heading(ui, self.rail_tab.title(), |ui| {
            if self.rail_tab == RailTab::Portrait && ui.ctx().screen_rect().width() < 1120.0 {
                let txt = if self.show_preset_panel { "收起预设" } else { "人像预设" };
                let toggle = egui::Button::new(egui::RichText::new(txt).size(11.0).color(pal.accent_hover))
                    .min_size(Vec2::new(64.0, 24.0)).fill(pal.accent_glass);
                if ui.add(toggle).clicked() {
                    self.show_preset_panel = !self.show_preset_panel;
                }
            }
        });

        // Search input (for Portrait / Color / Background / Cloth)
        let searchable = matches!(
            self.rail_tab,
            RailTab::Portrait | RailTab::Color | RailTab::Background | RailTab::Cloth
        );
        if searchable {
            // Keep the input and its clear action in a single fixed-width field.
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.panel_query)
                    .margin(egui::Margin { left: 29, right: 27, top: 0, bottom: 0 })
                    .vertical_align(egui::Align::Center)
                    .min_size(Vec2::new(0.0, theme::CONTROL_H))
                    .hint_text(egui::RichText::new("搜索参数名称或英文键名").size(11.5).color(pal.text_muted))
                    .desired_width(f32::INFINITY),
            );
            let icon_color = if edit.has_focus() { pal.accent_hover } else { pal.text_muted };
            let center = edit.rect.left_center() - Vec2::new(15.0, 1.0);
            let stroke = Stroke::new(1.35_f32, icon_color);
            ui.painter().circle_stroke(center, 4.4, stroke);
            ui.painter().line_segment([center + Vec2::splat(3.2), center + Vec2::splat(6.5)], stroke);
            if !self.panel_query.is_empty() {
                let center = edit.rect.right_center() + Vec2::new(13.0, 0.0);
                let clear = ui.interact(Rect::from_center_size(center, Vec2::splat(22.0)), edit.id.with("clear"), Sense::click());
                let color = if clear.hovered() { pal.text_primary } else { pal.text_muted };
                theme::draw_icon(ui.painter(), center, 13.0, Icon::Close, color);
                if clear.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("清除搜索").clicked() {
                    self.panel_query.clear();
                    edit.request_focus();
                }
            }
            self.panel_search_focused = edit.has_focus();
        } else {
            self.panel_search_focused = false;
        }

        if self.rail_tab == RailTab::Portrait
            && self.show_preset_panel
            && ui.ctx().screen_rect().width() < 1120.0
        {
            self.workspace_presets(ui);
            ui.add_space(theme::GAP);
        }

        let footer_h = theme::CONTROL_H + theme::GAP;
        let scroll_h = (ui.available_height() - footer_h).max(64.0);
        egui::ScrollArea::vertical()
            .id_salt(("sidebar-scroll", self.rail_tab as u8))
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                match self.rail_tab {
                    RailTab::Portrait => self.portrait_sections(ui),
                    RailTab::Color => self.color_sections(ui),
                    RailTab::Filters => self.filters_tab_panel(ui),
                    RailTab::Background => self.background_sections(ui),
                    RailTab::Cloth => self.cloth_sections(ui),
                    RailTab::Repair => self.repair_panel(ui),
                    RailTab::Crop => self.crop_tab_panel(ui),
                    RailTab::History => self.history_panel(ui),
                    RailTab::Looks => self.looks_panel(ui),
                    RailTab::Packs => {
                        self.packs_panel(ui);
                        ui.add_space(6.0);
                        self.export_panel(ui);
                    }
                }
            });

        if self.rail_tab == RailTab::Looks {
            self.looks_footer(ui);
            return;
        }
        if self.rail_tab == RailTab::History {
            self.history_footer(ui);
            return;
        }
        // Fixed bottom footer bar matching legacy (同步 / 复位)
        ui.horizontal(|ui| {
            let has_photo = self.photo().is_some();
            let half = (ui.available_width() - theme::GAP) * 0.5;
            let action = |label| egui::Button::new(label)
                .min_size(Vec2::new(half, theme::CONTROL_H))
                .corner_radius(CornerRadius::same(theme::RADIUS))
                .stroke(Stroke::NONE);
            let sync_tip = if self.selected.is_empty() {
                "将当前照片参数同步到全部可见照片"
            } else {
                "将当前照片参数同步到当前已选照片"
            };
            if ui
                .add_enabled(
                    has_photo && self.photos.len() > 1,
                    action("同步参数"),
                )
                .on_hover_text(sync_tip)
                .clicked()
            {
                self.sync_params_to_targets();
            }
            if ui
                .add_enabled(has_photo, action("复位全部"))
                .on_hover_text("复位当前照片全部调色与人像参数")
                .clicked()
            {
                self.edit_current("复位全部", true, |p| {
                    p.params = Params::default();
                    p.crop = Crop::FULL;
                    p.cube = None;
                    p.cube_path = None;
                    p.cube_name.clear();
                    p.liquify.clear();
                    p.reference = None;
                    p.reference_name.clear();
                });
                self.status = "已复位当前照片全部参数".into();
            }
        });
    }

    // -----------------------------------------------------------------------
    // 1. 人像处理 (Portrait) — Face selector + Blemish + Skin + Facial + Body + Eyes + Makeup + Hair + Liquify
    // -----------------------------------------------------------------------

    fn portrait_sections(&mut self, ui: &mut egui::Ui) {
        let query = self.panel_query.trim().to_lowercase();

        // Top Face Selector Bar (matching legacy face_selector.js)
        self.face_selector_bar(ui);
        ui.add_space(4.0);
        self.individual_faces(ui, &query);

        // --- 祛除瑕疵 (Group 1 portrait blemish & wrinkles) ---
        const BLEMISH_KEYS: &[&str] = &[
            "Remove_freckles_and_acne",
            "Remove_freckles",
            "Remove_acne",
            "Remove_moles",
            "reduce_dark_circles",
            "reduce_forehead_wrinkles",
            "reduce_glabellar_wrinkles",
            "reduce_periorbital_wrinkles",
            "reduce_nasolabial_folds",
            "reduce_cheek_wrinkles",
            "reduce_marionette_lines",
        ];
        if query.is_empty() || "祛除瑕疵".contains(&query) || BLEMISH_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
            let changed = self
                .photo()
                .map(|p| {
                    BLEMISH_KEYS
                        .iter()
                        .filter(|k| (effective_param(&p.params, k) - panel::default_of(k)).abs() > 1e-6)
                        .count()
                })
                .unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(1);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_blemish",
                "祛除瑕疵",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    // Keep dependent sliders in the same columns as their master.
                    let show_box = query.is_empty()
                        || ["Remove_freckles_and_acne", "Remove_freckles", "Remove_acne", "Remove_moles"]
                            .iter()
                            .any(|k| Self::key_matches(k, &query));
                    if show_box {
                        ui.scope(|ui| {
                            self.param_slider(ui, "Remove_freckles_and_acne");
                            let master = self
                                .photo()
                                .map(|p| effective_param(&p.params, "Remove_freckles_and_acne"))
                                .unwrap_or(0.0);
                            let active = master.trunc() > 0.0;
                            ui.add_enabled_ui(active, |ui| {
                                self.param_slider_labeled(ui, "Remove_freckles", "祛斑");
                                self.param_slider_labeled(ui, "Remove_acne", "祛痘");
                                self.param_slider_labeled(ui, "Remove_moles", "质感");
                            });
                        });
                        ui.add_space(4.0);
                    }
                    if Self::key_matches("reduce_dark_circles", &query) {
                        self.param_slider(ui, "reduce_dark_circles");
                    }
                    const WRINKLE_KEYS: &[&str] = &[
                        "reduce_forehead_wrinkles",
                        "reduce_glabellar_wrinkles",
                        "reduce_periorbital_wrinkles",
                        "reduce_nasolabial_folds",
                        "reduce_cheek_wrinkles",
                        "reduce_marionette_lines",
                    ];
                    if query.is_empty() || WRINKLE_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
                        widgets::sub_label(ui, "祛除皱纹", Some(BadgeKind::Beta));
                        for k in WRINKLE_KEYS {
                            if Self::key_matches(k, &query) {
                                self.param_slider(ui, k);
                            }
                        }
                    }
                },
            );
            if reset {
                self.edit_current("复位祛除瑕疵", false, |p| {
                    for k in BLEMISH_KEYS {
                        p.params.other.remove(*k);
                    }
                });
                self.status = "已复位「祛除瑕疵」".into();
            }
            if self.focus_group == Some(1) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 皮肤调整 (Group 2, default open) ---
        const SKIN_ALL: &[&str] = &[
            "neutral_gray_skin_value",
            "mid_gray_volume",
            "texture_smooth_value",
            "High_low_sliderA_value",
            "High_frequency_abrasion",
            "Low_frequency_abrasion",
            "High_low_sliderA_body_value",
            "High_frequency_abrasion_body",
            "Low_frequency_abrasion_body",
            "guided_filter_v",
            "guided_filter_body_v",
            "moisturizing_grinding",
            "gloss_skin_value",
            "skin_details_v",
            "brightening_skin_tone_value",
            "whilening_skin_value",
            "rosy_skin_value",
            "skin_unify_face",
            "skin_unify_body",
            "skin_unify_body_light",
            "skin_unify_body_color_a",
            "skin_unify_body_color_b",
            "sewen_value_skin",
            "sediao_value_skin",
        ];
        if query.is_empty() || "皮肤调整".contains(&query) || SKIN_ALL.iter().any(|k| Self::key_matches(k, &query)) {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 2, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(2);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_skin",
                "皮肤调整",
                None,
                changed,
                true,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    // 4 Skin Presets (原图 / 自然 / 轻度 / 重度) with live hover preview
                    if query.is_empty() {
                        widgets::sub_label(ui, "皮肤预设", None);
                        let pal = theme::current(ui.ctx());
                        let active = self.photo().and_then(|p| matching_group_preset(&p.params, 2));
                        let btn_w = ((ui.available_width() - 3.0 * theme::GAP) * 0.25).max(48.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = theme::GAP;
                            for preset in panel::SKIN_PRESETS {
                                let sel = active == Some(preset.id);
                                let btn = egui::Button::new(
                                    egui::RichText::new(preset.name)
                                        .size(11.5)
                                        .color(if sel { pal.accent_hover } else { pal.text_primary }),
                                )
                                .fill(if sel { pal.accent_glass } else { pal.glass_card_bg })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if sel { pal.accent_border } else { Color32::TRANSPARENT },
                                ))
                                .min_size(Vec2::new(btn_w, 24.0));
                                let resp = ui.add(btn);
                                if resp.hovered() {
                                    let key = format!("skin:{}", preset.id);
                                    if self.hover_preview.as_ref().map(|h| h.key.as_str()) == Some(key.as_str()) {
                                        self.hover_preview_seen_this_frame = true;
                                    } else if let Some(p) = self.photo() {
                                        let mut preview_p = p.params.clone();
                                        for (name, val) in preset.values {
                                            set_param(&mut preview_p, name, *val);
                                        }
                                        self.note_hover_preview(key, format!("皮肤 · {}", preset.name), preview_p, None);
                                    }
                                }
                                if resp.clicked() {
                                    self.clear_hover_preview();
                                    self.apply_group_preset(preset);
                                }
                            }
                        });
                        ui.add_space(6.0);
                    }

                    for k in ["neutral_gray_skin_value", "mid_gray_volume", "texture_smooth_value"] {
                        if Self::key_matches(k, &query) {
                            self.param_slider(ui, k);
                        }
                    }

                    // Face High/Low Frequency
                    if query.is_empty()
                        || ["High_low_sliderA_value", "High_frequency_abrasion", "Low_frequency_abrasion"]
                            .iter()
                            .any(|k| Self::key_matches(k, &query))
                    {
                        ui.separator();
                        ui.scope(|ui| {
                            self.param_slider(ui, "High_low_sliderA_value");
                            let master = self
                                .photo()
                                .map(|p| effective_param(&p.params, "High_low_sliderA_value"))
                                .unwrap_or(0.0);
                            ui.add_enabled_ui(master.trunc() > 0.0, |ui| {
                                self.param_slider_labeled(ui, "High_frequency_abrasion", "高频强度");
                                self.param_slider_labeled(ui, "Low_frequency_abrasion", "低频强度");
                            });
                        });
                    }

                    // Body High/Low Frequency
                    if query.is_empty()
                        || [
                            "High_low_sliderA_body_value",
                            "High_frequency_abrasion_body",
                            "Low_frequency_abrasion_body",
                        ]
                        .iter()
                        .any(|k| Self::key_matches(k, &query))
                    {
                        ui.separator();
                        ui.scope(|ui| {
                            self.param_slider(ui, "High_low_sliderA_body_value");
                            let master = self
                                .photo()
                                .map(|p| effective_param(&p.params, "High_low_sliderA_body_value"))
                                .unwrap_or(0.0);
                            ui.add_enabled_ui(master.trunc() > 0.0, |ui| {
                                self.param_slider_labeled(ui, "High_frequency_abrasion_body", "高频强度");
                                self.param_slider_labeled(ui, "Low_frequency_abrasion_body", "低频强度");
                            });
                        });
                        ui.separator();
                    }

                    for k in ["guided_filter_v", "guided_filter_body_v", "moisturizing_grinding"] {
                        if Self::key_matches(k, &query) {
                            self.param_slider(ui, k);
                        }
                    }

                    // 皮肤质感
                    if query.is_empty()
                        || ["gloss_skin_value", "skin_details_v"].iter().any(|k| Self::key_matches(k, &query))
                    {
                        widgets::sub_label(ui, "皮肤质感", None);
                        for k in ["gloss_skin_value", "skin_details_v"] {
                            if Self::key_matches(k, &query) {
                                self.param_slider(ui, k);
                            }
                        }
                    }

                    // 皮肤颜色
                    if query.is_empty()
                        || [
                            "brightening_skin_tone_value",
                            "whilening_skin_value",
                            "rosy_skin_value",
                            "skin_unify_face",
                            "skin_unify_body",
                            "skin_unify_body_light",
                            "skin_unify_body_color_a",
                            "skin_unify_body_color_b",
                            "sewen_value_skin",
                            "sediao_value_skin",
                        ]
                        .iter()
                        .any(|k| Self::key_matches(k, &query))
                    {
                        widgets::sub_label(ui, "皮肤颜色", None);
                        for k in [
                            "brightening_skin_tone_value",
                            "whilening_skin_value",
                            "rosy_skin_value",
                            "skin_unify_face",
                        ] {
                            if Self::key_matches(k, &query) {
                                self.param_slider(ui, k);
                            }
                        }

                        // Body Skin Unify
                        if query.is_empty()
                            || [
                                "skin_unify_body",
                                "skin_unify_body_light",
                                "skin_unify_body_color_a",
                                "skin_unify_body_color_b",
                            ]
                            .iter()
                            .any(|k| Self::key_matches(k, &query))
                        {
                            ui.add_space(2.0);
                            ui.scope(|ui| {
                                self.param_slider(ui, "skin_unify_body");
                                let master = self
                                    .photo()
                                    .map(|p| effective_param(&p.params, "skin_unify_body"))
                                    .unwrap_or(0.0);
                                ui.add_enabled_ui(master.trunc() > 0.0, |ui| {
                                    self.param_slider_labeled(ui, "skin_unify_body_light", "影调");
                                    self.param_slider_labeled(ui, "skin_unify_body_color_a", "颜色");
                                    self.param_slider_labeled(ui, "skin_unify_body_color_b", "匹配脸部");
                                });
                            });
                            ui.add_space(4.0);
                        }

                        for k in ["sewen_value_skin", "sediao_value_skin"] {
                            if Self::key_matches(k, &query) {
                                self.param_slider(ui, k);
                            }
                        }
                    }
                },
            );
            if reset {
                self.edit_current("复位皮肤调整", false, |p| {
                    reset_group(&mut p.params, 2);
                });
                self.status = "已复位「皮肤调整」".into();
            }
            if self.focus_group == Some(2) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 五官重塑 (Group 9) ---
        if query.is_empty()
            || "五官重塑".contains(&query)
            || panel::facial_controls().iter().any(|(k, _, _)| Self::key_matches(k, &query))
        {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 9, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(9);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_facial",
                "五官重塑",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    // 8 Facial Presets (2 rows of 4) with live hover preview
                    if query.is_empty() {
                        widgets::sub_label(ui, "五官预设", None);
                        let pal = theme::current(ui.ctx());
                        let active = self.photo().and_then(|p| matching_group_preset(&p.params, 9));
                        let btn_w = ((ui.available_width() - 3.0 * theme::GAP) * 0.25).max(48.0);
                        for chunk in panel::FACIAL_PRESETS.chunks(4) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = theme::GAP;
                                for preset in chunk {
                                    let sel = active == Some(preset.id);
                                    let btn = egui::Button::new(
                                        egui::RichText::new(preset.name)
                                            .size(11.5)
                                            .color(if sel { pal.accent_hover } else { pal.text_primary }),
                                    )
                                    .fill(if sel { pal.accent_glass } else { pal.glass_card_bg })
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        if sel { pal.accent_border } else { Color32::TRANSPARENT },
                                    ))
                                    .min_size(Vec2::new(btn_w, 24.0));
                                    let resp = ui.add(btn);
                                    if resp.hovered() {
                                        let key = format!("facial:{}", preset.id);
                                        if self.hover_preview.as_ref().map(|h| h.key.as_str()) == Some(key.as_str()) {
                                            self.hover_preview_seen_this_frame = true;
                                        } else if let Some(p) = self.photo() {
                                            let mut preview_p = p.params.clone();
                                            for (name, val) in preset.values {
                                                set_param(&mut preview_p, name, *val);
                                            }
                                            self.note_hover_preview(key, format!("五官 · {}", preset.name), preview_p, None);
                                        }
                                    }
                                    if resp.clicked() {
                                        self.clear_hover_preview();
                                        self.apply_group_preset(preset);
                                    }
                                }
                            });
                        }
                        ui.add_space(5.0);

                        // Compact anchor toolbar
                        widgets::darkbox_frame(ui, |ui| {
                            let has_anchors = self.photo().and_then(|p| p.anchors).is_some();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    egui::RichText::new(if has_anchors { "锚点：已定位" } else { "锚点：自动估算" })
                                        .size(11.0)
                                        .color(if has_anchors { pal.status_ok } else { pal.text_muted }),
                                );
                                if ui
                                    .small_button(if self.anchor_mode { "取消标注" } else { "手动标注" })
                                    .on_hover_text("在画面上依次点击：左眼、右眼、鼻子、下巴")
                                    .clicked()
                                {
                                    self.anchor_mode = !self.anchor_mode;
                                    self.anchor_points.clear();
                                    if self.anchor_mode {
                                        self.brush_mode = false;
                                        self.face_select_mode = false;
                                    }
                                }
                                #[cfg(feature = "ort")]
                                {
                                    let busy = self.anchor_task.is_some();
                                    if ui.add_enabled(!busy, egui::Button::new("自动检测").small()).clicked() {
                                        self.start_auto_anchor_detect();
                                    }
                                    if busy {
                                        ui.spinner();
                                    }
                                }
                                if has_anchors && ui.small_button("清除").clicked() {
                                    self.edit_current("清除锚点", false, |p| p.anchors = None);
                                }
                            });
                        });
                        ui.add_space(5.0);

                        // 4 Sub-tabs: 脸型 / 眼睛 / 鼻子 / 嘴巴
                        widgets::segmented_tabs(ui, &panel::FACIAL_SECTIONS, &mut self.facial_section);
                        ui.add_space(5.0);
                    }

                    if query.is_empty() {
                        for item in panel::FACIAL_TAB_ITEMS[self.facial_section.min(3)] {
                            match *item {
                                FacialItem::Dual { title, left, right, link_idx } => {
                                    self.facial_dual_slider(ui, title, left, right, link_idx);
                                }
                                FacialItem::Single(key) => {
                                    self.param_slider(ui, key);
                                }
                            }
                        }
                    } else {
                        for (k, _, _) in panel::facial_controls() {
                            if Self::key_matches(k, &query) {
                                self.param_slider(ui, k);
                            }
                        }
                    }
                },
            );
            if reset {
                self.edit_current("复位五官重塑", false, |p| {
                    reset_group(&mut p.params, 9);
                });
                self.status = "已复位「五官重塑」".into();
            }
            if self.focus_group == Some(9) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 身体美型 (Group 8) ---
        const BODY_KEYS: &[&str] = &["waist_shin", "arm_thin", "leg_thin"];
        if query.is_empty() || "身体美型".contains(&query) || BODY_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 8, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(8);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_body",
                "身体美型",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    for k in BODY_KEYS {
                        if Self::key_matches(k, &query) {
                            self.param_slider(ui, k);
                        }
                    }
                },
            );
            if reset {
                self.edit_current("复位身体美型", false, |p| {
                    reset_group(&mut p.params, 8);
                });
                self.status = "已复位「身体美型」".into();
            }
            if self.focus_group == Some(8) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 局部光影、下颌、牙齿和眼神增强 (Group 5) ---
        const EYE_KEYS: &[&str] = &["whitening_eyes", "remove_red_eyes"];
        let detail_keys = lumacore::portrait::KEYS;
        let full_section = query.is_empty() || "面部精修".contains(&query);
        let all_eyes = "眼神增强".contains(&query);
        if full_section || all_eyes || detail_keys.iter().chain(EYE_KEYS).any(|k| Self::key_matches(k, &query)) {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 5, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(5);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_eyes",
                "面部精修",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    let available = crate::runtime::ModelRegistry::global().facemesh_model.is_some()
                        && lumacore::face::default_model().is_some();
                    ui.weak(if available {
                        "默认精修最大人脸，可在上方选择人脸"
                    } else {
                        "面部精修需要人脸检测及面部网格模型"
                    });
                    ui.add_enabled_ui(available, |ui| {
                        for key in detail_keys {
                            if full_section || Self::key_matches(key, &query) {
                                self.param_slider(ui, key);
                            }
                        }
                    });
                    if full_section || all_eyes || EYE_KEYS.iter().any(|key| Self::key_matches(key, &query)) {
                        widgets::sub_label(ui, "眼神增强", None);
                    }
                    for k in EYE_KEYS {
                        if full_section || all_eyes || Self::key_matches(k, &query) {
                            self.param_slider(ui, k);
                        }
                    }
                },
            );
            if reset {
                self.edit_current("复位面部精修", false, |p| {
                    reset_group(&mut p.params, 5);
                });
                self.status = "已复位「面部精修」".into();
            }
            if self.focus_group == Some(5) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 妆容调整 (Group 6: 5 primary tabs + expandable hidden 3 tabs, exact 0/10..110 values) ---
        let makeup_match = query.is_empty()
            || "妆容调整".contains(&query)
            || panel::MAKEUP_CATEGORIES
                .iter()
                .any(|c| c.label.contains(&query) || Self::key_matches(c.choice_key, &query) || Self::key_matches(c.degree_key, &query));
        if makeup_match {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 6, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(6);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_makeup",
                "妆容调整",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    // Primary 5 visible legacy makeup tabs
                    const PRIMARY_LABELS: [&str; 5] = ["眼妆", "眼线", "睫毛", "腮红", "口红"];
                    let mut primary_idx = if self.makeup_tab < 5 { self.makeup_tab } else { 0 };
                    if widgets::segmented_tabs(ui, &PRIMARY_LABELS, &mut primary_idx) {
                        self.makeup_tab = primary_idx;
                    }

                    let pal = theme::current(ui.ctx());
                    // Expandable hidden legacy categories (美瞳 / 卧蚕 / 眉毛)
                    ui.horizontal(|ui| {
                        let toggle_txt = if self.show_hidden_makeup {
                            "▲ 收起进阶妆容"
                        } else {
                            "▼ 进阶妆容（美瞳 / 卧蚕 / 眉毛）"
                        };
                        if ui
                            .add(egui::Button::new(egui::RichText::new(toggle_txt).size(10.5).color(pal.text_secondary)).frame(false))
                            .clicked()
                        {
                            self.show_hidden_makeup = !self.show_hidden_makeup;
                            if !self.show_hidden_makeup && self.makeup_tab >= 5 {
                                self.makeup_tab = 0;
                            }
                        }
                    });
                    if self.show_hidden_makeup {
                        const HIDDEN_LABELS: [&str; 3] = ["美瞳", "卧蚕", "眉毛"];
                        let mut sub = self.makeup_tab.saturating_sub(5).min(2);
                        let active_in_hidden = self.makeup_tab >= 5;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let bw = ((ui.available_width() - 8.0) / 3.0).max(46.0);
                            for (i, lbl) in HIDDEN_LABELS.iter().enumerate() {
                                let sel = active_in_hidden && sub == i;
                                let btn = egui::Button::new(
                                    egui::RichText::new(*lbl)
                                        .size(11.0)
                                        .color(if sel { pal.text_primary } else { pal.text_secondary }),
                                )
                                .fill(if sel { pal.accent_glass } else { pal.glass_card_bg })
                                .stroke(Stroke::new(1.0_f32, if sel { pal.accent_border } else { pal.glass_border }))
                                .min_size(Vec2::new(bw, 22.0));
                                if ui.add(btn).clicked() {
                                    sub = i;
                                    self.makeup_tab = 5 + i;
                                }
                            }
                        });
                    }

                    ui.add_space(5.0);
                    let cat = &panel::MAKEUP_CATEGORIES[self.makeup_tab.min(panel::MAKEUP_CATEGORIES.len() - 1)];
                    let cur_choice = self
                        .photo()
                        .map(|p| effective_param(&p.params, cat.choice_key))
                        .unwrap_or(0.0);

                    // 4-column studio cosmetic swatch grid with live hover preview
                    let tile_w = ((ui.available_width() - 12.0) * 0.25).max(52.0);
                    let mut chosen: Option<f32> = None;
                    let mut hovered_makeup: Option<(&'static str, f32)> = None;
                    for row in cat.options.chunks(4) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for opt in row {
                                let selected = (cur_choice - opt.value).abs() < 0.5;
                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(tile_w, 40.0), Sense::click());
                                let fill = if selected {
                                    pal.accent_glass
                                } else if resp.hovered() {
                                    pal.glass_card_hover
                                } else {
                                    pal.glass_card_bg
                                };
                                let border = if selected {
                                    pal.accent_border
                                } else if resp.hovered() {
                                    pal.glass_border_strong
                                } else {
                                    pal.glass_border
                                };
                                ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
                                ui.painter().rect_stroke(rect, CornerRadius::same(theme::RADIUS), Stroke::new(1.0_f32, border), egui::StrokeKind::Middle);

                                // Layered studio cosmetic pigment disc with soft aura & specular glint
                                let dot_c = Pos2::new(rect.center().x, rect.top() + 13.0);
                                if let Some([r, g, b]) = opt.swatch {
                                    let base_c = Color32::from_rgb(r, g, b);
                                    ui.painter().circle_filled(dot_c, 9.0, Color32::from_rgba_unmultiplied(r, g, b, 46));
                                    ui.painter().circle_filled(dot_c, 6.5, base_c);
                                    ui.painter().circle_filled(
                                        Pos2::new(dot_c.x - 2.0, dot_c.y - 2.0),
                                        1.8,
                                        Color32::from_white_alpha(120),
                                    );
                                    ui.painter().circle_stroke(dot_c, 6.5, Stroke::new(0.8_f32, Color32::from_white_alpha(105)));
                                } else {
                                    ui.painter().circle_stroke(dot_c, 6.0, Stroke::new(1.0_f32, pal.text_muted));
                                    ui.painter().line_segment(
                                        [Pos2::new(dot_c.x - 4.0, dot_c.y + 4.0), Pos2::new(dot_c.x + 4.0, dot_c.y - 4.0)],
                                        Stroke::new(1.0_f32, pal.text_muted),
                                    );
                                }
                                ui.painter().text(
                                    Pos2::new(rect.center().x, rect.bottom() - 8.5),
                                    egui::Align2::CENTER_CENTER,
                                    opt.label,
                                    egui::FontId::proportional(10.5),
                                    pal.text_primary,
                                );
                                if resp.hovered() {
                                    hovered_makeup = Some((opt.label, opt.value));
                                }
                                if resp.clicked() {
                                    chosen = Some(opt.value);
                                }
                            }
                        });
                        ui.add_space(3.0);
                    }

                    if let Some((opt_label, val)) = hovered_makeup {
                        let key = format!("makeup:{}:{:.0}", cat.choice_key, val);
                        if self.hover_preview.as_ref().map(|h| h.key.as_str()) == Some(key.as_str()) {
                            self.hover_preview_seen_this_frame = true;
                        } else if let Some(p) = self.photo() {
                            let mut preview_p = p.params.clone();
                            if val <= 0.0 {
                                preview_p.other.remove(cat.choice_key);
                            } else {
                                set_param(&mut preview_p, cat.choice_key, val);
                                let existing_deg = effective_param(&preview_p, cat.degree_key);
                                if existing_deg <= 0.0 {
                                    set_param(&mut preview_p, cat.degree_key, panel::default_of(cat.degree_key));
                                }
                            }
                            self.note_hover_preview(key, format!("{} · {}", cat.label, opt_label), preview_p, None);
                        }
                    }

                    if let Some(val) = chosen {
                        self.clear_hover_preview();
                        self.select_makeup_option(cat.choice_key, cat.degree_key, cat.label, val);
                    }

                    // Degree slider gated on active choice > 0
                    ui.add_space(4.0);
                    let active_choice = self
                        .photo()
                        .map(|p| effective_param(&p.params, cat.choice_key))
                        .unwrap_or(0.0);
                    ui.add_enabled_ui(active_choice > 0.0, |ui| {
                        self.param_slider_labeled(ui, cat.degree_key, cat.degree_label);
                    });
                },
            );
            if reset {
                self.edit_current("复位妆容调整", false, |p| {
                    reset_group(&mut p.params, 6);
                });
                self.status = "已复位「妆容调整」".into();
            }
            if self.focus_group == Some(6) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 头发调整 (stray_hairs + hidden hair_color_* in collapsible expander) ---
        const HAIR_KEYS: &[&str] = &["stray_hairs", "hair_color_choice", "hair_color_degree"];
        if query.is_empty() || "头发调整".contains(&query) || HAIR_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
            let changed = self
                .photo()
                .map(|p| {
                    HAIR_KEYS
                        .iter()
                        .filter(|k| (effective_param(&p.params, k) - panel::default_of(k)).abs() > 1e-6)
                        .count()
                })
                .unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(7);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_hair",
                "头发调整",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    if Self::key_matches("stray_hairs", &query) {
                        self.param_slider(ui, "stray_hairs");
                    }
                    ui.add_space(3.0);
                    let pal = theme::current(ui.ctx());
                    egui::CollapsingHeader::new(egui::RichText::new("染发（进阶）").size(11.5).color(pal.text_secondary))
                        .default_open(!query.is_empty() || self.focus_group == Some(7))
                        .show(ui, |ui| {
                            let cur = self
                                .photo()
                                .map(|p| effective_param(&p.params, "hair_color_choice"))
                                .unwrap_or(0.0);
                            let mut picked = None;
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                for (lbl, val) in panel::HAIR_COLOR_OPTIONS {
                                    let sel = (cur - *val).abs() < 0.5;
                                    let btn = egui::Button::new(
                                        egui::RichText::new(*lbl)
                                            .size(11.0)
                                            .color(pal.text_primary),
                                    )
                                    .fill(if sel { pal.accent_glass } else { pal.glass_card_bg })
                                    .stroke(Stroke::new(1.0_f32, if sel { pal.accent_border } else { pal.glass_border }));
                                    if ui.add(btn).clicked() {
                                        picked = Some(*val);
                                    }
                                }
                            });
                            if let Some(val) = picked {
                                self.select_makeup_option("hair_color_choice", "hair_color_degree", "染发", val);
                            }
                            ui.add_space(4.0);
                            let active = self
                                .photo()
                                .map(|p| effective_param(&p.params, "hair_color_choice"))
                                .unwrap_or(0.0)
                                > 0.0;
                            ui.add_enabled_ui(active, |ui| {
                                self.param_slider(ui, "hair_color_degree");
                            });
                        });
                },
            );
            if reset {
                self.edit_current("复位头发调整", false, |p| {
                    for k in HAIR_KEYS {
                        p.params.other.remove(*k);
                    }
                });
                self.status = "已复位「头发调整」".into();
            }
            if self.focus_group == Some(7) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 液化 (Group 13 quick controls) ---
        if query.is_empty() || ["液化", "liquify", "冻结", "解冻", "保护", "旋转", "左旋", "右旋", "左推", "平滑"].iter().any(|s| s.contains(&query)) {
            let strokes = self.photo().map(|p| p.liquify.total_count()).unwrap_or(0);
            let force = self.focus_group == Some(13) || self.brush_mode || !query.is_empty();
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_liquify",
                "液化工具",
                None,
                strokes,
                false,
                force,
                |ui| {
                    self.liquify_controls_inner(ui);
                },
            );
            if reset {
                self.edit_current("清空液化", false, |p| p.liquify.clear_warp());
                self.status = "已清空液化笔触".into();
            }
            if self.focus_group == Some(13) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }
    }

    fn face_selector_bar(&mut self, ui: &mut egui::Ui) {
        widgets::darkbox_frame(ui, |ui| {
            let (label, has_photo, faces_len, active_idx) = match self.photo() {
                None => ("未导入图片".to_string(), false, 0usize, None),
                Some(p) => {
                    let n = p.detected_faces.len();
                    let text = if self.faces_task.is_some() {
                        "正在识别人脸…".to_string()
                    } else if n == 0 {
                        if p.faces_probed {
                            "未检测到人脸".to_string()
                        } else {
                            "待识别人脸".to_string()
                        }
                    } else if n == 1 {
                        "识别到 1 张人脸".to_string()
                    } else {
                        let cur = p.active_face_idx.map(|i| i + 1).unwrap_or(1);
                        format!("识别到 {n} 人（当前 #{cur}）")
                    };
                    (text, true, n, p.active_face_idx)
                }
            };
            let pal = theme::current(ui.ctx());
            ui.horizontal(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                theme::draw_icon(
                    ui.painter(),
                    icon_rect.center(),
                    14.0,
                    Icon::Face,
                    if faces_len > 0 { pal.accent } else { pal.text_muted },
                );
                ui.label(egui::RichText::new(label).size(11.5).color(pal.text_primary));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn_label = if self.face_select_mode { "完成选择" } else { "选择人脸" };
                    let btn = egui::Button::new(
                        egui::RichText::new(btn_label)
                            .size(11.0)
                            .color(if self.face_select_mode { pal.accent_hover } else { pal.text_primary }),
                    )
                    .stroke(Stroke::NONE)
                    .fill(if self.face_select_mode { pal.accent_glass } else { pal.glass_card_bg });
                    if ui
                        .add_enabled(has_photo, btn)
                        .on_hover_text("检测画面中的人脸并在画布上点击切换目标人脸锚点（Esc 退出）")
                        .clicked()
                    {
                        self.face_select_mode = !self.face_select_mode;
                        if self.face_select_mode {
                            self.brush_mode = false;
                            self.anchor_mode = false;
                            self.show_original = false;
                            self.split_ab = false;
                            self.start_faces_detect();
                        }
                    }
                });
            });
            if faces_len > 1 {
                ui.add_space(4.0);
                let mut pick_face = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for i in 0..faces_len {
                        let sel = active_idx == Some(i);
                        let b = egui::Button::new(egui::RichText::new(format!("人脸 {}", i + 1)).size(10.5))
                            .fill(if sel { pal.accent_glass } else { pal.glass_card_bg })
                            .stroke(Stroke::new(1.0_f32, if sel { pal.accent_border } else { pal.glass_border }));
                        if ui.add(b).clicked() {
                            pick_face = Some(i);
                        }
                    }
                });
                if let Some(idx) = pick_face {
                    self.select_detected_face(idx);
                }
            }
        });
    }

    pub(crate) fn apply_group_preset(&mut self, preset: &panel::GroupPreset) {
        if let Some(photo) = self.photos.get_mut(self.current) {
            let before = photo.snapshot(preset.name);
            photo.history.push(before);
            for (name, value) in preset.values {
                set_param(&mut photo.params, name, *value);
            }
            photo.mark_recipe_dirty();
            self.autosave_dirty_at = Some(std::time::Instant::now());
            self.status = format!("已应用预设「{}」", preset.name);
        }
    }

    pub(crate) fn select_makeup_option(
        &mut self,
        choice_key: &str,
        degree_key: &str,
        label: &str,
        choice_val: f32,
    ) {
        if let Some(photo) = self.photos.get_mut(self.current) {
            let before = photo.snapshot(label);
            photo.history.push(before);
            if choice_val <= 0.0 {
                photo.params.other.remove(choice_key);
            } else {
                set_param(&mut photo.params, choice_key, choice_val);
                let existing_deg = photo
                    .params
                    .other
                    .get(degree_key)
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0) as f32;
                if existing_deg <= 0.0 {
                    set_param(&mut photo.params, degree_key, panel::default_of(degree_key));
                }
            }
            photo.mark_recipe_dirty();
            self.autosave_dirty_at = Some(std::time::Instant::now());
        }
    }

    // -----------------------------------------------------------------------
    // 2. 色彩调整 (Color) — Histogram + LUT + AI Color Match + Basic + Curves + HSL + Color Grading + Detail + Effects + Calibration
    // -----------------------------------------------------------------------

    fn color_sections(&mut self, ui: &mut egui::Ui) {
        let query = self.panel_query.trim().to_lowercase();
        if query.is_empty() || ["专业显影","工作空间","线性曝光","线性色度","宽色域","相机标定","色卡","双光源","拍摄光源","屏幕校色","显示器","16 位 psd","16 位 tiff","icc","icm","display p3","adobe rgb","prophoto rgb"].iter().any(|s|s.contains(&query)) {
            self.pro_panel(ui,!query.is_empty());
        }

        if query.is_empty()||["智能祛雾","智能去雾","去雾","祛雾","空气透视","风光"].iter().any(|s|s.contains(&query)){
            let active=self.photo().is_some_and(|p|p.params.light_defog>0.);
            let force=!query.is_empty()||self.focus_group==Some(24);
            let (_,reset,_)=widgets::section_header_with_reset(ui,"defog","智能祛雾",None,usize::from(active),true,force,|ui|{
                if self.photo().is_none(){ui.weak("请先导入一张照片");return;}
                self.param_slider_labeled(ui,"light_defog","祛雾力度");
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(!self.ai_running()&&self.ai_pending.is_none()&&self.layer_scope.is_none(),egui::Button::new("一键祛雾")).clicked(){self.dehaze_trial();}
                    if ui.small_button("风光修图…").clicked(){self.scenic_panel=true;self.ai_skill="landscape".into();self.show_ai_controls=true;}
                });
                ui.weak("保护天空与高光。雾林和逆光场景可保留少量雾感。");
            });
            if reset&&active{self.edit_current("复位智能祛雾",false,|p|p.params.light_defog=0.);}
            ui.add_space(4.);
        }
        // Live RGB+Luma Histogram matching legacy #combined-histogram
        if query.is_empty() {
            let hist = self.photos.get(self.current).and_then(|p| p.histogram.as_ref());
            crate::histogram::show(ui, hist, &mut self.histogram_channels);
        }
        self.check_sync_follow();
        if self.auto_sync.is_some()||!self.selected.is_empty(){
            let count=self.selected.iter().filter(|&&id| self.photo().is_some_and(|p|p.id!=id)).count();
            let mut follow=self.auto_sync.is_some();
            if ui.add_enabled(count>0&&self.hidden_selected_count()==0,egui::Checkbox::new(&mut follow,format!("跟随调色 · 已选 {count} 张")))
                .on_hover_text("只同步刚改动的基础调色、HSL、细节、光影和校准滑杆。切换照片或更改选择后停止，可逐张撤销。")
                .on_disabled_hover_text("请用 Ctrl 多选目标照片，并排除隐藏项").changed(){
                self.set_sync_follow(follow);
            }
        }
        if query.is_empty() || "示波器 矢量 rgb 波形 裁切警告".contains(&query){
            if ui.checkbox(&mut self.scopes.open,"示波器与曝光警告").changed() {ui.ctx().request_repaint();}
            self.scopes_panel(ui);
            ui.add_space(6.0);
        }

        if query.is_empty() || "raw 显影 白平衡 dcp 母版".contains(&query){ self.raw_panel(ui); }

        // --- 滤镜 (Group 14) ---
        if query.is_empty() || "滤镜".contains(&query) || Self::key_matches("cube_intensity", &query) {
            let changed = self
                .photo()
                .map(|p| usize::from(!p.cube_name.is_empty()) + usize::from((p.params.cube_intensity - 100.0).abs() > 1e-4))
                .unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(14);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_lut",
                "滤镜",
                None,
                changed,
                false,
                force,
                |ui| {
                    self.cube_panel_inner(ui);
                },
            );
            if reset {
                self.edit_current("复位滤镜", false, |p| {
                    p.cube = None;
                    p.cube_path = None;
                    p.cube_name.clear();
                    p.params.cube_intensity = 100.0;
                });
                self.status = "已复位「滤镜」".into();
            }
            if self.focus_group == Some(14) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- AI仿色 (Group 3, lives in 色彩调整 in legacy!) ---
        const CM_KEYS: &[&str] = &[
            "color_match_strength",
            "color_match_tone",
            "color_match_color",
            "color_match_use_regions",
        ];
        if query.is_empty() || "ai仿色".contains(&query) || "仿色".contains(&query) || CM_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 3, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(3);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_color_match",
                "AI仿色",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    self.reference_ui(ui);
                    widgets::darkbox_frame(ui, |ui| {
                        let prev_strength = self
                            .photo()
                            .map(|p| effective_param(&p.params, "color_match_strength"))
                            .unwrap_or(0.0);
                        let moved = self.param_slider(ui, "color_match_strength");
                        let cur_strength = self
                            .photo()
                            .map(|p| effective_param(&p.params, "color_match_strength"))
                            .unwrap_or(0.0);
                        // Initialize absent tone/color/use_regions defaults when user first enables color match
                        if moved && prev_strength <= 0.0 && cur_strength > 0.0 {
                            if let Some(p) = self.photos.get_mut(self.current) {
                                for (k, def) in [
                                    ("color_match_tone", 30.0f32),
                                    ("color_match_color", 80.0f32),
                                    ("color_match_use_regions", 1.0f32),
                                ] {
                                    if !p.params.other.contains_key(k) {
                                        set_param(&mut p.params, k, def);
                                    }
                                }
                            }
                        }
                        let active = cur_strength.trunc() > 0.0;
                        ui.add_enabled_ui(active, |ui| {
                            self.param_slider(ui, "color_match_tone");
                            self.param_slider(ui, "color_match_color");
                            let mut use_regions = self
                                .photo()
                                .map(|p| effective_param(&p.params, "color_match_use_regions") > 0.5)
                                .unwrap_or(true);
                            if ui
                                .checkbox(&mut use_regions, "分区保护（肤色/背景独立匹配）")
                                .changed()
                            {
                                self.edit_current("AI仿色分区保护", false, |p| {
                                    set_param(&mut p.params, "color_match_use_regions", if use_regions { 1.0 } else { 0.0 });
                                });
                            }
                        });
                    });
                },
            );
            if reset {
                self.edit_current("复位AI仿色", false, |p| {
                    reset_group(&mut p.params, 3);
                });
                self.status = "已复位「AI仿色」".into();
            }
            if self.focus_group == Some(3) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        self.image_layers(ui,&query);
        self.local_adjustments(ui, &query);

        // --- 基础调色 (Group 15, exact legacy 11-slider order, default open) ---
        const BASIC_KEYS: &[&str] = &[
            "sewen_c",
            "sediao_c",
            "exposure_c",
            "brightness_c",
            "contrast_c",
            "highlight_c",
            "shadow_c",
            "white_c",
            "black_c",
            "natural_saturation_c",
            "saturation_c",
        ];
        if query.is_empty() || "基础调色".contains(&query) || BASIC_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 15, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(15);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_basic",
                "基础调色",
                None,
                changed,
                true,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    for k in BASIC_KEYS {
                        if Self::key_matches(k, &query) {
                            self.param_slider(ui, k);
                        }
                    }
                },
            );
            if reset {
                self.edit_current("复位基础调色", false, |p| {
                    reset_group(&mut p.params, 15);
                });
                self.status = "已复位「基础调色」".into();
            }
            if self.focus_group == Some(15) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 曲线 (Group 16) ---
        if query.is_empty() || "曲线".contains(&query) || "curve".contains(&query) {
            let changed = self
                .photo()
                .map(|p| usize::from(!p.params.curve_state.trim().is_empty()))
                .unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(16);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_curve",
                "曲线",
                None,
                changed,
                false,
                force,
                |ui| {
                    self.curve_panel_inner(ui);
                },
            );
            if reset {
                self.edit_current("复位曲线", false, |p| {
                    reset_group(&mut p.params, 16);
                });
                self.status = "已复位「曲线」".into();
            }
            if self.focus_group == Some(16) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- HSL (Group 17: 3 segmented tabs x 8 color-accented sliders) ---
        let hsl_match = query.is_empty()
            || "hsl".contains(&query)
            || panel::HSL_TAB_KEYS.iter().flatten().any(|k| Self::key_matches(k, &query));
        if hsl_match {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 17, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(17);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_hsl",
                "HSL",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    if query.is_empty() {
                        widgets::segmented_tabs(ui, &panel::HSL_TAB_LABELS, &mut self.hsl_tab);
                        ui.add_space(5.0);
                        for k in panel::HSL_TAB_KEYS[self.hsl_tab.min(2)] {
                            self.param_slider(ui, k);
                        }
                    } else {
                        for (ti, tab) in panel::HSL_TAB_KEYS.iter().enumerate() {
                            for k in tab {
                                if Self::key_matches(k, &query) {
                                    let lbl = format!("{} · {}", panel::HSL_TAB_LABELS[ti], panel::describe(k).0);
                                    self.param_slider_labeled(ui, k, &lbl);
                                }
                            }
                        }
                    }
                },
            );
            if reset {
                self.edit_current("复位HSL", false, |p| {
                    reset_group(&mut p.params, 17);
                });
                self.status = "已复位「HSL」".into();
            }
            if self.focus_group == Some(17) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 颜色分级 (Group 18) ---
        if query.is_empty() || "颜色分级".contains(&query) || "分级".contains(&query) || "cg_".contains(&query) {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 18, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(18);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_grade",
                "颜色分级",
                None,
                changed,
                false,
                force,
                |ui| {
                    let Some(photo) = self.photos.get_mut(self.current) else {
                        ui.weak("导入图片后可调节");
                        return;
                    };
                    let before_snap = photo.snapshot("颜色分级");
                    let out = crate::color_wheel::show(ui, &mut photo.params);
                    if out.drag_started {
                        photo.history.begin_drag(before_snap.clone());
                    }
                    if out.changed {
                        if out.discrete {
                            photo.history.push(before_snap);
                        }
                        photo.mark_recipe_dirty();
                        self.last_edit_at = Some(std::time::Instant::now());
                        self.autosave_dirty_at = Some(std::time::Instant::now());
                    }
                    if out.drag_stopped {
                        let now = photo.snapshot("颜色分级");
                        photo.history.end_drag(&now);
                    }
                },
            );
            if reset {
                self.edit_current("复位颜色分级", false, |p| {
                    reset_group(&mut p.params, 18);
                });
                self.status = "已复位「颜色分级」".into();
            }
            if self.focus_group == Some(18) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 细节 ---
        const TEXTURE_KEYS: &[&str] = &["detail_texture", "detail_moire"];
        const SHARP_KEYS: &[&str] = &[
            "detail_sharp_amount",
            "detail_sharp_radius",
            "detail_sharp_detail",
            "detail_sharp_mask",
        ];
        const NOISE_KEYS: &[&str] = &[
            "detail_noise_luminance",
            "detail_noise_detail",
            "detail_noise_contrast",
            "detail_noise_color",
            "detail_noise_smoothness",
        ];
        if query.is_empty()
            || "细节".contains(&query)
            || "锐化".contains(&query)
            || "降噪".contains(&query)
            || SHARP_KEYS.iter().chain(NOISE_KEYS.iter()).chain(TEXTURE_KEYS).any(|k| Self::key_matches(k, &query))
        {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 19, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(19);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_detail",
                "细节",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    for k in TEXTURE_KEYS {
                        if query.is_empty() || "细节".contains(&query) || Self::key_matches(k, &query) {
                            self.param_slider(ui, k);
                        }
                    }
                    if query.is_empty() || "锐化".contains(&query) || SHARP_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
                        widgets::sub_label(ui, "锐化", None);
                        for k in SHARP_KEYS {
                            if Self::key_matches(k, &query) || "锐化".contains(&query) {
                                self.param_slider(ui, k);
                            }
                        }
                    }
                    if query.is_empty() || "降噪".contains(&query) || NOISE_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
                        widgets::sub_label(ui, "降噪", None);
                        for k in NOISE_KEYS {
                            if Self::key_matches(k, &query) || "降噪".contains(&query) {
                                self.param_slider(ui, k);
                            }
                        }
                    }
                },
            );
            if reset {
                self.edit_current("复位细节", false, |p| {
                    reset_group(&mut p.params, 19);
                });
                self.status = "已复位「细节」".into();
            }
            if self.focus_group == Some(19) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 效果 (Group 20) ---
        const GRAIN_KEYS: &[&str] = &["effects_grain_amount", "effects_grain_size", "effects_grain_roughness"];
        let light_keys = lumacore::lighting::KEYS;
        let show_all = query.is_empty() || "光影效果".contains(&query) || "光线复查".contains(&query);
        let sections = [
            ("原光层次",&light_keys[11..12]),
            ("五官定向补光",lumacore::lighting::FACE_KEYS),
            ("人物与背景分光",lumacore::lighting::SPLIT_KEYS),
            ("参考光线匹配",lumacore::lighting::MATCH_KEYS),
            ("光影重塑",&light_keys[..5]), ("柔光与发光",&light_keys[5..8]),
            ("空气感与暗角",&light_keys[8..11]), ("颗粒",GRAIN_KEYS),
        ];
        if show_all || sections.iter().any(|(title,keys)| title.contains(&query) || keys.iter().any(|k| Self::key_matches(k, &query))) {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 20, &query)+usize::from(p.params.light_profile.is_some())).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(20);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_effects",
                "光影效果",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    if ui.add_sized([ui.available_width(),26.],egui::Button::new("光线复查  ·  对照三处明暗")).clicked(){
                        self.start_light_review();
                    }
                    for (title,keys) in sections {
                        let section = show_all || title.contains(&query);
                        if !section && !keys.iter().any(|k|Self::key_matches(k,&query)) {continue;}
                        if show_all && matches!(title,"五官定向补光"|"人物与背景分光"|"参考光线匹配") {
                            if title=="五官定向补光" {
                                ui.add_space(5.);
                                widgets::segmented_tabs(ui,&["五官补光","人物背景","参考光线"],&mut self.light_tab);
                            }
                            if ["五官定向补光","人物与背景分光","参考光线匹配"].get(self.light_tab)!=Some(&title) {continue;}
                        }
                        if title!="原光层次" {widgets::sub_label(ui, title, None);}
                        if self.portrait_lighting_ui(ui,title,keys,section,&query) { continue; }
                        if title=="光影重塑" {
                            ui.weak("方向 0° 从右侧照入，90° 从上方照入");
                        }
                        for key in keys {
                            if section || Self::key_matches(key,&query) { self.param_slider(ui,key); }
                        }
                    }
                },
            );
            if reset {
                self.edit_current("复位效果", false, |p| {
                    reset_group(&mut p.params, 20);
                });
                self.status = "已复位「效果」".into();
            }
            if self.focus_group == Some(20) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }

        // --- 校准 (Group 21: RGB Primary 6 sliders) ---
        const CAL_KEYS: &[&str] = &[
            "cal_red_hue",
            "cal_red_sat",
            "cal_green_hue",
            "cal_green_sat",
            "cal_blue_hue",
            "cal_blue_sat",
        ];
        if query.is_empty() || "校准".contains(&query) || CAL_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
            let changed = self.photo().map(|p| changed_in_group(&p.params, 21, &query)).unwrap_or(0);
            let force = !query.is_empty() || self.focus_group == Some(21);
            let (_, reset, header_resp) = widgets::section_header_with_reset(
                ui,
                "sec_cal",
                "校准",
                None,
                changed,
                false,
                force,
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    widgets::sub_label(ui, "红原色", None);
                    if Self::key_matches("cal_red_hue", &query) {
                        self.param_slider_labeled(ui, "cal_red_hue", "色相");
                    }
                    if Self::key_matches("cal_red_sat", &query) {
                        self.param_slider_labeled(ui, "cal_red_sat", "饱和度");
                    }
                    widgets::sub_label(ui, "绿原色", None);
                    if Self::key_matches("cal_green_hue", &query) {
                        self.param_slider_labeled(ui, "cal_green_hue", "色相");
                    }
                    if Self::key_matches("cal_green_sat", &query) {
                        self.param_slider_labeled(ui, "cal_green_sat", "饱和度");
                    }
                    widgets::sub_label(ui, "蓝原色", None);
                    if Self::key_matches("cal_blue_hue", &query) {
                        self.param_slider_labeled(ui, "cal_blue_hue", "色相");
                    }
                    if Self::key_matches("cal_blue_sat", &query) {
                        self.param_slider_labeled(ui, "cal_blue_sat", "饱和度");
                    }
                },
            );
            if reset {
                self.edit_current("复位校准", false, |p| {
                    reset_group(&mut p.params, 21);
                });
                self.status = "已复位「校准」".into();
            }
            if self.focus_group == Some(21) {
                header_resp.scroll_to_me(Some(egui::Align::TOP));
            }
        }
    }

    // -----------------------------------------------------------------------
    // 3. 滤镜列表 (Dedicated Filters Browser)
    // -----------------------------------------------------------------------

    fn filters_tab_panel(&mut self, ui: &mut egui::Ui) {
        widgets::darkbox_frame(ui, |ui| {
            self.cube_panel_inner(ui);
        });
        ui.add_space(6.0);
        use lumacore::cube::classic;
        ui.horizontal(|ui|{
            ui.strong(format!("经典 LUT  ·  {}",classic::looks().len()));
            if let Some(look)=self.photo().and_then(|p|p.cube_path.as_deref()).and_then(classic::from_path){
                if ui.small_button("导出 .cube…").on_hover_text("导出原强度色表，自动避开同名文件").clicked(){
                    if let Some(path)=rfd::FileDialog::new().add_filter("3D LUT",&["cube"]).set_file_name(format!("{}.cube",look.id)).save_file(){
                        self.note(match look.export(&path){Ok(out)=>format!("已导出 {}",out.display()),Err(e)=>e});
                    }
                }
            }
        });
        if widgets::segmented_tabs(ui, &["全部", "富士", "柯达", "其他"], &mut self.lut_brand) {
            self.lut_family = 0;
            self.lut_search.clear();
        }
        let families = ["全部类型","机内拟色","反转片","负片","黑白","电影","创意","扩展包"];
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("classic-family").width(79.)
                .selected_text(families[self.lut_family]).show_ui(ui, |ui| {
                    for (i, name) in families.into_iter().enumerate() {
                        ui.selectable_value(&mut self.lut_family, i, name);
                    }
                });
            let clear = !self.lut_search.is_empty() || self.lut_family != 0;
            let width = ui.available_width() - if clear { 42. } else { 0. };
            ui.add(egui::TextEdit::singleline(&mut self.lut_search)
                .hint_text("CC、NC、Portra、500T").desired_width(width.max(72.)));
            if clear && ui.small_button("清空").clicked() {
                self.lut_search.clear();
                self.lut_family = 0;
            }
        });
        let cur_name = self.photo().map(|p| p.cube_name.clone()).unwrap_or_default();
        let has_photo = self.photo().is_some();
        let tile_w = ((ui.available_width() - 8.0) * 0.5).max(88.0);
        let portrait = self.photo().is_some_and(|p| p.base.h > p.base.w);
        let tile_h = if portrait { tile_w.clamp(100., 158.) + PRESET_CAPTION_H } else { 104. };
        let selected = self.photo().and_then(|p| p.cube_path.clone());
        let mut term = self.lut_search.trim().to_lowercase();
        // "NC" in the Kodak tab specifically refers to Portra Natural Color.
        if self.lut_brand == 2 && term == "nc" {
            term = "kodak nc".into();
        }
        let mut luts = self.catalog.luts.iter().filter(|lut| {
            let info = classic::from_path(&lut.path);
            let family = info.map_or("扩展包", |l| l.family.as_str());
            let brand = match info.map(|l| l.brand.as_str()) {
                Some("Fujifilm") => 1,
                Some("Kodak") => 2,
                _ => 3,
            };
            (self.lut_brand == 0 || self.lut_brand == brand)
                && (self.lut_family == 0 || family == families[self.lut_family])
                && (term.is_empty() || info.map_or_else(
                    || format!("{} {}",lut.id,lut.name).to_lowercase().contains(&term),
                    |l|l.matches(&term)))
        }).cloned().collect::<Vec<_>>();
        // Start with everyday film stocks, then keep each family in catalogue order.
        let featured = ["fuji-classic-chrome","fuji-classic-neg","fuji-nostalgic-neg",
            "portra-400","portra-800","gold-200","vision3-250d-2383","vision3-500t-2383",
            "ektar-100","kodachrome-64","fuji-eterna","fuji-reala-ace","provia-100f","velvia-50"];
        luts.sort_by_key(|l| featured.iter().position(|&id|id == l.id).unwrap_or(usize::MAX));
        ui.small(format!("{} 款 · 悬停试色，单击应用，上方调强度",luts.len()));
        ui.add_space(4.);

        // Build unified list: Original + catalog LUTs in 2-column real-photo thumbnail grid
        let mut clicked_original = false;
        let mut clicked_lut: Option<lumacore::pack::CatalogLut> = None;
        let mut hovered_lut: Option<Option<lumacore::pack::CatalogLut>> = None;
        self.visible_lut_keys.clear();

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);

            // Use the same framing for the unfiltered comparison and each look.
            let orig_sel = cur_name.is_empty();
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new(tile_w, tile_h),
                if has_photo { Sense::click() } else { Sense::hover() },
            );
            Self::paint_photo_preset_card(
                ui,
                "lut:original",
                rect,
                self.preset_thumbs.get("lut:original"),
                "无滤镜",
                None,
                orig_sel,
                resp.hovered(),
                has_photo,
                false,
            );
            if has_photo && resp.hovered() {
                hovered_lut = Some(None);
            }
            if has_photo && resp.clicked() {
                clicked_original = true;
            }

            // Catalog LUT cards
            for lut in &luts {
                let sel=selected.as_ref()==Some(&lut.path);
                let thumb_key = format!("lut:{}:{}", lut.pack,lut.id);
                let (rect, resp) = ui.allocate_exact_size(
                    Vec2::new(tile_w, tile_h),
                    if has_photo { Sense::click() } else { Sense::hover() },
                );
                if ui.is_rect_visible(rect) { self.visible_lut_keys.push(thumb_key.clone()); }
                Self::paint_photo_preset_card(
                    ui,
                    &thumb_key,
                    rect,
                    self.preset_thumbs.get(&thumb_key),
                    &lut.name,
                    Some(classic::from_path(&lut.path).map_or("扩展", |s| match s.brand.as_str() {
                        "Fujifilm" => "富士", "Kodak" => "柯达", _ => s.family.as_str()
                    })),
                    sel,
                    resp.hovered(),
                    has_photo,
                    false,
                );
                if let Some(info)=classic::from_path(&lut.path){
                    let alias = info.aliases.get(1).filter(|_|info.family=="机内拟色" && info.aliases.len()>=3)
                        .filter(|v|v.is_ascii()).map_or("",String::as_str);
                    resp.clone().on_hover_text(format!("{}  {}  {}\n{} · 建议 {}%\n{}",
                        info.brand,info.name,alias,info.family,info.intensity,info.description));
                }
                if has_photo && !sel && resp.hovered() {
                    hovered_lut = Some(Some(lut.clone()));
                }
                if has_photo && !sel && resp.clicked() {
                    clicked_lut = Some(lut.clone());
                }
            }
        });

        if let Some(hlut) = hovered_lut {
            match hlut {
                None => {
                    let key = "lut_hover:original".to_string();
                    if self.hover_preview.as_ref().map(|h| h.key.as_str()) == Some(key.as_str()) {
                        self.hover_preview_seen_this_frame = true;
                    } else if let Some(p) = self.photo() {
                        self.note_hover_preview(key, "原图（无滤镜）".into(), p.params.clone(), None);
                    }
                }
                Some(lut) => {
                    let key = format!("lut_hover:{}:{}",lut.pack,lut.id);
                    if self.hover_preview.as_ref().map(|h| h.key.as_str()) == Some(key.as_str()) {
                        self.hover_preview_seen_this_frame = true;
                    } else if let Some(p) = self.photo() {
                        if let Ok(table) = CubeLut::load(&lut.path) {
                            let mut preview_p = p.params.clone();
                            preview_p.cube_intensity = lut.intensity;
                            self.note_hover_preview(key, format!("滤镜 · {}", lut.name), preview_p, Some(Arc::new(table)));
                        }
                    }
                }
            }
        }

        if clicked_original {
            self.clear_hover_preview();
            self.edit_current("清除滤镜", false, |p| {
                p.cube = None;
                p.cube_path = None;
                p.cube_name.clear();
            });
            self.status = "已恢复原图（无滤镜）".into();
        } else if let Some(lut) = clicked_lut {
            self.clear_hover_preview();
            match CubeLut::load(&lut.path) {
                Ok(table) => {
                    let name = lut.name.clone();
                    let intensity = lut.intensity;
                    self.edit_current(&name, false, |p| {
                        p.cube = Some(Arc::new(table));
                        p.cube_path = Some(lut.path.clone());
                        p.cube_name = name.clone();
                        p.params.cube_intensity = intensity;
                    });
                    self.status = format!("已套用滤镜「{}」", lut.name);
                }
                Err(e) => self.note(format!("滤镜读取失败：{e}")),
            }
        }

        if luts.is_empty() {
            ui.add_space(6.0);
            ui.weak("没有匹配的滤镜。切回全部品牌或清空筛选，也可拖入 .cube 文件。");
        }
    }

    // -----------------------------------------------------------------------
    // 4. 背景编辑 (Background Edit: ID Photo Swatches + Background Blemish)
    // -----------------------------------------------------------------------

    fn background_sections(&mut self, ui: &mut egui::Ui) {
        let query = self.panel_query.trim().to_lowercase();
        if self.photo().is_some() && "Gemini 重建背景".to_lowercase().contains(&query)
            && ui.button("Gemini 重建背景…").clicked(){
            self.portrait_edit(crate::subscription::Portrait::Background,None);
        }
        if self.photo().is_some() && ["创意布景","生成式换天","换天气","天空","背景"].iter().any(|s|s.contains(&query)) {
            ui.horizontal(|ui| {
                let width=(ui.available_width()-theme::GAP)*0.5;
                ui.spacing_mut().item_spacing.x=theme::GAP;
                for (name,shape,invert,prompt) in [
                    ("创意布景…",lumacore::local::Shape::Matte,true,"a softly lit botanical garden, soft green foliage, natural photographic bokeh"),
                    ("生成式换天…",lumacore::local::Shape::Sky,false,"dramatic sunset sky, golden clouds in the distance, realistic landscape photography"),
                ] {
                    if ui.add_sized([width,theme::CONTROL_H],egui::Button::new(name)).clicked() {
                        self.studio_selection(ui.ctx(),lumacore::local::LocalLayer{shape,invert,edge_feather:2.,..Default::default()},prompt);
                    }
                }
            });
        }
        if Self::key_matches("bg_depth_blur", &query) || ["人像景深","镜头虚化","移轴","径向","深度","光斑","焦点"].iter().any(|k|k.contains(&query))
            || lumacore::bg::LENS_KEYS.iter().any(|key|Self::key_matches(key,&query))
        {
            let changed = self.photo().map_or(0,|p| lumacore::bg::LENS_KEYS.iter().copied()
                .chain(["bg_depth_blur"]).filter(|k|(effective_param(&p.params,k)-panel::default_of(k)).abs()>1e-5).count());
            let (body, reset, _) = widgets::section_header_with_reset(
                ui, "sec_depth", "镜头虚化", None, changed, true,
                !query.is_empty() || self.focus_group == Some(4),
                |ui| {
                    if self.photo().is_none() { ui.weak("导入图片后可调节"); return; }
                    let mut mode=self.photo().unwrap().params.get_f32("bg_focus_mode").round().clamp(0.,3.) as usize;
                    if widgets::segmented_tabs(ui,&["人像","径向","移轴","深度"],&mut mode) {
                        self.edit_current("切换对焦方式",false,|p| {p.params.set_f32("bg_focus_mode",mode as f32);});
                        self.lens_focus_photo=None;
                    }
                    let available=match mode {
                        0=>crate::runtime::ModelRegistry::global().bg_model.is_some(),
                        3=>lumacore::bg::depth_model().is_some(),
                        _=>true,
                    };
                    if !available {
                        ui.colored_label(theme::current(ui.ctx()).status_err, if mode==3 { "缺少 depth_anything_v2_small.onnx" } else { "缺少 bgclxc.onnx" });
                    }
                    ui.weak(match mode {
                        0=>"保留人物，柔化背景",
                        1=>"焦点周围保持清晰，向外渐变虚化",
                        2=>"沿焦平面保持一条清晰带",
                        _=>"按本机估算的相对深度对焦",
                    });
                    ui.add_enabled_ui(available, |ui| self.param_slider(ui, "bg_depth_blur"));
                    if mode>0 {
                        let id=self.photo().unwrap().id;
                        let picking=self.lens_focus_photo==Some(id);
                        ui.horizontal(|ui| {
                            if ui.selectable_label(picking,if picking{"请点击照片 · 取消"}else{"画布点选焦点"}).clicked() {
                                self.lens_focus_photo=(!picking).then_some(id);
                                self.brush_mode=false;
                                self.anchor_mode=false;
                                self.face_select_mode=false;
                                self.show_original=false;
                                self.split_ab=false;
                            }
                            if ui.button("居中").clicked() {
                                self.lens_focus_photo=None;
                                self.edit_current("焦点居中",false,|p| {
                                    p.params.other.remove("bg_focus_x");
                                    p.params.other.remove("bg_focus_y");
                                });
                            }
                        });
                        self.param_slider(ui,"bg_focus_width");
                        self.param_slider(ui,"bg_focus_feather");
                        if mode==2 {self.param_slider(ui,"bg_focus_angle");}
                        egui::CollapsingHeader::new("焦点坐标").show(ui,|ui| {
                            self.param_slider(ui,"bg_focus_x");
                            self.param_slider(ui,"bg_focus_y");
                        });
                    }
                    widgets::sub_label(ui,"光斑形状",None);
                    let mut shape=self.photo().unwrap().params.get_f32("bg_bokeh_shape").round().clamp(0.,4.) as usize;
                    if widgets::segmented_tabs(ui,&["柔和","圆形","五边形","八边形","猫眼"],&mut shape) {
                        self.edit_current("切换光斑形状",false,|p| {p.params.set_f32("bg_bokeh_shape",shape as f32);});
                    }
                    self.param_slider(ui,"bg_bokeh_gain");
                });
            if body.is_none() || reset { self.lens_focus_photo=None; }
            if reset {
                self.edit_current("复位镜头虚化", false, |p| {
                    p.params.other.remove("bg_depth_blur");
                    for key in lumacore::bg::LENS_KEYS {p.params.other.remove(*key);}
                });
            }
        } else {
            self.lens_focus_photo=None;
        }
        const ID_KEYS: &[&str] = &["idphoto_bg_color", "idphoto_edge", "idphoto_opacity"];
        if query.is_empty() || "证件照换背景".contains(&query) || ID_KEYS.iter().any(|k| Self::key_matches(k, &query)) {
            let changed = self
                .photo()
                .map(|p| {
                    ID_KEYS
                        .iter()
                        .filter(|k| (effective_param(&p.params, k) - panel::default_of(k)).abs() > 1e-6)
                        .count()
                })
                .unwrap_or(0);
            let (_, reset, _) = widgets::section_header_with_reset(
                ui,
                "sec_idphoto",
                "证件照换背景",
                None,
                changed,
                true,
                !query.is_empty(),
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    let cur = self
                        .photo()
                        .map(|p| effective_param(&p.params, "idphoto_bg_color").round() as u32)
                        .unwrap_or(0);
                    let pal = theme::current(ui.ctx());
                    let presets = lumacore::bg::BG_PRESETS;
                    let visible_count = if self.idphoto_expanded { presets.len() } else { 12.min(presets.len()) };
                    let tile_w = ((ui.available_width() - 12.0) * 0.25).max(52.0);
                    let mut picked: Option<u32> = None;

                    for row in presets[..visible_count].chunks(4) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for &(choice, name, rgb) in row {
                                let selected = cur == choice;
                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(tile_w, 40.0), Sense::click());
                                let fill = if selected {
                                    pal.accent_glass
                                } else if resp.hovered() {
                                    pal.glass_card_hover
                                } else {
                                    pal.glass_card_bg
                                };
                                let border = if selected { pal.accent_border } else { pal.glass_border };
                                ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
                                ui.painter().rect_stroke(rect, CornerRadius::same(theme::RADIUS), Stroke::new(1.0_f32, border), egui::StrokeKind::Middle);

                                let sw_rect = Rect::from_center_size(
                                    Pos2::new(rect.center().x, rect.top() + 13.0),
                                    Vec2::new(tile_w - 14.0, 14.0),
                                );
                                if choice == 0 {
                                    ui.painter().rect_stroke(sw_rect, CornerRadius::same(theme::INNER_RADIUS), Stroke::new(1.0_f32, pal.text_muted), egui::StrokeKind::Middle);
                                    ui.painter().line_segment([sw_rect.left_bottom(), sw_rect.right_top()], Stroke::new(1.0_f32, pal.text_muted));
                                } else {
                                    ui.painter().rect_filled(sw_rect, CornerRadius::same(theme::INNER_RADIUS), Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                                    ui.painter().rect_stroke(sw_rect, CornerRadius::same(theme::INNER_RADIUS), Stroke::new(0.8_f32, Color32::from_black_alpha(90)), egui::StrokeKind::Middle);
                                }
                                ui.painter().text(
                                    Pos2::new(rect.center().x, rect.bottom() - 8.0),
                                    egui::Align2::CENTER_CENTER,
                                    name,
                                    egui::FontId::proportional(10.0),
                                    pal.text_primary,
                                );
                                if resp.clicked() {
                                    picked = Some(choice);
                                }
                            }
                        });
                        ui.add_space(3.0);
                    }
                    if presets.len() > 12 {
                        let extra = presets.len() - 12;
                        let lbl = if self.idphoto_expanded {
                            "▲ 收起底色".to_string()
                        } else {
                            format!("▼ 展开更多底色 (+{extra})")
                        };
                        if ui.add(egui::Button::new(egui::RichText::new(lbl).size(11.0)).min_size(Vec2::new(ui.available_width(), 24.0))).clicked() {
                            self.idphoto_expanded = !self.idphoto_expanded;
                        }
                    }
                    if let Some(choice) = picked {
                        self.select_idphoto_bg(choice);
                    }

                    ui.add_space(6.0);
                    let active = self
                        .photo()
                        .map(|p| effective_param(&p.params, "idphoto_bg_color").round() as u32 > 0)
                        .unwrap_or(false);
                    ui.add_enabled_ui(active, |ui| {
                        self.param_slider(ui, "idphoto_edge");
                        self.param_slider(ui, "idphoto_opacity");
                    });
                },
            );
            if reset {
                self.edit_current("复位证件照换背景", false, |p| {
                    for k in ID_KEYS {
                        p.params.other.remove(*k);
                    }
                });
                self.status = "已复位「证件照换背景」".into();
            }
        }

        // --- 祛除背景瑕疵 ---
        if query.is_empty() || "祛除背景瑕疵".contains(&query) || Self::key_matches("bg_blemish_strength", &query) {
            let changed = self
                .photo()
                .map(|p| usize::from(effective_param(&p.params, "bg_blemish_strength").abs() > 1e-6))
                .unwrap_or(0);
            let (_, reset, _) = widgets::section_header_with_reset(
                ui,
                "sec_bg_blemish",
                "祛除背景瑕疵",
                Some(BadgeKind::New),
                changed,
                true,
                !query.is_empty(),
                |ui| {
                    if self.photo().is_none() {
                        ui.weak("导入图片后可调节");
                        return;
                    }
                    self.param_slider(ui, "bg_blemish_strength");
                },
            );
            if reset {
                self.edit_current("复位祛除背景瑕疵", false, |p| {
                    p.params.other.remove("bg_blemish_strength");
                });
                self.status = "已复位「祛除背景瑕疵」".into();
            }
        }
    }

    pub(crate) fn select_idphoto_bg(&mut self, choice: u32) {
        self.edit_current("证件照换背景", false, |p| {
            if choice == 0 {
                p.params.other.remove("idphoto_bg_color");
            } else {
                set_param(&mut p.params, "idphoto_bg_color", choice as f32);
                if !p.params.other.contains_key("idphoto_opacity") {
                    set_param(&mut p.params, "idphoto_opacity", 100.0);
                }
            }
        });
        let name = lumacore::bg::BG_PRESETS
            .iter()
            .find(|(c, _, _)| *c == choice)
            .map(|(_, n, _)| *n)
            .unwrap_or("原图");
        self.status = format!("证件照底色：{name}");
    }

    // -----------------------------------------------------------------------
    // 5. 衣服美化 (Cloth Edit: 4 sliders)
    // -----------------------------------------------------------------------

    fn cloth_sections(&mut self, ui: &mut egui::Ui) {
        let query = self.panel_query.trim().to_lowercase();
        const CLOTH_KEYS: &[&str] = &[
            "cloth_blemish_remove",
            "cloth_smooth",
            "cloth_detail",
            "cloth_wrinkle_remove",
            "cloth_large_fold",
            "cloth_edge_smooth",
            "cloth_prop_protect",
        ];
        let changed = self
            .photo()
            .map(|p| {
                CLOTH_KEYS
                    .iter()
                    .filter(|k| (effective_param(&p.params, k) - panel::default_of(k)).abs() > 1e-6)
                    .count()
            })
            .unwrap_or(0);
        let (_, reset, _) = widgets::section_header_with_reset(
            ui,
            "sec_cloth",
            "衣服调整",
            None,
            changed,
            true,
            true,
            |ui| {
                if self.photo().is_none() {
                    ui.weak("导入图片后可调节");
                    return;
                }
                if lumacore::local::segmentation_model().is_none() {
                    ui.colored_label(theme::current(ui.ctx()).status_err, "内置引擎缺少衣服分区模型 selfie_multiclass.onnx");
                } else {
                    ui.weak("自动定位服装 · 道具保护可减弱手部、饰物和印花附近的边缘平整与大褶皱调整");
                }
                for k in CLOTH_KEYS {
                    if Self::key_matches(k, &query) {
                        self.param_slider(ui, k);
                    }
                }
                if ui.button("局部改色与画笔修正…").on_hover_text("在局部调色中新建衣服选区，调整色相或修正蒙版").clicked() {
                    self.add_clothing_selection(ui.ctx());
                }
                if ui.button("Gemini 换装…").clicked(){
                    self.portrait_edit(crate::subscription::Portrait::Outfit,None);
                }
                if ui.button("生成式换装…").on_hover_text("先创建衣服选区，可用画笔减去皮肤、饰品和其他人物").clicked() {
                    let layer=lumacore::local::LocalLayer{shape:lumacore::local::Shape::Clothes,edge_feather:4.,..Default::default()};
                    self.studio_selection(ui.ctx(),layer,crate::studio_ui::SUIT);
                }
            },
        );
        if reset {
            self.edit_current("复位衣服调整", false, |p| {
                for k in CLOTH_KEYS {
                    p.params.other.remove(*k);
                }
            });
            self.status = "已复位「衣服调整」".into();
        }
    }

    // -----------------------------------------------------------------------
    // 6. 裁切工具 (Crop Tool: 7 ratios + 4 ID sizes + custom ratio + custom px + rotate/flip + Apply/Cancel/Reset)
    // -----------------------------------------------------------------------

    fn crop_tab_panel(&mut self, ui: &mut egui::Ui) {
        let has_photo = self.photo().is_some();
        if !has_photo {
            ui.weak("导入图片后可使用裁切工具");
            return;
        }
        let (src_w, src_h) = self.photo().map(|p| p.source_dims).unwrap_or((1, 1));
        let aspect = self.photo().map(|p| p.base.w as f32 / p.base.h.max(1) as f32).unwrap_or(1.0);

        self.studio_controls(ui,None);
        widgets::darkbox_frame(ui, |ui| {
            let pal = theme::current(ui.ctx());
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.crop_overlay, "画布裁切框覆盖");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(p) = self.photo() {
                        let cw = (src_w as f32 * p.crop.w).round() as u32;
                        let ch = (src_h as f32 * p.crop.h).round() as u32;
                        ui.label(egui::RichText::new(format!("{cw} × {ch} px")).monospace().size(11.0).color(pal.text_secondary));
                    }
                });
            });
        });
        ui.add_space(6.0);

        let pal = theme::current(ui.ctx());
        // 7 Standard ratios (uniform 4-column grid matching panel width)
        widgets::sub_label(ui, "常用比例", None);
        let ratios: &[(&str, Option<f32>)] = &[
            ("自由", None),
            ("原图", Some(aspect)),
            ("1:1", Some(1.0)),
            ("4:3", Some(4.0 / 3.0)),
            ("3:4", Some(3.0 / 4.0)),
            ("16:9", Some(16.0 / 9.0)),
            ("9:16", Some(9.0 / 16.0)),
        ];
        let cur_crop = self.photo().map(|p| p.crop).unwrap_or(Crop::FULL);
        let cur_is_full = cur_crop == Crop::FULL;
        let cur_ratio = (cur_crop.w * aspect) / cur_crop.h.max(1e-4);
        let grid_w = ((ui.available_width() - 3.0 * theme::GAP) * 0.25).max(52.0);
        for row in ratios.chunks(4) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = theme::GAP;
                for &(label, ratio) in row {
                    let active = match ratio {
                        None => cur_is_full,
                        Some(r) => !cur_is_full && (cur_ratio - r).abs() < 0.02,
                    };
                    let btn = egui::Button::new(label)
                        .fill(if active { pal.accent_glass } else { pal.glass_card_bg })
                        .stroke(Stroke::new(1.0_f32, if active { pal.accent_border } else { pal.glass_border }))
                        .min_size(Vec2::new(grid_w, theme::CONTROL_H));
                    if ui.add(btn).clicked() {
                        let next_crop = match ratio {
                            Some(r) => Crop::centred(r, aspect),
                            None => Crop { source_aspect: aspect, ..Crop::FULL },
                        };
                        self.edit_current("裁切比例", true, |p| p.crop = p.with_crop_bounds(next_crop));
                        self.crop_overlay = true;
                    }
                }
            });
            ui.add_space(3.0);
        }

        // 4 ID photo sizes (uniform 4-column row aligned with ratios above)
        widgets::sub_label(ui, "证件照尺寸", None);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GAP;
            for &(label, pw, ph) in ID_PHOTO_SIZES {
                let r = pw as f32 / ph as f32;
                let active = !cur_is_full && (cur_ratio - r).abs() < 0.015;
                let btn = egui::Button::new(label)
                    .fill(if active { pal.accent_glass } else { pal.glass_card_bg })
                    .stroke(Stroke::new(1.0_f32, if active { pal.accent_border } else { pal.glass_border }))
                    .min_size(Vec2::new(grid_w, theme::CONTROL_H));
                if ui.add(btn).on_hover_text(format!("{pw} × {ph} px")).clicked() {
                    let next_crop = Crop::centred(r, aspect);
                    self.edit_current(label, true, |p| p.crop = p.with_crop_bounds(next_crop));
                    self.crop_overlay = true;
                    self.status = format!("已套用{label}裁切比例（{pw}×{ph}）");
                }
            }
        });

        // Reserve a fixed column for both separators so width, height and action stay aligned.
        let fields = |ui: &mut egui::Ui, w: &mut String, h: &mut String, separator: &str| {
            let sep_w = 14.0;
            let field_w = (ui.available_width() - grid_w - sep_w - 3.0 * theme::GAP) * 0.5;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = theme::GAP;
                ui.spacing_mut().interact_size.y = theme::CONTROL_H;
                let input = |ui: &mut egui::Ui, value: &mut String, hint: &str| {
                    ui.add(egui::TextEdit::singleline(value)
                        .margin(egui::Margin::symmetric(6, 4))
                        .vertical_align(egui::Align::Center)
                        .min_size(Vec2::new(field_w, theme::CONTROL_H))
                        .desired_width(field_w - 12.0)
                        .hint_text(hint));
                };
                input(ui, w, "宽");
                ui.add_sized([sep_w, theme::CONTROL_H], egui::Label::new(separator));
                input(ui, h, "高");
                ui.add_sized([grid_w, theme::CONTROL_H], egui::Button::new("开始")).clicked()
            }).inner
        };
        widgets::sub_label(ui, "自定义比例", None);
        if fields(ui, &mut self.crop_custom_w, &mut self.crop_custom_h, ":") {
            self.apply_custom_crop_ratio();
        }
        widgets::sub_label(ui, "自定义尺寸（像素）", None);
        if fields(ui, &mut self.crop_px_w, &mut self.crop_px_h, "×") {
            self.apply_custom_crop_pixels();
        }

        // Rotation & Flip
        widgets::sub_label(ui, "旋转与翻转", None);
        let (rotation, mut fh, mut fv) = self
            .photo()
            .map(|p| (p.crop.rotation as u32 * 90, p.crop.flip_h, p.crop.flip_v))
            .unwrap_or((0, false, false));
        let mut new_rot = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GAP;
            for angle in [0u32, 90, 180, 270] {
                let choice = egui::SelectableLabel::new(rotation == angle, format!("{angle}°"));
                if ui.add_sized([grid_w, theme::CONTROL_H], choice).clicked() {
                    new_rot = Some((angle / 90) as u8);
                }
            }
        });
        if let Some(rot) = new_rot {
            self.edit_current("旋转", true, |p| p.crop.rotation = rot);
        }
        ui.horizontal(|ui| {
            if ui.checkbox(&mut fh, "水平翻转").changed() {
                self.edit_current("水平翻转", true, |p| p.crop.flip_h = fh);
            }
            if ui.checkbox(&mut fv, "垂直翻转").changed() {
                self.edit_current("垂直翻转", true, |p| p.crop.flip_v = fv);
            }
        });

        ui.add_space(6.0);
        // Apply / Cancel / Reset row matching legacy crop action buttons
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::new(egui::RichText::new("应用裁切").color(Color32::WHITE)).fill(pal.accent))
                .clicked()
            {
                self.crop_overlay = false;
                self.crop_before_edit = None;
                self.status = "已应用裁切".into();
            }
            if ui.button("取消").clicked() {
                if let Some(prev) = self.crop_before_edit.take() {
                    self.edit_current("取消裁切", true, |p| p.crop = prev);
                }
                self.crop_overlay = false;
                self.status = "已取消裁切调整".into();
            }
            if ui.button("重置").clicked() {
                self.edit_current("重置裁切", true, |p| p.crop = Crop::FULL);
                self.status = "已重置为原图裁切".into();
            }
        });

        ui.add_space(6.0);
        if let Some((mm, aperture)) = self.photo().and_then(|p| p.lumix_profile()) {
            let mut enabled=cur_crop.lumix_mm!=0;
            if ui.checkbox(&mut enabled,"镜头配置 · 自动校正畸变").changed() {
                self.edit_current("镜头配置", true, |p| {
                    p.crop.lens_db = None;
                    p.crop.lumix_mm = if enabled { mm } else { 0 };
                    p.crop.lumix_aperture = 0;
                    p.crop.lumix_tca = false;
                });
            }
            ui.weak(format!("LUMIX S 20–60 mm  ·  {mm} mm  ·  Lensfun"));
            ui.add_enabled_ui(enabled, |ui| {
                ui.horizontal(|ui| {
                    let mut tca = cur_crop.lumix_tca;
                    if ui.checkbox(&mut tca, "横向色差").changed() {
                        self.edit_current("自动校正色差", true, |p| p.crop.lumix_tca = tca);
                    }
                    let mut corners = cur_crop.lumix_aperture != 0;
                    let label = if aperture == 0 { "暗角 · 无光圈信息".into() }
                        else { format!("暗角 · F{:.1}", aperture as f32 / 10.) };
                    if ui.add_enabled(aperture != 0, egui::Checkbox::new(&mut corners, label)).changed() {
                        self.edit_current("自动校正暗角", true, |p| p.crop.lumix_aperture = if corners { aperture } else { 0 });
                    }
                });
            });
        } else if self.photo().is_some_and(|p| p.is_raw) {
            if let Some(found) = self.photo().and_then(|p| p.lens_match()) {
                let mut enabled = cur_crop.lens_db == Some(found);
                if ui.checkbox(&mut enabled, "自动匹配镜头畸变").changed() {
                    self.edit_current("自动匹配镜头",true,|p| p.crop.select_lens(enabled.then_some(found)));
                }
                if let Some(lens) = lumacore::crop::lens_db::find(found.id) {
                    ui.weak(format!("{} · {} mm",lens.label(),found.mm));
                }
            } else {
                ui.weak("未精确匹配，可从 RAW 镜头库中选择");
            }
        }
        if self.photo().is_some_and(|p| p.is_raw) {
            use lumacore::crop::lens_db;
            let manual = cur_crop.lens_db.filter(|s| !s.automatic);
            egui::CollapsingHeader::new("RAW 镜头库").default_open(manual.is_some()).show(ui, |ui| {
                let search = ui.make_persistent_id("lens-db-query");
                let mut query = ui.data(|d| d.get_temp::<String>(search)).unwrap_or_default();
                if ui.add(egui::TextEdit::singleline(&mut query).hint_text("搜索品牌或镜头型号")
                    .desired_width(ui.available_width())).changed() {
                    ui.data_mut(|d|d.insert_temp(search,query.clone()));
                }
                let filter = query.trim().to_lowercase();
                let list: Vec<_> = lens_db::lenses().iter().filter(|l| filter.is_empty()
                    || format!("{} {}",l.maker(),l.name()).to_lowercase().contains(&filter)).collect();
                let selected = manual.and_then(|s| lens_db::find(s.id));
                let text = selected.map(|l|l.label()).unwrap_or_else(||format!("选择标定配置 · {} 条",list.len()));
                egui::ComboBox::from_id_salt("lens-db-picker").width(ui.available_width())
                    .selected_text(text).truncate().show_ui(ui, |ui| {
                        if list.is_empty() { ui.weak("没有匹配的镜头"); }
                        for lens in list {
                            let (lo,hi) = lens.range();
                            let hint = format!("{} · {}–{} mm · #{}",lens.maker(),lo,hi,lens.id());
                            let active = manual.is_some_and(|s|s.id==lens.id());
                            if ui.selectable_label(active,lens.label()).on_hover_text(hint).clicked() && !active {
                                let mm = self.photo().and_then(|p|p.lumix_profile()).map(|v|v.0 as f32)
                                    .or_else(||self.photo().and_then(|p|p.lens_match()).map(|v|v.mm))
                                    .unwrap_or(lo).clamp(lo,hi);
                                self.edit_current("指定镜头",true,|p| p.crop.select_lens(lens.manual(mm)));
                            }
                        }
                    });
                if let (Some(setting),Some(lens))=(manual,selected) {
                    let (lo,hi)=lens.range();
                    ui.horizontal(|ui| {
                        let mut mm=setting.mm;
                        if ui.add_enabled(hi>lo,egui::DragValue::new(&mut mm)
                            .speed(0.2).range(lo..=hi).suffix(" mm")).changed() {
                            self.edit_current("指定镜头焦距",true,|p|p.crop.select_lens(lens.manual(mm)));
                        }
                        ui.weak(format!("{}–{} mm",lo,hi));
                        if ui.button("停用").clicked() {
                            self.edit_current("停用镜头库",true,|p| p.crop.select_lens(None));
                        }
                    });
                }
                ui.weak("仅校正畸变 · 核对画幅系数与焦距，手动设置同步时固定不变");
            });
        }
        egui::CollapsingHeader::new("手动镜头校正").default_open(cur_crop.lens != [0.; 4]).show(ui, |ui| {
            let Some(photo) = self.photos.get_mut(self.current) else { return };
            let mut lens = photo.crop.lens;
            for (i, (label, tip)) in [
                ("畸变", "向右校正桶形畸变，向左校正枕形畸变，边缘会有少量裁切。"),
                ("红青色差", "以绿色为基准，移动红色通道。放大画面，观察边缘的红青色边。"),
                ("蓝黄色差", "以绿色为基准，移动蓝色通道。放大画面，观察边缘的蓝黄色边。"),
                ("边角补光", "向右补偿镜头暗角，向左压暗四角。"),
            ].into_iter().enumerate() {
                let change = widgets::precision_slider(ui, label, label, None, Some(tip),
                    &mut lens[i], -100., 100., 0., TrackStyle::Standard);
                if change.drag_started {
                    photo.history.begin_drag(photo.snapshot(label));
                }
                if change.changed {
                    if change.discrete_change {
                        photo.history.push(photo.snapshot(label));
                    }
                    photo.crop.lens = lens;
                    photo.mark_crop_dirty();
                    self.crop_overlay = false;
                    self.show_original = false;
                    self.autosave_dirty_at = Some(std::time::Instant::now());
                }
                if change.drag_stopped {
                    photo.history.end_drag(&photo.snapshot(label));
                }
            }
            if ui.add_enabled(lens != [0.; 4], egui::Button::new("复位镜头校正")).clicked() {
                self.edit_current("复位镜头校正", true, |p| p.crop.lens = [0.; 4]);
            }
        });
        egui::CollapsingHeader::new("透视矫正与校直").default_open(true).show(ui, |ui| {
            let Some(photo) = self.photos.get_mut(self.current) else { return };
            let mut geometry = photo.crop.geometry;
            ui.spacing_mut().slider_width = (ui.available_width() - 104.0).max(74.0);
            for (index, label) in ["水平", "垂直", "校直"].iter().enumerate() {
                let limit = if index == 2 { 45.0 } else { 100.0 };
                let r = ui.horizontal(|ui| {
                    ui.label(*label);
                    let suffix = if index == 2 { "°" } else { "" };
                    ui.add(egui::Slider::new(&mut geometry[index], -limit..=limit)
                        .suffix(suffix).max_decimals(1))
                }).inner;
                if r.drag_started() {
                    photo.history.begin_drag(photo.snapshot("透视矫正"));
                }
                if r.changed() {
                    if !r.dragged() && !r.drag_stopped() {
                        photo.history.push(photo.snapshot("透视矫正"));
                    }
                    photo.crop.geometry = geometry;
                    photo.mark_crop_dirty();
                    self.crop_overlay = false;
                    self.autosave_dirty_at = Some(std::time::Instant::now());
                }
                if r.drag_stopped() {
                    photo.history.end_drag(&photo.snapshot("透视矫正"));
                }
            }
            if ui.add_enabled(geometry != [0.0; 3], egui::Button::new("复位矫正")).clicked() {
                self.edit_current("复位矫正", true, |p| p.crop.geometry = [0.0; 3]);
            }
            ui.weak("矫正会自动放大画面以消除黑边。");
        });
        egui::CollapsingHeader::new("精确坐标微调").default_open(false).show(ui, |ui| {
            let Some(photo) = self.photos.get_mut(self.current) else { return };
            let mut rect = [photo.crop.x, photo.crop.y, photo.crop.w, photo.crop.h];
            let (mut moved, mut drag_started, mut drag_stopped) = (false, false, false);
            for (i, label) in ["左", "上", "宽", "高"].iter().enumerate() {
                let r = ui.add(egui::Slider::new(&mut rect[i], 0.0..=1.0).text(*label));
                drag_started |= r.drag_started();
                drag_stopped |= r.drag_stopped();
                moved |= r.changed();
            }
            if drag_started {
                let before = photo.snapshot("裁切");
                photo.history.begin_drag(before);
            }
            if moved {
                (photo.crop.x, photo.crop.y, photo.crop.w, photo.crop.h) =
                    (rect[0].clamp(0.0, 0.98), rect[1].clamp(0.0, 0.98), rect[2].clamp(0.02, 1.0), rect[3].clamp(0.02, 1.0));
                photo.crop.x = photo.crop.x.min(1.0 - photo.crop.w);
                photo.crop.y = photo.crop.y.min(1.0 - photo.crop.h);
                photo.mark_crop_dirty();
                self.autosave_dirty_at = Some(std::time::Instant::now());
            }
            if drag_stopped {
                let now = photo.snapshot("裁切");
                photo.history.end_drag(&now);
            }
        });
    }

    pub(crate) fn apply_custom_crop_ratio(&mut self) -> bool {
        let Ok(w) = self.crop_custom_w.trim().parse::<f32>() else {
            self.status = "自定义比例宽度需为正数".into();
            return false;
        };
        let Ok(h) = self.crop_custom_h.trim().parse::<f32>() else {
            self.status = "自定义比例高度需为正数".into();
            return false;
        };
        if w <= 0.0 || h <= 0.0 || !w.is_finite() || !h.is_finite() {
            self.status = "自定义比例宽高必须大于 0".into();
            return false;
        }
        let aspect = self.photo().map(|p| p.base.w as f32 / p.base.h.max(1) as f32).unwrap_or(1.0);
        let next = Crop::centred(w / h, aspect);
        self.edit_current("自定义比例裁切", true, |p| p.crop = p.with_crop_bounds(next));
        self.crop_overlay = true;
        self.status = format!("已套用自定义裁切比例 {w:.0}:{h:.0}");
        true
    }

    pub(crate) fn apply_custom_crop_pixels(&mut self) -> bool {
        let Ok(pw) = self.crop_px_w.trim().parse::<u32>() else {
            self.status = "自定义像素宽度需为正整数".into();
            return false;
        };
        let Ok(ph) = self.crop_px_h.trim().parse::<u32>() else {
            self.status = "自定义像素高度需为正整数".into();
            return false;
        };
        if pw == 0 || ph == 0 {
            self.status = "自定义像素宽高必须大于 0".into();
            return false;
        }
        let aspect = self.photo().map(|p| p.base.w as f32 / p.base.h.max(1) as f32).unwrap_or(1.0);
        let next = Crop::centred(pw as f32 / ph as f32, aspect);
        self.edit_current("自定义尺寸裁切", true, |p| p.crop = p.with_crop_bounds(next));
        self.long_edge = Some(pw.max(ph).clamp(100, 16000));
        self.crop_overlay = true;
        self.status = format!("已套用自定义尺寸裁切 {pw}×{ph} px（导出长边已同步）");
        true
    }

    // -----------------------------------------------------------------------
    // Shared inner panels (Curve, LUT, Liquify, Reference, Export, Presets Drawer, Settings Window)
    // -----------------------------------------------------------------------

    pub(crate) fn curve_panel_inner(&mut self, ui: &mut egui::Ui) {
        let Some(photo) = self.photos.get_mut(self.current) else {
            ui.weak("导入图片后可调节");
            return;
        };
        let mut values = curve_sliders(&photo.params);
        let labels = ["阴影", "暗部", "亮部", "高光"];
        let ids = ["curve_sh", "curve_dk", "curve_lt", "curve_hi"];
        let mut changed = false;
        let mut drag_started = false;
        let mut drag_stopped = false;
        let mut discrete = false;
        for i in 0..4 {
            let out = widgets::precision_slider(
                ui,
                ids[i],
                labels[i],
                None,
                None,
                &mut values[i],
                -100.0,
                100.0,
                0.0,
                TrackStyle::Standard,
            );
            drag_started |= out.drag_started;
            drag_stopped |= out.drag_stopped;
            changed |= out.changed;
            discrete |= out.discrete_change;
        }
        if drag_started {
            let before = photo.snapshot("曲线");
            photo.history.begin_drag(before);
        }
        if changed {
            if discrete {
                let before = photo.snapshot("曲线");
                photo.history.push(before);
            }
            set_curve_sliders(&mut photo.params, values);
            photo.mark_recipe_dirty();
            self.last_edit_at = Some(std::time::Instant::now());
            self.autosave_dirty_at = Some(std::time::Instant::now());
        }
        if drag_stopped {
            let now = photo.snapshot("曲线");
            photo.history.end_drag(&now);
        }
        ui.add_space(6.0);
        let Some(photo) = self.photos.get_mut(self.current) else { return };
        let before_curve = photo.snapshot("曲线点");
        let c_out = crate::curve_ui::show(ui, &mut photo.params, photo.histogram.as_ref());
        if c_out.drag_started {
            photo.history.begin_drag(before_curve.clone());
        }
        if c_out.changed {
            if c_out.discrete {
                photo.history.push(before_curve);
            }
            photo.mark_recipe_dirty();
            self.last_edit_at = Some(std::time::Instant::now());
            self.autosave_dirty_at = Some(std::time::Instant::now());
        }
        if c_out.drag_stopped {
            let now = photo.snapshot("曲线点");
            photo.history.end_drag(&now);
        }
    }

    pub(crate) fn cube_panel_inner(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        let name = self.photo().map(|p| p.cube_name.clone()).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(if name.is_empty() { "当前：原图（无色表）".to_string() } else { format!("当前：{name}") })
                    .size(11.5)
                    .color(if name.is_empty() { pal.text_muted } else { pal.text_primary }),
            );
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(self.photo().is_some(), egui::Button::new("选择 .cube…")).clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Cube LUT", &["cube"]).pick_file() {
                    self.load_cube_file(&path);
                }
            }
            if ui.add_enabled(!name.is_empty(), egui::Button::new("清除")).clicked() {
                self.edit_current("清除色表", false, |p| {
                    p.cube = None;
                    p.cube_path = None;
                    p.cube_name.clear();
                });
            }
        });
        ui.add_space(4.0);
        let has_cube = !name.is_empty();
        ui.add_enabled_ui(has_cube, |ui| {
            self.param_slider_labeled(ui, "cube_intensity", "强度");
        });
    }

    pub(crate) fn liquify_controls_inner(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        ui.horizontal(|ui| {
            let btn = egui::Button::new(
                egui::RichText::new(if self.brush_mode { "退出液化笔刷" } else { "启用液化笔刷" })
                    .color(if self.brush_mode { Color32::WHITE } else { pal.text_primary }),
            )
            .fill(if self.brush_mode { pal.accent } else { pal.glass_card_bg });
            if ui.add_enabled(self.photo().is_some(), btn).clicked() {
                self.brush_mode = !self.brush_mode;
                if self.brush_mode {
                    self.activate_liquify(self.brush_kind);
                }
            }
        });
        ui.add_space(4.0);
        // The original four brush modes keep their familiar first row.
        let bw = ((ui.available_width() - 12.0) * 0.25).max(48.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (kind, icon, lbl, tip) in [
                (BrushKind::Push, Icon::Liquify, "推挤", "沿拖拽方向推拉局部像素（瘦脸/塑形）"),
                (BrushKind::Pinch, Icon::Pinch, "收缩", "向笔刷中心收拢缩小"),
                (BrushKind::Bloat, Icon::Bloat, "膨胀", "从笔刷中心向外扩大"),
                (BrushKind::Restore, Icon::Restore, "还原", "局部擦除已有液化变形"),
            ] {
                let active = self.brush_kind == kind;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(bw, 34.0), Sense::click());
                let fill = if active {
                    pal.accent_glass
                } else if resp.hovered() {
                    pal.glass_card_hover
                } else {
                    pal.glass_card_bg
                };
                let stroke = Stroke::new(1.0_f32, if active { pal.accent_border } else { pal.glass_border });
                let fg = pal.text_primary;
                ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
                ui.painter().rect_stroke(rect, CornerRadius::same(theme::RADIUS), stroke, egui::StrokeKind::Middle);
                theme::draw_icon(ui.painter(), Pos2::new(rect.center().x, rect.top() + 11.5), 13.0, icon, fg);
                ui.painter().text(
                    Pos2::new(rect.center().x, rect.bottom() - 7.5),
                    egui::Align2::CENTER_CENTER,
                    lbl,
                    egui::FontId::proportional(10.0),
                    fg,
                );
                if resp.on_hover_text(tip).clicked() && self.photo().is_some() {
                    self.activate_liquify(kind);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            for (kind, label) in [(BrushKind::TwirlCcw, "左旋"), (BrushKind::TwirlCw, "右旋"),
                                  (BrushKind::PushLeft, "左推"), (BrushKind::Smooth, "平滑")] {
                let button = egui::Button::new(label).selected(self.brush_mode && self.brush_kind == kind)
                    .min_size(Vec2::new(bw, theme::CONTROL_H));
                if ui.add_enabled(self.photo().is_some(), button).clicked() {
                    self.activate_liquify(kind);
                }
            }
        });
        if self.brush_kind == BrushKind::PushLeft {
            ui.weak("沿轮廓拖动，松开后向行进方向左侧推移。");
        } else if self.brush_kind == BrushKind::Smooth {
            ui.weak("在已液化的轮廓上点按或拖动，松开后平缓局部变形。");
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            let has_mask = self.photo().is_some_and(|ph| ph.liquify.has_freeze());
            for (kind, label) in [(BrushKind::Freeze, "冻结"), (BrushKind::Thaw, "解冻")] {
                let btn = egui::Button::new(label).selected(self.brush_mode && self.brush_kind == kind)
                    .min_size(Vec2::new(bw, theme::CONTROL_H));
                if ui.add_enabled(self.photo().is_some() && (kind == BrushKind::Freeze || has_mask), btn).clicked() {
                    self.activate_liquify(kind);
                }
            }
            let clear = egui::Button::new("清空保护").min_size(Vec2::new(bw * 2. + 4., theme::CONTROL_H));
            if ui.add_enabled(has_mask, clear).clicked() {
                self.edit_current("清空液化保护", false, |ph| ph.liquify.clear_freeze());
            }
        });
        if self.brush_kind.is_mask() {
            ui.weak("红色区域不受后续液化影响，解冻保留已有变形。");
        }
        ui.add_space(4.0);
        let mut r_pct = (self.brush_radius * 100.0).round();
        let r_out = widgets::precision_slider(ui, "liq_r", "笔刷半径（[ / ]）", None, None, &mut r_pct, 2.0, 40.0, 12.0, TrackStyle::Standard);
        if r_out.changed {
            self.brush_radius = (r_pct / 100.0).clamp(0.02, 0.40);
        }
        if !self.brush_kind.is_mask() {
            let mut s_pct = (self.brush_strength * 100.0).round();
            let s_out = widgets::precision_slider(ui, "liq_s", "作用强度", None, None, &mut s_pct, 5.0, 100.0, 70.0, TrackStyle::Standard);
            if s_out.changed {
                self.brush_strength = (s_pct / 100.0).clamp(0.05, 1.0);
            }
        }
        let count = self.photo().map(|p| p.liquify.total_count()).unwrap_or(0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("共 {count} 笔")).size(11.0).color(pal.text_muted));
            if ui.add_enabled(count > 0, egui::Button::new("撤销一笔").small()).clicked() {
                self.edit_current("撤销液化", false, |p| p.liquify.undo());
            }
            if ui.add_enabled(count > 0, egui::Button::new("清空").small()).clicked() {
                self.edit_current("清空液化", false, |p| p.liquify.clear_warp());
            }
        });
    }

    pub(crate) fn reference_ui(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            let name = self
                .photos
                .get(self.current)
                .map(|p| {
                    if p.reference_name.is_empty() && p.params.color_profile.is_some() {
                        "已保存仿色数据".to_owned()
                    } else {
                        p.reference_name.clone()
                    }
                })
                .unwrap_or_default();
            ui.label(
                egui::RichText::new(if name.is_empty() { "参考图：未选择".to_string() } else { format!("参考图：{name}") })
                    .size(11.5)
                    .color(if name.is_empty() { pal.text_muted } else { pal.text_primary }),
            );
            if ui.small_button("选择参考图…").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("图片", &["jpg", "jpeg", "png", "tif", "tiff", "webp", "bmp"])
                    .pick_file()
                {
                    match lumacore::io::load(&path) {
                        Ok(src) => {
                            let rname = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            let profile = match lumacore::color_match::Profile::measure(&src.img) {
                                Ok(profile) => profile,
                                Err(reason) => { self.status = reason; return; }
                            };
                            self.edit_current("参考图", false, |p| {
                                p.params.color_profile = Some(profile);
                                p.reference = Some(Arc::new(src.img));
                                p.reference_name = rname;
                            });
                            self.status = format!("参考图已设为 {}", path.display());
                        }
                        Err(reason) => self.status = format!("参考图读取失败：{reason}"),
                    }
                }
            }
            let missing = name.is_empty() && self.photo().is_some_and(|p|
                effective_param(&p.params, "color_match_strength") > 0.);
            if missing { ui.weak("缺少仿色数据，请选择参考图或停用仿色"); }
            if (!name.is_empty() || missing) && ui.small_button(if missing { "停用仿色" } else { "清除" }).clicked() {
                self.edit_current("清除参考图", false, crate::gui::Photo::clear_color_reference);
                self.status = "参考图已清除".into();
            }
        });
        ui.add_space(4.0);
    }

    /// A portrait preset or LUT card. Keep the photograph untinted while previewing.
    #[allow(clippy::too_many_arguments)]
    fn paint_photo_preset_card(
        ui: &egui::Ui,
        id_salt: &str,
        rect: Rect,
        tex: Option<&egui::TextureHandle>,
        label: &str,
        badge: Option<&str>,
        selected: bool,
        hovered: bool,
        enabled: bool,
        is_original_emblem: bool,
    ) {
        if !ui.is_rect_visible(rect.expand(2.0)) {
            return;
        }
        let pal = theme::current(ui.ctx());
        let hov_t = motion::spring_bool(
            ui.ctx(),
            ui.make_persistent_id(("pcard_hov", id_salt)),
            enabled && hovered,
            SpringConfig::SNAPPY,
        );
        let painter = ui.painter();

        // Subtle upward hover micro-lift (`0 -> -1.5px`)
        let lift = -1.5 * hov_t.clamp(0.0, 1.0);
        let card_rect = rect.translate(Vec2::new(0.0, lift));

        let img_rect = Rect::from_min_max(
            card_rect.left_top(),
            Pos2::new(card_rect.right(), card_rect.bottom() - PRESET_CAPTION_H),
        );
        let cap_rect = Rect::from_min_max(img_rect.left_bottom(), card_rect.right_bottom());
        let corners = CornerRadius { nw: theme::RADIUS, ne: theme::RADIUS, sw: 0, se: 0 };

        if is_original_emblem {
            painter.rect_filled(img_rect, corners, pal.glass_well_bg);
            let icon_col = if selected {
                pal.accent_hover
            } else if hovered {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            theme::draw_icon(painter, img_rect.center(), (img_rect.height() * 0.44).clamp(18.0, 26.0), Icon::OriginalPreset, icon_col);
        } else if let Some(t) = tex {
            // Bias tall film crops toward the upper third, keeping eyes in view.
            let anchor = if id_salt.starts_with("lut:") && t.aspect_ratio() < 1.0 { 0.20 } else { 0.50 };
            paint_thumbnail_at(ui, t, img_rect, corners, anchor);
        } else {
            painter.rect_filled(img_rect, corners, pal.glass_well_bg);
            theme::draw_icon(painter, img_rect.center(), 18.0, Icon::Portrait, pal.text_muted);
        }

        let (cap_bg, caption) = if selected {
            (pal.accent_glass, pal.accent_hover)
        } else if enabled && hovered {
            (pal.glass_card_hover, pal.text_primary)
        } else {
            (pal.glass_card_bg, pal.text_secondary)
        };
        painter.rect_filled(cap_rect, CornerRadius { nw: 0, ne: 0, sw: theme::RADIUS, se: theme::RADIUS }, cap_bg);
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_owned(), egui::FontId::proportional(11.0), caption,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(cap_rect.width() - 6.0);
        let galley = ui.fonts(|f| f.layout_job(job));
        painter.galley(cap_rect.center() - galley.size() * 0.5, galley, caption);

        if let Some(b) = badge {
            let badge_width = (b.chars().count() as f32 * 8.5 + 6.).max(22.).min((card_rect.width() - 6.).max(1.));
            let br = Rect::from_min_size(Pos2::new(card_rect.right() - badge_width - 3.0, card_rect.top() + 3.0), Vec2::new(badge_width, 14.0));
            painter.rect_filled(br, CornerRadius::same(theme::INNER_RADIUS), Color32::from_black_alpha(170));
            painter.text(
                br.center(),
                egui::Align2::CENTER_CENTER,
                b,
                egui::FontId::proportional(8.5),
                Color32::WHITE,
            );
        }

        if selected || hov_t > 0.05 {
            let border = if selected {
                Stroke::new(1.5_f32, pal.accent)
            } else {
                Stroke::new(1.0_f32, glass::lerp_color(pal.glass_border, pal.accent_border, hov_t))
            };
            painter.rect_stroke(card_rect, CornerRadius::same(theme::RADIUS), border, egui::StrokeKind::Inside);
        }
    }

    /// Docked「人像预设」drawer aligned to original legacy's 3-column lookbook grid with
    /// 14 embedded editorial portrait covers (zero blank circles even with 0 photos open!),
    /// optional 1-click「样片 / 实拍」preview switch, hover live preview, and「推荐 / 我的」tabs.
    pub(crate) fn workspace_presets(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        panel_heading(ui, "人像预设", |ui| {
            let close = ui.add(egui::Button::new("×").frame(false).min_size(Vec2::splat(24.0)));
            if close.on_hover_text("收起预设栏").clicked() {
                self.show_preset_panel = false;
            }
            // Compact 1-click switch between legacy Editorial Covers (样片) and Live Photo Thumbs (实拍)
            let mode_lbl = if self.preset_use_live_thumbs { "实拍" } else { "样片" };
            let mode_btn = egui::Button::new(
                egui::RichText::new(mode_lbl)
                    .size(11.0)
                    .color(if self.preset_use_live_thumbs { pal.accent_hover } else { pal.text_secondary }),
            )
            .fill(if self.preset_use_live_thumbs { pal.accent_glass } else { pal.glass_card_bg })
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .min_size(Vec2::new(42.0, 24.0));
            if ui
                .add(mode_btn)
                .on_hover_text(if self.preset_use_live_thumbs {
                    "当前：实拍缩略图（点击切回内置人像样片封面）"
                } else {
                    "当前：人像样片封面（点击切换为当前照片实时缩略图）"
                })
                .clicked()
            {
                self.preset_use_live_thumbs = !self.preset_use_live_thumbs;
                self.preset_thumbs_for=None;
            }
        });
        let prev_tab=self.preset_drawer_tab;
        widgets::segmented_tabs(ui, &["推荐", "我的"], &mut self.preset_drawer_tab);
        if prev_tab!=self.preset_drawer_tab {self.preset_thumbs_for=None;}
        let visible=if self.preset_drawer_tab==0 {self.gallery_controls(ui)} else {Vec::new()};

        let enabled = self.photo().is_some();
        let max_height = if ui.ctx().screen_rect().width() >= 1120.0 {
            (ui.available_height() - 4.0).max(140.0)
        } else if self.preset_drawer_tab == 0 {
            // In a shared sidebar, keep whole rows and leave room for the editing controls.
            let row = (ui.available_width() - 2.0 * theme::GAP) / 3.0 + PRESET_CAPTION_H;
            let two_rows = 2.0 * row + theme::GAP;
            if ui.available_height() >= two_rows + 185.0 { two_rows } else { row }
        } else {
            210.0
        };

        if self.preset_drawer_tab == 0 {
            let mut picked: Option<usize> = None;
            let mut apply_original = false;
            let mut hovered_card: Option<Option<usize>> = None;
            let is_clean = self.photo().map(|p| p.params == Params::default()).unwrap_or(false);

            egui::ScrollArea::vertical()
                .id_salt("workspace-presets-rec")
                .max_height(max_height)
                .show(ui, |ui| {
                    // Derive all tile edges from one grid so rounding cannot wrap the third card.
                    let count = visible.len() + 1;
                    let rows = count.div_ceil(3) as f32;
                    let gap = theme::GAP;
                    let width = ui.available_width();
                    let tile_w = (width - 2.0 * gap) / 3.0;
                    let tile_h = tile_w + PRESET_CAPTION_H;
                    let height = rows * (tile_h + gap) - gap;
                    let (grid, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
                    let tile_rect = |i: usize| {
                        let offset = Vec2::new((i % 3) as f32 * (tile_w + gap), (i / 3) as f32 * (tile_h + gap));
                        Rect::from_min_size(grid.min + offset, Vec2::new(tile_w, tile_h))
                    };
                    let sense = if enabled { Sense::click() } else { Sense::hover() };
                    let rect = tile_rect(0);
                    let resp = ui.interact(rect, ui.make_persistent_id("wp_original"), sense);
                    let orig_live = if self.preset_use_live_thumbs {
                        self.preset_thumbs.get("preset:original")
                    } else {
                        None
                    };
                    Self::paint_photo_preset_card(
                        ui,
                        "wp_original",
                        rect,
                        orig_live,
                        "原图",
                        None,
                        is_clean && self.active_portrait_preset.is_none(),
                        resp.hovered(),
                        enabled,
                        orig_live.is_none(),
                    );
                    if enabled && resp.hovered() {
                        hovered_card = Some(None);
                    }
                    let orig_tip = if enabled {
                        "悬停实时预览 · 点击恢复原图"
                    } else {
                        "导入图片后点击恢复原图"
                    };
                    if resp.on_hover_text(orig_tip).clicked() && enabled {
                        apply_original = true;
                    }

                    for (slot,&index) in visible.iter().enumerate() {
                        let preset=&self.catalog.presets[index];
                        let from_pack = self.catalog.packs.iter().any(|pack| {
                            pack.enabled && pack.presets.iter().any(|item| item.id == preset.id)
                        });
                        let thumb_key = format!("preset:{}", preset.id);
                        let tex = if self.preset_use_live_thumbs {
                            self.preset_thumbs
                                .get(&thumb_key)
                                .or_else(|| self.preset_covers.get(&preset.id))
                        } else {
                            self.preset_covers
                                .get(&preset.id)
                                .or_else(|| self.preset_thumbs.get(&thumb_key))
                        };
                        let is_selected = enabled
                            && !is_clean
                            && self.gallery_current() == Some(preset.id.as_str());
                        let rect = tile_rect(slot + 1);
                        let resp = ui.interact(rect, ui.make_persistent_id(("wp", index)), sense);
                        Self::paint_photo_preset_card(
                            ui,
                            &preset.id,
                            rect,
                            tex,
                            preset.short_name(),
                            from_pack.then_some("包"),
                            is_selected,
                            resp.hovered(),
                            enabled,
                            false,
                        );
                        if enabled && resp.hovered() {
                            hovered_card = Some(Some(index));
                        }
                        let tip = if enabled {
                            format!("{}（悬停实时预览 · 点击应用）", preset.name)
                        } else {
                            format!("{}（导入图片后点击应用）", preset.name)
                        };
                        if resp.on_hover_text(tip).clicked() && enabled {
                            picked = Some(index);
                        }
                    }
                });

            if let Some(h) = hovered_card {
                match h {
                    None => {
                        let key = "wp:original".to_string();
                        if self.hover_preview.as_ref().map(|hp| hp.key.as_str()) == Some(key.as_str()) {
                            self.hover_preview_seen_this_frame = true;
                        } else {
                            self.note_hover_preview(key, "原图".into(), Params::default(), None);
                        }
                    }
                    Some(idx) => {
                        let preset = &self.catalog.presets[idx];
                        let key = format!("wp:{}:{}", preset.id,self.gallery.amount);
                        if self.hover_preview.as_ref().map(|hp| hp.key.as_str()) == Some(key.as_str()) {
                            self.hover_preview_seen_this_frame = true;
                        } else if let Ok(preview_p)=self.gallery_params(preset,self.gallery.amount) {
                            self.note_hover_preview(key,preset.name.clone(),preview_p,self.photo().and_then(|p|p.cube.clone()));
                        }
                    }
                }
            }

            if apply_original {
                self.clear_hover_preview();
                self.active_portrait_preset = None;
                self.edit_current("原图预设", false, |p| p.params = Params::default());
                self.status = "已套用「原图」".into();
            } else if let Some(index) = picked {
                self.gallery_apply(index);
            }
        } else {
            // 「我的」user presets tab with real-photo mini-preview & hover live preview
            ui.horizontal(|ui| {
                if ui.add_enabled(enabled, egui::Button::new("+ 保存当前").small()).clicked() {
                    self.save_preset_dialog = Some(format!("自定义预设 {}", self.user_presets.presets.len() + 1));
                }
                if ui.small_button("导入 JSON…").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("预设 JSON", &["json"]).pick_file() {
                        self.import_user_preset_file(&path);
                        self.preset_thumbs_for = None;
                    }
                }
            });
            ui.add_space(5.0);
            if ui.small_button("批量导入 XMP 预设…").clicked(){self.xmp_import_presets();}
            let mut apply_id: Option<String> = None;
            let mut remove_id: Option<String> = None;
            let mut hovered_user_id: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("workspace-presets-mine")
                .max_height((max_height - 32.0).max(80.0))
                .show(ui, |ui| {
                    if self.user_presets.presets.is_empty() {
                        ui.weak("暂无自定义预设。\n点击「+ 保存当前」或底部「保存预设」可将当前参数存入个人预设库。");
                        return;
                    }
                    for item in &self.user_presets.presets {
                        ui.horizontal(|ui| {
                            let thumb_key = format!("user:{}", item.id);
                            let (tr, _) = ui.allocate_exact_size(Vec2::new(36.0, theme::CONTROL_H), Sense::hover());
                            ui.painter().rect_filled(tr, CornerRadius::same(theme::RADIUS), pal.glass_well_bg);
                            if let Some(t) = self.preset_thumbs.get(&thumb_key) {
                                paint_thumbnail(ui, t, tr, CornerRadius::same(theme::RADIUS));
                            }
                            let w = (ui.available_width() - 26.0).max(48.0);
                            let resp = ui
                                .add_enabled(enabled, egui::Button::new(&item.name).truncate().min_size(Vec2::new(w, theme::CONTROL_H)))
                                .on_hover_text(format!("{}（悬停实时预览 · 点击应用）", item.name));
                            if enabled && resp.hovered() {
                                hovered_user_id = Some(item.id.clone());
                            }
                            if resp.clicked() {
                                apply_id = Some(item.id.clone());
                            }
                            if ui.small_button("×").on_hover_text("删除预设").clicked() {
                                remove_id = Some(item.id.clone());
                            }
                        });
                    }
                });
            if let Some(uid) = hovered_user_id {
                let key = format!("user_hover:{uid}");
                if self.hover_preview.as_ref().map(|hp| hp.key.as_str()) == Some(key.as_str()) {
                    self.hover_preview_seen_this_frame = true;
                } else if let Some(item) = self.user_presets.presets.iter().find(|p| p.id == uid).cloned() {
                    let mut preview=item.params;
                    if let (Some(sidecar),Some(p))=(item.sidecar.as_ref(),self.photo()){
                        preview=p.params.clone();
                        let _=sidecar.merge_tone(&mut preview,&mut p.raw.clone(),false);
                    }
                    self.note_hover_preview(key,item.name,preview,None);
                }
            }
            if let Some(id) = apply_id {
                self.clear_hover_preview();
                if let Some(item) = self.user_presets.presets.iter().find(|p| p.id == id).cloned() {
                    self.active_portrait_preset = None;
                    if let Some(edit)=&item.sidecar{
                        if let Some(p)=self.photo_mut(){if let Err(e)=p.merge_xmp(edit,false){self.note(e);return;}}
                        self.mark_autosave_dirty();
                    }else{self.edit_current(&item.name, false, |p| p.params = item.params.clone());}
                    self.status = format!("已应用自定义预设「{}」", item.name);
                }
            }
            if let Some(id) = remove_id {
                let mut store = self.user_presets.clone();
                if store.remove(&id) && self.commit_user_presets(store) {
                    self.preset_thumbs.remove(&format!("user:{id}"));
                    self.status = "已删除自定义预设".into();
                }
            }
        }
    }

    pub(crate) fn export_panel(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("导出与性能设置").default_open(true).show(ui, |ui| {
            self.settings_contents(ui);
            ui.separator();
            self.watermark_settings(ui);
            ui.separator();
            self.workspace_settings(ui);
        });
    }

    fn export_dimensions_ui(&mut self, ui: &mut egui::Ui) {
        if self.photo().is_none() { return; }
        let size = self.current_export_size(false);
        match &size {
            Ok(s) => { ui.strong(self.export_summary(*s)); }
            Err(reason) => { ui.colored_label(ui.visuals().warn_fg_color, reason); }
        }
        if self.working_px != lumacore::project::ORIGINAL_SIZE || self.long_edge.is_some() || self.super_resolution {
            match self.current_export_size(true) {
                Ok(s) if size.as_ref().ok() != Some(&s) => {
                    let label = format!("仅本次按原尺寸导出 · {}×{}…", s.output.0, s.output.1);
                    if ui.button(label).on_hover_text("保留裁切和旋转，本次忽略工作长边、导出长边和超分设置，不改变工程").clicked() {
                        self.export_dialog_size(true);
                    }
                }
                Err(reason) => { ui.weak(reason); }
                _ => {}
            }
        }
    }

    pub(crate) fn settings_contents(&mut self, ui: &mut egui::Ui) {
        egui::ComboBox::from_id_salt("export-fmt")
            .selected_text(self.format.name())
            .show_ui(ui, |ui| {
                for format in [Format::Jpg, Format::Png, Format::Tiff, Format::Psd] {
                    ui.selectable_value(&mut self.format, format, format.name());
                }
            });
        if self.format==Format::Psd {
            ui.checkbox(&mut self.psd16, "PSD 16 位");
            ui.weak("保留裁切后的原片、精修和图片图层。跨色域混合、缩放或增强时另加成片层。");
        }
        if self.format==Format::Jpg {ui.add(egui::Slider::new(&mut self.quality, 1..=100).text("JPEG 质量"));}
        if self.format==Format::Tiff {ui.checkbox(&mut self.tiff16, "TIFF 16 位");}
        if self.format==Format::Jpg {ui.checkbox(&mut self.keep_exif, "保留 EXIF");}
        ui.horizontal_wrapped(|ui| {
            ui.label("输出色彩空间");
            for space in lumacore::io::ColorSpace::ALL {
                ui.selectable_value(&mut self.color_space, space, space.label());
            }
        });
        let mut limited = self.long_edge.is_some();
        if ui.checkbox(&mut limited, "限制导出长边").changed() {
            self.long_edge = limited.then_some(3000);
        }
        if let Some(edge) = &mut self.long_edge {
            ui.add(egui::Slider::new(edge, 500..=8000).text("长边像素"));
        }
        ui.separator();
        self.export_dimensions_ui(ui);
        ui.separator();
        ui.strong("导出画质增强");
        if ui.button("摄影工具 · 合成 / 打样 / XMP…").clicked(){self.lab.open=true;self.show_settings_window=false;}
        ui.add(egui::Slider::new(&mut self.deblur, 0..=100).text("轻度去模糊"))
            .on_hover_text("通过亮度反卷积改善轻微柔焦。过高可能放大噪点，建议从 20 开始。");
        let denoise_available=lumacore::io::denoise::model_path().is_some();
        ui.add_enabled(denoise_available || self.ai_denoise>0,egui::Slider::new(&mut self.ai_denoise,0..=100).text("AI 降噪"))
            .on_disabled_hover_text("缺少 models/rt_ldr_small.onnx");
        if denoise_available {self.noise_comparison(ui);}
        if self.ai_denoise>0 && !denoise_available {ui.colored_label(theme::current(ui.ctx()).status_err,"缺少 AI 降噪模型");}
        if self.ai_denoise>0 && denoise_available {ui.weak("在输出尺寸逐块降噪，保护细线与点光源。整张高分辨率照片可能耗时较长。");}
        ui.horizontal_wrapped(|ui|{
            use lumacore::io::OutputSharpen::*;
            ui.label("输出锐化");
            for v in [Off,Screen,Matte,Glossy]{ui.selectable_value(&mut self.output_sharpen,v,v.label());}
        });
        if self.output_sharpen!=lumacore::io::OutputSharpen::Off{
            ui.small("缩放完成后锐化，保护高光与平滑区。额外网络版和小样使用屏幕模式。");
        }
        let available = lumacore::io::enhance::model_path().is_some();
        ui.add_enabled(available || self.super_resolution,
            egui::Checkbox::new(&mut self.super_resolution, "2× 超分辨率"))
            .on_disabled_hover_text("缺少 models/super-resolution-10.onnx");
        if self.super_resolution{
            let full=lumacore::io::enhance::real_model().is_some();
            ui.add_enabled(full||self.realplksr,egui::Checkbox::new(&mut self.realplksr,"精细模式 · RealPLKSR")).on_disabled_hover_text("缺少可选 RealPLKSR x2 权重");
            if self.realplksr{ui.weak("精细模式逐块计算 RGB，CPU 处理大图耗时较长，建议先试小样。");}
        }
        if self.super_resolution && !available {
            ui.colored_label(theme::current(ui.ctx()).status_err, "缺少超分辨率模型，请补齐或取消勾选");
        } else if self.super_resolution {
            ui.weak("按工作图放大至多 2 倍，长边限制优先。仅导出时运行，耗时较长。");
        } else if self.deblur > 0 {
            ui.weak("去模糊只在导出时应用，不改变预览。");
        }
    }

    fn watermark_settings(&mut self, ui: &mut egui::Ui) {
        let proof = self.photo().and_then(|p| p.texture.clone());
        self.watermark.show(ui, proof.as_ref());
    }

    fn workspace_settings(&mut self, ui: &mut egui::Ui) {
        self.monitor_controls(ui);
        ui.separator();
        let mut gpu = crate::runtime::prefer_gpu();
        if ui.checkbox(&mut gpu, "DirectML 显卡推理 · 重启后生效")
            .on_hover_text("使用兼容的 Windows 显卡运行支持的模型。若画面异常或用时增加，可关闭此项。").changed() {
            if let Err(e) = crate::runtime::set_gpu(gpu) { self.note(e); }
        }
        if gpu {
            let mut denoise=crate::runtime::cpu_denoise();
            if ui.checkbox(&mut denoise,"RGB 降噪单独使用 CPU · 重启后生效")
                .on_hover_text("部分集成显卡进行降噪比 CPU 慢。此选项不影响 RAW 降噪和其他模型。").changed() {
                if let Err(e)=crate::runtime::set_cpu_denoise(denoise){self.note(e);}
            }
        }
        ui.weak(if lumacore::onnx::gpu_enabled() { "当前优先使用显卡，部分模型保留 CPU" } else { "当前使用 CPU 推理" });
        ui.collapsing("本次使用的推理设备",|ui|{
            let rows=lumacore::onnx::providers();
            if rows.is_empty(){ui.weak("还没有加载本地模型。");}
            for (name,device) in rows {
                ui.horizontal_wrapped(|ui|{ui.strong(device);ui.small(name);});
            }
            ui.weak("显示每个模型最近一次加载时的设备，部分算子仍可由 CPU 执行。");
        });
        ui.horizontal(|ui| {
            ui.label("工作分辨率");
            for choice in WORKING_PX_CHOICES.into_iter().chain([lumacore::project::ORIGINAL_SIZE]) {
                let label = if choice == lumacore::project::ORIGINAL_SIZE { "原尺寸".to_owned() } else { choice.to_string() };
                if ui.selectable_label(self.working_px == choice, label).clicked()
                    && self.working_px != choice
                {
                    self.working_px = choice;
                    if let Some(photo) = self.photo_mut() {
                        photo.last_error = None;
                    }
                }
            }
        });
        if self.working_px == lumacore::project::ORIGINAL_SIZE {
            ui.weak("保留原图像素处理，预览仍用缩略图。导出长边限制和超分设置另行生效。");
        }
        ui.checkbox(&mut self.fast_preview, "拖拽快速预览（拖动中用低分辨率加速）");
        ui.checkbox(&mut self.paste_with_crop, "粘贴/同步参数时连同裁切一起应用");
    }

    fn batch_options(&mut self, ui: &mut egui::Ui) -> usize {
        use crate::export::Scope;
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("批量范围");
            ui.selectable_value(&mut self.batch_export.scope, Scope::All, "全部");
            ui.selectable_value(&mut self.batch_export.scope, Scope::Visible, "可见");
            ui.selectable_value(&mut self.batch_export.scope, Scope::Selected, "已选");
        });
        ui.horizontal_wrapped(|ui|{
            ui.label("同时导出");
            ui.checkbox(&mut self.batch_export.web,"网络版 2048");
            ui.checkbox(&mut self.batch_export.proof,"小样 960");
        });
        if self.batch_export.web||self.batch_export.proof {
            ui.weak("保留主规格。额外 JPG 以 sRGB 输出到子目录，长边只缩小，沿用水印并移除 EXIF。");
        }
        let count = match self.batch_export.scope {
            Scope::All => self.photos.len(),
            Scope::Visible => self.visible_indices().len(),
            Scope::Selected => {
                let hidden = self.hidden_selected_count();
                if hidden != 0 {
                    ui.colored_label(theme::current(ui.ctx()).status_warn, format!("包含 {hidden} 张已选但隐藏的照片"));
                }
                self.selected.len()
            }
        };
        let opts = &mut self.batch_export;
        ui.checkbox(&mut opts.rename, "批量重命名");
        if opts.rename {
            ui.horizontal(|ui| {
                ui.label("前缀");
                ui.add(egui::TextEdit::singleline(&mut opts.prefix).desired_width(110.0).char_limit(48));
                ui.label("起始号");
                ui.add(egui::DragValue::new(&mut opts.start).range(1..=999999));
            });
            let sample = opts.stem(std::path::Path::new(""), 0);
            ui.add(egui::Label::new(format!("示例  {sample}.{}", self.format.extension())).truncate());
        }
        count
    }

    /// Top-right Task Center popover toggled by the integrated titlebar「任务」button.
    pub(crate) fn task_center_window(&mut self, ctx: &egui::Context) {
        if !self.show_task_center {
            return;
        }
        let mut open = self.show_task_center;
        let mut do_delivery=false;
        let mut do_export_one = false;
        let mut do_export_all = false;
        egui::Window::new("任务中心")
            .id(egui::Id::new("studio-task-center"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .vscroll(true)
            .max_height((ctx.screen_rect().height() - 110.0).max(280.0))
            .anchor(egui::Align2::RIGHT_TOP, Vec2::new(-12.0, 48.0))
            .default_width(336.0)
            .show(ctx, |ui| {
                let pal = theme::current(ui.ctx());
                let p = self.exporter.progress();
                if self.loading.1 > 0 {
                    widgets::darkbox_frame(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let frac = (self.loading.0 as f32 / self.loading.1.max(1) as f32).clamp(0.0, 1.0);
                        ui.label(egui::RichText::new("图片导入队列").size(11.5).strong().color(pal.text_primary));
                        ui.add_space(3.0);
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_width(ui.available_width())
                                .animate(true)
                                .text(format!("已导入 {}/{}", self.loading.0, self.loading.1)),
                        );
                    });
                    ui.add_space(6.0);
                }

                widgets::darkbox_frame(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("导出任务队列").size(12.0).strong().color(pal.text_primary));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if p.active {
                                ui.spinner();
                                ui.label(egui::RichText::new(Self::stage_label(p.stage)).size(11.0).color(pal.accent));
                            } else if !p.failures.is_empty() {
                                ui.colored_label(pal.status_err, format!("失败 {} 张", p.failures.len()));
                            } else if p.done > 0 {
                                ui.colored_label(pal.status_ok, format!("已完成 {} 张", p.succeeded));
                            } else {
                                ui.label(egui::RichText::new("空闲").size(11.0).color(pal.text_muted));
                            }
                        });
                    });
                    ui.add_space(4.0);
                    if p.active || p.done > 0 || !p.failures.is_empty() {
                        let frac = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_width(ui.available_width())
                                .animate(p.active)
                                .text(format!("进度 {}/{}", p.done, p.total)),
                        );
                        if p.active && !p.current_name.is_empty() {
                            ui.add_space(3.0);
                            ui.label(egui::RichText::new(format!("当前：{}", p.current_name)).size(11.0).color(pal.text_secondary));
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if p.active {
                                if ui.small_button("取消导出").clicked() {
                                    self.exporter.cancel();
                                }
                            } else if !p.failures.is_empty() && ui.small_button("仅重试失败项").clicked() {
                                self.exporter.retry_failed();
                            }
                        });
                        if !p.failures.is_empty() {
                            ui.add_space(4.0);
                            egui::ScrollArea::vertical().max_height(96.0).show(ui, |ui| {
                                for (name, reason) in &p.failures {
                                    ui.colored_label(pal.status_err, format!("• {name}：{reason}"));
                                }
                            });
                        }
                    } else {
                        ui.label(
                            egui::RichText::new("当前暂无进行中的导出任务，可随时单张或批量导出。")
                                .size(11.0)
                                .color(pal.text_muted),
                        );
                    }
                });

                if ui.add_enabled(self.photo().is_some(),egui::Button::new("组照交付 · 分组匹配与异常复核…")).clicked(){
                    self.open_delivery(self.current,false);
                    do_delivery=true;
                }
                self.proof_controls(ui);
                let count = self.batch_options(ui);
                self.export_dimensions_ui(ui);
                let watermark = if self.watermark.enabled { "水印已开启" } else { "设置导出水印" };
                if ui.link(watermark).clicked() {
                    self.show_settings_window = true;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.photo().is_some(), egui::Button::new("导出当前图片…"))
                        .clicked()
                    {
                        do_export_one = true;
                    }
                    if ui
                        .add_enabled(
                            count > 0,
                            egui::Button::new(format!("批量导出 ({count} 张)…")),
                        )
                        .clicked()
                    {
                        do_export_all = true;
                    }
                });
            });
        self.show_task_center = open && !do_delivery;
        if do_export_one {
            self.export_dialog();
        }
        if do_export_all {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                self.export_batch(dir);
            }
        }
    }

    /// Studio AI Retouch Dialog supporting drag-and-drop reference imitation, multi-model selection,
    /// per-parameter revert chips, and hold-to-compare AI Before.
    pub(crate) fn trial_panel(&mut self, ctx: &egui::Context) {
        self.ai_prompt_focused = false;
        self.ai_compare_held = false;
        let pal = theme::current(ctx);
        let width = (ctx.available_rect().width() * 0.37).clamp(338., 490.);
        let response = egui::SidePanel::right("ai-trial-review")
            .exact_width(width)
            .resizable(false)
            .frame(egui::Frame::new().fill(pal.panel_bg)
                .inner_margin(egui::Margin::symmetric(theme::PANEL_INSET, theme::PANEL_TOP)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("AI 修图助手");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("收起").on_hover_text("保留试修，点击 AI 修图重新打开").clicked() {
                            self.show_ai_controls = false;
                        }
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical().id_salt("trial-options").auto_shrink([false, false])
                    .show(ui, |ui| self.assistant_trial(ui));
            });
        self.ai_dialog_rect = Some(response.response.rect);
        if self.ai_pending.is_none() { self.show_ai_controls = false; }
    }

    pub(crate) fn ai_dialog_window(&mut self, ctx: &egui::Context) {
        if !self.show_ai_controls {
            self.ai_prompt_focused = false;
            self.ai_dialog_rect = None;
            self.ai_compare_held = false;
            return;
        }
        // Upload pending AI reference thumbnail on UI thread
        if let Some(frame) = self.ai_ref_pending_thumb.take() {
            let tex = ctx.load_texture("ai-ref-thumb", frame.into_color_image(), egui::TextureOptions::LINEAR);
            self.ai_ref_thumb = Some(tex);
        }

        let mut open = self.show_ai_controls;
        let mut do_submit = false;
        let mut generation_hint=None;
        let mut do_undo_ai = false;
        let mut do_probe_models = false;
        let mut do_pick_ref = false;
        let mut do_clear_ref = false;
        let mut do_add_custom_model = false;
        let mut revert_chip_req: Option<(usize, usize)> = None;
        let mut compare_held_now = false;
        let mut prompt_focused = false;

        let files_hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let pointer_over_dialog = self
            .ai_dialog_rect
            .map(|r| ctx.pointer_hover_pos().map_or(false, |p| r.contains(p)))
            .unwrap_or(false);
        let drop_highlight = files_hovering && pointer_over_dialog;

        let win_resp = egui::Window::new("AI 修图助手")
            .id(egui::Id::new("ai-retouch-dialog"))
            .open(&mut open)
            .collapsible(true)
            .resizable(true)
            .vscroll(true)
            .max_height((ctx.screen_rect().height()-110.).max(240.))
            .default_height((ctx.screen_rect().height()-125.).clamp(390.,625.))
            .default_width(466.0)
            .min_width(370.0)
            .default_pos(Pos2::new(26.0, 58.0))
            .show(ctx, |ui| {
                let pal = theme::current(ui.ctx());
                let running = self.ai_running();
                let probing = self.ai_models_task.is_some();
                if self.ai_pending.is_some() {
                    self.assistant_trial(ui);
                    return;
                }

                // Row 1: Model selector + Refresh from gateway + Skill selector
                widgets::darkbox_frame(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("模型").size(11.5).strong().color(pal.text_secondary));
                        let model_display = if self.ai_model.is_empty() {
                            lumacore::ai::DEFAULT_MODEL.to_string()
                        } else {
                            self.ai_model.clone()
                        };
                        let mut picked_model = self.ai_model.clone();
                        egui::ComboBox::from_id_salt("ai-model-select")
                            .selected_text(model_display)
                            .width(216.0)
                            .show_ui(ui, |ui| {
                                for m in &self.ai_models {
                                    ui.selectable_value(&mut picked_model, m.clone(), m);
                                }
                            });
                        if picked_model != self.ai_model {
                            self.ai_model = picked_model;
                        }
                        if ui
                            .add_enabled(!probing, egui::Button::new(if probing { "刷新中…" } else { "刷新模型" }).small())
                            .on_hover_text("向当前 OpenAI 兼容网关请求 GET /v1/models 获取最新可用模型列表")
                            .clicked()
                        {
                            do_probe_models = true;
                        }
                        if probing {
                            ui.spinner();
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("自定义").size(11.0).color(pal.text_muted));
                        let cm_edit = ui.add(
                            egui::TextEdit::singleline(&mut self.ai_custom_model)
                                .margin(egui::Margin::symmetric(6, 3))
                                .hint_text("输入网关模型名称")
                                .desired_width(198.0),
                        );
                        prompt_focused |= cm_edit.has_focus();
                        if ui
                            .add_enabled(!self.ai_custom_model.trim().is_empty(), egui::Button::new("选用").small())
                            .clicked()
                            || (cm_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            do_add_custom_model = true;
                        }
                        ui.separator();
                        ui.label(egui::RichText::new("技能").size(11.0).color(pal.text_secondary));
                        let selected_skill = self
                            .catalog
                            .skill(&self.ai_skill)
                            .map(|s| s.title.clone())
                            .unwrap_or_else(|| self.ai_skill.clone());
                        egui::ComboBox::from_id_salt("ai-skill-dialog")
                            .selected_text(selected_skill)
                            .width(94.0)
                            .show_ui(ui, |ui| {
                                for skill in &self.catalog.skills {
                                    let from_pack = self.catalog.source_of(&skill.id).is_some();
                                    let label = if from_pack {
                                        format!("{}（{} · 包）", skill.title, skill.id)
                                    } else {
                                        format!("{}（{}）", skill.title, skill.id)
                                    };
                                    if ui.selectable_value(&mut self.ai_skill, skill.id.clone(), label).clicked() {
                                        self.scenic_panel=skill.id=="landscape";
                                    }
                                }
                            });
                    });
                });

                ui.add_space(6.0);

                self.assistant_options(ui);
                ui.add_space(6.);
                // A reference can be used locally even when image transmission is disabled.
                let ref_frame = egui::Frame::new()
                    .fill(if drop_highlight { pal.accent_glass } else { pal.glass_well_bg })
                    .stroke(Stroke::new(
                        if drop_highlight { 1.6_f32 } else { 1.0_f32 },
                        if drop_highlight { pal.accent_border } else { pal.glass_border },
                    ))
                    .corner_radius(CornerRadius::same(theme::RADIUS))
                    .inner_margin(egui::Margin::symmetric(10, 7));
                ref_frame.show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("参考图仿修").size(12.0).strong().color(pal.text_primary));
                        ui.label(
                            egui::RichText::new(if drop_highlight {
                                "松开以设为 AI 仿修参考图"
                            } else {
                                "支持点击导入或直接拖入参考图"
                            })
                            .size(10.5)
                            .color(if drop_highlight { pal.text_primary } else { pal.text_muted }),
                        );
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let (thumb_rect, _) = ui.allocate_exact_size(Vec2::new(76.0, 56.0), Sense::hover());
                        ui.painter().rect_filled(thumb_rect, CornerRadius::same(theme::RADIUS), pal.histogram_bg);
                        if let Some(tex) = &self.ai_ref_thumb {
                            paint_thumbnail(ui, tex, thumb_rect, CornerRadius::same(theme::RADIUS));
                        } else {
                            ui.painter().text(
                                thumb_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                if drop_highlight { "松开导入" } else { "拖入参考图" },
                                egui::FontId::proportional(10.0),
                                if drop_highlight { pal.text_primary } else { pal.text_muted },
                            );
                        }
                        ui.painter().rect_stroke(
                            thumb_rect,
                            CornerRadius::same(theme::RADIUS),
                            Stroke::new(
                                1.0_f32,
                                if self.ai_ref_image.is_some() || drop_highlight {
                                    pal.accent_border
                                } else {
                                    pal.glass_border_strong
                                },
                            ),
                            egui::StrokeKind::Middle,
                        );

                        ui.vertical(|ui| {
                            let ref_lbl = if self.ai_ref_name.is_empty() {
                                "尚未导入参考图（可留空指令直接仿修）".to_string()
                            } else {
                                format!("已导入：{}", self.ai_ref_name)
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(ref_lbl)
                                        .size(11.5)
                                        .color(if self.ai_ref_image.is_some() { pal.text_primary } else { pal.text_muted }),
                                )
                                .truncate(),
                            );
                            ui.horizontal(|ui| {
                                if ui.add_enabled(!running, egui::Button::new("导入参考图…").small()).clicked() {
                                    do_pick_ref = true;
                                }
                                if ui
                                    .add_enabled(!running && self.ai_ref_image.is_some(), egui::Button::new("清除").small())
                                    .clicked()
                                {
                                    do_clear_ref = true;
                                }
                            });
                            if self.layer_scope.is_none(){
                                ui.checkbox(&mut self.ai_ref_sync_color_match, "同步挂载到第 3 组「AI 仿色」");
                            }else{ui.small("参考只用于比较，不改动底图仿色。");}
                        });
                    });
                });

                ui.add_space(6.0);

                // Row 3: Quick prompt chips
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    let chips: &[(&str, &str)] = if self.scenic_panel && self.layer_scope.is_none() {
                        if self.ai_ref_image.is_some(){
                            &[("参考光色","参考第二张图的明暗和颜色，保持第一张的云层和地形"),("只仿天空","参考第二张图，只调整第一张图的天空色调和高光"),("参考胶片","按参考图的色彩选一款合适的内置胶片 LUT，先用低强度试色")]
                        }else{
                            &[("远山祛雾","只对山体适度祛雾，保留天空和前景"),("保留晚霞","保护落日高光和天空颜色，轻提暗部，保留剪影"),("林木层次","林木增加层次，避免绿色过饱和，保留自然晨雾"),("富士 CC","只套用富士 CC 经典正片内置 LUT，强度 75%"),("电影 250D","只套用柯达 VISION3 250D / 2383，强度 55%")]
                        }
                    }else if self.ai_ref_image.is_some() {
                        &[
                            ("完全仿参考图", "请全面仿照参考图的影调、色温色调、肤色质感与氛围进行修图"),
                            ("只仿色调", "只仿照参考图的整体曝光、色温色调和色彩风格，保持人物五官自然"),
                            ("仿肤色+妆容", "仿照参考图的通透肤色质感与妆容风格，保留自然皮肤纹理"),
                            ("清透棚拍", "仿照参考图风格，同时轻微祛痘并提亮肤色"),
                        ]
                    } else {
                        &[
                            ("清透自然磨皮", "自然清透磨皮，轻微祛痘提亮肤色，保留真实质感"),
                            ("胶片暖调", "柔和日系暖调胶片质感，轻微高光压制与自然颗粒"),
                            ("精致五官", "自然瘦脸提拉下颌线，轻微放大眼睛并提亮眼神"),
                            ("通透冷白皮", "肤色透亮美白，适当去黄提气色，背景保持自然"),
                            ("富士 NC", "只用富士 NC 经典负片内置色表，强度 60%，保留其他调整"),
                            ("Portra", "只用柯达 Portra 400 内置色表，强度 55%，保持五官不变"),
                        ]
                    };
                    if let Some(hint)=self.photo().and_then(|p|p.framepick.as_ref()).and_then(|m|m.suggestion()) {
                        if ui.add_enabled(!running && !self.ai_prompt.contains(&hint),egui::Button::new("用拾帧建议"))
                            .on_hover_text(format!("{hint}\n只填入题材、分数和曝光建议，确认后再提交。")).clicked(){
                            if !self.ai_prompt.is_empty(){self.ai_prompt.push('\n');}
                            self.ai_prompt.push_str(&hint);
                        }
                    }
                    for &(short, full) in chips {
                        if ui
                            .add_enabled(
                                !running,
                                egui::Button::new(egui::RichText::new(short).size(10.5))
                                    .fill(pal.glass_card_bg)
                                    .corner_radius(CornerRadius::same(theme::RADIUS)),
                            )
                            .clicked()
                        {
                            self.ai_prompt = full.to_string();
                        }
                    }
                });

                ui.add_space(5.0);

                // Row 4: Instruction input + Action buttons (including Hold-to-Compare AI Before!)
                let edit = ui.add_enabled(
                    !running,
                    egui::TextEdit::multiline(&mut self.ai_prompt)
                        .margin(egui::Margin::symmetric(8, 6))
                        .desired_rows(2)
                        .desired_width(ui.available_width())
                        .hint_text(if self.scenic_panel&&self.layer_scope.is_none(){
                            "例如，远山适度祛雾，保留晨雾和水面倒影"
                        }else if self.ai_ref_image.is_some() {
                            "可补充要求（如：只仿色调和肤色，不要瘦脸），也可留空直接仿修"
                        } else {
                            "描述修图需求，如：肤色白一点、提亮曝光、祛痘、加胶片暖调"
                        }),
                );
                prompt_focused |= edit.has_focus();
                if self.layer_scope.is_none() && !running && self.photo().is_some(){
                    if let Some((kind,label))=crate::subscription::Portrait::hint(&self.ai_prompt){
                        ui.horizontal_wrapped(|ui|{
                            ui.small("涉及生成内容");
                            if ui.add_enabled(self.subscription.available_for_trial(),
                                egui::Button::new(format!("带入「{label}」选区…")))
                                .on_hover_text("只带入文字要求。请在订阅面板中单独核对并确认附件。")
                                .clicked(){generation_hint=Some(kind);}
                        });
                    }
                }
                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    let can_send = self.can_submit_ai_request();
                    let btn_text = if running {
                        "AI 生成中…".to_string()
                    } else if self.ai_ref_image.is_some() && self.ai_prompt.trim().is_empty() {
                        "仿照参考图修图".to_string()
                    } else if self.ai_ref_image.is_some() {
                        "结合参考图修图".to_string()
                    } else {
                        "发送给 AI 修图".to_string()
                    };
                    if ui
                        .add_enabled(
                            can_send,
                            egui::Button::new(
                                egui::RichText::new(btn_text)
                                    .strong()
                                    .color(if can_send { Color32::WHITE } else { pal.text_secondary }),
                            )
                            .fill(if can_send { pal.accent } else { pal.glass_card_bg })
                            .min_size(Vec2::new(124.0, 28.0)),
                        )
                        .clicked()
                    {
                        do_submit = true;
                    }
                    if running {
                        ui.spinner();
                        if ui.small_button("停止").clicked(){ self.stop_ai(); }
                        return;
                    }
                    let undo_here = self.can_undo_ai();
                    if ui
                        .add_enabled(undo_here, egui::Button::new("撤销上次 AI").min_size(Vec2::new(86.0, 28.0)))
                        .clicked()
                    {
                        do_undo_ai = true;
                    }
                    let cmp_btn = ui
                        .add_enabled(
                            undo_here,
                            egui::Button::new("按住对比 AI 前").min_size(Vec2::new(104.0, 28.0)),
                        )
                        .on_hover_text("按住预览本次 AI 修图前的效果，松开恢复");
                    compare_held_now = undo_here && cmp_btn.is_pointer_button_down_on();
                });

                // Row 5: Recent conversation history with clickable per-parameter revert chips!
                if let Some(photo) = self.photo().filter(|p| self.ai_history.iter().any(|entry| entry.photo_id == p.id)) {
                    ui.add_space(6.0);
                    ui.separator();
                    ui.label(egui::RichText::new("最近对话（点击改动胶囊可单项还原）").size(10.5).color(pal.text_muted));
                    egui::ScrollArea::vertical()
                        .id_salt("ai-history-scroll")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for (entry_idx, entry) in self.ai_history.iter().enumerate().rev()
                                .filter(|(_, entry)| entry.photo_id == photo.id)
                                .take(6)
                            {
                                widgets::darkbox_frame(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(egui::RichText::new(&entry.prompt).size(11.0).strong().color(pal.text_primary));
                                        ui.label(egui::RichText::new(format!("[{}]", entry.model)).size(10.0).color(pal.accent));
                                        if !entry.ref_name.is_empty() {
                                            ui.label(egui::RichText::new(format!("参考:{}", entry.ref_name)).size(10.0).color(pal.badge_new_fg));
                                        }
                                    });
                                    ui.label(
                                        egui::RichText::new(&entry.result_line)
                                            .size(10.5)
                                            .color(if entry.ok { pal.status_ok } else { pal.status_err }),
                                    );
                                    if !entry.changes.is_empty() {
                                        ui.add_space(3.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                            for (chip_idx, chip) in entry.changes.iter().enumerate() {
                                                let delta = chip.after - chip.before;
                                                let sign = if delta >= 0.0 { "+" } else { "" };
                                                let can_revert = chip.can_revert(&photo.params);
                                                let chip_txt = if can_revert {
                                                    format!("{} {sign}{:.0} ×", chip.label, delta.round())
                                                } else if (crate::gui::effective_param(&photo.params, &chip.key) - chip.before).abs() <= 1e-4 {
                                                    format!("{} 已还原", chip.label)
                                                } else {
                                                    format!("{} 已修改", chip.label)
                                                };
                                                let btn = egui::Button::new(
                                                    egui::RichText::new(chip_txt).size(10.0).color(if !can_revert {
                                                        pal.text_muted
                                                    } else {
                                                        pal.text_primary
                                                    }),
                                                )
                                                .fill(if !can_revert { pal.glass_well_bg } else { pal.glass_card_bg })
                                                .stroke(Stroke::new(
                                                    1.0_f32,
                                                    if !can_revert { pal.glass_border } else { pal.accent_border },
                                                ))
                                                .corner_radius(CornerRadius::same(theme::SURFACE_RADIUS));
                                                if ui
                                                    .add_enabled(can_revert, btn)
                                                    .on_hover_text(format!(
                                                        "点击仅将「{}」从 {:.0} 还原回 {:.0}",
                                                        chip.label,
                                                        chip.after.round(),
                                                        chip.before.round()
                                                    ))
                                                    .clicked()
                                                {
                                                    revert_chip_req = Some((entry_idx, chip_idx));
                                                }
                                            }
                                        });
                                    }
                                });
                                ui.add_space(3.0);
                            }
                        });
                }
            });

        self.ai_dialog_rect = win_resp.map(|r| r.response.rect);
        self.show_ai_controls = open && !self.subscription.open;
        self.ai_prompt_focused = prompt_focused;

        if compare_held_now && !self.ai_compare_held {
            self.preview_override_seq = self.preview_override_seq.wrapping_add(1).max(1);
            self.ai_compare_gen = u64::MAX - self.preview_override_seq;
        }
        self.ai_compare_held = compare_held_now;

        if let Some((e_idx, c_idx)) = revert_chip_req {
            self.revert_ai_change(e_idx, c_idx);
        }
        if do_probe_models {
            self.start_ai_models_probe();
        }
        if do_add_custom_model {
            self.add_custom_ai_model();
        }
        if do_pick_ref {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("参考图片", &["jpg", "jpeg", "png", "tif", "tiff", "webp", "bmp"])
                .pick_file()
            {
                self.load_ai_reference_file(&path);
            }
        }
        if do_clear_ref {
            self.clear_ai_reference();
        }
        if let Some(kind)=generation_hint{
            self.prepare_portrait_prompt(kind);
        }else if do_submit {
            self.ai_request();
        }
        if do_undo_ai {
            self.undo_ai();
        }
    }

    /// Floating Studio Settings window toggled from top header「设置」button.
    pub(crate) fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings_window {
            return;
        }
        let mut open = self.show_settings_window;
        egui::Window::new("光屿修图 · 设置")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(388.0)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(theme::GAP);
                widgets::segmented_tabs(ui, &["导出", "水印", "选片交付", "工作台"], &mut self.settings_tab);
                ui.add_space(theme::GAP);
                let show_export = self.settings_tab == 0;
                let mut count = 0;
                egui::ScrollArea::vertical()
                    .id_salt(("settings-tab", self.settings_tab))
                    .max_height((ctx.screen_rect().height() - 200.0).max(260.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        match self.settings_tab {
                            1 => self.watermark_settings(ui),
                            2 => {
                                ui.label("离线选片册");
                                ui.weak("导出当前可见照片的文件名和缩略图。对方在浏览器勾选并下载清单后，将 JSON 文件读回即可选中照片。");
                                ui.add_space(theme::GAP);
                                self.proof_controls(ui);
                                ui.weak("读回时请保持原文件位置及可见照片范围。");
                            }
                            3 => {
                                self.folder_watch.show(ui);
                                ui.separator();
                                self.workspace_settings(ui);
                            }
                            _ => {
                                self.settings_contents(ui);
                                count = self.batch_options(ui);
                            }
                        }
                    });
                if !show_export {
                    ui.add_space(theme::GAP);
                    if ui.add_sized([ui.available_width(), theme::CONTROL_H], egui::Button::new("转到导出设置")).clicked() {
                        self.settings_tab = 0;
                    }
                    return;
                }
                ui.add_space(6.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.add_enabled(self.photo().is_some(), egui::Button::new("导出当前图片…")).clicked() {
                        self.export_dialog();
                    }
                    if ui.add_enabled(count > 0, egui::Button::new(format!("批量导出 ({count} 张)…"))).clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            self.export_batch(dir);
                        }
                    }
                });
            });
        self.show_settings_window = open;
    }

    /// Modal dialog for saving current parameters into「人像预设 → 我的」.
    pub(crate) fn save_preset_modal(&mut self, ctx: &egui::Context) {
        let Some(mut name) = self.save_preset_dialog.clone() else { return };
        let mut keep_open = true;
        let mut do_save = false;
        egui::Window::new("保存为自定义预设")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(300.0)
            .show(ctx, |ui| {
                ui.label("预设名称：");
                let resp = ui.add(egui::TextEdit::singleline(&mut name).desired_width(270.0));
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    do_save = true;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(egui::RichText::new("保存").color(Color32::WHITE)).fill(theme::ACCENT)).clicked() {
                        do_save = true;
                    }
                    if ui.button("取消").clicked() {
                        keep_open = false;
                    }
                });
            });
        if do_save {
            if let Some(photo) = self.photo() {
                let params = photo.params.clone();
                let mut store = self.user_presets.clone();
                let saved_name = store.add(name, params).name.clone();
                if !self.commit_user_presets(store) {
                    self.save_preset_dialog = Some(saved_name);
                    return;
                }
                self.preset_drawer_tab = 1;
                self.show_preset_panel = true;
                self.status = format!("已保存预设「{saved_name}」");
            }
            self.save_preset_dialog = None;
        } else if keep_open {
            self.save_preset_dialog = Some(name);
        } else {
            self.save_preset_dialog = None;
        }
    }

    #[cfg(feature = "ort")]
    fn start_auto_anchor_detect(&mut self) {
        let Some(photo) = self.photo() else { return };
        if self.anchor_task.is_some() {
            return;
        }
        let Some(model) = lumacore::face::default_model() else {
            self.status = "未找到 YuNet 人脸模型".into();
            return;
        };
        let base = Arc::clone(&photo.base);
        let id = photo.detection_key();
        let crop = photo.crop;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let base = if crop.is_identity() { base } else { Arc::new(crop.apply(&base)) };
            let result = match lumacore::face::detect(&base, &model) {
                Ok(Some(a)) => Ok(Anchors {
                    left_eye: a.left_eye,
                    right_eye: a.right_eye,
                    nose: a.nose,
                    chin: a.chin,
                    ..Default::default()
                }),
                Ok(None) => Err("没有检测到人脸".to_string()),
                Err(e) => Err(format!("锚点检测失败：{e}")),
            };
            let _ = tx.send(result);
        });
        self.anchor_task = Some((id, rx));
    }
}

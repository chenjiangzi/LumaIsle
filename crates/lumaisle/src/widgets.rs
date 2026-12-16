//! Studio controls shared by the adjustment panels, tool rail and canvas toolbar.

use eframe::egui::{self, Color32, CornerRadius, FontId, Key, Pos2, Rect, Response, Sense, Stroke, Vec2};

use crate::{
    glass::{self, GlassKind},
    motion::{self, SpringConfig},
    theme::{self, Icon},
};

/// Leave one gutter for the section chevron or the changed-value marker.
pub(crate) const LABEL_INSET: f32 = 8.0 + theme::GAP;
const VALUE_BOX: Vec2 = Vec2::new(46.0, 20.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackStyle {
    Standard,
    Temperature,
    Tint,
    ColorAccent(Color32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeKind {
    New,
    Beta,
}

#[derive(Clone)]
pub struct SliderOutcome {
    #[allow(dead_code)]
    pub response: Response,
    pub changed: bool,
    pub drag_started: bool,
    pub drag_stopped: bool,
    /// True when modified outside a continuous drag (click-jump, double-click reset, inline edit).
    pub discrete_change: bool,
}

/// Two-row photography slider with inline editing and double-click reset.
#[allow(clippy::too_many_arguments)]
pub fn precision_slider(
    ui: &mut egui::Ui,
    id_salt: &str,
    label: &str,
    badge: Option<BadgeKind>,
    tooltip: Option<&str>,
    value: &mut f32,
    min: f32,
    max: f32,
    default: f32,
    style: TrackStyle,
) -> SliderOutcome {
    let mode = theme::mode(ui.ctx());
    let pal = theme::palette(mode);
    let enabled = ui.is_enabled();
    let edit_id = ui.make_persistent_id(("inline_edit", id_salt));
    let mut editing_buf: Option<String> = ui.ctx().data(|d| d.get_temp(edit_id));
    let mut discrete_change = false;
    let mut changed = false;

    // Reserve the same gutter as the section heading even for unmodified controls.
    let is_modified = (*value - default).abs() > 1e-4;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::GAP;
        let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(LABEL_INSET - theme::GAP, 12.0), Sense::hover());
        if enabled && is_modified {
            let dot_t = motion::spring_bool(ui.ctx(), ui.make_persistent_id(("sdot", id_salt)), true, SpringConfig::SNAPPY);
            ui.painter().circle_filled(dot_rect.center(), 2.1 * dot_t.clamp(0.4, 1.15), pal.accent);
        }
        let label_color = if enabled { pal.text_primary } else { pal.text_secondary };
        let lbl = ui.label(egui::RichText::new(label).size(12.0).color(label_color));
        if let Some(tip) = tooltip {
            lbl.on_hover_text(tip);
        }
        if let Some(kind) = badge {
            let (txt, bg, fg) = match kind {
                BadgeKind::New => ("new", pal.badge_new_bg, pal.badge_new_fg),
                BadgeKind::Beta => ("beta", pal.badge_beta_bg, pal.badge_beta_fg),
            };
            egui::Frame::new()
                .fill(if enabled { bg } else { pal.glass_well_bg })
                .corner_radius(CornerRadius::same(theme::INNER_RADIUS))
                .inner_margin(egui::Margin::symmetric(5, 1))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(txt).size(9.5).color(if enabled { fg } else { pal.text_disabled }));
                });
        }
        if let Some(tip) = tooltip {
            let (q_rect, q_resp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
            let q_col = if q_resp.hovered() { pal.text_primary } else { pal.text_muted };
            ui.painter().circle_stroke(q_rect.center(), 5.5, Stroke::new(1.0_f32, q_col));
            ui.painter().text(q_rect.center(), egui::Align2::CENTER_CENTER, "?", FontId::proportional(9.5), q_col);
            q_resp.on_hover_text(tip);
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(buf) = editing_buf.as_mut().filter(|_| enabled) {
                let te = ui.add(
                    egui::TextEdit::singleline(buf)
                        .id(edit_id.with("input"))
                        .margin(egui::Margin::symmetric(theme::GAP as i8, 2))
                        .desired_width(VALUE_BOX.x - 2.0 * theme::GAP)
                        .min_size(VALUE_BOX)
                        .background_color(pal.histogram_bg)
                        .horizontal_align(egui::Align::RIGHT)
                        .font(FontId::monospace(11.5)),
                );
                if !te.has_focus() && !te.lost_focus() {
                    te.request_focus();
                }
                let (enter, esc, up, down, shift) = ui.input(|i| {
                    (
                        i.key_pressed(Key::Enter),
                        i.key_pressed(Key::Escape),
                        i.key_pressed(Key::ArrowUp),
                        i.key_pressed(Key::ArrowDown),
                        i.modifiers.shift,
                    )
                });
                if up || down {
                    let step = if shift { 10.0 } else { 1.0 };
                    let cur = buf.trim().parse::<f32>().unwrap_or(*value);
                    let next = (cur + if up { step } else { -step }).round().clamp(min, max);
                    *buf = format!("{next:.0}");
                }
                let commit = enter || (te.lost_focus() && !esc);
                if commit {
                    if let Ok(parsed) = buf.trim().parse::<f32>() {
                        let clamped = parsed.round().clamp(min, max);
                        if (clamped - *value).abs() > 1e-4 {
                            *value = clamped;
                            changed = true;
                            discrete_change = true;
                        }
                    }
                    ui.ctx().data_mut(|d| d.remove::<String>(edit_id));
                } else if esc {
                    ui.ctx().data_mut(|d| d.remove::<String>(edit_id));
                } else {
                    ui.ctx().data_mut(|d| d.insert_temp(edit_id, buf.clone()));
                }
            } else {
                let (rect, resp) = ui.allocate_exact_size(VALUE_BOX, Sense::click());
                let hovered = enabled && resp.hovered();
                let fill = if enabled && is_modified { pal.accent_glass } else { pal.histogram_bg };
                ui.painter().rect_filled(rect, theme::INNER_RADIUS, fill);
                if hovered {
                    ui.painter().rect_stroke(
                        rect, theme::INNER_RADIUS, Stroke::new(1.0_f32, pal.accent_border), egui::StrokeKind::Inside,
                    );
                }
                let color = match (enabled, is_modified, hovered) {
                    (false, _, _) => pal.text_secondary,
                    (_, true, _) => pal.accent_hover,
                    (_, _, true) => pal.text_primary,
                    _ => pal.text_secondary,
                };
                let text = format!("{:.0}", *value);
                ui.painter().text(
                    rect.right_center() - Vec2::new(theme::GAP, 0.0),
                    egui::Align2::RIGHT_CENTER, &text, FontId::monospace(11.5), color,
                );
                if resp.on_hover_cursor(egui::CursorIcon::Text).on_hover_text("点击输入数值，双击滑杆复位默认").clicked() {
                    ui.ctx().data_mut(|d| d.insert_temp(edit_id, text));
                }
            }
        });
    });

    // Keep the thumb within the row at either end of the range.
    let width = ui.available_width().max(56.0);
    let desired = Vec2::new(width, 16.0);
    let (rect, mut response) = ui.allocate_exact_size(desired, Sense::click_and_drag());
    let pad = theme::GAP;
    let track_left = rect.left() + pad;
    let track_right = (rect.right() - pad).max(track_left + 1.0);
    let track_w = track_right - track_left;
    let cy = rect.center().y;
    let span = (max - min).max(1e-6);

    let val_to_x = |v: f32| -> f32 { track_left + ((v - min) / span).clamp(0.0, 1.0) * track_w };
    let x_to_val = |x: f32| -> f32 {
        let t = ((x - track_left) / track_w).clamp(0.0, 1.0);
        (min + t * span).round().clamp(min, max)
    };

    let drag_started = enabled && response.drag_started();
    let drag_stopped = enabled && response.drag_stopped();

    if enabled {
        if response.double_clicked() {
            if (*value - default).abs() > 1e-4 {
                *value = default;
                changed = true;
                discrete_change = true;
                response.mark_changed();
            }
        } else if response.dragged() || response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let next = x_to_val(pos.x);
                if (next - *value).abs() > 1e-4 {
                    *value = next;
                    changed = true;
                    if !response.dragged() && !drag_started && !drag_stopped {
                        discrete_change = true;
                    }
                    response.mark_changed();
                }
            }
        }
    }

    let painter = ui.painter();
    let track_h = if matches!(style, TrackStyle::Temperature | TrackStyle::Tint) { 3.0 } else { 2.5 };
    let track_rect = Rect::from_min_max(
        Pos2::new(track_left, cy - track_h * 0.5),
        Pos2::new(track_right, cy + track_h * 0.5),
    );
    let base_track_col = if enabled { pal.track_base } else { pal.track_disabled };

    match style {
        TrackStyle::Temperature if enabled => {
            paint_gradient_bar(painter, track_rect, Color32::from_rgb(72, 162, 248), Color32::from_rgb(172, 180, 194), Color32::from_rgb(246, 182, 72));
        }
        TrackStyle::Tint if enabled => {
            paint_gradient_bar(painter, track_rect, Color32::from_rgb(78, 206, 128), Color32::from_rgb(172, 180, 194), Color32::from_rgb(234, 98, 192));
        }
        _ => {
            painter.rect_filled(track_rect, CornerRadius::same(2), base_track_col);
        }
    }

    let bidirectional = min < 0.0 && max > 0.0;
    if bidirectional {
        let zx = val_to_x(0.0);
        let tick_col = if enabled { pal.text_muted } else { pal.track_disabled };
        painter.line_segment([Pos2::new(zx, cy - 3.5), Pos2::new(zx, cy + 3.5)], Stroke::new(1.0_f32, tick_col));
    }

    let hx = val_to_x(*value);
    if !matches!(style, TrackStyle::Temperature | TrackStyle::Tint) {
        let fill_col = if !enabled {
            pal.track_disabled
        } else {
            match style {
                TrackStyle::ColorAccent(c) => c,
                _ => pal.accent,
            }
        };
        let anchor_x = if bidirectional { val_to_x(0.0) } else { track_left };
        let (x0, x1) = if hx >= anchor_x { (anchor_x, hx) } else { (hx, anchor_x) };
        if x1 - x0 > 0.5 {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x0, cy - track_h * 0.5), Pos2::new(x1, cy + track_h * 0.5)),
                CornerRadius::same(2),
                fill_col,
            );
        }
    }

    // A quiet ring keeps the thumb visible over both ends of a color ramp.
    let active_interact = enabled && (response.dragged() || response.hovered());
    let interact_t = motion::spring_bool(
        ui.ctx(),
        ui.make_persistent_id(("sthumb", id_salt)),
        active_interact,
        SpringConfig::SNAPPY,
    );
    let drag_t = motion::spring_bool(
        ui.ctx(),
        ui.make_persistent_id(("sdrag", id_salt)),
        enabled && response.dragged(),
        SpringConfig::SNAPPY,
    );
    let radius = 4.5 + interact_t * 0.9 + drag_t * 0.5;
    let thumb_center = Pos2::new(hx, cy);

    if interact_t > 0.02 {
        painter.circle_filled(
            thumb_center,
            radius + 3.2 * interact_t,
            Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), (62.0 * interact_t) as u8),
        );
    }
    let thumb_fill = if !enabled {
        pal.text_disabled
    } else {
        pal.thumb_fill
    };
    let thumb_ring = if !enabled {
        pal.glass_border
    } else if active_interact {
        pal.accent_border
    } else {
        pal.thumb_ring
    };
    painter.circle_filled(thumb_center, radius, thumb_fill);
    painter.circle_stroke(thumb_center, radius, Stroke::new(1.0_f32, thumb_ring));

    // Floating Liquid Glass numeric HUD pill directly above the thumb while dragging
    if drag_t > 0.05 {
        let hud_layer = egui::LayerId::new(egui::Order::Foreground, ui.make_persistent_id(("slider_hud", id_salt)));
        let hud_painter = ui.ctx().layer_painter(hud_layer);
        let txt = format!("{:.0}", *value);
        let galley = hud_painter.layout_no_wrap(txt, FontId::monospace(11.0), pal.text_primary);
        let w = (galley.size().x + 14.0).max(30.0);
        let h = galley.size().y + 7.0;
        let lift = (1.0 - drag_t.clamp(0.0, 1.0)) * 5.0;
        let center = Pos2::new(hx, rect.top() - h * 0.5 - 5.0 + lift);
        let pill = Rect::from_center_size(center, Vec2::new(w, h));
        glass::paint_glass_surface(&hud_painter, pill, theme::RADIUS, GlassKind::FloatingCapsule, mode, 1.0, 0.7, None);
        hud_painter.galley(
            Pos2::new(pill.center().x - galley.size().x * 0.5, pill.center().y - galley.size().y * 0.5),
            galley,
            pal.text_primary,
        );
    }

    SliderOutcome { response, changed, drag_started, drag_stopped, discrete_change }
}

fn paint_gradient_bar(painter: &egui::Painter, rect: Rect, left: Color32, mid: Color32, right: Color32) {
    // Shared vertices prevent seams between adjacent colors at fractional DPI scales.
    let radius = rect.height() * 0.5;
    let start = rect.left_center() + Vec2::new(radius, 0.0);
    let end = rect.right_center() - Vec2::new(radius, 0.0);
    let mut mesh = egui::Mesh::default();
    for (x, color) in [(start.x, left), (rect.center().x, mid), (end.x, right)] {
        mesh.colored_vertex(Pos2::new(x, rect.top()), color);
        mesh.colored_vertex(Pos2::new(x, rect.bottom()), color);
    }
    mesh.indices = vec![0, 2, 1, 1, 2, 3, 2, 4, 3, 3, 4, 5];
    painter.add(egui::Shape::mesh(mesh));
    painter.circle_filled(start, radius, left);
    painter.circle_filled(end, radius, right);
}

/// Recessed well for inset controls and AI history.
pub fn darkbox_frame<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme::current(ui.ctx()).glass_well_bg)
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(egui::Margin::same(theme::GAP as i8))
        .show(ui, add_contents)
        .inner
}

/// Segmented tab bar with an animated selection indicator.
pub fn segmented_tabs(ui: &mut egui::Ui, labels: &[&str], current: &mut usize) -> bool {
    let mut changed = false;
    let mode = theme::mode(ui.ctx());
    let pal = theme::palette(mode);
    let n = labels.len().max(1);
    let avail = ui.available_width().max(80.0);
    let (outer_rect, _) = ui.allocate_exact_size(Vec2::new(avail, theme::CONTROL_H), Sense::hover());

    // Paint frosted outer trough
    glass::paint_glass_surface(ui.painter(), outer_rect, theme::RADIUS, GlassKind::Well, mode, 0.0, 0.0, None);

    let pad = (theme::RADIUS - theme::INNER_RADIUS) as f32;
    let inner = outer_rect.shrink(pad);
    let seg_w = inner.width() / n as f32;

    // Spring-animated sliding glass thumb pill!
    let spring_id = ui.make_persistent_id(("seg-glass-pill", labels.first().copied().unwrap_or(""), n));
    let cur_clamped = (*current).min(n - 1);
    let anim_idx = motion::spring(ui.ctx(), spring_id, cur_clamped as f32, SpringConfig::SNAPPY);
    let pill_x = inner.left() + anim_idx.clamp(0.0, (n - 1) as f32) * seg_w;
    let pill_rect = Rect::from_min_size(Pos2::new(pill_x, inner.top()), Vec2::new(seg_w, inner.height()));
    let ptr = ui.ctx().pointer_hover_pos();
    let pill_hovered = ptr.map_or(false, |p| pill_rect.contains(p));
    glass::paint_glass_surface(
        ui.painter(),
        pill_rect,
        theme::INNER_RADIUS,
        GlassKind::ActivePill,
        mode,
        if pill_hovered { 0.8 } else { 0.2 },
        0.55,
        ptr,
    );

    // Interactive transparent hit regions & labels on top of the gliding pill
    for (i, label) in labels.iter().enumerate() {
        let seg_rect = Rect::from_min_size(Pos2::new(inner.left() + i as f32 * seg_w, inner.top()), Vec2::new(seg_w, inner.height()));
        let resp = ui.interact(seg_rect, ui.make_persistent_id(("seg-btn", label, i)), Sense::click());
        let selected = cur_clamped == i;
        let text_col = if selected || resp.hovered() {
            pal.text_primary
        } else {
            pal.text_secondary
        };
        ui.painter().text(
            seg_rect.center(),
            egui::Align2::CENTER_CENTER,
            *label,
            FontId::proportional(11.5),
            text_col,
        );
        if resp.clicked() && !selected {
            *current = i;
            changed = true;
        }
    }
    changed
}

/// Collapsible section header with a rotating chevron, change count and reset.
pub fn section_header_with_reset<R>(
    ui: &mut egui::Ui,
    id_salt: &str,
    title: &str,
    badge: Option<BadgeKind>,
    changed_count: usize,
    default_open: bool,
    force_open: bool,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> (Option<R>, bool, Response) {
    let pal = theme::current(ui.ctx());
    let id = ui.make_persistent_id(("section_open", id_salt));
    let mut is_open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(default_open);
    if force_open {
        is_open = true;
    }

    let open_t = motion::spring_bool(
        ui.ctx(),
        ui.make_persistent_id(("section_anim", id_salt)),
        is_open,
        SpringConfig::FLUID,
    );

    let mut reset_clicked = false;
    let avail_w = ui.available_width().max(120.0);
    let (header_rect, header_bg_resp) = ui.allocate_exact_size(Vec2::new(avail_w, theme::CONTROL_H), Sense::click());

    let hover_t = motion::spring_bool(
        ui.ctx(),
        ui.make_persistent_id(("section_hov", id_salt)),
        header_bg_resp.hovered(),
        SpringConfig::SNAPPY,
    );
    ui.painter().line_segment(
        [header_rect.left_top(), header_rect.right_top()],
        Stroke::new(0.8_f32, pal.glass_border),
    );
    if hover_t > 0.02 {
        ui.painter().rect_filled(header_rect, theme::RADIUS, pal.glass_card_hover.gamma_multiply(hover_t.min(1.0)));
    }

    // Paint spring-rotating chevron (`0 deg` collapsed -> `90 deg` open)
    let c = header_rect.left_center() + Vec2::new((LABEL_INSET - theme::GAP) * 0.5, 0.0);
    let angle = open_t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    let (sin_a, cos_a) = angle.sin_cos();
    let rot = |dx: f32, dy: f32| Pos2::new(c.x + dx * cos_a - dy * sin_a, c.y + dx * sin_a + dy * cos_a);
    let pts = vec![rot(-2.0, -3.7), rot(1.9, 0.0), rot(-2.0, 3.7)];
    let arrow = if is_open { pal.accent_hover } else { pal.text_secondary };
    ui.painter().add(egui::Shape::line(pts, Stroke::new(1.5_f32, arrow)));

    // Title text
    let title_galley = ui.painter().layout_no_wrap(title.to_string(), FontId::proportional(13.0), pal.text_primary);
    let title_pos = Pos2::new(header_rect.left() + LABEL_INSET, header_rect.center().y - title_galley.size().y * 0.5);
    let badge_x = title_pos.x + title_galley.size().x + theme::GAP;
    ui.painter().galley(title_pos, title_galley, pal.text_primary);

    // Optional new/beta glass pill
    if let Some(kind) = badge {
        let (txt, bg, fg) = match kind {
            BadgeKind::New => ("new", pal.badge_new_bg, pal.badge_new_fg),
            BadgeKind::Beta => ("beta", pal.badge_beta_bg, pal.badge_beta_fg),
        };
        let bg_galley = ui.painter().layout_no_wrap(txt.to_string(), FontId::proportional(9.5), fg);
        let br = Rect::from_min_size(
            Pos2::new(badge_x, header_rect.center().y - (bg_galley.size().y + 3.0) * 0.5),
            Vec2::new(bg_galley.size().x + 8.0, bg_galley.size().y + 3.0),
        );
        ui.painter().rect_filled(br, theme::INNER_RADIUS, bg);
        ui.painter().galley(
            Pos2::new(br.center().x - bg_galley.size().x * 0.5, br.center().y - bg_galley.size().y * 0.5),
            bg_galley,
            fg,
        );
    }

    // Right side: reset icon button & changed-count glass badge
    let mut clicked_reset_area = false;
    if changed_count > 0 {
        let r_rect = Rect::from_center_size(
            Pos2::new(header_rect.right() - 11.0, header_rect.center().y),
            Vec2::splat(22.0),
        );
        let r_resp = ui.interact(r_rect, ui.make_persistent_id(("sec_rst", id_salt)), Sense::click());
        if r_resp.hovered() {
            ui.painter().rect_filled(r_rect, theme::INNER_RADIUS, pal.glass_card_hover);
        }
        theme::draw_icon(
            ui.painter(),
            r_rect.center(),
            13.0,
            Icon::Reset,
            if r_resp.hovered() { pal.text_primary } else { pal.text_secondary },
        );
        if r_resp.on_hover_text(format!("复位「{title}」（已改 {changed_count} 项）")).clicked() {
            reset_clicked = true;
            clicked_reset_area = true;
        }

        let cnt_txt = format!("{changed_count}");
        let cnt_galley = ui.painter().layout_no_wrap(cnt_txt, FontId::monospace(10.5), pal.accent_hover);
        let cw = (cnt_galley.size().x + 10.0).max(18.0);
        let cr = Rect::from_center_size(
            Pos2::new(r_rect.left() - cw * 0.5 - 4.0, header_rect.center().y),
            Vec2::new(cw, 16.0),
        );
        ui.painter().rect_filled(cr, theme::INNER_RADIUS, pal.accent_glass);
        ui.painter().galley(
            Pos2::new(cr.center().x - cnt_galley.size().x * 0.5, cr.center().y - cnt_galley.size().y * 0.5),
            cnt_galley,
            pal.accent_hover,
        );
    }

    if header_bg_resp.clicked() && !clicked_reset_area {
        is_open = !is_open;
    }

    ui.ctx().data_mut(|d| d.insert_temp(id, is_open));

    let body_out = if is_open {
        let out = ui.push_id(("section_body", id_salt), body).inner;
        ui.add_space(theme::GAP);
        Some(out)
    } else {
        None
    };
    (body_out, reset_clicked, header_bg_resp)
}

/// Far-right navigation button with a slim active marker.
pub fn rail_icon_button(ui: &mut egui::Ui, icon: Icon, short_label: &str, hint: &str, active: bool) -> Response {
    let pal = theme::current(ui.ctx());
    let size = Vec2::new(ui.available_width(), 44.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hover_t = motion::spring_bool(
        ui.ctx(),
        ui.make_persistent_id(("rail_hov", short_label)),
        response.hovered(),
        SpringConfig::SNAPPY,
    );
    let active_t = motion::spring_bool(
        ui.ctx(),
        ui.make_persistent_id(("rail_act", short_label)),
        active,
        SpringConfig::SNAPPY,
    );

    paint_tool_state(ui, rect, active_t, hover_t);
    if active_t > 0.05 {
        let bar_h = (rect.height() - 22.0) * active_t.clamp(0.0, 1.0);
        let cy = rect.center().y;
        ui.painter().rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left(), cy - bar_h * 0.5),
                Pos2::new(rect.left() + 2.0, cy + bar_h * 0.5),
            ),
            CornerRadius::same(2),
            pal.accent,
        );
    }
    let fg = if active {
        pal.accent_hover
    } else if response.hovered() {
        pal.text_primary
    } else {
        pal.text_secondary
    };
    theme::draw_icon(ui.painter(), Pos2::new(rect.center().x, rect.top() + 14.0), 16.0, icon, fg);
    ui.painter().text(
        Pos2::new(rect.center().x, rect.bottom() - 11.0),
        egui::Align2::CENTER_CENTER,
        short_label,
        FontId::proportional(10.0),
        fg,
    );
    response.on_hover_text(hint)
}

fn paint_tool_state(ui: &egui::Ui, rect: Rect, active: f32, hover: f32) {
    let pal = theme::current(ui.ctx());
    let radius = CornerRadius::same(theme::RADIUS);
    if hover > 0.02 {
        ui.painter().rect_filled(rect, radius, pal.glass_card_hover.gamma_multiply(hover.min(1.0)));
    }
    if active > 0.02 {
        ui.painter().rect_filled(rect, radius, pal.accent_glass.gamma_multiply(active.min(1.0)));
    }
}

/// Compact toolbar button with the same selected state as the navigation rail.
pub fn toolbar_icon_button(ui: &mut egui::Ui, icon: Icon, hint: &str, active: bool, enabled: bool) -> Response {
    let pal = theme::current(ui.ctx());
    let size = Vec2::splat(theme::CONTROL_H);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let hovered = enabled && response.hovered();
    let hover_t = motion::spring_bool(
        ui.ctx(),
        ui.make_persistent_id(("tbtn_hov", hint)),
        hovered,
        SpringConfig::SNAPPY,
    );
    let active_t = motion::spring_bool(
        ui.ctx(),
        ui.make_persistent_id(("tbtn_act", hint)),
        enabled && active,
        SpringConfig::SNAPPY,
    );

    if enabled {
        paint_tool_state(ui, rect, active_t, hover_t);
    }
    let fg = if !enabled {
        pal.text_disabled
    } else if active {
        pal.accent_hover
    } else {
        pal.text_primary
    };
    theme::draw_icon(ui.painter(), rect.center(), 14.5, icon, fg);
    response.on_hover_text(hint)
}

/// Sub-section label separator (e.g., 皮肤质感, 皮肤颜色, 祛除皱纹 beta, 锐化, 降噪, 颗粒).
pub fn sub_label(ui: &mut egui::Ui, text: &str, badge: Option<BadgeKind>) {
    let pal = theme::current(ui.ctx());
    ui.add_space(theme::GAP);
    ui.horizontal(|ui| {
        ui.add_space(LABEL_INSET);
        ui.label(egui::RichText::new(text).size(11.5).strong().color(pal.text_secondary));
        if let Some(kind) = badge {
            let (txt, bg, fg) = match kind {
                BadgeKind::New => ("new", pal.badge_new_bg, pal.badge_new_fg),
                BadgeKind::Beta => ("beta", pal.badge_beta_bg, pal.badge_beta_fg),
            };
            egui::Frame::new()
                .fill(bg)
                .corner_radius(CornerRadius::same(theme::INNER_RADIUS))
                .inner_margin(egui::Margin::symmetric(5, 1))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(txt).size(9.5).color(fg));
                });
        }
    });
    ui.add_space(2.0);
}

/// Link toggle button placed between symmetric Left/Right facial dual-sliders.
pub fn dual_link_button(ui: &mut egui::Ui, linked: &mut bool) -> Response {
    let mode = theme::mode(ui.ctx());
    let pal = theme::palette(mode);
    let size = Vec2::new(22.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *linked = !*linked;
    }
    glass::paint_glass_surface(
        ui.painter(),
        rect,
        theme::RADIUS,
        GlassKind::Card,
        mode,
        if response.hovered() { 0.8 } else { 0.0 },
        if *linked { 0.75 } else { 0.0 },
        response.hover_pos(),
    );
    let col = if *linked {
        pal.accent_hover
    } else if response.hovered() {
        pal.text_primary
    } else {
        pal.text_muted
    };
    theme::draw_icon(ui.painter(), rect.center(), 13.0, if *linked { Icon::Link } else { Icon::Unlink }, col);
    response.on_hover_text(if *linked { "左右联动（点击解除对称锁定）" } else { "左右独立（点击开启对称联动）" })
}

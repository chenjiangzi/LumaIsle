//! 曲线点编辑器：256×256 画布，拖动控制点、单击加点、右键删点、通道切换与复位，
//! 并向调用方回报拖动起止信号以便合成单步撤销。

use eframe::egui::{self, CornerRadius, Pos2, Stroke};
use lumacore::{curves::IDENTITY_POINTS, params::Params};
use serde_json::Value;

use crate::{histogram::{channel_colors, Histogram}, theme};

const CHANNELS: [&str; 4] = ["rgb", "red", "green", "blue"];
const LABELS: [&str; 4] = ["RGB", "红", "绿", "蓝"];

#[derive(Clone, Copy, Debug, Default)]
pub struct CurveOutcome {
    pub changed: bool,
    pub drag_started: bool,
    pub drag_stopped: bool,
    pub discrete: bool,
}

fn state(params: &Params) -> Value {
    let text = params.curve_state.trim();
    if text.is_empty() {
        return serde_json::json!({
            "mode": "point",
            "channel": "rgb",
            "parametric": {"shadows": 0, "darks": 0, "lights": 0, "highlights": 0},
            "points": {"rgb": [], "red": [], "green": [], "blue": []}
        });
    }
    serde_json::from_str(text).unwrap_or_else(|_| serde_json::json!({ "mode": "point", "channel": "rgb", "points": {} }))
}

fn points(value: &Value, channel: &str) -> Vec<[f32; 2]> {
    let raw = value.get("points").and_then(|p| p.get(channel));
    let Some(Value::Array(list)) = raw else {
        return IDENTITY_POINTS.to_vec();
    };
    let mut out: Vec<[f32; 2]> = list
        .iter()
        .filter_map(|p| {
            let a = p.as_array()?;
            Some([a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32])
        })
        .collect();
    if out.len() < 2 {
        return IDENTITY_POINTS.to_vec();
    }
    out.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal));
    out
}

fn channel_index(value: &Value) -> usize {
    value.get("channel").and_then(|c| c.as_str()).and_then(|c| CHANNELS.iter().position(|x| *x == c)).unwrap_or(0)
}

fn store(params: &mut Params, value: &mut Value, channel: &str, list: &[[f32; 2]]) {
    let array: Vec<Value> = list.iter().map(|p| serde_json::json!([p[0], p[1]])).collect();
    let entry = value.as_object_mut().map(|o| o.entry("points").or_insert(serde_json::json!({})));
    if let Some(Value::Object(points)) = entry {
        points.insert(channel.to_string(), Value::Array(array));
    }
    if let Some(obj) = value.as_object_mut() {
        obj.insert("mode".into(), Value::from("point"));
    }
    params.curve_state = value.to_string();
}

/// Draws the point curve editor (with live channel-matched histogram underlay & glow) and reports undo boundaries.
pub fn show(ui: &mut egui::Ui, params: &mut Params, hist: Option<&Histogram>) -> CurveOutcome {
    let mode = theme::mode(ui.ctx());
    let pal = theme::palette(mode);
    let colors = channel_colors(mode);

    let mut value = state(params);
    let mut channel = channel_index(&value);
    let mut out = CurveOutcome::default();

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::GAP;
        ui.spacing_mut().button_padding.x = theme::GAP;
        for (i, label) in LABELS.iter().enumerate() {
            let active = channel == i;
            let cc = colors[i];
            let fill = if active { cc.gamma_multiply(0.12) } else { pal.glass_card_bg };
            let txt_col = if active { cc } else { pal.text_secondary };
            let btn = egui::Button::new(egui::RichText::new(*label).size(11.0).color(txt_col))
                .fill(fill)
                .stroke(Stroke::NONE)
                .min_size(egui::Vec2::splat(theme::CONTROL_H))
                .corner_radius(CornerRadius::same(theme::RADIUS));
            if ui.add(btn).clicked() && channel != i {
                channel = i;
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("channel".into(), Value::from(CHANNELS[i]));
                }
                params.curve_state = value.to_string();
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("复位通道").clicked() {
                let name = CHANNELS[channel];
                let list = IDENTITY_POINTS.to_vec();
                store(params, &mut value, name, &list);
                out.changed = true;
                out.discrete = true;
            }
        });
    });

    let name = CHANNELS[channel];
    let mut list = points(&value, name);

    let side = ui.available_width().max(160.0);
    let (frame, response) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click_and_drag());
    let painter = ui.painter_at(frame);
    painter.rect_filled(frame, theme::RADIUS, pal.histogram_bg);
    // Leave enough space for endpoint handles to remain visible at 0 and 255.
    let rect = frame.shrink(theme::GAP);

    let colour = colors[channel];
    // Channel-matched translucent live histogram underlay behind the spline grid
    if let Some(h) = hist {
        let bins = match channel {
            1 => &h.r,
            2 => &h.g,
            3 => &h.b,
            _ => &h.luma,
        };
        let cols = 128usize;
        let col_w = rect.width() / cols as f32;
        let fill = colour.gamma_multiply(0.12);
        let contour = colour.gamma_multiply(0.30);
        let mut pts = Vec::with_capacity(cols);
        for i in 0..cols {
            let v = (bins[i * 2] + bins[i * 2 + 1]) as f32 * 0.5;
            let norm = (v / h.scale_max).clamp(0.0, 1.0);
            let x = rect.left() + (i as f32 + 0.5) * col_w;
            let y = rect.bottom() - norm * (rect.height() * 0.88);
            pts.push(Pos2::new(x, y));
            if norm > 0.005 {
                painter.rect_filled(
                    egui::Rect::from_min_max(Pos2::new(x - col_w * 0.5, y), Pos2::new(x + col_w * 0.5, rect.bottom())),
                    CornerRadius::ZERO,
                    fill,
                );
            }
        }
        painter.add(egui::Shape::line(pts, Stroke::new(0.85_f32, contour)));
    }

    let to_screen = |x: f32, y: f32| {
        Pos2::new(rect.left() + x / 255.0 * rect.width(), rect.bottom() - y / 255.0 * rect.height())
    };
    let to_value = |p: Pos2| {
        [
            ((p.x - rect.left()) / rect.width() * 255.0).clamp(0.0, 255.0),
            ((rect.bottom() - p.y) / rect.height() * 255.0).clamp(0.0, 255.0),
        ]
    };

    for k in 1..4 {
        let t = k as f32 / 4.0;
        let line = Stroke::new(0.8_f32, pal.text_secondary.gamma_multiply(0.13));
        painter.line_segment(
            [Pos2::new(rect.left() + rect.width() * t, rect.top()), Pos2::new(rect.left() + rect.width() * t, rect.bottom())],
            line,
        );
        painter.line_segment(
            [Pos2::new(rect.left(), rect.top() + rect.height() * t), Pos2::new(rect.right(), rect.top() + rect.height() * t)],
            line,
        );
    }
    painter.line_segment(
        [to_screen(0.0, 0.0), to_screen(255.0, 255.0)],
        Stroke::new(1.0_f32, pal.text_muted.gamma_multiply(0.4)),
    );

    let lut = lumacore::curves::spline_lut(&list);
    let mut curve_pts = Vec::with_capacity(256);
    for (i, &val) in lut.iter().enumerate() {
        curve_pts.push(to_screen(i as f32, val));
    }
    let glow = colour.gamma_multiply(0.12);
    painter.add(egui::Shape::line(curve_pts.clone(), Stroke::new(4.8_f32, glow)));
    painter.add(egui::Shape::line(curve_pts, Stroke::new(1.8_f32, colour)));

    let nearest = response.hover_pos().or(response.interact_pointer_pos()).and_then(|p| {
        let mut best: Option<(usize, f32)> = None;
        for (i, q) in list.iter().enumerate() {
            let d = to_screen(q[0], q[1]).distance(p);
            if best.map_or(true, |(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        best.filter(|(_, d)| *d <= 12.0).map(|(i, _)| i)
    });

    for (idx, p) in list.iter().enumerate() {
        let sp = to_screen(p[0], p[1]);
        let hot = nearest == Some(idx);
        let r = if hot { 5.2 } else { 4.2 };
        painter.circle_filled(sp, r, if hot { pal.thumb_fill } else { colour });
        painter.circle_stroke(sp, r, Stroke::new(1.2_f32, if hot { pal.accent_border } else { pal.histogram_bg }));
    }

    if response.drag_started() && nearest.is_some() {
        out.drag_started = true;
    }
    if response.drag_stopped() {
        out.drag_stopped = true;
    }
    if response.double_clicked() {
        store(params, &mut value, name, &IDENTITY_POINTS);
        out.changed = true;
        out.discrete = true;
    } else if response.dragged() {
        if let (Some(i), Some(pos)) = (nearest, response.interact_pointer_pos()) {
            let v = to_value(pos);
            let lo = if i == 0 { 0.0 } else { list[i - 1][0] + 1.0 };
            let hi = if i + 1 == list.len() { 255.0 } else { list[i + 1][0] - 1.0 };
            list[i][0] = v[0].clamp(lo, hi);
            list[i][1] = v[1];
            store(params, &mut value, name, &list);
            out.changed = true;
        }
    } else if response.secondary_clicked() {
        if let Some(i) = nearest {
            if list.len() > 2 {
                list.remove(i);
                store(params, &mut value, name, &list);
                out.changed = true;
                out.discrete = true;
            }
        }
    } else if response.clicked() {
        if nearest.is_none() {
            if let Some(pos) = response.interact_pointer_pos() {
                let v = to_value(pos);
                list.push(v);
                list.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal));
                store(params, &mut value, name, &list);
                out.changed = true;
                out.discrete = true;
            }
        }
    }

    ui.label(egui::RichText::new("拖动点调整；点击加点；右键删点；双击复位").size(10.5).color(pal.text_muted));
    out
}

use super::local_adjustments::layer_name;
use super::*;
use lumacore::local::{Combine, LocalLayer, Shape};

pub(super) fn advanced(
    ui: &mut egui::Ui,
    layer: &mut LocalLayer,
    index: usize,
    all: &[LocalLayer],
) -> Result<(), String> {
    if layer.shape.is_automatic() && layer.shape!=Shape::Full || layer.shape==Shape::ColorRange {
        ui.add(egui::Slider::new(&mut layer.advanced.edge_guide,0..=100).text("边缘贴合"))
            .on_hover_text("依据原片颜色细化半透明边缘，保留确定的前景和背景。复杂发丝、透明物体仍可用画笔修正。");
    }
    if layer.shape == Shape::DepthRange {
        ui.weak("相对深度   0 远景  ·  100 近景");
        ui.horizontal(|ui| {
            for (text, val) in [
                ("远景", [0., 30.]),
                ("中景", [30., 65.]),
                ("近景", [65., 100.]),
            ] {
                if ui.small_button(text).clicked() {
                    layer.advanced.depth = val;
                }
            }
        });
        ui.add(egui::Slider::new(&mut layer.advanced.depth[0], 0.0..=100.).text("远端"));
        ui.add(egui::Slider::new(&mut layer.advanced.depth[1], 0.0..=100.).text("近端"));
        ui.add(egui::Slider::new(&mut layer.feather, 0.0..=100.).text("深度过渡"));
    }
    if layer.shape == Shape::ColorRange {
        ui.checkbox(
            &mut layer.advanced.point,
            "点颜色 · 分开限制色相、饱和度与明度",
        );
        if layer.advanced.point {
            for (idx, k) in ["色相宽度 °", "饱和度宽度", "明度宽度"].iter().enumerate()
            {
                let max = if idx == 0 { 180. } else { 100. };
                ui.add(egui::Slider::new(&mut layer.advanced.tolerance[idx], 1.0..=max).text(*k));
            }
        }
        if let Some(current) = layer.sample {
            let mut samples = layer.sample_points.clone();
            samples.push(current);
            let mut levels = layer.advanced.sample_strength.clone();
            levels.resize(samples.len(), 100);
            let mut remove = None;
            let mut activate = None;
            ui.horizontal_wrapped(|ui| {
                for (i, rgb) in samples.iter().enumerate() {
                    let colour = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    let stroke = if i + 1 == samples.len() {
                        Stroke::new(1.8_f32, Color32::WHITE)
                    } else {
                        Stroke::new(1.0_f32, Color32::DARK_GRAY)
                    };
                    if ui
                        .add(
                            egui::Button::new("")
                                .min_size(Vec2::splat(22.))
                                .fill(colour)
                                .stroke(stroke),
                        )
                        .on_hover_text(format!(
                            "RGB {} / {} / {} · {}%",
                            rgb[0], rgb[1], rgb[2], levels[i]
                        ))
                        .clicked()
                    {
                        activate = Some(i);
                    }
                }
            });
            let last = samples.len() - 1;
            if layer.advanced.point {
                let [h, l, s] = lumacore::color::rgb_to_hls(current.map(|v| v as f32 / 255.));
                ui.small(format!(
                    "当前色   H {:.0}°   S {:.0}%   L {:.0}%",
                    h,
                    s * 100.,
                    l * 100.
                ));
                let (r, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.), Sense::click_and_drag());
                if let Some(pos)=response.interact_pointer_pos().filter(|_|response.clicked()||response.dragged()){
                    let hue=((pos.x-r.left())/r.width()).clamp(0.,1.)*359.99;
                    samples[last]=lumacore::color::hsl_to_rgb2(hue/360.,s,l).map(|v|(v*255.).round().clamp(0.,255.)as u8);
                }
                response.on_hover_text("拖动色相条重新指定当前样本，保留饱和度和明度");
                let painter = ui.painter_at(r);
                for n in 0..90 {
                    let x = r.left() + n as f32 * r.width() / 90.;
                    let hue = n as f32 * 4.;
                    let distance = (hue - h).abs();
                    let active = distance.min(360. - distance) <= layer.advanced.tolerance[0];
                    let [rr, g, b] =
                        lumacore::color::hsv_to_rgb([hue, 0.78, if active { 1. } else { 0.38 }]);
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(x, r.top() + 3.),
                            Vec2::new(r.width() / 90. + 0.5, 12.),
                        ),
                        0.,
                        Color32::from_rgb((rr * 255.) as u8, (g * 255.) as u8, (b * 255.) as u8),
                    );
                }
                let x = r.left() + r.width() * h / 360.;
                painter.line_segment(
                    [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
                    Stroke::new(2_f32, Color32::WHITE),
                );
                ui.add(egui::Slider::new(&mut levels[last], 0..=100).text("当前色权重"));
            }
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("移除当前色").clicked() {
                    remove = Some(last);
                }
                if ui.small_button("仅留当前色").clicked() {
                    samples = vec![current];
                    levels = vec![levels[last]];
                }
                if ui.small_button("清空取样").clicked() {
                    samples.clear();
                    levels.clear();
                }
            });
            if let Some(i) = remove {
                samples.remove(i);
                levels.remove(i);
            }
            if let Some(i) = activate {
                samples.swap(i, last);
                levels.swap(i, last);
            }
            layer.sample = samples.pop();
            layer.sample_points = samples;
            if levels.iter().all(|v| *v == 100) {
                levels.clear();
            }
            layer.advanced.sample_strength = levels;
        }
    }
    let mut failure = None;
    egui::CollapsingHeader::new(format!("蒙版组合 · {}", layer.advanced.components.len()))
        .id_salt(("mask-and", index))
        .show(ui, |ui| {
            ui.weak("复制另一选区的形状。原选区可关闭，组合独立保存。");
            let mut delete = None;
            for (i, m) in layer.advanced.components.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    let label=layer_name(&m.mask);
                    ui.checkbox(&mut m.mask.enabled,label);
                    ui.push_id(i, |ui| {
                        for (k, n) in [
                            (Combine::Intersect, "交集"),
                            (Combine::Add, "添加"),
                            (Combine::Subtract, "减去"),
                        ] {
                            ui.selectable_value(&mut m.op, k, n);
                        }
                        if ui.small_button("×").clicked() {
                            delete = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = delete {
                layer.advanced.components.remove(i);
            }
            if all.len() <= 1 {
                ui.weak("先添加第二个选区，再回来组合。");
            }
            for (i, src) in all
                .iter()
                .enumerate()
                .filter(|(i, p)| *i != index && p.advanced.components.is_empty())
            {
                ui.horizontal_wrapped(|ui| {
                    ui.small(format!("#{} {}", i + 1, layer_name(src)));
                    for (op, n) in [
                        (Combine::Intersect, "∩ 交集"),
                        (Combine::Add, "+ 添加"),
                        (Combine::Subtract, "− 减去"),
                    ] {
                        if ui.small_button(n).clicked() {
                            failure = layer.advanced.combine(src, op).err();
                        }
                    }
                });
            }
        });
    if let Some(e) = failure {
        return Err(e);
    }
    if layer.action != lumacore::local::Action::Grade {
        return Ok(());
    }
    let a = &mut layer.advanced;
    egui::CollapsingHeader::new("局部曲线")
        .id_salt(("local-curves", index))
        .show(ui, |ui| {
            let id = ui.make_persistent_id("selected-channel");
            let mut ch = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or_default();
            widgets::segmented_tabs(ui, &["RGB", "红", "绿", "蓝"], &mut ch);
            ui.data_mut(|d| d.insert_temp(id, ch));
            let (rect, response) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), 112.),
                Sense::click_and_drag(),
            );
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 5., Color32::from_gray(32));
            let row = &mut a.curve[ch];
            if let Some(pos) = response.interact_pointer_pos() {
                let k = ((pos.x - rect.left()) * 4. / rect.width())
                    .round()
                    .clamp(0., 4.) as usize;
                row[k] = ((rect.bottom() - pos.y) * 100. / rect.height()).clamp(0., 100.);
            }
            let to = |k: usize, y: f32| {
                Pos2::new(
                    rect.left() + k as f32 * rect.width() / 4.,
                    rect.bottom() - y * rect.height() / 100.,
                )
            };
            let color = [
                Color32::WHITE,
                Color32::LIGHT_RED,
                Color32::LIGHT_GREEN,
                Color32::LIGHT_BLUE,
            ][ch];
            painter.line_segment(
                [rect.left_bottom(), rect.right_top()],
                Stroke::new(1.0_f32, Color32::GRAY),
            );
            for k in 0..5 {
                let x = to(k, row[k]);
                if k > 0 {
                    painter.line_segment([to(k - 1, row[k - 1]), x], Stroke::new(1.6_f32, color));
                }
                painter.circle_filled(x, 3.6, color);
            }
            ui.horizontal(|ui| {
                for v in row.iter_mut() {
                    ui.add(
                        egui::DragValue::new(v)
                            .range(0.0..=100.)
                            .speed(0.25)
                            .max_decimals(1),
                    );
                }
            });
            if ui.small_button("复位当前通道").clicked() {
                *row = [0., 25., 50., 75., 100.];
            }
        });
    egui::CollapsingHeader::new("局部颜色分级")
        .id_salt(("local-wheels", index))
        .show(ui, |ui| {
            for (label, w) in [
                ("阴影", &mut a.grade.shadows),
                ("中间调", &mut a.grade.midtones),
                ("高光", &mut a.grade.highlights),
            ] {
                ui.label(label);
                ui.add(egui::Slider::new(&mut w.h, 0.0..=360.).text("色相"));
                ui.add(egui::Slider::new(&mut w.s, 0.0..=100.).text("饱和度"));
                ui.add(egui::Slider::new(&mut w.l, 0.0..=100.).text("明度"));
            }
            ui.add(egui::Slider::new(&mut a.grade.balance, -100.0..=100.).text("平衡"));
            if ui.small_button("复位分级").clicked() {
                a.grade = Default::default();
            }
        });
    egui::CollapsingHeader::new("局部黑白场与细节")
        .id_salt(("local-fine", index))
        .show(ui, |ui| {
            for (name, val, min) in [
                ("黑色", &mut a.blacks, -100.),
                ("白色", &mut a.whites, -100.),
                ("纹理", &mut a.texture, -100.),
                ("清晰度", &mut a.clarity, -100.),
                ("智能祛雾", &mut a.defog, 0.),
                ("去雾", &mut a.dehaze, -100.),
                ("降噪", &mut a.noise, 0.),
                ("锐化", &mut a.sharp, 0.),
                ("摩尔纹", &mut a.moire, 0.),
                ("紫绿边抑制", &mut a.fringe, 0.),
            ] {
                ui.add(egui::Slider::new(val, min..=100.).text(name));
            }
        });
    Ok(())
}

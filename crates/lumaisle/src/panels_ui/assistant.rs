//! In-document trial and model controls. Original photos and paths stay local.
use crate::{gui::App, preview::PreviewFrame, theme, widgets};
use eframe::egui::{self, Color32, RichText, Vec2};

impl App {
    pub(super) fn assistant_options(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        let busy = self.ai_running();
        let mut replay = false;
        widgets::darkbox_frame(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.ai_send_preview, "发送预览")
                        .on_hover_text(
                            "关闭后仅发送指令、控件值和亮度统计。照片和风格参考图都留在本机。",
                        );
                    ui.checkbox(&mut self.ai_review, "回看一次").on_hover_text(
                        "会再请求一次同一模型，由它检查本机试修结果并决定微调、保留或放弃。",
                    );
                    ui.checkbox(&mut self.ai_preview_first, "应用前确认");
                });
                ui.horizontal_wrapped(|ui| {
                    let calls = 1 + u8::from(self.ai_review);
                    let preview = if !self.ai_send_preview {
                        "仅文字和统计"
                    } else if self.ai_ref_image.is_some() {
                        "预览和参考图"
                    } else {
                        "预览图"
                    };
                    ui.label(
                        RichText::new(format!("{preview}  ·  最多 {calls} 次请求"))
                            .size(11.5)
                            .color(pal.text_secondary),
                    );
                    ui.checkbox(&mut self.ai_json_only, "JSON 兼容")
                        .on_hover_text(
                        "只在所选模型不接受函数调用时启用。依旧执行相同的参数校验，不会自动重试。",
                    );
                });
            });
            ui.collapsing("查看工具与使用条件", |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} 个独立控件 · 全局调整、曲线、局部选区、点修笔、分人精修和图片图层",
                        lumacore::ai::tools::sliders().count()
                    ))
                    .color(pal.text_primary),
                );
                if let Some(p) = self.photo() {
                    let linked = p.reference.is_some()
                        || self.ai_ref_sync_color_match && self.ai_ref_image.is_some();
                    let n = p
                        .liquify
                        .faces
                        .iter()
                        .filter(|f| f.enabled && !f.paused)
                        .count();
                    let layers = p
                        .params
                        .image_layers
                        .iter()
                        .filter(|l| l.enabled && l.opacity > 0.)
                        .count();
                    ui.small(format!(
                        "已选人物 {n}   可见图层 {layers}   参考图{}   LUT{}",
                        if linked { "已挂载" } else { "未挂载" },
                        if p.cube.is_some() {
                            "已加载"
                        } else {
                            "未加载"
                        }
                    ));
                }
                ui.small(
                    "人像和场景分区需要对应本地模型。按区域或人物操作前，请在修图面板中确认目标。",
                );
                ui.small("裁切、液化、导出与订阅生图仍由你控制。");
                ui.add_space(5.);
                replay = ui
                    .add_enabled(
                        !busy && self.photo().is_some(),
                        egui::Button::new("打开本机工具记录…"),
                    )
                    .on_hover_text("读取保存的工具操作并在当前照片上试修。不会发送任何请求。")
                    .clicked();
            });
        });
        if replay {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("工具记录", &["json"])
                .pick_file()
            {
                self.start_offline_trial(path);
            }
        }
    }

    pub(super) fn assistant_trial(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        let selected = self.photo().map(|p| p.id);
        let Some(pending) = self.ai_pending.as_mut() else {
            return;
        };
        let here = selected.is_some_and(|id| pending.belongs_to(id));
        if !pending.plan.warning.is_empty() {
            ui.colored_label(pal.status_warn, &pending.plan.warning);
        }
        if pending.plan.can_compare_passes() {
            let mut first = pending.plan.turns.len() == 1;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut first, true, "首轮试修");
                ui.selectable_value(&mut first, false, "回看微调");
                ui.small("切换不消耗额度");
            });
            if pending.plan.select_pass(first) {
                pending.thumbs = None;
            }
        }
        if pending.thumbs.is_none() {
            if let Some((a, b)) = pending
                .plan
                .before
                .as_ref()
                .zip(pending.plan.after.as_ref())
            {
                let make = |name: &str, img: &lumacore::image::ImageF| {
                    let frame = PreviewFrame::from_image_f(&img.fit_within(640));
                    ui.ctx().load_texture(
                        name,
                        frame.into_color_image(),
                        egui::TextureOptions::LINEAR,
                    )
                };
                pending.thumbs = Some([make("ai-before", a), make("ai-after", b)]);
            }
        }
        let mut take = None;
        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("本机试修")
                    .size(16.)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.label(RichText::new("尚未写入工程").size(12.).color(pal.accent));
        });
        ui.add_space(4.);
        if let Some([a, b]) = &pending.thumbs {
            let w = ((ui.available_width() - ui.spacing().item_spacing.x) * 0.5).max(80.);
            let h = (w * a.size_vec2().y / a.size_vec2().x).min(280.);
            ui.horizontal(|ui| {
                for (tex, title) in [(a, "调整前"), (b, "试修效果")] {
                    ui.allocate_ui_with_layout(
                        Vec2::new(w, h + 21.),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.label(RichText::new(title).size(11.5).color(pal.text_secondary));
                            ui.add(
                                egui::Image::new(tex)
                                    .fit_to_exact_size(Vec2::new(w, h))
                                    .maintain_aspect_ratio(true)
                                    .corner_radius(6),
                            );
                        },
                    );
                }
            });
        }
        ui.add_space(6.);
        widgets::darkbox_frame(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(pending.plan.note())
                    .size(12.)
                    .color(pal.text_primary)
                    .strong(),
            );
            if !pending.plan.summary.is_empty() {
                ui.collapsing("查看模型说明", |ui| {
                    ui.label(&pending.plan.summary);
                    ui.small("建议中的预估值仅供参考，以本机实测为准。");
                });
            }
            if let Some((a, b)) = pending
                .plan
                .original
                .as_ref()
                .zip(pending.plan.turns.last().and_then(|t| t.stats.as_ref()))
            {
                let risk = b.clipped_channels_pct - a.clipped_channels_pct;
                ui.label(
                    RichText::new(format!(
                        "近黑 {:.2}% → {:.2}%   通道截断 {:.2}% → {:.2}%",
                        a.shadows_pct,
                        b.shadows_pct,
                        a.clipped_channels_pct,
                        b.clipped_channels_pct
                    ))
                    .size(11.5)
                    .color(pal.text_secondary),
                );
                if risk > 1.0 {
                    ui.colored_label(
                        pal.status_warn,
                        format!("通道截断增加 {risk:.1} 个百分点，请检查明暗细节"),
                    );
                }
            }
            for (n, t) in pending.plan.turns.iter().enumerate() {
                if t.adjusted_selection {
                    for op in t.actions.iter().filter(|op| op.name == "grade_region") {
                        let args = &op.arguments;
                        if let Some(range) = args["range"].as_f64() {
                            ui.small(format!("本机按颜色分布收紧选区 · 容差 {range:.1}"));
                        } else if args.get("outline").is_some() {
                            ui.small("本机已沿图像直边收紧矩形");
                        } else if args.get("sample").is_some() {
                            ui.small("已从本机图像重新取色");
                        }
                    }
                }
                let how = match t.transport.as_str() {
                    _ if t.model == "离线回放" => "离线回放",
                    "tool_calls" => "函数调用",
                    _ => "JSON",
                };
                ui.label(
                    RichText::new(format!(
                        "第 {} 轮 · {how} · {} 个操作 · 改动 {} 像素",
                        n + 1,
                        t.actions.len(),
                        t.changed_pixels.unwrap_or(0)
                    ))
                    .size(11.5)
                    .color(pal.text_secondary),
                );
            }
        });
        if !pending.plan.changes.is_empty() {
            ui.add_space(4.);
            egui::ScrollArea::vertical()
                .id_salt("ai-trial-values")
                .max_height(108.)
                .show(ui, |ui| {
                    egui::Grid::new("ai-trial-params")
                        .num_columns(3)
                        .striped(true)
                        .show(ui, |ui| {
                            for c in &pending.plan.changes {
                                ui.label(crate::panel::describe(&c.name).0)
                                    .on_hover_text(&c.name);
                                ui.label(format!("{:.1}", c.before));
                                ui.colored_label(pal.accent, format!("→  {:.1}", c.after));
                                ui.end_row();
                            }
                        });
                });
        }
        ui.add_space(8.);
        if !here {
            ui.colored_label(pal.status_warn, "请切回提交任务的照片再应用");
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    here,
                    egui::Button::new(RichText::new("应用到照片").strong().color(Color32::WHITE))
                        .fill(pal.accent)
                        .min_size(Vec2::new(112., 30.)),
                )
                .clicked()
            {
                take = Some(true);
            }
            if ui
                .add(egui::Button::new("放弃试修").min_size(Vec2::new(90., 30.)))
                .clicked()
            {
                take = Some(false);
            }
            if ui
                .add(egui::Button::new("保存工具记录…").min_size(Vec2::new(102., 30.)))
                .on_hover_text("保存操作与说明，不包含原图或照片路径。分人编号仅对应当前工程。")
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("工具记录", &["json"])
                    .set_file_name("LumaIsle-actions.json")
                    .save_file()
                {
                    let result = serde_json::to_vec_pretty(&pending.plan.report())
                        .map_err(|e| e.to_string())
                        .and_then(|bytes| lumacore::batch::write_file(&path, &bytes));
                    self.status = match result {
                        Ok(()) => "已保存本机工具记录".into(),
                        Err(e) => format!("保存失败。{e}"),
                    };
                }
            }
        });
        if let Some(apply) = take {
            self.approve_ai(apply);
        }
    }
}

//! In-document trial and model controls. Original photos and paths stay local.
use crate::{gui::App, preview::PreviewFrame, theme, widgets};
use eframe::egui::{self, Color32, RichText, Vec2};

/// Keep both loupe windows within the source and sample the very same
/// normalized rectangle, including when hovering at a photo edge.
fn paired_uv(frame: Vec2, dest: Vec2, at: egui::Pos2) -> egui::Rect {
    let scale = (dest.x / frame.x).max(dest.y / frame.y) * 2.3;
    let span = Vec2::new(dest.x / (frame.x * scale), dest.y / (frame.y * scale));
    let left = (at.x - span.x * 0.5).clamp(0., 1. - span.x);
    let top = (at.y - span.y * 0.5).clamp(0., 1. - span.y);
    egui::Rect::from_min_size(egui::pos2(left, top), span)
}

impl App {
    pub(super) fn assistant_options(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        let busy = self.ai_running();
        let mut replay = false;
        let mut local = false;
        let has_photo = self.photo().is_some();
        if let Some((id, version, layer)) = self.layer_scope {
            let valid = self
                .photo()
                .is_some_and(|p| p.id == id && p.recipe_gen == version);
            widgets::darkbox_frame(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        if valid { pal.accent } else { pal.status_warn },
                        if valid {
                            format!("仅精调图层 #{} · 底图锁定", layer)
                        } else {
                            "图层已变动，请重新选择".into()
                        },
                    );
                    if ui
                        .add_enabled(!busy, egui::Button::new("退出限定"))
                        .clicked()
                    {
                        self.layer_scope = None;
                        self.ai_prompt.clear();
                    }
                });
                ui.small(
                    "发送预览会包含完整合成图。只允许改动此图层的色彩、亮度、透明度和混合方式。",
                );
            });
        } else {
            if ui.add_enabled(has_photo && !busy && self.ai_pending.is_none(),egui::Button::new("比较六种智能调色 · 本机学习偏好")).clicked(){
                self.set_rail_tab(crate::gui::RailTab::Looks);
                self.show_ai_controls=false;
            }
            let mut tab = usize::from(self.scenic_panel);
            ui.add_enabled_ui(!busy, |ui| {
                if widgets::segmented_tabs(ui, &["人像修图", "风光修图"], &mut tab) {
                    self.scenic_panel = tab == 1;
                    if self.scenic_panel {
                        self.ai_skill = "landscape".into();
                    } else if self.ai_skill == "landscape" {
                        self.ai_skill = lumacore::ai::DEFAULT_SKILL.into();
                    }
                }
            });
            ui.add_space(4.);
            if self.scenic_panel {
                let mut trial = None;
                widgets::darkbox_frame(ui, |ui| {
                    use lumacore::ai::guided::landscape::Style;
                    ui.horizontal_wrapped(|ui| {
                        ui.strong("本机风光");
                        ui.small("离线 · 不消耗订阅额度");
                    });
                    ui.add_enabled_ui(!busy,|ui|{
                        let mut index=Style::ALL.iter().position(|&v|v==self.landscape_style).unwrap_or(0);
                        for (offset,choices) in Style::ALL.chunks(4).enumerate(){
                            ui.horizontal(|ui|{
                                let width=(ui.available_width()-ui.spacing().item_spacing.x*3.)/4.;
                                for (i,style) in choices.iter().enumerate(){
                                    if ui.add_sized([width,27.],egui::Button::new(style.label()).selected(index==offset*4+i)).clicked(){
                                        index=offset*4+i;self.landscape_style=*style;
                                    }
                                }
                            });
                        }
                        ui.horizontal_wrapped(|ui|{
                            ui.add(egui::Slider::new(&mut self.landscape_amount,1..=100).text("力度"));
                            ui.checkbox(&mut self.scenic_regions,"智能分区").on_hover_text("识别天空、水面、山体、建筑、林木和草地，并按占比和亮度选择最多 3 个局部蒙版。");
                        });
                        ui.horizontal(|ui|{
                            let size=[(ui.available_width()-ui.spacing().item_spacing.x)/2.,30.];
                            ui.add_enabled_ui(has_photo,|ui|{
                                if ui.add_sized(size,egui::Button::new("一键祛雾")).on_hover_text("单独按雾感调整，不叠加风格。对比后才应用。").clicked(){trial=Some(Style::Dehaze);}
                                if ui.add_sized(size,egui::Button::new("分析并试修")).clicked(){trial=Some(self.landscape_style);}
                            });
                        });
                        ui.small("试修会检查高光、暗部与亮度。祛雾只调一个滑杆，保留原有色温和构图。");
                    });
                });
                if let Some(style) = trial {
                    self.landscape_trial(style);
                }
            } else {
                widgets::darkbox_frame(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("本机人像").strong().color(pal.text_primary));
                        ui.selectable_value(&mut self.portrait_auto, true, "自动")
                            .on_hover_text(
                                "比较自然、明透、质感三种风格和两档力度，最多试算六版。",
                            );
                        for style in lumacore::ai::guided::portrait::Style::ALL {
                            if ui
                                .selectable_label(
                                    !self.portrait_auto && self.portrait_recipe.style == style,
                                    style.label(),
                                )
                                .clicked()
                            {
                                self.portrait_auto = false;
                                self.portrait_recipe.style = style;
                            }
                        }
                        ui.small("离线");
                        if ui
                            .add_enabled(!busy, egui::Button::new("导入偏好…"))
                            .on_hover_text(
                                "选取对照页导出的盲选评分或本机偏好。会替换当前记录，可撤销。",
                            )
                            .clicked()
                        {
                            if let Some(file) = rfd::FileDialog::new()
                                .add_filter("偏好与盲选记录", &["json"])
                                .pick_file()
                            {
                                match lumacore::ai::guided::portrait::Preferences::load(&file) {
                                    Ok(p) if p.choices > 0 => {
                                        if self.persist_taste(p, true) {
                                            self.taste_enabled = true;
                                        }
                                    }
                                    Ok(_) => {
                                        self.taste_notice = "没有有效选择，原有偏好未改变".into()
                                    }
                                    Err(e) => self.taste_notice = e,
                                }
                            }
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::Slider::new(&mut self.portrait_recipe.intensity, 1..=100)
                                .text("力度"),
                        );
                        ui.checkbox(&mut self.blind_portrait, "盲选").on_hover_text(
                            "随机显示两版。选择不写入照片，点“选中并记住”才会更新本机偏好。",
                        );
                        local = ui
                            .add_enabled(has_photo && !busy, egui::Button::new("分析并试修"))
                            .on_hover_text(
                                "根据脸部测量与 NIMA 质量复核选择候选。保留手动设置的非零参数。",
                            )
                            .clicked();
                    });
                    if self.taste.choices > 0 || !self.taste_notice.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            if self.taste.choices > 0 {
                                ui.checkbox(
                                    &mut self.taste_enabled,
                                    format!("使用偏好 · {} 次", self.taste.choices),
                                );
                                if ui
                                    .add_enabled(!busy, egui::Button::new("重置偏好"))
                                    .clicked()
                                {
                                    self.persist_taste(Default::default(), true);
                                }
                            }
                            if let Some(saved) = self.taste_undo.clone() {
                                if ui
                                    .add_enabled(!busy, egui::Button::new("撤销上次偏好变更"))
                                    .clicked()
                                {
                                    self.persist_taste(saved, false);
                                }
                            }
                        });
                        if !self.taste_notice.is_empty() {
                            ui.small(&self.taste_notice);
                        }
                    }
                    let chosen = self.photo().is_some_and(|p| !p.liquify.faces.is_empty());
                    ui.small(if chosen {
                        "按已启用的人物分别调整，跳过失效与不匹配的目标。"
                    } else {
                        "按人脸分别试修，先看效果再决定是否应用。"
                    });
                });
            }
        }
        if local {
            self.local_trial(None);
        }
        ui.add_space(5.);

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
                    ui.add_enabled(
                        self.layer_scope.is_none(),
                        egui::Checkbox::new(&mut self.ai_preview_first, "应用前确认"),
                    );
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
        let free = self.subscription.available_for_trial();
        let mut follow: Option<Option<crate::subscription::Portrait>> = None;
        let Some(pending) = self.ai_pending.as_mut() else {
            return;
        };
        let here = selected.is_some_and(|id| pending.belongs_to(id));
        if pending.blind.is_none() && !pending.plan.warning.is_empty() {
            ui.colored_label(pal.status_warn, &pending.plan.warning);
        }
        let portrait = pending.plan.portrait.is_some();
        let compact = portrait && ui.ctx().screen_rect().height() < 785.;
        if pending.blind.is_some() {
            ui.label(
                RichText::new("A / B 盲选")
                    .size(15.)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.small("两版已随机排列。选中后再对照原图，不会直接应用。");
        } else if pending.plan.can_compare_passes() {
            let mut first = pending.plan.turns.len() == 1;
            let labels = pending
                .plan
                .portrait_labels()
                .unwrap_or_else(|| ["首轮试修".into(), "回看微调".into()]);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut first, true, &labels[0]);
                ui.selectable_value(&mut first, false, &labels[1]);
                if portrait {
                    if ui.button("隐藏推荐 · 盲选").clicked() {
                        pending.blind = Some(crate::gui::AiPending::shuffle());
                        pending.thumbs = None;
                    }
                } else {
                    ui.small("切换不消耗额度");
                }
            });
            if pending.plan.select_pass(first) {
                pending.thumbs = None;
            }
        }
        let mut omit = None;
        if let Some(meter) = pending.plan.portrait.as_ref() {
            let last = pending.zoom_face;
            if !meter.faces.iter().any(|f| Some(f.index) == last) {
                pending.zoom_face = None;
            }
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut pending.zoom_face, None, "全图");
                for f in &meter.faces {
                    ui.selectable_value(
                        &mut pending.zoom_face,
                        Some(f.index),
                        format!("人物 {}", f.index),
                    );
                }
                if here && pending.blind.is_none() && meter.comparison.is_some() {
                    if let Some(n) = pending.zoom_face.filter(|_| meter.faces.len() > 1) {
                        if ui
                            .small_button("跳过此人")
                            .on_hover_text("重新进行本机试修，保留该人物原有调整。")
                            .clicked()
                        {
                            omit = Some(Some(n));
                        }
                    }
                    if !self.omitted_faces.is_empty() && ui.small_button("恢复全选").clicked() {
                        omit = Some(None);
                    }
                }
                if meter.faces.len() == 1 && self.omitted_faces.is_empty() {
                    ui.weak("局部放大对照");
                }
            });
            if pending.zoom_face != last {
                pending.loupe = egui::pos2(0.50, 0.47);
                pending.thumbs = None;
            }
        }
        if let Some(n) = omit {
            self.omit_from_trial(n);
            return;
        }
        if pending.thumbs.is_none() {
            let pair = if let Some(left_light) = pending.blind {
                pending.plan.portrait_pair().map(|(light, standard)| {
                    if left_light {
                        (light, standard)
                    } else {
                        (standard, light)
                    }
                })
            } else {
                pending
                    .plan
                    .before
                    .as_ref()
                    .zip(pending.plan.after.as_ref())
            };
            if let Some((a, b)) = pair {
                let make = |name: &str, img: &lumacore::image::ImageF| {
                    let zoom = pending
                        .zoom_face
                        .and_then(|n| pending.plan.edits.liquify.faces.get(n.checked_sub(1)?));
                    let crop = zoom.map(|f| {
                        let [x, y, w, h] = f.bbox;
                        let side =
                            ((w * img.w as f32).max(h * img.h as f32) * 1.38).ceil() as usize;
                        let side = side.min(img.w.min(img.h)).max(1);
                        let left = (((x + w * 0.5) * img.w as f32 - side as f32 * 0.5).max(0.)
                            as usize)
                            .min(img.w - side);
                        let top = (((y + h * 0.44) * img.h as f32 - side as f32 * 0.5).max(0.)
                            as usize)
                            .min(img.h - side);
                        img.crop(left, top, side, side)
                    });
                    // Guided plans hold sRGB reference data. Only the copy uploaded
                    // to the two textures follows the preview monitor.
                    let view = crop.as_ref().unwrap_or(img).fit_within(crate::gui::PREVIEW_EDGE);
                    let frame = crate::monitor::frame(
                        &view, lumacore::io::ColorSpace::Srgb, &self.monitor.profile,
                    ).unwrap_or_else(|_| PreviewFrame::from_image_f(&view));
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
            let limit = if portrait {
                if compact && pending.blind.is_none() {
                    (ui.ctx().screen_rect().height() * 0.234).clamp(124., 175.)
                } else {
                    (ui.ctx().screen_rect().height() * 0.27).clamp(135., 236.)
                }
            } else {
                260.
            };
            let h = (w * a.size_vec2().y / a.size_vec2().x).min(limit);
            let mut rects = Vec::with_capacity(2);
            let mut pointer = None;
            ui.horizontal(|ui| {
                let sides = if pending.blind.is_some() {
                    [(a, "A"), (b, "B")]
                } else {
                    [(a, "调整前"), (b, "试修效果")]
                };
                for (tex, title) in sides {
                    ui.allocate_ui_with_layout(
                        Vec2::new(w, h + 21.),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.label(RichText::new(title).size(11.5).color(pal.text_secondary));
                            let shown = ui.add(
                                egui::Image::new(tex)
                                    .fit_to_exact_size(Vec2::new(w, h))
                                    .maintain_aspect_ratio(true)
                                    .corner_radius(6),
                            );
                            if pending.blind.is_some() && shown.hovered() {
                                pointer = shown.hover_pos().map(|pos| {
                                    let t = pos - shown.rect.min;
                                    egui::pos2(t.x / shown.rect.width(), t.y / shown.rect.height())
                                });
                            }
                            rects.push(shown.rect);
                        },
                    );
                }
            });
            if pending.blind.is_some() {
                if let Some(center) = pointer {
                    pending.loupe = center;
                }
                let at = pending.loupe;
                let size = Vec2::new(
                    w,
                    (ui.ctx().screen_rect().height() * 0.135).clamp(70., 122.),
                );
                let uv = paired_uv(a.size_vec2(), size, at);
                for rect in rects {
                    let r = egui::Rect::from_min_max(
                        rect.lerp_inside(uv.min.to_vec2()),
                        rect.lerp_inside(uv.max.to_vec2()),
                    );
                    ui.painter().rect_stroke(
                        r,
                        3.,
                        egui::Stroke::new(1_f32, Color32::from_white_alpha(195)),
                        egui::StrokeKind::Inside,
                    );
                }
                ui.add_space(3.);
                ui.small("同步放大 · 在任意一张图上移动鼠标，检查同一区域");
                ui.horizontal(|ui| {
                    for tex in [a, b] {
                        ui.add(
                            egui::Image::new(tex)
                                .uv(uv)
                                .fit_to_exact_size(size)
                                .maintain_aspect_ratio(false)
                                .corner_radius(6),
                        );
                    }
                });
            }
        }
        ui.add_space(6.);
        if let Some(left_light) = pending.blind {
            let mut choice = None;
            let mut reveal = false;
            let mut discard = false;
            ui.horizontal_wrapped(|ui| {
                for (label, light) in [("我选 A", left_light), ("我选 B", !left_light)] {
                    if ui
                        .add(egui::Button::new(label).min_size(Vec2::new(99., 32.)))
                        .clicked()
                    {
                        choice = Some(light);
                    }
                }
                reveal = ui.button("看推荐").clicked();
                discard = ui.button("都不用").clicked();
            });
            let mut learn = None;
            if !pending.vote_saved && here {
                ui.horizontal_wrapped(|ui| {
                    for (label, first) in
                        [("选中并记住 A", left_light), ("选中并记住 B", !left_light)]
                    {
                        if ui.button(label).clicked() {
                            learn = Some(first);
                        }
                    }
                });
                ui.small(
                    "只保存 9 个偏好权重和选择次数。照片、路径、面部特征不写入偏好文件，可重置。",
                );
            }
            if let Some(first) = learn {
                self.record_portrait_choice(first);
                choice = Some(first);
            }
            if let Some(pending) = self.ai_pending.as_mut() {
                if choice.is_some() || reveal {
                    if let Some(first) = choice {
                        pending.plan.select_pass(first);
                    } else if let Some(report) = pending.plan.portrait.as_ref() {
                        if !report.suggested {
                            pending.plan.select_pass(pending.plan.turns.len() != 1);
                        }
                    }
                    pending.thumbs = None;
                    pending.blind = None;
                }
            }
            if discard {
                self.approve_ai(false);
            }
            return;
        }
        widgets::darkbox_frame(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if !compact {
                ui.label(
                    RichText::new(pending.plan.note())
                        .size(12.)
                        .color(pal.text_primary)
                        .strong(),
                );
            }
            if let Some(s) = pending.plan.portrait.as_ref() {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        pal.accent,
                        format!(
                            "{} · 力度 {}{}",
                            s.recipe.style.label(),
                            s.recipe.intensity,
                            if s.suggested { " · 推荐" } else { "" }
                        ),
                    );
                    ui.small(format!("检测 {} 人，调整 {} 人", s.detected, s.faces.len()));
                });
                if pending.vote_saved || !self.taste_notice.is_empty() {
                    ui.small(&self.taste_notice);
                }
                if let Some(review) = &s.comparison {
                    ui.horizontal_wrapped(|ui| {
                        ui.small(format!(
                            "已比较 {} 版 · {}",
                            review.candidates, review.reasoning
                        ));
                    });
                    if let (Some(a), Some(b)) = (review.before, review.after) {
                        ui.small(format!("画面观感 {:.2} → {:.2}　技术质量 {:.2} → {:.2}",a.aesthetic,b.aesthetic,a.technical,b.technical))
                            .on_hover_text("NIMA 对最多三张人脸附近的画面打分。范围 1–10，微小分差不参与决策。分数不评价人物长相。");
                    } else if !review.notice.is_empty() {
                        ui.small(&review.notice);
                    }
                }
                egui::ScrollArea::vertical().max_height(if compact {57.}else{114.}).id_salt("portrait-diagnosis").show(ui,|ui|{
                    for f in s.faces.iter().filter(|f|pending.zoom_face.is_none_or(|id|f.index==id)) {
                        let (a,b)=(&f.before,&f.after);
                        ui.label(format!("#{}   面颊亮度 {:.0} → {:.0}   高光 {:.0} → {:.0}",f.index,a.median,b.median,a.highlight,b.highlight));
                        ui.small(format!("明暗差 {:.1} → {:.1}   细纹理 {:.1} → {:.1}   眼部细节 {:.1} → {:.1}",a.cheek_gap,b.cheek_gap,a.micro,b.micro,a.eye_detail,b.eye_detail));
                        let names=[("brighten","提亮"),("shine","抑制油光"),("shadow","淡化阴影"),("eyes","眼部清晰"),("pore_balance","保纹匀肤"),("forehead_lines","额纹"),("redness","消红")];
                        let vals=names.iter().filter_map(|(k,name)|f.changes.get(k)?.as_f64().map(|v|format!("{name} {v:.0}"))).collect::<Vec<_>>();
                        ui.small(vals.join(" · "));
                    }
                    if pending.zoom_face.is_none(){for why in &s.skipped{ui.colored_label(pal.status_warn,why);}}
                });
            } else if let Some(report) = &pending.plan.landscape {
                ui.strong(&pending.plan.summary);
                if let Some(change) = pending
                    .plan
                    .changes
                    .iter()
                    .find(|v| v.name == "light_defog")
                {
                    ui.small(format!(
                        "智能祛雾  {:.0} → {:.0}     已试算 {} 次",
                        change.before, change.after, report.reviewed
                    ));
                }
                if report.scene_model && !report.regions.is_empty() {
                    ui.small("应用后可在「色彩 → 局部调色」逐层调整选区。");
                }
            } else if !pending.plan.summary.is_empty() {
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
                if !compact || risk > 1. {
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
                }
                if risk > 1.0 {
                    ui.colored_label(
                        pal.status_warn,
                        format!("通道截断增加 {risk:.1} 个百分点，请检查明暗细节"),
                    );
                }
            }
            for (n, t) in pending.plan.turns.iter().enumerate().filter(|_| !portrait) {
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
                    "offline" => "本机处理",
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
                .add_enabled(
                    !portrait || self.omitted_faces.is_empty(),
                    egui::Button::new(if portrait {
                        "保存自适应配方…"
                    } else {
                        "保存工具记录…"
                    })
                    .min_size(Vec2::new(102., 30.)),
                )
                .on_disabled_hover_text(
                    "已排除部分人物。请先应用后保存工程，避免配方在其他照片中误选。",
                )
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
        if here && self.layer_scope.is_none() {
            ui.add_space(5.);
            ui.collapsing("应用试修并继续生成…", |ui| {
                ui.weak(if free {
                    "将应用本次编辑并打开订阅面板，核对照片与选区后再发送。"
                } else {
                    "请先处理订阅面板中未完成的任务。"
                });
                ui.add_enabled_ui(free, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        use crate::subscription::Portrait;
                        for (label, kind) in [
                            ("换装", Portrait::Outfit),
                            ("补发", Portrait::Hair),
                            ("修遮挡", Portrait::Occlusion),
                            ("换背景", Portrait::Background),
                        ] {
                            if ui.button(label).clicked() {
                                follow = Some(Some(kind));
                            }
                        }
                        if pending
                            .plan
                            .edits
                            .params
                            .local_layers
                            .iter()
                            .any(|l| l.enabled && l.action == lumacore::local::Action::Grade)
                            && ui.button("沿用最上方调色蒙版").clicked()
                        {
                            follow = Some(None);
                        }
                    })
                });
            });
        }
        if let Some(kind) = follow {
            self.apply_trial_and_generate(kind);
            return;
        }
        if let Some(apply) = take {
            self.approve_ai(apply);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loupe_preserves_aspect_at_corners() {
        for frame in [
            Vec2::new(640., 420.),
            Vec2::new(345., 620.),
            Vec2::splat(230.),
        ] {
            let dest = Vec2::new(215., 92.);
            for p in [egui::pos2(0., 0.), egui::pos2(0.6, 0.5), egui::pos2(1., 1.)] {
                let u = paired_uv(frame, dest, p);
                assert!(u.min.x >= 0. && u.min.y >= 0. && u.max.x <= 1. && u.max.y <= 1.);
                assert!(
                    (u.width() * frame.x / (u.height() * frame.y) - dest.x / dest.y).abs()
                        < 0.00001
                );
            }
        }
    }
}

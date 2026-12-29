//! On-device style candidates share the editor's preview renderer and undo path.
use crate::{
    gui::{App, RailTab},
    preview::{PreviewFrame, PreviewRequest, RenderSpec},
    runtime::ModelRegistry,
    theme,
};
use eframe::egui::{self, RichText, TextureHandle};
use lumacore::{
    engine::{Assets, Engine},
    looks::{self, Grade, Reading, Suggestions, Taste},
    params::Params,
};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc},
};

pub(crate) fn analyse(mut req: PreviewRequest, taste: &Taste) -> Result<Suggestions, String> {
    let registry = ModelRegistry::global();
    let assets = Assets {
        working_space:req.working_space,
        cube: req.cube,
        reference: req.reference,
        texture_model: registry.texture_model.clone(),
        hair_model: registry.hair_model.clone(),
        facemesh_model: registry.facemesh_model.clone(),
        bg_model: registry.bg_model.clone(),
    };
    let mut engine = Engine::new();
    let cropped = if req.crop.is_identity() {
        req.base
    } else {
        Arc::new(req.crop.apply(&req.base))
    };
    let small = cropped.fit_within(576);
    let scale = req.scale * small.w.max(small.h) as f32 / cropped.w.max(cropped.h).max(1) as f32;
    engine.set_source(small);
    engine.set_liquify(req.liquify);
    engine.set_anchors(req.anchors);
    req.params.smart_grade = None;
    let image = engine.render(&req.params, &assets, scale)?;
    let pre_local = engine
        .cached(lumacore::groups::LOCAL_ADJUSTMENTS - 1)
        .ok_or("缺少局部处理前的图像")?;
    let protected = looks::protection(
        &pre_local,
        &req.params.local_layers,
        assets.bg_model.as_deref().map(|p| p.as_path()),
    )?;
    let mut result=looks::suggest(&image, protected.as_deref(), taste)?;
    for item in &mut result.options{
        if let Some(screen)=&req.screen {
            item.image=screen.preview(&item.image,req.working_space)?.into_owned();
        }else{
            lumacore::working_rgb::convert(&mut item.image,req.working_space,lumacore::io::ColorSpace::Srgb)?;
        }
    }
    Ok(result)
}

struct Card {
    grade: Grade,
    measured: Reading,
    texture: TextureHandle,
    bonus: f32,
}
struct Set {
    spec: RenderSpec,
    cards: Vec<Card>,
    before: Reading,
    protected: f32,
}
struct Trial {
    spec: RenderSpec,
    params: Params,
    id: u64,
    index: usize,
}
pub(crate) struct LookDesk {
    active: Option<Set>,
    trial: Option<Trial>,
    job: Option<(RenderSpec, mpsc::Receiver<Result<Suggestions, String>>)>,
    failed: Option<RenderSpec>,
    error: String,
    preference: Taste,
    undo: Option<Taste>,
    location: Option<PathBuf>,
    use_taste: bool,
    confirm_clear: bool,
    compare: bool,
    other: usize,
    notice: String,
}

impl Default for LookDesk {
    fn default() -> Self {
        let location = if cfg!(test) {
            None
        } else {
            crate::runtime::taste_file().map(|p| p.with_file_name("style-taste-v1.json"))
        };
        let mut notice = String::new();
        let preference = location
            .as_deref()
            .map(Taste::load)
            .transpose()
            .unwrap_or_else(|e| {
                notice = e;
                None
            })
            .unwrap_or_default();
        Self {
            location,
            preference,
            notice,
            active: None,
            trial: None,
            job: None,
            failed: None,
            error: String::new(),
            undo: None,
            use_taste: true,
            confirm_clear: false,
            compare: false,
            other: 1,
        }
    }
}
impl LookDesk {
    pub(crate) fn refresh_cards(&mut self) {
        self.active=None;
        self.job=None;
        self.failed=None;
    }
    pub(crate) fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub(crate) fn settled(&self) -> bool {
        self.active.is_some() || self.failed.is_some()
    }
    pub(crate) fn clear(&mut self) {
        self.active = None;
        self.trial = None;
        self.failed = None;
        self.compare = false;
        self.other = 1;
    }
    pub(crate) fn preview(&self, spec: RenderSpec) -> Option<(u64, &Params, &'static str)> {
        let t = self
            .trial
            .as_ref()
            .filter(|t| t.spec == spec && !self.compare)?;
        Some((t.id, &t.params, t.params.smart_grade.as_ref()?.style.name()))
    }
    fn persist(&mut self, next: Taste, record: bool) -> Result<String, String> {
        let path = self.location.as_ref().ok_or("没有可用的本机偏好目录")?;
        next.save(path)?;
        self.undo = record.then(|| self.preference.clone());
        self.preference = next;
        self.use_taste = true;
        self.confirm_clear = false;
        self.clear();
        Ok(format!(
            "本机记录已更新 · 共 {} 次选择",
            self.preference.count()
        ))
    }
}

impl App {
    pub(crate) fn poll_looks(&mut self, ctx: &egui::Context) {
        if self.rail_tab != RailTab::Looks || self.ai_pending.is_some() || self.photo().is_none() {
            self.looks.clear();
            if self
                .looks
                .job
                .as_ref()
                .is_some_and(|(_, rx)| !matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)))
            {
                self.looks.job = None;
            }
            return;
        }
        let current = self.photos[self.current].current_spec(self.working_px);
        if self
            .looks
            .active
            .as_ref()
            .is_some_and(|s| s.spec != current)
            || self.looks.trial.as_ref().is_some_and(|t| t.spec != current)
        {
            self.looks.clear()
        }
        if self.photos[self.current].raw_pending() {
            return;
        }
        if let Some((spec, rx)) = self.looks.job.take() {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    self.looks.job = Some((spec, rx));
                    ctx.request_repaint_after(std::time::Duration::from_millis(80));
                    return;
                }
                response if spec == current => {
                    let result = response.unwrap_or_else(|_| Err("候选生成中断".into()));
                    match result {
                        Ok(set) => {
                            let cards: Vec<Card> = set
                                .options
                                .into_iter()
                                .enumerate()
                                .map(|(i, item)| {
                                    let thumb =
                                        PreviewFrame::from_image_f(&item.image.fit_within(260));
                                    Card {
                                        grade: item.grade,
                                        measured: item.measured,
                                        bonus: item.bonus,
                                        texture: ctx.load_texture(
                                            format!("style-{}-{i}", spec.photo_id.0),
                                            thumb.into_color_image(),
                                            egui::TextureOptions::LINEAR,
                                        ),
                                    }
                                })
                                .collect();
                            if let Some(t) = self.looks.trial.as_mut() {
                                if let Some(g) = &t.params.smart_grade {
                                    t.index = cards
                                        .iter()
                                        .position(|c| c.grade.style == g.style)
                                        .unwrap_or(0);
                                    self.looks.other = if t.index == 0 { 1 } else { 0 };
                                }
                            }
                            self.looks.active = Some(Set {
                                spec,
                                before: set.before,
                                cards,
                                protected: set.protected,
                            });
                            self.looks.failed = None;
                        }
                        Err(e) => {
                            self.looks.failed = Some(spec);
                            self.looks.error = e;
                        }
                    }
                }
                _ => (),
            }
        }
        if self.looks.active.is_some() || self.looks.failed == Some(current) {
            return;
        }
        let mut request = self.photos[self.current].build_preview_request(self.working_px);
        request.screen = self.monitor.profile.clone();
        let taste = if self.looks.use_taste {
            self.looks.preference.clone()
        } else {
            Taste::default()
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let wake = ctx.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("style-candidates".into())
            .spawn(move || {
                let _ = tx.send(analyse(request, &taste));
                wake.request_repaint();
            })
        {
            self.looks.failed = Some(current);
            self.looks.error = e.to_string();
            return;
        }
        self.looks.job = Some((current, rx));
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
    }

    fn select_look(&mut self, i: usize) {
        let Some(p) = self.photos.get(self.current) else {
            return;
        };
        let spec = p.current_spec(self.working_px);
        let Some(set) = self.looks.active.as_ref().filter(|s| s.spec == spec) else {
            return;
        };
        let Some(card) = set.cards.get(i) else { return };
        let mut params = p.params.clone();
        params.smart_grade = Some(card.grade.clone());
        self.preview_override_seq = self.preview_override_seq.wrapping_add(1).max(1);
        if let Some(last) = self.looks.trial.as_ref().filter(|t| t.index != i) {
            self.looks.other = last.index;
        }
        if self.looks.other == i {
            self.looks.other = if i == 0 { 1 } else { 0 }
        }
        self.looks.trial = Some(Trial {
            spec,
            params,
            id: u64::MAX - self.preview_override_seq,
            index: i,
        });
    }

    fn commit_look(&mut self) -> Result<String, String> {
        let trial = self.looks.trial.take().ok_or("请先选择候选")?;
        let p = self.photos.get_mut(self.current).ok_or("当前照片已关闭")?;
        if p.current_spec(self.working_px) != trial.spec {
            return Err("照片已有新调整，请重新选择".into());
        }
        let grade = trial.params.smart_grade.ok_or("候选已失效")?;
        grade.validate()?;
        let label = format!("智能调色 · {}", grade.style.name());
        if p.params.smart_grade.as_ref() != Some(&grade) {
            p.history.push(p.snapshot(&label));
            p.params.smart_grade = Some(grade);
            p.mark_recipe_dirty();
            self.mark_autosave_dirty();
        }
        self.looks.clear();
        Ok(format!("已应用{label}"))
    }

    pub(crate) fn looks_panel(&mut self, ui: &mut egui::Ui) {
        if self.ai_pending.is_some() {
            ui.weak("请先确认或放弃修图助手里的试修。");
            if ui.button("返回试修").clicked() {
                self.show_ai_controls = true;
            }
            return;
        }
        if self.photos.get(self.current).is_none() {
            ui.weak("打开照片即可在本机比较六种调色");
            return;
        }
        let pal = theme::current(ui.ctx());
        let mut rerank = false;
        let mut undo = false;
        let mut reset = false;
        let busy = self.looks.busy();
        ui.horizontal_wrapped(|ui| {
            rerank = ui
                .add_enabled(
                    !busy,
                    egui::Checkbox::new(&mut self.looks.use_taste, "按我的偏好排列"),
                )
                .changed();
            ui.weak(format!("{} 次选择", self.looks.preference.count()));
        });
        ui.collapsing("管理本机偏好", |ui| {
            ui.label("仅在点击记录偏好时学习。按照片明暗调整排序，文件里只保存权重和次数。");
            ui.horizontal_wrapped(|ui| {
                undo = ui
                    .add_enabled(
                        !busy && self.looks.undo.is_some(),
                        egui::Button::new("撤回上次选择"),
                    )
                    .clicked();
                if self.looks.confirm_clear {
                    reset = ui
                        .add_enabled(!busy, egui::Button::new("确认清空"))
                        .clicked();
                    if ui.button("取消").clicked() {
                        self.looks.confirm_clear = false
                    }
                } else if ui
                    .add_enabled(!busy, egui::Button::new("清空偏好"))
                    .clicked()
                {
                    self.looks.confirm_clear = true
                }
            });
        });
        if rerank {
            self.looks.clear()
        }
        if undo || reset {
            let next = if reset {
                Taste::default()
            } else {
                self.looks.undo.clone().unwrap_or_default()
            };
            self.looks.notice = self.looks.persist(next, reset).unwrap_or_else(|e| e);
        }
        if !self.looks.notice.is_empty() {
            ui.weak(&self.looks.notice);
        }
        let count = self.photos[self.current]
            .params
            .local_layers
            .iter()
            .filter(|l| l.style_lock)
            .count();
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button("设置局部锁定")
                .on_hover_text("在局部调色中勾选锁定，保留指定区域的颜色")
                .clicked()
            {
                self.set_rail_tab(RailTab::Color);
                self.focus_group = Some(lumacore::groups::LOCAL_ADJUSTMENTS);
                self.focus_frames = 6;
            }
            ui.weak(format!("已锁定 {count} 个选区"));
        });
        if let Some(active) = self.photos[self.current].params.smart_grade.as_ref() {
            let label = active.style.name();
            ui.horizontal(|ui| {
                ui.label(format!("当前 · {label}"));
                if ui.small_button("移除效果").clicked() {
                    self.edit_current("移除智能调色", false, |p| p.params.smart_grade = None);
                    self.looks.clear();
                }
            });
        }
        ui.separator();
        if self.looks.failed.is_some() {
            ui.colored_label(pal.status_warn, &self.looks.error);
            if ui.button("重新分析").clicked() {
                self.looks.clear();
            }
            return;
        }
        let Some(set) = self.looks.active.as_ref() else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("正在本机测光和比较候选…");
            });
            ui.ctx().request_repaint();
            return;
        };
        let active = self.looks.trial.as_ref().map(|t| t.index);
        let mut select = None;
        let width = (ui.available_width() - 8.) * 0.5;
        ui.label(
            RichText::new(format!(
                "点击预览 · 已保护 {:.0}% 画面",
                set.protected * 100.
            ))
            .size(12.)
            .color(pal.text_muted),
        );
        for (row, pair) in set.cards.chunks(2).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                for (col, c) in pair.iter().enumerate() {
                    let i = row * 2 + col;
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(width, 94.), egui::Sense::click());
                    let selected = active == Some(i);
                    let color = if selected || response.hovered() {
                        pal.accent_hover
                    } else {
                        pal.text_primary
                    };
                    ui.painter().rect_filled(
                        rect,
                        6,
                        if selected {
                            pal.accent_glass
                        } else {
                            pal.chrome_bg
                        },
                    );
                    let area = egui::Rect::from_min_size(
                        rect.min + egui::vec2(4., 4.),
                        egui::vec2(width - 8., 64.),
                    );
                    let mut size = c.texture.size_vec2();
                    size *= (area.width() / size.x).min(area.height() / size.y);
                    ui.painter().image(
                        c.texture.id(),
                        egui::Rect::from_center_size(area.center(), size),
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        egui::Color32::WHITE,
                    );
                    if selected {
                        ui.painter().rect_stroke(
                            rect,
                            6,
                            egui::Stroke::new(1.4_f32, color),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let name = format!(
                        "{}{}",
                        if i == 0 { "推荐 · " } else { "" },
                        c.grade.style.name()
                    );
                    ui.painter().text(
                        egui::pos2(rect.center().x, rect.bottom() - 13.),
                        egui::Align2::CENTER_CENTER,
                        name,
                        egui::FontId::proportional(12.),
                        color,
                    );
                    let tip = format!(
                        "中位亮度 {:.0} → {:.0}，接近黑白端点 {:.1}% → {:.1}%\n个人偏好贡献 {:+.2}",
                        set.before.p50 * 255.,
                        c.measured.p50 * 255.,
                        set.before.clipped * 100.,
                        c.measured.clipped * 100.,
                        c.bonus
                    );
                    if response.on_hover_text(tip).clicked() {
                        select = Some(i)
                    }
                }
            });
        }
        if let Some(i) = select {
            self.select_look(i);
        }
        let Some(trial) = self.looks.trial.as_mut() else {
            ui.weak("点击候选看大图，应用前不会写入工程。");
            return;
        };
        let Some(grade) = trial.params.smart_grade.as_mut() else {
            return;
        };
        let selected = grade.style;
        let strength = ui.add(egui::Slider::new(&mut grade.strength, 0..=100).text("强度"));
        if strength.changed() {
            self.preview_override_seq = self.preview_override_seq.wrapping_add(1).max(1);
            trial.id = u64::MAX - self.preview_override_seq;
        }
        let Some(set) = self.looks.active.as_ref() else {
            return;
        };
        self.looks.compare = ui.button("按住查看当前工程").is_pointer_button_down_on();
        let mut vote = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("优于");
            egui::ComboBox::from_id_salt("look-compare")
                .width(98.)
                .selected_text(set.cards[self.looks.other].grade.style.name())
                .show_ui(ui, |ui| {
                    for (i, c) in set
                        .cards
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| *i != trial.index)
                    {
                        ui.selectable_value(&mut self.looks.other, i, c.grade.style.name());
                    }
                });
            vote = ui
                .button("记录偏好")
                .on_hover_text("只更新本机排序，不会修改照片")
                .clicked();
        });
        if vote {
            let other = set.cards[self.looks.other].grade.style;
            let mut next = self.looks.preference.clone();
            let before = set.before;
            let saved = self.looks.trial.take();
            let res = next
                .vote(selected, other, before)
                .and_then(|()| self.looks.persist(next, true));
            let updated = res.is_ok();
            self.looks.notice = res.unwrap_or_else(|e| e);
            if let Some(mut t) = saved {
                // Retain the selected grade so a vote never discards a strength adjustment.
                if updated {
                    t.index = usize::MAX;
                }
                self.looks.compare = false;
                self.looks.trial = Some(t);
            }
        }
    }

    pub(crate) fn looks_footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let w = (ui.available_width() - theme::GAP) * 0.5;
            let can = self.looks.trial.is_some();
            if ui
                .add_enabled(
                    can,
                    egui::Button::new("放弃预览").min_size(egui::vec2(w, theme::CONTROL_H)),
                )
                .clicked()
            {
                self.looks.trial = None;
                self.looks.compare = false;
            }
            if ui
                .add_enabled(
                    can,
                    egui::Button::new("应用到照片")
                        .fill(theme::current(ui.ctx()).accent)
                        .min_size(egui::vec2(w, theme::CONTROL_H)),
                )
                .clicked()
            {
                let msg = self.commit_look().unwrap_or_else(|e| e);
                self.note(msg);
            }
        });
    }
}

#[derive(clap::Args)]
pub(crate) struct LookArgs {
    /// 读取单张照片，输出六种候选的测量结果
    #[arg(short, long)]
    input: PathBuf,
    /// 可选，沿用同一照片的工程与锁定选区
    #[arg(long)]
    project: Option<PathBuf>,
    /// auto / natural / airy / warm / deep / cool / soft
    #[arg(long, default_value = "auto")]
    style: String,
    /// 指定成片与工程中的智能调色强度
    #[arg(long,value_parser=clap::value_parser!(u8).range(0..=100))]
    strength: Option<u8>,
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[arg(long)]
    out_project: Option<PathBuf>,
    /// 可选，仅在显式提供 --prefer 和 --over 时更新
    #[arg(long)]
    taste_file: Option<PathBuf>,
    #[arg(long,requires_all=["taste_file","over"])]
    prefer: Option<String>,
    #[arg(long, requires = "prefer")]
    over: Option<String>,
}
pub(crate) fn command(a: LookArgs) -> Result<String, String> {
    use crate::preview::PhotoId;
    use lumacore::{
        batch::{self, BatchOptions},
        io::{self, Format},
        looks::Style,
        project::Project,
    };
    let learning = a.prefer.is_some();
    let parse = |name: &str| {
        Style::ALL
            .into_iter()
            .find(|s| s.name() == name || format!("{s:?}").eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("未知调色风格「{name}」"))
    };
    let mut doc = if let Some(p) = &a.project {
        Project::load_for_render(p)?.0
    } else {
        Project::default()
    };
    let outputs = [
        a.output.as_deref(),
        a.out_project.as_deref(),
        a.taste_file.as_deref().filter(|_| learning),
    ];
    crate::cli::check_outputs(
        &[
            Some(&a.input),
            a.project.as_deref(),
            a.taste_file.as_deref().filter(|_| !learning),
        ],
        &outputs,
    )?;
    for (_, file) in doc.asset_paths_mut() {
        for target in outputs.iter().flatten() {
            batch::ensure_output_not_source(file, target)?
        }
    }
    doc.verify_source(&a.input)?;
    doc.source = std::path::absolute(&a.input).map_err(|e| e.to_string())?;
    if let Some(path) = &a.output {
        doc.export.format = Format::from_path(path).ok_or("请指定有效的成片格式")?;
    }
    let src = io::load_edit(&a.input, &doc.raw)?;
    let base = src.working(crate::gui::PREVIEW_EDGE);
    let long = src.img.w.max(src.img.h).min(doc.working_px.max(1) as usize);
    let scale = base.w.max(base.h) as f32 / long as f32;
    let cube = doc.load_cube(None)?;
    let mut taste = a
        .taste_file
        .as_deref()
        .map(Taste::load)
        .transpose()?
        .unwrap_or_default();
    let req = PreviewRequest {
        screen:None,
        working_space: doc.raw.working_space,
        spec: RenderSpec {
            photo_id: PhotoId(0),
            source_rev: 0,
            crop_rev: 0,
            recipe_gen: 0,
            working_px: doc.working_px,
        },
        base: Arc::new(base),
        crop: doc.crop,
        params: doc.params.clone(),
        cube: cube.clone(),
        liquify: doc.liquify.clone(),
        anchors: doc.anchors,
        scale,
        need_untouched: false,
        reference: None,
        interactive_max_edge: None,
    };
    let mut set = analyse(req.clone(), &taste)?;
    if let (Some(positive), Some(negative)) = (&a.prefer, &a.over) {
        taste.vote(parse(positive)?, parse(negative)?, set.before)?;
        set = analyse(req, &taste)?;
    }
    let style = if a.style.eq_ignore_ascii_case("auto") {
        set.options[0].grade.style
    } else {
        parse(&a.style)?
    };
    let mut grade = set
        .options
        .iter()
        .find(|c| c.grade.style == style)
        .ok_or("没有可用的候选")?
        .grade
        .clone();
    if let Some(amount) = a.strength {
        grade.strength = amount;
    }
    doc.params.smart_grade = Some(grade.clone());
    let rendered = if a.output.is_some() {
        let mut opts = BatchOptions {
            raw: doc.raw.clone(),
            params: doc.params.clone(),
            crop: doc.crop,
            cube,
            liquify: doc.liquify.clone(),
            anchors: doc.anchors,
            working_px: doc.working_px,
            export: doc.export.clone(),
            ..Default::default()
        };
        ModelRegistry::global().apply_to(&mut opts);
        Some(batch::render_owned(src, &opts)?)
    } else {
        None
    };
    if let Some(path) = a.out_project {
        doc.save(&path)?;
    }
    if let (Some(path), Some(image)) = (&a.output, rendered) {
        batch::write_file(path, &image.bytes)?;
    }
    if let Some(path) = a.taste_file.filter(|_| learning) {
        taste.save(&path)?;
    }
    let list: Vec<_> = set
        .options
        .iter()
        .map(|c| {
            serde_json::json!({
                "grade":c.grade,"measured":c.measured,"personal":c.bonus,"score":c.score
            })
        })
        .collect();
    serde_json::to_string_pretty(
        &serde_json::json!({"before":set.before,"choices":taste.count(),
        "protected":set.protected,"options":list,"selected":grade}),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::app_with_two_photos;
    use std::time::{Duration, Instant};

    fn settle(app: &mut App, ctx: &egui::Context) {
        let start = Instant::now();
        while !app.looks.settled() {
            assert!(
                start.elapsed() < Duration::from_secs(45),
                "candidate worker did not finish"
            );
            app.poll_looks(ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.looks.failed.is_none(), "{}", app.looks.error);
    }

    #[test]
    fn suggestions_only_mutate_on_apply_and_reject_a_stale_preview() {
        let ctx = egui::Context::default();
        let mut app = app_with_two_photos();
        app.set_rail_tab(RailTab::Looks);
        settle(&mut app, &ctx);
        assert_eq!(app.looks.active.as_ref().unwrap().cards.len(), 6);
        let initial = app.photos[0].params.clone();
        app.select_look(2);
        assert!(app.active_preview_override().is_some());
        assert!(app.photos[0].history.is_empty());
        assert_eq!(app.photos[0].params, initial);
        app.looks.compare = true;
        assert!(app.active_preview_override().is_none());
        app.looks.compare = false;
        app.commit_look().unwrap();
        assert!(app.photos[0].params.smart_grade.is_some());
        assert_eq!(app.photos[0].history.len(), 1);
        app.do_undo();
        assert_eq!(app.photos[0].params, initial);
        settle(&mut app, &ctx);
        app.select_look(1);
        app.current = 1;
        assert!(app.active_preview_override().is_none());
        assert!(app.commit_look().is_err());
        assert!(app.photos[1].history.is_empty());
        assert_eq!(app.photos[0].params, initial);
    }

    #[test]
    fn personal_preferences_can_be_undone_without_changing_the_recipe() {
        let mut desk = LookDesk::default();
        let file = std::env::temp_dir().join(format!("lumaisle-smart-{}.json", std::process::id()));
        desk.location = Some(file.clone());
        let mut taste = Taste::default();
        let reading = Reading {
            p10: 0.1,
            p50: 0.4,
            p90: 0.8,
            chroma: 0.3,
            clipped: 0.,
        };
        taste
            .vote(looks::Style::Soft, looks::Style::Cool, reading)
            .unwrap();
        desk.persist(taste.clone(), true).unwrap();
        assert_eq!(Taste::load(&file).unwrap(), taste);
        desk.persist(desk.undo.clone().unwrap(), false).unwrap();
        assert_eq!(Taste::load(&file).unwrap(), Taste::default());
        assert!(desk.undo.is_none());
        std::fs::remove_file(file).unwrap();
    }
}

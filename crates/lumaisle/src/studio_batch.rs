//! Group review and non-destructive client delivery using the same recipes as the editor.
use crate::{
    gui::App,
    preview::{PhotoId, PreviewFrame, RenderSpec},
    runtime::ModelRegistry,
    theme,
};
use eframe::egui;
use lumacore::{
    batch::BatchOptions,
    delivery::{self, Frame, Manifest, Policy, Row},
    io,
    project::Project,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    },
};

#[derive(clap::Args)]
pub(crate) struct DeliverArgs {
    /// JSON 清单，路径相对清单或工程文件
    #[arg(long)]
    plan: PathBuf,
    /// 全新交付目录。省略时只复测并输出 JSON，不写文件
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// 明确放行已复核的异常片，使用从 1 开始的清单编号，逗号分隔
    #[arg(long, value_delimiter = ',', requires = "output")]
    approve: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    items: Vec<Item>,
    #[serde(default)]
    policy: Policy,
    #[serde(default)]
    export: Option<io::ExportSettings>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    #[serde(default)]
    source: Option<PathBuf>,
    #[serde(default)]
    project: Option<PathBuf>,
    group: u32,
    #[serde(default)]
    standard: bool,
    #[serde(default)]
    exclude: bool,
    #[serde(default)]
    edit_version: Option<String>,
}

fn resolve(
    root: &Path,
    item: &Item,
    settings: &Option<io::ExportSettings>,
) -> Result<Frame, String> {
    let mut doc = if let Some(path) = &item.project {
        Project::load_for_render(&root.join(path))?.0
    } else {
        Project::default()
    };
    if let Some(name) = &item.edit_version {
        doc.select_version(name)?;
    }
    if let Some(path) = &item.source {
        doc.source = root.join(path);
    }
    if doc.source.as_os_str().is_empty() {
        return Err("清单一项没有照片，请指定 source 或含原片的工程".into());
    }
    let cube = doc.load_cube(None)?;
    let mut options = BatchOptions {
        params: doc.params,
        raw: doc.raw,
        crop: doc.crop,
        liquify: doc.liquify,
        anchors: doc.anchors,
        cube,
        working_px: doc.working_px,
        export: settings.clone().unwrap_or(doc.export),
        ..Default::default()
    };
    ModelRegistry::global().apply_to(&mut options);
    Ok(Frame {
        path: doc.source,
        group: item.group,
        standard: item.standard,
        options,
        lut: doc.cube,
        expected_hash: doc.source_sha256,
        preview_only: doc.framepick.as_ref().is_some_and(|m| m.used_preview),
    })
}
pub(crate) fn command(a: DeliverArgs) -> Result<String, String> {
    let path = std::path::absolute(&a.plan).map_err(|e| e.to_string())?;
    let root = path.parent().ok_or("无法确定清单目录")?;
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let plan: Plan = serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))
        .map_err(|e| format!("清单格式错误 · {e}"))?;
    let mut errors = BTreeMap::new();
    let frames = plan
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            resolve(root, item, &plan.export).unwrap_or_else(|e| {
                errors.insert(i, e);
                Frame {
                    path: PathBuf::new(),
                    group: item.group,
                    standard: item.standard,
                    options: BatchOptions::default(),
                    lut: None,
                    expected_hash: None,
                    preview_only: false,
                }
            })
        })
        .collect();
    let cancel = AtomicBool::new(false);
    let mut rows = delivery::review(frames, &plan.policy, &cancel, |_| {})?;
    for (i, e) in errors {
        let report = &mut rows[i].summary;
        report.file = plan.items[i]
            .project
            .as_ref()
            .or(plan.items[i].source.as_ref())
            .and_then(|p| p.file_name())
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        report.issues[0].reason = e;
    }
    let approved: BTreeSet<_> = a.approve.into_iter().collect();
    if approved.iter().any(|&idx| {
        idx == 0 || idx > rows.len() || rows[idx - 1].summary.blocked || plan.items[idx - 1].exclude
    }) {
        return Err("放行编号无效，文件不可用或已指定排除".into());
    }
    for (i, row) in rows.iter_mut().enumerate() {
        row.selected =
            !plan.items[i].exclude && (row.summary.ready() || approved.contains(&(i + 1)));
    }
    let result = if let Some(target) = a.output {
        let manifest = delivery::deliver(&rows, &plan.policy, &target, &cancel, |_| {})?;
        if manifest.failed > 0 {
            return Err(format!(
                "{} 张交付失败，详见 manifest.json",
                manifest.failed
            ));
        }
        serde_json::to_string_pretty(&manifest)
    } else {
        let summary: Vec<_> = rows
            .iter()
            .map(|r| serde_json::json!({"selected":r.selected,"changed":r.changed,"row":r.summary}))
            .collect();
        serde_json::to_string_pretty(&summary)
    };
    result.map_err(|e| e.to_string())
}

struct Member {
    id: PhotoId,
    name: String,
    group: u32,
    standard: bool,
}
enum ResultSet {
    Reviewed(Result<Vec<Row>, String>),
    Delivered(Vec<Row>, PathBuf, Result<Manifest, String>),
}
#[derive(Default)]
pub(crate) struct Desk {
    members: Vec<Member>,
    policy: Policy,
    specs: Vec<RenderSpec>,
    rows: Vec<Row>,
    only_risk: bool,
    category: usize,
    focus: usize,
    tile: Option<[f32; 2]>,
    texture: Option<(usize, egui::TextureHandle)>,
    task: Option<mpsc::Receiver<ResultSet>>,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicUsize>,
    result: String,
    destination: Option<PathBuf>,
    sending: bool,
    automatic: bool,
    selected_only: bool,
    applied: bool,
}
impl Drop for Desk {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Desk {
    pub(crate) fn writing(&self) -> bool {
        self.sending && self.task.is_some()
    }
    pub(crate) fn busy(&self) -> bool {
        self.task.is_some() || self.automatic
    }
    fn invalidate(&mut self) {
        self.rows.clear();
        self.specs.clear();
        self.texture = None;
        self.focus = 0;
        self.tile = None;
        self.destination = None;
        self.applied = false;
        self.only_risk = false;
        self.category = 0;
        self.result.clear();
    }
    fn assign(&mut self, chosen: Option<usize>) {
        let mut selected = BTreeMap::new();
        for (i, m) in self.members.iter().enumerate() {
            let idx = selected.entry(m.group).or_insert(i);
            if m.standard {
                *idx = i
            }
        }
        if let Some(i) = chosen.filter(|&i| i < self.members.len()) {
            selected.insert(self.members[i].group, i);
        }
        for (i, m) in self.members.iter_mut().enumerate() {
            m.standard = selected[&m.group] == i;
        }
        self.invalidate();
    }
    fn members(&mut self, app: &App, standard: PhotoId) {
        let mut input = Vec::new();
        let mut groups: Vec<&lumacore::framepick::FramepickPhotoMeta> = Vec::new();
        let mut chosen = None;
        for i in app.visible_indices() {
            let p = &app.photos[i];
            if self.selected_only && !app.selected.contains(&p.id) && p.id != standard {
                continue;
            }
            if p.id == standard {
                chosen = Some(input.len())
            }
            let meta = p.framepick.as_ref().filter(|f| f.group != 0);
            let group = if let Some(m) = meta {
                let same = groups.iter().position(|g| g.same_group(m));
                let index = same.unwrap_or_else(|| {
                    groups.push(m);
                    groups.len() - 1
                });
                index as u32 + 2
            } else {
                1
            };
            let mut name = p
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if p.variant > 0 {
                name.push_str(&format!(" V{}", p.variant))
            }
            input.push(Member {
                id: p.id,
                name,
                group,
                standard: meta.is_some_and(|g| g.best),
            });
        }
        self.members = input;
        self.assign(chosen);
    }
    fn split_scenes(&mut self, app: &App) {
        let mut centers: Vec<lumacore::series::Reading> = Vec::new();
        let mut current = None;
        for (i, m) in self.members.iter_mut().enumerate() {
            let Some(p) = app.photos.iter().find(|p| p.id == m.id) else {
                continue;
            };
            if app.photos.get(app.current).is_some_and(|v| v.id == m.id) {
                current = Some(i)
            }
            let small = p.base.fit_within(80);
            let Ok(r) = lumacore::series::Reading::from_image(&small, false) else {
                continue;
            };
            let best = centers
                .iter()
                .enumerate()
                .map(|(i, c)| (i, r.distance(c)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            m.group = if let Some((idx, _)) =
                best.filter(|(_, d)| *d <= self.policy.max_scene_distance)
            {
                idx as u32 + 1
            } else {
                centers.push(r);
                centers.len() as u32
            };
            m.standard = false;
        }
        self.assign(current);
    }
    fn prepare(&mut self, app: &App) -> Result<Vec<Frame>, String> {
        let mut frames = Vec::new();
        let mut specs = Vec::new();
        if self.members.is_empty() {
            return Err("当前范围没有可处理的照片".into());
        }
        for member in &self.members {
            let p = app
                .photos
                .iter()
                .find(|p| p.id == member.id)
                .ok_or("照片已移除，请刷新范围")?;
            if p.raw_pending() {
                return Err("请等待当前 RAW 显影完成".into());
            }
            if p.mem_source.is_some() {
                return Err(format!("{} 是内存图像，请先另存后重新打开", member.name));
            }
            let mut options = app.assistant_options_snapshot(p);
            options.export = app.export_settings(app.format);
            specs.push(p.current_spec(app.working_px));
            frames.push(Frame {
                path: p.path.clone(),
                group: member.group,
                standard: member.standard,
                options,
                lut: p.cube_path.clone(),
                expected_hash: None,
                preview_only: p.framepick.as_ref().is_some_and(|f| f.used_preview),
            });
        }
        self.specs = specs;
        Ok(frames)
    }
    fn begin(&mut self, app: &App, ctx: &egui::Context) -> Result<(), String> {
        self.invalidate();
        self.policy.validate()?;
        let frames = self.prepare(app)?;
        let policy = self.policy.clone();
        self.run(ctx, false, move |stop, progress| {
            ResultSet::Reviewed(delivery::review(frames, &policy, stop, |n| {
                progress.store(n, Ordering::Release)
            }))
        })
    }
    fn run(
        &mut self,
        ctx: &egui::Context,
        sending: bool,
        job: impl FnOnce(&AtomicBool, &AtomicUsize) -> ResultSet + Send + 'static,
    ) -> Result<(), String> {
        if self.task.is_some() {
            return Err("已有任务正在运行".into());
        }
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        self.cancel = Arc::new(AtomicBool::new(false));
        self.progress = Arc::new(AtomicUsize::new(0));
        let stop = self.cancel.clone();
        let progress = self.progress.clone();
        std::thread::Builder::new()
            .name("series-delivery".to_owned())
            .spawn(move || {
                let response = job(&stop, &progress);
                let _ = tx.send(response);
                wake.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        self.sending = sending;
        self.task = Some(rx);
        self.result.clear();
        Ok(())
    }
    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.task.take() else { return };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                self.task = Some(rx);
                ctx.request_repaint_after(std::time::Duration::from_millis(80));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.result = "任务意外中断，请核对交付目录".into()
            }
            Ok(ResultSet::Reviewed(Ok(rows))) => {
                self.focus = rows.iter().position(|r| !r.summary.ready()).unwrap_or(0);
                self.rows = rows;
            }
            Ok(ResultSet::Reviewed(Err(e))) => self.result = e,
            Ok(ResultSet::Delivered(rows, dir, result)) => {
                self.rows = rows;
                match result {
                    Ok(m) => {
                        self.result = format!(
                            "{} · 成功 {}，跳过 {}，失败 {}",
                            if m.cancelled {
                                "已停止"
                            } else {
                                "交付完成"
                            },
                            m.delivered,
                            m.skipped,
                            m.failed
                        );
                        self.destination = Some(dir);
                    }
                    Err(e) => self.result = e,
                }
            }
        }
    }
    fn check(&self, app: &App) -> Result<Vec<usize>, String> {
        if self.specs.len() != self.rows.len() || self.rows.is_empty() {
            return Err("请先完成复测".into());
        }
        let export = app.export_settings(app.format);
        self.specs
            .iter()
            .zip(&self.rows)
            .map(|(spec, row)| {
                if export != row.frame.options.export {
                    return Err("导出设置已变化，请重新复测".into());
                }
                app.photos
                    .iter()
                    .position(|p| p.current_spec(app.working_px) == *spec)
                    .ok_or_else(|| "组照已变更，请重新复测".to_owned())
            })
            .collect()
    }
    fn start_delivery(
        &mut self,
        app: &App,
        ctx: &egui::Context,
        dir: PathBuf,
    ) -> Result<(), String> {
        self.check(app)?;
        if self.task.is_some() {
            return Err("请等待当前任务".into());
        }
        let target = (1..=9999)
            .map(|i| dir.join(format!("光屿交付-{i:03}")))
            .find(|p| !p.exists())
            .ok_or("请换用新目录")?;
        let rows = std::mem::take(&mut self.rows);
        let policy = self.policy.clone();
        self.destination = None;
        self.run(ctx, true, move |stop, progress| {
            let result = delivery::deliver(&rows, &policy, &target, stop, |n| {
                progress.store(n, Ordering::Release)
            });
            ResultSet::Delivered(rows, target, result)
        })
    }
}

impl App {
    pub(crate) fn open_delivery(&mut self, index: usize, automatic: bool) {
        if self.delivery.as_ref().is_some_and(Desk::busy) {
            self.note("组照任务正在运行".into());
            return;
        }
        let Some(p) = self.photos.get(index) else {
            self.note("请先导入照片".into());
            return;
        };
        let mut desk = Desk::default();
        desk.automatic = automatic;
        desk.selected_only = self.selected.len() > 1;
        desk.members(self, p.id);
        self.delivery = Some(desk);
    }
    fn apply_delivery(&mut self, desk: &mut Desk) -> Result<String, String> {
        let indices = desk.check(self)?;
        delivery::verify_selection(&desk.rows, &AtomicBool::new(false))?;
        let mut apply = Vec::new();
        for (i, (row, idx)) in desk.rows.iter().zip(indices).enumerate() {
            if !row.selected || !row.changed {
                continue;
            }
            let p = &self.photos[idx];
            if p.params != row.frame.options.params || p.cube_path != row.frame.lut {
                apply.push((idx, i));
            }
        }
        if apply.is_empty() {
            return Err("勾选的照片无需新增调整".into());
        }
        let mut undo = Vec::new();
        for (idx, i) in apply {
            let frame = &desk.rows[i].frame;
            let label = self.cube_label(frame.lut.as_deref());
            let p = &mut self.photos[idx];
            p.history.push(p.snapshot("组照交付"));
            p.params = frame.options.params.clone();
            p.cube = frame.options.cube.clone();
            p.cube_path = frame.lut.clone();
            p.cube_name = label;
            p.mark_recipe_dirty();
            let new = p.current_spec(self.working_px);
            desk.specs[i] = new;
            undo.push(new);
        }
        self.delivery_undo = undo;
        desk.applied = true;
        self.mark_autosave_dirty();
        Ok(format!(
            "已应用 {} 张，可整组撤销",
            self.delivery_undo.len()
        ))
    }
    fn undo_delivery(&mut self) -> Result<String, String> {
        if self.delivery_undo.is_empty() {
            return Err("没有可整组撤销的调整".into());
        }
        let mut indices = Vec::new();
        for &spec in &self.delivery_undo {
            let i = self
                .photos
                .iter()
                .position(|p| {
                    p.current_spec(self.working_px) == spec
                        && p.history.undo_label() == Some("组照交付")
                })
                .ok_or("已有单张照片继续编辑或移除，已保留全部修改，请分别撤销")?;
            indices.push(i);
        }
        for idx in indices {
            let p = &mut self.photos[idx];
            let mut current = p.snapshot("组照交付");
            current.curation = Some((p.rating, p.color_tag));
            let state = p.history.undo(current).expect("history preflight");
            p.apply_snapshot(state);
        }
        let n = self.delivery_undo.len();
        self.delivery_undo.clear();
        self.mark_autosave_dirty();
        Ok(format!("已撤销本组 {n} 张调整"))
    }
}

impl Desk {
    fn setup(&mut self, ui: &mut egui::Ui, app: &App) {
        let primary = app.photo().map(|p| p.id);
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("范围");
            refresh |= ui
                .selectable_value(&mut self.selected_only, false, "全部可见")
                .changed();
            refresh |= ui
                .selectable_value(&mut self.selected_only, true, "已选及当前")
                .changed();
            refresh |= ui.button("按拾帧分组").clicked();
            if ui.button("按场景分组").clicked() {
                self.split_scenes(app)
            }
            ui.weak(format!("共 {} 张", self.members.len()));
        });
        if let Some(id) = primary.filter(|_| refresh) {
            self.members(app, id);
        }
        ui.weak("拖动组号调整分组。每组选择一张标准片，保留各自的裁切、笔触和人物定位。");
        let mut picked = None;
        let mut changed = false;
        egui::ScrollArea::vertical()
            .id_salt("delivery-members")
            .max_height(162.)
            .show(ui, |ui| {
                for (index, member) in self.members.iter_mut().enumerate() {
                    ui.push_id(member.id.0, |ui| {
                        ui.horizontal(|ui| {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut member.group)
                                        .range(1..=9999)
                                        .prefix("组 "),
                                )
                                .changed();
                            if ui.radio(member.standard, "标准片").clicked() {
                                picked = Some(index)
                            }
                            ui.add(egui::Label::new(&member.name).truncate())
                                .on_hover_text(&member.name);
                        });
                    });
                }
            });
        if changed || picked.is_some() {
            self.assign(picked)
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.strong("跟随标准片");
            ui.checkbox(&mut self.policy.inherit_lut, "滤镜");
            ui.checkbox(&mut self.policy.inherit_tone, "曲线与调色");
            ui.checkbox(&mut self.policy.inherit_wb, "白平衡");
            ui.checkbox(&mut self.policy.inherit_smart, "智能调色");
        });
        ui.horizontal_wrapped(|ui| {
            ui.strong("逐张复测");
            ui.checkbox(&mut self.policy.match_exposure, "曝光");
            ui.checkbox(&mut self.policy.check_skin, "肤色");
            ui.add(egui::Slider::new(&mut self.policy.strength, 0..=100).text("力度"));
        });
        ui.collapsing("复核条件与尺寸要求", |ui| {
            ui.add(
                egui::Slider::new(&mut self.policy.max_light_gap, 0.0..=0.4)
                    .fixed_decimals(3)
                    .text("允许亮度差"),
            );
            ui.add(
                egui::Slider::new(&mut self.policy.max_new_clipping, 0.0..=0.12)
                    .fixed_decimals(3)
                    .text("允许新增截断比例"),
            );
            ui.add(
                egui::Slider::new(&mut self.policy.max_scene_distance, 0.04..=1.2)
                    .text("场景差异上限"),
            );
            ui.horizontal(|ui| {
                ui.label("成片最短长边");
                ui.add(
                    egui::DragValue::new(&mut self.policy.min_long_edge)
                        .range(0..=60000)
                        .suffix(" px"),
                );
                ui.weak("0 为不限");
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("成片 · {}", app.format.name()));
            ui.checkbox(&mut self.policy.web, "网络版 2048");
            ui.checkbox(&mut self.policy.proof, "小样 960");
            ui.weak("附预览页与交付清单");
        });
        ui.weak("成片沿用导出设置。网络版与小样使用 sRGB JPEG，去除 EXIF。复测按顺序逐张进行。");
        if ui
            .add_enabled(
                !self.members.is_empty(),
                egui::Button::new("试修并复测整组").min_size(egui::vec2(170., 30.)),
            )
            .clicked()
        {
            if let Err(e) = self.begin(app, ui.ctx()) {
                self.result = e
            }
        }
    }

    fn proof(&mut self, ui: &mut egui::Ui) {
        let Some(row) = self.rows.get(self.focus) else {
            return;
        };
        ui.add(egui::Label::new(egui::RichText::new(&row.summary.file).strong()).truncate());
        if self.texture.as_ref().is_none_or(|(i, _)| *i != self.focus) {
            self.texture = row
                .preview
                .as_ref()
                .and_then(|bytes| io::decode(bytes).ok())
                .map(|src| {
                    let image = PreviewFrame::from_image_f(&src.img).into_color_image();
                    (
                        self.focus,
                        ui.ctx().load_texture(
                            "delivery-proof",
                            image,
                            egui::TextureOptions::LINEAR,
                        ),
                    )
                });
        }
        if let Some((_, texture)) = &self.texture {
            let (uv, scale) = if let Some([x, y]) = self.tile {
                let min = egui::pos2((x - 0.16).clamp(0., 0.68), (y - 0.16).clamp(0., 0.68));
                (egui::Rect::from_min_size(min, egui::vec2(0.32, 0.32)), true)
            } else {
                (
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    false,
                )
            };
            let mut size = texture.size_vec2();
            size *= (ui.available_width() / size.x).min(175. / size.y);
            ui.add(egui::Image::new((texture.id(), size)).uv(uv));
            if scale && ui.small_button("返回完整照片").clicked() {
                self.tile = None;
            }
        }
        if let (Some(old), Some(new)) = (&row.summary.before, &row.summary.after) {
            ui.small(format!(
                "亮度 {:.0}% → {:.0}%　高光截断 {:.1}% → {:.1}%",
                100. * old.light,
                100. * new.light,
                100. * old.clipping,
                100. * new.clipping
            ));
            if let Some(light) = row.summary.standard_light {
                ui.small(format!(
                    "标准片亮度 {:.0}%　曝光调整 {:+.1}",
                    light * 100.,
                    row.summary.correction
                ));
            }
        }
        if let Some([w, h]) = row.summary.dimensions {
            ui.label(format!("成片 {w} × {h}"));
        }
        for issue in &row.summary.issues {
            if let Some(point) = issue.point {
                if ui.link(format!("{} · 放大检查", issue.reason)).clicked() {
                    self.tile = Some(point)
                }
            } else {
                ui.colored_label(theme::current(ui.ctx()).status_warn, &issue.reason);
            }
        }
        if row.summary.ready() {
            ui.colored_label(theme::current(ui.ctx()).accent_hover, "已通过复测");
        }
    }
    fn review_ui(&mut self, ui: &mut egui::Ui) -> Option<usize> {
        let risk = self.rows.iter().filter(|r| !r.summary.ready()).count();
        let mut open = None;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("复测 {} 张　异常 {risk} 张", self.rows.len()));
            ui.checkbox(&mut self.only_risk, "只看异常片");
            if ui.button("只勾通过项").clicked() {
                for row in &mut self.rows {
                    row.selected = row.summary.ready()
                }
            }
            if ui.button("返回设置").clicked() {
                self.invalidate()
            }
        });
        if self.rows.is_empty() {
            return None;
        }
        const FILTERS: [(&str, &[&str]); 6] = [
            ("所有原因", &[]),
            ("曝光", &["highlights", "shadows", "clipping_risk", "light"]),
            ("肤色", &["skin", "skin_risk", "skin_missing"]),
            ("场景", &["scene", "standard"]),
            ("尺寸与文件", &["size", "input", "proxy"]),
            ("局部调整", &["locked", "layers"]),
        ];
        let mut category = if self.only_risk { self.category } else { 0 };
        if self.only_risk {
            ui.horizontal_wrapped(|ui| {
                for (i, (title, codes)) in FILTERS.iter().enumerate() {
                    let n = self
                        .rows
                        .iter()
                        .filter(|r| {
                            !r.summary.ready()
                                && (i == 0
                                    || r.summary.issues.iter().any(|s| codes.contains(&s.code)))
                        })
                        .count();
                    if n > 0 {
                        ui.selectable_value(&mut category, i, format!("{title} {n}"));
                    }
                }
            });
        }
        self.category = category;
        let filter = FILTERS[category].1;
        let only_risk = self.only_risk;
        let visible = |row: &Row| {
            !only_risk
                || !row.summary.ready()
                    && (category == 0
                        || row.summary.issues.iter().any(|s| filter.contains(&s.code)))
        };
        if !visible(&self.rows[self.focus]) {
            if let Some(i) = self.rows.iter().position(visible) {
                self.focus = i;
                self.tile = None;
            }
        }
        ui.weak("异常片默认不交付。逐张检查后可以单独勾选，文件异常须先解决。");
        ui.columns(2, |columns| {
            let left = &mut columns[0];
            egui::ScrollArea::vertical()
                .id_salt("delivery-rows")
                .max_height(320.)
                .show(left, |ui| {
                    if self.only_risk && risk == 0 {
                        ui.weak("当前没有异常片");
                    }
                    for (i, r) in self.rows.iter_mut().enumerate().filter(|(_, r)| visible(r)) {
                        ui.push_id(i, |ui| {
                            ui.horizontal(|ui| {
                                let tag = if r.summary.blocked {
                                    "缺失"
                                } else if !r.summary.ready() {
                                    "复核"
                                } else if r.summary.standard {
                                    "标准"
                                } else {
                                    "通过"
                                };
                                ui.add_enabled(
                                    !r.summary.blocked,
                                    egui::Checkbox::without_text(&mut r.selected),
                                );
                                let title =
                                    format!("{} · {tag}  {}", r.summary.group, r.summary.file);
                                let row = egui::Button::new(title)
                                    .selected(self.focus == i)
                                    .truncate()
                                    .min_size(egui::vec2(ui.available_width(), 25.));
                                if ui.add(row).on_hover_text(&r.summary.file).clicked() {
                                    self.focus = i;
                                    self.tile = None;
                                }
                            });
                        });
                    }
                });
            let right = &mut columns[1];
            self.proof(right);
            if right.small_button("在主画布查看原工程").clicked() {
                open = Some(self.focus);
            }
        });
        open
    }
}

impl App {
    pub(crate) fn delivery_window(&mut self, ctx: &egui::Context) {
        let Some(mut desk) = self.delivery.take() else {
            return;
        };
        if desk.automatic {
            desk.automatic = false;
            if let Err(e) = desk.begin(self, ctx) {
                desk.result = e;
            }
        }
        desk.poll(ctx);
        let mut keep = true;
        let mut jump = None;
        let cap = ctx.screen_rect().size();
        let mut window = egui::Window::new("组照交付")
            .default_width((cap.x - 100.).min(790.))
            .collapsible(false)
            .resizable(true)
            .constrain(true);
        if !desk.busy() {
            window = window.open(&mut keep);
        }
        window.show(ctx, |ui| {
            if desk.busy() {
                let n = desk.progress.load(Ordering::Acquire);
                let total = desk.members.len().max(1);
                let caption = if desk.sending {
                    "写入并核对交付文件"
                } else {
                    "测光、试修与复测"
                };
                ui.label(format!("{caption} · {n} / {total}"));
                ui.add(egui::ProgressBar::new(n as f32 / total as f32).show_percentage());
                if ui.button("完成当前照片后停止").clicked() {
                    desk.cancel.store(true, Ordering::Release);
                }
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("delivery-window")
                .max_height((cap.y - 158.).max(300.))
                .show(ui, |ui| {
                    if desk.rows.is_empty() {
                        desk.setup(ui, self)
                    } else {
                        jump = desk.review_ui(ui)
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if !desk.rows.is_empty() {
                    let approved = desk.rows.iter().filter(|r| r.selected).count();
                    let changes = desk.rows.iter().filter(|r| r.selected && r.changed).count();
                    if ui
                        .add_enabled(
                            changes > 0 && !desk.applied,
                            egui::Button::new(format!("写回 {changes} 张调整")),
                        )
                        .on_hover_text("更新内存中的照片，可整组撤销。直接导出无需先写回。")
                        .clicked()
                    {
                        desk.result = self.apply_delivery(&mut desk).unwrap_or_else(|e| e);
                    }
                    if ui
                        .add_enabled(
                            approved > 0,
                            egui::Button::new(format!("交付 {approved} 张…")),
                        )
                        .on_hover_text("选择父目录，自动创建全新的交付文件夹")
                        .clicked()
                    {
                        if let Some(parent) = rfd::FileDialog::new()
                            .set_title("选择交付父目录")
                            .pick_folder()
                        {
                            if let Err(e) = desk.start_delivery(self, ctx, parent) {
                                desk.result = e
                            }
                        }
                    }
                }
                if !self.delivery_undo.is_empty() && !desk.busy() && ui.button("整组撤销").clicked()
                {
                    match self.undo_delivery() {
                        Ok(s) => {
                            desk.invalidate();
                            desk.result = s
                        }
                        Err(e) => desk.result = e,
                    }
                }
            });
            if !desk.result.is_empty() {
                ui.label(&desk.result);
            }
            if let Some(dir) = &desk.destination {
                ui.horizontal_wrapped(|ui| {
                    ui.weak(dir.display().to_string());
                    if ui.small_button("复制路径").clicked() {
                        ctx.copy_text(dir.to_string_lossy().into_owned());
                    }
                });
            }
        });
        if let Some(i) = jump
            .and_then(|i| desk.specs.get(i))
            .and_then(|spec| self.photos.iter().position(|p| p.id == spec.photo_id))
        {
            self.switch_to(i, Some(self.current));
            keep = false;
        }
        if keep {
            self.delivery = Some(desk)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::app_with_two_photos;
    #[test]
    fn group_commit_is_undoable_and_never_discards_intervening_edits() {
        let mut app = app_with_two_photos();
        app.photos[0].params.sewn_c = 24.;
        app.open_delivery(0, false);
        let mut desk = app.delivery.take().unwrap();
        desk.policy.inherit_wb = true;
        desk.policy.match_exposure = false;
        let frames = desk.prepare(&app).unwrap();
        desk.rows =
            delivery::review(frames, &desk.policy, &AtomicBool::new(false), |_| {}).unwrap();
        assert!(desk.rows[0].summary.standard);
        assert!(desk.rows[1].changed);
        desk.rows[1].selected = true;
        let old = app.photos[1].params.clone();
        app.apply_delivery(&mut desk).unwrap();
        assert_eq!(app.photos[1].params.sewn_c, 24.);
        assert_eq!(app.delivery_undo.len(), 1);
        app.undo_delivery().unwrap();
        assert_eq!(app.photos[1].params, old);
        assert!(app.apply_delivery(&mut desk).is_err());
        desk.specs[1] = app.photos[1].current_spec(app.working_px);
        app.apply_delivery(&mut desk).unwrap();
        app.photos[1].params.exposure_c = 23.;
        app.photos[1].mark_recipe_dirty();
        assert!(app.undo_delivery().is_err());
        assert_eq!(app.photos[1].params.exposure_c, 23.);
        assert!(app.photos[0].history.is_empty());
    }
}

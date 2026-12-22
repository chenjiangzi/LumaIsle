//! Photography workspace. Requests snapshot edits, never overwrite input
//! files and return through the normal loader after the worker completes.
mod guides;
use crate::{
    gui::{App, Photo, RailTab},
    preview::{PreviewFrame, RenderSpec},
};
use eframe::egui::{self, Vec2};
use lumacore::{
    io,
    lab::{self, Action, Request},
    project::Project,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver},
        Arc,
    },
    time::Duration,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Tab {
    #[default]
    Merge,
    Exchange,
    Proof,
    Print,
    Catalog,
    Library,
    Camera,
}
impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::Merge => "合成",
            Self::Exchange => "XMP",
            Self::Proof => "软打样",
            Self::Print => "排版",
            Self::Catalog => "目录",
            Self::Library => "筛选",
            Self::Camera => "联机",
        }
    }
}
enum Done {
    Photo(lab::Report, Action, Option<PreviewFrame>, RenderSpec),
    Catalog(lab::Catalog),
    Stored(PathBuf,usize),
    Camera(String, Option<String>),
}
struct Job {
    rx: Receiver<Result<Done, String>>,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicUsize>,
    total: usize,
    label: String,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
#[derive(Default)]
pub(crate) struct Workbench {
    pub open: bool,
    tab: Tab,
    merge: usize,
    guides: guides::Editor,
    settings: Request,
    job: Option<Job>,
    note: String,
    result: Option<PathBuf>,
    preview: Option<egui::TextureHandle>,
    current_only: bool,
    catalog_path: Option<PathBuf>,
    root: Option<PathBuf>,
    page: Option<lab::Catalog>,
    find: String,
    camera_ready: Option<String>,
    camera_capture: bool,
    custom_ev: String,
    use_ev: bool,
    page_size: usize,
}
impl Workbench {
    pub fn from_panel(&mut self, panel: Option<&str>) {
        self.page_size = 60;
        self.tab = match panel {
            Some("摄影工具" | "HDR" | "HDR 合成") => Tab::Merge,
            Some("全景") => {
                self.merge = 1;
                Tab::Merge
            }
            Some("HDR 全景") => {
                self.merge = 2;
                Tab::Merge
            }
            Some("软打样") => Tab::Proof,
            Some("打印" | "打印排版") => Tab::Print,
            Some("XMP" | "元数据") => Tab::Exchange,
            Some("联机拍摄") => Tab::Camera,
            Some("Lightroom 目录") => Tab::Catalog,
            Some("智能收藏" | "组合筛选") => Tab::Library,
            _ => return,
        };
        self.open = true;
    }
    fn start(
        &mut self,
        ctx: &egui::Context,
        label: &str,
        total: usize,
        run: impl FnOnce(&AtomicBool, &AtomicUsize) -> Result<Done, String> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        self.result = None;
        self.preview = None;
        self.note.clear();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicUsize::new(0));
        self.job = Some(Job {
            rx,
            cancel: cancel.clone(),
            progress: progress.clone(),
            total,
            label: label.to_owned(),
        });
        let ctx = ctx.clone();
        ctx.request_repaint();
        std::thread::spawn(move || {
            let result = run(&cancel, &progress);
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn scan(&mut self, ctx: &egui::Context, offset: usize) {
        let Some(p) = self.catalog_path.clone() else {
            return;
        };
        let root = self.root.clone();
        let limit = self.page_size.clamp(1, 200);
        self.page = None;
        self.start(ctx, "正在只读检查目录", 0, move |stop, _| {
            lab::catalog(&p, root.as_deref(), offset, limit, stop).map(Done::Catalog)
        });
    }
    fn catalog_ui(&mut self, ui: &mut egui::Ui) -> Option<Vec<Project>> {
        ui.strong("打开光屿目录或迁移 Lightroom Classic");
        ui.weak(
            "只读打开 .lrcat。保留可识别的元数据和常用显影标量，不复制原片，不执行目录内的脚本。",
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("选择目录文件…").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("光屿和 Lightroom 目录", &["lumalib","lrcat"])
                    .pick_file()
                {
                    self.catalog_path = Some(p);
                    self.root = None;
                    self.find.clear();
                    self.scan(ui.ctx(), 0);
                }
            }
            if ui.button("重新定位原片根目录…").clicked() {
                if let Some(root) = rfd::FileDialog::new().pick_folder() {
                    self.root = Some(root);
                    self.scan(ui.ctx(), 0);
                }
            }
            if self.root.is_some() && ui.small_button("恢复原位置").clicked() {
                self.root = None;
                self.scan(ui.ctx(), 0);
            }
        });
        if let Some(p) = &self.catalog_path {
            ui.label(egui::RichText::new(p.display().to_string()).small());
        }
        if let Some(p) = &self.root {
            ui.small(format!("从 {} 查找照片", p.display()));
        }
        let mut read_page = None;
        ui.horizontal_wrapped(|ui| {
            ui.label("每页");
            ui.add(egui::DragValue::new(&mut self.page_size).range(1..=200));
            if ui
                .add_enabled(self.catalog_path.is_some(), egui::Button::new("读取首页"))
                .clicked()
            {
                read_page = Some(0);
            }
        });
        let mut import = None;
        if let Some(p) = &self.page {
            ui.label(format!(
                "共 {} 条   本页 {} 条   找到 {} 张   缺失 {} 张   跳过 {} 条",
                p.total,
                p.page,
                p.projects.len(),
                p.missing,
                p.skipped
            ));
            if p.warnings > 0 {
                ui.weak(format!(
                    "有 {} 条记录包含无法完整转换的显影设置。",
                    p.warnings
                ));
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.find)
                    .desired_width(ui.available_width())
                    .hint_text("本页搜索文件名、关键词、收藏集"),
            );
            let query = self.find.to_lowercase();
            let matches: Vec<_> = p
                .projects
                .iter()
                .filter(|p| {
                    query.is_empty()
                        || p.source.to_string_lossy().to_lowercase().contains(&query)
                        || p.metadata
                            .keywords
                            .iter()
                            .chain(&p.metadata.collection)
                            .any(|s| s.to_lowercase().contains(&query))
                })
                .collect();
            egui::ScrollArea::vertical()
                .id_salt("catalog-rows")
                .max_height(205.)
                .show(ui, |ui| {
                    for item in &matches {
                        ui.horizontal(|ui| {
                            ui.label(format!("{} ★", item.rating));
                            ui.add_sized(
                                [190., 19.],
                                egui::Label::new(
                                    item.source
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy(),
                                )
                                .truncate(),
                            )
                            .on_hover_text(item.source.display().to_string());
                            if item.variant != 0 {
                                ui.small("虚拟副本");
                            }
                            ui.add(
                                egui::Label::new(
                                    item.metadata
                                        .collection
                                        .iter()
                                        .chain(&item.metadata.keywords)
                                        .take(5)
                                        .cloned()
                                        .collect::<Vec<_>>()
                                        .join(" · "),
                                )
                                .truncate(),
                            );
                        });
                    }
                });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(p.offset > 0, egui::Button::new("上一页"))
                    .clicked()
                {
                    read_page = Some(p.offset.saturating_sub(self.page_size));
                }
                ui.label(format!(
                    "第 {}–{} 条",
                    (p.offset + 1).min(p.total),
                    p.offset + p.page
                ));
                if ui
                    .add_enabled(p.offset + p.page < p.total, egui::Button::new("下一页"))
                    .clicked()
                {
                    read_page = Some(p.offset + p.page);
                }
                if ui
                    .add_enabled(
                        !matches.is_empty(),
                        egui::Button::new(format!("载入本页 {} 张", matches.len())),
                    )
                    .clicked()
                {
                    import = Some(matches.into_iter().cloned().collect());
                }
            });
        }
        if let Some(n) = read_page {
            self.scan(ui.ctx(), n);
        }
        import
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
fn photo_input(app: &App, p: &Photo) -> Result<lab::Input, String> {
    if p.raw_pending() {
        return Err(format!("请先完成 {} 的 RAW 显影", file_name(&p.path)));
    }
    Ok(lab::Input {
        path: p.path.clone(),
        options: app.assistant_options_snapshot(p),
    })
}
impl App {
    pub(crate) fn open_lr_catalog(&mut self, path: PathBuf) {
        self.lab.open = true;
        self.lab.tab = Tab::Catalog;
        if self.lab.job.is_some() {
            self.note("请等待摄影任务结束后再读取目录".into());
            return;
        }
        self.lab.page = None;
        self.lab.catalog_path = Some(path);
        self.lab.root = None;
        self.lab.find.clear();
        if let Some(ctx) = self.repaint_ctx.get() {
            self.lab.scan(ctx, 0);
        }
    }
    pub(crate) fn lab_tick(&mut self, ctx: &egui::Context) {
        let Some(job) = self.lab.job.take() else {
            return;
        };
        let event = match job.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                self.lab.job = Some(job);
                ctx.request_repaint_after(Duration::from_millis(120));
                return;
            }
            Err(_) => Err("摄影工具意外停止".into()),
        };
        self.lab.note = match event {
            Err(e) => format!("未完成 · {e}"),
            Ok(Done::Stored(path,n))=>{
                self.lab.result=Some(path.clone());
                format!("已保存 {n} 个编辑记录 · {}",file_name(&path))
            }
            Ok(Done::Catalog(page)) => {
                self.lab.page = Some(page);
                "读取完成。选择需要导入的照片。".into()
            }
            Ok(Done::Camera(s, ready)) => {
                self.lab.camera_ready = ready;
                s
            }
            Ok(Done::Photo(report, kind, preview, stamp)) => {
                let result = &report.result;
                if kind == Action::Perspective {
                    if !self
                        .photo()
                        .is_some_and(|p| p.current_spec(self.working_px) == stamp)
                    {
                        self.note("照片已变化，未写入旧的校正结果".into());
                        return;
                    }
                    let degrees = result["angle"].as_f64().unwrap_or(0.) as f32;
                    let vertical = result["vertical"].as_f64().unwrap_or(0.) as f32;
                    self.edit_current("自动水平与垂直校正", true, |p| {
                        p.crop.geometry[0] = 0.;
                        p.crop.geometry[1] = vertical;
                        p.crop.geometry[2] = degrees;
                    });
                    self.set_rail_tab(RailTab::Crop);
                    format!("已校正水平 {degrees:.2}°，垂直 {vertical:.1}。可手动调整或撤销。")
                } else {
                    self.lab.preview = preview.map(|img| {
                        ctx.load_texture(
                            "lab-result",
                            img.into_color_image(),
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    self.lab.result = report.output.clone();
                    let filename = report.output.as_deref().map(file_name).unwrap_or_default();
                    match kind {
                        Action::Proof => {
                            let gamut = result["gamut_pct"]
                                .as_f64()
                                .map(|v| format!("　色域外约 {v:.2}%"))
                                .unwrap_or_default();
                            format!(
                                "左侧原色，右侧打样 · {}{gamut}",
                                result["profile"].as_str().unwrap_or("")
                            )
                        }
                        Action::Print => {
                            format!("排版已保存 · {filename} · {} 页", result["pages"])
                        }
                        _ => {
                            if let Some(file) = report.output {
                                self.loader.submit(vec![file]);
                            }
                            format!(
                                "合成完成 · {filename} · {} × {}",
                                result["size"][0], result["size"][1]
                            )
                        }
                    }
                }
            }
        };
        self.note(self.lab.note.clone());
    }

    fn lab_launch(
        &mut self,
        ui: &mut egui::Ui,
        state: &mut Workbench,
        kind: Action,
    ) -> Result<(), String> {
        let current = self.photo().ok_or("请先打开照片")?;
        let stamp = current.current_spec(self.working_px);
        let inputs = if matches!(kind, Action::Proof | Action::Perspective)
            || (kind == Action::Print && (state.current_only || self.selected.is_empty()))
        {
            vec![photo_input(self, current)?]
        } else {
            self.photos
                .iter()
                .filter(|p| self.selected.contains(&p.id))
                .map(|p| photo_input(self, p))
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut inputs = inputs;
        if kind == Action::Perspective {
            inputs[0].options.crop.geometry = [0.; 3];
        }
        let mut req = state.settings.clone();
        req.kind = kind;
        if kind == Action::Hdr && state.use_ev {
            req.ev = state
                .custom_ev
                .split([',', '，'])
                .map(|s| s.trim().parse::<f32>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "每张填写一个 EV，以逗号隔开")?;
        }
        let count = inputs.len();
        let file = match kind {
            Action::Perspective => None,
            Action::Print => Some(
                rfd::FileDialog::new()
                    .add_filter("打印 PDF", &["pdf"])
                    .add_filter("单页 JPG", &["jpg"])
                    .set_file_name("光屿排版.pdf")
                    .save_file(),
            ),
            Action::Proof => Some(
                rfd::FileDialog::new()
                    .add_filter("打样对照 PNG", &["png"])
                    .set_file_name("打样对照.png")
                    .save_file(),
            ),
            _ => {
                let mut dialog = rfd::FileDialog::new()
                    .add_filter("16 位 TIFF", &["tiff", "tif"])
                    .add_filter("PNG", &["png"]);
                if kind == Action::Hdr {
                    dialog = dialog.add_filter("线性 Radiance HDR", &["hdr"]);
                }
                Some(
                    dialog
                        .set_file_name(match kind {
                            Action::Hdr => "曝光合成.tiff",
                            Action::Pano => "全景.tiff",
                            _ => "HDR全景.tiff",
                        })
                        .save_file(),
                )
            }
        };
        let dest = match file {
            Some(Some(p)) => Some(p),
            Some(None) => return Ok(()),
            None => None,
        };
        let ext = dest
            .as_deref()
            .and_then(Path::extension)
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        req.check(count, &ext)?;
        let label = match kind {
            Action::Proof => "软打样",
            Action::Print => "打印排版",
            Action::Perspective => "检测参照线",
            _ => "合成",
        };
        state.start(ui.ctx(), label, count, move |stop, stage| {
            let report = lab::run(inputs, dest.as_deref(), &req, stop, |i, _| {
                stage.store(i, Ordering::Relaxed)
            })?;
            let preview = report
                .output
                .as_deref()
                .filter(|_| kind == Action::Proof)
                .and_then(|p| io::load(p).ok())
                .map(|s| PreviewFrame::from_image_f(&s.working(1500)));
            Ok(Done::Photo(report, kind, preview, stamp))
        });
        Ok(())
    }

    pub(crate) fn photo_lab(&mut self, ctx: &egui::Context) {
        if !self.lab.open {
            return;
        }
        let mut state = std::mem::take(&mut self.lab);
        let mut open = true;
        let mut invoke = None;
        let busy = state.job.is_some();
        egui::Window::new("摄影工具").open(&mut open).resizable(true).collapsible(false)
            .default_width(638.).min_width(475.).anchor(egui::Align2::CENTER_CENTER,Vec2::ZERO)
            .show(ctx,|ui|{
            let tabs=[Tab::Merge,Tab::Exchange,Tab::Proof,Tab::Print,Tab::Catalog,Tab::Library,Tab::Camera];
            let mut active=tabs.iter().position(|&x|x==state.tab).unwrap_or(0);
            if crate::widgets::segmented_tabs(ui,&tabs.map(Tab::label),&mut active){
                state.tab=tabs[active];
                state.guides=Default::default();
            }
            ui.add_space(6.);
            let choice=self.photo().map(|p|file_name(&p.path)).unwrap_or_else(||"尚未打开照片".into());
            ui.add(egui::Label::new(format!("当前   {choice}      已选 {} 张",self.selected.len())).truncate());
            let n=self.selected.len();
            ui.add_space(4.);
            egui::ScrollArea::vertical().id_salt(("lab-scroll",state.tab as usize)).auto_shrink([false,true]).max_height((ctx.screen_rect().height()-235.).max(242.)).show(ui,|ui|{
                ui.add_enabled_ui(!busy,|ui|{
                    match state.tab{
                        Tab::Exchange=>self.sidecar_panel(ui),
                        Tab::Library=>self.library_panel(ui),
                        Tab::Camera=>self.capture_controls(ui,&mut state),
                        Tab::Catalog=>{
                            ui.strong("新建光屿目录");
                            ui.weak("保存当前照片、虚拟副本和编辑记录的索引。目录引用原片和滤镜，不内嵌像素。另存不会覆盖旧目录。");
                            let visible=self.visible_indices();
                            let mut scope=None;
                            ui.horizontal_wrapped(|ui|{
                                if ui.add_enabled(!visible.is_empty(),egui::Button::new(format!("保存可见 {} 张…",visible.len()))).clicked(){scope=Some(false);}
                                if ui.add_enabled(!self.selected.is_empty(),egui::Button::new(format!("保存已选 {} 张…",self.selected.len()))).clicked(){scope=Some(true);}
                            });
                            if let Some(chosen)=scope{
                                let subset:Vec<_>=if chosen{
                                    self.photos.iter().filter(|p|self.selected.contains(&p.id)).collect()
                                }else{visible.into_iter().map(|i|&self.photos[i]).collect()};
                                if subset.iter().any(|p| p.mem_source.is_some()||!p.path.is_file()||p.reference.is_some()){
                                    state.note="包含未保存的图像、找不到的原片或临时参考图，请先处理后再保存。".into();
                                }else if let Some(dest)=rfd::FileDialog::new().set_file_name("光屿目录.lumalib").add_filter("光屿目录",&["lumalib"]).save_file(){
                                    let records=subset.into_iter().map(|p|self.project_snapshot(p)).collect::<Vec<_>>();
                                    state.start(ui.ctx(),"整理目录",0,move|cancel,_|{
                                        lab::save_collection(&records,&dest,cancel).map(|name|Done::Stored(name,records.len()))
                                    });
                                }
                            }
                            ui.separator();
                            if let Some(records)=state.catalog_ui(ui){
                                self.loader.submit_catalog(records);
                                state.note="已加入后台导入队列".into();
                                self.show_filmstrip=true;
                            }
                        },
                        Tab::Merge=>{
                            ui.add_space(6.);
                            crate::widgets::segmented_tabs(ui,&["HDR 合成","全景拼接","HDR 全景"],&mut state.merge);
                            ui.add_space(5.);
                            ui.weak("在底部按住 Ctrl 或 Shift 多选。按导入顺序处理，使用每张照片当前的显影、裁切和精修。");
                            let m=state.merge;
                            let req=&mut state.settings;
                            if m!=1{
                                ui.horizontal_wrapped(|ui|{
                                    ui.checkbox(&mut req.align,"自动对齐");
                                    ui.add(egui::Slider::new(&mut req.deghost,0..=100).text("去鬼影"));
                                    ui.add(egui::Slider::new(&mut req.strength,0..=100).text("亮部压缩"));
                                });
                                if m==0{
                                    ui.checkbox(&mut state.use_ev,"手动指定相对 EV");
                                    if state.use_ev{ui.add(egui::TextEdit::singleline(&mut state.custom_ev).hint_text("-2, 0, 2"));}
                                    ui.weak("默认根据画面估算曝光。选择 .hdr 保存线性辐射数据；其他格式输出已映射的成片。");
                                }else{
                                    ui.add(egui::Slider::new(&mut req.bracket,2..=9).text("每个机位的曝光张数"));
                                    ui.small("先依次拍完每个机位的一组包围曝光，再移动到下一个机位。");
                                }
                            }
                            if m!=0{
                                ui.horizontal(|ui|{
                                    ui.label("投影");
                                    for(k,t)in[("plane","平面"),("cylinder","圆柱"),("sphere","球面")]{
                                        if ui.selectable_label(req.projection==k,t).clicked(){req.projection=k.into();}
                                    }
                                });
                                if req.projection!="plane"{ui.add(egui::Slider::new(&mut req.focal,0.35..=6.).text("焦距 / 画幅宽度"));}
                            }
                            ui.horizontal_wrapped(|ui|{
                                ui.checkbox(&mut req.crop,"自动裁切");
                                ui.label("处理长边");
                                for (k,l)in [(0,"原尺寸"),(4000,"4000"),(2400,"2400"),(1200,"1200")]{ui.selectable_value(&mut req.long_edge,k,l);}
                            });
                            egui::CollapsingHeader::new("核对照片顺序").show(ui,|ui|{
                                for (i,p)in self.photos.iter().filter(|p|self.selected.contains(&p.id)).enumerate(){
                                    ui.small(format!("{}   {}",i+1,file_name(&p.path)));
                                }
                            });
                            if ui.add_enabled(n>=2,egui::Button::new("合成并打开…")).clicked(){invoke=Some([Action::Hdr,Action::Pano,Action::HdrPano][m]);}
                            ui.separator();
                            ui.strong("单张透视");
                            egui::CollapsingHeader::new("引导式透视 · 拖动参照线").show(ui,|ui|{
                                match state.guides.draw(self,ui){
                                    Ok(Some(g))=>{
                                        self.edit_current("引导式透视校正",true,|p|p.crop.geometry=g);
                                        state.note=format!("水平透视 {:.1}，垂直透视 {:.1}，旋转 {:.2}°。可撤销。",g[0],g[1],g[2]);
                                    }
                                    Err(e)=>{ui.weak(e);}
                                    _=>{}
                                }
                            });
                            if ui.add_enabled(self.photo().is_some(),egui::Button::new("自动水平与垂直校正")).clicked(){invoke=Some(Action::Perspective);}
                            ui.weak("通过较长的建筑轮廓和水平线估计角度，可在裁切工具中复查。");
                        }
                        Tab::Proof=>{
                            let req=&mut state.settings;
                            ui.strong("模拟打印与纸张颜色");
                            if ui.button("选择打印配置…").clicked(){
                                if let Some(f)=rfd::FileDialog::new().add_filter("打印配置",&["icc","icm"]).pick_file(){req.icc=Some(f);}
                            }
                            if let Some(p)=&req.icc{ui.label(file_name(p));}
                            ui.horizontal_wrapped(|ui|{
                                ui.selectable_value(&mut req.relative,true,"相对色度");
                                ui.selectable_value(&mut req.relative,false,"感知");
                                ui.checkbox(&mut req.paper,"模拟纸白");ui.checkbox(&mut req.gamut,"标记色域外");
                            });
                            ui.weak("使用 sRGB 工作画面和所选目标 ICC 进行对照。粉色标记仅在打样图中出现，不修改照片和正常导出。");
                            if ui.add_enabled(req.icc.is_some()&&self.photo().is_some(),egui::Button::new("生成打样对照…")).clicked(){invoke=Some(Action::Proof);}
                            if let Some(tex)=&state.preview{
                                let size=tex.size_vec2();let scale=(ui.available_width()/size.x).min(330./size.y).min(1.);
                                ui.image((tex.id(),size*scale));
                            }
                        }
                        Tab::Print=>{
                            let req=&mut state.settings;
                            ui.strong("打印排版");
                            ui.horizontal_wrapped(|ui|{
                                for (v,n) in [("a4","A4"),("a3","A3"),("6inch","6 英寸"),("letter","Letter")]{
                                    if ui.selectable_label(req.sheet==v,n).clicked(){req.sheet=v.into();}
                                }
                                ui.checkbox(&mut req.landscape,"横向");
                            });
                            ui.horizontal_wrapped(|ui|{
                                ui.label("分辨率");
                                for v in [150,240,300]{ui.selectable_value(&mut req.dpi,v,format!("{v} dpi"));}
                            });
                            ui.horizontal_wrapped(|ui|{
                                ui.add(egui::DragValue::new(&mut req.rows).range(1..=10).suffix(" 行"));
                                ui.add(egui::DragValue::new(&mut req.columns).range(1..=8).suffix(" 列"));
                                ui.add(egui::DragValue::new(&mut req.margin).range(0..=35).suffix(" mm 页边距"));
                                ui.checkbox(&mut req.fill,"裁切铺满");ui.checkbox(&mut req.numbers,"编号");
                            });
                            ui.add(egui::Slider::new(&mut req.sharpen,0..=150).text("输出锐化"));
                            ui.checkbox(&mut state.current_only,"仅当前照片");
                            let items=if state.current_only||n==0{usize::from(self.photo().is_some())}else{n};
                            let pages=items.div_ceil(req.rows as usize*req.columns as usize);
                            ui.weak(format!("{items} 张 · 预计 {pages} 页。仅生成文件，不自动发往打印机。"));
                            if ui.add_enabled(items>0,egui::Button::new("保存 PDF 或单页 JPG…")).clicked(){invoke=Some(Action::Print);}
                        }
                    }
                });
            });
            if let Some(kind)=invoke{
                if let Err(e)=self.lab_launch(ui,&mut state,kind){state.note=e;}
            }
            if let Some(job)=&state.job{
                let i=job.progress.load(Ordering::Relaxed);
                ui.horizontal(|ui|{
                    ui.spinner();
                    if i<job.total{ui.label(format!("准备照片 {}/{}",i+1,job.total));}else{ui.label(&job.label);}
                    if ui.button("取消任务").clicked(){job.cancel.store(true,Ordering::Release);}
                });
            }
            if !state.note.is_empty(){ui.separator();ui.label(&state.note);}
            if let Some(path)=&state.result{ui.add(egui::Label::new(path.display().to_string()).truncate()).on_hover_text(path.display().to_string());}
        });
        if !open {state.guides=Default::default();state.camera_capture=false;state.camera_ready=None;}
        state.open = open;
        self.lab = state;
    }

    fn capture_controls(&mut self, ui: &mut egui::Ui, state: &mut Workbench) {
        ui.strong("联机拍摄");
        self.folder_watch.show(ui);
        ui.weak("在 LUMIX Tether 中将拍摄文件保存到上方的监看目录。新照片写入稳定后自动导入。");
        if ui.link("松下 LUMIX Tether 官方页面").clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab("https://av.jpn.support.panasonic.com/support/global/cs/soft/download/d_lumixtether.html"));
        }
        ui.separator();
        ui.strong("可选的 Lumix Remote 本机桥接");
        ui.weak("需要已启动的本机相机服务 127.0.0.1:8770。请先在桥接程序中选定相机并完成连接。");
        if ui.button("检查连接").clicked() {
            state.camera_ready = None;
            state.camera_capture = false;
            state.start(ui.ctx(), "检查本机相机服务", 0, |_, _| {
                let id = ready_id(&camera(false)?)?;
                Ok(Done::Camera(
                    "已连接本机相机服务，相机就绪".into(),
                    Some(id),
                ))
            });
        }
        if let Some(id) = state.camera_ready.clone() {
            ui.checkbox(&mut state.camera_capture, "确认已连接的相机可以拍摄");
            if ui
                .add_enabled(state.camera_capture, egui::Button::new("拍摄一张"))
                .clicked()
            {
                state.camera_capture = false;
                state.camera_ready = None;
                state.start(ui.ctx(), "等待相机拍摄", 0, move |_, _| {
                    trigger(&id, camera).map(|s| Done::Camera(s, None))
                });
            }
        }
        ui.weak("手动触发一次，失败不重试。相机传输或下载仍由联机程序负责。");
    }
}
fn ready_id(status: &serde_json::Value) -> Result<String, String> {
    if status["status"] != "ready"
        || status["readonly"] != false
        || [
            "powered_off",
            "wedged",
            "body_busy",
            "mid_operation",
            "recording",
        ]
        .iter()
        .any(|k| status[*k] == true)
    {
        return Err("相机未就绪、只读或正在操作，请在桥接端检查连接".into());
    }
    let id = status["camera_id"].as_str().ok_or("缺少相机标识")?;
    if id.len() > 256 {
        return Err("无效的相机标识".into());
    }
    Ok(id.to_owned())
}
fn trigger(
    id: &str,
    mut send: impl FnMut(bool) -> Result<serde_json::Value, String>,
) -> Result<String, String> {
    if ready_id(&send(false)?)? != id {
        return Err("活动相机已改变，请重新检查连接".into());
    }
    let result = send(true)?;
    if result["result"] != "ok" {
        return Err("相机未确认快门请求，未重试".into());
    }
    Ok(if result["count_changed"] == true {
        "相机已报告照片计数变化，请检查监看文件夹"
    } else {
        "相机已接受请求，尚未确认写卡，请在机身上核对"
    }
    .into())
}
fn camera(capture: bool) -> Result<serde_json::Value, String> {
    use std::io::{Read, Write};
    let mut socket = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], 8770)),
        Duration::from_secs(2),
    )
    .map_err(|_| "未连接到 Lumix Remote，可使用上方文件夹监看".to_string())?;
    socket
        .set_read_timeout(Some(Duration::from_secs(20)))
        .map_err(|e| e.to_string())?;
    let method = if capture {
        "POST /api/capture"
    } else {
        "GET /api/status"
    };
    write!(socket,"{method} HTTP/1.0\r\nHost: 127.0.0.1:8770\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").map_err(|e|e.to_string())?;
    let mut data = String::new();
    socket
        .take(256 * 1024)
        .read_to_string(&mut data)
        .map_err(|e| e.to_string())?;
    let (headers, json) = data.split_once("\r\n\r\n").ok_or("相机服务响应无效")?;
    if !headers.lines().next().is_some_and(|s| s.contains(" 200 ")) {
        return Err("相机服务未接受请求，请在桥接程序中核对状态".into());
    }
    let response: serde_json::Value =
        serde_json::from_str(json).map_err(|_| "相机状态不是有效 JSON")?;
    if response["ok"] == false
        || response["connected"] == false
        || response.get("error").is_some_and(|v| !v.is_null())
    {
        return Err("相机当前不可用。请检查桥接状态。".into());
    }
    Ok(response)
}

#[cfg(test)]
mod camera_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn camera_check_is_read_only_and_shutter_is_never_retried() {
        let ready = json!({"status":"ready","readonly":false,"camera_id":"A"});
        for wrong in [
            json!({}),
            json!({"status":"paused"}),
            json!({"camera_id":"B","status":"ready","readonly":false}),
            json!({"status":"ready","camera_id":"A","readonly":true}),
            json!({"status":"ready","camera_id":"A","readonly":false,"recording":true}),
        ] {
            assert!(trigger("A", |capture| {
                assert!(!capture);
                Ok(wrong.clone())
            })
            .is_err());
        }
        for (r, ok) in [
            (json!({"result":"ok","pending":true}), true),
            (json!({"result":"err"}), false),
            (json!({}), false),
        ] {
            let mut calls = vec![];
            let v = trigger("A", |capture| {
                calls.push(capture);
                Ok(if capture { r.clone() } else { ready.clone() })
            });
            assert_eq!(v.is_ok(), ok);
            assert_eq!(calls, [false, true]);
        }
    }
}

//! Local series review. Only checked rows with an unchanged source can apply.
use crate::{
    gui::App,
    preview::{PhotoId, RenderSpec},
};
use eframe::egui;
use lumacore::{
    batch::BatchOptions,
    image::ImageF,
    series::{Match, Proposal, Reading},
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc,
    },
    time::Duration,
};

type Input = (RenderSpec, String, Arc<ImageF>, BatchOptions, Option<f32>);
struct Row {
    spec: RenderSpec,
    label: String,
    reading: Result<Reading, String>,
    proposal: Proposal,
    selected: bool,
    scene: usize,
    camera_delta: Option<f32>,
}
pub(crate) struct Review {
    source: PhotoId,
    reference: Option<Reading>,
    targets: Vec<Row>,
    rx: Option<Receiver<Result<Row, String>>>,
    cancel: Arc<AtomicBool>,
    total: usize,
    light: bool,
    camera: bool,
    skin: bool,
    strength: u8,
    similar: bool,
    scope: usize,
    error: String,
}
impl Drop for Review {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Review {
    fn new(id: PhotoId, scope: usize) -> Self {
        Self {
            source: id,
            reference: None,
            targets: Vec::new(),
            rx: None,
            cancel: Default::default(),
            total: 0,
            light: true,
            camera: false,
            skin: false,
            strength: 75,
            similar: false,
            scope,
            error: String::new(),
        }
    }
    fn begin(&mut self, inputs: Vec<Input>, ctx: egui::Context) {
        if inputs.len() < 2 {
            self.error = "当前范围没有可比较的其他照片".into();
            return;
        }
        self.reference = None;
        self.targets.clear();
        self.error.clear();
        self.total = inputs.len();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let stop = self.cancel.clone();
        let skin = self.skin;
        let camera = self.camera && self.light;
        let standard_ev = inputs[0].4;
        let (light, strength) = (self.light, self.strength);
        std::thread::spawn(move || {
            let mut clusters: Vec<Reading> = Vec::new();
            let mut reference = None;
            for (position, (spec, label, base, options, ev)) in inputs.into_iter().enumerate() {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let mut reading = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    Reading::rendered(&base, &options, skin)
                }))
                .unwrap_or_else(|_| Err("画面处理失败".into()));
                let scene = if let Ok(r) = &reading {
                    let hit = clusters
                        .iter()
                        .enumerate()
                        .map(|(i, c)| (i, r.distance(c)))
                        .min_by(|a, b| a.1.total_cmp(&b.1));
                    if let Some((i, _)) = hit.filter(|(_, d)| *d < 0.28) {
                        i + 1
                    } else {
                        clusters.push(r.clone());
                        clusters.len()
                    }
                } else {
                    0
                };
                let mut proposal = Proposal::default();
                let camera_delta = standard_ev.zip(ev).map(|(s, t)| s - t);
                if position == 0 {
                    reference = reading.as_ref().ok().cloned();
                } else if let (Some(standard), Ok(from)) = (&reference, &reading) {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let trial = if camera {
                        from.camera_trial(standard, &base, &options, camera_delta, skin, strength)
                    } else {
                        from.trial(standard, &base, &options, light, skin, strength)
                    };
                    match trial {
                        Ok(p) => proposal = p,
                        Err(e) => reading = Err(e),
                    }
                }
                let selected = proposal.change.active() && scene == 1;
                if tx
                    .send(Ok(Row {
                        spec,
                        label,
                        reading,
                        proposal,
                        selected,
                        scene,
                        camera_delta,
                    }))
                    .is_err()
                {
                    return;
                }
                ctx.request_repaint();
            }
        });
    }
    fn poll(&mut self) {
        let Some(rx) = self.rx.take() else { return };
        loop {
            match rx.try_recv() {
                Ok(Ok(row)) => {
                    if row.spec.photo_id == self.source {
                        match &row.reading {
                            Ok(v) => self.reference = Some(v.clone()),
                            Err(e) => self.error = format!("标准照片分析失败，{e}"),
                        }
                    }
                    self.targets.push(row);
                }
                Ok(Err(e)) => self.error = e,
                Err(mpsc::TryRecvError::Empty) => {
                    self.rx = Some(rx);
                    break;
                }
                Err(_) => {
                    if self.targets.len() != self.total {
                        self.error = "测量未完成，请重新分析".into();
                    }
                    break;
                }
            }
        }
    }
}

impl App {
    pub(crate) fn open_series(&mut self, index: usize) {
        let Some(photo) = self.photos.get(index) else {
            return;
        };
        let same = photo.framepick.as_ref().is_some_and(|m| {
            self.photos
                .iter()
                .any(|p| p.id != photo.id && p.framepick.as_ref().is_some_and(|x| m.same_group(x)))
        });
        self.series = Some(Review::new(
            photo.id,
            if same {
                0
            } else if self.selected.iter().any(|&id| id != photo.id) {
                1
            } else {
                2
            },
        ));
    }

    fn series_inputs(&self, review: &Review) -> Result<Vec<Input>, String> {
        let src = self
            .photos
            .iter()
            .find(|p| p.id == review.source)
            .ok_or("标准照片已移除")?;
        let vis = self.visible_indices();
        let scope = |i: usize, p: &crate::gui::Photo| match review.scope {
            0 => src
                .framepick
                .as_ref()
                .is_some_and(|a| p.framepick.as_ref().is_some_and(|b| a.same_group(b))),
            1 => self.selected.contains(&p.id),
            _ => vis.contains(&i),
        };
        let mut data = vec![];
        for p in std::iter::once(src).chain(
            self.photos
                .iter()
                .enumerate()
                .filter_map(|(i, p)| (src.id != p.id && scope(i, p)).then_some(p)),
        ) {
            if p.raw_pending() {
                return Err("范围内有 RAW 尚未完成显影，请先查看该图".into());
            }
            let suffix = if p.variant == 0 {
                String::new()
            } else {
                format!(" V{}", p.variant)
            };
            let name = format!(
                "{}{suffix}",
                p.path.file_name().unwrap_or_default().to_string_lossy()
            );
            let options = self.assistant_options_snapshot(p);
            let ev = lumacore::series::effective_ev(&p.shooting(), &options, p.is_raw);
            if review.camera && review.light && p.id == src.id && ev.is_none() {
                return Err("标准照片缺少有效的光圈、快门或 ISO，请改用画面测光".into());
            }
            data.push((
                p.current_spec(self.working_px),
                name,
                p.base.clone(),
                options,
                ev,
            ));
        }
        Ok(data)
    }

    fn commit_series(&mut self, review: &Review) -> Result<usize, String> {
        let Some(_) = &review.reference else {
            return Err("先测量标准照片".into());
        };
        if review.rx.is_some() || review.targets.len() != review.total || !review.error.is_empty() {
            return Err("请先完成组照分析".into());
        }
        let mut plan = Vec::<(usize, Match)>::new();
        for r in &review.targets {
            let source = r.spec.photo_id == review.source;
            if !source && (!r.selected || review.similar && r.scene != 1) {
                continue;
            }
            let i = self
                .photos
                .iter()
                .position(|p| p.current_spec(self.working_px) == r.spec)
                .ok_or("照片已修改或移除，请重新测量整组")?;
            if source {
                continue;
            }
            let Some(_) = r.reading.as_ref().ok() else {
                continue;
            };
            let adjustment = r.proposal.change.clone();
            if adjustment.active() {
                plan.push((i, adjustment));
            }
        }
        if plan.is_empty() || review.strength == 0 {
            return Err("未选中需要校正的照片".into());
        }
        let mut count = 0;
        for (i, adjustment) in plan {
            let p = &mut self.photos[i];
            let before = p.snapshot("组照匹配");
            adjustment.apply(&mut p.params, review.strength as f32 * 0.01);
            if before.params != p.params {
                p.history.push(before);
                p.mark_recipe_dirty();
                count += 1;
            }
        }
        if count > 0 {
            self.mark_autosave_dirty();
        }
        Ok(count)
    }

    pub(crate) fn series_window(&mut self, ctx: &egui::Context) {
        let Some(mut review) = self.series.take() else {
            return;
        };
        review.poll();
        let mut open = true;
        let mut apply = false;
        let mut close = false;
        let busy = review.rx.is_some();
        if busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        egui::Window::new("组照匹配").collapsible(false).resizable(true).default_width(655.).open(&mut open)
            .show(ctx,|ui|{
            let src=self.photos.iter().find(|p|p.id==review.source);
            let has_list=src.and_then(|p|p.framepick.as_ref()).is_some_and(|m|m.group>0);
            if let Some(p)=src {
                ui.strong(format!("标准照片   {}",p.path.file_name().unwrap_or_default().to_string_lossy()));
            }
            ui.add_enabled_ui(!busy,|ui|{
                let old=(review.scope,review.skin,review.light,review.strength,review.camera);
                ui.horizontal_wrapped(|ui|{
                    if has_list{ui.selectable_value(&mut review.scope,0,"拾帧同组");}
                    ui.selectable_value(&mut review.scope,1,"已选照片");
                    ui.selectable_value(&mut review.scope,2,"全部可见");
                });
                ui.horizontal_wrapped(|ui|{
                    ui.checkbox(&mut review.light,"匹配曝光");
                    ui.checkbox(&mut review.skin,"匹配肤色");
                    ui.checkbox(&mut review.similar,"只看相似场景");
                    ui.add(egui::Slider::new(&mut review.strength,0..=100).text("力度"));
                });
                if review.light{
                    ui.horizontal_wrapped(|ui|{
                        ui.selectable_value(&mut review.camera,false,"画面测光");
                        ui.selectable_value(&mut review.camera,true,"匹配拍摄总曝光");
                    });
                    if review.camera{
                        ui.weak("根据光圈、快门、ISO 和已有曝光推算，每张最多约 1.6 EV。照片缺少拍摄参数时跳过曝光，仍可匹配肤色。");
                    }
                }
                if old!=(review.scope,review.skin,review.light,review.strength,review.camera){review.targets.clear();review.reference=None;review.error.clear();}
                if ui.add_enabled((review.skin||review.light)&&review.strength>0,egui::Button::new("分组、试修并复测")).clicked(){
                    match self.series_inputs(&review){
                        Ok(data)=>review.begin(data,ctx.clone()),
                        Err(e)=>review.error=e
                    }
                }
            });
            ui.weak("按画面分区的明暗、色调和反差分组，复测无改善或新增过曝会跳过，默认仅勾选相似场景。肤色以可见面部的中位数估算，合照请逐张复核。");
            if busy{ui.label(format!("本机测量中  {} / {}",review.targets.len(),review.total));}
            if !review.error.is_empty(){ui.colored_label(crate::theme::STATUS_ERR,&review.error);}
            if let Some(standard)=&review.reference{
                ui.separator();
                egui::ScrollArea::vertical().max_height((ctx.screen_rect().height()*0.43).min(450.)).show(ui,|ui|{
                    for row in review.targets.iter_mut().filter(|v|!review.similar || v.scene==1) {
                        if row.spec.photo_id==review.source{continue;}
                        ui.push_id(row.spec.photo_id.0,|ui|{
                            ui.horizontal(|ui|{
                                ui.add_enabled(row.proposal.change.active(),egui::Checkbox::new(&mut row.selected,format!("#{}",row.scene)));
                                ui.add_sized([150.,20.],egui::Label::new(&row.label).truncate()).on_hover_text(&row.label);
                                if review.light&&review.camera{
                                    ui.small(row.camera_delta.map_or_else(||"缺 EXIF".into(),|e|format!("{e:+.2} EV"))).on_hover_text("相对标准照的理论补偿，实际值会受滑杆上限、力度与复测结果限制");
                                }
                                match &row.reading {
                                    Ok(r)=>{
                                        let m=&row.proposal.change;
                                        let t=review.strength as f32*0.01;
                                        if let Some(after)=&row.proposal.measured{
                                            ui.label(format!("亮度 {:.0}→{:.0}%   曝光 {:+.1}",100.*r.light,100.*after.light,m.exposure*t));
                                        }else{ui.weak("建议保留");}
                                        if review.skin{
                                            if r.skin.is_some() && standard.skin.is_some(){
                                                ui.small(format!("肤温 {:+.1}  色调 {:+.1}",m.warmth*t,m.tint*t));
                                            }else{ui.weak("跳过肤色");}
                                        }
                                    }
                                    Err(e)=>{ui.colored_label(crate::theme::STATUS_ERR,"测量失败").on_hover_text(e);}
                                }
                            });
                        });
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui|{
                let count=review.targets.iter().filter(|r|r.spec.photo_id!=review.source && r.selected && (!review.similar||r.scene==1)).count();
                apply=ui.add_enabled(!busy && count>0 && review.reference.is_some() && review.strength>0 && (review.light||review.skin),
                    egui::Button::new(format!("应用到 {count} 张"))).clicked();
                close=ui.button("取消").clicked();
            });
        });
        if apply {
            match self.commit_series(&review) {
                Ok(n) => {
                    self.note(format!("已匹配 {n} 张照片，可分别撤销"));
                    close = true;
                }
                Err(e) => review.error = e,
            }
        }
        if open && !close {
            self.series = Some(review);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::app_with_two_photos;
    #[test]
    fn matching_applies_checked_rows_only_and_rejects_stale_batches() {
        let mut app = app_with_two_photos();
        let mut r = Review::new(app.photos[0].id, 2);
        let light =
            |v| Reading::from_image(&ImageF::from_vec(10, 10, vec![v; 300]), false).unwrap();
        r.reference = Some(light(0.5));
        r.total = 2;
        for (i, p) in app.photos.iter().enumerate() {
            r.targets.push(Row {
                spec: p.current_spec(app.working_px),
                label: String::new(),
                reading: Ok(light(if i == 0 { 0.5 } else { 0.3 })),
                selected: false,
                proposal: Proposal {
                    change: Match {
                        exposure: 32.,
                        ..Default::default()
                    },
                    measured: None,
                },
                scene: 1,
                camera_delta: None,
            });
        }
        assert!(app.commit_series(&r).is_err());
        r.targets[1].selected = true;
        app.photos[0].mark_recipe_dirty();
        assert!(app.commit_series(&r).is_err());
        assert_eq!(app.photos[1].params.exposure_c, 0.);
        r.targets[0].spec = app.photos[0].current_spec(app.working_px);
        assert_eq!(app.commit_series(&r), Ok(1));
        assert!(app.photos[1].params.exposure_c > 0.);
        assert_eq!(app.photos[0].params.exposure_c, 0.);
        app.current = 1;
        app.do_undo();
        assert_eq!(app.photos[1].params.exposure_c, 0.);
        drop(app);
    }

    #[test]
    #[ignore = "requires the packaged CPU models and a local path list of licensed photos"]
    fn series_offline_meter_and_recheck() {
        let path = std::env::var_os("LUMAISLE_QA_SERIES").unwrap();
        let paths: Vec<std::path::PathBuf> =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(paths.len() >= 3);
        let mut opts = BatchOptions::default();
        crate::runtime::ModelRegistry::global().apply_to(&mut opts);
        let mut count = 0;
        let mut skin = 0;
        for (i, path) in paths.iter().enumerate() {
            let source = lumacore::io::load(path).unwrap().working(1100);
            let standard = Reading::rendered(&source, &opts, true).unwrap();
            let mut trial = opts.clone();
            trial.params.exposure_c = if i % 2 == 0 { -18. } else { 16. };
            trial.params.sewn_c = if i % 3 == 0 { -11. } else { 12. };
            let before = Reading::rendered(&source, &trial, true).unwrap();
            let suggestion = before
                .trial(&standard, &source, &trial, true, true, 85)
                .unwrap();
            if let Some(after) = suggestion.measured {
                let before_gap = (before.light - standard.light).abs();
                let after_gap = (after.light - standard.light).abs();
                assert!(after_gap <= before_gap + 0.006);
                let c = suggestion.change;
                println!(
                    "case {i} gap {before_gap:.5} -> {after_gap:.5}, correction {} {} {}",
                    c.exposure, c.warmth, c.tint
                );
                if c.warmth != 0. || c.tint != 0. {
                    skin += 1;
                }
                count += 1;
                c.apply(&mut trial.params, 0.85);
                let back = Reading::rendered(&source, &trial, true).unwrap();
                assert!((after.light - back.light).abs() < 0.0001);
            }
        }
        println!("approved {count}/{} with skin {skin}", paths.len());
        assert!(count > paths.len() / 2 && skin > 0);
    }
}

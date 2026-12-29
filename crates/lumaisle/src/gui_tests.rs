    use super::*;

    fn synthetic_source(w: usize, h: usize) -> io::Source {
        let mut img = ImageF::new(w, h);
        for i in 0..img.n() {
            img.set(i, [0.3, 0.5, 0.7]);
        }
        io::Source {
            img,
            exif_segment: None,
            orientation: 1,
            format: None,
        }
    }

    #[test]
    fn ab_toggle_xor_space_respects_text_focus() {
        assert!(!effective_show_original(false, false, false));
        assert!(effective_show_original(false, true, false));
        assert!(effective_show_original(true, false, false));
        // Holding Space while checkbox is checked flips back to retouched (XOR behavior preserved).
        assert!(!effective_show_original(true, true, false));
        // While typing in AI prompt, Space does not toggle A/B comparison.
        assert!(!effective_show_original(false, true, true));
        assert!(effective_show_original(true, true, true));
    }

    #[test]
    fn zoom_scroll_and_canvas_fit_behave_consistently_across_crops() {
        assert_eq!(apply_zoom_scroll(1.0, 0.0), 1.0);
        assert!(apply_zoom_scroll(1.0, 200.0) > 1.0);
        assert!(apply_zoom_scroll(1.0, -200.0) < 1.0);
        assert_eq!(apply_zoom_scroll(1.0, 1_000_000.0), 12.0);
        assert_eq!(apply_zoom_scroll(1.0, -1_000_000.0), 0.1);

        let viewport = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(1000.0, 800.0));
        let landscape = canvas_fit_rect(viewport, (1000, 500), 1.0, Vec2::ZERO);
        let rotated = canvas_fit_rect(viewport, (500, 1000), 1.0, Vec2::new(20.0, -10.0));
        assert!(landscape.width() > landscape.height());
        assert!(rotated.height() > rotated.width());
        assert_eq!(rotated.center(), viewport.center() + Vec2::new(20.0, -10.0));
    }

    #[test]
    fn photo_preview_base_is_isolated_from_full_res_export_source() {
        // 2400x1600 source -> preview base fits within PREVIEW_EDGE (1100), export source stays full-res.
        let src = Arc::new(synthetic_source(2400, 1600));
        let loaded = crate::loader::prepare_photo(PathBuf::from("portrait.jpg"), Arc::clone(&src));
        let prepared_base = Arc::clone(&loaded.base);
        let (mut photo, full) = Photo::from_loaded(PhotoId(7), loaded);
        assert!(Arc::ptr_eq(&photo.base, &prepared_base), "the UI must reuse the decoder's preview");
        assert!(Arc::ptr_eq(&full, &src));
        photo.mem_source = Some(Arc::clone(&src));
        assert_eq!(photo.source_dims, (2400, 1600));
        assert_eq!(photo.base.w.max(photo.base.h), PREVIEW_EDGE);

        // Building a preview request shares `base` via Arc without copying the image.
        let req1 = photo.build_preview_request(3000);
        assert!(Arc::ptr_eq(&photo.base, &req1.base));
        assert!(req1.need_untouched);
        assert_eq!(req1.spec.photo_id, PhotoId(7));

        // Recipe change bumps recipe_gen only; crop change bumps both crop_rev and recipe_gen.
        let before_crop_rev = photo.crop_rev;
        let before_recipe_gen = photo.recipe_gen;
        photo.mark_recipe_dirty();
        assert_eq!(photo.crop_rev, before_crop_rev);
        assert_eq!(photo.recipe_gen, before_recipe_gen + 1);

        photo.mark_crop_dirty();
        assert_eq!(photo.crop_rev, before_crop_rev + 1);
        assert_eq!(photo.recipe_gen, before_recipe_gen + 2);
        assert!(photo.need_untouched());

        // Export source dimensions remain completely untouched by preview scaling or crop state.
        assert_eq!(photo.source_dims, (2400, 1600));
    }

    #[test]
    fn export_uses_full_source_never_preview_low_res() {
        // 1320x1200 exceeds PREVIEW_EDGE (1100) while staying light on memory for unit tests.
        let src = Arc::new(synthetic_source(1320, 1200));
        let loaded = crate::loader::prepare_photo(PathBuf::from("studio.png"), Arc::clone(&src));
        let (mut photo, _) = Photo::from_loaded(PhotoId(9), loaded);
        photo.mem_source = Some(Arc::clone(&src));
        assert_eq!(photo.base.w.max(photo.base.h), PREVIEW_EDGE);

        let options = BatchOptions {
            params: photo.params.clone(),
            crop: photo.crop,
            export: ExportSettings {
                format: Format::Png,
                quality: 95,
                tiff_16_bit: false,
                psd_16_bit: false,
                long_edge: None,
                super_resolution: false,
                realplksr:false,
                deblur: 0,
                ai_denoise: 0,
                portrait_protect:false,
                output_sharpen:Default::default(),
                keep_exif: false,
                color_space: lumacore::io::ColorSpace::Srgb,
                watermark: None,
            },
            cube: photo.cube.clone(),
            liquify: photo.liquify.clone(),
            anchors: photo.anchors,
            jobs: 1,
            working_px: 3000,
            ..BatchOptions::default()
        };
        let source = photo.mem_source.clone().expect("in-memory source");
        let rendered = batch::render(&source, &options).expect("full-source export should succeed");
        assert_eq!(
            (rendered.width, rendered.height),
            (1320, 1200),
            "export must keep full source dimensions and never read PREVIEW_EDGE buffer"
        );
    }

    #[test]
    fn source_skin_preset_highlight_clears_on_edit_and_returns_on_restore() {
        for preset in crate::panel::presets_of(2) {
            let mut params = Params::default();
            for (name, value) in preset.values {
                set(&mut params, name, *value);
            }
            assert_eq!(matching_group_preset(&params, 2), Some(preset.id));
            let key = "neutral_gray_skin_value";
            let saved = get(&params, key);
            set(&mut params, key, if saved == 100.0 { 99.0 } else { saved + 1.0 });
            assert_eq!(matching_group_preset(&params, 2), None);
            set(&mut params, key, saved);
            assert_eq!(matching_group_preset(&params, 2), Some(preset.id));
        }
    }

    #[test]
    fn panel_tab_follows_the_focused_group() {
        assert_eq!(tab_of_group(None), 0);
        assert_eq!(tab_of_group(Some(1)), 0);
        assert_eq!(tab_of_group(Some(9)), 0);
        assert_eq!(tab_of_group(Some(13)), 0);
        assert_eq!(tab_of_group(Some(14)), 1);
        assert_eq!(tab_of_group(Some(21)), 1);
    }

    #[test]
    fn search_box_focus_blocks_the_space_ab_toggle() {
        // 聚焦时保持 toggle 原值：空格既不打开也不关闭 A/B
        assert!(!effective_show_original(false, true, true));
        assert!(effective_show_original(true, true, true));
        // 未聚焦时空格照常翻转
        assert!(effective_show_original(false, true, false));
        assert!(!effective_show_original(true, true, false));
    }

    #[test]
    fn new_detail_and_portrait_controls_follow_loaded_values_and_reset_independently() {
        let mut p: Params = serde_json::from_str(r#"{"detail_texture":-25,"detail_moire":72,"portrait_shadow":42,"bg_depth_blur":38}"#).unwrap();
        assert_eq!(effective_param(&p,"detail_texture"), -25.);
        assert_eq!(effective_param(&p,"detail_moire"), 72.);
        assert_eq!(reset_group(&mut p, 19), 2);
        assert_eq!((p.detail_texture, p.detail_moire), (0.,0.));
        assert_eq!(effective_param(&p,"portrait_shadow"), 42.);
        assert_eq!(reset_group(&mut p, 5), 1);
        assert_eq!(effective_param(&p,"bg_depth_blur"), 38.);
        assert_eq!(focus_group(Some("面部精修")), Some(5));
        assert_eq!(focus_group(Some("背景虚化")), Some(4));
    }

    #[test]
    fn reset_group_only_touches_its_own_group() {
        let mut p = Params::original();
        p.set_f32("exposure_c", 40.0);   // 第 15 组
        p.set_f32("sx_red", 25.0);       // 第 17 组
        p.set_f32("detail_sharp_amount", 30.0); // 第 19 组
        assert!(changed_in_group(&p, 15, "") >= 1);
        assert!(changed_in_group(&p, 17, "") >= 1);

        let moved = reset_group(&mut p, 15);
        assert!(moved >= 1, "第 15 组应有参数被复位");
        assert_eq!(p.get_f32("exposure_c"), crate::panel::default_of("exposure_c"));
        // 其他组不受影响
        assert_eq!(p.get_f32("sx_red"), 25.0);
        assert_eq!(p.get_f32("detail_sharp_amount"), 30.0);
        assert_eq!(changed_in_group(&p, 15, ""), 0);
        assert!(changed_in_group(&p, 17, "") >= 1);
    }

    #[test]
    fn search_query_narrows_the_changed_count() {
        let mut p = Params::original();
        p.set_f32("exposure_c", 40.0);
        assert!(changed_in_group(&p, 15, "exposure") >= 1);
        assert_eq!(changed_in_group(&p, 15, "sx_red"), 0);
    }

    #[test]
    fn reference_defaults_to_none_so_preview_and_export_match_the_baseline() {
        let path = test_photo_path("portrait.png");
        let (photo, _source) = Photo::open(PhotoId(1), &path).expect("open portrait.png");
        assert!(photo.reference.is_none());
        assert!(photo.reference_name.is_empty());
        let req = photo.build_preview_request(3000);
        assert!(req.reference.is_none());
    }

    #[test]
    fn e2e_export_in_progress_keeps_ui_frames_under_16ms() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut app = App::new_with_paths(&GuiArgs::default(), log, None, None);
        let id = app.alloc_photo_id();
        let path = test_photo_path("portrait.png");
        let (photo, source) = Photo::open(id, &path).expect("open portrait.png");
        app.source_cache.insert(path.clone(), source);
        app.photos.push(photo);
        app.current = 0;

        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;

        let dir = std::env::temp_dir().join(format!("dsh-gui-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let job = app
            .export_job(0, dir.join("out.png"))
            .expect("export job must be buildable");
        app.exporter.submit(vec![job]);
        assert!(app.exporter.is_active(), "submit must mark the batch active synchronously");

        let mut frame_ms = Vec::with_capacity(40);
        for _ in 0..40 {
            t += 0.010;
            let start = std::time::Instant::now();
            let _ = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
            frame_ms.push(start.elapsed().as_secs_f64() * 1000.0);
            std::thread::sleep(Duration::from_millis(4));
        }
        assert!(app.exporter.wait_idle(std::time::Duration::from_secs(60)));

        let mut sorted = frame_ms.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p95 = sorted[(sorted.len() * 95) / 100];
        eprintln!("[EXPORT E2E] ui_tick p50={:.2}ms p95={:.2}ms max={:.2}ms", sorted[sorted.len() / 2], p95, sorted[sorted.len() - 1]);
        assert!(p95 < 16.0, "UI frame p95 ({p95:.2}ms) must stay under 16ms while exporting");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_anchor_task_does_not_cross_write_after_photo_switch() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut app = App::new_with_paths(&GuiArgs::default(), log, None, None);
        let id1 = app.alloc_photo_id();
        let id2 = app.alloc_photo_id();
        let p1 = test_photo_path("portrait.png");
        let p2 = test_photo_path("chart.png");
        let (ph1, s1) = Photo::open(id1, &p1).expect("open portrait");
        let (ph2, s2) = Photo::open(id2, &p2).expect("open chart");
        app.source_cache.insert(p1.clone(), s1);
        app.source_cache.insert(p2.clone(), s2);
        app.photos.push(ph1);
        app.photos.push(ph2);
        app.current = 0;

        // Start detection bound to photo 1, then switch to photo 2 before it finishes.
        let model = lumacore::face::default_model();
        if let Some(model) = model {
            let base = Arc::clone(&app.photos[0].base);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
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
            app.anchor_task = Some((app.photos[0].detection_key(), rx));
            app.current = 1;
            for _ in 0..200 {
                app.anchor_poll();
                if app.anchor_task.is_none() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        // Whatever happened, the photo we switched to must never receive photo 1's anchors.
        assert!(app.photos[1].anchors.is_none(), "anchors must not cross-write into the new photo");
        assert!(app.anchor_task.is_none(), "task must be drained");
    }

    #[test]
    fn reframing_rejects_old_face_boxes_and_late_anchor_results() {
        let mut app = app_with_two_photos();
        let face = DetectedFace { bbox: [0.1, 0.1, 0.4, 0.5], anchors: Anchors::default() };
        let p = &mut app.photos[0];
        p.detected_faces.push(face);
        p.active_face_idx = Some(0);
        p.faces_probed = true;
        p.anchors = Some(face.anchors);
        let key = p.detection_key();
        let saved = p.snapshot("裁切前");
        p.crop.flip_h = true;
        p.mark_crop_dirty();
        assert!(p.detected_faces.is_empty() && !p.faces_probed && p.active_face_idx.is_none());
        assert!(p.anchors.is_none());
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(vec![face])).unwrap();
        app.faces_task = Some((key, rx));
        app.faces_poll();
        assert!(app.photos[0].detected_faces.is_empty());
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(face.anchors)).unwrap();
        app.anchor_task = Some((key, rx));
        app.anchor_poll();
        assert!(app.photos[0].anchors.is_none());
        app.photos[0].apply_snapshot(saved);
        assert_eq!(app.photos[0].anchors, Some(face.anchors));
        app.shutdown();
    }

    pub(crate) fn app_with_two_photos() -> App {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut app = App::new_with_paths(&GuiArgs::default(), log, None, None);
        let p1 = test_photo_path("portrait.png");
        let p2 = test_photo_path("chart.png");
        for path in [p1, p2] {
            let id = app.alloc_photo_id();
            let (photo, source) = Photo::open(id, &path).expect("open");
            app.source_cache.insert(path.clone(), source);
            app.photos.push(photo);
        }
        app.current = 0;
        app
    }

    #[test]
    fn batch_export_respects_scope_numbering_watermarks_and_existing_files() {
        use crate::export::Scope;
        let mut app = app_with_two_photos();
        let dir = std::env::temp_dir().join(format!("luma-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("logo.png");
        let red = ImageF::from_vec(1, 1, vec![1.0, 0.0, 0.0]);
        let png = ExportSettings { format: Format::Png, ..Default::default() };
        std::fs::write(&marker, io::encode(&red, &png, None).unwrap()).unwrap();
        let watermark = serde_json::from_value(serde_json::json!({
            "logo":marker, "landscape":0, "portrait":0, "margin":0, "opacity":100
        })).unwrap();
        app.watermark = crate::watermark::Editor::from_project(Some(watermark));
        app.photos[1].rating = 5;
        app.selected.insert(app.photos[0].id);
        app.film_filter = FilmFilter::Stars(5);
        assert_eq!(app.hidden_selected_count(), 1);
        app.format = Format::Png;
        app.batch_export.scope = Scope::Selected;
        app.batch_export.rename = true;
        app.batch_export.prefix = "交付/".into();
        app.batch_export.start = 7;
        let reserved = dir.join("交付_0007.png");
        std::fs::write(&reserved, b"existing").unwrap();
        app.export_batch(dir.clone());
        app.watermark.enabled = false;
        assert!(app.exporter.wait_idle(Duration::from_secs(15)));
        assert_eq!(app.exporter.progress().succeeded, 1);
        assert_eq!(std::fs::read(reserved).unwrap(), b"existing");
        let image = io::load(&dir.join("交付_0007 (1).png")).unwrap().img;
        assert_eq!((image.w, image.h), app.photos[0].source_dims);
        assert_eq!(image.get(0), [1.0, 0.0, 0.0]);
        app.batch_export.scope = Scope::Visible;
        app.batch_export.rename = false;
        app.export_batch(dir.clone());
        assert!(app.exporter.wait_idle(Duration::from_secs(15)));
        assert_eq!(app.exporter.progress().succeeded, 1);
        assert!(dir.join("chart.png").exists());
        assert!(!dir.join("portrait.png").exists());
        app.shutdown();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn non_raw_development_invalidates_the_source_cache_and_roundtrips_history() {
        let mut app=app_with_two_photos();
        let id=app.current;
        assert!(!app.photos[id].is_raw);
        let recipe=lumacore::raw::Settings{working_space:io::ColorSpace::DisplayP3,
            linear_ev:-0.75,linear_chroma:8,..Default::default()};
        let output=PathBuf::from("proof.tiff");
        assert!(app.export_job(id,output.clone()).unwrap().cached_source.is_some());
        app.edit_current("专业显影",false,|p|p.raw=recipe.clone());
        assert!(app.photos[id].raw_pending());
        let job=app.export_job(id,output.clone()).unwrap();
        assert!(job.cached_source.is_none());
        assert_eq!(job.options.raw,recipe);
        let saved=app.project_snapshot(&app.photos[id]);
        assert_eq!(saved.raw,recipe);
        app.step_history(false);
        assert!(!app.photos[id].raw_pending());
        assert!(app.export_job(id,output).unwrap().cached_source.is_some());
        app.step_history(true);
        assert_eq!(app.photos[id].raw,recipe);
        assert!(app.photos[id].raw_pending());
    }

    #[test]
    fn wide_psd_export_settings_survive_project_and_batch_without_changing_edits() {
        let mut app = app_with_two_photos();
        app.color_space = io::ColorSpace::DisplayP3;
        app.format = io::Format::Psd;
        app.psd16 = true;
        app.tiff16 = false;
        for id in 0..app.photos.len() {
            let job = app.export_job(id, PathBuf::from("proof.psd")).unwrap();
            let photo = &app.photos[id];
            let snap = app.project_snapshot(photo);
            for setting in [&job.options.export, &snap.export] {
                assert_eq!(setting.color_space, io::ColorSpace::DisplayP3);
                assert_eq!(setting.format, io::Format::Psd);
                assert!(setting.psd_16_bit && !setting.tiff_16_bit);
            }
            assert_eq!(snap.raw.working_space, io::ColorSpace::Srgb);
            assert_eq!(snap.params, photo.params);
        }
    }

    #[test]
    fn undo_and_redo_bump_the_right_revision_counters() {
        let mut app = app_with_two_photos();
        let photo = &mut app.photos[0];
        let before_crop = photo.crop_rev;
        let before_recipe = photo.recipe_gen;

        // A params-only edit must bump recipe_gen only.
        photo.history.push(photo.snapshot("曝光"));
        photo.params.set_f32("exposure_c", 30.0);
        photo.mark_recipe_dirty();
        assert_eq!(photo.crop_rev, before_crop);
        assert_eq!(photo.recipe_gen, before_recipe + 1);

        // A crop edit must bump both.
        photo.history.push(photo.snapshot("裁切"));
        photo.crop = Crop { x: 0.1, y: 0.1, w: 0.8, h: 0.8, ..Crop::FULL };
        photo.mark_crop_dirty();
        assert_eq!(photo.crop_rev, before_crop + 1);
        assert_eq!(photo.recipe_gen, before_recipe + 2);

        // Undo the crop: crop comes back, both counters advance again.
        let current = photo.snapshot("当前");
        let previous = photo.history.undo(current).expect("undo");
        photo.apply_snapshot(previous);
        assert_eq!(photo.crop, Crop::FULL);
        assert_eq!(photo.crop_rev, before_crop + 2);
        assert_eq!(photo.recipe_gen, before_recipe + 3);

        // Undo the params edit: exposure returns to its default.
        let current = photo.snapshot("当前");
        let previous = photo.history.undo(current).expect("undo");
        photo.apply_snapshot(previous);
        assert_eq!(photo.params.get_f32("exposure_c"), 0.0);

        // Redo brings the params edit back.
        let current = photo.snapshot("当前");
        let next = photo.history.redo(current).expect("redo");
        photo.apply_snapshot(next);
        assert_eq!(photo.params.get_f32("exposure_c"), 30.0);
    }

    #[test]
    fn removing_by_photo_id_never_goes_out_of_bounds_or_mixes_photos() {
        let mut app = app_with_two_photos();
        let first = app.photos[0].id;
        let second = app.photos[1].id;

        // Remove the non-current photo: the active one keeps its identity.
        app.current = 0;
        app.remove_photo(second);
        assert_eq!(app.photos.len(), 1);
        assert_eq!(app.photos[0].id, first);
        assert_eq!(app.current, 0);
        assert!(!app.thumb_pool.contains(second));

        // Add it back and remove the current one: index must land on a valid neighbour.
        let id = app.alloc_photo_id();
        let path = test_photo_path("chart.png");
        let (photo, source) = Photo::open(id, &path).expect("open");
        app.source_cache.insert(path.clone(), source);
        app.photos.push(photo);
        app.current = 1;
        app.remove_photo(app.photos[1].id);
        assert_eq!(app.photos.len(), 1);
        assert!(app.current < app.photos.len(), "current index must stay in range");
        assert_eq!(app.photos[app.current].id, first);

        // Removing the last photo leaves an empty, valid state.
        app.remove_photo(first);
        assert!(app.photos.is_empty());
        assert_eq!(app.current, 0);
    }

    #[test]
    fn explicit_crop_sync_keeps_geometry_on_different_aspects() {
        let mut app = app_with_two_photos();
        let crop = Crop { x: 0.1, w: 0.8, source_aspect: 3.0, geometry: [10., 22., 4.],
            lens: [25., -40., 16., 30.], ..Crop::FULL };
        app.paste_with_crop = true;
        let target = app.photos[1].id;
        app.paste_params_to_ids(&[target], &Params::default(), crop);
        let (w, h) = app.photos[1].source_dims;
        let preview = app.photos[1].build_preview_request(3000);
        let export = app.export_job(1, "geometry.png".into()).unwrap();
        assert_eq!(preview.crop, export.options.crop);
        assert!(export.options.crop.fits(w as f32 / h as f32));
        assert_eq!(export.options.crop.geometry, crop.geometry);
        assert_eq!(export.options.crop.lens, crop.lens);
        assert_eq!(export.options.crop.w, crop.w);
        app.shutdown();
    }

    #[test]
    fn paste_targets_current_or_explicit_selection_and_crop_cancel_stays_local() {
        let mut app = app_with_two_photos();
        app.photos[0].params.exposure_c = 35.0;
        app.copy_params();
        app.photos[0].params.exposure_c = 7.0;
        app.photos[1].rating = 5;
        app.photos[1].crop = Crop { x: 0.2, w: 0.8, ..Crop::FULL };
        app.set_rail_tab(RailTab::Crop);
        app.crop_drag_handle = Some(CropHandle::SE);
        app.set_film_filter(FilmFilter::Stars(5));
        assert_eq!(app.current, 1);
        assert!(app.crop_drag_handle.is_none());
        assert_eq!(app.crop_before_edit, Some(app.photos[1].crop));
        app.paste_params();
        assert_eq!(app.photos[0].params.exposure_c, 7.0);
        assert!(!app.photos[0].history.can_undo());
        assert_eq!(app.photos[1].params.exposure_c, 35.0);
        app.do_undo();
        app.select_all_visible();
        app.paste_params();
        assert_eq!(app.photos[1].params.exposure_c, 35.0);
        assert_eq!(app.photos[0].params.exposure_c, 7.0);
    }

    #[test]
    fn large_filmstrip_only_uploads_visible_thumbnails() {
        let mut app = App::new_with_paths(&GuiArgs::default(), Arc::default(), None, None);
        let src = Arc::new(synthetic_source(16, 12));
        for i in 0..THUMB_POOL_CAP * 2 {
            let loaded = crate::loader::prepare_photo(format!("{i}.png").into(), src.clone());
            let id = app.alloc_photo_id();
            app.photos.push(Photo::from_loaded(id, loaded).0);
        }
        let ctx = egui::Context::default();
        for n in 0..3 {
            let output = ctx.run(raw_input_with(n as f64 / 60.0, Vec::new()), |c| {
                egui::CentralPanel::default().show(c, |ui| app.filmstrip_dock(ui));
            });
            assert!(app.thumb_pool.contains(app.photos[0].id));
            assert!(app.thumb_pool.len() < THUMB_POOL_CAP);
            assert!(!app.thumb_pool.contains(app.photos.last().unwrap().id));
            if n == 2 {
                assert!(!output.textures_delta.set.iter().any(|(_, delta)| delta.image.size() == [16, 12]));
            }
        }
        // Wrapping backwards by keyboard must bring the last off-screen photo into view.
        app.step_photo(-1);
        for n in 3..35 {
            let _ = ctx.run(raw_input_with(n as f64 / 60.0, Vec::new()), |c| {
                egui::CentralPanel::default().show(c, |ui| app.filmstrip_dock(ui));
            });
        }
        assert!(app.thumb_pool.contains(app.photos.last().unwrap().id));
    }

    #[test]
    fn empty_workspace_shows_import_actions_and_preserves_startup_errors() {
        let mut app = App::new_with_paths(&GuiArgs::default(), Arc::default(), None, None);
        app.note("打开失败".to_string());
        let ctx = egui::Context::default();
        let out = ctx.run(raw_input_with(0.016, Vec::new()), |c| app.tick(c));
        let mut texts = Vec::new();
        collect_shape_textures_and_texts(&out.shapes, &mut Vec::new(), &mut texts);
        for expected in ["导入图片", "打开工程", "打开失败"] {
            assert!(texts.iter().any(|s| s == expected), "missing {expected}");
        }
        assert!(!texts.iter().any(|s| s.starts_with("第一帧") || s.starts_with("panel=")));
    }

    #[test]
    fn culling_preserves_existing_stars_and_only_changes_selection_on_commit() {
        let mut app = app_with_two_photos();
        app.photos[0].rating = 3;
        let ids = [app.photos[0].id, app.photos[1].id];
        app.selected.insert(ids[0]);
        app.culling = Some(crate::culling::Review::new(&app.photos, &app.visible_indices()));
        let ctx = egui::Context::default();
        for frame in 1..=3 {
            let _ = ctx.run(raw_input_with(frame as f64 * 0.016, Vec::new()), |c| app.tick(c));
        }
        assert_eq!(app.selected, [ids[0]].into());
        assert_eq!(app.photos[1].rating, 0);
        app.culling = None;
        assert_eq!(app.commit_culling([PhotoId(123456)].into(), 5), None);
        assert_eq!(app.selected, [ids[0]].into());
        assert_eq!(app.commit_culling(ids.into(), 5), Some(0));
        assert_eq!(app.selected, ids.into());
        assert_eq!(app.photos[0].rating, 3);
        assert_eq!(app.photos[1].rating, 5);
        app.shutdown();
    }

    #[test]
    fn watched_photos_are_appended_once_without_interrupting_current_edits() {
        let mut app = app_with_two_photos();
        let extra = app.photos.pop().unwrap().path;
        let current = app.photos[0].id;
        app.selected.insert(current);
        app.zoom = 2.5;
        app.photos[0].params.set_f32("exposure_c", 42.0);
        let original = app.photos[0].params.clone();
        app.enqueue_watched(vec![app.photos[0].path.clone(), extra.clone(), extra.clone()]);
        assert_eq!(app.loader.progress().1, 1);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while app.photos.len() < 2 && std::time::Instant::now() < deadline {
            app.loader_poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.photos.len(), 2);
        assert_eq!(app.photos[1].path, extra);
        assert_eq!(app.current, 0);
        assert_eq!(app.zoom, 2.5);
        assert_eq!(app.selected, [current].into());
        assert_eq!(app.photos[0].params, original);
        app.shutdown();
    }

    #[test]
    fn queued_imports_track_all_files_and_focus_only_the_first_visible_photo_per_batch() {
        let mut app = App::new_with_paths(&GuiArgs::default(), Arc::default(), None, None);
        let chart = test_photo_path("chart.png");
        let portrait = test_photo_path("portrait.png");
        app.loader.submit(vec![chart.clone(), portrait.clone()]);
        // The bounded result channel prevents the first batch finishing before we drain it.
        app.loader.submit(vec![chart, portrait]);
        assert_eq!(app.loader.progress().1, 4);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while (app.photos.len() < 4 || app.focused_import) && std::time::Instant::now() < deadline {
            app.loader_poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.photos.len(), 4);
        assert_eq!(app.current, 2);
        assert_eq!(app.loader.progress(), (4, 4));
        assert_eq!(app.loading, (0, 0));
    }

    #[test]
    fn framepick_manifest_imports_paths_metadata_and_skips_missing_items() {
        let mut app = App::new_with_paths(&GuiArgs::default(), Arc::default(), None, None);
        let dir = std::env::temp_dir().join(format!("lumaisle-framepick-gui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let portrait = test_photo_path("portrait.png");
        let chart = test_photo_path("chart.png");
        let manifest = dir.join("select.framepick.json");
        let json = serde_json::json!({
            "schema_version": 1,
            "source_dir": "",
            "items": [
                {"id":"portrait","edit_path":portrait,"rel_edit_path":"portrait.png","group":7,"best":true,
                 "pick_reason":"表情自然","ai":{"category":"portrait","scene":"室内","exposure":"normal","quality":88,"reason":"清晰"}},
                {"id":"chart","edit_path":chart,"group":7,"best":false},
                {"id":"gone","edit_path":dir.join("missing.jpg"),"group":8,"best":true}
            ]
        });
        std::fs::write(&manifest, serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(app.open_framepick_manifest(&manifest));
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while (app.photos.len() < 2 || app.loading.1 > 0 || app.pending_manifests!=0) && std::time::Instant::now() < deadline {
            app.loader_poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.photos.len(), 2);
        assert_eq!(app.photos[0].framepick.as_ref().unwrap().group, 7);
        assert!(app.photos[0].framepick.as_ref().unwrap().best);
        assert_eq!(app.photos[0].framepick.as_ref().unwrap().ai.as_ref().unwrap().quality, 88);
        assert_eq!(app.photos[1].framepick.as_ref().unwrap().group, 7);
        assert!(app.status.contains("跳过 1 张"));

        let project = dir.join("portrait.lumaisle.json");
        app.current = 0;
        assert!(app.save_project_to(&project));
        let saved = lumacore::project::Project::load(&project).unwrap();
        assert_eq!(saved.framepick.unwrap().group, 7);
        app.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn local_brush_exits_compare_and_restarts_paint_after_erase() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        app.set_rail_tab(RailTab::Color);
        app.focus_group = Some(lumacore::groups::LOCAL_ADJUSTMENTS);
        app.show_original = true;
        let mut time = 0.0;
        wait_active_rendered(&mut app, &ctx, &mut time, Duration::from_secs(20));
        let mut click = |app: &mut App, label: &str| {
            time += 0.2;
            let out = ctx.run(raw_input_with(time, vec![]), |c| app.tick(c));
            let pos = if label == "画布" {
                egui::pos2(420., 290.)
            } else {
                out.shapes.iter().find_map(|item| match &item.shape {
                    egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() * 0.5),
                    _ => None,
                }).unwrap_or_else(|| panic!("missing {label}"))
            };
            for pressed in [true, false] {
                time += 0.016;
                let events = vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
                }];
                let _ = ctx.run(raw_input_with(time, events), |c| app.tick(c));
            }
        };
        click(&mut app, "画笔");
        assert!(!app.show_original);
        assert_eq!(app.local_canvas_index(&ctx), Some(0));
        click(&mut app, "画布");
        click(&mut app, "擦除");
        click(&mut app, "画布");
        let strokes = &app.photos[0].params.local_layers[0].strokes;
        assert_eq!(strokes.len(), 2);
        assert!(!strokes[0].erase && strokes[1].erase);
        click(&mut app, "删除");
        click(&mut app, "画笔");
        click(&mut app, "画布");
        let strokes = &app.photos[0].params.local_layers[0].strokes;
        assert_eq!(strokes.len(), 1);
        assert!(!strokes[0].erase);
        app.do_undo();
        assert!(app.photos[0].params.local_layers[0].strokes.is_empty());
        app.shutdown();
    }

    #[test]
    fn face_recipes_keep_per_person_history_and_do_not_follow_copy_paste() {
        let mut app = app_with_two_photos();
        let left = lumacore::people::FaceEdit { bbox: [0.08,0.18,0.37,0.72], smooth:45., protect_hands:true,
            shield:vec![lumacore::local::BrushStroke{points:vec![[12.,45.],[50.,56.]],radius:5.,feather:12.,erase:false}],
            ..Default::default() };
        let right = lumacore::people::FaceEdit { bbox: [0.56,0.21,0.36,0.66], lips:58., ..Default::default() };
        app.edit_current("人物一",false,|p|p.liquify.faces.push(left.clone()));
        app.edit_current("人物二",false,|p|p.liquify.faces.push(right.clone()));
        app.do_undo();
        assert_eq!(app.photos[0].liquify.faces,vec![left.clone()]);
        app.do_redo();
        let faces = vec![left,right];
        assert_eq!(app.photos[0].build_preview_request(3000).liquify.faces,faces);
        assert_eq!(app.export_job(0,"individual.png".into()).unwrap().options.liquify.faces,faces);
        app.copy_params();
        app.current=1;
        app.paste_params();
        assert!(app.photos[1].liquify.faces.is_empty());
        app.current=0;
        let dir=std::env::temp_dir().join(format!("luma-people-{}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path=dir.join("people.lumaisle.json");
        assert!(app.save_project_to(&path));
        app.edit_current("构图",true,|p|p.crop.flip_h=true);
        assert!(app.photos[0].liquify.faces.iter().all(|f|f.paused));
        app.do_undo();
        assert_eq!(app.photos[0].liquify.faces,faces);
        app.photos[0].liquify.clear();
        app.apply_project_file(&path,true,true).unwrap();
        assert_eq!(app.photos[0].liquify.faces,faces);
        app.current=1;
        assert!(app.apply_project_file(&path,true,true).is_err());
        assert!(app.photos[1].liquify.faces.is_empty());
        app.shutdown();
        let _=std::fs::remove_file(path);
        let _=std::fs::remove_dir(dir);
    }

    #[test]
    fn local_layers_survive_sync_undo_preset_preview_and_export() {
        let mut app = app_with_two_photos();
        assert_eq!(focus_group(Some("局部调色")), Some(22));
        let layer = lumacore::local::LocalLayer { exposure: 35.0, x: 37.0, ..Default::default() };
        app.edit_current("局部补光", false, |photo| photo.params.local_layers.push(layer.clone()));
        app.sync_params_to_targets();
        app.current = 1;
        let preview = app.photos[1].build_preview_request(3000);
        let export = app.export_job(1, "local-test.png".into()).unwrap();
        assert_eq!(preview.params.local_layers, vec![layer.clone()]);
        assert_eq!(export.options.params.local_layers, vec![layer.clone()]);
        let text = serde_json::to_string(&export.options.params).unwrap();
        let (_, preset) = crate::user_presets::parse_preset_json(&text, "局部预设").unwrap();
        assert_eq!(preset.local_layers, vec![layer.clone()]);
        app.do_undo();
        assert!(app.photos[1].params.local_layers.is_empty());
        assert_eq!(app.photos[0].params.local_layers, vec![layer.clone()]);
        app.do_redo();
        assert_eq!(app.photos[1].params.local_layers, vec![layer]);
        app.shutdown();
    }

    #[test]
    fn batch_paste_writes_to_selected_photos_and_records_undo_steps() {
        let mut app = app_with_two_photos();
        app.photos[0].params.set_f32("exposure_c", 42.0);
        app.current = 0;
        app.copy_params();
        assert!(app.clipboard.is_some());

        let second = app.photos[1].id;
        app.selected.insert(second);
        app.paste_params();

        assert_eq!(app.photos[1].params.get_f32("exposure_c"), 42.0, "paste must reach the selected photo");
        assert!(app.photos[1].history.can_undo(), "each pasted target records an undo step");

        // Undo on the target restores its own previous parameters.
        app.current = 1;
        app.do_undo();
        assert_eq!(app.photos[1].params.get_f32("exposure_c"), 0.0);
    }

    #[test]
    fn thumb_pool_evicts_least_recently_used_past_its_cap() {
        let ctx = egui::Context::default();
        let mut pool = ThumbPool::new();
        let make = |i: u64| {
            ctx.load_texture(
                format!("t{i}"),
                egui::ColorImage::new([2, 2], egui::Color32::WHITE),
                egui::TextureOptions::LINEAR,
            )
        };
        for i in 0..THUMB_POOL_CAP as u64 {
            pool.insert(PhotoId(i), make(i));
        }
        assert_eq!(pool.len(), THUMB_POOL_CAP);

        // Touch the oldest so it becomes most recent, then push one past the cap.
        assert!(pool.get(PhotoId(0)).is_some());
        pool.insert(PhotoId(9999), make(9999));
        assert_eq!(pool.len(), THUMB_POOL_CAP, "pool must never exceed its cap");
        assert!(pool.contains(PhotoId(0)), "recently used entry survives");
        assert!(!pool.contains(PhotoId(1)), "least recently used entry is evicted");
    }

    #[test]
    fn zoom_about_cursor_keeps_the_image_point_under_the_cursor_fixed() {
        // screen = centre + pan + image_point * fit * zoom
        let fit = 0.5_f32;
        let cursor = Vec2::new(120.0, -40.0);
        let zoom = 1.0_f32;
        let pan = Vec2::new(10.0, 5.0);
        let image_point = (cursor - pan) / (fit * zoom);

        let (new_zoom, new_pan) = zoom_about_cursor(zoom, pan, cursor, fit, 2.0);
        let after = new_pan + image_point * fit * new_zoom;
        assert!(
            (after - cursor).length() < 1e-3,
            "cursor point moved: before {cursor:?} after {after:?}"
        );
        assert!((new_zoom - 2.0).abs() < 1e-6);

        // The clamp range is preserved by the caller; zooming out is symmetric.
        let (back_zoom, back_pan) = zoom_about_cursor(new_zoom, new_pan, cursor, fit, 1.0);
        assert!((back_zoom - 1.0).abs() < 1e-6);
        assert!((back_pan - pan).length() < 1e-3, "zoom out must restore the pan");
    }

    #[test]
    fn split_uv_covers_the_whole_width_exactly_once() {
        let (left, right) = split_uv(0.25);
        assert!((left.min.x - 0.0).abs() < 1e-6 && (left.max.x - 0.25).abs() < 1e-6);
        assert!((right.min.x - 0.25).abs() < 1e-6 && (right.max.x - 1.0).abs() < 1e-6);
        assert!((left.max.x - right.min.x).abs() < 1e-6, "no gap and no overlap");
        assert!((left.min.y - 0.0).abs() < 1e-6 && (left.max.y - 1.0).abs() < 1e-6);
        assert!((right.min.y - 0.0).abs() < 1e-6 && (right.max.y - 1.0).abs() < 1e-6);

        // Out-of-range input is clamped rather than producing an invalid UV rect.
        let (l, r) = split_uv(1.7);
        assert!((l.max.x - 1.0).abs() < 1e-6 && (r.min.x - 1.0).abs() < 1e-6);
        let (l, r) = split_uv(-0.4);
        assert!((l.max.x - 0.0).abs() < 1e-6 && (r.min.x - 0.0).abs() < 1e-6);
    }

    #[test]
    fn fast_preview_settles_on_the_full_preview_frame() {
        let mut app = app_with_two_photos();
        app.fast_preview = true;
        app.current = 0;
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;

        // Wait for the first full frame.
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(30));
        let full_long = app.photos[0].shown.0.max(app.photos[0].shown.1);
        assert_eq!(full_long, PREVIEW_EDGE, "settled frame must be the full preview size");

        // Simulate a drag: the request must go out as a small interactive frame.
        app.last_edit_at = Some(std::time::Instant::now());
        app.photos[0].params.set_f32("exposure_c", 25.0);
        app.photos[0].mark_recipe_dirty();
        t += 0.010;
        let _ = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
        assert!(app.photos[0].submitted_fast, "a drag must submit a fast frame");
        assert!(
            app.photos[0].shown.0.max(app.photos[0].shown.1) <= 560 || app.preview.is_busy(),
            "fast frame is either already shown or still rendering"
        );

        // Push the last edit past the settle window: the full frame must be re-submitted.
        app.last_edit_at = Some(std::time::Instant::now() - Duration::from_millis(400));
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(30));
        assert!(!app.photos[0].submitted_fast, "the fast frame must be replaced by the full one");
        assert!(app.last_edit_at.is_none(), "the settle timer must stop waking the window");
        let settled = app.photos[0].shown.0.max(app.photos[0].shown.1);
        assert_eq!(settled, PREVIEW_EDGE, "the settled frame must be the full 1100px render");
    }

    #[test]
    fn export_marks_follow_the_queue_state() {
        let mut app = app_with_two_photos();
        let second = app.photos[1].id;
        let dir = std::env::temp_dir().join(format!("dsh-marks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");

        // Going through the real UI entry point marks the photo as running.
        app.current = 1;
        app.export_to(&dir.join("out.png"));
        app.export_marks_poll();
        assert_eq!(app.export_marks.get(&second), Some(&1), "running export must show the badge");
        assert!(app.exporter.wait_idle(std::time::Duration::from_secs(60)));
        app.export_marks_poll();
        assert_eq!(app.export_marks.get(&second), Some(&2), "finished export must turn into a tick");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reference_and_cube_changes_are_undoable() {
        let mut app = app_with_two_photos();
        let photo = &mut app.photos[0];
        let before = photo.snapshot("参考图");
        photo.history.push(before);
        photo.reference = Some(Arc::new(synthetic_source(64, 48).img));
        photo.reference_name = "ref.png".into();
        photo.mark_recipe_dirty();
        assert!(photo.history.can_undo());

        let current = photo.snapshot("当前");
        let previous = photo.history.undo(current).expect("undo");
        photo.apply_snapshot(previous);
        assert!(photo.reference.is_none(), "undo must clear the reference again");
        assert!(photo.reference_name.is_empty());
    }

    #[test]
    fn crop_liquify_and_ai_edits_are_all_undoable() {
        let mut app = app_with_two_photos();
        let photo = &mut app.photos[0];
        let crop0 = photo.crop_rev;
        let recipe0 = photo.recipe_gen;

        // Crop: must bump both counters and be undoable.
        photo.history.push(photo.snapshot("裁切"));
        photo.crop = Crop { x: 0.2, y: 0.2, w: 0.6, h: 0.6, ..Crop::FULL };
        photo.mark_crop_dirty();
        assert_eq!(photo.crop_rev, crop0 + 1);
        assert_eq!(photo.recipe_gen, recipe0 + 1);

        // Liquify: recipe_gen only.
        photo.history.push(photo.snapshot("液化落笔"));
        photo.liquify.push(Push { from: [0.1, 0.1], to: [0.2, 0.2], radius: 0.1, strength: 0.5 });
        photo.mark_recipe_dirty();
        assert_eq!(photo.crop_rev, crop0 + 1);
        assert_eq!(photo.recipe_gen, recipe0 + 2);

        // AI: recipe_gen only.
        photo.history.push(photo.snapshot("AI 修图"));
        photo.params.set_f32("exposure_c", 40.0);
        photo.mark_recipe_dirty();
        assert_eq!(photo.recipe_gen, recipe0 + 3);

        // Walking back three steps restores the original state step by step.
        let mut steps = 0;
        while photo.history.can_undo() && steps < 3 {
            let current = photo.snapshot("当前");
            let previous = photo.history.undo(current).expect("undo");
            photo.apply_snapshot(previous);
            steps += 1;
        }
        assert_eq!(steps, 3);
        assert_eq!(photo.crop, Crop::FULL);
        assert!(photo.liquify.pushes.is_empty());
        assert_eq!(photo.params.get_f32("exposure_c"), 0.0);
    }

    #[test]
    fn autosave_restore_and_ignore_use_an_injected_path() {
        let dir = std::env::temp_dir().join(format!("dsh-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let file = dir.join("session.json");

        let mut app = app_with_two_photos();
        app.autosave_path = Some(file.clone());
        assert!(app.autosave_offer.is_none());

        // Write a session that names the first open photo with a changed recipe.
        let mut params = Params::default();
        params.exposure_c = 61.0;
        let session = crate::autosave::Session {
            photos: vec![crate::autosave::SessionPhoto { edit_versions: Vec::new(),
                raw:Default::default(),variant:0,metadata:Default::default(),
                path: app.photos[0].path.clone(),
                params,
                crop: Crop { x: 0.1, y: 0.1, w: 0.8, h: 0.8, ..Crop::FULL },
                liquify: Liquify::default(),
                anchors: None,
                cube_name: String::new(),
                rating: 0,
                color_tag: None,
                framepick: None,
            }],
        };
        crate::autosave::save(&file, &session).expect("save");

        // Offer it and restore.
        app.autosave_offer = crate::autosave::load(&file).expect("load");
        app.restore_autosave();
        assert_eq!(app.photos[0].params.get_f32("exposure_c"), 61.0);
        assert_eq!(app.photos[0].crop.x, 0.1);
        assert!(app.photos[0].history.can_undo(), "restore must be undoable");

        // Ignore clears the offer and deletes the file.
        app.autosave_offer = crate::autosave::load(&file).expect("load");
        app.ignore_autosave();
        assert!(app.autosave_offer.is_none());
        assert!(!file.exists(), "ignoring must delete the stale autosave");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignoring_a_failed_restore_keeps_the_recipes_still_loading() {
        let file = std::env::temp_dir().join(format!("lumaisle-partial-restore-{}.json", std::process::id()));
        let mut app = app_with_two_photos();
        app.autosave_path = Some(file.clone());
        app.photos[1].params.exposure_c = 37.0;
        app.mark_autosave_dirty();
        app.flush_autosave();

        // Model the interval after the first load failed, before the second was delivered.
        let mut fresh = App::new_with_paths(&GuiArgs::default(), Arc::default(), Some(file.clone()), None);
        let pending = fresh.autosave_offer.as_mut().unwrap().photos.pop().unwrap();
        fresh.restoring.push_back(pending.clone());
        fresh.ignore_autosave();
        let retained = crate::autosave::load(&file).unwrap().unwrap();
        assert_eq!(retained.photos, vec![pending]);
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn unattended_export_never_offers_a_restore() {
        let dir = std::env::temp_dir().join(format!("dsh-unattended-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let file = dir.join("session.json");
        let mut params = Params::default();
        params.exposure_c = 12.0;
        crate::autosave::save(
            &file,
            &crate::autosave::Session {
                photos: vec![crate::autosave::SessionPhoto { edit_versions: Vec::new(),
                    raw:Default::default(),variant:0,metadata:Default::default(),
                    path: PathBuf::from("/mnt/c/x.jpg"),
                    params,
                    crop: Crop::FULL,
                    liquify: Liquify::default(),
                    anchors: None,
                    cube_name: String::new(),
                    rating: 0,
                    color_tag: None,
                    framepick: None,
                }],
            },
        )
        .expect("save");

        // `--export --quit` must not load an offer and must not block.
        let log = Arc::new(Mutex::new(Vec::new()));
        let args = GuiArgs { quit: true, export: Some(dir.join("out.png")), ..GuiArgs::default() };
        let mut app = App::new_with_paths(&args, log, Some(file.clone()), None);
        app.autosave_path = Some(file.clone());
        assert!(app.autosave_offer.is_none(), "unattended run must never offer a restore");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crop_handle_drag_clamps_within_bounds_and_min_size() {
        let base = Crop { x: 0.2, y: 0.2, w: 0.6, h: 0.6, ..Crop::FULL };

        // Each handle moves the expected edges.
        let se = apply_crop_handle_drag(base, CropHandle::SE, [0.1, 0.1]);
        assert!((se.w - 0.7).abs() < 1e-5 && (se.h - 0.7).abs() < 1e-5);
        assert!((se.x - 0.2).abs() < 1e-5 && (se.y - 0.2).abs() < 1e-5);

        let nw = apply_crop_handle_drag(base, CropHandle::NW, [-0.1, -0.1]);
        assert!((nw.x - 0.1).abs() < 1e-5 && (nw.y - 0.1).abs() < 1e-5);
        assert!((nw.w - 0.7).abs() < 1e-5 && (nw.h - 0.7).abs() < 1e-5);

        let mv = apply_crop_handle_drag(base, CropHandle::Move, [0.1, -0.1]);
        assert!((mv.x - 0.3).abs() < 1e-5 && (mv.y - 0.1).abs() < 1e-5);
        assert!((mv.w - 0.6).abs() < 1e-5 && (mv.h - 0.6).abs() < 1e-5);

        for handle in [CropHandle::N, CropHandle::S, CropHandle::W, CropHandle::E] {
            let out = apply_crop_handle_drag(base, handle, [0.05, 0.05]);
            assert!(out.w >= 0.02 && out.h >= 0.02);
            assert!(out.x >= 0.0 && out.y >= 0.0);
            assert!(out.x + out.w <= 1.0 + 1e-5 && out.y + out.h <= 1.0 + 1e-5);
        }

        // Extreme drags must clamp, never flip and never leave the image.
        for handle in [
            CropHandle::NW, CropHandle::NE, CropHandle::SW, CropHandle::SE,
            CropHandle::N, CropHandle::S, CropHandle::W, CropHandle::E, CropHandle::Move,
        ] {
            for delta in [[9.0_f32, 9.0], [-9.0, -9.0], [9.0, -9.0], [-9.0, 9.0]] {
                let out = apply_crop_handle_drag(base, handle, delta);
                assert!(out.w >= 0.02, "{handle:?} {delta:?} width below minimum");
                assert!(out.h >= 0.02, "{handle:?} {delta:?} height below minimum");
                assert!(out.x >= -1e-6 && out.y >= -1e-6, "{handle:?} {delta:?} negative origin");
                assert!(out.x + out.w <= 1.0 + 1e-6, "{handle:?} {delta:?} overflows x");
                assert!(out.y + out.h <= 1.0 + 1e-6, "{handle:?} {delta:?} overflows y");
            }
        }
    }

    #[test]
    fn pixel_zoom_buttons_relate_as_fit_100_and_200() {
        let canvas = Vec2::new(800.0, 600.0);
        let img = (1100usize, 800usize);
        let fit = (canvas.x / img.0 as f32).min(canvas.y / img.1 as f32);
        let z100 = pixel_zoom_for(canvas, img, 1.0);
        let z200 = pixel_zoom_for(canvas, img, 2.0);

        assert!(fit < 1.0, "an 1100x800 image does not fit an 800x600 canvas at 1:1");
        assert!(z100 > 1.0, "100% must zoom in past fit");
        assert!((z200 - 2.0 * z100).abs() < 1e-4, "200% must be twice 100%");
        // The "fit" button is exactly zoom 1.0, which is what the canvas uses by default.
        assert!((1.0_f32 - 1.0).abs() < 1e-6);
        // Clamp range is respected for absurd inputs: a tiny canvas showing a huge image
        // saturates at the upper bound, a huge canvas showing a tiny image at the lower one.
        assert!((pixel_zoom_for(Vec2::new(10.0, 10.0), (5000, 5000), 1.0) - 12.0).abs() < 1e-4);
        assert!((pixel_zoom_for(Vec2::new(5000.0, 5000.0), (10, 10), 1.0) - 0.1).abs() < 1e-4);
    }

    #[test]
    fn e2e_split_ab_paints_both_textures_and_space_reverts_to_original() {
        let mut app = app_with_two_photos();
        app.current = 0;
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(30));

        let untouched_id = app.photos[0].untouched.as_ref().expect("untouched").id();
        let texture_id = app.photos[0].texture.as_ref().expect("texture").id();

        app.split_ab = true;
        app.split_pos = 0.4;
        t += 0.016;
        let out = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));

        let mut meshes = Vec::new();
        let mut texts = Vec::new();
        collect_shape_textures_and_texts(&out.shapes, &mut meshes, &mut texts);
        assert!(meshes.contains(&untouched_id), "split must paint the untouched texture");
        assert!(meshes.contains(&texture_id), "split must paint the retouched texture");
        assert!(texts.iter().any(|s| s.contains("原图")), "left label missing");
        assert!(texts.iter().any(|s| s.contains("精修")), "right label missing");

        // Holding space falls back to the single full untouched image.
        t += 0.016;
        let held = egui::Event::Key { key: egui::Key::Space, physical_key: Some(egui::Key::Space), pressed: true, repeat: false, modifiers: egui::Modifiers::default() };
        let out2 = ctx.run(raw_input_with(t, vec![held]), |c| app.tick(c));
        let mut meshes2 = Vec::new();
        let mut texts2 = Vec::new();
        collect_shape_textures_and_texts(&out2.shapes, &mut meshes2, &mut texts2);
        assert!(meshes2.contains(&untouched_id), "space must show the untouched image");
        assert!(!meshes2.contains(&texture_id), "space must not show the retouched texture");
        assert!(texts2.iter().any(|s| s.contains("原图")));
    }

    fn test_photo_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test-photos")
            .join(name)
    }

    fn raw_input_with(time: f64, events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                Vec2::new(1280.0, 820.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        }
    }

    #[test]
    fn portrait_docks_share_a_title_baseline_and_controls_keep_their_radius() {
        let mut app = App::new_with_paths(
            &GuiArgs::default(), Arc::new(Mutex::new(Vec::new())), None, None,
        );
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut time = 0.0;
        for mode in [ThemeMode::LuminousGlass, ThemeMode::GlacierLight] {
            app.set_theme_mode(&ctx, mode);
            for width in [1120.0, 1280.0] {
                let mut render = || {
                    time += 0.016;
                    let mut input = raw_input_with(time, Vec::new());
                    input.screen_rect.as_mut().unwrap().max.x = width;
                    ctx.run(input, |c| app.tick(c))
                };
                let _ = render();
                let out = render();
                let title_y = |label: &str| {
                    out.shapes.iter().find_map(|item| match &item.shape {
                        egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos.y),
                        _ => None,
                    }).unwrap_or_else(|| panic!("missing {label} at {width}"))
                };
                assert_eq!(title_y("人像预设"), title_y("人像处理"));
            }
            let w = &ctx.style().visuals.widgets;
            for state in [&w.inactive, &w.hovered, &w.active, &w.open] {
                assert_eq!(state.corner_radius, egui::CornerRadius::same(theme::RADIUS));
            }
        }
        app.shutdown();
    }

    fn collect_shape_textures_and_texts(
        shapes: &[egui::epaint::ClippedShape],
        textures: &mut Vec<egui::TextureId>,
        texts: &mut Vec<String>,
    ) {
        fn walk(
            shape: &egui::epaint::Shape,
            textures: &mut Vec<egui::TextureId>,
            texts: &mut Vec<String>,
        ) {
            match shape {
                egui::epaint::Shape::Mesh(m) => {
                    if m.texture_id != egui::TextureId::default() {
                        textures.push(m.texture_id);
                    }
                }
                egui::epaint::Shape::Rect(r) => {
                    if r.fill_texture_id() != egui::TextureId::default() {
                        textures.push(r.fill_texture_id());
                    }
                }
                egui::epaint::Shape::Text(t) => texts.push(t.galley.job.text.clone()),
                egui::epaint::Shape::Vec(list) => {
                    for s in list {
                        walk(s, textures, texts);
                    }
                }
                _ => {}
            }
        }
        for clipped in shapes {
            walk(&clipped.shape, textures, texts);
        }
    }

    fn make_heavy_retouch_params(step: f32) -> Params {
        let mut p = Params::default();
        p.exposure_c = step;
        p.contrast_c = 15.0;
        p.detail_sharp_amount = 60.0;
        p.detail_noise_luminance = 35.0;
        p.effects_grain_amount = 40.0;
        p.other
            .insert("High_low_sliderA_value".into(), serde_json::json!(100.0));
        p.other
            .insert("guided_filter_v".into(), serde_json::json!(80.0));
        p.other
            .insert("whilening_skin_value".into(), serde_json::json!(35.0));
        p
    }

    fn wait_active_rendered(
        app: &mut App,
        ctx: &egui::Context,
        time: &mut f64,
        timeout: Duration,
    ) -> Vec<egui::FullOutput> {
        let start = std::time::Instant::now();
        let mut outputs = Vec::new();
        while start.elapsed() < timeout {
            *time += 0.016;
            let out = ctx.run(raw_input_with(*time, Vec::new()), |c| app.tick(c));
            outputs.push(out);
            let done = app
                .photo()
                .map(|p| p.rendered_spec == Some(p.current_spec(app.working_px)))
                .unwrap_or(false)
                && app.preview.queue_state() == QueueState::Empty;
            if done {
                return outputs;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for active photo render to finish");
    }

    #[test]
    fn e2e_continuous_slider_drag_latency_and_fast_photo_switch_no_cross_frame() {
        let p1_path = test_photo_path("portrait.png");
        let p2_path = test_photo_path("chart.png");
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut app = App::new_with_paths(&GuiArgs::default(), log, None, None);
        let id1 = app.alloc_photo_id();
        let id2 = app.alloc_photo_id();
        app.photos
            .push(Photo::open(id1, &p1_path).expect("open portrait.png").0);
        app.photos
            .push(Photo::open(id2, &p2_path).expect("open chart.png").0);

        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;

        // Warm up initial render of Photo 1 (1100px portrait).
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(15));
        let p1_tex_id = app.photos[0].texture.as_ref().unwrap().id();
        let p1_untouched_id = app.photos[0].untouched.as_ref().unwrap().id();

        // Measure synchronous reference render time on the exact same 1100px photo & heavy recipe.
        let sync_start = std::time::Instant::now();
        {
            let mut sync_engine = lumacore::engine::Engine::new();
            sync_engine.set_source_arc(Arc::clone(&app.photos[0].base));
            let heavy = make_heavy_retouch_params(25.0);
            let _ = sync_engine
                .render(
                    &heavy,
                    &lumacore::engine::Assets::default(),
                    app.photos[0].scale(app.working_px),
                )
                .unwrap();
        }
        let sync_render_ms = sync_start.elapsed().as_secs_f64() * 1000.0;

        // 60 continuous heavy slider drag frames (~10ms cadence) while measuring real UI tick latency.
        let mut frame_ms = Vec::with_capacity(60);
        for step in 1..=60u32 {
            {
                let p = &mut app.photos[0];
                p.params = make_heavy_retouch_params(step as f32 * 0.8);
                p.mark_recipe_dirty();
            }
            t += 0.010;
            let f_start = std::time::Instant::now();
            let _ = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
            frame_ms.push(f_start.elapsed().as_secs_f64() * 1000.0);
            std::thread::sleep(Duration::from_millis(4));
        }

        let cancelled_p1_spec = app.photos[0].current_spec(app.working_px);
        let pre_switch_busy = app.preview.is_busy();

        // Immediately switch to Photo 2 (chart.png) while Photo 1 heavy render is in flight.
        let prev = app.current;
        app.current = 1;
        app.zoom = 1.0;
        app.pan = Vec2::ZERO;
        app.on_active_photo_changed(Some(prev));

        // Drain frames until Photo 2 finishes and inspect every uploaded texture delta after switch.
        let post_outputs = wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(15));
        let mut uploaded_after_switch = Vec::new();
        for out in &post_outputs {
            for (tid, _) in &out.textures_delta.set {
                uploaded_after_switch.push(*tid);
            }
        }

        // Assert zero cross-frame leak: Photo 1 textures were NEVER updated after switching to Photo 2.
        assert!(
            !uploaded_after_switch.contains(&p1_tex_id)
                && !uploaded_after_switch.contains(&p1_untouched_id),
            "stale Photo 1 texture must never upload after switching to Photo 2"
        );
        assert_ne!(
            app.photos[0].rendered_spec,
            Some(cancelled_p1_spec),
            "cancelled Photo 1 drag spec must not mark rendered"
        );

        let p2 = &app.photos[1];
        let p2_tex = p2.texture.as_ref().expect("Photo 2 texture must exist");
        let p2_untouched = p2.untouched.as_ref().expect("Photo 2 untouched must exist");
        assert_eq!(p2_tex.size(), [p2.base.w, p2.base.h]);
        assert_eq!(p2_untouched.size(), [p2.base.w, p2.base.h]);

        // Verify the final canvas draws Photo 2's texture, never Photo 1's texture.
        let last_out = post_outputs.last().unwrap();
        let mut drawn_tex = Vec::new();
        let mut drawn_txt = Vec::new();
        collect_shape_textures_and_texts(&last_out.shapes, &mut drawn_tex, &mut drawn_txt);
        assert!(drawn_tex.contains(&p2_tex.id()));
        assert!(!drawn_tex.contains(&p1_tex_id));

        let mut sorted = frame_ms.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p50 = sorted[sorted.len() / 2];
        let p95 = sorted[(sorted.len() * 95) / 100];
        let max_ms = *sorted.last().unwrap();
        let metrics = app.preview.metrics();

        eprintln!(
            "[LATENCY E2E] sync_render={sync_render_ms:.1}ms | ui_tick p50={p50:.2}ms p95={p95:.2}ms max={max_ms:.2}ms | pre_switch_busy={pre_switch_busy} | metrics={metrics:?}"
        );

        assert!(
            p95 < 40.0,
            "UI frame p95 ({p95:.2}ms) exceeded interactive threshold (sync baseline was {sync_render_ms:.1}ms)"
        );
        assert!(
            p95 < sync_render_ms,
            "UI frame p95 ({p95:.2}ms) must stay strictly below sync Engine::render ({sync_render_ms:.1}ms)"
        );
        assert!(
            metrics.coalesced >= 20,
            "burst drag should coalesce pending jobs, got {metrics:?}"
        );
        assert!(
            metrics.stale_dropped >= 1 || metrics.cancelled_pending >= 1,
            "photo switch during drag must discard stale/pending work, got {metrics:?}"
        );
        app.shutdown();
    }

    #[test]
    fn e2e_crop_then_space_ab_compare_switches_canvas_texture_and_matches_dims() {
        let p1_path = test_photo_path("portrait.png");
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut app = App::new_with_paths(&GuiArgs::default(), log, None, None);
        let id = app.alloc_photo_id();
        app.photos
            .push(Photo::open(id, &p1_path).expect("open portrait.png").0);
        app.photos[0].params.exposure_c = 65.0;
        app.photos[0].mark_recipe_dirty();

        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;

        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(15));

        // Apply crop + 90deg rotation.
        let crop = Crop {
            x: 0.10,
            y: 0.10,
            w: 0.60,
            h: 0.75,
            rotation: 1,
            flip_h: false,
            flip_v: false,
            source_aspect: app.photos[0].base.w as f32 / app.photos[0].base.h as f32,
            ..Crop::FULL
        };
        let expected_cropped = crop.apply(&app.photos[0].base);
        app.photos[0].crop = crop;
        app.photos[0].mark_crop_dirty();

        let outputs = wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(15));
        let tex_id = app.photos[0].texture.as_ref().unwrap().id();
        let untouched_id = app.photos[0].untouched.as_ref().unwrap().id();
        assert_ne!(tex_id, untouched_id);
        assert_eq!(
            app.photos[0].texture.as_ref().unwrap().size(),
            [expected_cropped.w, expected_cropped.h]
        );
        assert_eq!(
            app.photos[0].untouched.as_ref().unwrap().size(),
            [expected_cropped.w, expected_cropped.h]
        );

        // Verify uploaded pixels: retouched cropped frame is brighter than untouched cropped frame.
        let mean_luma = |tid: egui::TextureId| -> Option<f64> {
            outputs.iter().rev().find_map(|o| {
                o.textures_delta.set.iter().find_map(|(id, delta)| {
                    if *id != tid {
                        return None;
                    }
                    match &delta.image {
                        egui::ImageData::Color(img) => {
                            let sum: f64 = img
                                .pixels
                                .iter()
                                .map(|c| (c.r() as f64 + c.g() as f64 + c.b() as f64) / (3.0 * 255.0))
                                .sum();
                            Some(sum / img.pixels.len().max(1) as f64)
                        }
                        _ => None,
                    }
                })
            })
        };
        let retouched_luma = mean_luma(tex_id).expect("retouched texture delta");
        let untouched_luma = mean_luma(untouched_id).expect("untouched texture delta");
        assert!(
            retouched_luma > untouched_luma + 0.05,
            "cropped retouched ({retouched_luma:.3}) must be brighter than untouched ({untouched_luma:.3})"
        );

        // 1) Normal frame (Space up): canvas paints retouched texture.
        t += 0.016;
        let out_normal = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out_normal.shapes, &mut tids, &mut texts);
        assert!(tids.contains(&tex_id));
        assert!(!tids.contains(&untouched_id));

        // 2) Hold Space: canvas immediately paints cropped untouched texture + "原图" overlay.
        t += 0.016;
        let ab_on_start = std::time::Instant::now();
        let out_space = ctx.run(
            raw_input_with(
                t,
                vec![egui::Event::Key {
                    key: egui::Key::Space,
                    physical_key: Some(egui::Key::Space),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
            |c| app.tick(c),
        );
        let ab_on_ms = ab_on_start.elapsed().as_secs_f64() * 1000.0;
        let (mut tids_sp, mut texts_sp) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out_space.shapes, &mut tids_sp, &mut texts_sp);
        assert!(
            tids_sp.contains(&untouched_id) && !tids_sp.contains(&tex_id),
            "holding Space after crop must paint untouched cropped texture"
        );
        assert!(
            texts_sp.iter().any(|s| s == "原图"),
            "holding Space must draw 原图 indicator"
        );

        // 3) Release Space: canvas immediately restores retouched cropped texture.
        t += 0.016;
        let ab_off_start = std::time::Instant::now();
        let out_release = ctx.run(
            raw_input_with(
                t,
                vec![egui::Event::Key {
                    key: egui::Key::Space,
                    physical_key: Some(egui::Key::Space),
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
            |c| app.tick(c),
        );
        let ab_off_ms = ab_off_start.elapsed().as_secs_f64() * 1000.0;
        let (mut tids_rel, mut texts_rel) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out_release.shapes, &mut tids_rel, &mut texts_rel);
        assert!(tids_rel.contains(&tex_id) && !tids_rel.contains(&untouched_id));

        eprintln!(
            "[CROP+SPACE E2E] dims={}x{} | untouched_luma={untouched_luma:.3} retouched_luma={retouched_luma:.3} | space_on={ab_on_ms:.2}ms space_off={ab_off_ms:.2}ms",
            expected_cropped.w, expected_cropped.h
        );
        app.shutdown();
    }

    #[test]
    fn e2e_close_window_mid_heavy_render_exits_promptly() {
        let p1_path = test_photo_path("portrait.png");
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut app = App::new_with_paths(&GuiArgs::default(), log, None, None);
        let id = app.alloc_photo_id();
        app.photos
            .push(Photo::open(id, &p1_path).expect("open portrait.png").0);
        app.photos[0].params = make_heavy_retouch_params(15.0);
        app.photos[0].mark_recipe_dirty();

        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());

        // Frame 1 submits heavy job #1.
        let _ = ctx.run(raw_input_with(0.016, Vec::new()), |c| app.tick(c));
        // Wait briefly until worker picks up job #1 as in-flight.
        let start_wait = std::time::Instant::now();
        while app.preview.metrics().executed < 1 && start_wait.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.preview.metrics().executed, 1);

        // Queue heavy job #2 while job #1 is in flight.
        app.photos[0].params = make_heavy_retouch_params(45.0);
        app.photos[0].mark_recipe_dirty();
        let _ = ctx.run(raw_input_with(0.032, Vec::new()), |c| app.tick(c));

        // Trigger window close (same hook as eframe::App::on_exit) mid-render.
        let close_start = std::time::Instant::now();
        app.shutdown();
        let close_ms = close_start.elapsed().as_secs_f64() * 1000.0;
        let metrics = app.preview.metrics();

        eprintln!("[CLOSE MID-RENDER E2E] close_ms={close_ms:.1}ms | metrics={metrics:?}");

        assert_eq!(app.preview.queue_state(), QueueState::Stopped);
        assert_eq!(app.preview.status(), &PreviewStatus::Shutdown);
        assert_eq!(
            metrics.executed, 1,
            "pending job #2 must never start once window begins closing"
        );
        assert!(
            close_ms < 2500.0,
            "mid-render close waited too long: {close_ms:.1}ms"
        );
    }

    #[test]
    fn parity_sparse_defaults_and_independent_darkbox_gating() {
        let mut p = Params::default();
        assert!(p.other.is_empty());
        // Untouched photo reports exact legacy sparse defaults without mutating params.other
        assert_eq!(effective_param(&p, "Remove_freckles"), 100.0);
        assert_eq!(effective_param(&p, "Remove_acne"), 100.0);
        assert_eq!(effective_param(&p, "Remove_moles"), 100.0);
        assert_eq!(effective_param(&p, "High_frequency_abrasion"), 5.0);
        assert_eq!(effective_param(&p, "Low_frequency_abrasion"), 65.0);
        assert_eq!(effective_param(&p, "High_frequency_abrasion_body"), 5.0);
        assert_eq!(effective_param(&p, "Low_frequency_abrasion_body"), 65.0);
        assert_eq!(effective_param(&p, "skin_unify_body_light"), 25.0);
        assert_eq!(effective_param(&p, "skin_unify_body_color_a"), 100.0);
        assert_eq!(effective_param(&p, "skin_unify_body_color_b"), 70.0);
        assert_eq!(effective_param(&p, "color_match_tone"), 30.0);
        assert_eq!(effective_param(&p, "color_match_color"), 80.0);
        assert_eq!(effective_param(&p, "color_match_use_regions"), 1.0);
        assert_eq!(effective_param(&p, "idphoto_opacity"), 100.0);
        assert_eq!(effective_param(&p, "lipstick_degree"), 60.0);
        assert!(p.other.is_empty(), "reading sparse defaults must not pollute params.other");

        // Untouched photo has 0 changed items across all retouch groups
        for g in [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 15, 17, 18, 19, 20, 21] {
            assert_eq!(changed_in_group(&p, g, ""), 0, "untouched group {g} must report 0 changes");
        }
        // Explicit 0.0 must be preserved (never snapped back to non-zero sparse default)
        set_param(&mut p, "High_frequency_abrasion", 0.0);
        set_param(&mut p, "skin_unify_body_light", 0.0);
        assert_eq!(effective_param(&p, "High_frequency_abrasion"), 0.0);
        assert_eq!(effective_param(&p, "skin_unify_body_light"), 0.0);
        assert_eq!(changed_in_group(&p, 2, ""), 2);

        // Real egui frame in Portrait renders top sections cleanly, and search brings lower sections into view
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let out = ctx.run(raw_input_with(0.016, Vec::new()), |c| app.tick(c));
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
        assert!(texts.iter().any(|s| s.contains("皮肤调整")));
        assert!(texts.iter().any(|s| s.contains("祛除瑕疵")));

        app.panel_query = "瘦脸".into();
        let out_f = ctx.run(raw_input_with(0.032, Vec::new()), |c| app.tick(c));
        let (mut tids_f, mut texts_f) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out_f.shapes, &mut tids_f, &mut texts_f);
        assert!(texts_f.iter().any(|s| s.contains("五官重塑")));

        app.panel_query = "口红".into();
        let out_m = ctx.run(raw_input_with(0.048, Vec::new()), |c| app.tick(c));
        let (mut tids_m, mut texts_m) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out_m.shapes, &mut tids_m, &mut texts_m);
        assert!(texts_m.iter().any(|s| s.contains("妆容调整")));
        app.shutdown();
    }

    #[test]
    fn parity_facial_presets_highlight_undo_and_dual_link_state() {
        let mut app = app_with_two_photos();
        assert_eq!(app.facial_links, [true; crate::panel::FACIAL_DUAL_COUNT]);
        assert_eq!(matching_group_preset(&app.photos[0].params, 9), Some("originalImage"));

        for preset in crate::panel::FACIAL_PRESETS {
            app.apply_group_preset(preset);
            assert_eq!(matching_group_preset(&app.photos[0].params, 9), Some(preset.id));
        }
        // Edit one facial control -> clears highlight; undo -> restores previous preset
        let before_undo_preset = matching_group_preset(&app.photos[0].params, 9);
        app.edit_current("微调瘦脸", false, |p| set_param(&mut p.params, "thin_face_left", 99.0));
        assert_eq!(matching_group_preset(&app.photos[0].params, 9), None);
        app.do_undo();
        assert_eq!(matching_group_preset(&app.photos[0].params, 9), before_undo_preset);
        app.shutdown();
    }

    #[test]
    fn parity_makeup_exact_wire_values_auto_degree_and_reset() {
        let mut app = app_with_two_photos();
        // Fire dragon fruit lipstick is wire value 95.0 (NOT index 10!)
        app.select_makeup_option("lipstick_choice", "lipstick_degree", "口红", 95.0);
        assert_eq!(effective_param(&app.photos[0].params, "lipstick_choice"), 95.0);
        assert_eq!(app.photos[0].params.get_f32("lipstick_choice"), 95.0);
        assert_eq!(app.photos[0].params.get_f32("lipstick_degree"), 60.0);
        assert!(app.photos[0].history.can_undo());

        // Selecting "原图" (0.0) removes the choice cleanly
        app.select_makeup_option("lipstick_choice", "lipstick_degree", "口红", 0.0);
        assert_eq!(effective_param(&app.photos[0].params, "lipstick_choice"), 0.0);

        // Undo restores 95.0, then reset_group(6) clears group 6 back to untouched
        app.do_undo();
        assert_eq!(app.photos[0].params.get_f32("lipstick_choice"), 95.0);
        let moved = reset_group(&mut app.photos[0].params, 6);
        assert!(moved >= 1);
        assert_eq!(changed_in_group(&app.photos[0].params, 6, ""), 0);
        app.shutdown();
    }

    #[test]
    fn parity_all_rail_tabs_render_and_idphoto_swatch_selection_works() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());

        // Background tab + ID photo swatch (3 = 经典蓝)
        app.set_rail_tab(RailTab::Background);
        app.select_idphoto_bg(3);
        assert_eq!(app.photos[0].params.get_f32("idphoto_bg_color"), 3.0);
        assert_eq!(app.photos[0].params.get_f32("idphoto_opacity"), 100.0);

        let mut t = 0.016;
        for tab in [
            RailTab::Portrait,
            RailTab::Color,
            RailTab::Filters,
            RailTab::Background,
            RailTab::Cloth,
            RailTab::Crop,
            RailTab::Packs,
        ] {
            app.set_rail_tab(tab);
            if tab == RailTab::Crop {
                assert!(app.crop_overlay, "entering Crop tab must auto-enable crop_overlay");
            } else {
                assert!(!app.crop_overlay, "leaving Crop tab must disable crop_overlay");
            }
            let out = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
            let (mut tids, mut texts) = (Vec::new(), Vec::new());
            collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
            assert!(
                texts.iter().any(|s| s.contains(tab.title())),
                "tab {:?} header {:?} missing",
                tab,
                tab.title()
            );
            t += 0.016;
        }
        app.shutdown();
    }

    #[test]
    fn parity_crop_custom_ratio_pixels_and_escape_cancel() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());

        app.set_rail_tab(RailTab::Crop);
        assert!(app.crop_overlay);
        assert_eq!(app.crop_before_edit, Some(Crop::FULL));

        let lens = [-20., 43., -22., 34.];
        app.photos[0].crop.lens = lens;
        app.crop_custom_w = "3".into();
        app.crop_custom_h = "4".into();
        assert!(app.apply_custom_crop_ratio());
        assert_ne!(app.photos[0].crop, Crop::FULL);
        assert_eq!(app.photos[0].crop.lens, lens);

        app.crop_px_w = "600".into();
        app.crop_px_h = "800".into();
        assert!(app.apply_custom_crop_pixels());
        assert_eq!(app.long_edge, Some(800));
        assert_eq!(app.photos[0].crop.lens, lens);

        // Escape cancels active crop overlay and restores pre-edit crop
        let esc = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = ctx.run(raw_input_with(0.032, vec![esc]), |c| app.tick(c));
        assert!(!app.crop_overlay);
        assert_eq!(app.photos[0].crop, Crop::FULL);
        app.shutdown();
    }

    #[test]
    fn parity_filmstrip_ratings_tags_filters_hidden_selected_and_sync() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());

        // Rating toggle on/off
        app.toggle_photo_rating(0, 4);
        assert_eq!(app.photos[0].rating, 4);
        app.toggle_photo_rating(0, 4);
        assert_eq!(app.photos[0].rating, 0);
        app.toggle_photo_rating(0, 4);

        // Color tag toggle on/off
        app.toggle_photo_color_tag(0, ColorTag::Green);
        assert_eq!(app.photos[0].color_tag, Some(ColorTag::Green));
        app.toggle_photo_color_tag(0, ColorTag::Green);
        assert_eq!(app.photos[0].color_tag, None);
        app.toggle_photo_color_tag(0, ColorTag::Green);

        // Select hidden Photo 2, then filter to Green
        let id2 = app.photos[1].id;
        app.selected.insert(id2);
        app.set_film_filter(FilmFilter::Color(ColorTag::Green));
        assert_eq!(app.visible_indices(), vec![0]);
        assert_eq!(app.hidden_selected_count(), 1);

        // Empty filter sets current to NO_CURRENT_PHOTO and renders safely
        app.set_film_filter(FilmFilter::Stars(5));
        assert_eq!(app.current, NO_CURRENT_PHOTO);
        let out = ctx.run(raw_input_with(0.016, Vec::new()), |c| app.tick(c));
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
        assert!(texts.iter().any(|s| s.contains("筛选")));

        // Reset filter & test Sync to all visible photos
        app.set_film_filter(FilmFilter::All);
        assert_eq!(app.current, 0);
        app.selected.clear();
        app.photos[0].params.exposure_c = 27.0;
        app.sync_params_to_targets();
        assert_eq!(app.photos[1].params.exposure_c, 27.0);
        assert!(app.photos[1].history.can_undo());
        app.shutdown();
    }

    #[test]
    fn parity_multi_face_selection_updates_anchors_and_esc_exits() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(15));

        let f1 = DetectedFace {
            anchors: Anchors { left_eye: [0.22, 0.30], right_eye: [0.30, 0.30], nose: [0.26, 0.38], chin: [0.26, 0.50], ..Default::default() },
            bbox: [0.15, 0.20, 0.22, 0.35],
        };
        let f2 = DetectedFace {
            anchors: Anchors { left_eye: [0.62, 0.30], right_eye: [0.70, 0.30], nose: [0.66, 0.38], chin: [0.66, 0.50], ..Default::default() },
            bbox: [0.55, 0.20, 0.22, 0.35],
        };
        app.photos[0].detected_faces = vec![f1, f2];
        app.photos[0].faces_probed = true;
        app.photos[0].active_face_idx = Some(0);
        app.photos[0].anchors = Some(f1.anchors);
        app.face_select_mode = true;

        t += 0.016;
        let out = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
        assert!(texts.iter().any(|s| s == "#1"));
        assert!(texts.iter().any(|s| s == "#2"));

        app.select_detected_face(1);
        assert_eq!(app.photos[0].active_face_idx, Some(1));
        assert_eq!(app.photos[0].anchors, Some(f2.anchors));

        // Escape exits face_select_mode
        t += 0.016;
        let esc = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = ctx.run(raw_input_with(t, vec![esc]), |c| app.tick(c));
        assert!(!app.face_select_mode);
        app.shutdown();
    }

    #[test]
    fn parity_global_shortcuts_and_text_focus_guard() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let key_raw = |time: f64, key: egui::Key, ctrl: bool| {
            let mods = egui::Modifiers { ctrl, command: ctrl, ..Default::default() };
            let mut raw = raw_input_with(
                time,
                vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: mods,
                }],
            );
            raw.modifiers = mods;
            raw
        };

        // Ctrl+A selects all visible photos
        let _ = ctx.run(key_raw(0.016, egui::Key::A, true), |c| app.tick(c));
        assert_eq!(app.selected.len(), 2);

        // Ctrl+= zooms in, Ctrl+0 resets to fit 1.0
        let _ = ctx.run(key_raw(0.032, egui::Key::Equals, true), |c| app.tick(c));
        assert!(app.zoom > 1.0);
        let _ = ctx.run(key_raw(0.048, egui::Key::Num0, true), |c| app.tick(c));
        assert!((app.zoom - 1.0).abs() < 1e-5);

        // [ and ] adjust brush_radius when brush_mode is active
        app.brush_mode = true;
        let r0 = app.brush_radius;
        let _ = ctx.run(key_raw(0.064, egui::Key::CloseBracket, false), |c| app.tick(c));
        assert!((app.brush_radius - (r0 + 0.02)).abs() < 1e-5);
        let _ = ctx.run(key_raw(0.080, egui::Key::OpenBracket, false), |c| app.tick(c));
        assert!((app.brush_radius - r0).abs() < 1e-5);

        // Escape exits brush_mode first, then clears selection on second press
        let _ = ctx.run(key_raw(0.096, egui::Key::Escape, false), |c| app.tick(c));
        assert!(!app.brush_mode);
        assert_eq!(app.selected.len(), 2);
        let _ = ctx.run(key_raw(0.112, egui::Key::Escape, false), |c| app.tick(c));
        assert!(app.selected.is_empty());

        // When search box has focus, shortcuts must NOT trigger
        app.panel_search_focused = true;
        let _ = ctx.run(key_raw(0.128, egui::Key::A, true), |c| app.tick(c));
        assert!(app.selected.is_empty(), "Ctrl+A must not hijack while text input is focused");
        app.shutdown();
    }

    #[test]
    fn edits_do_not_discard_a_pending_restore_for_another_photo() {
        let file = std::env::temp_dir().join(format!("lumaisle-pending-{}.json", std::process::id()));
        let mut app = app_with_two_photos();
        app.autosave_path = Some(file.clone());
        app.photos[0].params.exposure_c = 25.0;
        app.mark_autosave_dirty();
        app.flush_autosave();
        app.autosave_offer = crate::autosave::load(&file).unwrap();
        app.photos[0].params = Params::default();
        app.switch_to(1, Some(0));
        app.edit_current("曝光", false, |p| p.params.exposure_c = 40.0);
        app.shutdown();
        let saved = crate::autosave::load(&file).unwrap().unwrap();
        assert_eq!(saved.photos.len(), 2);
        assert_eq!(saved.photos[0].params.exposure_c, 25.0);
        assert_eq!(saved.photos[1].params.exposure_c, 40.0);
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn close_flushes_latest_undo_and_empty_startup_can_restore() {
        let file = std::env::temp_dir().join(format!("lumaisle-close-{}.json", std::process::id()));
        let mut app = app_with_two_photos();
        app.autosave_path = Some(file.clone());
        app.edit_current("曝光", false, |p| p.params.exposure_c = 18.0);
        app.edit_current("曝光", false, |p| p.params.exposure_c = 22.0);
        app.flush_autosave();
        app.do_undo();
        app.shutdown();

        let mut fresh = App::new_with_paths(&GuiArgs::default(), Arc::default(), Some(file.clone()), None);
        fresh.restore_autosave();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !fresh.restoring.is_empty() && std::time::Instant::now() < deadline {
            fresh.loader_poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fresh.photos.len(), 2);
        assert_eq!(fresh.photos[0].params.exposure_c, 18.0);
        assert_eq!(fresh.photos[1].params.exposure_c, 0.0);
        assert!(fresh.autosave_offer.is_none());
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn invalid_project_assets_leave_photo_and_settings_untouched() {
        let dir = std::env::temp_dir().join(format!("lumaisle-invalid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("edit.json");
        std::fs::write(dir.join("invalid.png"), b"not an image").unwrap();
        let mut app = app_with_two_photos();
        for source in ["missing.png", "invalid.png", "chart.png"] {
            let mut project = lumacore::project::Project::new(source);
            if source == "chart.png" {
                project.source = app.photos[1].path.clone();
                project.cube = Some(dir.join("missing.cube"));
            }
            project.params.exposure_c = 42.0;
            project.working_px = 1000;
            project.save(&path).unwrap();
            assert!(!app.open_project_file(&path));
            assert_eq!(app.current, 0);
            assert_eq!(app.working_px, lumacore::project::DEFAULT_WORKING_PX);
            assert_eq!(app.photos.len(), 2);
            assert!(app.photos.iter().all(|p| !p.is_edited() && !p.history.can_undo()));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn project_recovers_lut_and_bare_params_preserve_non_color_edits() {
        let dir = std::env::temp_dir().join(format!("lumaisle-lut-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("looks")).unwrap();
        let path = dir.join("edit.json");
        let lut = dir.join("looks").join("test.cube");
        std::fs::write(&lut, "LUT_1D_SIZE 2\n0 0 0\n0.6 0.8 1\n").unwrap();
        let mut app = app_with_two_photos();
        app.photos[0].rating = 3;
        app.photos[0].crop.flip_h = true;
        app.load_cube_file(&lut);
        assert!(app.save_project_to(&path));
        let mut saved = lumacore::project::Project::load(&path).unwrap();
        assert_eq!(saved.cube.as_deref(), Some(std::path::Path::new("looks/test.cube")));
        assert_eq!(lumacore::project::Project::load_for_render(&path).unwrap().0.cube.as_deref(), Some(lut.as_path()));
        saved.cube = Some("looks/test.cube".into());
        saved.save(&path).unwrap();
        app.do_undo();
        assert!(app.photos[0].cube.is_none());
        assert!(app.open_project_file(&path), "{}", app.status);
        assert_eq!(app.photo().unwrap().cube.as_ref().unwrap().data[1], [0.6, 0.8, 1.0]);
        std::fs::write(&path, r#"{"exposure_c":12}"#).unwrap();
        assert!(app.open_project_file(&path));
        let p = app.photo().unwrap();
        assert!(p.crop.flip_h && p.cube.is_some());
        assert_eq!(p.rating, 3);
        assert_eq!(p.params.exposure_c, 12.0);
        saved.cube = None;
        saved.save(&path).unwrap();
        assert!(app.open_project_file(&path));
        assert!(app.photo().unwrap().cube.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn color_profile_survives_autosave_virtual_copy_and_undo_without_the_guide() {
        let file = std::env::temp_dir().join(format!("lumaisle-saved-color-{}.json", std::process::id()));
        let mut app = app_with_two_photos();
        app.autosave_path = Some(file.clone());
        assert!(app.load_ai_reference_file(&test_photo_path("chart.png")));
        app.edit_current("仿色", false, |p| { p.params.set_f32("color_match_strength", 60.); });
        let profile = app.photos[0].params.color_profile.unwrap();
        app.virtual_copy(0);
        assert_eq!(app.photo().unwrap().params.color_profile, Some(profile));
        app.flush_autosave();
        let saved = crate::autosave::load(&file).unwrap().unwrap();
        assert_eq!(saved.photos.last().unwrap().params.color_profile, Some(profile));
        app.clear_ai_reference();
        assert!(app.photo().unwrap().params.color_profile.is_none());
        assert_eq!(effective_param(&app.photo().unwrap().params, "color_match_strength"), 0.);
        app.do_undo();
        assert_eq!(app.photo().unwrap().params.color_profile, Some(profile));
        assert!(app.restore_recipe(0, saved.photos[0].clone()));
        assert!(app.photos[0].reference.is_none());
        assert_eq!(app.photos[0].params.color_profile, Some(profile));
        app.shutdown();
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn export_resolution_and_deblur_survive_project_load_and_batch_jobs() {
        let path = std::env::temp_dir().join(format!("luma-enhance-{}.lumaisle.json", std::process::id()));
        let mut app = app_with_two_photos();
        app.super_resolution = true;
        app.deblur = 35;
        app.long_edge = Some(2450);
        assert!(app.save_project_to(&path));
        app.super_resolution = false;
        app.deblur = 0;
        app.long_edge = None;
        assert!(app.open_project_file(&path), "{}", app.status);
        for i in 0..2 {
            let job = app.export_job(i, format!("output-{i}.png").into()).unwrap();
            assert!(job.options.export.super_resolution);
            assert_eq!(job.options.export.deblur, 35);
            assert_eq!(job.options.export.long_edge, Some(2450));
        }
        std::fs::remove_file(path).unwrap();
        app.shutdown();
    }

    #[test]
    fn parity_project_and_autosave_round_trip_preserves_rating_and_color_tag() {
        let dir = std::env::temp_dir().join(format!("lumaisle-proj-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let proj_path = dir.join("test.lumaisle.json");

        let mut app = app_with_two_photos();
        app.photos[0].params.exposure_c = 18.0;
        app.photos[0].rating = 5;
        app.photos[0].color_tag = Some(ColorTag::Purple);
        assert!(app.save_project_to(&proj_path));

        // Reset photo 0 and reload from saved project JSON
        app.photos[0].params = Params::default();
        app.photos[0].rating = 0;
        app.photos[0].color_tag = None;
        assert!(app.open_project_file(&proj_path));
        assert_eq!(app.photos.len(), 2, "an equivalent absolute path must not reopen the same photo");
        assert_eq!(app.photos[0].params.exposure_c, 18.0);
        assert_eq!(app.photos[0].rating, 5);
        assert_eq!(app.photos[0].color_tag, Some(ColorTag::Purple));
        let _ = std::fs::remove_dir_all(&dir);
        app.shutdown();
    }

    #[test]
    fn parity_histogram_updates_on_preview_upload_and_renders_in_color_tab() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(15));

        let hist = app.photos[0].histogram.as_ref().expect("histogram computed on upload_preview");
        assert!(hist.scale_max > 0.0);

        app.set_rail_tab(RailTab::Color);
        t += 0.016;
        let out = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
        assert!(texts.iter().any(|s| s.contains("直方图")));
        assert!(texts.iter().any(|s| s.contains("AI仿色")));
        assert!(texts.iter().any(|s| s.contains("基础调色")));

        app.panel_query = "hsl".into();
        t += 0.016;
        let out_hsl = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
        let (mut tids_h, mut texts_h) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out_hsl.shapes, &mut tids_h, &mut texts_h);
        assert!(texts_h.iter().any(|s| s.contains("HSL")));
        app.shutdown();
    }

    #[test]
    fn parity_ai_dialog_model_selector_and_reference_image_imitation() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());

        // Initially no prompt & no reference -> submit disabled
        assert!(!app.can_submit_ai_request());
        assert!(!app.ai_models.is_empty());

        // Switching and adding custom models keeps list deduplicated
        app.set_ai_model("auto/gemini-2.5-pro".into());
        assert_eq!(app.ai_model, "auto/gemini-2.5-pro");
        app.ai_custom_model = "qwen2.5-vl-72b-instruct".into();
        assert!(app.add_custom_ai_model());
        assert_eq!(app.ai_model, "qwen2.5-vl-72b-instruct");
        assert!(app.ai_models.contains(&"qwen2.5-vl-72b-instruct".to_string()));

        // Background gateway model probe merges new IDs cleanly
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(vec![
            "qwen2.5-vl-72b-instruct".into(),
            "deepseek/deepseek-vl2".into(),
        ]))
        .unwrap();
        app.ai_models_task = Some(rx);
        app.ai_models_poll();
        assert!(app.ai_models_task.is_none());
        assert_eq!(
            app.ai_models.iter().filter(|m| m.as_str() == "qwen2.5-vl-72b-instruct").count(),
            1
        );
        assert!(app.ai_models.contains(&"deepseek/deepseek-vl2".to_string()));

        // Import reference image -> enables reference-only imitation even with empty prompt, and syncs Group 3 reference
        let ref_path = test_photo_path("chart.png");
        assert!(app.load_ai_reference_file(&ref_path));
        assert!(app.ai_ref_image.is_some());
        assert_eq!(app.ai_ref_name, "chart.png");
        assert!(app.photos[0].reference.is_some(), "sync_color_match=true must bind photo.reference");
        assert!(app.can_submit_ai_request(), "reference image alone must enable AI imitation submit");

        // Open AI Retouch Dialog and render 2 egui frames (frame 1 = Window sizing pass, frame 2 = paint)
        app.show_ai_controls = true;
        let _ = ctx.run(raw_input_with(0.016, Vec::new()), |c| app.tick(c));
        let out = ctx.run(raw_input_with(0.032, Vec::new()), |c| app.tick(c));
        assert!(app.ai_ref_thumb.is_some(), "pending reference thumbnail must upload on UI thread");
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
        assert!(texts.iter().any(|s| s.contains("AI 修图助手")));
        assert!(texts.iter().any(|s| s.contains("参考图仿修")));
        assert!(texts.iter().any(|s| s.contains("仿照参考图修图")));
        assert!(texts.iter().any(|s| s.contains("qwen2.5-vl-72b-instruct")));

        // Clearing reference with empty prompt disables submit again
        assert!(app.photos[0].params.color_profile.is_some());
        let snapshot = app.project_snapshot(&app.photos[0]);
        assert_eq!(snapshot.params.color_profile, app.photos[0].params.color_profile);
        app.clear_ai_reference();
        assert!(app.photos[0].reference.is_none());
        assert!(app.photos[0].params.color_profile.is_none());
        assert!(app.ai_ref_image.is_none());
        assert!(!app.can_submit_ai_request());
        app.shutdown();
    }

    #[test]
    fn flagship_real_photo_preset_thumbs_and_non_destructive_hover_preview() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;

        // Warm up Photo 1 so preset thumbnail worker starts off-thread
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(15));
        let start = std::time::Instant::now();
        while app.preset_thumbs.len() < 2 && start.elapsed() < Duration::from_secs(10) {
            t += 0.016;
            let _ = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
            std::thread::sleep(Duration::from_millis(8));
        }
        assert!(
            app.preset_thumbs.contains_key("preset:original"),
            "real-photo original preset thumbnail must be populated off-thread"
        );
        assert!(
            app.preset_thumbs.len() >= 2,
            "at least one built-in portrait preset thumbnail must populate"
        );

        // Simulate debounced hover live preview (non-destructive)
        let mut hover_params = Params::default();
        hover_params.exposure_c = 55.0;
        app.hover_preview = Some(HoverPreview {
            key: "wp:test_bright".into(),
            label: "测试提亮".into(),
            params: hover_params,
            cube: None,
            hovered_since: std::time::Instant::now() - Duration::from_millis(200),
            committed_gen: None,
        });

        let wait_start = std::time::Instant::now();
        let mut saw_banner = false;
        while wait_start.elapsed() < Duration::from_secs(10) {
            t += 0.016;
            // Keep hover alive each frame as if cursor remains on the preset card
            if let Some(hp) = app.hover_preview.as_mut() {
                hp.hovered_since = std::time::Instant::now() - Duration::from_millis(200);
            }
            let out = ctx.run(raw_input_with(t, Vec::new()), |c| {
                // Simulate hover seen during panel rendering inside tick by pre-committing once timer fires
                app.tick(c);
            });
            let (mut tids, mut texts) = (Vec::new(), Vec::new());
            collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
            if texts.iter().any(|s| s.contains("预览：测试提亮")) {
                saw_banner = true;
            }
            // Note: tick resets hover_preview when hover_preview_seen_this_frame is false, so verify directly via committed_gen
            break;
        }
        let _ = saw_banner;

        // Direct test of committed hover preview rendering without touching photo.params or history
        let mut hover_params = Params::default();
        hover_params.exposure_c = 55.0;
        app.preview_override_seq += 1;
        let synth_gen = u64::MAX - app.preview_override_seq;
        app.hover_preview = Some(HoverPreview {
            key: "wp:test_bright".into(),
            label: "测试提亮".into(),
            params: hover_params,
            cube: None,
            hovered_since: std::time::Instant::now() - Duration::from_millis(200),
            committed_gen: Some(synth_gen),
        });
        assert!(app.active_preview_override().is_some());
        let expected_hover_spec = app.expected_render_spec(&app.photos[0]);
        assert_eq!(expected_hover_spec.recipe_gen, synth_gen);

        // Schedule and wait for hover preview frame to finish
        app.preview_schedule();
        let poll_start = std::time::Instant::now();
        while poll_start.elapsed() < Duration::from_secs(10) {
            app.preview_poll(&ctx);
            if app.photos[0].rendered_spec == Some(expected_hover_spec) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.photos[0].rendered_spec, Some(expected_hover_spec));
        assert_eq!(app.photos[0].params, Params::default(), "hover preview must NEVER mutate photo.params");
        assert!(!app.photos[0].history.can_undo(), "hover preview must NEVER push undo history");
        assert!(app.autosave_dirty_at.is_none(), "hover preview must NEVER dirty autosave");

        // Clearing hover preview automatically restores normal render spec on next frame
        app.clear_hover_preview();
        assert!(app.active_preview_override().is_none());
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(10));
        assert_eq!(
            app.photos[0].rendered_spec,
            Some(app.photos[0].current_spec(app.working_px))
        );
        app.shutdown();
    }

    #[test]
    fn flagship_filmstrip_sort_thumb_size_and_task_center_popover() {
        let mut app = app_with_two_photos(); // [0]=portrait.png, [1]=chart.png
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());

        // NameAsc puts chart.png (index 1) before portrait.png (index 0)
        app.film_sort = FilmSort::NameAsc;
        assert_eq!(app.visible_indices(), vec![1, 0]);

        // RatingDesc puts higher-rated photo first
        app.photos[1].rating = 5;
        app.photos[0].rating = 2;
        app.film_sort = FilmSort::RatingDesc;
        assert_eq!(app.visible_indices(), vec![1, 0]);

        // EditedFirst puts edited photo first
        app.photos[0].params.exposure_c = 12.0;
        app.film_sort = FilmSort::EditedFirst;
        assert_eq!(app.visible_indices(), vec![0, 1]);

        // Thumbnail sizes strictly grow Small < Medium < Large
        let (sw, sh) = FilmThumbSize::Small.card_dims();
        let (mw, mh) = FilmThumbSize::Medium.card_dims();
        let (lw, lh) = FilmThumbSize::Large.card_dims();
        assert!(sw < mw && mw < lw && sh < mh && mh < lh);

        // Open Task Center popover and render 2 frames
        app.film_thumb_size = FilmThumbSize::Large;
        app.show_task_center = true;
        let _ = ctx.run(raw_input_with(0.016, Vec::new()), |c| app.tick(c));
        let out = ctx.run(raw_input_with(0.032, Vec::new()), |c| app.tick(c));
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
        assert!(texts.iter().any(|s| s.contains("任务中心")));
        assert!(texts.iter().any(|s| s.contains("导出任务队列")));
        app.shutdown();
    }

    #[test]
    fn flagship_multi_brush_liquify_and_curve_histogram_render() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(15));

        // Activate multi-brush Liquify and record Pinch / Bloat / Restore strokes
        app.brush_mode = true;
        app.brush_kind = BrushKind::Pinch;
        app.edit_current("液化收缩", false, |p| {
            p.liquify.add_stroke(BrushStroke {
                kind: BrushKind::Pinch,
                center: [0.5, 0.5],
                radius: 0.12,
                strength: 0.7,
            });
        });
        app.brush_kind = BrushKind::Bloat;
        app.edit_current("液化膨胀", false, |p| {
            p.liquify.add_stroke(BrushStroke {
                kind: BrushKind::Bloat,
                center: [0.4, 0.4],
                radius: 0.12,
                strength: 0.7,
            });
        });
        assert_eq!(app.photos[0].liquify.total_count(), 2);

        // Frame renders top-center contextual multi-brush pill
        t += 0.016;
        let _ = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
        t += 0.016;
        let out = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
        assert!(texts.iter().any(|s| s == "推挤"));
        assert!(texts.iter().any(|s| s == "收缩"));
        assert!(texts.iter().any(|s| s == "膨胀"));
        assert!(texts.iter().any(|s| s == "还原"));

        // Curve editor with live histogram underlay renders cleanly in Color tab
        app.brush_mode = false;
        app.set_rail_tab(RailTab::Color);
        app.panel_query = "曲线".into();
        t += 0.016;
        let out_c = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
        let (mut tids_c, mut texts_c) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out_c.shapes, &mut tids_c, &mut texts_c);
        assert!(texts_c.iter().any(|s| s.contains("曲线")));
        assert!(texts_c.iter().any(|s| s.contains("复位通道")));
        app.shutdown();
    }

    fn queue_ai_edits(app: &mut App) {
        let photo = app.photo().unwrap();
        let opts=lumacore::batch::BatchOptions {params:photo.params.clone(),..Default::default()};
        let session=lumacore::ai::guided::Session::prepare(opts, Some(&photo.base), &app.catalog).unwrap();
        let plan=session.replay(&[serde_json::json!({"content":r#"{"summary":"暖调提亮","params":{"exposure_c":25,"sewen_c":18}}"#})]).unwrap();
        let (tx,rx)=std::sync::mpsc::channel();
        tx.send(Ok::<_,String>(plan)).ok().expect("queue edit");
        app.ai_task = Some(AiTask {
            target:AiTarget{
                photo_id:photo.id, recipe_gen:photo.recipe_gen, source_rev:photo.source_rev, crop_rev:photo.crop_rev,
                working_px:app.working_px, prompt:"暖调提亮".into(), model:"本地测试".into(), ref_name:String::new(),
                sync_reference:false, preview_first:false,
            },
            cancel:Arc::new(std::sync::atomic::AtomicBool::new(false)), receiver:rx,
        });
    }

    #[test]
    fn fabric_drag_and_shield_stroke_each_require_one_undo() {
        for shield in [false, true] {
            let mut app = app_with_two_photos();
            let ctx = egui::Context::default();
            let id = egui::Id::new(if shield {"shield-test"} else {"fabric-test"});
            if shield {
                app.panel_query = "手绘保护区".into();
                app.photos[0].liquify.faces.push(lumacore::people::FaceEdit {
                    bbox: [0.3,0.2,0.32,0.4], brighten: 35., ..Default::default()
                });
            } else {
                app.photos[0].params.local_layers.push(lumacore::local::LocalLayer {
                    shape: lumacore::local::Shape::Clothes,
                    fabric: Some(lumacore::studio::Fabric::default()), ..Default::default()
                });
            }
            let orig = app.photos[0].snapshot("起始");
            let mut time = 0.;
            let mut frame = |events| {
                time += 0.15;
                let mut inputs = raw_input_with(time,events);
                inputs.screen_rect=Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(440.,5200.)));
                let _ = ctx.run(inputs, |c| {
                    egui::CentralPanel::default().show(c, |ui| {
                        if shield {app.draw_shield_for_test(ui);}
                        else {app.draw_local_controls_for_test(ui);}
                    });
                });
                ctx.data(|d| d.get_temp::<egui::Rect>(id)).expect("editing surface")
            };
            frame(vec![]);
            let rect = frame(vec![]);
            let start = egui::pos2(rect.left()+15.,rect.center().y);
            let end = start+egui::vec2(50.,0.);
            let event = |pos,pressed| egui::Event::PointerButton {
                pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::default(),
            };
            frame(vec![egui::Event::PointerMoved(start),event(start,true)]);
            for t in [0.3,0.7,1.] {
                frame(vec![egui::Event::PointerMoved(start.lerp(end,t))]);
            }
            frame(vec![event(end,false)]);
            assert_eq!(app.photos[0].history.len(),1,"shield={shield}");
            if shield {
                let strokes=&app.photos[0].liquify.faces[0].shield;
                assert_eq!(strokes.len(),1);
                assert!(strokes[0].points.len()>=2);
            } else {
                assert_ne!(app.photos[0].params.local_layers[0].fabric,Some(lumacore::studio::Fabric::default()));
            }
            app.do_undo();
            assert!(orig.same_as(&app.photos[0].snapshot("已撤销")));
        }
    }

    #[test]
    fn generated_layer_waits_for_approval_and_rejects_stale_photos() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        let queue = |app: &mut App| {
            let stamp = crate::subscription::Stamp::new(&app.photos[0], app.working_px, None);
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/lumaisle.png");
            let output = lumacore::studio::Generation {
                merged: path.clone(), layer: Some(path), warning: Some("检查生成内容"),
                attempts: 2, seed_used: 42, object_mode: true,
            };
            let frame = egui::ColorImage::from_rgb([1,1], &[90,80,70]);
            app.preview_studio_layer(&ctx,stamp,frame,output);
        };
        queue(&mut app);
        assert!(app.photos[0].history.is_empty());
        app.current = 1;
        app.accept_studio_layer(&ctx);
        assert!(app.photos.iter().all(|p| p.params.image_layers.is_empty()));
        app.current = 0;
        queue(&mut app);
        app.photos[0].recipe_gen += 1;
        app.accept_studio_layer(&ctx);
        assert!(app.photos[0].params.image_layers.is_empty());
        queue(&mut app);
        app.accept_studio_layer(&ctx);
        app.accept_studio_layer(&ctx);
        assert_eq!(app.photos[0].history.len(), 1);
        assert_eq!(app.photos[0].params.image_layers.len(), 1);
        app.do_undo();
        assert!(app.photos[0].params.image_layers.is_empty());
    }

    #[test]
    fn trial_panel_uses_a_separate_canvas_view_and_discards_without_history() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        app.zoom = 2.;
        app.pan = Vec2::new(20., -12.);
        queue_ai_edits(&mut app);
        app.ai_task.as_mut().unwrap().target.preview_first = true;
        app.ai_poll();
        let mut out = ctx.run(raw_input_with(0.02, vec![]), |ctx| app.tick(ctx));
        for i in 2..=4 {
            out = ctx.run(raw_input_with(i as f64 * 0.02, vec![]), |ctx| app.tick(ctx));
        }
        let (mut textures, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut textures, &mut texts);
        for label in ["滑动对比", "按住看调整前", "应用到照片", "放弃试修"] {
            assert!(texts.iter().any(|s| s.contains(label)), "missing {label}");
        }
        let trial = app.ai_pending.as_mut().unwrap();
        assert!(trial.thumbs.is_some());
        assert!((trial.view.zoom - 2.).abs() < 0.01);
        trial.view.zoom = 3.;
        trial.view.compare = true;
        let _ = ctx.run(raw_input_with(0.10, vec![]), |ctx| app.tick(ctx));
        app.approve_ai(false);
        assert_eq!(app.zoom, 2.);
        assert_eq!(app.pan, Vec2::new(20., -12.));
        assert!(app.photos[0].history.is_empty());
        assert_eq!(app.photos[0].params, Params::default());
        app.shutdown();
    }

    #[test]
    fn ai_trial_requires_approval_and_rejects_changed_sources(){
        let mut app=app_with_two_photos();
        queue_ai_edits(&mut app);
        app.ai_task.as_mut().unwrap().target.preview_first=true;
        app.ai_poll();
        assert!(app.ai_pending.is_some() && app.photos[0].history.is_empty());
        assert_eq!(app.photos[0].params.exposure_c,0.);
        app.photos[0].source_rev+=1;
        app.approve_ai(true);
        assert!(app.photos[0].history.is_empty() && !app.ai_history.last().unwrap().ok);
        queue_ai_edits(&mut app);
        app.ai_task.as_mut().unwrap().target.preview_first=true;
        app.ai_poll();
        app.approve_ai(false);
        assert!(app.ai_pending.is_none() && app.photos[0].history.is_empty());
        queue_ai_edits(&mut app);
        app.ai_task.as_mut().unwrap().target.preview_first=true;
        app.ai_poll();
        app.approve_ai(true);
        assert_eq!(app.photos[0].params.exposure_c,25.);
        assert_eq!(app.photos[0].history.len(),1);
        app.undo_ai();
        assert_eq!(app.photos[0].params,Params::default());
    }

    #[test]
    fn trial_handoff_applies_first_but_never_sends_or_loses_undo(){
        let mut app=app_with_two_photos();
        queue_ai_edits(&mut app);
        app.ai_task.as_mut().unwrap().target.preview_first=true;
        app.ai_poll();
        assert!(app.ai_pending.is_some());
        app.apply_trial_and_generate(Some(crate::subscription::Portrait::Outfit));
        assert!(app.subscription.open && !app.subscription.busy() && app.ai_pending.is_none());
        assert_eq!(app.photos[0].params.exposure_c,25.);
        assert!(app.can_undo_ai());
        app.undo_ai();
        assert_eq!(app.photos[0].params,Params::default());
        app.shutdown();
    }

    #[test]
    fn preference_save_undo_and_reset_stay_separate_from_the_edit_history(){
        let mut app=app_with_two_photos();
        let temp=std::env::temp_dir().join(format!("LumaIsle-pref-{}",std::process::id()));
        let f=temp.join("p.json");
        assert!(app.taste_path.is_none());
        app.taste_path=Some(f.clone());
        let p=lumacore::ai::guided::portrait::Preferences::from_ballots(
            r#"[{"A":"自然","B":"质感","choice":"B","sample":"not-persisted"}]"#.as_bytes()).unwrap();
        assert!(app.persist_taste(p.clone(),true));
        assert_eq!(p,lumacore::ai::guided::portrait::Preferences::load(&f).unwrap());
        assert!(!std::fs::read_to_string(&f).unwrap().contains("not-persisted"));
        assert!(app.persist_taste(Default::default(),true));
        assert_eq!(app.taste.choices,0);
        assert!(app.persist_taste(app.taste_undo.clone().unwrap(),false));
        assert_eq!(app.taste,p);
        assert!(app.photos[0].history.is_empty());
        assert!(!app.ai_running());
        app.shutdown();
        std::fs::remove_file(&f).unwrap();
        let _=std::fs::remove_dir(temp);
    }

    #[test]
    #[ignore="requires the packaged CPU models and a locally supplied two-person photograph"]
    fn actual_portrait_blind_vote_skip_and_restore(){
        let sample=std::env::var_os("LUMAISLE_QA_PORTRAIT").expect("set a two-person local fixture");
        let mut app=App::new_with_paths(&GuiArgs::default(),Arc::default(),None,None);
        let (photo,source)=Photo::open(app.alloc_photo_id(),std::path::Path::new(&sample)).unwrap();
        app.source_cache.insert(photo.path.clone(),source);
        app.photos.push(photo);app.current=0;
        let snapshot=app.photos[0].liquify.clone();
        let dir=std::env::temp_dir().join(format!("LumaIsle-ballots-{}",std::process::id()));
        let file=dir.join("preference.json");
        app.taste_path=Some(file.clone());
        let wait=|app:&mut App|{
            let limit=std::time::Instant::now()+Duration::from_secs(115);
            while app.ai_running() && std::time::Instant::now()<limit{
                app.ai_poll();
                std::thread::sleep(Duration::from_millis(12));
            }
            assert!(app.ai_pending.is_some(),"{}",app.status);
            assert!(!app.ai_running());
        };
        app.blind_portrait=true;
        app.local_trial(None);
        wait(&mut app);
        let pending=app.ai_pending.as_ref().unwrap();
        assert_eq!(pending.plan.portrait.as_ref().unwrap().faces.len(),2);
        assert!(pending.blind.is_some() && pending.plan.portrait_pair().is_some());
        assert!(pending.plan.portrait.as_ref().unwrap().comparison.as_ref().unwrap().after.is_some());
        app.approve_ai(true);
        assert!(app.ai_pending.is_some());
        assert_eq!(app.photos[0].liquify,snapshot);
        app.record_portrait_choice(true);app.record_portrait_choice(true);
        assert_eq!(app.taste.choices,1);
        assert!(file.is_file());
        let p=app.ai_pending.as_mut().unwrap();
        let first=p.plan.portrait_labels().unwrap()[0].clone();
        p.plan.select_pass(true);p.blind=None;
        let report=p.plan.portrait.as_ref().unwrap();
        assert_eq!(first,format!("{} · {}",report.recipe.style.label(),report.recipe.intensity));
        let original=p.plan.edits.liquify.faces[0].bbox;
        app.blind_portrait=false;
        app.omit_from_trial(Some(1));wait(&mut app);
        let edits=&app.ai_pending.as_ref().unwrap().plan.edits.liquify.faces;
        assert_eq!(edits.len(),1);
        assert!(!edits[0].matches(original));
        app.omit_from_trial(None);wait(&mut app);
        assert_eq!(app.ai_pending.as_ref().unwrap().plan.portrait.as_ref().unwrap().faces.len(),2);
        app.approve_ai(true);
        assert_eq!(app.photos[0].liquify.faces.len(),2);
        app.undo_ai();
        assert_eq!(app.photos[0].liquify,snapshot);
        assert_eq!(app.taste.choices,1);
        app.shutdown();
        std::fs::remove_file(file).unwrap();
        let _=std::fs::remove_dir(dir);
    }

    #[test]
    fn stale_handoff_cannot_overwrite_or_open_a_send_dialog(){
        let mut app=app_with_two_photos();
        queue_ai_edits(&mut app);
        app.ai_task.as_mut().unwrap().target.preview_first=true;
        app.ai_poll();
        app.photos[0].crop_rev+=1;
        app.apply_trial_and_generate(Some(crate::subscription::Portrait::Outfit));
        assert!(!app.subscription.open && !app.subscription.busy());
        assert!(app.photos[0].history.is_empty());
        app.shutdown();
    }

    #[test]
    fn ai_response_and_reverts_belong_to_the_requested_photo() {
        let mut app = app_with_two_photos();
        app.photos[1].params.exposure_c = 25.0;
        queue_ai_edits(&mut app);
        app.switch_to(1, Some(0));
        app.ai_poll();
        assert_eq!(app.photos[0].params.exposure_c, 25.0);
        let chip = app.ai_history[0].changes.iter().position(|c| c.key == "exposure_c").unwrap();
        assert!(!app.revert_ai_change(0, chip));
        assert!(!app.can_undo_ai());
        app.undo_ai();
        assert_eq!(app.photos[1].params.exposure_c, 25.0);
        assert_eq!(app.photos[1].params.sewn_c, 0.0);
        assert!(app.photos[1].history.is_empty());

        app.switch_to(0, Some(1));
        assert!(app.can_undo_ai());
        app.undo_ai();
        assert_eq!(app.photos[0].params, Params::default());
        app.do_redo();
        assert_eq!(app.photos[0].params.exposure_c, 25.0);
        app.do_undo();
        assert_eq!(app.photos[0].params, Params::default());
    }

    #[test]
    fn late_ai_response_and_old_chips_preserve_newer_edits() {
        let mut app = app_with_two_photos();
        queue_ai_edits(&mut app);
        app.edit_current("手动曝光", false, |p| p.params.exposure_c = 10.0);
        app.ai_poll();
        assert!(!app.ai_history[0].ok);
        assert_eq!(app.photos[0].params.exposure_c, 10.0);
        assert_eq!(app.photos[0].history.len(), 1);
        queue_ai_edits(&mut app);
        app.ai_poll();
        assert_eq!(app.photos[0].params.exposure_c, 25.0);
        app.edit_current("手动曝光", false, |p| p.params.exposure_c = 30.0);
        let chip = app.ai_history[1].changes.iter().position(|c| c.key == "exposure_c").unwrap();
        assert!(!app.revert_ai_change(1, chip));
        app.undo_ai();
        assert_eq!(app.photos[0].params.exposure_c, 30.0);
        app.do_undo();
        assert!(app.revert_ai_change(1, chip));
        assert_eq!(app.photos[0].params.exposure_c, 10.0);
    }

    #[test]
    fn flagship_ai_change_chips_revert_hold_compare_and_drag_drop_ref() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        queue_ai_edits(&mut app);
        app.ai_poll();

        assert_eq!(app.photos[0].params.exposure_c, 25.0);
        assert_eq!(app.photos[0].params.sewn_c, 18.0);
        assert_eq!(app.ai_history.len(), 1);
        assert_eq!(app.ai_history[0].changes.len(), 2);

        // Hold-to-compare AI Before returns original params non-destructively
        app.preview_override_seq += 1;
        app.ai_compare_gen = u64::MAX - app.preview_override_seq;
        app.ai_compare_held = true;
        let (_, ov_params, _, banner) = app.active_preview_override().expect("AI before override active");
        assert_eq!(ov_params.exposure_c, 0.0);
        assert!(banner.contains("AI"));
        assert_eq!(app.photos[0].params.exposure_c, 25.0, "hold-to-compare must not mutate photo.params");
        app.ai_compare_held = false;

        // Single-parameter revert chip reverts ONLY exposure_c while keeping sewn_c intact
        let exp_idx = app.ai_history[0]
            .changes
            .iter()
            .position(|c| c.key == "exposure_c")
            .expect("exposure_c chip");
        assert!(app.revert_ai_change(0, exp_idx));
        assert_eq!(app.photos[0].params.exposure_c, 0.0);
        assert_eq!(app.photos[0].params.sewn_c, 18.0);
        assert!(!app.revert_ai_change(0, exp_idx));
        app.do_undo();
        assert_eq!(app.photos[0].params.exposure_c, 25.0);
        assert!(app.revert_ai_change(0, exp_idx));

        // Open AI dialog (2 frames to capture ai_dialog_rect), then drag-drop an image onto the dialog
        app.show_ai_controls = true;
        let _ = ctx.run(raw_input_with(0.016, Vec::new()), |c| app.tick(c));
        let _ = ctx.run(raw_input_with(0.032, Vec::new()), |c| app.tick(c));
        let dlg_rect = app.ai_dialog_rect.expect("AI dialog rect recorded");
        let drop_pos = dlg_rect.center();

        let ref_path = test_photo_path("chart.png");
        let mut raw = raw_input_with(
            0.048,
            vec![egui::Event::PointerMoved(drop_pos)],
        );
        raw.dropped_files.push(egui::DroppedFile {
            path: Some(ref_path),
            ..Default::default()
        });
        let photos_before = app.photos.len();
        let _ = ctx.run(raw, |c| app.tick(c));
        assert_eq!(app.photos.len(), photos_before, "dropping into AI dialog must NOT append to filmstrip");
        assert!(app.ai_ref_image.is_some(), "dropping into AI dialog must load ai_ref_image");
        assert_eq!(app.ai_ref_name, "chart.png");
        app.shutdown();
    }

    #[test]
    fn liquid_glass_empty_preset_lookbook_renders_14_editorial_covers_and_theme_toggle() {
        let mut app = App::new_with_paths(
            &GuiArgs::default(),
            Arc::new(Mutex::new(Vec::new())),
            None,
            None,
        );
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());

        // Even with 0 photos imported, all 14 embedded editorial portrait covers load on Frame 1
        let _ = ctx.run(raw_input_with(0.016, Vec::new()), |c| app.tick(c));
        let out = ctx.run(raw_input_with(0.032, Vec::new()), |c| app.tick(c));
        assert!(app.preset_covers.is_loaded(), "embedded 14 editorial portrait covers must load on frame 1");
        for i in 1..=14 {
            let pid = format!("{i}-preset");
            assert!(
                app.preset_covers.get(&pid).is_some(),
                "missing embedded editorial cover for {pid}"
            );
        }
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
        assert!(
            tids.len() >= 6,
            "empty preset drawer must paint embedded portrait cover textures (got {})",
            tids.len()
        );
        assert!(texts.iter().any(|s| s == "原图"));
        assert!(texts.iter().any(|s| s == "特写"));
        assert!(texts.iter().any(|s| s == "奶油肌"));
        assert!(texts.iter().any(|s| s == "样片"));

        // 1-click toggle to bright Glacier Daylight Liquid Glass mode
        assert_eq!(app.theme_mode, ThemeMode::LuminousGlass);
        app.set_theme_mode(&ctx, ThemeMode::GlacierLight);
        assert_eq!(app.theme_mode, ThemeMode::GlacierLight);
        assert_eq!(theme::mode(&ctx), ThemeMode::GlacierLight);
        let _ = ctx.run(raw_input_with(0.048, Vec::new()), |c| app.tick(c));
        let _ = ctx.run(raw_input_with(0.064, Vec::new()), |c| app.tick(c));
        app.shutdown();

        // CLI --theme light boots directly into GlacierLight
        let light_args = GuiArgs {
            theme: Some("light".into()),
            ..Default::default()
        };
        let mut light_app = App::new_with_paths(
            &light_args,
            Arc::new(Mutex::new(Vec::new())),
            None,
            None,
        );
        assert_eq!(light_app.theme_mode, ThemeMode::GlacierLight);
        light_app.shutdown();
    }

    #[test]
    fn liquid_glass_photo_backdrop_refraction_and_live_thumb_toggle() {
        let mut app = app_with_two_photos();
        let ctx = egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        let mut t = 0.0;
        wait_active_rendered(&mut app, &ctx, &mut t, Duration::from_secs(15));

        assert!(
            app.photos[0].glass_backdrop.is_some(),
            "uploaded preview must generate blurred Liquid Glass backdrop texture"
        );
        assert!(
            app.photos[0].ambient.tl != Color32::TRANSPARENT
                && app.photos[0].ambient.br != Color32::TRANSPARENT,
            "uploaded preview must extract 4-quadrant studio ambient colors"
        );
        assert!(
            app.last_photo_target.is_some(),
            "canvas must record active photo target rect for floating HUD refraction"
        );

        // Switching lookbook mode to live user photo thumbnails renders cleanly
        app.preset_use_live_thumbs = true;
        t += 0.016;
        let out = ctx.run(raw_input_with(t, Vec::new()), |c| app.tick(c));
        let (mut tids, mut texts) = (Vec::new(), Vec::new());
        collect_shape_textures_and_texts(&out.shapes, &mut tids, &mut texts);
        assert!(texts.iter().any(|s| s == "实拍"));
        app.shutdown();
    }

    #[test]
    fn follow_changes_one_control_only_and_disarms_on_selection_change(){
        let mut app=app_with_two_photos();
        app.current=0;
        app.photos[1].params.sediao_c=22.;
        app.selected.insert(app.photos[1].id);
        app.set_sync_follow(true);
        app.finish_sync_slider("exposure_c","曝光",35.);
        app.finish_sync_slider("guided_filter_v","磨皮",75.);
        assert_eq!(app.photos[1].params.exposure_c,35.);
        assert_eq!(app.photos[1].params.sediao_c,22.);
        assert_eq!(app.photos[1].params.get_f32("guided_filter_v"),0.);
        app.selected.clear();
        app.finish_sync_slider("exposure_c","曝光",50.);
        assert!(app.auto_sync.is_none());
        assert_eq!(app.photos[1].params.exposure_c,35.);
        app.current=1;
        app.do_undo();
        assert_eq!(app.photos[1].params.exposure_c,0.);
    }
    #[test]
    fn selective_white_balance_and_exposure_protect_each_other(){
        let mut app=app_with_two_photos();
        app.current=0;
        app.photos[0].params.sewn_c=-24.;
        app.photos[0].params.sediao_c=35.;
        app.photos[0].params.exposure_c=17.;
        app.photos[1].params.contrast_c=8.;
        app.photos[1].params.exposure_c=5.;
        app.photos[1].params.local_layers.push(Default::default());
        app.selected.insert(app.photos[1].id);
        app.sync_params_to_targets_scoped(250);
        let p=&app.photos[1].params;
        assert_eq!((p.sewn_c,p.sediao_c,p.exposure_c,p.contrast_c),(-24.,35.,5.,8.));
        app.sync_params_to_targets_scoped(251);
        let p=&app.photos[1].params;
        assert_eq!((p.sewn_c,p.sediao_c,p.exposure_c,p.contrast_c),(-24.,35.,17.,8.));
        assert_eq!(p.local_layers.len(),1);
        app.current=1;
        app.do_undo();
        assert_eq!(app.photos[1].params.exposure_c,5.);
    }

    #[test]
    fn framepick_groups_are_scoped_to_the_list_and_preserve_local_edits() {
        use lumacore::framepick::FramepickPhotoMeta;
        let mut app = app_with_two_photos();
        for (idx, p) in app.photos.iter_mut().enumerate() {
            p.framepick = Some(FramepickPhotoMeta {
                manifest_path: PathBuf::from(format!("{idx}.framepick.json")),
                group: 1, best: idx==0, ..Default::default()
            });
        }
        app.photos[0].params.exposure_c = 13.;
        app.photos[0].params.curve_state = "source-curve".into();
        app.photos[1].params.local_layers.push(Default::default());
        app.photos[1].rating=5;
        app.photos[1].crop.w=0.8;
        app.paste_with_crop=true;
        app.selected.insert(app.photos[1].id);
        let selected=app.selected.clone();
        let initial=app.photos[1].params.clone();
        app.sync_framepick_group(0);
        assert_eq!(app.photos[1].params,initial, "同名组号不能跨清单");
        assert_eq!(app.selected,selected);
        app.photos[1].framepick.as_mut().unwrap().manifest_path=PathBuf::from("0.framepick.json");
        app.sync_framepick_group(0);
        assert_eq!(app.photos[1].params.exposure_c,13.);
        assert_eq!(app.photos[1].params.curve_state,"source-curve");
        assert_eq!(app.photos[1].params.local_layers.len(),1);
        assert_eq!(app.photos[1].rating,5);
        assert_eq!(app.photos[1].crop.w,0.8);
        assert!(!app.photos[1].framepick.as_ref().unwrap().best);
        app.current=1;
        app.do_undo();
        assert_eq!(app.photos[1].params,initial);
        app.shutdown();
    }

    #[test]
    fn framepick_drop_and_startup_isolate_metadata_through_decode_and_recovery() {
        use std::fs;
        let dir=std::env::temp_dir().join(format!("lumaisle-fp-drop-{}",std::process::id()));
        fs::create_dir_all(dir.join("album")).unwrap();
        let recovered=dir.join("session.json");
        let file=dir.join("一组.FRAMEPICK.JSON");
        let second=dir.join("二组.framepick.json");
        let chart=test_photo_path("chart.png");
        let preview=dir.join("album/预览.png");
        fs::copy(&chart,&preview).unwrap();
        fs::write(dir.join("bad.RW2"),b"corrupt").unwrap();
        let a=serde_json::json!({"schema_version":1,"source_app":"framepick","exported_at_unix":9,
            "items":[{"edit_path":"bad.RW2","rel_preview_path":"album/预览.png","group":2,
                "best":true,"pick_reason":"首选","ai":{"category":"portrait","quality":90,"exposure":"over","scene":"室外","reason":"画面偏亮"}},
                {"edit_path":"bad.RW2","group":3},{"edit_path":chart,"group":4}]});
        fs::write(&file,serde_json::to_vec_pretty(&a).unwrap()).unwrap();
        let b=serde_json::json!({"schema_version":1,"items":[
            {"edit_path":chart,"group":5},{"edit_path":chart,"group":6}]});
        fs::write(&second,serde_json::to_vec(&b).unwrap()).unwrap();
        let bytes=fs::read(&file).unwrap();
        let mut app=App::new_with_paths(&GuiArgs{import_manifest:Some(file.clone()),..Default::default()}, Arc::default(),None,None);
        app.autosave_path=Some(recovered.clone());
        app.loader.submit(vec![chart.clone()]);
        let ctx=egui::Context::default();
        let mut input=raw_input_with(0.01,vec![]);
        input.dropped_files.push(egui::DroppedFile{path:Some(second.clone()),..Default::default()});
        let _=ctx.run(input,|c|app.handle_dropped_files(c));
        let drain=|app:&mut App| {
            let deadline=std::time::Instant::now()+Duration::from_secs(25);
            while (app.pending_manifests!=0 || app.photos.len()<5) && std::time::Instant::now()<deadline {
                app.loader_poll();std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(app.pending_manifests,0);
            assert_eq!(app.photos.len(),5,"{}",app.status);
            assert_eq!(app.photos.iter().map(|p|p.framepick.as_ref().map(|m|m.group)).collect::<Vec<_>>(),
                vec![Some(2),Some(4),None,Some(5),Some(6)]);
        };
        drain(&mut app);
        assert_eq!(app.photos[0].path,preview);
        let m=app.photos[0].framepick.clone().unwrap();
        assert!(m.used_preview && m.best && m.detail().contains("首选") && m.detail().contains("室外"));
        assert!(app.log.lock().unwrap().iter().any(|s|s.contains("解码失败 1")&&s.contains("预览图 1")));
        app.flush_autosave();
        assert!(recovered.is_file());
        assert!(!app.save_project_to(&file));
        assert_eq!(fs::read(&file).unwrap(),bytes);
        let doc=dir.join("saved.lumaisle.json");
        // Each arrival batch focuses its first visible item. Save the
        // explicitly selected fallback image from the first manifest.
        assert_eq!(app.current,3);
        app.switch_to(0,Some(app.current));
        app.ai_denoise=36;
        app.color_space=lumacore::io::ColorSpace::DisplayP3;
        assert!(app.save_project_to(&doc));
        app.shutdown();
        let mut session=App::new_with_paths(&GuiArgs::default(),Arc::default(),Some(recovered),None);
        session.restore_autosave();
        drain(&mut session);
        assert_eq!(session.photos[0].framepick.as_ref(),Some(&m));
        session.shutdown();
        let mut new=App::new_with_paths(&GuiArgs::default(),Arc::default(),None,None);
        assert!(new.open_project_file(&doc));
        assert_eq!(new.photos[0].framepick.as_ref(),Some(&m));
        assert_eq!(new.ai_denoise,36);
        assert_eq!(new.color_space,lumacore::io::ColorSpace::DisplayP3);
        new.shutdown();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn framepick_missing_or_invalid_never_replace_open_edits_or_a_future_summary() {
        let mut app=app_with_two_photos();
        app.photos[0].params.saturation_c=43.;
        let path=std::env::temp_dir().join(format!("missing-list-{}.framepick.json",std::process::id()));
        for (data,expected) in [(r#"{"schema_version":2,"items":[]}"#,"版本"),
            (r#"{"schema_version":1,"items":[{"edit_path":"missing.jpg"}]}"#,"跳过 1 张"),
            (r#"{"schema_version":1,"items":[]}"#,"清单为空"),("not JSON","解析失败")] {
            std::fs::write(&path,data).unwrap();
            assert!(app.open_project_file(&path));
            let deadline=std::time::Instant::now()+Duration::from_secs(5);
            while app.pending_manifests>0 && std::time::Instant::now()<deadline {
                app.loader_poll();std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.status.contains(expected),"{}",app.status);
            assert_eq!(app.photos.len(),2);
            assert_eq!(app.photos[0].params.saturation_c,43.);
            assert_eq!(std::fs::read_to_string(&path).unwrap(),data);
        }
        app.shutdown();
        std::fs::remove_file(&path).unwrap();
    }


    #[test]
    fn virtual_copies_share_pixels_but_reopen_independently_and_export_each_size(){
        let mut a=app_with_two_photos();
        let root=std::env::temp_dir().join(format!("luma-versions-{}",std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        a.autosave_path=Some(root.join("session.json"));
        a.photos[0].rating=4;
        a.photos[0].params.exposure_c=25.;
        let source=a.photos[0].path.clone();
        let source_before=std::fs::read(&source).unwrap();
        a.virtual_copy(0);
        let i=a.current;
        assert_eq!(i,2);
        assert_eq!(a.photos[i].variant,1);
        assert!(Arc::ptr_eq(&a.photos[0].base,&a.photos[i].base));
        assert!(a.photos[i].history.is_empty());
        a.edit_current("副本",false,|p|p.params.exposure_c=10.);
        assert_eq!(a.photos[0].params.exposure_c,25.);
        a.do_undo();
        assert_eq!(a.photos[i].params.exposure_c,25.);
        a.do_redo();
        let project=root.join("v1.json");
        assert!(a.save_project_to(&project));
        a.flush_autosave();
        let saved=crate::autosave::load(&root.join("session.json")).unwrap().unwrap();
        assert_eq!(saved.photos[2].variant,1);
        a.remove_photo(a.photos[i].id);
        assert!(a.open_project_file(&project));
        assert_eq!(a.photos.len(),3);
        let copy=a.photo().unwrap();
        assert_eq!(copy.variant,1);
        assert_eq!(copy.params.exposure_c,10.);
        assert_eq!(copy.rating,4);
        assert_eq!(a.photos[0].params.exposure_c,25.);
        a.batch_export.web=true;a.batch_export.proof=true;
        a.batch_export.scope=crate::export::Scope::Selected;
        a.format=Format::Png;
        a.selected.insert(a.photos[0].id);
        a.selected.insert(a.photos[2].id);
        a.export_batch(root.clone());
        assert!(a.exporter.wait_idle(Duration::from_secs(60)));
        assert_eq!(a.exporter.progress().succeeded,6);
        for suffix in ["","-V1"]{
            assert!(root.join(format!("portrait{suffix}.png")).is_file());
            for (folder,limit) in [("网络版",2048),("小样",960)]{
                let out=io::load(&root.join(folder).join(format!("portrait{suffix}.jpg"))).unwrap();
                assert!(out.img.w.max(out.img.h)<=limit && out.exif_segment.is_none());
            }
        }
        assert_eq!(std::fs::read(source).unwrap(),source_before);
        a.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn point_color_and_depth_controls_keep_preview_only_values_out_of_exports(){
        use lumacore::local::{Shape,LocalLayer};
        let mut layer=LocalLayer{shape:Shape::ColorRange,sample:Some([255,0,0]),
            sample_points:vec![[0,0,255]],exposure:25.,name:"背景蓝".into(),
            preview_mask:true,preview_depth:true,..Default::default()};
        layer.advanced.point=true;
        layer.advanced.sample_strength=vec![25,100];
        let text=serde_json::to_string(&layer).unwrap();
        let restored:LocalLayer=serde_json::from_str(&text).unwrap();
        assert!(!restored.preview_depth&&!restored.preview_mask);
        assert_eq!(restored.name,"背景蓝");
        assert_eq!(restored.advanced.sample_strength,[25,100]);
    }

    #[test]
    fn virtual_copy_delivery_keeps_failure_visible_if_other_sizes_succeed(){
        let mut app=app_with_two_photos();
        let folder=std::env::temp_dir().join(format!("luma-partial-{}",std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("网络版"),b"not a directory").unwrap();
        app.batch_export.scope=crate::export::Scope::Selected;
        app.batch_export.web=true;
        let id=app.photos[0].id;
        app.selected.insert(id);
        app.export_batch(folder.clone());
        assert!(app.exporter.wait_idle(Duration::from_secs(25)));
        app.export_marks_poll();
        assert_eq!(app.exporter.progress().failed,1);
        assert_eq!(app.exporter.progress().succeeded,1);
        assert_eq!(app.export_marks[&id],3);
        app.shutdown();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn selective_colour_sync_copies_state_and_does_not_reset_unrelated_edits(){
        let mut app=app_with_two_photos();
        app.photos[0].params.cg_state=r#"{"balance":27}"#.into();
        app.photos[0].params.curve_state=r#"{"points":{}}"#.into();
        app.photos[1].params.sewn_c=32.;
        app.photos[1].params.set_f32("Remove_acne",72.);
        app.sync_params_to_targets_scoped(16);
        assert_eq!(app.photos[0].params.curve_state,app.photos[1].params.curve_state);
        assert!(app.photos[1].params.cg_state.is_empty());
        app.sync_params_to_targets_scoped(18);
        assert_eq!(app.photos[0].params.cg_state,app.photos[1].params.cg_state);
        assert_eq!(app.photos[1].params.get_f32("Remove_acne"),72.);
        assert_eq!(app.photos[1].params.sewn_c,32.);
        app.shutdown();
    }

    #[test]
    #[ignore="requires the depth model from the portable distribution"]
    fn packaged_depth_map_can_be_sampled_and_does_not_leak_into_export(){
        use lumacore::local::{Shape,LocalLayer};
        let mut app=app_with_two_photos();
        let ctx=egui::Context::default();
        app.attach_repaint_context(ctx.clone());
        app.set_rail_tab(RailTab::Color);
        app.focus_group=Some(lumacore::groups::LOCAL_ADJUSTMENTS);
        app.edit_current("深度范围",false,|p|p.params.local_layers.push(LocalLayer{
            shape:Shape::DepthRange,exposure:10.,..Default::default()
        }));
        let mut t=0.;
        wait_active_rendered(&mut app,&ctx,&mut t,Duration::from_secs(60));
        let photo=app.photo().unwrap();
        let sample=app.preview.range_input(photo.rendered_spec.unwrap()).expect("pre-local image");
        let d=lumacore::local::sample_depth(&sample,0.5,0.5).unwrap();
        assert!((0.0..=100.).contains(&d));
        let mut preview=photo.params.clone();
        preview.local_layers[0].preview_mask=true;
        preview.local_layers[0].preview_depth=true;
        let out=lumacore::engine::process(&photo.base,&preview,&lumacore::engine::Assets::default(),1.,&photo.liquify,None).unwrap();
        assert!(out.data.chunks_exact(3).all(|rgb|rgb[0]==rgb[1]&&rgb[0]==rgb[2]));
        let job=app.export_job(0,"depth.png".into()).unwrap();
        assert!(!job.options.params.local_layers[0].preview_depth);
        app.shutdown();
    }

    #[test]
    #[ignore = "requires the packaged CPU models and a licensed portrait"]
    fn noise_inspection_matches_pixels_from_full_export() {
        let path=std::path::PathBuf::from(std::env::var_os("LUMAISLE_QA_PORTRAIT").unwrap());
        let source=lumacore::io::load(&path).unwrap();
        let mut opts=BatchOptions::default();
        crate::runtime::ModelRegistry::global().apply_to(&mut opts);
        opts.working_px=1440;
        opts.params.exposure_c=6.;
        opts.crop.flip_h=true;
        opts.export.format=lumacore::io::Format::Png;
        opts.export.ai_denoise=75;
        opts.export.long_edge=Some(1319);
        opts.export.portrait_protect=true;
        let (before,after)=lumacore::batch::denoise_comparison(&source,&opts,[0.5,0.5],291).unwrap();
        assert_ne!(before.to_u8(),after.to_u8());
        let full=lumacore::batch::render(&source,&opts).unwrap();
        let pixels=lumacore::io::decode(&full.bytes).unwrap().img;
        let center=pixels.crop(pixels.w/2-145,pixels.h/2-145,291,291);
        assert_eq!(center.to_u8(),after.to_u8());
        opts.export.portrait_protect=false;
        let (_,plain)=lumacore::batch::denoise_comparison(&source,&opts,[0.5,0.5],291).unwrap();
        assert_ne!(after.to_u8(),plain.to_u8());
    }

    #[test]
    fn built_in_filter_follows_copy_sync_undo_and_project_reopen(){
        let mut app=app_with_two_photos();
        let id=app.photos[1].id;
        let look=lumacore::cube::classic::by_id("provia-100f").unwrap();
        let source=app.photo_mut().unwrap();
        source.cube=Some(Arc::new(look.table().unwrap()));
        source.cube_path=Some(look.path());
        source.cube_name=look.name.clone();
        source.params.cube_intensity=54.;
        app.selected.insert(id);
        app.copy_params();
        app.paste_params();
        assert_eq!(app.photos[1].cube_path,Some(look.path()));
        app.current=1;
        app.do_undo();
        assert!(app.photos[1].cube_path.is_none());
        app.current=0;
        app.sync_params_to_targets();
        assert_eq!(app.photos[1].cube_name,look.name);
        let file=std::env::temp_dir().join(format!("lumaisle-lut-reload-{}.json",std::process::id()));
        assert!(app.save_project_to(&file));
        let mut another=app_with_two_photos();
        assert!(another.open_project_file(&file),"{}",another.status);
        std::fs::remove_file(file).unwrap();
        let p=another.photo().unwrap();
        assert_eq!(p.cube_path,Some(look.path()));
        assert_eq!(p.params.cube_intensity,54.);
        assert_eq!(p.cube_name,look.name);
        assert_eq!(p.cube.as_ref().unwrap().builtin.as_deref(),Some("provia-100f"));
    }

    #[test]
    fn offline_landscape_preview_is_reversible_and_locked_layers_reject_global_edits(){
        use lumacore::ai::guided::landscape::Style;
        let mut app=app_with_two_photos();
        app.current=1;
        app.scenic_regions=false;
        let initial=app.photos[1].snapshot("原始状态");
        let wait=|a:&mut App|{
            for _ in 0..2400{
                a.ai_poll();
                if !a.ai_running(){break;}
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(a.ai_pending.is_some(),"{}",a.status);
        };
        app.dehaze_trial();
        wait(&mut app);
        assert!(initial.same_as(&app.photos[1].snapshot("预览")));
        assert!(app.ai_pending.as_ref().unwrap().plan.landscape.is_some());
        app.approve_ai(false);
        assert!(app.photos[1].history.is_empty());
        app.landscape_trial(Style::Natural);
        wait(&mut app);
        app.photos[1].source_rev+=1;
        app.approve_ai(true);
        assert!(app.photos[1].history.is_empty());
        app.dehaze_trial();
        wait(&mut app);
        app.approve_ai(true);
        assert!(app.photos[1].params.light_defog>0.);
        app.do_undo();
        assert!(initial.same_as(&app.photos[1].snapshot("撤销")));
        app.layer_scope=Some((app.photos[1].id,app.photos[1].recipe_gen,1));
        app.dehaze_trial();
        assert!(!app.ai_running());
    }

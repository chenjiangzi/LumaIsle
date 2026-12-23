use super::{
    guided,
    tools::{self, Call},
};
use crate::{
    batch::BatchOptions,
    crop::Crop,
    image::ImageF,
    layers::{Blend, ImageLayer},
    local::{LocalLayer, Shape},
    pack::Catalog,
    params::Params,
    people::FaceEdit,
    spec,
};
use serde_json::{json, Value};
use std::sync::{atomic::AtomicBool, Arc};

fn call(name: &str, arguments: Value) -> Call {
    Call {
        name: name.into(),
        arguments,
    }
}
fn run(calls: &[Call]) -> Result<BatchOptions, String> {
    tools::execute(&BatchOptions::default(), &Catalog::default(), calls, false)
}
fn sample() -> ImageF {
    ImageF::from_vec(96, 64, [0.4, 0.3, 0.26].repeat(96 * 64))
}
fn message(calls: &[Call]) -> Value {
    json!({"content":serde_json::to_string(calls).unwrap()})
}

#[test]
fn every_numeric_key_is_canonical_or_a_declared_alias() {
    let mut n = 0;
    let all: Vec<_> = tools::sliders().map(|(_, s)| s.name).collect();
    assert_eq!(all.len(), 221);
    assert_eq!(all.len(), spec::PARAMS.len());
    for &(g, keys) in crate::groups::GROUPS {
        for &k in keys {
            if super::range_of(k).is_some() {
                n += 1;
                assert!(all.contains(&spec::canonical(k)), "{k}");
                assert_eq!(crate::groups::group_of(spec::canonical(k)), Some(g));
            }
        }
    }
    assert_eq!(n, all.len() + spec::ALIASES.len());
    assert!(spec::audit().is_empty());
}

#[test]
fn catalog_exposes_current_defaults_conditions_and_the_actual_menu() {
    let mut o = BatchOptions::default();
    assert_eq!(spec::current(&o.params, "color_match_color"), 80.);
    assert_eq!(spec::current(&o.params, "color_match_tone"), 30.);
    o.params.set_f32("color_match_tone", 0.);
    assert_eq!(spec::current(&o.params, "color_match_tone"), 0.);
    assert_eq!(spec::current(&o.params, "bg_focus_x"), 50.);
    let defs = tools::definitions(&o, false, false);
    let keys = &defs[0]["function"]["parameters"]["properties"]["params"]["properties"];
    assert!(keys.get("color_match_strength").is_none() && keys.get("cube_intensity").is_none());
    assert_eq!(keys.as_object().unwrap().len(), 212);
    assert!(keys.get("face_light_angle").is_some());
    assert!(keys.get("light_match_strength").is_none());
    o.reference = Some(Arc::new(sample()));
    let defs = tools::definitions(&o, true, false);
    assert!(defs[0]
        .pointer("/function/parameters/properties/params/properties/color_match_color")
        .is_some());
    assert_eq!(defs.as_array().unwrap().len(), 4);
    let v = run(&[call(
        "adjust_photo",
        json!({"params":{"lipstick_value":95,"whitening_eyes_value":35}}),
    )])
    .unwrap();
    assert_eq!(v.params.get_f32("lipstick_choice"), 95.);
    assert_eq!(v.params.get_f32("lipstick_degree"), 60.);
    assert_eq!(v.params.get_f32("whitening_eyes"), 35.);
    assert!(run(&[call(
        "adjust_photo",
        json!({"params":{"lipstick_choice":95,"lipstick_value":95}})
    )])
    .is_err());
}

#[test]
fn strict_transaction_rejects_paths_unknown_keys_ranges_duplicates_and_truncation() {
    let valid = call("adjust_photo", json!({"params":{"exposure_c":7}}));
    for bad in [
        call("save", json!({"path":"unsafe"})),
        call("adjust_photo", json!({"params":{"exposure_c":8}})),
        call("adjust_photo", json!({"params":{"brightness_c":101}})),
        call("adjust_photo", json!({"params":{"brightness_c":"15"}})),
        call("adjust_photo", json!({"params":{"eyemakeup_choice":100}})),
        call(
            "adjust_photo",
            json!({"params":{"color_match_use_regions":0.5}}),
        ),
        call(
            "grade_region",
            json!({"shape":"sky","backdrop":"other","params":{"exposure":3}}),
        ),
        call(
            "grade_region",
            json!({"shape":"radial","params":{"file":"other"}}),
        ),
        call("grade_region", json!({"index":0,"params":{"saturation":2}})),
        call(
            "grade_region",
            json!({"shape":"rectangle","params":{"hue":10}}),
        ),
        call("mix_layer", json!({"index":1,"opacity":10})),
        call(
            "set_curve",
            json!({"channel":"red","points":[[0,0],[100,55],[100,65],[255,255]]}),
        ),
        call("retouch_face", json!({"index":1,"params":{"eyes":40}})),
        call("adjust_photo", json!({"params":{"reference_path":"other"}})),
    ] {
        let input = BatchOptions::default();
        assert!(
            tools::execute(
                &input,
                &Catalog::default(),
                &[valid.clone(), bad.clone()],
                false
            )
            .is_err(),
            "{bad:?}"
        );
        assert_eq!(input.params, Params::default());
    }
    assert!(
        tools::decode(&json!({"content":"{\"params\":{\"brightness_c\":2}} truncated"})).is_err()
    );
}

#[test]
fn changing_an_existing_selection_keeps_its_geometry_and_user_strokes() {
    let mut o = BatchOptions::default();
    o.params.local_layers.push(LocalLayer {
        shape: Shape::Lasso,
        outline: vec![[0., 0.], [40., 0.], [40., 40.]],
        exposure: 30.,
        ..Default::default()
    });
    let c = call("grade_region", json!({"index":1,"params":{"exposure":15}}));
    let r = tools::execute(&o, &Catalog::default(), &[c], true).unwrap();
    let mut expected = o.params.local_layers[0].clone();
    expected.exposure = 15.;
    assert_eq!(r.params.local_layers, [expected]);
    let c = call(
        "grade_region",
        json!({"index":1,"shape":"full","params":{"exposure":40}}),
    );
    assert!(tools::execute(&o, &Catalog::default(), &[c], true).is_err());
}

#[test]
fn current_document_and_stale_faces_are_distinguished_without_revealing_assets() {
    let mut o = BatchOptions::default();
    let mut f = FaceEdit {
        bbox: [0.3, 0.2, 0.2, 0.4],
        ..Default::default()
    };
    o.liquify.faces.push(f.clone());
    f.bbox[0] = 0.7;
    o.liquify.faces.push(f.clone());
    let mut layer = ImageLayer::default();
    layer.path = "personal-photo.jpg".into();
    o.params.image_layers.push(layer);
    let inventory = tools::inventory(super::default_skill(), &o, &Catalog::default());
    assert!(inventory.contains("已选人物 #2") && !inventory.contains("personal-photo"));
    let c = call(
        "retouch_face",
        json!({"index":1,"params":{"brighten":25,"smile":-6}}),
    );
    let l = call(
        "mix_layer",
        json!({"index":1,"opacity":65,"blend":"soft_light"}),
    );
    let r = tools::execute(&o, &Catalog::default(), &[c.clone(), l.clone()], false).unwrap();
    assert_eq!(r.liquify.faces[0].brighten, 25.);
    assert_eq!(r.liquify.faces[1], f);
    assert_eq!(r.params.image_layers[0].blend, Blend::SoftLight);
    assert_eq!(r.params.image_layers[0].path, o.params.image_layers[0].path);
    o.params.image_layers[0].enabled = false;
    assert!(tools::execute(&o, &Catalog::default(), &[l], false).is_err());
    o.crop = Crop {
        w: 0.8,
        ..Crop::FULL
    };
    assert!(tools::execute(&o, &Catalog::default(), &[c], false).is_err());
}

#[test]
fn two_pass_preserves_first_pass_edits_updates_in_place_and_renders_real_pixels() {
    let catalog = Catalog::default();
    let mut o = BatchOptions::default();
    o.params.exposure_c = 4.;
    let session = guided::Session::prepare(o, Some(&sample()), &catalog).unwrap();
    let a = message(&[call(
        "grade_region",
        json!({"shape":"rectangle","outline":[[10,10],[50,80]],"params":{"exposure":20}}),
    )]);
    let b = message(&[call(
        "grade_region",
        json!({"index":1,"params":{"exposure":10}}),
    )]);
    let mut r = session.replay(&[a.clone(), b]).unwrap();
    assert!(r.can_compare_passes());
    let review_image = r.after.as_ref().unwrap().data.clone();
    assert!(r.select_pass(true));
    assert!(!r.select_pass(true));
    assert_eq!(r.report()["turns"].as_array().unwrap().len(), 1);
    assert_eq!(r.edits.params.local_layers[0].exposure, 20.);
    assert_ne!(review_image, r.after.as_ref().unwrap().data);
    assert!(r.select_pass(false));
    assert_eq!(r.after.as_ref().unwrap().data, review_image);
    assert_eq!(r.edits.params.local_layers.len(), 1);
    assert_eq!(r.edits.params.exposure_c, 4.);
    assert_eq!(r.edits.params.local_layers[0].exposure, 10.);
    let t = r.turns[1].changed_pixels.unwrap();
    assert!(t > 0 && t < 96 * 64 / 2);
    let original = r.before.unwrap();
    let result = r.after.unwrap();
    assert!(original.get(0)[0] > 0.4);
    for y in 0..64 {
        for x in 50..96 {
            assert_eq!(original.get(y * 96 + x), result.get(y * 96 + x));
        }
    }
    assert!(session
        .replay(&[
            a,
            message(&[call("finish_review", json!({"decision":"discard"}))])
        ])
        .is_err());
}

#[test]
fn only_selected_curve_and_wheel_values_change() {
    let mut o = BatchOptions::default();
    o.params.cg_state =
        json!({"colors":{"shadows":{"h":20,"s":30,"l":25}},"balance":8}).to_string();
    o.params.curve_state =
        json!({"points":{"red":[[0,0],[128,148],[255,255]]},"parametric":{"darks":20}}).to_string();
    let r = tools::execute(
        &o,
        &Catalog::default(),
        &[
            call("adjust_photo", json!({"params":{"cg_midtones_s":33}})),
            call(
                "set_curve",
                json!({"channel":"green","points":[[0,0],[95,100],[255,255]]}),
            ),
        ],
        false,
    )
    .unwrap();
    assert_eq!(r.params.grade().unwrap().shadows.h, 20.);
    assert_eq!(r.params.grade().unwrap().midtones.s, 33.);
    assert_eq!(r.params.grade().unwrap().balance, 8.);
    let v: Value = serde_json::from_str(&r.params.curve_state).unwrap();
    assert_eq!(v["points"]["red"][1][1], 148);
    assert_eq!(v["parametric"]["darks"], 20);
    assert_eq!(v["points"]["green"][1][1], 100);
}

#[test]
fn preset_and_recipe_cannot_override_explicit_values_or_inject_path_controls() {
    let mut cat = Catalog::default();
    cat.presets = crate::presets::portrait().to_vec();
    cat.recipes.push(crate::pack::CatalogRecipe {
        pack: "demo".into(),
        id: "warm".into(),
        name: "暖".into(),
        description: String::new(),
        steps: vec![crate::pack::PackStep {
            note: String::new(),
            params: [("sewen_c".into(), 20.)].into_iter().collect(),
            when: Default::default(),
        }],
    });
    let c = call(
        "adjust_photo",
        json!({"use_preset":"特写","use_recipe":"warm","params":{"exposure_c":0}}),
    );
    let v = tools::execute(&BatchOptions::default(), &cat, &[c.clone()], false).unwrap();
    assert_eq!(v.params.exposure_c, 0.);
    assert_eq!(v.params.sewn_c, 20.);
    assert_eq!(v.params.get_f32("High_frequency_abrasion"), 14.);
    cat.presets[0]
        .params
        .insert("user_cube_filename".to_string(), 1.);
    assert!(tools::execute(&BatchOptions::default(), &cat, &[c], false).is_err());
}

#[test]
fn stop_and_noop_never_modify_the_project() {
    let catalog = Catalog::default();
    let session =
        guided::Session::prepare(BatchOptions::default(), Some(&sample()), &catalog).unwrap();
    assert!(session
        .replay(&[message(&[call(
            "adjust_photo",
            json!({"params":{"exposure_c":0}})
        )])])
        .is_err());
    let client = super::Client::new(super::Config {
        base_url: "http://invalid.localhost".into(),
        ..Default::default()
    });
    assert_eq!(
        session
            .run(
                &client,
                super::default_skill(),
                "test",
                None,
                false,
                guided::Settings::default(),
                &AtomicBool::new(true)
            )
            .err()
            .as_deref(),
        Some("已停止修图")
    );
}

#[test]
fn only_a_mask_created_in_this_transaction_can_be_reshaped_on_review() {
    let mut opts = BatchOptions::default();
    opts.params.local_layers.push(LocalLayer {
        shape: Shape::Radial,
        exposure: 3.,
        ..Default::default()
    });
    let catalog = Catalog::default();
    let session = guided::Session::prepare(opts, Some(&sample()), &catalog).unwrap();
    let add = message(&[call(
        "grade_region",
        json!({"shape":"rectangle","outline":[[5,10],[30,60]],"params":{"exposure":35}}),
    )]);
    let adjust = message(&[call(
        "grade_region",
        json!({"index":2,"shape":"rectangle","outline":[[10,10],[28,58]],"params":{}}),
    )]);
    let plan = session.replay(&[add.clone(), adjust]).unwrap();
    assert_eq!(plan.edits.params.local_layers.len(), 2);
    assert_eq!(
        plan.edits.params.local_layers[1].outline,
        [[10., 10.], [28., 58.]]
    );
    assert_eq!(plan.edits.params.local_layers[1].exposure, 35.);
    let wrong = message(&[call(
        "grade_region",
        json!({"index":1,"radius":12,"params":{"exposure":2}}),
    )]);
    assert!(session.replay(&[add.clone(), wrong]).is_err());
    let replace = message(&[call(
        "grade_region",
        json!({"index":2,"shape":"full","params":{"exposure":3}}),
    )]);
    assert!(session.replay(&[add, replace]).is_err());
}

#[test]
fn explicit_abstention_must_be_the_only_operation() {
    let skip = call("skip_edit", json!({"summary":"没有人物"}));
    assert!(run(&[skip.clone()]).err().unwrap().contains("没有人物"));
    assert!(run(&[
        skip,
        call("adjust_photo", json!({"params":{"contrast_c":5}}))
    ])
    .is_err());
    assert!(tools::decode(&json!({"content":r#"{"actions":[{"name":"adjust_photo","arguments":{"params":{"contrast_c":5}}}]}"#})).is_ok());
}

#[test]
fn all_flat_controls_roundtrip_without_borrowing_other_keys() {
    let mut count = 0;
    for (group, spec) in tools::sliders() {
        let mut options = BatchOptions::default();
        let key = spec.name;
        if group == 3 || crate::lighting::MATCH_KEYS.contains(&key) {
            options.reference = Some(Arc::new(sample()));
        }
        if group == 14 {
            options.cube = Some(Arc::new(
                crate::cube::CubeLut::parse("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").unwrap(),
            ));
        }
        let val = spec::choices(key)
            .map(|items| *items.last().unwrap())
            .unwrap_or(spec.max);
        let action = call("adjust_photo", json!({"params":{(key):val}}));
        let next = tools::execute(&options, &Catalog::default(), &[action], false)
            .unwrap_or_else(|e| panic!("{key} {e}"));
        let p: Params =
            serde_json::from_value(serde_json::to_value(&next.params).unwrap()).unwrap();
        assert_eq!(spec::current(&p, key), val, "{key}");
        count += 1;
    }
    assert_eq!(count, 221);
}

#[test]
fn spot_repair_cannot_touch_pixels_outside_radius_or_start_a_generator() {
    let mut image = ImageF::from_vec(100, 100, vec![0.5; 30_000]);
    image.set(5050, [0.02; 3]);
    let c = call(
        "retouch_spot",
        json!({"mode":"heal","points":[[50.5,50.5]],"radius":3,"opacity":100}),
    );
    let catalog = Catalog::default();
    let session =
        guided::Session::prepare(BatchOptions::default(), Some(&image), &catalog).unwrap();
    let out = session.replay(&[message(&[c])]).unwrap();
    assert_eq!(out.edits.liquify.repairs.len(), 1);
    let result = out.after.unwrap();
    assert!(result.get(5050)[0] > 0.47);
    for n in 0..10_000 {
        if (n % 100i32 - 50).pow(2) + (n / 100i32 - 50).pow(2) > 9 {
            assert_eq!(result.get(n as usize), image.get(n as usize));
        }
    }
    for mode in ["clone", "inpaint", "pedestrian", "replace"] {
        assert!(run(&[call(
            "retouch_spot",
            json!({"mode":mode,"points":[[50,50]],"radius":4,"opacity":100})
        )])
        .is_err());
    }
}

#[test]
fn review_expanding_a_local_edit_requires_confirmation_and_defaults_to_first() {
    let catalog = Catalog::default();
    let session =
        guided::Session::prepare(BatchOptions::default(), Some(&sample()), &catalog).unwrap();
    let a = message(&[call(
        "grade_region",
        json!({"shape":"rectangle","outline":[[0,0],[10,40]],"params":{"exposure":20}}),
    )]);
    let b = message(&[call(
        "grade_region",
        json!({"index":1,"outline":[[0,0],[45,40]],"params":{"exposure":20}}),
    )]);
    let mut r = session.replay(&[a, b]).unwrap();
    assert!(r.can_compare_passes() && !r.warning.is_empty());
    assert_eq!(r.edits.params.local_layers[0].outline[1][0], 10.);
    assert_eq!(r.turns.len(), 1);
    assert!(r.select_pass(false));
    assert_eq!(r.edits.params.local_layers[0].outline[1][0], 45.);
    assert_eq!(r.turns.len(), 2);
}

#[test]
fn empty_review_does_not_throw_away_a_visible_first_candidate() {
    let catalog = Catalog::default();
    let session =
        guided::Session::prepare(BatchOptions::default(), Some(&sample()), &catalog).unwrap();
    let test = |v| message(&[call("adjust_photo", json!({"params":{"exposure_c":v}}))]);
    let result = session.replay(&[test(20), test(0)]).unwrap();
    assert_eq!(result.turns.len(), 1);
    assert!(!result.warning.is_empty());
    assert!(!result.can_compare_passes());
    assert_eq!(result.edits.params.exposure_c, 20.);
}

#[test]
fn global_names_in_a_local_call_are_normalized_without_touching_global_sliders() {
    let msg = json!({"content":json!({"name":"grade_region","arguments":{"shape":"rectangle",
        "outline":[[0,0],[25,25]],"params":{"brightness_c":20,"saturation_c":22}}}).to_string()});
    let (calls, _) = tools::decode(&msg).unwrap();
    let out = run(&calls).unwrap();
    assert_eq!(out.params.exposure_c, 0.);
    assert_eq!(out.params.brightness_c, 0.);
    assert_eq!(out.params.saturation_c, 0.);
    assert_eq!(out.params.local_layers[0].exposure, 20.);
    assert_eq!(out.params.local_layers[0].saturation, 22.);
    let conflict = json!({"content":json!({"name":"grade_region","arguments":{
       "shape":"full","params":{"exposure":12,"brightness_c":12}}}).to_string()});
    assert!(tools::decode(&conflict).is_err());
    let unknown = json!({"content":json!({"name":"grade_region","arguments":{
       "shape":"full","params":{"unknown_c":3}}}).to_string()});
    assert!(run(&tools::decode(&unknown).unwrap().0).is_err());
}

#[test]
fn generated_layer_scope_preserves_document_and_rejects_mixed_plans() {
    let catalog = Catalog::default();
    let mut o = BatchOptions::default();
    o.params.exposure_c = 7.;
    o.params.image_layers = vec![ImageLayer::default(), ImageLayer::default()];
    o.params.image_layers[0].grade.exposure = 37.;
    o.params.image_layers[1].path = "private-file.png".into();
    let selected = guided::Session::prepare(o.clone(), None, &catalog)
        .unwrap()
        .restrict_layer(2)
        .unwrap();
    let text = selected.dry_run(
        super::default_skill(),
        guided::Settings {
            json_only: true,
            review: false,
        },
    );
    for hidden in [
        "private-file",
        "37.0",
        "adjust_photo",
        "grade_region",
        "exposure_c",
        "retouch_face",
    ] {
        assert!(
            !text.contains(hidden),
            "unexpected {hidden} in scoped prompt"
        );
    }
    assert!(text.contains("mix_layer") && text.contains(r#""enum":[2]"#));
    let mut first = o.clone();
    first.params.image_layers[1].grade.exposure = 8.;
    let mut second = first.clone();
    second.params.image_layers[1].grade.exposure = 16.;
    assert!(guided::repeated_layer_step(&o, &first, &second));
    second.params.image_layers[1].grade.exposure = 6.;
    assert!(!guided::repeated_layer_step(&o, &first, &second));
    let a = call(
        "mix_layer",
        json!({"index":2,"grade":{"temperature":15,"saturation":-11}}),
    );
    let b = call("mix_layer", json!({"index":2,"grade":{"exposure":6}}));
    let good = selected
        .replay(&[message(&[a.clone()]), message(&[b])])
        .unwrap();
    let layers = &good.edits.params.image_layers;
    assert_eq!(good.edits.params.exposure_c, 7.);
    assert_eq!(layers[0], o.params.image_layers[0]);
    assert_eq!(layers[1].grade.temperature, 15.);
    assert_eq!(layers[1].grade.saturation, -11.);
    assert_eq!(layers[1].grade.exposure, 6.);
    for bad in [
        call("mix_layer", json!({"index":1,"grade":{"tint":7}})),
        call("adjust_photo", json!({"params":{"exposure_c":88}})),
        call("mix_layer", json!({"index":2,"grade":{"exposure":500}})),
        call(
            "mix_layer",
            json!({"index":2,"grade":{"path":"unsafe.png"}}),
        ),
    ] {
        assert!(selected
            .replay(&[message(&[a.clone()]), message(&[bad])])
            .is_err());
    }
    assert!(guided::Session::prepare(o, None, &catalog)
        .unwrap()
        .restrict_layer(0)
        .is_err());
}

#[test]
fn assistant_accepts_only_internal_lut_ids_and_local_defog_is_spatial(){
    let action=call("adjust_photo",json!({"use_lut":"velvia-50","lut_strength":42}));
    let v=run(&[action]).unwrap();
    assert_eq!(v.cube.unwrap().builtin.as_deref(),Some("velvia-50"));
    assert_eq!(v.params.cube_intensity,42.);
    for bad in [json!({"use_lut":"../untrusted.cube"}), json!({"use_lut":"gold-200","lut_strength":101}), json!({"lut_strength":7,"params":{"highlight_c":4}})]{
        assert!(run(&[call("adjust_photo",bad)]).is_err());
    }
    let c=call("grade_region",json!({"shape":"radial","x":50,"y":50,"radius":22,"feather":20,"params":{"defog":58}}));
    let result=run(&[c]).unwrap();
    assert_eq!(result.params.light_defog,0.);
    assert_eq!(result.params.local_layers[0].advanced.defog,58.);
    let img=ImageF::from_vec(128,80,(0..128*80).flat_map(|i|[0.25+(i%128) as f32/300.,0.45,0.62]).collect());
    let after=crate::engine::process(&img,&result.params,&Default::default(),1.,&Default::default(),None).unwrap();
    assert_eq!(img.get(0),after.get(0));
    assert_ne!(img.get(128*40+64),after.get(128*40+64));
}

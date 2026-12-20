use super::{zones::shade, *};
use crate::engine::{process, Assets, Engine};
use std::sync::Arc;

fn gradient(start: f32, stop: f32) -> ImageF {
    let mut img = ImageF::new(120, 72);
    for i in 0..img.n() {
        img.set(
            i,
            [start + (stop - start) * (i % img.w) as f32 / (img.w - 1) as f32; 3],
        );
    }
    img
}

#[test]
fn original_light_keeps_black_white_and_does_not_invert_the_ramp() {
    let mut img = gradient(0., 1.);
    let before = img.clone();
    let p = Params {
        light_recover: 85.,
        ..Default::default()
    };
    assert_eq!(p.changed_processed_group(&Params::default()), Some(20));
    apply_all(&mut img, &p, None, None, None, None).unwrap();
    assert_eq!(img.get(0), before.get(0));
    assert_eq!(img.get(119), before.get(119));
    assert!(img.get(24)[0] > before.get(24)[0]);
    assert!(img.get(95)[0] < before.get(95)[0]);
    for i in 1..120 {
        assert!(img.get(i)[0] >= img.get(i - 1)[0]);
    }
    for n in 0..256 {
        let c = n as f32 / 255.;
        assert_eq!(shade([c; 3], c, 0., 0.), [c; 3]);
        for d in [-1., 1.] {
            assert!(shade([c; 3], c, d, d)
                .iter()
                .all(|v| (0.0..=1.0).contains(v)));
        }
    }
}

#[test]
fn split_and_reference_never_silently_degrade_to_whole_image() {
    let mut im = gradient(0.1, 0.85);
    let p = Params {
        subject_light_strength: 30.,
        ..Default::default()
    };
    assert!(apply_all(&mut im, &p, None, None, None, None)
        .unwrap_err()
        .contains("蒙版"));
    let mut m = Params {
        light_match_strength: 45.,
        ..Default::default()
    };
    assert!(apply_all(&mut im, &m, None, None, None, None).is_err());
    m.light_match_regions = 100.;
    m.light_profile = Some(LightProfile::measure(&im, None).unwrap());
    assert!(apply_all(&mut im, &m, None, None, None, None)
        .unwrap_err()
        .contains("分区"));
    let p = Params {
        face_light_strength: 40.,
        ..Default::default()
    };
    assert!(apply_all(&mut im, &p, None, None, None, None)
        .unwrap_err()
        .contains("网格"));
}

#[test]
fn reference_invalidation_matches_export_with_color_matching_off() {
    let img = gradient(0.08, 0.79);
    let mut e = Engine::new();
    e.set_source(img.clone());
    let mut assets = Assets::default();
    let mut p = Params {
        light_match_strength: 88.,
        light_match_direction: 70.,
        light_recover: 35.,
        effects_grain_amount: 5.,
        cal_blue_hue: 12.,
        ..Default::default()
    };
    for src in [gradient(0.43, 0.9), gradient(0.49, 0.12)] {
        assets.reference = Some(Arc::new(src));
        let view = e.render(&p, &assets, 1.).unwrap();
        let full = process(&img, &p, &assets, 1., &Default::default(), None).unwrap();
        assert_eq!(view.data, full.data);
        assert_ne!(view.data, img.data);
    }
    assets.reference = None;
    assert!(e.render(&p, &assets, 1.).is_err());
    let bright = gradient(0.47, 0.9);
    p.light_profile = Some(LightProfile::measure(&bright, None).unwrap());
    let view = e.render(&p, &assets, 1.).unwrap();
    let mut saved = crate::project::Project::default();
    saved.params = p.clone();
    let json = saved.to_json().unwrap();
    let loaded: crate::project::Project = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded.params.light_profile, p.light_profile);
    assert_eq!(
        view.data,
        process(&img, &loaded.params, &assets, 1., &Default::default(), None)
            .unwrap()
            .data
    );
    p.light_profile = Some(LightProfile::measure(&gradient(0.12, 0.37), None).unwrap());
    assert_eq!(p.changed_group(&loaded.params), Some(20));
    assert_ne!(e.render(&p, &assets, 1.).unwrap().data, view.data);
    assert_eq!(
        e.render(&Params::default(), &assets, 1.).unwrap().data,
        img.data
    );
}

#[test]
fn reference_direction_changes_sides_not_detail() {
    let input = gradient(0.50, 0.50);
    let reference = gradient(0.25, 0.75);
    let mut p = Params {
        light_match_strength: 100.,
        light_match_direction: 100.,
        ..Default::default()
    };
    let mut on = input.clone();
    apply_all(&mut on, &p, None, None, None, Some(&reference)).unwrap();
    assert!(on.get(10)[0] + 0.06 < on.get(110)[0]);
    p.light_match_direction = 0.;
    let mut off = input.clone();
    apply_all(&mut off, &p, None, None, None, Some(&reference)).unwrap();
    assert_eq!(off.get(10), off.get(110));
    assert!(off.get(10)[0] > 0.45 && off.get(10)[0] < 0.55);
}

#[test]
fn controls_are_registered_once_and_legacy_projects_start_neutral() {
    let p: Params = serde_json::from_str("{}").unwrap();
    let mut keys = std::collections::BTreeSet::new();
    for &k in [KEYS, FACE_KEYS, SPLIT_KEYS, MATCH_KEYS]
        .into_iter()
        .flatten()
    {
        assert!(keys.insert(k));
        assert_eq!(crate::groups::group_of(k), Some(20));
        assert_eq!(p.get_f32(k), crate::spec::default_of(k).unwrap());
        assert!(is_control(k));
        assert!(!p.for_native_apply().contains_key(k));
    }
    assert!(!active(&p));
    assert!(!p.to_map().contains_key("light_profile"));
    let q = Params {
        face_light_angle: -35.,
        face_light_warmth: 60.,
        background_light_strength: 0.,
        light_match_direction: 60.,
        light_match_warmth: 30.,
        light_match_regions: 80.,
        ..p
    };
    assert!(!active(&q));
}

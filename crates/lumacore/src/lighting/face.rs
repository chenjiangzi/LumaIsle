//! Directional fill. Work in the coordinate frame of the two eye corners,
//! then sample a bounded gain field at the output resolution.
use super::{zones::shade, Map};
use crate::{
    color::smoothstep,
    image::{clamp01, ImageF},
    makeup,
    params::Params,
    people, skin,
    texture::Frame,
};
use rayon::prelude::*;
use std::path::Path;

pub(super) fn active(p: &Params) -> bool {
    p.face_light_strength > 0. || p.face_light_eye > 0.
}

pub(super) fn choose(
    faces: &[crate::face::FaceDetection],
    nose: Option<[f32; 2]>,
) -> Option<usize> {
    let Some([x, y]) = nose else {
        return (!faces.is_empty()).then_some(0);
    };
    let distance = |f: &crate::face::FaceDetection| {
        let [a, b] = f.anchors.nose;
        (a - x).hypot(b - y)
    };
    faces
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
        .filter(|(_, f)| distance(f) < 0.30 * f.bbox[2].hypot(f.bbox[3]))
        .map(|(i, _)| i)
}

pub(super) fn apply(
    img: &mut ImageF,
    p: &Params,
    mesh: Option<&Path>,
    nose: Option<[f32; 2]>,
) -> Result<(), String> {
    let mesh = mesh.ok_or("五官补光需要人脸网格模型")?;
    let detector = crate::face::default_model().ok_or("五官补光需要人脸检测模型")?;
    let work = img.fit_within(1100);
    let faces = crate::face::detect_faces(&work, &detector)?;
    let Some(idx) = choose(&faces, nose) else {
        return Ok(());
    };
    let face = faces[idx].bbox;
    if faces[idx].score < 0.70 || face[2] * (work.w as f32) < 28. || face[3] * (work.h as f32) < 28.
    {
        return Ok(());
    }
    let Some([ox, oy, w, h]) = people::face_roi(&work, face) else {
        return Ok(());
    };
    let mut roi = work.crop(ox, oy, w, h);
    let lm: Vec<_> = crate::facemesh::landmarks(&work, face, mesh)?
        .iter()
        .map(|[x, y]| {
            [
                (x * work.w as f32 - ox as f32) / w as f32,
                (y * work.h as f32 - oy as f32) / h as f32,
            ]
        })
        .collect();
    let Some(frame) = Frame::new(&roi, &lm) else {
        return Ok(());
    };
    let boxes: Vec<_> = faces.iter().map(|f| f.bbox).collect();
    let visible = if crate::local::segmentation_model().is_some() {
        Some(people::visible_subject(&work, &roi, [ox, oy], face)?)
    } else {
        None
    };
    let fill = if p.face_light_strength > 0. {
        Some(field(&roi, &lm, frame, p, |x, y| {
            visible.as_ref().map_or(1., |v| v(x, y))
        }))
    } else {
        None
    };

    // The existing catchlight tool checks both the visible iris and the opening
    // between the lids. Only transfer its change in reflectance, never its RGB.
    let glint = if p.face_light_eye > 0. {
        people::catchlight(&mut roi, &lm, p.face_light_eye, p.face_light_angle);
        let mut values = vec![0.; w * h];
        for (i, a) in values.iter_mut().enumerate() {
            let old = skin::luma(work.get((oy + i / w) * work.w + ox + i % w));
            let diff = skin::luma(roi.get(i)) - old;
            *a = clamp01(diff / (1. - old).max(0.025));
        }
        Some(Map { values, w, h })
    } else {
        None
    };
    let iw = img.w;
    let ih = img.h;
    let left = ((face[0] * iw as f32) as usize).min(iw);
    let right = (((face[0] + face[2]) * iw as f32).ceil() as usize).min(iw);
    if right <= left {
        return Ok(());
    }
    let warmth = p.face_light_warmth.clamp(-100., 100.) * 0.005;
    img.par_rows_mut().enumerate().for_each(|(j, row)| {
        let v = (j as f32 + 0.5) / ih as f32;
        if v < face[1] || v > face[1] + face[3] {
            return;
        }
        let y = v * work.h as f32 - oy as f32 - 0.5;
        for (i, c) in row[3 * left..3 * right].chunks_exact_mut(3).enumerate() {
            let u = ((left + i) as f32 + 0.5) / iw as f32;
            let guard = people::detail_guard(face, &boxes, idx, u, v);
            if guard <= 0. {
                continue;
            }
            let x = u * work.w as f32 - ox as f32 - 0.5;
            let amount = guard * fill.as_ref().map_or(0., |m| m.at(x, y));
            let reflection = guard * glint.as_ref().map_or(0., |m| m.at(x, y));
            if amount <= 0. && reflection <= 0. {
                continue;
            }
            let rgb = [c[0], c[1], c[2]];
            let lit = shade(rgb, skin::luma(rgb), amount, warmth * amount);
            c.copy_from_slice(&lit.map(|k| k + (1. - k) * reflection));
        }
    });
    Ok(())
}

fn field(
    roi: &ImageF,
    lm: &[[f32; 2]],
    frame: Frame,
    p: &Params,
    visible: impl Fn(usize, usize) -> f32,
) -> Map {
    let (w, h) = (roi.w, roi.h);
    let pos = |n: usize| [lm[n][0] * w as f32, lm[n][1] * h as f32];
    let mask = |ids: &[usize]| {
        makeup::polygon_mask(w, h, &ids.iter().copied().map(pos).collect::<Vec<_>>(), 0.)
    };
    let mut allowed = mask(makeup::FACE_OVAL);
    for ids in [
        makeup::BROW_LEFT,
        makeup::BROW_RIGHT,
        makeup::EYE_LEFT,
        makeup::EYE_RIGHT,
        makeup::LIPS_OUTER,
    ] {
        for (a, hole) in allowed.iter_mut().zip(mask(ids)) {
            *a *= 1. - hole;
        }
    }
    let soft = p.face_light_softness.clamp(1., 100.) * 0.01;
    let edge = skin::blur_plane_mono(
        &allowed,
        w,
        h,
        (frame.span * (0.009 + 0.018 * soft)).max(0.7),
    );
    let uv = |n| {
        let [x, y] = pos(n);
        frame.uv(x, y)
    };
    let between = |a, b, t: f32| {
        let ra = uv(a);
        let rb = uv(b);
        [ra[0] + (rb[0] - ra[0]) * t, ra[1] + (rb[1] - ra[1]) * t]
    };
    let lobes = [
        (between(10, 168, 0.52), 0.59, 0.36, p.face_light_forehead),
        (between(159, 145, 0.8), 0.28, 0.205, p.face_light_orbit),
        (between(386, 374, 0.8), 0.28, 0.205, p.face_light_orbit),
        (between(168, 1, 0.54), 0.155, 0.34, p.face_light_nose),
        (uv(50), 0.37, 0.36, p.face_light_cheek),
        (uv(280), 0.37, 0.36, p.face_light_cheek),
        (between(17, 152, 0.54), 0.38, 0.23, p.face_light_chin),
    ];
    let (s, c) = p.face_light_angle.to_radians().sin_cos();
    let strength = clamp01(p.face_light_strength * 0.01);
    let bias = 0.79 - 0.52 * soft;
    for (i, v) in allowed.iter_mut().enumerate() {
        if *v <= 0. {
            continue;
        }
        let (x, y) = (i % w, i / w);
        let a = visible(x, y);
        if a <= 0. {
            *v = 0.;
            continue;
        }
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let [u, t] = frame.uv(px, py);
        let mut any = 0f32;
        let mut total = 0.;
        let mut weight = 0.;
        for &([cx, cy], rx, ry, k) in &lobes {
            let d = ((u - cx) / rx).powi(2) + ((t - cy) / ry).powi(2);
            let f = 1. - smoothstep(0.02, 0.77 + soft * 1.02, d);
            total += f;
            any = any.max(f);
            weight += f * clamp01(k * 0.01);
        }
        let dx = (px - frame.origin[0]) / frame.span;
        let dy = (py - frame.origin[1]) / frame.span - 0.15;
        let nd = (c * dx - s * dy).clamp(-0.68, 0.68);
        let direction = (0.65 + bias * nd).clamp(0.12, 1.12);
        let falloff = 1. - smoothstep(0.58, 0.98, skin::luma(roi.get(i)));
        *v *=
            a * edge[i] * strength * direction * falloff * 0.235 * any * weight / total.max(0.001);
    }
    Map {
        values: allowed,
        w,
        h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_mesh() -> Vec<[f32; 2]> {
        let mut pts = vec![[0.5, 0.5]; 468];
        let mut draw = |ids: &[usize], cx: f32, cy: f32, rx: f32, ry: f32| {
            for (i, &n) in ids.iter().enumerate() {
                let (s, c) = (std::f32::consts::TAU * i as f32 / ids.len() as f32).sin_cos();
                pts[n] = [cx + rx * c, cy + ry * s];
            }
        };
        draw(makeup::FACE_OVAL, 0.5, 0.5, 0.38, 0.46);
        draw(makeup::EYE_LEFT, 0.34, 0.40, 0.085, 0.044);
        draw(makeup::EYE_RIGHT, 0.66, 0.40, 0.085, 0.044);
        draw(makeup::BROW_LEFT, 0.34, 0.28, 0.085, 0.033);
        draw(makeup::BROW_RIGHT, 0.66, 0.28, 0.085, 0.033);
        draw(makeup::LIPS_OUTER, 0.50, 0.73, 0.14, 0.055);
        pts[33] = [0.25, 0.40];
        pts[263] = [0.75, 0.40];
        pts[50] = [0.32, 0.56];
        pts[280] = [0.68, 0.56];
        pts
    }
    #[test]
    fn cheek_fields_follow_light_and_obstructions_and_stay_inside_mesh() {
        let img = ImageF::from_vec(200, 200, [0.4, 0.30, 0.26].repeat(40000));
        let lm = test_mesh();
        let frame = Frame::new(&img, &lm).unwrap();
        let mut p = Params {
            face_light_strength: 100.,
            face_light_angle: 0.,
            face_light_nose: 0.,
            face_light_forehead: 0.,
            face_light_orbit: 0.,
            face_light_chin: 0.,
            ..Default::default()
        };
        let r = field(&img, &lm, frame, &p, |_, _| 1.);
        p.face_light_angle = 180.;
        let l = field(&img, &lm, frame, &p, |_, _| 1.);
        assert!(r.at(135., 113.) > r.at(64., 113.));
        assert!(l.at(64., 113.) > l.at(135., 113.));
        assert_eq!(l.at(4., 106.), 0.);
        assert_eq!(l.at(199., 0.), 0.);
        assert_eq!(l.at(100., 146.), 0.);
        assert!(l.at(68., 80.) < l.at(135., 113.));
        assert!(l.at(132., 80.) < l.at(135., 113.));
        let guard = field(&img, &lm, frame, &p, |x, _| if x < 100 { 0. } else { 1. });
        assert_eq!(guard.at(64., 113.), 0.);
        assert!(guard.at(135., 113.) > 0.);
        p.face_light_cheek = 0.;
        assert!(field(&img, &lm, frame, &p, |_, _| 1.)
            .values
            .iter()
            .all(|x| *x == 0.));
    }
    #[test]
    fn selection_cannot_jump_to_distant_neighbour() {
        let face = |x| crate::face::FaceDetection {
            bbox: [x - 0.08, 0.31, 0.16, 0.26],
            score: 0.95,
            landmarks: [[0.; 2]; 5],
            anchors: crate::face::FaceAnchors {
                nose: [x, 0.45],
                left_eye: [x - 0.03, 0.4],
                right_eye: [x + 0.03, 0.4],
                chin: [x, 0.55],
            },
        };
        let f = [face(0.22), face(0.55)];
        assert_eq!(choose(&f, Some([0.56, 0.46])), Some(1));
        assert_eq!(choose(&f, Some([0.93, 0.5])), None);
        assert_eq!(choose(&[], None), None);
    }
}

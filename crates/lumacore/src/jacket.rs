//! Opt-in silhouette for a jacket on a single portrait. Extend up to the
//! shoulder line, not across the whole frame. Hand exclusions and the user's
//! brush corrections are still evaluated on the actual full-size selection.
use super::{segmentation, ImageF, LocalLayer, Prepared, Shape};
use crate::{color::smoothstep, face, pose};
use std::sync::Arc;

/// Model coordinates, not frame percentages. Protect lifted sleeves and
/// crossed forearms only when upper-body scale and position are plausible.
struct Limb {
    a: [f32; 2],
    b: [f32; 2],
    radius: f32,
}
impl Limb {
    fn allowed(&self, x: f32, y: f32) -> f32 {
        let (u, v) = (self.b[0] - self.a[0], self.b[1] - self.a[1]);
        let t =
            (((x - self.a[0]) * u + (y - self.a[1]) * v) / (u * u + v * v).max(1.)).clamp(0., 1.);
        let distance = (x - self.a[0] - u * t).hypot(y - self.a[1] - v * t);
        smoothstep(self.radius * 0.89, self.radius * 1.38, distance)
    }
}
fn protected_limbs(points: &[[f32; 3]], span: f32) -> Vec<Limb> {
    let mut result = Vec::new();
    if points.len() < 17 || span <= 1. {
        return result;
    }
    let xy = |n: usize| [points[n][0], points[n][1]];
    for i in [11, 12] {
        let (s, e, w) = (xy(i), xy(i + 2), xy(i + 4));
        let lift = w[1] < s[1] + 0.22 * span && e[1] < s[1] + span * 0.58;
        let cross = (w[0] - e[0]).abs() > 0.54 * span && (w[1] - e[1]).abs() < 0.38 * span;
        if lift {
            let from = [s[0] * 0.62 + e[0] * 0.38, s[1] * 0.62 + e[1] * 0.38];
            result.push(Limb {
                a: from,
                b: e,
                radius: span * 0.24,
            });
        }
        if lift || cross {
            result.push(Limb {
                a: e,
                b: w,
                radius: span * 0.20,
            });
        }
    }
    result
}

pub(super) fn extend(img: &ImageF, layer: &mut Prepared) -> Result<(), String> {
    let model = face::default_model().ok_or("肩袖选区缺少人脸检测模型")?;
    let work = img.fit_within(1100);
    let faces = face::detect_faces(&work, &model)?;
    let Some(face) = faces.first().filter(|f| f.score >= 0.75) else {
        return Err("未定位到可靠人脸，请关闭肩袖扩展后手绘补充".into());
    };
    let [x, y, w, h] = face.bbox;
    if faces
        .iter()
        .skip(1)
        .any(|f| f.score > 0.65 && f.bbox[2] * f.bbox[3] > w * h * 0.07)
    {
        return Err("合照不能自动扩展肩袖，请改用单人换装并手绘补充".into());
    }
    let (width, height) = (work.w, work.h);
    let [l, t, fw, fh] = [
        x * width as f32,
        y * height as f32,
        w * width as f32,
        h * height as f32,
    ];
    if fw < 42. || fh < 48. || t + 1.15 * fh > height as f32 {
        return Err("可见肩部不足，请手绘需要换装的范围".into());
    }
    let mut parts = [Shape::Hair, Shape::Matte, Shape::FaceSkin, Shape::BodySkin].map(|shape| {
        Prepared::new(
            &LocalLayer {
                shape,
                ..LocalLayer::default()
            },
            img.w,
            img.h,
        )
    });
    segmentation::prepare(img, &mut parts)?;
    let [hair, person, skin, body] = parts;
    let body = body.part.ok_or("缺少身体分区")?;
    let hair = hair.part.ok_or("缺少发丝分区")?;
    let person = person.part.ok_or("缺少人物蒙版")?;
    let skin = skin.part.ok_or("缺少面部蒙版")?;
    let cloth = segmentation::fabric_plane(&work)?;
    let (mut mx, mut my, mut half, mut tilt) = (l + 0.5 * fw, t + 1.24 * fh, 1.36 * fw, 0.);
    let mut protect_arms = Vec::new();
    let mut waist: Option<f32> = None;
    if let Some((pose, detector)) = pose::default_models() {
        if let Ok(joints) = pose::landmarks(&work, &pose, &detector) {
            if joints.len() >= 13 {
                let [a, b] = [joints[11], joints[12]];
                let (cx, cy) = ((a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5);
                let span = (b[0] - a[0]).abs();
                if (cx - mx).abs() < 0.65 * fw
                    && (1.0..1.75).contains(&((cy - t) / fh))
                    && (1.18..4.1).contains(&(span / fw))
                    && (a[1] - b[1]).abs() < 0.71 * fh
                {
                    protect_arms = protected_limbs(&joints, span);
                    if joints.len() >= 25 {
                        let hip = (joints[23][1] + joints[24][1]) * 0.5;
                        if (0.9 * span..3.2 * span).contains(&(hip - cy)) {
                            waist = Some(hip);
                        }
                    }
                    mx = cx;
                    my = cy;
                    half = span * 0.5 + fw * 0.37;
                    tilt = ((b[1] - a[1]) / (b[0] - a[0])).clamp(-0.45, 0.45);
                }
            }
        }
    }
    let sx = img.w as f32 / width as f32;
    let sy = img.h as f32 / height as f32;
    let mut matte = vec![0; work.n()];
    let mut original = 0;
    for (i, alpha) in matte.iter_mut().enumerate() {
        let (u, v) = ((i % width) as f32 + 0.5, (i / width) as f32 + 0.5);
        let (a, b) = (u * sx, v * sy);
        let clothing = cloth(u, v);
        original += usize::from(clothing > 0.65);
        let local = (u - mx) / half;
        // A tapered, sloped shoulder line blends into the torso. Avoid
        // extending below the chest over skirts, furniture or raised arms.
        let side = local.abs();
        let shoulder_y = my + tilt * (u - mx) - 0.18 * fh + 0.105 * side.powi(2) * fh;
        let level = (v - shoulder_y) / fh;
        let width_taper = 1.12 + 0.12 * level.clamp(0., 0.95);
        let shoulder = smoothstep(-0.09, 0.085, level)
            * (1. - smoothstep(0.92 * width_taper, 1.18 * width_taper, side));
        let collar = ((u - (l + 0.5 * fw)) / fw).abs();
        let lower = (v - t) / fh;
        let chin = smoothstep(1.025, 1.16, lower + 0.06 * smoothstep(0.2, 0.62, collar));
        let length = 1. - smoothstep(0.60, 1.06, level + 0.10 * side);
        let visible = smoothstep(0.45, 0.94, person.at(a, b));
        let torso = body.at(a, b).max(clothing);
        // The semantic mask vetoes flat rectangles outside the garment.
        let support = smoothstep(0.02, 0.38, torso);
        let cover = shoulder * length * chin * visible * support;
        let protect = 1. - smoothstep(0.12, 0.65, hair.at(a, b).max(skin.at(a, b)));
        let mut safe = protect;
        for arm in &protect_arms {
            safe = safe.min(arm.allowed(u, v));
        }
        if let Some(hip) = waist {
            safe *= 1. - smoothstep(hip - 0.1 * fh, hip + 0.22 * fh, v);
        }
        // Shoulders are the only intended extension into skin. Keep the
        // head and unrelated islands above the collar out of an outfit.
        safe *= smoothstep(0.93, 1.02, lower + 0.16 * smoothstep(0.25, 0.64, collar));
        *alpha = (255. * clothing.max(cover) * safe).round() as u8;
    }
    if original < work.n() / 450 {
        return Err("没有足够的原衣物可参考，请手绘换装区域".into());
    }
    layer.part = Some(Arc::new(segmentation::Plane::new(
        matte, width, height, img,
    )));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raised_arm_and_crossed_forearm_keep_their_orientation() {
        let mut joints = [[0.; 3]; 25];
        for (i, (x, y)) in [
            (11, (90., 100.)),
            (13, (39., 108.)),
            (15, (35., 45.)),
            (12, (190., 100.)),
            (14, (200., 175.)),
            (16, (135., 185.)),
        ] {
            joints[i] = [x, y, 0.];
        }
        let mask = protected_limbs(&joints, 100.);
        let allow = |x, y| mask.iter().map(|g| g.allowed(x, y)).fold(1., f32::min);
        assert_eq!(allow(37., 62.), 0.);
        assert_eq!(allow(68., 104.), 0.);
        assert_eq!(allow(157., 183.), 0.);
        assert_eq!(allow(145., 121.), 1.);
        assert!(protected_limbs(&joints[..9], 100.).is_empty());
    }
}

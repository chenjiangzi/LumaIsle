//! 身体美型（第 8 组）：瘦腿 / 收腰 / 瘦手臂。
//!
//! 原版靠人体姿态关键点（`poselandmarks`，33 点）定位腿、腰、手臂再局部推挤。
//! 现在两条路：
//!
//! * **有点位**（`pose.rs` 的 33 点，像素坐标）：腰线取左右髋（23/24）之间，腿在髋以下，
//!   手臂取肩（11/12）到腕（15/16）之间；每一行仍按人物掩膜的轮廓宽度收窄，但中心/区间
//!   来自真实骨架，而不是按整幅图的比例硬编码。
//! * **没点位**：保留原来的「人物掩膜行剖面 + 固定纵向比例区间」回退。
//!
//! 两种路径都保留既有约束：下巴以上不动、最大收窄 12%。

use crate::image::{clamp01, ImageF};

/// 三个滑杆，0..100。
#[derive(Clone, Copy, Debug, Default)]
pub struct Body {
    pub leg: f32,
    pub waist: f32,
    pub arm: f32,
}

impl Body {
    pub fn is_identity(&self) -> bool {
        self.leg <= 0.0 && self.waist <= 0.0 && self.arm <= 0.0
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    if b <= a {
        return if x >= b { 1.0 } else { 0.0 };
    }
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 每一行在「人物」内部的中心与半宽。
fn row_profile(mask: &[f32], w: usize, h: usize) -> Vec<(f32, f32)> {
    let mut prof = vec![(w as f32 * 0.5, 0.0f32); h];
    for y in 0..h {
        let mut sum = 0.0f32;
        let mut sx = 0.0f32;
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for x in 0..w {
            let v = mask[y * w + x];
            if v > 0.25 {
                sum += v;
                sx += v * x as f32;
                lo = lo.min(x as f32);
                hi = hi.max(x as f32);
            }
        }
        if sum > 0.5 {
            prof[y] = (sx / sum, ((hi - lo) * 0.5).max(1.0));
        }
    }
    // 个别行没检出时用上下最近的填上，避免锯齿
    let mut last = (w as f32 * 0.5, 0.0f32);
    for y in 0..h {
        if prof[y].1 <= 0.0 {
            prof[y] = last;
        } else {
            last = prof[y];
        }
    }
    for y in (0..h).rev() {
        if prof[y].1 <= 0.0 {
            prof[y] = last;
        } else {
            last = prof[y];
        }
    }
    prof
}

/// 收窄强度（0..1）：三个滑杆按纵向区间加权求和。
/// `top` 是允许生效的起始高度（归一化），其上是脸，不动。
fn squeeze_at(y: f32, h: f32, b: &Body, top: f32) -> f32 {
    let t = (y / h.max(1.0)).clamp(0.0, 1.0);
    // 脸部及以上的行完全跳过，避免把脸压扁
    if t < top {
        return 0.0;
    }
    // 进入生效区时再淡入一小段，避免突然开始收窄
    let ramp = smoothstep(top, (top + 0.06).min(1.0), t);
    // 收腰：躯干中部
    let waist = smoothstep(0.28, 0.40, t) * (1.0 - smoothstep(0.48, 0.60, t));
    // 瘦腿：下半部
    let leg = smoothstep(0.58, 0.68, t);
    // 瘦手臂：上半身两侧（靠行宽以外的部分，用同一个纵向区间近似）
    let arm = smoothstep(0.22, 0.34, t) * (1.0 - smoothstep(0.50, 0.62, t));
    let s = (b.waist / 100.0) * waist + (b.leg / 100.0) * leg + (b.arm / 100.0) * arm;
    // 最大收窄 12%，再大就明显变形了
    (s * ramp * 0.12).clamp(0.0, 0.12)
}

/// 从 33 点里抽出第 8 组需要的骨架（像素坐标）。
struct Skeleton {
    hip_y: f32,
    knee_y: f32,
    ankle_y: f32,
    shoulder_y: f32,
    wrist_y: f32,
    hip_cx: f32,
    hip_half: f32,
    /// 左右腿：髋(23/24) → 膝(25/26) → 踝(27/28)。
    legs: [[(f32, f32); 3]; 2],
    /// 左右臂：肩(11/12) → 肘(13/14) → 腕(15/16)。
    arms: [[(f32, f32); 3]; 2],
}

impl Skeleton {
    fn new(lm: &[[f32; 3]], w: usize) -> Option<Skeleton> {
        if lm.len() < 33 {
            return None;
        }
        let p = |i: usize| (lm[i][0], lm[i][1]);
        let hip = [p(23), p(24)];
        let knee = [p(25), p(26)];
        let ankle = [p(27), p(28)];
        let shoulder = [p(11), p(12)];
        let elbow = [p(13), p(14)];
        let wrist = [p(15), p(16)];
        let finite = |q: (f32, f32)| q.0.is_finite() && q.1.is_finite();
        if !hip.iter().chain(knee.iter()).chain(ankle.iter()).chain(shoulder.iter()).chain(wrist.iter()).all(|q| finite(*q)) {
            return None;
        }
        let hip_y = (hip[0].1 + hip[1].1) * 0.5;
        let knee_y = (knee[0].1 + knee[1].1) * 0.5;
        let ankle_y = (ankle[0].1 + ankle[1].1) * 0.5;
        let shoulder_y = (shoulder[0].1 + shoulder[1].1) * 0.5;
        let wrist_y = wrist[0].1.max(wrist[1].1);
        // 髋在肩之上、膝在髋之上是硬约束；不满足说明点位不可信，退回掩膜回退
        if !(shoulder_y < hip_y && hip_y < knee_y) {
            return None;
        }
        let hip_cx = (hip[0].0 + hip[1].0) * 0.5;
        let hip_half = ((hip[0].0 - hip[1].0).abs() * 0.5).max(w as f32 * 0.01);
        Some(Skeleton {
            hip_y,
            knee_y,
            ankle_y,
            shoulder_y,
            wrist_y,
            hip_cx,
            hip_half,
            legs: [
                [hip[0], knee[0], ankle[0]],
                [hip[1], knee[1], ankle[1]],
            ],
            arms: [
                [shoulder[0], elbow[0], wrist[0]],
                [shoulder[1], elbow[1], wrist[1]],
            ],
        })
    }

    /// 一条三段折线在 `y` 处的 x（超出两端就取端点）。
    fn x_at(p: &[(f32, f32); 3], y: f32) -> f32 {
        if y <= p[0].1 {
            return p[0].0;
        }
        if y <= p[1].1 {
            let t = (y - p[0].1) / (p[1].1 - p[0].1).max(1e-4);
            return p[0].0 + (p[1].0 - p[0].0) * t;
        }
        if y <= p[2].1 {
            let t = (y - p[1].1) / (p[2].1 - p[1].1).max(1e-4);
            return p[1].0 + (p[2].0 - p[1].0) * t;
        }
        p[2].0
    }

    fn leg_center(&self, y: f32) -> f32 {
        (Self::x_at(&self.legs[0], y) + Self::x_at(&self.legs[1], y)) * 0.5
    }

    /// 每个滑杆在高度 `t`（0..1）上的权重。
    fn weights(&self, t: f32, h: f32) -> (f32, f32, f32) {
        // 髋在画面外（半身像）时把「腰线」压到画面底部：原版即使腿不在画面内也会动，
        // 而且点位给出的 x 仍然是可信的；不这样做整组会静默失效。
        let hip = (self.hip_y / h).min(1.0);
        let sh = self.shoulder_y / h;
        let wr = (self.wrist_y / h).max(sh + 0.03);
        // 腰带宽窄仍按真实髋→膝距离（不能被上面的 clamp 吃掉）
        let leg_span = ((self.knee_y - self.hip_y) / h).max(0.03);
        // 腰：髋线附近，往上淡入、往下很快退出（下面交给腿）
        let waist = smoothstep(hip - 0.30 * leg_span, hip - 0.10 * leg_span, t)
            * (1.0 - smoothstep(hip + 0.08 * leg_span, hip + 0.22 * leg_span, t));
        // 腿：髋以下一直到底
        let leg = smoothstep(hip + 0.01, hip + 0.10 * leg_span.max(0.02), t);
        // 手臂：肩到腕
        let arm_span = (wr - sh).max(0.03);
        let mut arm = smoothstep(sh, sh + 0.12 * arm_span, t) * (1.0 - smoothstep(wr, wr + 0.04, t));
        // 腕在肩之上是模型的坏点（半身像常见）：宁可不动，也不要在胸口凭空收一段
        if self.wrist_y <= self.shoulder_y {
            arm = 0.0;
        }
        // 踝在画面内时，腿到踝为止；踝在画面外就一直做到画面底部
        let ankle = self.ankle_y / h;
        let leg = if ankle <= 1.05 {
            leg * (1.0 - smoothstep(ankle, ankle + 0.03, t))
        } else {
            leg
        };
        (waist.clamp(0.0, 1.0), leg.clamp(0.0, 1.0), arm.clamp(0.0, 1.0))
    }
}

/// 局部水平收窄。`mask` 是人物掩膜；为 None 时用居中的椭圆近似。
///
/// `landmarks` 是 `pose::landmarks` 的 33 点（像素坐标 + 归一化 z）；
/// 有点位时按真实骨架定位腰/腿/臂，没有时退回掩膜行剖面的固定比例区间。
pub fn slim(
    img: &ImageF,
    mask: Option<&[f32]>,
    b: &Body,
    face_bottom: Option<f32>,
    landmarks: Option<&[[f32; 3]]>,
) -> Option<ImageF> {
    if b.is_identity() {
        return None;
    }
    let (w, h) = (img.w, img.h);
    let fallback;
    let mask = match mask {
        Some(m) if m.len() == w * h => m,
        _ => {
            // 没有人形掩膜时，用一个居中的椭圆当作人体
            fallback = {
                let mut v = vec![0.0f32; w * h];
                let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.62);
                let (rx, ry) = (w as f32 * 0.22, h as f32 * 0.45);
                for y in 0..h {
                    for x in 0..w {
                        let dx = (x as f32 - cx) / rx;
                        let dy = (y as f32 - cy) / ry;
                        if dx * dx + dy * dy < 1.0 {
                            v[y * w + x] = 1.0;
                        }
                    }
                }
                v
            };
            &fallback[..]
        }
    };
    let prof = row_profile(mask, w, h);
    // 生效起点：有下巴坐标就用它，没有就取人物上沿往下 12%
    let top = match face_bottom {
        Some(y) => y.clamp(0.0, 0.95),
        None => {
            let first = prof.iter().position(|p| p.1 > 0.0).unwrap_or(0) as f32 / h as f32;
            (first + 0.12).clamp(0.0, 0.95)
        }
    };
    let skel = landmarks.and_then(|lm| Skeleton::new(lm, w));

    let mut out = img.clone();
    for y in 0..h {
        let t = y as f32 / h.max(1) as f32;
        if t < top {
            continue;
        }
        let ramp = smoothstep(top, (top + 0.06).min(1.0), t);

        // 身体（腰+腿）的收窄量与中心；手臂单独在两侧做局部收窄
        let (s_body, cx, half, s_arm, arm_y) = match &skel {
            Some(sk) => {
                let (waist, leg, arm) = sk.weights(t, h as f32);
                let bw = (b.waist / 100.0) * waist + (b.leg / 100.0) * leg;
                let s = (bw * ramp * 0.12).clamp(0.0, 0.12);
                let c = if waist + leg > 1e-4 {
                    (waist * sk.hip_cx + leg * sk.leg_center(y as f32)) / (waist + leg)
                } else {
                    prof[y].0
                };
                // 轮廓宽度仍由掩膜给出（避免压到背景）；没有可信轮廓时用髋宽兜底
                let half = prof[y].1.clamp(sk.hip_half * 0.8, sk.hip_half * 2.5);
                let s_arm = ((b.arm / 100.0) * arm * ramp * 0.12).clamp(0.0, 0.12);
                (s, c, half, s_arm, y as f32)
            }
            None => (squeeze_at(y as f32, h as f32, b, top), prof[y].0, prof[y].1, 0.0, y as f32),
        };

        if s_body <= 1e-4 && s_arm <= 1e-4 {
            continue;
        }
        let k_body = (1.0 - s_body).max(0.5);
        for x in 0..w {
            let mut sx = x as f32;
            // 身体收窄：只在人物行宽内，行外保持不动
            let dx = sx - cx;
            if s_body > 1e-4 && dx.abs() <= half {
                sx = cx + dx / k_body;
            }
            // 手臂收窄：肩→腕中心线两侧的局部区域
            if s_arm > 1e-4 && mask[y * w + x] > 0.25 {
                if let Some(sk) = &skel {
                    let radius = (sk.hip_half * 0.9).clamp(w as f32 * 0.03, w as f32 * 0.12);
                    for side in &sk.arms {
                        let ax0 = Skeleton::x_at(side, arm_y);
                        let ax = if s_body > 1e-4 && (ax0 - cx).abs() <= half {
                            cx + (ax0 - cx) / k_body
                        } else {
                            ax0
                        };
                        let d = (sx - ax).abs();
                        if d < radius {
                            let wt = 1.0 - smoothstep(radius * 0.55, radius, d);
                            sx = ax + (sx - ax) / (1.0 - s_arm * wt).max(0.5);
                        }
                    }
                }
            }
            let sx = sx.clamp(0.0, (w - 1) as f32);
            if (sx - x as f32).abs() < 1e-4 {
                continue;
            }
            // 双线性采样（t 必须夹在 0..1，否则会外插出条纹）
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(w - 1);
            let f = (sx - x0 as f32).clamp(0.0, 1.0);
            let a = img.get(y * w + x0.min(w - 1));
            let c = img.get(y * w + x1);
            let px = [
                a[0] + (c[0] - a[0]) * f,
                a[1] + (c[1] - a[1]) * f,
                a[2] + (c[2] - a[2]) * f,
            ];
            out.set(y * w + x, [clamp01(px[0]), clamp01(px[1]), clamp01(px[2])]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: usize, h: usize) -> ImageF {
        let mut img = ImageF::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.set(y * w + x, [x as f32 / w as f32, y as f32 / h as f32, 0.5]);
            }
        }
        img
    }

    /// 合成一副站姿骨架：髋在 0.5h、膝 0.7h、踝 0.9h，肩 0.25h、腕 0.45h。
    fn skeleton(w: f32, h: f32) -> Vec<[f32; 3]> {
        let mut lm = vec![[0.0f32; 3]; 33];
        let cx = w * 0.5;
        let put = |lm: &mut Vec<[f32; 3]>, i: usize, x: f32, y: f32| lm[i] = [x, y, 0.0];
        put(&mut lm, 11, cx + w * 0.15, h * 0.25);
        put(&mut lm, 12, cx - w * 0.15, h * 0.25);
        put(&mut lm, 13, cx + w * 0.16, h * 0.35);
        put(&mut lm, 14, cx - w * 0.16, h * 0.35);
        put(&mut lm, 15, cx + w * 0.16, h * 0.45);
        put(&mut lm, 16, cx - w * 0.16, h * 0.45);
        put(&mut lm, 23, cx + w * 0.12, h * 0.5);
        put(&mut lm, 24, cx - w * 0.12, h * 0.5);
        put(&mut lm, 25, cx + w * 0.10, h * 0.7);
        put(&mut lm, 26, cx - w * 0.10, h * 0.7);
        put(&mut lm, 27, cx + w * 0.08, h * 0.9);
        put(&mut lm, 28, cx - w * 0.08, h * 0.9);
        lm
    }

    #[test]
    fn landmarks_keep_the_face_out_of_the_leg_squeeze() {
        let (w, h) = (80, 200);
        let img = gradient(w, h);
        let lm = skeleton(w as f32, h as f32);
        let b = Body { leg: 100.0, waist: 0.0, arm: 0.0 };
        let out = slim(&img, None, &b, Some(0.25), Some(&lm)).expect("should change");
        // 下巴以上（<0.25h）逐像素不变
        for y in 0..50 {
            for x in 0..w {
                assert_eq!(out.get(y * w + x), img.get(y * w + x), "第 {y} 行（脸）不应被改动");
            }
        }
        // 腿区（髋以下）确实有改动
        let changed = (120..190)
            .flat_map(|y| (0..w).map(move |x| (y, x)))
            .filter(|(y, x)| out.get(y * w + x) != img.get(y * w + x))
            .count();
        assert!(changed > 100, "腿区应被收窄，实际改动 {changed} 像素");
    }

    #[test]
    fn without_landmarks_the_mask_profile_fallback_is_used() {
        let (w, h) = (80, 200);
        let img = gradient(w, h);
        let mut mask = vec![0.0f32; w * h];
        for y in 20..190 {
            for x in 20..60 {
                mask[y * w + x] = 1.0;
            }
        }
        let b = Body { leg: 100.0, waist: 100.0, arm: 0.0 };
        let out = slim(&img, Some(&mask), &b, Some(0.2), None).expect("should change");
        let changed = (0..h)
            .flat_map(|y| (0..w).map(move |x| (y, x)))
            .filter(|(y, x)| out.get(y * w + x) != img.get(y * w + x))
            .count();
        assert!(changed > 100, "回退路径也应生效");
        // 脸以上仍然不动
        for y in 0..40 {
            for x in 0..w {
                assert_eq!(out.get(y * w + x), img.get(y * w + x));
            }
        }
    }
}

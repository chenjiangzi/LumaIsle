//! 五官重塑（第 9 组）：把 30 个滑杆变成围绕脸部锚点的推挤。
//!
//! 原版靠人脸关键点（MediaPipe）自动定位五官；这里用四个手工锚点（左右眼、鼻尖、下巴）
//! 建立脸部坐标系，再把每个滑杆换成 `liquify` 的推挤，由同一个变形引擎执行。位移量以眼距为
//! 尺度，所以换分辨率结果一致。

use serde::{Deserialize, Serialize};

use crate::{liquify::Push, params::Params};

/// The four points that define the face frame, in normalised image coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchors {
    pub left_eye: [f32; 2],
    pub right_eye: [f32; 2],
    pub nose: [f32; 2],
    pub chin: [f32; 2],
    /// 478 点网格补出的左右颞骨（[左, 右]）。人工点选时为空，退回按眼距推。
    #[serde(default)]
    pub cheeks: Option<[[f32; 2]; 2]>,
    /// 脸宽（左颞 127 ↔ 右颞 356）除以眼距；人工点选时为空。
    #[serde(default)]
    pub face_width: Option<f32>,
    /// 脸颊两侧的最外轮廓点（[左, 右]，网格里的 234 / 454）。人工点选时为空。
    ///
    /// 瘦脸推的是这两个点：实测原版的位移峰值就落在它们上面，方向指向眼中心。
    #[serde(default)]
    pub outline: Option<[[f32; 2]; 2]>,
}

impl Default for Anchors {
    fn default() -> Self {
        // a centred portrait: eyes at 40 % height, chin at 75 %
        Self { left_eye: [0.40, 0.40], right_eye: [0.60, 0.40], nose: [0.50, 0.52], chin: [0.50, 0.75], cheeks: None, face_width: None, outline: None }
    }
}

impl Anchors {
    /// 从 478 点网格现算一套锚点（CLI / 批处理路径没有人手点选的锚点）。
    ///
    /// 点位按 MediaPipe 的编号：左右眼用眼轮廓的均值（等价于眼中心）、
    /// 鼻尖 4、下巴 152、颞骨 172/397、脸宽用两颞 127↔356。
    pub fn from_landmarks(lm: &[[f32; 2]]) -> Option<Anchors> {
        let at = |i: usize| lm.get(i).copied();
        let mean = |idx: &[usize]| -> Option<[f32; 2]> {
            let mut sum = [0.0f32; 2];
            let mut n = 0.0f32;
            for &i in idx {
                if let Some(p) = lm.get(i) {
                    sum[0] += p[0];
                    sum[1] += p[1];
                    n += 1.0;
                }
            }
            (n >= 3.0).then(|| [sum[0] / n, sum[1] / n])
        };
        let left_eye = mean(&crate::makeup::EYE_LEFT)?;
        let right_eye = mean(&crate::makeup::EYE_RIGHT)?;
        let nose = at(4).or_else(|| at(1))?;
        let chin = at(152)?;
        let cheeks = match (at(172), at(397)) {
            (Some(l), Some(r)) => Some([l, r]),
            _ => None,
        };
        let eye = dist(left_eye, right_eye);
        let face_width = match (at(127), at(356)) {
            (Some(l), Some(r)) => (eye > 1e-4).then(|| dist(l, r) / eye),
            _ => None,
        };
        // 瘦脸用的颊点：人脸椭圆上的 234 / 454。离脸中心太近或太远的（侧脸 / 网格失败）
        // 一律丢掉，调用方退回默认位置。
        let centre = [(left_eye[0] + right_eye[0]) * 0.5, (left_eye[1] + right_eye[1]) * 0.5];
        let outline = match (at(234), at(454)) {
            (Some(l), Some(r)) => {
                let ok = |p: [f32; 2]| {
                    let d = dist(p, centre);
                    d > 0.4 * eye && d < 2.2 * eye
                };
                (eye > 1e-4 && ok(l) && ok(r)).then_some([l, r])
            }
            _ => None,
        };
        let anchors = Anchors { left_eye, right_eye, nose, chin, cheeks, face_width, outline };
        // 网格失败时（小人脸、大侧脸）下巴/鼻尖会跑到脸外几个眼距，推出去只是乱画：
        // 这种锚点当不存在，`derive_anchors` 会退回按人脸框摆的通用锚点。
        let chin_d = dist(chin, centre) / eye.max(1e-6);
        let nose_d = dist(nose, centre) / eye.max(1e-6);
        let sane = (0.9..=3.0).contains(&chin_d) && (0.2..=1.8).contains(&nose_d);
        (anchors.is_set() && sane).then_some(anchors)
    }

    /// 网格不可用时，按人脸框摆一套正脸锚点（通用人体比例，不依赖关键点）。
    pub fn from_box(b: [f32; 4]) -> Anchors {
        let (x, y, w, h) = (b[0], b[1], b[2], b[3]);
        Anchors {
            left_eye: [x + 0.33 * w, y + 0.42 * h],
            right_eye: [x + 0.67 * w, y + 0.42 * h],
            nose: [x + 0.50 * w, y + 0.60 * h],
            chin: [x + 0.50 * w, y + 0.97 * h],
            cheeks: None,
            face_width: Some(1.9),
            outline: Some([[x + 0.07 * w, y + 0.60 * h], [x + 0.93 * w, y + 0.60 * h]]),
        }
    }

    /// True when the four points are inside the picture and not on top of each other.
    pub fn is_set(&self) -> bool {
        let inside = |p: [f32; 2]| p[0] > 0.0 && p[0] < 1.0 && p[1] > 0.0 && p[1] < 1.0;
        inside(self.left_eye)
            && inside(self.right_eye)
            && inside(self.nose)
            && inside(self.chin)
            && dist(self.left_eye, self.right_eye) > 0.02
            && dist(self.nose, self.chin) > 0.02
    }
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn norm(v: [f32; 2]) -> [f32; 2] {
    let l = (v[0] * v[0] + v[1] * v[1]).sqrt().max(1e-6);
    [v[0] / l, v[1] / l]
}

fn value(params: &Params, name: &str) -> f32 {
    params.other.get(name).and_then(|v| v.as_f64()).map_or(0.0, |v| v as f32)
}

/// 30 个滑杆是否全为 0（全 0 时整组无动作，连网格都不用算）。
pub fn is_identity(params: &Params) -> bool {
    SLIDERS.iter().all(|name| value(params, name) == 0.0)
}

/// The 30 sliders of 五官重塑, in the order of the original panel.
pub const SLIDERS: &[&str] = &[
    "thin_face_left", "thin_face_right", "left_temple_size", "right_temple_size",
    "left_cheekbone_strength_value", "right_cheekbone_strength_value", "face_width_v", "head_size",
    "left_chin_strength_value", "right_chin_strength_value", "among_people_size", "atrium_size",
    "chin_height_value", "left_eye_big_value", "right_eye_big_value", "eye_tilt_v", "eye_height_v",
    "eye_distan_v", "eye_up_down_v", "eye_width_v", "nose_celebration", "nose_up_down",
    "nose_left_right", "als_nasi_width_v", "nose_pointed", "mouth_size_v", "mouth_width",
    "mouth_up_down_v", "mouth_left_right_v", "mouth_tilt_v",
];

/// The strokes of 五官重塑 for the current parameters; empty when every slider is at zero.
///
/// 几何全部在**像素坐标**里算（`size` = 图像宽高），最后再换回归一化坐标：原版的位移场是
/// 各向同性的，而以前在归一化坐标里用同一个 `unit` 缩放 x/y，竖方向被拉长了 h/w 倍。
///
/// 幅度标定见 `tmp/fix_g9/`（`measure.py` 用 LK 追踪逐滑杆量原版的位移）：
///
/// | 滑杆 | 原版峰值位移（眼距） | 位置（眼距，原点在两眼中心） | 影响半径 |
/// |---|---|---|---|
/// | thin_face_left=50 | 0.045 | 左轮廓 (−1.1, +0.6)，指向脸中心 | 1.1 |
/// | thin_face_right=50 | 0.01–0.05 | 同上，幅度按该侧轮廓宽度缩放 | 1.1 |
/// | left_eye_big_value=50 | 0.007 | 左眼中心 | 0.5 |
/// | chin_height_value=30 | 0.010–0.013 | 下巴上方 (0, +1.1)，向上 | 0.55 |
///
/// 瘦脸两侧幅度差异很大且随图变化：023a22/13f79f 左轮廓 1.1 眼距宽（位移 0.045）、
/// 右轮廓只有 0.54（0.011）；0465d6 正好反过来（0.0506 / 0.0044）。所以幅度按
/// 「该侧轮廓离脸中心的距离³」缩放 —— 原版是把轮廓按固定比例往中心收，宽的一侧
/// 实际位移自然大，两边之比随人脸偏转变化。
pub fn strokes(params: &Params, anchors: &Anchors, size: [f32; 2]) -> Vec<Push> {
    if !anchors.is_set() {
        return Vec::new();
    }
    let (w, h) = (size[0].max(1.0), size[1].max(1.0));
    let long = w.max(h);
    let px = |p: [f32; 2]| [p[0] * w, p[1] * h];
    let to_norm = |p: [f32; 2]| [p[0] / w, p[1] / h];
    let (le, re, chin) = (px(anchors.left_eye), px(anchors.right_eye), px(anchors.chin));
    let unit = ((re[0] - le[0]).powi(2) + (re[1] - le[1]).powi(2)).sqrt();
    if unit <= 1e-3 {
        return Vec::new();
    }
    let centre = [(le[0] + re[0]) * 0.5, (le[1] + re[1]) * 0.5];
    // face axes: +x to the right eye, +y towards the chin
    let x_axis = norm([re[0] - le[0], re[1] - le[1]]);
    let y_axis = norm([chin[0] - centre[0], chin[1] - centre[1]]);
    let at = |x: f32, y: f32| {
        [centre[0] + x_axis[0] * x * unit + y_axis[0] * y * unit, centre[1] + x_axis[1] * x * unit + y_axis[1] * y * unit]
    };
    // a push that moves the pixel at (x, y) by (dx, dy) units of the eye distance.
    // 注意：`Push.strength` 是液化的“手劲”（0..1），液化的位移 = 拖动距离 × strength，
    // 所以这里必须填 1.0；以前拿 amount 当 strength 把位移变成了 amount²，
    // 实测比原版弱 30 倍（五官组整组几乎不动就是这个原因）。
    let mut out: Vec<Push> = Vec::new();
    let mut push = |x: f32, y: f32, dx: f32, dy: f32, radius: f32| {
        let amount = (dx * dx + dy * dy).sqrt();
        if amount < 1e-4 {
            return;
        }
        let from = at(x, y);
        let to = [from[0] + (x_axis[0] * dx + y_axis[0] * dy) * unit, from[1] + (x_axis[1] * dx + y_axis[1] * dy) * unit];
        // `radius` 按眼距给；liquify 要的是「长边比例」，在这里换算
        out.push(Push { from: to_norm(from), to: to_norm(to), radius: radius * unit / long, strength: 1.0 });
    };
    // 一个点在人脸坐标系里的 (x, y)（单位是眼距），参数是归一化坐标
    let frame = |p: [f32; 2]| -> (f32, f32) {
        let p = px(p);
        let d = [p[0] - centre[0], p[1] - centre[1]];
        ((d[0] * x_axis[0] + d[1] * x_axis[1]) / unit, (d[0] * y_axis[0] + d[1] * y_axis[1]) / unit)
    };
    // 颧骨位置：有网格就用真点位，人工标注时退回按眼距推
    let (jlx, jly) = anchors.cheeks.map(|c| frame(c[0])).unwrap_or((-0.95, 0.30));
    let (jrx, jry) = anchors.cheeks.map(|c| frame(c[1])).unwrap_or((0.95, 0.30));
    // 瘦脸用的两侧轮廓点（人脸椭圆最外一点），没有网格时退回 ±1 眼距
    let outline = anchors.outline.map(|o| [frame(o[0]), frame(o[1])]).unwrap_or([(-1.0, 0.55), (1.0, 0.55)]);

    let amount = |name: &str| (value(params, name) / 100.0).clamp(-1.0, 1.0);
    // 未经实测标定的滑杆沿用旧的推挤半径（0.55 长边）和旧的 0.45 总增益，
    // 保证除了下面标过的四个滑杆以外，行为一点没变。
    const LEGACY_GAIN: f32 = 0.45;
    let legacy = |name: &str| amount(name) * LEGACY_GAIN;
    let old_radius = |r_long: f32| r_long * long / unit;
    let face = old_radius(0.55); // reach of a face slider, in eye distances
    let eye = old_radius(0.28);
    let small = old_radius(0.30);

    // ---- 脸型 ----
    let width = legacy("face_width_v");
    let temple_l = legacy("left_temple_size");
    let temple_r = legacy("right_temple_size");
    let cheek_l = legacy("left_cheekbone_strength_value");
    let cheek_r = legacy("right_cheekbone_strength_value");
    let chin_l = legacy("left_chin_strength_value");
    let chin_r = legacy("right_chin_strength_value");
    let (hs, ap) = (legacy("head_size"), legacy("among_people_size") * 0.8);
    let head = if hs.abs() >= ap.abs() { hs } else { ap };

    // positive values narrow the face: 该侧轮廓向脸中心收。
    // 原版滑杆 50、轮廓 1.1 眼距时位移 0.045 眼距 → 100 时 0.09 = 0.042·d³
    // （d³ 让「宽的一侧收得多」随人脸偏转自动变化，见函数头的实测表）。
    let mut thin = |side: usize, v: f32| {
        if v == 0.0 {
            return;
        }
        let (x, y0) = outline[side];
        // 原版的位移峰值落在网格颊点再低约 0.4 眼距处（下颌），不是颊骨本身
        let y = y0 + 0.4;
        let d = (x * x + y * y).sqrt().clamp(0.35, 1.55);
        let amp = v * 0.042 * d * d * d;
        push(x, y, -amp * x / d, -amp * y / d, 1.1);
    };
    thin(0, amount("thin_face_left"));
    thin(1, amount("thin_face_right"));
    push(jlx, jly, width * 0.04, 0.0, 0.30);
    push(jrx, jry, -width * 0.04, 0.0, 0.30);
    push(-0.90, -0.35, temple_l * 0.05, 0.0, face);
    push(0.90, -0.35, -temple_r * 0.05, 0.0, face);
    push(-0.62, 0.22, cheek_l * 0.05, 0.0, face);
    push(0.62, 0.22, -cheek_r * 0.05, 0.0, face);
    // 脸纵向的位置都用真实距离：下巴在眼距的 `chin_y` 倍处（023a22 实测 2.1 倍），
    // 不是固定 1.0（以前把「下巴高度」推在嘴巴上）
    let chin_y = frame(anchors.chin).1;
    let mouth_y = {
        // 嘴在鼻尖到下巴的 55 % 处
        let p = [anchors.nose[0] + (anchors.chin[0] - anchors.nose[0]) * 0.55, anchors.nose[1] + (anchors.chin[1] - anchors.nose[1]) * 0.55];
        frame(p).1
    };
    push(-0.32, chin_y, chin_l * 0.05, 0.0, face);
    push(0.32, chin_y, -chin_r * 0.05, 0.0, face);
    // 头大小 / 人群中大小: pull the whole outline
    push(-1.30, 0.30, head * 0.10, 0.0, face * 1.6);
    push(1.30, 0.30, -head * 0.10, 0.0, face * 1.6);
    push(0.0, -1.10, 0.0, head * 0.08, face * 1.6);
    push(0.0, chin_y + 0.25, 0.0, -head * 0.08, face * 1.6);
    // 额头
    push(0.0, -0.95, 0.0, legacy("atrium_size") * 0.06, face);
    // 下巴高度：正值 = 下巴变短（原版 presets 里 juvenile 100 最短、heroic 21 最长），
    // 所以是向上推（-y）。原版实测滑杆 30 时下巴上方 1.1 眼距处上移 0.010–0.013 眼距。
    push(0.0, chin_y * 0.82, 0.0, -amount("chin_height_value") * 0.036, 0.55);

    // ---- 眼睛 ----
    let big_l = amount("left_eye_big_value");
    let big_r = amount("right_eye_big_value");
    let tilt = legacy("eye_tilt_v");
    let height = legacy("eye_height_v");
    let span = legacy("eye_distan_v");
    let lift = legacy("eye_up_down_v");
    let wide = legacy("eye_width_v");
    let (lx, rx) = (-1.0, 1.0);
    // enlarge: push the lids apart（原版实测滑杆 50 时眼睛最多动 0.007 眼距，所以幅度很小；
    // 影响半径 0.5 眼距，0.28 长边 = 1.7 眼距会把半张脸都推上去）
    push(lx, -0.06, 0.0, -big_l * 0.014, 0.5);
    push(lx, 0.06, 0.0, big_l * 0.014, 0.5);
    push(rx, -0.06, 0.0, -big_r * 0.014, 0.5);
    push(rx, 0.06, 0.0, big_r * 0.014, 0.5);
    push(lx - 0.55, 0.0, -(wide * 0.04), 0.0, eye);
    push(rx + 0.55, 0.0, wide * 0.04, 0.0, eye);
    // tilt: outer corners up
    push(lx - 0.9, 0.0, 0.0, tilt * 0.04, eye);
    push(rx + 0.9, 0.0, 0.0, -tilt * 0.04, eye);
    // height of the eye, distance between the eyes, vertical lift
    push(lx, 0.0, 0.0, height * 0.04, eye);
    push(rx, 0.0, 0.0, height * 0.04, eye);
    push(lx, 0.0, -span * 0.05, 0.0, eye);
    push(rx, 0.0, span * 0.05, 0.0, eye);
    push(lx, 0.0, 0.0, lift * 0.04, eye);
    push(rx, 0.0, 0.0, lift * 0.04, eye);

    // ---- 鼻子（鼻尖在 frame 的 y = dist(centre,nose)/unit 处）----
    let nose_y0 = frame(anchors.nose).1;
    let nose_x = amount("nose_left_right");
    let nose_y = amount("nose_up_down");
    let nose_w = amount("als_nasi_width_v");
    let nose_p = amount("nose_pointed");
    let nose_celeb = amount("nose_celebration");
    push(0.0, nose_y0, nose_x * 0.05, nose_y * 0.05, small);
    push(-0.28, nose_y0 + 0.06, nose_w * 0.04, 0.0, small);
    push(0.28, nose_y0 + 0.06, -nose_w * 0.04, 0.0, small);
    push(0.0, nose_y0 + 0.10, 0.0, nose_p * 0.04, small);
    // 鼻头提升：把鼻尖往 -y 推（原版 nose_celebration 正 = 鼻头上提）
    push(0.0, nose_y0, 0.0, -nose_celeb * 0.03, small + 0.1);

    // ---- 嘴（鼻尖到下巴的 55 % 处）----
    let size = amount("mouth_size_v");
    let mw = amount("mouth_width");
    let my = amount("mouth_up_down_v");
    let mx = amount("mouth_left_right_v");
    let mt = amount("mouth_tilt_v");
    push(0.0, mouth_y, mx * 0.05, my * 0.05, small);
    push(-0.45, mouth_y, -(mw * 0.05 + size * 0.03), 0.0, small);
    push(0.45, mouth_y, mw * 0.05 + size * 0.03, 0.0, small);
    push(0.0, mouth_y - 0.16, 0.0, -size * 0.03, small);
    push(0.0, mouth_y + 0.16, 0.0, size * 0.03, small);
    push(-0.45, mouth_y, 0.0, mt * 0.04, small);
    push(0.45, mouth_y, 0.0, -mt * 0.04, small);

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params_with(name: &str, value: f32) -> Params {
        let mut p = Params::default();
        p.other.insert(name.to_string(), serde_json::json!(value));
        p
    }

    #[test]
    fn no_sliders_means_no_strokes() {
        let anchors = Anchors::default();
        assert!(strokes(&Params::default(), &anchors, [1.0, 1.0]).is_empty());
        assert!(strokes(&params_with("thin_face_left", 50.0), &Anchors { left_eye: [0.0, 0.0], ..anchors }, [1.0, 1.0]).is_empty(), "degenerate anchors are refused");
    }

    #[test]
    fn a_face_slider_pushes_the_outline_inwards() {
        let anchors = Anchors::default();
        let on = strokes(&params_with("thin_face_left", 100.0), &anchors, [1.0, 1.0]);
        assert!(!on.is_empty());
        let left_side: Vec<&Push> = on.iter().filter(|p| p.from[0] < anchors.left_eye[0]).collect();
        assert!(!left_side.is_empty(), "the left outline is pushed");
        // pushing inwards means the target is to the right of the source
        assert!(left_side.iter().all(|p| p.to[0] > p.from[0]), "left outline moves right: {left_side:?}");
    }

    #[test]
    fn eye_and_mouth_sliders_stay_near_their_anchors() {
        let anchors = Anchors::default();
        let eye = strokes(&params_with("left_eye_big_value", 100.0), &anchors, [1.0, 1.0]);
        let mouth = strokes(&params_with("mouth_width", 100.0), &anchors, [1.0, 1.0]);
        assert!(!eye.is_empty() && !mouth.is_empty());
        let centre = anchors.left_eye;
        assert!(eye.iter().all(|p| dist(p.from, centre) < 0.25), "eye work stays around the eye");
        assert!(mouth.iter().all(|p| p.from[1] > anchors.nose[1]), "mouth work sits below the nose");
    }

    #[test]
    fn anchors_can_be_derived_from_the_478_point_mesh() {
        // 一张正脸：左眼在 (0.35,0.40)、右眼在 (0.65,0.40)，鼻尖 (0.50,0.55)，
        // 下巴 (0.50,0.80)，颧骨 (0.30,0.55)/(0.70,0.55)，两颞 (0.22,0.35)/(0.78,0.35)
        let mut lm = vec![[0.5f32, 0.5]; 478];
        let ring = |cx: f32, cy: f32, r: f32| -> Vec<[f32; 2]> {
            (0..16).map(|k| {
                let a = std::f32::consts::TAU * k as f32 / 16.0;
                [cx + r * a.cos(), cy + r * a.sin()]
            })
            .collect()
        };
        let left = ring(0.35, 0.40, 0.03);
        let right = ring(0.65, 0.40, 0.03);
        for (k, &i) in crate::makeup::EYE_LEFT.iter().enumerate() {
            lm[i] = left[k];
        }
        for (k, &i) in crate::makeup::EYE_RIGHT.iter().enumerate() {
            lm[i] = right[k];
        }
        lm[4] = [0.50, 0.55];
        lm[152] = [0.50, 0.80];
        lm[172] = [0.30, 0.55];
        lm[397] = [0.70, 0.55];
        lm[127] = [0.22, 0.35];
        lm[356] = [0.78, 0.35];
        let a = Anchors::from_landmarks(&lm).expect("a plain face must yield anchors");
        assert!(a.is_set());
        assert!((a.left_eye[0] - 0.35).abs() < 0.01 && (a.right_eye[0] - 0.65).abs() < 0.01, "eye centres {a:?}");
        assert_eq!(a.chin, [0.50, 0.80]);
        let cheeks = a.cheeks.expect("cheeks from the mesh");
        assert!(cheeks[0][0] < a.left_eye[0] && cheeks[1][0] > a.right_eye[0], "cheeks sit outside the eyes");
        // 脸宽 = 两颞距离 / 眼距 = 0.56 / 0.30
        assert!((a.face_width.expect("face width") - 0.56 / 0.30).abs() < 0.02, "face width {a:?}");
        // 退化网格（所有点重合）不能给出锚点
        assert!(Anchors::from_landmarks(&vec![[0.5f32, 0.5]; 478]).is_some() == false);
    }
}

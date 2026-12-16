//! 人体姿态关键点（33 点）：人物检测 → 正方形 ROI → BlazePose。
//!
//! 换算逻辑照抄 `tmp/pose/run_pose.py`（OpenCV Zoo `mp_pose.py` / `mp_persondet.py` 的等价实现，
//! 33 点与 Python 版最大差 0.003 px），模型是：
//!
//! * `person_det_mediapipe.onnx`：`[1,3,224,224]`（RGB，-1..1），输出 `[1,2254,12]` 回归 +
//!   `[1,2254,1]` 分数；前两个框关键点是 mid-hip / full-body。
//! * `pose.onnx`：`[1,256,256,3]`（RGB，0..1，正立后的 ROI），输出 `[1,195]` = 39×(x,y,z,vis,pres)。
//!
//! 返回的是**整图像素坐标** `(x, y)`，`z` 按长边归一化（原版 `poselandmarks` 里 z 只有 ±0.8，
//! 用像素值会大三个数量级）。不返回 visibility / presence——抓包里没有这两个字段。

#[cfg(feature = "ort")]
mod imp {
    use std::path::{Path, PathBuf};

    use crate::{image::ImageF, onnx};

    /// 33 个关键点（MediaPipe BlazePose 顺序）。
    pub const POINTS: usize = 33;

    const POSE_IN: usize = 256;
    const DET_IN: usize = 224;
    /// 与 `run_pose.py` 一致（检测器自己的默认值是 0.5）。
    const DET_CONF: f32 = 0.3;
    const DET_NMS: f32 = 0.3;
    /// 2254 个 SSD 锚点 = 28²×2 + 14²×2 + 7²×6，顺序固定。
    const DET_ANCHORS: usize = 2254;

    /// 找两个模型：环境变量 → 可执行文件同目录 → 开发目录。缺任何一个都返回 `None`。
    pub fn default_models() -> Option<(PathBuf, PathBuf)> {
        let model = crate::onnx::find_model(
            "LUMAISLE_POSE_MODEL",
            &["pose.onnx", "models/pose.onnx"],
            &["tmp/models/pose.onnx", "../../tmp/models/pose.onnx"],
        )?;
        let det = crate::onnx::find_model(
            "LUMAISLE_POSE_DET",
            &["person_det_mediapipe.onnx", "models/person_det_mediapipe.onnx"],
            &["tmp/models/person_det_mediapipe.onnx", "../../tmp/models/person_det_mediapipe.onnx"],
        )?;
        Some((model, det))
    }

    /// 一张图上的 33 个点：`[x, y, z]`，x/y 是像素，z 是「像素深度 ÷ 长边」。
    pub fn landmarks(img: &ImageF, model: &Path, detector: &Path) -> Result<Vec<[f32; 3]>, String> {
        if img.w < 8 || img.h < 8 {
            return Err("图片太小，跳过姿态模型".to_string());
        }
        let persons = detect(img, detector)?;
        let person = match persons.iter().max_by(|a, b| a.score.total_cmp(&b.score)) {
            Some(p) => *p,
            // 检测不到人就按整图摆一个 ROI（中髋在画面中心，full-body 指向头顶），
            // 与 `run_pose.py` 的兜底一致；33 点仍是模型算的，不造假点。
            None => fallback_person(img.w, img.h),
        };
        if std::env::var_os("LUMAISLE_POSE_DEBUG").is_some() {
            eprintln!(
                "[pose] persons={} best score={:.4} mid_hip={:?} full_body={:?}",
                persons.len(), person.score, person.keypoints[0], person.keypoints[1]
            );
        }
        let crop = pose_crop(img, &person)?;
        if std::env::var_os("LUMAISLE_POSE_DEBUG").is_some() {
            eprintln!(
                "[pose] roi={}x{} pad_bias={:?} angle={:.3}",
                crop.width, crop.height, crop.pad_bias, crop.angle
            );
        }
        let input = {
            let mut v = Vec::with_capacity(POSE_IN * POSE_IN * 3);
            for i in 0..POSE_IN * POSE_IN {
                let p = crop.rotated.get(i);
                v.push(p[0]);
                v.push(p[1]);
                v.push(p[2]);
            }
            v
        };
        let outs = onnx::run(model, [1, POSE_IN as i64, POSE_IN as i64, 3], input)?;
        let (_, data, dims) = outs
            .iter()
            .find(|(_, _, d)| d.last() == Some(&195))
            .ok_or_else(|| format!("姿态模型没有 [..,195] 输出：{:?}", outs.iter().map(|o| &o.2).collect::<Vec<_>>()))?;
        if data.len() < 195 {
            return Err(format!("姿态输出尺寸异常：{dims:?}"));
        }
        let pts = pose_uncrop(data, &crop);
        let long = img.w.max(img.h) as f32;
        Ok(pts
            .iter()
            .take(POINTS)
            .map(|p| [p[0], p[1], p[2] / long.max(1.0)])
            .collect())
    }

    // ------------------------------------------------------------------ detector

    #[derive(Clone, Copy)]
    struct Person {
        /// 检测框 `(x1, y1, x2, y2)`，只要报告/调试时用。
        #[allow(dead_code)]
        bbox: [f32; 4],
        /// 4 个框关键点：mid-hip、full-body、shoulder-center、upper-body-center。
        keypoints: [[f32; 2]; 4],
        score: f32,
    }

    fn fallback_person(w: usize, h: usize) -> Person {
        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        Person {
            bbox: [cx - h as f32 * 0.3, cy - h as f32 * 0.5, cx + h as f32 * 0.3, cy + h as f32 * 0.5],
            keypoints: [
                [cx, cy],
                [cx, cy - 0.3 * h as f32],
                [cx, cy - 0.15 * h as f32],
                [cx, cy - 0.05 * h as f32],
            ],
            score: 0.0,
        }
    }

    /// 锚点：28×28 网格每个 2 份、14×14 每个 2 份、7×7 每个 6 份，顺序与 OpenCV Zoo 一致。
    fn anchors() -> Vec<[f32; 2]> {
        let mut out = Vec::with_capacity(DET_ANCHORS);
        for (n, rep) in [(28usize, 2usize), (14, 2), (7, 6)] {
            for i in 0..n {
                let y = (i as f32 + 0.5) / n as f32;
                for j in 0..n {
                    let x = (j as f32 + 0.5) / n as f32;
                    for _ in 0..rep {
                        out.push([x, y]);
                    }
                }
            }
        }
        out
    }

    /// `cv.resize(..., INTER_LINEAR)`：目标像素中心映射回源图，边界复制。
    fn resize_bilinear(img: &ImageF, nw: usize, nh: usize) -> ImageF {
        if nw == img.w && nh == img.h {
            return img.clone();
        }
        let mut out = ImageF::new(nw, nh);
        let sx_scale = img.w as f32 / nw as f32;
        let sy_scale = img.h as f32 / nh as f32;
        for y in 0..nh {
            let sy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, img.h as f32 - 1.0);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(img.h - 1);
            let fy = sy - y0 as f32;
            for x in 0..nw {
                let sx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, img.w as f32 - 1.0);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(img.w - 1);
                let fx = sx - x0 as f32;
                let a = img.get(y0 * img.w + x0);
                let b = img.get(y0 * img.w + x1);
                let c = img.get(y1 * img.w + x0);
                let d = img.get(y1 * img.w + x1);
                let mut px = [0f32; 3];
                for k in 0..3 {
                    let top = a[k] * (1.0 - fx) + b[k] * fx;
                    let bot = c[k] * (1.0 - fx) + d[k] * fx;
                    px[k] = top * (1.0 - fy) + bot * fy;
                }
                out.set(y * nw + x, px);
            }
        }
        out
    }

    /// `cv.resize(..., INTER_AREA)` 的等价实现（目的像素覆盖的源像素按重叠面积加权）。
    fn resize_area(img: &ImageF, nw: usize, nh: usize) -> ImageF {
        if nw == img.w && nh == img.h {
            return img.clone();
        }
        let tmp = area_axis(img, nw, true);
        area_axis(&tmp, nh, false)
    }

    fn area_axis(src: &ImageF, n_out: usize, horizontal: bool) -> ImageF {
        let (w, h) = if horizontal { (n_out, src.h) } else { (src.w, n_out) };
        let mut out = ImageF::new(w, h);
        let n_in = if horizontal { src.w } else { src.h };
        let scale = n_in as f32 / n_out as f32;
        let mut taps: Vec<(usize, f32)> = Vec::new();
        for i in 0..n_out {
            let s0 = i as f32 * scale;
            let s1 = s0 + scale;
            let k0 = s0.floor().max(0.0) as usize;
            let k1 = (s1.ceil() as usize).min(n_in);
            taps.clear();
            let mut sum = 0.0;
            for k in k0..k1 {
                let over = (s1.min(k as f32 + 1.0) - s0.max(k as f32)).max(0.0);
                if over > 0.0 {
                    taps.push((k, over));
                    sum += over;
                }
            }
            if sum > 0.0 {
                for t in taps.iter_mut() {
                    t.1 /= sum;
                }
            }
            if horizontal {
                for y in 0..src.h {
                    let mut acc = [0f32; 3];
                    for &(k, wt) in &taps {
                        let p = src.get(y * src.w + k);
                        acc[0] += wt * p[0];
                        acc[1] += wt * p[1];
                        acc[2] += wt * p[2];
                    }
                    out.set(y * n_out + i, acc);
                }
            } else {
                // 垂直方向逐列累加
                for x in 0..src.w {
                    let mut acc = [0f32; 3];
                    for &(k, wt) in &taps {
                        let p = src.get(k * src.w + x);
                        acc[0] += wt * p[0];
                        acc[1] += wt * p[1];
                        acc[2] += wt * p[2];
                    }
                    out.set(i * src.w + x, acc);
                }
            }
        }
        out
    }

    fn detect(img: &ImageF, detector: &Path) -> Result<Vec<Person>, String> {
        let (w, h) = (img.w, img.h);
        let ratio = (DET_IN as f32 / h as f32).min(DET_IN as f32 / w as f32);
        // numpy 的 astype(int32) 是截断
        let rw = ((w as f32 * ratio) as usize).clamp(1, DET_IN);
        let rh = ((h as f32 * ratio) as usize).clamp(1, DET_IN);
        // OpenCV 的检测预处理用的是 `cv.resize` 默认的 INTER_LINEAR（半像素中心），
        // 不是面积平均；模型是在这个带混叠的输入上标定的，必须照做。
        let small = resize_bilinear(img, rw, rh);
        let pad_w = DET_IN - rw;
        let pad_h = DET_IN - rh;
        let (left, top) = (pad_w / 2, pad_h / 2);
        let mut input = vec![0f32; 3 * DET_IN * DET_IN];
        for y in 0..DET_IN {
            for x in 0..DET_IN {
                let i = y * DET_IN + x;
                let v = if x >= left && x < left + rw && y >= top && y < top + rh {
                    let p = small.get((y - top) * rw + (x - left));
                    [(p[0] - 0.5) * 2.0, (p[1] - 0.5) * 2.0, (p[2] - 0.5) * 2.0]
                } else {
                    [0.0; 3]
                };
                for c in 0..3 {
                    input[c * DET_IN * DET_IN + i] = v[c];
                }
            }
        }
        let pad_bias = [
            (left as f32 / ratio) as i32 as f32,
            (top as f32 / ratio) as i32 as f32,
        ];
        let outs = onnx::run(detector, [1, 3, DET_IN as i64, DET_IN as i64], input)?;
        let scores = outs
            .iter()
            .find(|(_, _, d)| d.len() == 3 && d.last() == Some(&1))
            .map(|o| &o.1)
            .ok_or_else(|| format!("人物检测器没有分数输出：{:?}", outs.iter().map(|o| &o.2).collect::<Vec<_>>()))?;
        let reg = outs
            .iter()
            .find(|(_, _, d)| d.len() == 3 && d.last() == Some(&12))
            .map(|o| &o.1)
            .ok_or_else(|| format!("人物检测器没有回归输出：{:?}", outs.iter().map(|o| &o.2).collect::<Vec<_>>()))?;
        let n = scores.len().min(reg.len() / 12).min(DET_ANCHORS);
        if n == 0 {
            return Ok(Vec::new());
        }

        let anchors = anchors();
        let scale = w.max(h) as f32;
        let mut cands = Vec::new();
        for i in 0..n {
            let raw = scores[i].clamp(-100.0, 100.0);
            let score = 1.0 / (1.0 + (-raw).exp());
            if !(score >= DET_CONF) {
                continue;
            }
            let r = &reg[i * 12..i * 12 + 12];
            let a = anchors[i];
            let cx = r[0] / DET_IN as f32 + a[0];
            let cy = r[1] / DET_IN as f32 + a[1];
            let bw = r[2] / DET_IN as f32;
            let bh = r[3] / DET_IN as f32;
            let bbox = [
                (cx - bw * 0.5) * scale - pad_bias[0],
                (cy - bh * 0.5) * scale - pad_bias[1],
                (cx + bw * 0.5) * scale - pad_bias[0],
                (cy + bh * 0.5) * scale - pad_bias[1],
            ];
            let mut keypoints = [[0f32; 2]; 4];
            for (k, kp) in keypoints.iter_mut().enumerate() {
                kp[0] = (r[4 + k * 2] / DET_IN as f32 + a[0]) * scale - pad_bias[0];
                kp[1] = (r[5 + k * 2] / DET_IN as f32 + a[1]) * scale - pad_bias[1];
            }
            cands.push(Person { bbox, keypoints, score });
        }
        Ok(nms(cands, DET_NMS))
    }

    fn nms(mut cands: Vec<Person>, threshold: f32) -> Vec<Person> {
        cands.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut keep: Vec<Person> = Vec::new();
        for c in cands {
            if keep.iter().all(|k| iou(&c.bbox, &k.bbox) <= threshold) {
                keep.push(c);
            }
        }
        keep
    }

    fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
        let x1 = a[0].max(b[0]);
        let y1 = a[1].max(b[1]);
        let x2 = a[2].min(b[2]);
        let y2 = a[3].min(b[3]);
        let inter = (x2 - x1).max(0.0) * (y2 - y1).max(0.0);
        let area = |r: &[f32; 4]| (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0);
        let union = area(a) + area(b) - inter;
        if union > 0.0 {
            inter / union
        } else {
            0.0
        }
    }

    // ------------------------------------------------------------------ pose crop

    struct Crop {
        /// 256×256 的正立 RGB（0..1），NHWC 交错存放。
        rotated: ImageF,
        rot: [f32; 6],
        angle: f32,
        pad_bias: [f32; 2],
        width: f32,
        height: f32,
    }

    /// 以 mid-hip→full-body 为轴的正方形 ROI：裁剪、补黑、旋转、缩放到 256。
    fn pose_crop(img: &ImageF, person: &Person) -> Result<Crop, String> {
        let (w, h) = (img.w as f32, img.h as f32);
        let mid_hip = person.keypoints[0];
        let full_body = person.keypoints[1];
        let dist = ((mid_hip[0] - full_body[0]).powi(2) + (mid_hip[1] - full_body[1]).powi(2)).sqrt();
        if !dist.is_finite() || dist < 1.0 {
            return Err("人物 ROI 太小".to_string());
        }
        // numpy 的 np.array(..., np.int32)：向零截断（坐标都是正数 = floor）
        let b0 = [(mid_hip[0] - dist).trunc(), (mid_hip[1] - dist).trunc()];
        let b1 = [(mid_hip[0] + dist).trunc(), (mid_hip[1] + dist).trunc()];
        let center = [(b0[0] + b1[0]) * 0.5, (b0[1] + b1[1]) * 0.5];
        let half = [(b1[0] - b0[0]) * 0.5, (b1[1] - b0[1]) * 0.5];
        let full0 = [(center[0] - half[0]).trunc(), (center[1] - half[1]).trunc()];
        let full1 = [(center[0] + half[0]).trunc(), (center[1] + half[1]).trunc()];
        let (fx0, fy0) = (full0[0], full0[1]);
        let (fw, fh) = ((full1[0] - full0[0]).max(2.0), (full1[1] - full0[1]).max(2.0));

        let x0 = fx0.clamp(0.0, w - 1.0);
        let y0 = fy0.clamp(0.0, h - 1.0);
        let x1 = full1[0].clamp(x0 + 1.0, w);
        let y1 = full1[1].clamp(y0 + 1.0, h);
        let left = (x0 - fx0).max(0.0);
        let top = (y0 - fy0).max(0.0);
        let right = (fx0 + fw - x1).max(0.0);
        let bottom = (fy0 + fh - y1).max(0.0);
        let pad_bias = [fx0, fy0];

        let cw = x1 as usize - x0 as usize;
        let ch = y1 as usize - y0 as usize;
        if cw < 4 || ch < 4 {
            return Err("人物 ROI 落在画面外".to_string());
        }
        let src = img.crop(x0 as usize, y0 as usize, cw, ch);
        let ow = (left + cw as f32 + right).round() as usize;
        let oh = (top + ch as f32 + bottom).round() as usize;
        let mut padded = ImageF::new(ow.max(4), oh.max(4));
        let ox = left.round() as usize;
        let oy = top.round() as usize;
        for y in 0..ch {
            for x in 0..cw {
                let dx = ox + x;
                let dy = oy + y;
                if dx < padded.w && dy < padded.h {
                    padded.set(dy * padded.w + dx, src.get(y * cw + x));
                }
            }
        }

        // 摆正：mid-hip → full-body 的方向作为竖直方向
        let mh = [mid_hip[0] - pad_bias[0], mid_hip[1] - pad_bias[1]];
        let fb = [full_body[0] - pad_bias[0], full_body[1] - pad_bias[1]];
        let mut radians = std::f32::consts::FRAC_PI_2 - (-(fb[1] - mh[1])).atan2(fb[0] - mh[0]);
        radians -= 2.0 * std::f32::consts::PI * ((radians + std::f32::consts::PI) / (2.0 * std::f32::consts::PI)).floor();
        let angle = radians.to_degrees();
        let rot = rotation_matrix_2d(mh, angle);
        // cv.warpAffine 的 M 是「源 → 目标」，采样时要用逆矩阵（目标 → 源）
        let rotated_src = warp_affine(&padded, invert_affine(rot));
        // Python 用 `cv.resize(..., INTER_AREA)`：下采样是按面积的块平均
        let rotated = resize_area(&rotated_src, POSE_IN, POSE_IN);
        Ok(Crop {
            rotated,
            rot,
            angle,
            pad_bias,
            width: padded.w as f32,
            height: padded.h as f32,
        })
    }

    fn invert_affine(m: [f32; 6]) -> [f32; 6] {
        let det = m[0] * m[4] - m[1] * m[3];
        if det.abs() < 1e-8 {
            return [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        }
        [
            m[4] / det,
            -m[1] / det,
            (m[1] * m[5] - m[2] * m[4]) / det,
            -m[3] / det,
            m[0] / det,
            (m[2] * m[3] - m[0] * m[5]) / det,
        ]
    }

    /// `cv.getRotationMatrix2D(center, angle_deg, 1.0)`。
    fn rotation_matrix_2d(center: [f32; 2], angle_deg: f32) -> [f32; 6] {
        let a = angle_deg.to_radians();
        let (cos, sin) = (a.cos(), a.sin());
        [
            cos,
            sin,
            (1.0 - cos) * center[0] - sin * center[1],
            -sin,
            cos,
            sin * center[0] + (1.0 - cos) * center[1],
        ]
    }

    /// 与 `cv.warpAffine(img, m, (w, h))`（INTER_LINEAR + 常数 0 边界）一致。
    fn warp_affine(src: &ImageF, m: [f32; 6]) -> ImageF {
        let (w, h) = (src.w, src.h);
        let mut out = ImageF::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let sx = m[0] * x as f32 + m[1] * y as f32 + m[2];
                let sy = m[3] * x as f32 + m[4] * y as f32 + m[5];
                out.set(y * w + x, bilinear_zero(src, sx, sy));
            }
        }
        out
    }

    /// 双线性采样；落在图外按 0 处理（`BORDER_CONSTANT`）。
    fn bilinear_zero(img: &ImageF, x: f32, y: f32) -> [f32; 3] {
        if !x.is_finite() || !y.is_finite() || x <= -1.0 || y <= -1.0 || x >= img.w as f32 || y >= img.h as f32 {
            return [0.0; 3];
        }
        let x0 = x.floor();
        let y0 = y.floor();
        let fx = x - x0;
        let fy = y - y0;
        let sample = |ix: i32, iy: i32| -> [f32; 3] {
            if ix < 0 || iy < 0 || ix >= img.w as i32 || iy >= img.h as i32 {
                [0.0; 3]
            } else {
                img.get(iy as usize * img.w + ix as usize)
            }
        };
        let (ix, iy) = (x0 as i32, y0 as i32);
        let p00 = sample(ix, iy);
        let p10 = sample(ix + 1, iy);
        let p01 = sample(ix, iy + 1);
        let p11 = sample(ix + 1, iy + 1);
        let mut out = [0f32; 3];
        for c in 0..3 {
            let a = p00[c] * (1.0 - fx) + p10[c] * fx;
            let b = p01[c] * (1.0 - fx) + p11[c] * fx;
            out[c] = a * (1.0 - fy) + b * fy;
        }
        out
    }

    // ------------------------------------------------------------------ uncrop

    fn pose_uncrop(lm195: &[f32], crop: &Crop) -> Vec<[f32; 3]> {
        let sf_x = crop.width / POSE_IN as f32;
        let sf_y = crop.height / POSE_IN as f32;
        let sf_max = sf_x.max(sf_y);
        let cos = crop.angle.to_radians().cos();
        let sin = crop.angle.to_radians().sin();
        // 与 Python 一样：先按正立后的坐标旋转，再把裁剪中心映射回原图
        let rot = crop.rot;
        let rc = [[rot[0], rot[3]], [rot[1], rot[4]]];
        let tc = [rot[2], rot[5]];
        let inv_t = [
            -(rc[0][0] * tc[0] + rc[0][1] * tc[1]),
            -(rc[1][0] * tc[0] + rc[1][1] * tc[1]),
        ];
        let center = [crop.width * 0.5, crop.height * 0.5, 1.0];
        let oc = [
            center[0] * rc[0][0] + center[1] * rc[0][1] + center[2] * inv_t[0],
            center[0] * rc[1][0] + center[1] * rc[1][1] + center[2] * inv_t[1],
        ];
        let n = (lm195.len() / 5).min(39); // 前 33 个是真点，后 6 个辅助点丢弃
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let vx = (lm195[i * 5] - POSE_IN as f32 * 0.5) * sf_x;
            let vy = (lm195[i * 5 + 1] - POSE_IN as f32 * 0.5) * sf_y;
            let vz = lm195[i * 5 + 2] * sf_max;
            // np.dot([vx, vy], [[cos, sin], [-sin, cos]])
            let rx = vx * cos - vy * sin;
            let ry = vx * sin + vy * cos;
            out.push([rx + oc[0] + crop.pad_bias[0], ry + oc[1] + crop.pad_bias[1], vz]);
        }
        out
    }
}

#[cfg(feature = "ort")]
pub use imp::{default_models, landmarks, POINTS};

#[cfg(all(test, feature = "ort"))]
mod tests {
    use std::path::{Path, PathBuf};

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn full_body_photo_gets_33_landmarks_with_legs_in_order() {
        let root = repo_root();
        let model = root.join("tmp/models/pose.onnx");
        let det = root.join("tmp/models/person_det_mediapipe.onnx");
        let photo = std::fs::read_dir(root.join("tmp/corpus"))
            .ok()
            .and_then(|dir| {
                dir.flatten()
                    .map(|e| e.path())
                    .find(|p| p.file_name().and_then(|n| n.to_str()).map(|n| n.starts_with("f1b16498")).unwrap_or(false))
            });
        let Some(photo) = photo else {
            eprintln!("跳过：找不到 f1b16498 全身样张");
            return;
        };
        if !model.is_file() || !det.is_file() {
            eprintln!("跳过：缺 tmp/models/pose.onnx 或 person_det_mediapipe.onnx");
            return;
        }
        if crate::face::runtime_path().is_none() {
            eprintln!("跳过：找不到 onnxruntime.dll");
            return;
        }
        let src = crate::io::load(&photo).expect("读样张");
        let lm = super::landmarks(&src.img, &model, &det).expect("姿态推理");
        assert_eq!(lm.len(), super::POINTS, "应返回 33 个点");
        // 图像坐标 y 向下：髋(23/24) 在膝(25/26) 之上，膝在踝(27/28) 之上
        assert!(lm[23][1] < lm[25][1], "左髋应在左膝之上：{:?} vs {:?}", lm[23], lm[25]);
        assert!(lm[24][1] < lm[26][1], "右髋应在右膝之上：{:?} vs {:?}", lm[24], lm[26]);
        assert!(lm[25][1] < lm[27][1], "左膝应在左踝之上：{:?} vs {:?}", lm[25], lm[27]);
        assert!(lm[26][1] < lm[28][1], "右膝应在右踝之上：{:?} vs {:?}", lm[26], lm[28]);
        // z 已按长边归一化，量级应与抓包一致（±1 附近，而不是 ±1000）
        assert!(lm.iter().all(|p| p[2].abs() < 3.0), "z 没有归一化：{:?}", lm.iter().map(|p| p[2]).collect::<Vec<_>>());
        assert!(lm.iter().all(|p| p[0].is_finite() && p[1].is_finite() && p[2].is_finite()));
    }
}

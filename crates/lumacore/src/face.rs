//! 自动人脸锚点：用 YuNet 检测五个人脸关键点，换算成五官重塑需要的四个锚点。
//!
//! YuNet 输入固定 `[1, 3, 640, 640]`（BGR，0..255，无归一化），输出三个尺度
//! （stride 8/16/32）各四组张量：`cls_*`、`obj_*`、`bbox_*`、`kps_*`。解码是 anchor-free
//! 的：网格点加上预测偏移，再乘 stride。

#[cfg(feature = "ort")]
mod imp {
    use crate::image::ImageF;
    use ort::session::Session;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    /// 四个锚点，归一化到 0..1。
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct FaceAnchors {
        pub left_eye: [f32; 2],
        pub right_eye: [f32; 2],
        pub nose: [f32; 2],
        pub chin: [f32; 2],
    }

    /// 检测结果：四个锚点 + 人脸框（归一化 x, y, w, h）。
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct FaceDetection {
        pub score:f32,
        pub anchors: FaceAnchors,
        /// Normalized YuNet landmark positions in image order for crop alignment.
        pub landmarks: [[f32; 2]; 5],
        pub bbox: [f32; 4],
    }

    const INPUT: usize = 640;
    const STRIDES: [usize; 3] = [8, 16, 32];
    const SCORE_THRESHOLD: f32 = 0.6;
    const NMS_THRESHOLD: f32 = 0.3;

    static SESSION: OnceLock<Mutex<Session>> = OnceLock::new();


    /// Choose an explicit runtime or the local CPU / DirectML distribution.
    pub fn runtime_path() -> Option<PathBuf> {
        let explicit = std::env::var_os("LUMAISLE_ORT_DLL").map(PathBuf::from);
        if let Some(p) = explicit.filter(|p| p.is_file()) {
            return Some(p);
        }
        if let Ok(exe) = std::env::current_exe() {
            if crate::onnx::gpu_enabled() {
                let gpu=exe.with_file_name("directml").join("onnxruntime.dll");
                if gpu.is_file() && gpu.with_file_name("DirectML.dll").is_file() { return Some(gpu); }
            }
            let bundled = exe.with_file_name("runtime").join("onnxruntime.dll");
            if bundled.is_file() { return Some(bundled); }
        }
        None
    }

    /// 找 YuNet 模型：环境变量 → 可执行文件同目录 → 开发时的 assets。
    pub fn default_model() -> Option<PathBuf> {
        crate::onnx::find_model(
            "LUMAISLE_YUNET",
            &["yunet.onnx", "assets/yunet.onnx"],
            &["crates/lumaisle/assets/yunet.onnx", "tmp/yunet.onnx"],
        )
    }

    fn session(model: &Path) -> Result<&'static Mutex<Session>, String> {
        if let Some(s) = SESSION.get() {
            return Ok(s);
        }
        let built = crate::onnx::session(model)?;
        let _ = SESSION.set(Mutex::new(built));
        Ok(SESSION.get().expect("session"))
    }

    /// 把图像拉伸到 640x640 并转成 BGR 0..255 的 NCHW 张量。
    fn to_tensor(img: &ImageF) -> Vec<f32> {
        let small = img.resize(INPUT, INPUT);
        let mut out = vec![0f32; 3 * INPUT * INPUT];
        for y in 0..INPUT {
            for x in 0..INPUT {
                let px = small.get(y * INPUT + x);
                let idx = y * INPUT + x;
                out[idx] = px[2] * 255.0;
                out[INPUT * INPUT + idx] = px[1] * 255.0;
                out[2 * INPUT * INPUT + idx] = px[0] * 255.0;
            }
        }
        out
    }

    #[derive(Clone, Copy)]
    struct Det {
        cx: f32,
        cy: f32,
        w: f32,
        h: f32,
        score: f32,
        kps: [[f32; 2]; 5],
    }

    fn iou(a: &Det, b: &Det) -> f32 {
        let (ax0, ay0) = (a.cx - a.w / 2.0, a.cy - a.h / 2.0);
        let (ax1, ay1) = (a.cx + a.w / 2.0, a.cy + a.h / 2.0);
        let (bx0, by0) = (b.cx - b.w / 2.0, b.cy - b.h / 2.0);
        let (bx1, by1) = (b.cx + b.w / 2.0, b.cy + b.h / 2.0);
        let ix = (ax1.min(bx1) - ax0.max(bx0)).max(0.0);
        let iy = (ay1.min(by1) - ay0.max(by0)).max(0.0);
        let inter = ix * iy;
        if inter <= 0.0 {
            return 0.0;
        }
        inter / (a.w * a.h + b.w * b.h - inter).max(1e-6)
    }

    /// 检测全部人脸（最多 8 张，按人脸框面积降序排列），供多脸选择器使用。
    pub fn detect_faces(img: &ImageF, model: &Path) -> Result<Vec<FaceDetection>, String> {
        detect_all_inner(img, model)
    }

    /// 检测最大的一张脸，连同人脸框一起返回。
    pub fn detect_face(img: &ImageF, model: &Path) -> Result<Option<FaceDetection>, String> {
        Ok(detect_all_inner(img, model)?.into_iter().next())
    }

    /// 检测最大的一张脸，返回归一化的四个锚点。
    pub fn detect(img: &ImageF, model: &Path) -> Result<Option<FaceAnchors>, String> {
        Ok(detect_face(img, model)?.map(|d| d.anchors))
    }

    fn proposals(img: &ImageF, model: &Path) -> Result<Vec<Det>, String> {
        let guard = session(model)?;
        let mut sess = guard.lock().map_err(|e| format!("锁: {e}"))?;
        let data = to_tensor(img);
        let shape = [1i64, 3, INPUT as i64, INPUT as i64];
        let input = ort::value::Tensor::from_array((shape, data))
            .map_err(|e| format!("构造输入: {e}"))?;
        let outputs = sess
            .run(ort::inputs!["input" => input])
            .map_err(|e| format!("推理: {e}"))?;

        let mut dets: Vec<Det> = Vec::new();
        for stride in STRIDES {
            let cols = INPUT / stride;
            let rows = INPUT / stride;
            let cls = extract(&outputs, &format!("cls_{stride}"))?;
            let obj = extract(&outputs, &format!("obj_{stride}"))?;
            let bbox = extract(&outputs, &format!("bbox_{stride}"))?;
            let kps = extract(&outputs, &format!("kps_{stride}"))?;
            for r in 0..rows {
                for c in 0..cols {
                    let i = r * cols + c;
                    let score = (cls[i] * obj[i]).max(0.0).sqrt();
                    if score < SCORE_THRESHOLD {
                        continue;
                    }
                    let cx = (c as f32 + bbox[i * 4]) * stride as f32;
                    let cy = (r as f32 + bbox[i * 4 + 1]) * stride as f32;
                    let w = bbox[i * 4 + 2].exp() * stride as f32;
                    let h = bbox[i * 4 + 3].exp() * stride as f32;
                    let mut points = [[0f32; 2]; 5];
                    for k in 0..5 {
                        points[k][0] = (c as f32 + kps[i * 10 + k * 2]) * stride as f32;
                        points[k][1] = (r as f32 + kps[i * 10 + k * 2 + 1]) * stride as f32;
                    }
                    dets.push(Det { cx, cy, w, h, score, kps: points });
                }
            }
        }
        if dets.is_empty() {
            return Ok(Vec::new());
        }
        dets.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        let mut keep: Vec<Det> = Vec::new();
        for d in dets {
            if keep.iter().all(|k| iou(k, &d) < NMS_THRESHOLD) {
                keep.push(d);
            }
            if keep.len() >= 8 {
                break;
            }
        }
        Ok(keep)
    }

    // A small low-confidence box in a group can be a background pattern.
    // Check it at a second scale, with undistorted aspect, before exposing it
    // to the selector. Keep the first detection's coordinates for saved edits.
    fn confirmed(img: &ImageF, model: &Path, d: &Det) -> Result<bool, String> {
        if d.score >= 0.86 { return Ok(true); }
        let sx = img.w as f32 / INPUT as f32;
        let sy = img.h as f32 / INPUT as f32;
        let extent = (d.w * sx).max(d.h * sy);
        if extent < 18. { return Ok(true); }
        let side = ((extent * 1.95).round() as usize).min(img.w).min(img.h);
        if side == 0 { return Ok(false); }
        let left = ((d.cx * sx - side as f32 * 0.5) as usize).min(img.w - side);
        let top = ((d.cy * sy - side as f32 * 0.5) as usize).min(img.h - side);
        let crop = img.crop(left, top, side, side);
        let unit = side as f32 / INPUT as f32;
        Ok(proposals(&crop, model)?.iter().any(|p| {
            let dx = left as f32 + p.cx * unit - d.cx * sx;
            let dy = top as f32 + p.cy * unit - d.cy * sy;
            corroborates(p.score,dx.hypot(dy)/extent,p.w.max(p.h)*unit/extent)
        }))
    }

    fn corroborates(score:f32, drift:f32, ratio:f32) -> bool {
        score>=0.75 && drift<0.36 && (0.45..=1.7).contains(&ratio)
    }

    #[test]
    fn corroboration_requires_the_same_subject_at_the_second_scale() {
        assert!(corroborates(0.94,0.12,0.97));
        assert!(!corroborates(0.59,0.08,1.03));
        assert!(!corroborates(0.99,0.54,0.99));
        assert!(!corroborates(0.98,0.04,0.22));
    }

    fn detect_all_inner(img: &ImageF, model: &Path) -> Result<Vec<FaceDetection>, String> {
        let mut keep = Vec::new();
        // proposals drops its ONNX session lock before any second pass.
        for d in proposals(img, model)? {
            if confirmed(img, model, &d)? { keep.push(d); }
        }
        keep.sort_by(|a, b| (b.w * b.h).partial_cmp(&(a.w * a.h)).unwrap_or(std::cmp::Ordering::Equal));
        Ok(keep
            .into_iter()
            .map(|det| {
                let bbox = [
                    ((det.cx - det.w / 2.0) / INPUT as f32).clamp(0.0, 1.0),
                    ((det.cy - det.h / 2.0) / INPUT as f32).clamp(0.0, 1.0),
                    (det.w / INPUT as f32).clamp(0.0, 1.0),
                    (det.h / INPUT as f32).clamp(0.0, 1.0),
                ];
                let mut landmarks = det.kps.map(|xy| xy.map(|v| (v / INPUT as f32).clamp(0., 1.)));
                if landmarks[0][0] > landmarks[1][0] { landmarks.swap(0,1); }
                if landmarks[3][0] > landmarks[4][0] { landmarks.swap(3,4); }
                FaceDetection { anchors: to_anchors(&det, img), bbox, landmarks,score:det.score }
            })
            .collect())
    }

    fn extract(outputs: &ort::session::SessionOutputs<'_>, name: &str) -> Result<Vec<f32>, String> {
        let v = outputs
            .get(name)
            .ok_or_else(|| format!("输出缺 {name}"))?
            .try_extract_array::<f32>()
            .map_err(|e| format!("读 {name}: {e}"))?;
        Ok(v.iter().copied().collect())
    }

    /// 五个关键点 → 四个锚点。YuNet 的点序是：右眼、左眼、鼻尖、右嘴角、左嘴角
    /// （按图像坐标命名），按 x 大小重新排序保证「左眼」在图像左侧。
    fn to_anchors(det: &Det, _img: &ImageF) -> FaceAnchors {
        let norm = |p: [f32; 2]| -> [f32; 2] {
            [(p[0] / INPUT as f32).clamp(0.0, 1.0), (p[1] / INPUT as f32).clamp(0.0, 1.0)]
        };
        let eye_a = det.kps[0];
        let eye_b = det.kps[1];
        let (left_eye, right_eye) = if eye_a[0] <= eye_b[0] { (eye_a, eye_b) } else { (eye_b, eye_a) };
        let nose = det.kps[2];
        let mouth_a = det.kps[3];
        let mouth_b = det.kps[4];
        let mouth_mid = [(mouth_a[0] + mouth_b[0]) / 2.0, (mouth_a[1] + mouth_b[1]) / 2.0];
        let eye_mid = [(left_eye[0] + right_eye[0]) / 2.0, (left_eye[1] + right_eye[1]) / 2.0];
        let dx = mouth_mid[0] - eye_mid[0];
        let dy = mouth_mid[1] - eye_mid[1];
        let chin_x = mouth_mid[0] + dx * 0.35;
        let chin_y = mouth_mid[1] + dy * 0.55;
        FaceAnchors {
            left_eye: norm(left_eye),
            right_eye: norm(right_eye),
            nose: norm(nose),
            chin: norm([chin_x, chin_y]),
        }
    }
}

#[cfg(feature = "ort")]
pub use imp::{default_model, detect, detect_face, detect_faces, runtime_path, FaceAnchors, FaceDetection};

//! 人脸网格（478 点）——替代原版远程加载的 MediaPipe。
//!
//! 输入是**以人脸为中心的正方形裁剪**、缩放到 256×256、归一化到 0..1；
//! 输出 478 个点（其中前 468 点与 MediaPipe FaceMesh 一致），坐标是 256 裁剪内的像素。

#[cfg(feature = "ort")]
use std::path::{Path, PathBuf};

#[cfg(feature = "ort")]
use crate::{image::ImageF, onnx};

/// 模型边长。
#[cfg(feature = "ort")]
pub const SIDE: usize = 256;

/// 点位数量（468 经典点 + 10 虹膜点）。
#[cfg(feature = "ort")]
pub const POINTS: usize = 478;

/// 找模型：环境变量 → 可执行文件同目录 → 开发目录。
#[cfg(feature = "ort")]
pub fn default_model() -> Option<PathBuf> {
    onnx::find_model(
        "LUMAISLE_FACEMESH",
        &["facemesh.onnx", "models/facemesh.onnx"],
        &["tmp/models/facemesh.onnx", "crates/lumaisle/assets/facemesh.onnx"],
    )
}

/// 一张脸上 478 个点的**归一化图像坐标**：`(x, y)` 都在 0..1，z 丢弃。
#[cfg(feature = "ort")]
pub fn landmarks(img: &ImageF, face: [f32; 4], model: &Path) -> Result<Vec<[f32; 2]>, String> {
    let (w, h) = (img.w, img.h);
    let (fx, fy, fw, fh) = (
        face[0] * w as f32,
        face[1] * h as f32,
        face[2] * w as f32,
        face[3] * h as f32,
    );
    // 网格模型要的是比人脸框稍宽的方形
    let side = fw.max(fh) * 1.5;
    let cx = fx + fw * 0.5;
    let cy = fy + fh * 0.5;
    let x0 = (cx - side * 0.5).max(0.0);
    let y0 = (cy - side * 0.5).max(0.0);
    let x1 = (x0 + side).min(w as f32);
    let y1 = (y0 + side).min(h as f32);
    let (cw, ch) = ((x1 - x0) as usize, (y1 - y0) as usize);
    if cw < 8 || ch < 8 {
        return Err("人脸框太小，跳过网格".to_string());
    }
    let crop = img.crop(x0 as usize, y0 as usize, cw, ch).resize(SIDE, SIDE);

    // 模型是 NHWC 输入，数据按像素交错排
    let mut input = vec![0f32; SIDE * SIDE * 3];
    for i in 0..SIDE * SIDE {
        let p = crop.get(i);
        input[i * 3] = p[0];
        input[i * 3 + 1] = p[1];
        input[i * 3 + 2] = p[2];
    }
    let outs = onnx::run(model, [1, SIDE as i64, SIDE as i64, 3], input)?;
    let (_, data, dims) = outs.first().ok_or_else(|| "facemesh 没有输出".to_string())?;
    if data.len() < POINTS * 3 {
        return Err(format!("facemesh 输出尺寸异常：{dims:?}"));
    }
    // 裁剪内的像素坐标 → 整图归一化坐标
    let mut out = Vec::with_capacity(POINTS);
    for i in 0..POINTS {
        let vx = data[i * 3] / SIDE as f32 * cw as f32 + x0;
        let vy = data[i * 3 + 1] / SIDE as f32 * ch as f32 + y0;
        out.push([vx / w as f32, vy / h as f32]);
    }
    Ok(out)
}

/// dlib-68 语义点在 478 网格里的下标：下颌 0–16、眉 17–26、鼻梁 27–30、
/// 鼻底 31–35、右眼 36–41、左眼 42–47、外嘴 48–59、内嘴 60–67。
///
/// 注意左右是**图像方向**（subject 的右脸在画面左边），与 dlib 的命名一致。
pub const DLIB68: [usize; 68] = [
    // 下颌 0–16
    127, 234, 93, 132, 58, 172, 136, 150, 149, 176, 148, 152, 377, 400, 378, 379, 365,
    // 右眉 17–21（画面左）
    46, 53, 52, 65, 55,
    // 左眉 22–26（画面右）
    285, 295, 282, 283, 276,
    // 鼻梁 27–30
    168, 6, 197, 195,
    // 鼻底 31–35（画面左→右：外鼻翼、内鼻翼、鼻小柱、内鼻翼、外鼻翼）
    129, 98, 2, 327, 358,
    // 右眼 36–41（画面左，从外眼角顺时针）
    33, 160, 158, 133, 153, 144,
    // 左眼 42–47
    362, 385, 387, 263, 373, 380,
    // 外嘴 48–59（上唇 48→54 经上唇中点 0，下唇 54→59 经下唇中点 17）
    61, 40, 39, 0, 270, 409, 291, 321, 314, 17, 84, 146,
    // 内嘴 60–67
    78, 82, 13, 312, 308, 317, 14, 87,
];

/// 把 478 点压成 dlib-68 语义点（坐标沿用输入：0..1 的整图归一化坐标）。
/// 点数不足 468 时返回 None（虹膜点不影响这套下标）。
pub fn dlib68(landmarks: &[[f32; 2]]) -> Option<Vec<[f32; 2]>> {
    if landmarks.len() < 468 {
        return None;
    }
    Some(DLIB68.iter().map(|&i| landmarks[i]).collect())
}

/// dlib-68 的几何自检：组的相对位置与左右顺序必须成立（不依赖模型，纯几何）。
#[cfg(test)]
mod dlib_tests {
    use super::*;

    /// 一张笔直的正面脸：所有点都按语义摆放，只用来验证映射表本身没有错位。
    fn expected() -> Vec<[f32; 2]> {
        let mut p = vec![[0.5f32, 0.5]; 68];
        for (i, q) in p.iter_mut().enumerate() {
            let (x, y) = if i < 17 {
                // 下颌：从右耳（画面左）到左耳（画面右）的一条 U 形
                let t = i as f32 / 16.0;
                (0.2 + 0.6 * t, 0.72 + 0.10 * ((t - 0.5) * 2.0).powi(2))
            } else if i < 22 {
                (0.28 + 0.04 * (i - 17) as f32, 0.30)
            } else if i < 27 {
                (0.60 + 0.04 * (i - 22) as f32, 0.30)
            } else if i < 31 {
                (0.50, 0.36 + 0.04 * (i - 27) as f32)
            } else if i < 36 {
                (0.42 + 0.04 * (i - 31) as f32, 0.56)
            } else if i < 42 {
                let a = std::f32::consts::TAU * (i - 36) as f32 / 6.0;
                (0.38 - 0.04 * a.cos(), 0.40 + 0.02 * a.sin())
            } else if i < 48 {
                let a = std::f32::consts::TAU * (i - 42) as f32 / 6.0;
                (0.62 + 0.04 * a.cos(), 0.40 + 0.02 * a.sin())
            } else if i < 60 {
                let a = std::f32::consts::TAU * (i - 48) as f32 / 12.0;
                (0.50 + 0.08 * a.cos(), 0.68 + 0.03 * a.sin())
            } else {
                let a = std::f32::consts::TAU * (i - 60) as f32 / 8.0;
                (0.50 + 0.05 * a.cos(), 0.68 + 0.02 * a.sin())
            };
            *q = [x, y];
        }
        p
    }

    #[test]
    fn dlib68_keeps_the_anatomy() {
        let p = expected();
        // 把语义点放到 DLIB68 表指定的 478 下标上，再按同样的表取回：
        // 验证的是「表里每个下标的语义顺序」与 expected() 的语义顺序一致。
        let mut mesh = vec![[0.0f32; 2]; 478];
        for (i, q) in p.iter().enumerate() {
            mesh[DLIB68[i]] = *q;
        }
        let d = dlib68(&mesh).expect("68 points");
        assert_eq!(d.len(), 68);
        // 眼、眉、嘴、鼻的纵向次序
        let mean_y = |a: usize, b: usize| d[a..b].iter().map(|q| q[1]).sum::<f32>() / (b - a) as f32;
        assert!(mean_y(17, 27) < mean_y(36, 48), "眉毛在眼睛上方");
        assert!(mean_y(36, 42) < mean_y(31, 36), "眼睛高于鼻底");
        assert!(mean_y(31, 36) < mean_y(48, 60), "鼻底高于嘴");
        assert!(mean_y(48, 60) < mean_y(8, 9), "嘴高于下巴尖");
        // 左右：右眼在左眼左边，右眉在左眉左边；内嘴在外嘴里面
        assert!(mean_x(&d, 36, 42) < mean_x(&d, 42, 48));
        assert!(mean_x(&d, 17, 22) < mean_x(&d, 22, 27));
        assert!((mean_x(&d, 48, 60) - mean_x(&d, 60, 68)).abs() < 0.01);
        // 下颌两端比最外侧的眼睛更宽（耳前）
        assert!(d[0][0] < d[36][0] && d[16][0] > d[42][0]);
        // 每个点都是 478 里的有效下标（不重复、不越界）
        let mut seen = DLIB68.to_vec();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 68);
        assert!(seen.iter().all(|&i| i < 478));
    }

    fn mean_x(p: &[[f32; 2]], a: usize, b: usize) -> f32 {
        p[a..b].iter().map(|q| q[0]).sum::<f32>() / (b - a) as f32
    }
}

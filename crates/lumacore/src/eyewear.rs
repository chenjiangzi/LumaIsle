//! Eyeglass protection from a face-centred crop. The upstream TinySegNet
//! predicts the entire pair of glasses, including transparent lenses.
//! One-sided responses on hair, brows, signs or reflections are insufficient.
use crate::{color::smoothstep, image::ImageF, liquify::sample, onnx};

const SIDE: usize = 256;
const N: usize = SIDE * SIDE;

fn model() -> Option<std::path::PathBuf> {
    onnx::find_model("LUMAISLE_EYEWEAR", &["models/glasses_full.onnx"], &[])
}

pub fn available() -> bool {
    model().is_some()
}

#[derive(Default)]
pub(crate) struct Guard {
    left: f32,
    top: f32,
    scale: f32,
    alpha: Vec<u8>,
}

/// Scores are logits. Require a high-confidence lens on each side of the
/// face and at least one very strong response in the shared eye band.
fn both_lenses(scores: &[f32]) -> bool {
    let mut support = [0usize; 2];
    let mut peak = 0f32;
    for y in 56..166 {
        for x in 39..217 {
            let value = scores[y * SIDE + x];
            if value > 4.0 {
                support[usize::from(x >= SIDE / 2)] += 1;
                peak = peak.max(value);
            }
        }
    }
    support.into_iter().all(|n| n >= 140) && peak >= 7.5
}

impl Guard {
    pub(crate) fn detect(img: &ImageF, [x, y, w, h]: [f32; 4]) -> Result<Self, String> {
        let Some(path) = model() else {
            return Err("请安装 glasses_full.onnx 或关闭眼镜保护".into());
        };
        let width = img.w as f32;
        let height = img.h as f32;
        let extent = ((w * width).max(h * height) * 1.4)
            .min(width.min(height))
            .floor();
        if extent < 48. || ![x, y, w, h, extent].iter().all(|p| p.is_finite()) {
            return Ok(Self::default());
        }
        let left = ((x + 0.5 * w) * width - extent * 0.5)
            .clamp(0., width - extent)
            .floor();
        let top = ((y + 0.44 * h) * height - extent * 0.5)
            .clamp(0., height - extent)
            .floor();
        // A bounded box sample avoids duplicating a high-resolution head crop.
        let step = extent / SIDE as f32;
        let count = step.ceil().clamp(1., 4.) as usize;
        let gap = step / count as f32;
        let mut patch = ImageF::new(SIDE, SIDE);
        for k in 0..N {
            let u = left + (k % SIDE) as f32 * step - 0.5;
            let v = top + (k / SIDE) as f32 * step - 0.5;
            let mut pixel = [0.; 3];
            for t in 0..count {
                for s in 0..count {
                    let rgb = sample(img, u + (s as f32 + 0.5) * gap, v + (t as f32 + 0.5) * gap);
                    for c in 0..3 {
                        pixel[c] += rgb[c];
                    }
                }
            }
            patch.set(k, pixel.map(|x| x / (count * count) as f32));
        }
        let input = onnx::to_nchw(
            &patch,
            SIDE,
            SIDE,
            [123.675, 116.28, 103.53],
            [58.395, 57.12, 57.375],
        );
        let mut result = onnx::run(&path, [1, 3, 256, 256], input)?;
        let (_, scores, _) = result.pop().ok_or("眼镜分割缺少输出")?;
        if scores.len() != N || !scores.iter().all(|v| v.is_finite()) {
            return Err("眼镜分割输出无效".into());
        }
        if !both_lenses(&scores) {
            return Ok(Self::default());
        }
        // Dilate one cell to cover fine rims, keeping the rest of the face clear.
        let mut alpha = vec![0; N];
        for y in 37..187 {
            let band = smoothstep(37., 56., y as f32) * (1. - smoothstep(166., 187., y as f32));
            for x in 1..SIDE - 1 {
                let i = y * SIDE + x;
                let value = [i - SIDE, i - 1, i, i + 1, i + SIDE]
                    .into_iter()
                    .map(|k| scores[k])
                    .fold(-8f32, f32::max);
                alpha[i] = (255. * band * smoothstep(-1.4, 0.6, value)).round() as u8;
            }
        }
        Ok(Self {
            left,
            top,
            scale: 1. / step,
            alpha,
        })
    }

    #[inline]
    pub(crate) fn visibility(&self, x: usize, y: usize) -> f32 {
        if self.alpha.is_empty() {
            return 1.;
        }
        let u = (x as f32 + 0.5 - self.left) * self.scale - 0.5;
        let v = (y as f32 + 0.5 - self.top) * self.scale - 0.5;
        if !(0.0..255.).contains(&u) || !(0.0..255.).contains(&v) {
            return 1.;
        }
        let i = v as usize * SIDE + u as usize;
        let row = |j: usize| {
            self.alpha[j] as f32 * (1. - u.fract()) + self.alpha[j + 1] as f32 * u.fract()
        };
        (1. - (row(i) * (1. - v.fract()) + row(i + SIDE) * v.fract()) / 255.).clamp(0., 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eyebrows_and_bright_background_dont_count_as_two_lenses() {
        let mut s = vec![-8.; N];
        s[..40 * SIDE].fill(20.);
        for y in 80..105 {
            s[y * SIDE + 60..y * SIDE + 84].fill(9.);
        }
        assert!(!both_lenses(&s));
        for y in 80..105 {
            s[y * SIDE + 163..y * SIDE + 187].fill(6.);
        }
        assert!(both_lenses(&s));
        for v in &mut s {
            *v = v.min(7.);
        }
        assert!(!both_lenses(&s));
    }

    #[test]
    fn protected_pixels_stay_aligned_with_source_on_zoom() {
        let mut g = Guard {
            left: 20.,
            top: 80.,
            scale: 0.5,
            alpha: vec![0; N],
        };
        for y in 64..96 {
            g.alpha[y * SIDE + 57..y * SIDE + 89].fill(255);
        }
        assert_eq!(g.visibility(160, 230), 0.);
        assert_eq!(g.visibility(16, 100), 1.);
        assert_eq!(g.visibility(160, 600), 1.);
        assert_eq!(Guard::default().visibility(10, 10), 1.);
    }
}

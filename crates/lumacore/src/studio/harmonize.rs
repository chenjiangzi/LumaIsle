//! Match a returned image to the locally rendered base using ONLY the
//! protected context. Fit a robust colour drift, not the new garment's colour.
use crate::{
    image::{clamp01, ImageF},
    liquify::sample,
};
use std::sync::atomic::AtomicBool;

fn median(values: &mut [f32]) -> f32 {
    let idx = values.len() / 2;
    *values.select_nth_unstable_by(idx, f32::total_cmp).1
}

pub(super) fn correct(
    base: &ImageF,
    generated: &mut ImageF,
    mask: &[u8],
    [left, top, w, h]: [usize; 4],
    amount: u8,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if amount == 0 {
        return Ok(());
    }
    if amount > 100
        || mask.len() != base.n()
        || w == 0
        || h == 0
        || left > base.w
        || top > base.h
        || w > base.w - left
        || h > base.h - top
        || generated.n() == 0
    {
        return Err("回图色调匹配范围无效".into());
    }
    let mut shifts: [Vec<f32>; 3] = Default::default();
    let stride = w.max(h).div_ceil(240).max(1);
    let (gw, gh) = (generated.w as f32, generated.h as f32);
    let mut protected = 0;
    let mut unchanged = 0;
    for y in (0..h).step_by(stride) {
        super::check_cancel(cancel)?;
        for x in (0..w).step_by(stride) {
            let i = (y + top) * base.w + x + left;
            if mask[i] != 0 {
                continue;
            }
            protected += 1;
            let a = base.get(i);
            let b = sample(
                generated,
                (x as f32 + 0.5) * gw / w as f32 - 0.5,
                (y as f32 + 0.5) * gh / h as f32 - 0.5,
            );
            // Identical protected pixels need no correction, even in a
            // clipped night sky or a washed-out white studio backdrop.
            if (0..3).all(|k| (a[k] - b[k]).abs() <= 0.51 / 255.) {
                unchanged += 1;
            }
            // Reject geometric changes and clipped reference samples.
            if (0..3).any(|k| {
                !(0.022..0.978).contains(&a[k])
                    || !(0.022..0.978).contains(&b[k])
                    || (a[k] - b[k]).abs() > 0.24
            }) {
                continue;
            }
            for k in 0..3 {
                shifts[k].push(a[k] - b[k]);
            }
        }
    }
    let count = shifts[0].len();
    if protected >= 48 && unchanged * 100 >= protected * 99 {
        return Ok(());
    }
    if count < 48 || count * 3 < protected {
        return Err("保护区内可用的原色样本不足，请关闭色调匹配后重试".into());
    }
    let mut bias = [0.; 3];
    for k in 0..3 {
        let channel = &mut shifts[k];
        let offset = median(channel);
        for v in channel.iter_mut() {
            *v = (*v - offset).abs();
        }
        if median(channel) > 0.055 {
            return Err("回图与原图背景差异过大，请关闭匹配并检查构图".into());
        }
        bias[k] = offset.clamp(-0.115, 0.115) * amount as f32 / 100.;
    }
    if bias.iter().all(|b| b.abs() < 0.5 / 255.) {
        return Ok(());
    }
    for y in 0..generated.h {
        super::check_cancel(cancel)?;
        for x in 0..generated.w {
            let i = generated.w * y + x;
            let c = generated.get(i);
            generated.set(i, std::array::from_fn(|k| clamp01(c[k] + bias[k])));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_clipped_context_needs_no_estimation_but_changed_context_does() {
        let cancel = AtomicBool::new(false);
        let base = ImageF::new(64, 64);
        let mut generated = base.clone();
        let mut mask = vec![0; 4096];
        for y in 13..53 {
            for x in 15..52 {
                mask[y * 64 + x] = 255;
                generated.set(y * 64 + x, [0.5, 0.4, 0.3]);
            }
        }
        let copy = generated.clone();
        correct(&base, &mut generated, &mask, [0, 0, 64, 64], 85, &cancel).unwrap();
        assert_eq!(copy.data, generated.data);
        generated.data.fill(0.07);
        assert!(correct(&base, &mut generated, &mask, [0, 0, 64, 64], 85, &cancel).is_err());
    }

    #[test]
    fn naturalizes_a_cast_without_copying_the_colour_of_the_old_subject() {
        let bg = [0.35, 0.46, 0.59];
        let cast = [0.04, -0.03, 0.06];
        let mut base = ImageF::from_vec(100, 100, bg.repeat(10_000));
        let mut result = ImageF::new(60, 80);
        let mut mask = vec![0; 10000];
        for y in 0..80 {
            for x in 0..60 {
                let i = y * 60 + x;
                let new = if (12..48).contains(&x) && (10..70).contains(&y) {
                    mask[(y + 10) * 100 + x + 20] = 255;
                    base.set((y + 10) * 100 + x + 20, [0.70, 0.21, 0.12]);
                    [0.13, 0.26, 0.35]
                } else if i % 19 == 0 {
                    [0.28, 0.53, 0.45]
                } else {
                    bg
                };
                result.set(i, std::array::from_fn(|c| new[c] + cast[c]));
            }
        }
        let cancel = AtomicBool::new(false);
        let mut partial = result.clone();
        correct(&base, &mut partial, &mask, [20, 10, 60, 80], 50, &cancel).unwrap();
        correct(&base, &mut result, &mask, [20, 10, 60, 80], 100, &cancel).unwrap();
        for (c, target) in [0.13, 0.26, 0.35].into_iter().enumerate() {
            assert!((result.get(2430)[c] - target).abs() < 0.00001);
            assert!((partial.get(2430)[c] - target - cast[c] * 0.5).abs() < 0.00001);
        }
        let mut test = result.clone();
        assert!(correct(
            &base,
            &mut test,
            &vec![255; 10000],
            [20, 10, 60, 80],
            100,
            &cancel
        )
        .is_err());
        assert!(correct(
            &base,
            &mut test,
            &mask,
            [20, 10, 60, 80],
            100,
            &AtomicBool::new(true)
        )
        .is_err());
        assert_eq!(test.data, result.data);
    }
}

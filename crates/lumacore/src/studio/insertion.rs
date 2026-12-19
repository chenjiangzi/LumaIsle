//! Local object insertion. Estimate colour drift on protected pixels only.
//! For a hard selection that would leave a visible cutout, feather *inward*
//! with a bounded distance transform on the inference grid (at most 512²).
use crate::{color::smoothstep, image::ImageF};
use std::sync::atomic::AtomicBool;

pub(super) fn blend_edge(
    base: &ImageF,
    generated: &mut ImageF,
    mask: &mut [u8],
    rect: [usize; 4],
    cancel: &AtomicBool,
) -> Result<(), String> {
    let [left, top, w, h] = rect;
    // A generated context may be unrecognisable. Failure to fit a reliable
    // offset must not discard a valid local generation; taper the edge only.
    if super::harmonize::correct(base, generated, mask, rect, 85, cancel).is_err() {
        super::check_cancel(cancel)?;
    }
    let (tw, th) = (generated.w, generated.h);
    let mut distance = vec![0_u16; tw * th];
    let sx = w as f32 / tw as f32;
    let sy = h as f32 / th as f32;
    let mut inside = 0;
    for y in 0..th {
        let v = top + (((y as f32 + 0.5) * sy) as usize).min(h - 1);
        for x in 0..tw {
            let u = left + (((x as f32 + 0.5) * sx) as usize).min(w - 1);
            if mask[v * base.w + u] < 16 {
                continue;
            }
            let i = y * tw + x;
            let a = if x == 0 { u16::MAX } else { distance[i - 1] };
            let b = if y == 0 { u16::MAX } else { distance[i - tw] };
            distance[i] = a.min(b).saturating_add(1);
            inside += 1;
        }
    }
    if inside == 0 || inside == tw * th {
        return Ok(());
    }
    let mut max = 0;
    for y in (0..th).rev() {
        for x in (0..tw).rev() {
            let i = y * tw + x;
            let mut d = distance[i];
            if d == 0 {
                continue;
            }
            if x + 1 < tw {
                d = d.min(distance[i + 1].saturating_add(1));
            }
            if y + 1 < th {
                d = d.min(distance[i + tw].saturating_add(1));
            }
            distance[i] = d;
            max = max.max(d);
        }
    }
    if max < 7 {
        return Ok(());
    }
    let feather = (max as f32 * 0.13).clamp(2., 24.);
    let dist = |x: usize, y: usize| distance[y * tw + x] as f32;
    for y in 0..h {
        super::check_cancel(cancel)?;
        let v = ((y as f32 + 0.5) / sy - 0.5).clamp(0., (th - 1) as f32);
        let y0 = v as usize;
        let y1 = (y0 + 1).min(th - 1);
        let fy = v - y0 as f32;
        for x in 0..w {
            let k = (top + y) * base.w + left + x;
            if mask[k] == 0 {
                continue;
            }
            let u = ((x as f32 + 0.5) / sx - 0.5).clamp(0., (tw - 1) as f32);
            let x0 = u as usize;
            let x1 = (x0 + 1).min(tw - 1);
            let fx = u - x0 as f32;
            let row = |j| dist(x0, j) * (1. - fx) + dist(x1, j) * fx;
            let d = row(y0) * (1. - fy) + row(y1) * fy;
            // Never expand an existing brush selection or apply its edge
            // twice. Alpha is shared by merged and straight-alpha exports.
            let cap = (255. * smoothstep(0.4, feather, d)).round() as u8;
            mask[k] = mask[k].min(cap);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_the_center_and_only_fades_inward_across_sizes() {
        let base = ImageF::from_vec(320, 200, [0.65, 0.45, 0.23].repeat(320 * 200));
        for (w, h) in [(150, 100), (512, 320)] {
            let mut im = ImageF::from_vec(w, h, [0.67, 0.47, 0.25].repeat(w * h));
            let mut mask = vec![0; 320 * 200];
            for i in 41..155 {
                mask[i * 320 + 78..i * 320 + 210].fill(255);
            }
            mask[110 * 320 + 165] = 89;
            let before = mask.clone();
            blend_edge(
                &base,
                &mut im,
                &mut mask,
                [10, 0, 300, 200],
                &AtomicBool::new(false),
            )
            .unwrap();
            assert_eq!(mask[110 * 320 + 123], 255);
            assert_eq!(mask[110 * 320 + 165], 89);
            assert!(mask[110 * 320 + 78] < 50);
            assert!(mask.iter().zip(before).all(|(&a, b)| a <= b));
            assert!((im.get(0)[0] - 0.653).abs() < 1e-4);
        }
    }
}

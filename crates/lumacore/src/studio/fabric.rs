//! Optional local garment colour correction. Select from a downscaled
//! composite (including the face and surrounding context). The task's mask
//! remains a hard bound on changes even when the semantic model is wrong.
use crate::{
    color::smoothstep,
    image::{clamp01, ImageF},
    liquify::sample,
    skin::luma,
};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Fabric {
    pub rgb: [u8; 3],
    pub amount: u8,
}
impl Default for Fabric {
    fn default() -> Self {
        Self {
            rgb: [45, 62, 97],
            amount: 76,
        }
    }
}
impl Fabric {
    pub fn parse(text: &str, amount: u8) -> Result<Self, String> {
        let code = text.trim().trim_start_matches('#');
        if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_hexdigit()) || amount > 100 {
            return Err("衣色应为 RRGGBB 格式，强度范围 0–100".into());
        }
        let v = u32::from_str_radix(code, 16).map_err(|e| e.to_string())?;
        Ok(Self {
            rgb: [(v >> 16) as u8, (v >> 8) as u8, v as u8],
            amount,
        })
    }
}

pub(crate) fn tone(pixel: [f32; 3], middle: f32, fabric: Fabric, visibility: f32) -> [f32; 3] {
    let target = fabric.rgb.map(|x| x as f32 / 255.);
    let y = luma(pixel);
    let goal = luma(target).clamp(0.055, 0.925);
    // Keep black seams and specular whites rather than flattening the weave.
    let curve = |v: f32| {
        if y <= middle {
            v * (y / middle).clamp(0., 1.).powf(0.78)
        } else {
            v + (1. - v) * ((y - middle) / (1. - middle)).clamp(0., 1.).powf(1.35)
        }
    };
    let coloured = target.map(|v| clamp01(v + (goal - luma(target))));
    let amount = visibility * 0.01 * fabric.amount.min(100) as f32;
    std::array::from_fn(|c| clamp01(pixel[c] + (curve(coloured[c]) - pixel[c]) * amount))
}

pub(super) fn match_garment(
    base: &ImageF,
    generated: &mut ImageF,
    mask: &[u8],
    [left, top, w, h]: [usize; 4],
    fabric: Fabric,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if fabric.amount == 0 {
        return Ok(());
    }
    if fabric.amount > 100
        || mask.len() != base.n()
        || w == 0
        || h == 0
        || generated.n() == 0
        || left > base.w
        || top > base.h
        || w > base.w - left
        || h > base.h - top
    {
        return Err("衣色参考范围或强度无效".into());
    }
    let mut preview = base.fit_within(832);
    let (sx, sy) = (
        base.w as f32 / preview.w as f32,
        base.h as f32 / preview.h as f32,
    );
    let (ax, ay) = (generated.w as f32 / w as f32, generated.h as f32 / h as f32);
    let mut weights = vec![0u8; preview.n()];
    for y in 0..preview.h {
        super::check_cancel(cancel)?;
        for x in 0..preview.w {
            let (u, v) = ((x as f32 + 0.5) * sx, (y as f32 + 0.5) * sy);
            let (i, j) = (u as usize, v as usize);
            if i < left || j < top || i >= left + w || j >= top + h {
                continue;
            }
            let a = mask[j * base.w + i];
            if a == 0 {
                continue;
            }
            let index = y * preview.w + x;
            weights[index] = a;
            let p = preview.get(index);
            let b = sample(
                generated,
                (u - left as f32) * ax - 0.5,
                (v - top as f32) * ay - 0.5,
            );
            preview.set(
                index,
                std::array::from_fn(|c| p[c] + (b[c] - p[c]) * (a as f32 / 255.)),
            );
        }
    }
    let area = crate::local::fabric_plane(&preview)?;
    let marked = weights.iter().filter(|&&a| a > 180).count();
    let mut identified = 0;
    let mut lumas = Vec::new();
    for (i, &a) in weights.iter().enumerate() {
        if a > 180 && area((i % preview.w) as f32 + 0.5, (i / preview.w) as f32 + 0.5) > 0.70 {
            identified += 1;
            let y = luma(preview.get(i));
            if (0.02..0.97).contains(&y) {
                lumas.push(y);
            }
        }
    }
    if lumas.len() < 48 || identified * 5 < marked * 3 {
        return Err("选区内衣物覆盖不足，可能出现分界。请修正衣物蒙版或关闭统一衣色。".into());
    }
    let n = lumas.len() / 2;
    let mid = lumas
        .select_nth_unstable_by(n, f32::total_cmp)
        .1
        .clamp(0.06, 0.93);
    for y in 0..generated.h {
        super::check_cancel(cancel)?;
        let v = top as f32 + (y as f32 + 0.5) / ay;
        for x in 0..generated.w {
            let u = left as f32 + (x as f32 + 0.5) / ax;
            let weight = smoothstep(0.37, 0.86, area(u / sx, v / sy));
            if weight <= 0. {
                continue;
            }
            let k = y * generated.w + x;
            generated.set(k, tone(generated.get(k), mid, fabric, weight));
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_order_reflections_and_independent_strength() {
        let cloth = Fabric::parse("#2D3E61", 100).unwrap();
        let gray = tone([0.48; 3], 0.48, cloth, 1.);
        for (v, b) in gray.into_iter().zip(cloth.rgb) {
            assert!((v - b as f32 / 255.).abs() < 1e-6);
        }
        for i in 1..101 {
            let (a, b) = ((i - 1) as f32 / 100., i as f32 / 100.);
            assert!(luma(tone([a; 3], 0.67, cloth, 1.)) < luma(tone([b; 3], 0.67, cloth, 1.)));
        }
        assert_eq!(tone([0.7; 3], 0.46, cloth, 0.), [0.7; 3]);
        assert_eq!(tone([0.; 3], 0.46, cloth, 1.), [0.; 3]);
        assert!(Fabric::parse("A1坯料", 50).is_err());
        assert!(Fabric::parse("ABCDEF", 101).is_err());
    }
}

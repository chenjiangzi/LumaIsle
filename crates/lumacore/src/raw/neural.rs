//! RawNIND (Benoit Brummer), Bayer 4x512x512 -> camera RGB 3x1024x1024.
//! Keep a 128-sensel halo and reflect on the same CFA phase at the borders.
use rawler::{rawimage::RawPhotometricInterpretation, RawImage, RawImageData};
use std::path::Path;

const TILE: usize = 512;
const EDGE: usize = TILE * 2;
const MARGIN: usize = 128;
const CORE: usize = EDGE - MARGIN * 2;
const BLEND: usize = 48;

fn mirror(v: isize, n: usize) -> usize {
    let d = (n - 1) as isize;
    let k = v.rem_euclid(2 * d);
    k.min(2 * d - k) as usize
}

fn origins(n: usize) -> Vec<usize> {
    let mut starts = vec![0];
    while starts.last().copied().unwrap() + CORE < n {
        let next = starts.last().copied().unwrap() + CORE - BLEND;
        starts.push(next);
    }
    starts
}
fn ramp(coord: usize, start: usize) -> f32 {
    if start == 0 {
        1.
    } else {
        ((coord - start) as f32 + 0.5).min(BLEND as f32) / BLEND as f32
    }
}

fn pack(raw: &[f32], width: usize, height: usize, x0: isize, y0: isize) -> Vec<f32> {
    let mut input = vec![0.; 4 * TILE * TILE];
    for y in 0..EDGE {
        let row = mirror(y0 + y as isize, height) * width;
        let base = (y % 2) * 2 * TILE * TILE + (y / 2) * TILE;
        for x in 0..EDGE {
            let i = row + mirror(x0 + x as isize, width);
            input[base + (x % 2) * TILE * TILE + x / 2] = raw[i].clamp(0., 1.);
        }
    }
    input
}
fn origin(raw: &RawImage) -> Result<[usize; 2], String> {
    let RawPhotometricInterpretation::Cfa(cfg) = &raw.photometric else {
        return Err("RawNIND 需要 RGB Bayer 原片".into());
    };
    for y in 0..2 {
        for x in 0..2 {
            let at = |j, i| cfg.cfa.color_at(j, i);
            if at(y, x) == 0 && at(y + 1, x) == 1 && at(y, x + 1) == 1 && at(y + 1, x + 1) == 2 {
                return Ok([x, y]);
            }
        }
    }
    Err("RawNIND 不支持这张照片的感光点排列".into())
}

#[cfg(feature = "ort")]
fn predict(file: &Path, input: Vec<f32>) -> Result<Vec<f32>, String> {
    let mut response = crate::onnx::run(file, [1, 4, TILE as i64, TILE as i64], input)?;
    let (_, data, dims) = response.pop().ok_or("RawNIND 没有输出")?;
    if dims.as_slice() != [1, 3, EDGE, EDGE]
        || data.len() != 3 * EDGE * EDGE
        || data.iter().any(|x| !x.is_finite())
    {
        return Err(format!("RawNIND 输出异常 {dims:?}"));
    }
    Ok(data)
}
#[cfg(not(feature = "ort"))]
fn predict(_file: &Path, _input: Vec<f32>) -> Result<Vec<f32>, String> {
    Err("此构建未提供 ONNX".into())
}

pub fn process(
    raw: &RawImage,
    pixels: &mut [[f32; 3]],
    w: usize,
    amount: u8,
) -> Result<(), String> {
    let file = super::neural_model()
        .ok_or("未安装 RawNIND Bayer 权重，请安装模型或将 RAW AI 降噪设为零")?;
    if raw.fuji_rotation_width.is_some()
        || raw.cpp != 1
        || raw.width < 8
        || raw.height < 8
        || w == 0
        || pixels.is_empty()
        || pixels.len() % w != 0
    {
        return Err("RawNIND 不支持当前 RAW 布局".into());
    }
    let h = pixels.len() / w;
    let RawImageData::Float(plane) = &raw.data else {
        return Err("RawNIND 需要已校正的感光数据".into());
    };
    let (off_x, off_y) = raw
        .crop_area
        .or(raw.active_area)
        .map_or((0, 0), |r| (r.p.x, r.p.y));
    if off_x + w > raw.width
        || off_y + h > raw.height
        || raw.width.checked_mul(raw.height) != Some(plane.len())
    {
        return Err("感光区域与显影尺寸不一致".into());
    }
    let [phase_x, phase_y] = origin(raw)?;
    let mut output = vec![[0.; 3]; pixels.len()];
    let mut total_in = 0f64;
    let mut total_out = 0f64;
    for y in origins(h) {
        for x in origins(w) {
            // Offset the inference window to an R sample, not the developed crop.
            let dx = (x + off_x + phase_x) % 2;
            let dy = (y + off_y + phase_y) % 2;
            let left = (off_x + x) as isize - (MARGIN + dx) as isize;
            let top = (off_y + y) as isize - (MARGIN + dy) as isize;
            let tile = pack(plane, raw.width, raw.height, left, top);
            let rgb = predict(&file, tile)?;
            for py in y..(y + CORE).min(h) {
                let ty = py - y + MARGIN + dy;
                let a = ramp(py, y);
                for px in x..(x + CORE).min(w) {
                    let at = ty * EDGE + px - x + MARGIN + dx;
                    let index = py * w + px;
                    let b = ramp(px, x);
                    let weight = a * b;
                    for k in 0..3 {
                        let p = &mut output[index][k];
                        *p += weight * (rgb[k * EDGE * EDGE + at] - *p);
                    }
                }
            }
        }
    }
    // Estimate one gain per image. Per-tile exposure normalization produces
    // visible seams on skin, skies and large dark backgrounds.
    for (base, pred) in pixels.iter().zip(&output).step_by(7) {
        if base.iter().all(|v| v.is_finite() && *v < 0.97) {
            total_in += base.iter().map(|v| *v as f64).sum::<f64>();
            total_out += pred.iter().map(|v| *v as f64).sum::<f64>();
        }
    }
    if total_in < 1e-7 || total_out.abs() < 1e-14 {
        return Err("感光数据缺少可用亮度，无法校准 RawNIND".into());
    }
    let gain = (total_in / total_out) as f32;
    if !gain.is_finite() {
        return Err("RawNIND 增益校准失败".into());
    }
    // The model smooths sharp structures at high strength. Use a small
    // coherence test on camera-green contrasts to distinguish sustained
    // detail from isolated red/blue noise. One byte per source pixel.
    let protection = edges(pixels, w);
    let strength = amount.min(100) as f32 * 0.01;
    for ((base, pred), edge) in pixels.iter_mut().zip(output).zip(protection) {
        let peak = base[0].max(base[1]).max(base[2]);
        let weight = strength
            * (1. - 0.85 * crate::color::smoothstep(0.82, 0.995, peak))
            * (1. - 0.72 * edge as f32 / 255.);
        for i in 0..3 {
            base[i] += weight * ((pred[i] * gain).clamp(0., 1.5) - base[i]);
        }
    }
    Ok(())
}
fn edges(pixels: &[[f32; 3]], width: usize) -> Vec<u8> {
    let mut result = vec![0; pixels.len()];
    if width < 3 || pixels.len() / width < 3 {
        return result;
    }
    let green = |i: usize| pixels[i][1].max(0.).sqrt();
    for y in 1..pixels.len() / width - 1 {
        for x in 1..width - 1 {
            let i = y * width + x;
            let h = green(i + 1) - green(i - 1);
            let v = green(i + width) - green(i - width);
            let p = green(i + width + 1) - green(i - width - 1);
            let q = green(i + width - 1) - green(i - width + 1);
            let strength = ((2. * h + p - q).abs() + (2. * v + p + q).abs()) * 0.25;
            result[i] =
                crate::image::clamp255(crate::color::smoothstep(0.025, 0.119, strength)) as u8;
        }
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guard_follows_edges_and_ignores_flat_field_colour_spikes() {
        let mut p = vec![[0.2; 3]; 12 * 6];
        for i in 0..p.len() {
            if i % 12 > 5 {
                p[i] = [0.7; 3];
            }
        }
        p[26][0] = 1.;
        p[25][2] = 0.;
        let m = edges(&p, 12);
        assert_eq!(m[26], 0);
        assert_eq!(m[29], 255);
        assert_eq!(m[30], 255);
        assert_eq!(m[31], 0);
    }
    #[test]
    fn margins_reflect_on_same_colour_and_cover_last_pixel() {
        let raw = (0..63)
            .map(|i| ((i / 9) % 2 * 2 + i % 9 % 2) as f32 / 4.)
            .collect::<Vec<_>>();
        let packed = pack(&raw, 9, 7, -128, -126);
        for (k, values) in packed.chunks_exact(TILE * TILE).enumerate() {
            assert!(values.iter().all(|v| *v == k as f32 / 4.));
        }
        for w in [24, 768, 769, 1577, 6000] {
            let v = origins(w);
            assert!(v.last().unwrap() + CORE >= w);
            assert!(v.windows(2).all(|p| p[1] + BLEND == p[0] + CORE));
        }
    }
}

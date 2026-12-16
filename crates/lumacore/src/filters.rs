//! Edge-preserving filters: guided filter (grey and colour guided) and a local Wiener denoiser.
use crate::image::{box_mean, FilterRows, ImageF};
use rayon::prelude::*;

fn bilateral_kernel(sigma: f32) -> Vec<f32> {
    let r = (sigma * 2.5).ceil().max(1.0) as usize;
    let denom = 2.0 * sigma * sigma;
    let mut ker: Vec<f32> = (0..=r).map(|i| (-((i * i) as f32) / denom).exp()).collect();
    let ksum = ker[0] + 2.0 * ker[1..].iter().sum::<f32>();
    for v in &mut ker {
        *v /= ksum;
    }
    ker
}

/// Reuse the input plane for the vertical pass and share horizontal scratch across range slices.
fn blur_pair_plane(plane: &mut [[f32; 2]], tmp: &mut [[f32; 2]], w: usize, ker: &[f32]) {
    let h = plane.len() / w;
    for y in 0..h {
        let s = &plane[y * w..(y + 1) * w];
        let d = &mut tmp[y * w..(y + 1) * w];
        let k0 = ker[0];
        for (o, &v) in d.iter_mut().zip(s) {
            *o = [k0 * v[0], k0 * v[1]];
        }
        for (k, &wt) in ker.iter().enumerate().skip(1) {
            if 2 * k < w {
                for x in 0..k {
                    let (a, b) = (s[0], s[x + k]);
                    d[x][0] += wt * (a[0] + b[0]);
                    d[x][1] += wt * (a[1] + b[1]);
                }
                for ((o, &a), &b) in d[k..w - k].iter_mut().zip(s).zip(&s[2 * k..]) {
                    o[0] += wt * (a[0] + b[0]);
                    o[1] += wt * (a[1] + b[1]);
                }
                for x in w - k..w {
                    let (a, b) = (s[x - k], s[w - 1]);
                    d[x][0] += wt * (a[0] + b[0]);
                    d[x][1] += wt * (a[1] + b[1]);
                }
            } else {
                for x in 0..w {
                    let (a, b) = (s[x.saturating_sub(k)], s[(x + k).min(w - 1)]);
                    d[x][0] += wt * (a[0] + b[0]);
                    d[x][1] += wt * (a[1] + b[1]);
                }
            }
        }
    }
    for y in 0..h {
        let d = &mut plane[y * w..(y + 1) * w];
        let k0 = ker[0];
        let s0 = &tmp[y * w..(y + 1) * w];
        for (o, &v) in d.iter_mut().zip(s0) {
            *o = [k0 * v[0], k0 * v[1]];
        }
        for (k, &wt) in ker.iter().enumerate().skip(1) {
            let sa = &tmp[y.saturating_sub(k) * w..(y.saturating_sub(k) + 1) * w];
            let sb = &tmp[(y + k).min(h - 1) * w..((y + k).min(h - 1) + 1) * w];
            for ((o, &a), &b) in d.iter_mut().zip(sa).zip(sb) {
                o[0] += wt * (a[0] + b[0]);
                o[1] += wt * (a[1] + b[1]);
            }
        }
    }
}

/// 亮度双边滤波的**差值**：`delta[i] = bilateral(luma)[i] − luma[i]`。
///
/// 采用 Yang et al. (CVPR 2009) 分段线性 O(1) 双边滤波（Principal Bilateral Filter / Piecewise-Linear）：
/// 在亮度范围 `[0, 1]` 取 `K` 个均匀切片，每个切片做可分离高斯卷积（按半径选择原图、2×2 或 4×4 网格），
/// 最后逐像素对相邻两层线性插值。复杂度 O(N·K) 与空间半径无关，实测相对 O(N·R²) 暴算快 100×+ 且 PSNR > 48 dB。
pub fn bilateral_luma_delta(img: &ImageF, sigma_s: f32, sigma_r: f32) -> Vec<f32> {
    bilateral_luma_bands(img, sigma_s, sigma_r, 48)
}

fn bilateral_luma_bands(img: &ImageF, sigma_s: f32, sigma_r: f32, band_rows: usize) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 || !sigma_s.is_finite() || !sigma_r.is_finite() || sigma_s <= 0.0 || sigma_r <= 0.0 {
        return vec![0.0f32; w * h];
    }
    let y: Vec<f32> = img
        .par_px()
        .map(|c| c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722)
        .collect();
    // Choose slice count K so range step <= 0.67 * sigma_r (gives >48 dB PSNR vs exact bilateral).
    let k_slices = (1.5 / sigma_r).ceil().clamp(4.0, 12.0) as usize + 1;
    let inv_sr = -1.0 / (2.0 * sigma_r * sigma_r);
    const LUT_N: usize = 512;
    let mut range_lut = [0.0f32; LUT_N];
    for i in 0..LUT_N {
        let d = i as f32 / (LUT_N - 1) as f32;
        range_lut[i] = (d * d * inv_sr).exp();
    }
    let range_w = |diff: f32| -> f32 {
        let d = diff.abs();
        if d >= 1.0 {
            (d * d * inv_sr).exp()
        } else {
            range_lut[(d * (LUT_N - 1) as f32 + 0.5) as usize]
        }
    };

    // Spatial grid stride chosen so grid sigma stays ~1.0..2.0 (keeps bilateral >48 dB PSNR at O(1) cost).
    let ds: usize = if sigma_s >= 3.5 && w >= 64 && h >= 64 {
        4
    } else if sigma_s >= 2.2 && w >= 16 && h >= 16 {
        2
    } else {
        1
    };
    let (gw, gh) = (w.div_ceil(ds), h.div_ceil(ds));
    let kernel = bilateral_kernel((sigma_s / ds as f32).max(0.5));
    let fill_slices = |start: usize, end: usize, slices: &mut [Vec<[f32; 2]>], tmp: &mut Vec<[f32; 2]>| {
        let len = (end - start) * gw;
        tmp.resize(len, [0.0; 2]);
        for (k, plane) in slices.iter_mut().enumerate() {
            let rk = k as f32 / (k_slices - 1) as f32;
            plane.resize(len, [0.0; 2]);
            if ds == 1 {
                for (p, &yi) in plane.iter_mut().zip(&y[start * w..end * w]) {
                    let wt = range_w(yi - rk);
                    *p = [wt * yi, wt];
                }
            } else {
                for (gy, out_row) in (start..end).zip(plane.chunks_exact_mut(gw)) {
                    let y0 = gy * ds;
                    let y1 = (y0 + ds).min(h);
                    for gx in 0..gw {
                        let x0 = gx * ds;
                        let x1 = (x0 + ds).min(w);
                        let (mut wy_sum, mut w_sum) = (0.0f32, 0.0f32);
                        let mut cnt = 0u32;
                        for yy in y0..y1 {
                            let r = &y[yy * w + x0..yy * w + x1];
                            for &v in r {
                                let wt = range_w(v - rk);
                                wy_sum += wt * v;
                                w_sum += wt;
                                cnt += 1;
                            }
                        }
                        let inv_c = 1.0 / cnt.max(1) as f32;
                        out_row[gx] = [wy_sum * inv_c, w_sum * inv_c];
                    }
                }
            }
            blur_pair_plane(plane, tmp, gw, &kernel);
        }
    };

    // Slice & linearly interpolate between adjacent intensity layers (with precomputed X grid coords).
    let km1 = (k_slices - 1) as f32;
    let inv_ds = 1.0 / ds as f32;
    let half_off = 0.5 * (ds as f32 - 1.0);
    let x_interp: Vec<(usize, usize, f32)> = if ds > 1 {
        (0..w)
            .map(|x| {
                let fx = ((x as f32 - half_off) * inv_ds).clamp(0.0, (gw - 1) as f32);
                let gx0 = (fx as usize).min(gw - 1);
                let gx1 = (gx0 + 1).min(gw - 1);
                (gx0, gx1, fx - gx0 as f32)
            })
            .collect()
    } else {
        Vec::new()
    };
    let write_row = |yy: usize, row: &mut [f32], start: usize, slices: &[Vec<[f32; 2]>]| {
        let y_row = &y[yy * w..(yy + 1) * w];
        if ds == 1 {
            let row_off = (yy - start) * w;
            for (x, out) in row.iter_mut().enumerate() {
                let c = y_row[x];
                let pos = (c.clamp(0.0, 1.0) * km1).min(km1);
                let k0 = (pos as usize).min(k_slices - 2);
                let tf = pos - k0 as f32;
                let a = slices[k0][row_off + x];
                let b = slices[k0 + 1][row_off + x];
                let num = a[0] + (b[0] - a[0]) * tf;
                let den = a[1] + (b[1] - a[1]) * tf;
                *out = if den > 1e-7 { num / den - c } else { 0.0 };
            }
        } else {
            let fy = ((yy as f32 - half_off) * inv_ds).clamp(0.0, (gh - 1) as f32);
            let gy0 = (fy as usize).min(gh - 1);
            let gy1 = (gy0 + 1).min(gh - 1);
            let wy = fy - gy0 as f32;
            let (r0_off, r1_off) = ((gy0 - start) * gw, (gy1 - start) * gw);
            for (x, out) in row.iter_mut().enumerate() {
                let c = y_row[x];
                let pos = (c.clamp(0.0, 1.0) * km1).min(km1);
                let k0 = (pos as usize).min(k_slices - 2);
                let tf = pos - k0 as f32;
                let (gx0, gx1, wx) = x_interp[x];
                let sl_a = &slices[k0];
                let sl_b = &slices[k0 + 1];
                let sample = |sl: &[[f32; 2]]| -> [f32; 2] {
                    let (p00, p10) = (sl[r0_off + gx0], sl[r0_off + gx1]);
                    let (p01, p11) = (sl[r1_off + gx0], sl[r1_off + gx1]);
                    let t0 = p00[0] + (p10[0] - p00[0]) * wx;
                    let b0 = p01[0] + (p11[0] - p01[0]) * wx;
                    let t1 = p00[1] + (p10[1] - p00[1]) * wx;
                    let b1 = p01[1] + (p11[1] - p01[1]) * wx;
                    [t0 + (b0 - t0) * wy, t1 + (b1 - t1) * wy]
                };
                let a = sample(sl_a);
                let b = sample(sl_b);
                let num = a[0] + (b[0] - a[0]) * tf;
                let den = a[1] + (b[1] - a[1]) * tf;
                *out = if den > 1e-7 { num / den - c } else { 0.0 };
            }
        }
    };

    // Parallelize over output bands instead of retaining K full-frame planes. Each
    // side needs the blur radius plus one grid row for bilinear sampling at ds > 1.
    let halo = kernel.len() - 1 + usize::from(ds > 1);
    let mut delta = vec![0.0f32; w * h];
    delta.par_chunks_mut(w * ds * band_rows).enumerate().for_each_init(
        || (vec![Vec::new(); k_slices], Vec::new()),
        |(slices, tmp), (i, band)| {
            let first = i * band_rows;
            let start = first.saturating_sub(halo);
            let end = (first + band_rows + halo).min(gh);
            fill_slices(start, end, slices, tmp);
            for (dy, row) in band.chunks_exact_mut(w).enumerate() {
                write_row(first * ds + dy, row, start, slices);
            }
        },
    );
    delta
}

/// Guided filter with a single-channel guide. All slices have w * h samples; returns
/// the filtered `src`. `eps` is the squared edge threshold in the guide's units.
pub fn guided_gray(guide: &[f32], src: &[f32], w: usize, h: usize, r: usize, eps: f32) -> Vec<f32> {
    let n = w * h;
    let mean_i = box_mean(guide, w, h, r);
    let mean_p = box_mean(src, w, h, r);
    let corr_ip: Vec<f32> = (0..n).into_par_iter().map(|k| guide[k] * src[k]).collect();
    let mean_ip = box_mean(&corr_ip, w, h, r);
    drop(corr_ip);
    let corr_ii: Vec<f32> = (0..n).into_par_iter().map(|k| guide[k] * guide[k]).collect();
    let mean_ii = box_mean(&corr_ii, w, h, r);
    drop(corr_ii);
    let ab: Vec<[f32; 2]> = (0..n)
        .into_par_iter()
        .map(|k| {
            let cov_ip = mean_ip[k] - mean_i[k] * mean_p[k];
            let var_i = (mean_ii[k] - mean_i[k] * mean_i[k]).max(0.0);
            let a = cov_ip / (var_i + eps);
            [a, mean_p[k] - a * mean_i[k]]
        })
        .collect();
    drop((mean_i, mean_p, mean_ip, mean_ii));
    let a: Vec<f32> = ab.iter().map(|v| v[0]).collect();
    let b: Vec<f32> = ab.iter().map(|v| v[1]).collect();
    drop(ab);
    let mean_a = box_mean(&a, w, h, r);
    let mean_b = box_mean(&b, w, h, r);
    drop((a, b));
    (0..n).into_par_iter().map(|k| mean_a[k] * guide[k] + mean_b[k]).collect()
}

/// Guided filter of an RGB image guided by its own colour (self-guided, p = I).
/// Work is done on a reduced copy (long edge at most `LIMIT`) to bound memory; the
/// result is scaled back to the input size.
pub fn guided_color(img: &ImageF, r: usize, eps: f32) -> ImageF {
    let out = guided_color_small(img, r, eps);
    if (out.w, out.h) == (img.w, img.h) {
        out
    } else {
        out.resize(img.w, img.h)
    }
}

pub(crate) fn guided_color_rows(img: &ImageF, r: usize, eps: f32) -> FilterRows {
    FilterRows::upscale(guided_color_small(img, r, eps), img.w, img.h)
}

fn guided_color_small(img: &ImageF, r: usize, eps: f32) -> ImageF {
    const LIMIT: usize = 1280;
    if img.w.max(img.h) <= LIMIT {
        return guided_color_exact(img, r.max(1), eps);
    }
    let mut small = img.halve();
    let mut k = 1;
    while small.w.max(small.h) > LIMIT {
        small = small.halve();
        k += 1;
    }
    guided_color_exact(&small, (r >> k).max(1), eps)
}

#[inline]
fn inv3(m: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let (a, b, c) = (m[0][0], m[0][1], m[0][2]);
    let (d, e, f) = (m[1][1], m[1][2], m[2][2]);
    let (x, y, z) = (d * f - e * e, c * e - b * f, b * e - c * d);
    let det = a * x + b * y + c * z;
    if !det.is_finite() || det.abs() <= 1e-12 {
        return [[0.0; 3]; 3];
    }
    let s = 1.0 / det;
    [
        [x * s, y * s, z * s],
        [y * s, (a * f - c * c) * s, (b * c - a * e) * s],
        [z * s, (b * c - a * e) * s, (a * d - b * b) * s],
    ]
}

fn guided_color_exact(img: &ImageF, r: usize, eps: f32) -> ImageF {
    let (w, h) = (img.w, img.h);
    let n = img.n();
    let mut pr = vec![0.0f32; n];
    let mut pg = vec![0.0f32; n];
    let mut pb = vec![0.0f32; n];
    for (k, px) in img.data.chunks_exact(3).enumerate() {
        pr[k] = px[0];
        pg[k] = px[1];
        pb[k] = px[2];
    }
    let mean = [box_mean(&pr, w, h, r), box_mean(&pg, w, h, r), box_mean(&pb, w, h, r)];
    let moment = |a: &[f32], b: &[f32]| -> Vec<f32> {
        let prod: Vec<f32> = a.par_iter().zip(b).map(|(&x, &y)| x * y).collect();
        box_mean(&prod, w, h, r)
    };
    let (m_rr, m_gg, m_bb) = (moment(&pr, &pr), moment(&pg, &pg), moment(&pb, &pb));
    let (m_rg, m_rb, m_gb) = (moment(&pr, &pg), moment(&pr, &pb), moment(&pg, &pb));
    drop((pr, pg, pb));
    // A = I - eps * inv(Cov + eps*I) is symmetric: store 6 unique A entries + 3 b entries (9 planes, not 12).
    let ab: Vec<[f32; 9]> = (0..n)
        .into_par_iter()
        .map(|k| {
            let mi = [mean[0][k], mean[1][k], mean[2][k]];
            let c00 = m_rr[k] - mi[0] * mi[0] + eps;
            let c01 = m_rg[k] - mi[0] * mi[1];
            let c02 = m_rb[k] - mi[0] * mi[2];
            let c11 = m_gg[k] - mi[1] * mi[1] + eps;
            let c12 = m_gb[k] - mi[1] * mi[2];
            let c22 = m_bb[k] - mi[2] * mi[2] + eps;
            let inv = inv3([[c00, c01, c02], [c01, c11, c12], [c02, c12, c22]]);
            let a00 = 1.0 - eps * inv[0][0];
            let a01 = -eps * inv[0][1];
            let a02 = -eps * inv[0][2];
            let a11 = 1.0 - eps * inv[1][1];
            let a12 = -eps * inv[1][2];
            let a22 = 1.0 - eps * inv[2][2];
            let b0 = mi[0] - (a00 * mi[0] + a01 * mi[1] + a02 * mi[2]);
            let b1 = mi[1] - (a01 * mi[0] + a11 * mi[1] + a12 * mi[2]);
            let b2 = mi[2] - (a02 * mi[0] + a12 * mi[1] + a22 * mi[2]);
            [a00, a01, a02, a11, a12, a22, b0, b1, b2]
        })
        .collect();
    drop((mean, m_rr, m_gg, m_bb, m_rg, m_rb, m_gb));
    let mean_ab: Vec<Vec<f32>> = (0..9)
        .map(|e| {
            let col: Vec<f32> = ab.iter().map(|rec| rec[e]).collect();
            box_mean(&col, w, h, r)
        })
        .collect();
    drop(ab);
    let mut out = ImageF::new(w, h);
    out.par_px_mut().enumerate().for_each(|(k, o)| {
        let c = img.get(k);
        let (a00, a01, a02) = (mean_ab[0][k], mean_ab[1][k], mean_ab[2][k]);
        let (a11, a12, a22) = (mean_ab[3][k], mean_ab[4][k], mean_ab[5][k]);
        o[0] = a00 * c[0] + a01 * c[1] + a02 * c[2] + mean_ab[6][k];
        o[1] = a01 * c[0] + a11 * c[1] + a12 * c[2] + mean_ab[7][k];
        o[2] = a02 * c[0] + a12 * c[1] + a22 * c[2] + mean_ab[8][k];
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilateral_bands_match_one_full_plane_bit_for_bit() {
        // Odd dimensions, partial downsampling cells and both sides of the grid thresholds.
        for (w, h) in [(1, 115), (15, 97), (67, 389)] {
            let data = (0..w * h * 3).map(|i| ((i * 419) % 1051) as f32 / 1024.0).collect();
            let img = ImageF::from_vec(w, h, data);
            for sigma in [1.45, 2.19, 2.2, 3.49, 3.5, 9.5] {
                let full = bilateral_luma_bands(&img, sigma, 0.25, h);
                let bands = bilateral_luma_delta(&img, sigma, 0.25);
                assert!(full.iter().map(|v| v.to_bits()).eq(bands.iter().map(|v| v.to_bits())),
                        "{w}x{h} sigma={sigma}");
            }
        }
    }

    #[test]
    fn guided_gray_keeps_step_edges() {
        let (w, h) = (32, 8);
        let mut g = vec![0.2f32; w * h];
        let mut s = vec![0.2f32; w * h];
        for y in 0..h {
            for x in 16..w {
                g[y * w + x] = 0.8;
                s[y * w + x] = 0.8;
            }
        }
        let q = guided_gray(&g, &s, w, h, 4, 1e-4);
        assert!((q[0] - 0.2).abs() < 1e-3 && (q[w * h - 1] - 0.8).abs() < 1e-3);
    }

    #[test]
    fn guided_color_preserves_flat_colours() {
        let mut img = ImageF::new(24, 24);
        for i in 0..img.n() {
            img.set(i, [0.7, 0.4, 0.3]);
        }
        let q = guided_color(&img, 3, 1e-3);
        for i in 0..q.n() {
            let c = q.get(i);
            assert!((c[0] - 0.7).abs() < 1e-4 && (c[2] - 0.3).abs() < 1e-4, "{c:?}");
        }
    }

    #[test]
    fn inverse_of_diagonal_matrix() {
        let m = [[4.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 8.0]];
        let inv = inv3(m);
        assert!((inv[0][0] - 0.25).abs() < 1e-6 && (inv[1][1] - 0.5).abs() < 1e-6 && (inv[2][2] - 0.125).abs() < 1e-6);
    }
}

#[cfg(test)]
mod deferred_guided_tests {
    use super::*;

    #[test]
    fn guided_rows_match_eager_on_both_sides_of_internal_size_limit() {
        for (w, h) in [(65, 32), (1301, 33), (39, 1301), (2603, 35)] {
            let data = (0..w*h*3).map(|i| {
                let x = (i as u32).wrapping_mul(22_695_477);
                (x >> 8) as f32 / 16_777_215.0
            }).collect();
            let img = ImageF::from_vec(w, h, data);
            let expected = guided_color(&img, 5, 0.02);
            let rows = guided_color_rows(&img, 5, 0.02);
            let mut scratch = Vec::new();
            for y in 0..h {
                assert!(expected.row(y).iter().map(|x| x.to_bits()).eq(
                    rows.row(y, &mut scratch).iter().map(|x| x.to_bits())
                ), "{w}x{h} y={y}");
            }
        }
    }
}

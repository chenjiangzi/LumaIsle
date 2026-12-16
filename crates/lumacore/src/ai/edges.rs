//! Move a new rectangular AI mask inward only when a straight edge is visible
//! along almost its entire side. Never expand the suggested selection.
use super::tools::Call;
use crate::image::ImageF;
use serde_json::json;

fn snap(img: &ImageF, horizontal: bool, side: usize, end: usize, lo: usize, hi: usize) -> usize {
    let size = if horizontal { img.w } else { img.h };
    let span = side.abs_diff(end);
    if side == 0 || side >= size || span < 16 || hi <= lo + 12 {
        return side;
    }
    // Include both sides of a small gutter even if the proposed boundary
    // starts a few pixels outside it. Never consume more than a fifth of a side.
    let distance = (size / 32).clamp(1, 24).min(span / 5);
    let pos = |x: usize, y: usize| {
        if horizontal {
            img.get(y * img.w + x)
        } else {
            img.get(x * img.w + y)
        }
    };
    let mut best = side;
    let mut best_score = 0.02;
    for step in 0..=distance {
        let x = if side < end { side + step } else { side - step };
        let mut aligned = 0;
        let mut score = 0.;
        let mut count = 0;
        for y in (lo..hi).step_by(((hi - lo) / 128).max(1)) {
            let (a, b) = (pos(x - 1, y), pos(x, y));
            let edge = (0..3).fold(0.0f32, |m, k| m.max((a[k] - b[k]).abs()));
            if edge > 0.023 {
                aligned += 1;
            }
            score += edge.min(0.30);
            count += 1;
        }
        score = score / (count as f32) * (1. - 0.025 * step as f32);
        // When the proposal stops on the *outer* edge of a very thin
        // flat divider, an inner edge may be weaker but still span the
        // complete side. A uniform intervening strip separates the two.
        let divider =
            if step >= 2 && aligned * 10 >= count * 9 && score > 0.03 && x.abs_diff(best) >= 2 {
                let (start, stop) = (best.min(x), best.max(x));
                let base = pos(start, lo);
                (start..stop).all(|k| {
                    (lo..hi).step_by(((hi - lo) / 64).max(1)).all(|y| {
                        let c = pos(k, y);
                        (0..3).all(|i| (c[i] - base[i]).abs() < 0.012)
                    })
                })
            } else {
                false
            };
        if divider || aligned * 5 >= count * 4 && score > best_score {
            best_score = score;
            best = x;
        }
    }
    best
}

/// A model estimates RGB from a scaled JPEG. If that RGB is not actually in
/// the preview, use the nearest supported colour cluster within 12% RMS.
/// The centre of the bin is never used: sample the mean of actual pixels.
fn nearby_colour(img: &ImageF, requested: [u8; 3]) -> Option<[u8; 3]> {
    let target = requested.map(i32::from);
    let sq = |c: [i32; 3]| (0..3).map(|k| (c[k] - target[k]).pow(2)).sum::<i32>();
    let mut bins = std::collections::BTreeMap::new();
    let mut count = 0;
    for i in (0..img.n()).step_by((img.n() / 65_536).max(1)) {
        count += 1;
        let c = img.get(i).map(|v| (v.clamp(0., 1.) * 255.).round() as i32);
        let distance = sq(c);
        if distance <= 3 * 4 * 4 {
            return None;
        }
        if distance > 3 * 30 * 30 {
            continue;
        }
        let (n, sum) = bins.entry(c.map(|v| v / 8)).or_insert((0usize, [0i32; 3]));
        *n += 1;
        for k in 0..3 {
            sum[k] += c[k];
        }
    }
    let threshold = (count / 1000).max(8);
    bins.values()
        .filter(|(n, _)| *n >= threshold)
        .map(|(n, sum)| sum.map(|x| (x + *n as i32 / 2) / (*n as i32)))
        .min_by_key(|&c| sq(c))
        .map(|rgb| rgb.map(|v| v as u8))
}

/// Look for an empty interval in the distance histogram *between* two
/// populated colour clusters. Gradients and natural textures usually have no
/// such gap. Tighten only the model's new, non-inverted range, never the
/// user's existing masks. Published operation logs retain the resolved radius.
fn separated_range(img: &ImageF, sample: [u8; 3], requested: f32) -> Option<f32> {
    if !(5.0..=100.).contains(&requested) {
        return None;
    }
    let mut bins = [0usize; 101];
    let mut total = 0;
    for i in (0..img.n()).step_by((img.n() / 65_536).max(1)) {
        let c = img.get(i);
        let d = (0..3)
            .map(|k| (c[k] - sample[k] as f32 / 255.).powi(2))
            .sum::<f32>();
        let distance = ((d / 3.).sqrt() * 100.).floor() as usize;
        bins[distance.min(100)] += 1;
        total += 1;
    }
    let min_cluster = (total / 250).max(8);
    let max = requested.ceil() as usize;
    let mut mass = 0;
    let mut last = 0;
    for (i, &count) in bins.iter().enumerate().take(max) {
        if count == 0 {
            continue;
        }
        if mass >= min_cluster && i >= last + 5 && bins[i..max].iter().sum::<usize>() >= min_cluster
        {
            return Some(((last + 1 + i) as f32 * 0.5).min(requested));
        }
        mass += count;
        last = i;
    }
    None
}

/// Centre a single automatic healing dab on an isolated blemish, only if
/// the surrounding annulus is nearly uniform. A textured edge or large
/// subject never qualifies. Keep the proposed position when uncertain.
fn spot_center(img: &ImageF, point: [f32; 2], radius: f32) -> Option<[f32; 2]> {
    if !(0.15..=6.).contains(&radius) || point.iter().any(|v| !(0.0..=100.).contains(v)) {
        return None;
    }
    let r = radius * img.w.max(img.h) as f32 * 0.01;
    let (x, y) = (
        point[0] * img.w as f32 * 0.01,
        point[1] * img.h as f32 * 0.01,
    );
    if r < 4.
        || x < 1.4 * r
        || y < 1.4 * r
        || x + 1.4 * r >= img.w as f32
        || y + 1.4 * r >= img.h as f32
    {
        return None;
    }
    let pixel = |a: f32, b: f32| img.get(b as usize * img.w + a as usize);
    let diff = |c: [f32; 3], d: [f32; 3]| (0..3).fold(0f32, |v, k| v.max((c[k] - d[k]).abs()));
    let bg = pixel(x + 1.3 * r, y);
    for i in 0..24 {
        let (s, c) = (std::f32::consts::TAU * i as f32 / 24.).sin_cos();
        if diff(bg, pixel(x + c * r * 1.3, y + s * r * 1.3)) > 0.045 {
            return None;
        }
    }
    let (mut sx, mut sy, mut n) = (0., 0., 0.);
    for j in (y - r).floor() as usize..(y + r).ceil() as usize {
        for i in (x - r).floor() as usize..(x + r).ceil() as usize {
            let (u, v) = (i as f32 + 0.5, j as f32 + 0.5);
            if (u - x).hypot(v - y) > r || diff(bg, pixel(u, v)) < 0.10 {
                continue;
            }
            sx += u;
            sy += v;
            n += 1.;
        }
    }
    if n < 5. || n > r * r * 1.45 {
        return None;
    }
    let (cx, cy) = (sx / n, sy / n);
    if (cx - x).hypot(cy - y) > 0.45 * r || diff(bg, pixel(cx, cy)) < 0.1 {
        return None;
    }
    Some([cx * 100. / img.w as f32, cy * 100. / img.h as f32])
}

pub(super) fn refine(
    img: &ImageF,
    actions: &mut [Call],
    layers: &[crate::local::LocalLayer],
    locked: usize,
) {
    for call in actions {
        let a = &mut call.arguments;
        if call.name == "retouch_spot" && a["mode"] == "heal" {
            if let (Ok([pt]), Some(radius)) = (
                serde_json::from_value::<[[f32; 2]; 1]>(a["points"].clone()),
                a["radius"].as_f64(),
            ) {
                if let Some(center) = spot_center(img, pt, radius as f32) {
                    a["points"] = json!([center]);
                }
            }
            continue;
        }
        if call.name != "grade_region" || !a.is_object() {
            continue;
        }
        let previous = a["index"]
            .as_u64()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| layers.get(i as usize));
        if a["index"].as_u64().is_some_and(|i| (i as usize) <= locked)
            || a["invert"]
                .as_bool()
                .unwrap_or_else(|| previous.is_some_and(|l| l.invert))
        {
            continue;
        }
        if a["shape"] == "color_range"
            || previous.is_some_and(|l| l.shape == crate::local::Shape::ColorRange)
        {
            let sample = if let Some(v) = a.get("sample") {
                serde_json::from_value::<[u8; 3]>(v.clone()).ok()
            } else {
                previous.and_then(|l| l.sample)
            };
            if let Some(sample) = sample {
                let rgb = nearby_colour(img, sample).unwrap_or(sample);
                if rgb != sample {
                    a["sample"] = json!(rgb);
                }
                let radius = a
                    .get("range")
                    .map(|v| v.as_f64().map(|n| n as f32))
                    .unwrap_or_else(|| Some(previous.map_or(15., |l| l.range)));
                if let Some(r) = radius.and_then(|r| separated_range(img, rgb, r)) {
                    a["range"] = json!(r);
                }
            }
            continue;
        }
        if a["shape"] != "rectangle"
            && !previous.is_some_and(|l| l.shape == crate::local::Shape::Rectangle)
        {
            continue;
        }
        let Ok(points) = serde_json::from_value::<[[f32; 2]; 2]>(a["outline"].clone()) else {
            continue;
        };
        if points.iter().flatten().any(|x| !(0.0..=100.).contains(x)) {
            continue;
        }
        let to_pixel = |v: f32, n: usize| ((v * n as f32 / 100.).round() as usize).min(n);
        let [x0, x1] = points.map(|p| to_pixel(p[0], img.w));
        let [y0, y1] = points.map(|p| to_pixel(p[1], img.h));
        let mut result = points;
        for (i, (x, y, bx, by)) in [(x0, y0, x1, y1), (x1, y1, x0, y0)].into_iter().enumerate() {
            let xx = snap(img, true, x, bx, y0.min(y1), y0.max(y1));
            let yy = snap(img, false, y, by, x0.min(x1), x0.max(x1));
            if xx != x {
                result[i][0] = xx as f32 * 100. / img.w as f32;
            }
            if yy != y {
                result[i][1] = yy as f32 * 100. / img.h as f32;
            }
        }
        if result != points {
            a["outline"] = json!(result);
        }
    }
}

/// Measure straight boundaries spanning the central part of a selected region.
/// Useful for architecture, repeated objects, printed grids and edges of a backdrop.
pub(super) fn measure_lines(img: &ImageF, calls: &[Call]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for call in calls
        .iter()
        .filter(|c| c.name == "grade_region" && c.arguments["shape"] == "rectangle")
        .take(3)
    {
        let Ok(p) = serde_json::from_value::<[[f32; 2]; 2]>(call.arguments["outline"].clone())
        else {
            continue;
        };
        for axis in 0..2 {
            let (size, other) = if axis == 0 {
                (img.w, img.h)
            } else {
                (img.h, img.w)
            };
            let mut side = p.map(|q| ((q[axis] * size as f32 / 100.).round() as usize).min(size));
            let mut span =
                p.map(|q| ((q[1 - axis] * other as f32 / 100.).round() as usize).min(other));
            side.sort();
            span.sort();
            if span[1] - span[0] < 10 || side[1] - side[0] < 6 {
                continue;
            }
            let pad = ((side[1] - side[0]) / 2).max(size / 12);
            let at = |x, y| {
                if axis == 0 {
                    img.get(y * img.w + x)
                } else {
                    img.get(x * img.w + y)
                }
            };
            let mut peaks = Vec::<(usize, f32)>::new();
            for x in side[0].saturating_sub(pad).max(1)..(side[1] + pad).min(size) {
                let mut valid = 0;
                let mut strength = 0.;
                for n in 0..24 {
                    let y = span[0] + (span[1] - span[0]) * (n + 4) / 32;
                    let (a, b) = (at(x - 1, y), at(x, y));
                    let delta = (0..3).fold(0.0f32, |m, c| m.max((a[c] - b[c]).abs()));
                    if delta > 0.025 {
                        valid += 1;
                    }
                    strength += delta;
                }
                if valid < 20 {
                    continue;
                }
                if let Some(prev) = peaks.last_mut().filter(|(k, _)| x - *k <= 2) {
                    if strength > prev.1 {
                        *prev = (x, strength);
                    }
                } else {
                    peaks.push((x, strength));
                }
            }
            if peaks.is_empty() || peaks.len() > 24 {
                continue;
            }
            let label = if axis == 0 { "X" } else { "Y" };
            let _ = write!(text, " {label} ");
            for (x, _) in peaks {
                let _ = write!(text, "{:.2}% ", x as f64 * 100. / size as f64);
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_spot_can_be_centred_but_a_busy_boundary_is_ignored() {
        let mut img = ImageF::from_vec(200, 100, vec![0.6; 200 * 100 * 3]);
        for y in 48..52 {
            for x in 98..102 {
                img.set(y * 200 + x, [0.1; 3]);
            }
        }
        let p = spot_center(&img, [49., 50.], 5.).unwrap();
        assert!((p[0] - 50.).abs() < 0.01 && (p[1] - 50.).abs() < 0.01);
        for y in 0..100 {
            for x in 107..200 {
                img.set(y * 200 + x, [0.1; 3]);
            }
        }
        assert!(spot_center(&img, [49., 50.], 5.).is_none());
    }

    #[test]
    fn range_keeps_a_nearby_independent_colour_out_but_preserves_gradients() {
        let mut im = ImageF::new(256, 64);
        let a = [50, 152, 122];
        for i in 0..im.n() {
            im.set(
                i,
                if i % 256 < 128 {
                    a.map(|v| v as f32 / 255.)
                } else {
                    [0.32, 0.44, 0.69]
                },
            );
        }
        let r = separated_range(&im, a, 28.).unwrap();
        assert!(r > 2. && r < 15.);
        assert_eq!(separated_range(&im, a, 6.), None);
        for i in 0..im.n() {
            im.set(i, [(i % 256) as f32 / 255.; 3]);
        }
        assert_eq!(separated_range(&im, [0; 3], 75.), None);
    }

    #[test]
    fn colour_snap_requires_nearby_pixels_and_leaves_supported_colours_untouched() {
        let image = ImageF::from_vec(
            60,
            40,
            [57. / 255., 159. / 255., 128. / 255.].repeat(60 * 40),
        );
        assert_eq!(nearby_colour(&image, [35, 140, 110]), Some([57, 159, 128]));
        assert_eq!(nearby_colour(&image, [240, 32, 8]), None);
        assert_eq!(nearby_colour(&image, [57, 158, 127]), None);
    }
    #[test]
    fn stop_on_inner_edge_of_a_uniform_divider() {
        let mut img = ImageF::from_vec(768, 512, vec![0.59; 768 * 512 * 3]);
        for y in 440..512 {
            for x in 0..768 {
                img.set(
                    y * 768 + x,
                    [if y < 448 {
                        0.21
                    } else {
                        0.08 + 0.055 * (x / 48) as f32
                    }; 3],
                );
            }
        }
        let mut calls = [Call {
            name: "grade_region".into(),
            arguments: json!({"index":1,"shape":"rectangle","outline":[[0,85.94],[12.5,100]],"params":{"exposure":20}}),
        }];
        let mut offset = calls.clone();
        offset[0].arguments["outline"][0][1] = json!(85.0);
        refine(&img, &mut offset, &[], 0);
        assert_eq!(offset[0].arguments["outline"][0][1].as_f64(), Some(87.5));
        refine(&img, &mut calls, &[], 0);
        assert_eq!(calls[0].arguments["outline"][0][1].as_f64(), Some(87.5));
        assert_eq!(calls[0].arguments["outline"][1][0].as_f64(), Some(12.5));
    }
    #[test]
    fn rectangle_snaps_inward_but_does_not_expand_or_touch_inverted_and_manual_shapes() {
        let mut image = ImageF::from_vec(768, 128, vec![0.3; 768 * 128 * 3]);
        for y in 0..128 {
            for x in 96..768 {
                image.set(y * 768 + x, [0.4; 3]);
            }
        }
        let mut ops = vec![Call {
            name: "grade_region".into(),
            arguments: json!({"shape":"rectangle","outline":[[0,0],[13,100]],"params":{"exposure":20}}),
        }];
        assert!(measure_lines(&image, &ops).contains("12.50%"));
        let initial = ops[0].clone();
        refine(&image, &mut ops, &[], 0);
        assert_eq!(ops[0].arguments["outline"][1][0], 12.5);
        let mut cases = vec![initial.clone(), initial.clone(), initial.clone(), initial];
        cases[0].arguments["invert"] = json!(true);
        cases[1].arguments["shape"] = json!("lasso");
        cases[2].arguments["outline"][1][0] = json!(12.0);
        cases[3].arguments["shape"] = json!("ellipse");
        let expected = cases
            .iter()
            .map(|c| c.arguments["outline"].clone())
            .collect::<Vec<_>>();
        refine(&image, &mut cases, &[], 0);
        for (c, v) in cases.iter().zip(expected) {
            assert_eq!(c.arguments["outline"], v);
        }
    }
}

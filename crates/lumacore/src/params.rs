//! The parameter set on the wire format of the original app: the flat map that
//! `getSliderValues()` hands to `applyEffect`, with the original parameter names, so parameters
//! saved by the original app load unchanged. Groups 1 to 13 (retouching that needs the vendor
//! models) are kept verbatim in [Params::other]; groups 14 to 21 are processed by the engine.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    calibration::Calibration,
    camera_raw::Basic,
    curves::{CurveMode, Curves, IDENTITY_POINTS},
    detail::{Denoise, Detail, Sharpen},
    effects::{Effects, Grain},
    grade::{Grade, Wheel},
    hsl::{ColorVals, Hsl},
};

macro_rules! define_params {
    (
        strings: [ $( $(#[$sattr:meta])* $sf:ident @ $sg:literal $(($sflag:ident))? ),* $(,)? ],
        floats:  [ $( $(#[$fattr:meta])* $ff:ident $(| $falias:literal)? = $fdef:literal @ $fg:literal ),* $(,)? ]
    ) => {
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct Params {
            $( $(#[$sattr])* pub $sf: String, )*
            $( $(#[$fattr])* pub $ff: f32, )*
            #[serde(skip_serializing_if = "Vec::is_empty")]
            pub local_layers: Vec<crate::local::LocalLayer>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            pub image_layers: Vec<crate::layers::ImageLayer>,
            /// A measured reference travels with the edit. No pixels or file paths.
            #[serde(skip_serializing_if = "Option::is_none")]
            pub light_profile: Option<crate::lighting::LightProfile>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub color_profile: Option<crate::color_match::Profile>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub smart_grade: Option<crate::looks::Grade>,
            /// Parameters of groups 1 to 13, kept as they are.
            #[serde(flatten)]
            pub other: BTreeMap<String, Value>,
        }

        impl Params {
            /// The defaults of the original app.
            pub fn original() -> Self {
                Self {
                    $( $sf: String::new(), )*
                    $( $ff: $fdef, )*
                    local_layers: Vec::new(),
                    image_layers: Vec::new(),
                    light_profile: None,
                    color_profile: None,
                    smart_grade: None,
                    other: BTreeMap::new(),
                }
            }

            fn is_non_numeric_wire_name(name: &str) -> bool {
                matches!(name, "local_layers" | "image_layers" | "light_profile" | "color_profile" | "smart_grade" | $( stringify!($sf) )|*)
            }

            /// Reads one numeric parameter by its wire name, without going through the JSON map.
            pub fn get_f32(&self, name: &str) -> f32 {
                match name {
                    $( stringify!($ff) $(| $falias)? => self.$ff, )*
                    _ => self.other.get(name).and_then(|v| v.as_f64()).map_or(0.0, |v| v as f32),
                }
            }

            /// Writes one numeric parameter by its wire name, without going through the JSON map.
            /// Returns `false` and leaves the parameters untouched for string and state names.
            pub fn set_f32(&mut self, name: &str, value: f32) -> bool {
                match name {
                    $( stringify!($ff) $(| $falias)? => { self.$ff = value; true } )*
                    _ if Self::is_non_numeric_wire_name(name) => false,
                    _ => {
                        self.other.insert(name.to_string(), serde_json::json!(value));
                        true
                    }
                }
            }

            /// Selective sync copies structured curves/grades as well as numbers.
            /// Missing optional controls must clear previous explicit overrides.
            pub fn sync_groups(&mut self, source:&Self, groups:&[u8]) {
                $( if groups.contains(&$sg) { self.$sf.clone_from(&source.$sf); } )*
                $( if groups.contains(&$fg) { self.$ff=source.$ff; } )*
                if groups.contains(&3) { self.color_profile = source.color_profile; }
                if groups.contains(&20) { self.light_profile.clone_from(&source.light_profile); }
                let allowed=|k:&str|crate::groups::group_of(k).is_some_and(|g|groups.contains(&g));
                self.other.retain(|key,_|!allowed(key));
                for (k,v) in &source.other {
                    if allowed(k) { self.other.insert(k.clone(),v.clone()); }
                }
            }

            fn diff_typed_fields(&self, prev: &Params, processed_only: bool, bump: &mut impl FnMut(u8)) {
                let fdiff = |a: f32, b: f32| a.to_bits() != b.to_bits() && !(a == 0.0 && b == 0.0);
                $(
                    let check_s = define_params!(@scond processed_only $(, $sflag)?);
                    if check_s && self.$sf != prev.$sf {
                        bump($sg);
                    }
                )*
                $(
                    if fdiff(self.$ff, prev.$ff) {
                        bump($fg);
                    }
                )*
            }
        }
    };
    (@scond $processed_only:ident, unprocessed) => { !$processed_only };
    (@scond $processed_only:ident) => { true };
}

define_params! {
    strings: [
        // 14 滤镜
        #[serde(deserialize_with = "deserialize_string_or_number")]
        cube_preset_choice @ 14 (unprocessed),
        user_cube_filename @ 14 (unprocessed),
        // 16 曲线
        curve_rgb_lut @ 16, curve_red_lut @ 16, curve_green_lut @ 16, curve_blue_lut @ 16, curve_state @ 16,
        // 18 颜色分级
        cg_state @ 18,
    ],
    floats: [
        // 14 滤镜
        cube_intensity = 100.0 @ 14,
        // 15 基础调色
        #[serde(rename = "sewen_c", alias = "sewn_c")]
        sewn_c | "sewen_c" = 0.0 @ 15,
        sediao_c = 0.0 @ 15, exposure_c = 0.0 @ 15, brightness_c = 0.0 @ 15, contrast_c = 0.0 @ 15,
        highlight_c = 0.0 @ 15, shadow_c = 0.0 @ 15, white_c = 0.0 @ 15, black_c = 0.0 @ 15,
        natural_saturation_c = 0.0 @ 15, saturation_c = 0.0 @ 15,
        // 17 HSL
        sx_red = 0.0 @ 17, sx_orange = 0.0 @ 17, sx_yellow = 0.0 @ 17, sx_green = 0.0 @ 17,
        sx_light_green = 0.0 @ 17, sx_blue = 0.0 @ 17, sx_purple = 0.0 @ 17, sx_magenta = 0.0 @ 17,
        bhd_red = 0.0 @ 17, bhd_orange = 0.0 @ 17, bhd_yellow = 0.0 @ 17, bhd_green = 0.0 @ 17,
        bhd_light_green = 0.0 @ 17, bhd_blue = 0.0 @ 17, bhd_purple = 0.0 @ 17, bhd_magenta = 0.0 @ 17,
        md_red = 0.0 @ 17, md_orange = 0.0 @ 17, md_yellow = 0.0 @ 17, md_green = 0.0 @ 17,
        md_light_green = 0.0 @ 17, md_blue = 0.0 @ 17, md_purple = 0.0 @ 17, md_magenta = 0.0 @ 17,
        // 18 颜色分级
        cg_blend = 50.0 @ 18, cg_balance = 0.0 @ 18,
        cg_shadows_h = 0.0 @ 18, cg_shadows_s = 0.0 @ 18, cg_shadows_l = 50.0 @ 18,
        cg_midtones_h = 0.0 @ 18, cg_midtones_s = 0.0 @ 18, cg_midtones_l = 50.0 @ 18,
        cg_highlights_h = 0.0 @ 18, cg_highlights_s = 0.0 @ 18, cg_highlights_l = 50.0 @ 18,
        cg_global_h = 0.0 @ 18, cg_global_s = 0.0 @ 18, cg_global_l = 50.0 @ 18,
        // 19 细节
        detail_texture = 0.0 @ 19, detail_moire = 0.0 @ 19,
        detail_sharp_amount = 0.0 @ 19, detail_sharp_radius = 10.0 @ 19,
        detail_sharp_detail = 25.0 @ 19, detail_sharp_mask = 0.0 @ 19,
        detail_noise_luminance = 0.0 @ 19, detail_noise_detail = 50.0 @ 19,
        detail_noise_contrast = 0.0 @ 19, detail_noise_color = 0.0 @ 19,
        detail_noise_smoothness = 50.0 @ 19,
        // 20 效果
        light_strength = 0.0 @ 20,
        light_angle = 120.0 @ 20,
        light_elevation = 45.0 @ 20,
        light_warmth = 0.0 @ 20,
        light_softness = 36.0 @ 20,
        light_glow = 0.0 @ 20,
        light_glow_radius = 40.0 @ 20,
        light_glow_threshold = 62.0 @ 20,
        light_clarity = 0.0 @ 20,
        light_dehaze = 0.0 @ 20,
        light_defog = 0.0 @ 20,
        light_vignette = 0.0 @ 20,
        light_recover = 0.0 @ 20,
        face_light_strength = 0.0 @ 20,
        face_light_angle = 135.0 @ 20,
        face_light_warmth = 0.0 @ 20,
        face_light_softness = 55.0 @ 20,
        face_light_forehead = 65.0 @ 20,
        face_light_orbit = 85.0 @ 20,
        face_light_nose = 50.0 @ 20,
        face_light_cheek = 100.0 @ 20,
        face_light_chin = 60.0 @ 20,
        face_light_eye = 0.0 @ 20,
        subject_light_strength = 0.0 @ 20,
        subject_light_warmth = 0.0 @ 20,
        background_light_strength = 0.0 @ 20,
        background_light_warmth = 0.0 @ 20,
        subject_background_feather = 35.0 @ 20,
        light_balance = 0.0 @ 20,
        light_match_strength = 0.0 @ 20,
        light_match_warmth = 0.0 @ 20,
        light_match_direction = 45.0 @ 20,
        light_match_regions = 0.0 @ 20,
        effects_grain_amount = 0.0 @ 20, effects_grain_size = 25.0 @ 20, effects_grain_roughness = 50.0 @ 20,
        // 21 校准
        cal_red_hue = 0.0 @ 21, cal_red_sat = 0.0 @ 21,
        cal_green_hue = 0.0 @ 21, cal_green_sat = 0.0 @ 21,
        cal_blue_hue = 0.0 @ 21, cal_blue_sat = 0.0 @ 21,
    ]
}

/// Reads a wire value that the original app may send as a string or as a number.
/// Strings are kept verbatim, integers and floats become their decimal text, `null` is empty.
pub fn deserialize_string_or_number<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};
    use std::fmt;

    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = String;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a string, a number or null")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> {
            Ok(v)
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_unit<E: de::Error>(self) -> Result<String, E> {
            Ok(String::new())
        }
        fn visit_none<E: de::Error>(self) -> Result<String, E> {
            Ok(String::new())
        }
        fn visit_some<D2>(self, d: D2) -> Result<String, D2::Error>
        where
            D2: serde::Deserializer<'de>,
        {
            d.deserialize_any(V)
        }
    }
    deserializer.deserialize_any(V)
}

impl Params {
    /// The wire map the original app expects on apply, with the capture-only fields removed.
    /// `image_id` and `epoch` belong to the capture, not to the edit: replaying a stale `epoch`
    /// makes the original silently drop the second photo of a batch.
    pub fn for_native_apply(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut map = match serde_json::to_value(self) {
            Ok(serde_json::Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        };
        map.remove("image_id");
        map.remove("epoch");
        map.remove("local_layers");
        map.remove("light_profile");
        map.remove("color_profile");
        map.remove("smart_grade");
        map.remove("image_layers");
        map.remove("detail_texture");
        map.remove("detail_moire");
        map.remove("bg_depth_blur");
        for key in crate::bg::LENS_KEYS { map.remove(*key); }
        for key in crate::portrait::KEYS { map.remove(*key); }
        map.retain(|key, _| !crate::lighting::is_control(key));
        map
    }
}

impl Default for Params {
    fn default() -> Self {
        Self::original()
    }
}

/// Group 16 as it arrives: the editor state, or only the finished tables.
#[derive(Clone, Debug, PartialEq)]
pub enum Curves16 {
    State(Curves),
    /// master, red, green, blue; whole numbers on the 0..255 scale
    Tables([Vec<f32>; 4]),
}

fn number(v: &Value, what: &str) -> Result<f32, String> {
    v.as_f64().map(|x| x as f32).ok_or_else(|| format!("{what} is not a number"))
}

fn pair(v: &Value, what: &str) -> Result<[f32; 2], String> {
    let a = v.as_array().filter(|a| a.len() == 2).ok_or_else(|| format!("{what} is not an [x, y] pair"))?;
    Ok([number(&a[0], what)?, number(&a[1], what)?])
}

/// The curve tables as the original serialises them: rounded, clamped to 0..255, joined by commas.
pub fn lut_string(table: &[f32]) -> String {
    table.iter().map(|v| v.round().clamp(0.0, 255.0) as u8).map(|v| v.to_string()).collect::<Vec<_>>().join(",")
}

fn parse_lut_string(s: &str, what: &str) -> Result<Vec<f32>, String> {
    let t = s.trim();
    if t.is_empty() {
        return Ok((0..256).map(|i| i as f32).collect());
    }
    let out: Result<Vec<f32>, String> =
        t.split(',').map(|p| p.trim().parse::<f32>().map_err(|_| format!("{what}: {:?} is not a number", p.trim()))).collect();
    let out = out?;
    if out.len() != 256 {
        return Err(format!("{what} has {} entries, expected 256", out.len()));
    }
    Ok(out)
}

impl Params {
    pub fn basic(&self) -> Basic {
        Basic {
            temp: self.sewn_c,
            tint: self.sediao_c,
            exposure: self.exposure_c,
            brightness: self.brightness_c,
            contrast: self.contrast_c,
            highlights: self.highlight_c,
            shadows: self.shadow_c,
            whites: self.white_c,
            blacks: self.black_c,
            saturation: self.saturation_c,
            vibrance: self.natural_saturation_c,
        }
    }

    pub fn hsl(&self) -> Hsl {
        Hsl {
            hue: ColorVals {
                red: self.sx_red,
                orange: self.sx_orange,
                yellow: self.sx_yellow,
                green: self.sx_green,
                light_green: self.sx_light_green,
                blue: self.sx_blue,
                purple: self.sx_purple,
                magenta: self.sx_magenta,
            },
            sat: ColorVals {
                red: self.bhd_red,
                orange: self.bhd_orange,
                yellow: self.bhd_yellow,
                green: self.bhd_green,
                light_green: self.bhd_light_green,
                blue: self.bhd_blue,
                purple: self.bhd_purple,
                magenta: self.bhd_magenta,
            },
            lum: ColorVals {
                red: self.md_red,
                orange: self.md_orange,
                yellow: self.md_yellow,
                green: self.md_green,
                light_green: self.md_light_green,
                blue: self.md_blue,
                purple: self.md_purple,
                magenta: self.md_magenta,
            },
        }
    }

    /// The colour grade from `cg_state` when it is there, otherwise from the flat values, which
    /// is how the original panel feeds the request.
    pub fn grade(&self) -> Result<Grade, String> {
        if self.cg_state.trim().is_empty() {
            let w = |h, s, l| Wheel { h, s, l };
            return Ok(Grade {
                shadows: w(self.cg_shadows_h, self.cg_shadows_s, self.cg_shadows_l),
                midtones: w(self.cg_midtones_h, self.cg_midtones_s, self.cg_midtones_l),
                highlights: w(self.cg_highlights_h, self.cg_highlights_s, self.cg_highlights_l),
                global: w(self.cg_global_h, self.cg_global_s, self.cg_global_l),
                blending: self.cg_blend,
                balance: self.cg_balance,
            });
        }
        let v: Value = serde_json::from_str(&self.cg_state).map_err(|e| format!("cg_state: {e}"))?;
        let colors = v.get("colors").cloned().unwrap_or(Value::Null);
        let field = |region: &str, k: &str, d: f32| -> Result<f32, String> {
            match colors.get(region).and_then(|r| r.get(k)) {
                None | Some(Value::Null) => Ok(d),
                Some(x) => number(x, &format!("cg_state colors.{region}.{k}")),
            }
        };
        let wheel = |region: &str| -> Result<Wheel, String> {
            Ok(Wheel { h: field(region, "h", 0.0)?, s: field(region, "s", 0.0)?, l: field(region, "l", 50.0)? })
        };
        let top = |k: &str, d: f32| -> Result<f32, String> {
            match v.get(k) {
                None | Some(Value::Null) => Ok(d),
                Some(x) => number(x, &format!("cg_state {k}")),
            }
        };
        Ok(Grade {
            shadows: wheel("shadows")?,
            midtones: wheel("midtones")?,
            highlights: wheel("highlights")?,
            global: wheel("global")?,
            blending: top("blend", 50.0)?,
            balance: top("balance", 0.0)?,
        })
    }

    /// Group 16: the editor state when it is there (the original restores the panel from it),
    /// otherwise the finished tables.
    pub fn curves(&self) -> Result<Option<Curves16>, String> {
        if !self.curve_state.trim().is_empty() {
            let v: Value = serde_json::from_str(&self.curve_state).map_err(|e| format!("curve_state: {e}"))?;
            let points = |channel: &str| -> Result<Vec<[f32; 2]>, String> {
                let what = format!("curve_state points.{channel}");
                match v.get("points").and_then(|p| p.get(channel)) {
                    None | Some(Value::Null) => Ok(IDENTITY_POINTS.to_vec()),
                    Some(Value::Array(a)) => a.iter().map(|p| pair(p, &what)).collect(),
                    Some(_) => Err(format!("{what} is not a list")),
                }
            };
            let slider = |k: &str| v.get("parametric").and_then(|p| p.get(k)).and_then(Value::as_f64).map_or(0.0, |x| x as f32);
            let mode = match v.get("mode").and_then(Value::as_str) {
                Some("point") => CurveMode::Point,
                _ => CurveMode::Parametric,
            };
            return Ok(Some(Curves16::State(Curves {
                mode,
                highlights: slider("highlights"),
                lights: slider("lights"),
                darks: slider("darks"),
                shadows: slider("shadows"),
                rgb: points("rgb")?,
                red: points("red")?,
                green: points("green")?,
                blue: points("blue")?,
            })));
        }
        let tables = [
            parse_lut_string(&self.curve_rgb_lut, "curve_rgb_lut")?,
            parse_lut_string(&self.curve_red_lut, "curve_red_lut")?,
            parse_lut_string(&self.curve_green_lut, "curve_green_lut")?,
            parse_lut_string(&self.curve_blue_lut, "curve_blue_lut")?,
        ];
        let identity = (0..256).map(|i| i as f32).collect::<Vec<_>>();
        let is_identity = tables.iter().all(|t| *t == identity);
        Ok((!is_identity).then_some(Curves16::Tables(tables)))
    }

    pub fn detail(&self) -> Detail {
        Detail {
            sharpen: Sharpen {
                amount: self.detail_sharp_amount,
                radius: self.detail_sharp_radius,
                detail: self.detail_sharp_detail,
                masking: self.detail_sharp_mask,
            },
            denoise: Denoise {
                luminance: self.detail_noise_luminance,
                luminance_detail: self.detail_noise_detail,
                luminance_contrast: self.detail_noise_contrast,
                color: self.detail_noise_color,
                color_smoothness: self.detail_noise_smoothness,
            },
        }
    }

    pub fn effects(&self) -> Effects {
        Effects { grain: Grain { amount: self.effects_grain_amount, size: self.effects_grain_size, roughness: self.effects_grain_roughness } }
    }

    pub fn calibration(&self) -> Calibration {
        Calibration {
            red_hue: self.cal_red_hue,
            green_hue: self.cal_green_hue,
            blue_hue: self.cal_blue_hue,
            red_sat: self.cal_red_sat,
            green_sat: self.cal_green_sat,
            blue_sat: self.cal_blue_sat,
        }
    }

    /// The flat map as the original sends it (every parameter, at its default when not set).

    pub fn to_map(&self) -> BTreeMap<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m.into_iter().collect(),
            _ => BTreeMap::new(),
        }
    }

    /// The smallest group among the parameters that differ from `prev`; None when none does.
    pub fn changed_group(&self, prev: &Params) -> Option<u8> {
        self.changed_group_from(prev, false)
    }

    /// The same, counting only the groups this engine processes (see groups::PROCESSED).
    pub fn changed_processed_group(&self, prev: &Params) -> Option<u8> {
        self.changed_group_from(prev, true)
    }

    fn changed_group_from(&self, prev: &Params, processed_only: bool) -> Option<u8> {
        let mut min_group: Option<u8> = None;
        let mut bump = |g: u8| {
            if !processed_only || crate::groups::PROCESSED.contains(&g) {
                min_group = Some(min_group.map_or(g, |cur| cur.min(g)));
            }
        };
        let val_eq = |a: Option<&Value>, b: Option<&Value>| match (a, b) {
            (None, None) => true,
            (Some(x), Some(y)) => match (x.as_f64(), y.as_f64()) {
                (Some(xf), Some(yf)) => xf == yf,
                _ => x == y,
            },
            (Some(x), None) | (None, Some(x)) => x.as_f64().is_some_and(|xf| xf == 0.0),
        };
        for k in self.other.keys().chain(prev.other.keys()) {
            if processed_only && crate::groups::INERT.contains(&k.as_str()) {
                continue;
            }
            // A missing slider can have a nonzero default (opacity, focus,
            // skin detail). Zero is then an edit, including on undo.
            if self.other.contains_key(k) != prev.other.contains_key(k)
                && val_eq(self.other.get(k), prev.other.get(k))
                && crate::spec::get(k).is_some_and(|s| s.default != 0.) {
                // Only override the legacy missing-vs-zero rule when a zero
                // can change the result. Explicit nonzero edits still count.
                if matches!(k.as_str(), "Remove_acne" | "Remove_freckles" | "Remove_moles")
                    && self.get_f32("Remove_freckles_and_acne") <= 0.
                    && prev.get_f32("Remove_freckles_and_acne") <= 0. {
                    continue;
                }
                if let Some(g) = crate::groups::group_of(k) { bump(g); }
                continue;
            }
            if !val_eq(self.other.get(k), prev.other.get(k)) {
                if let Some(g) = crate::groups::group_of(k) {
                    bump(g);
                }
            }
        }
        self.diff_typed_fields(prev, processed_only, &mut bump);
        if self.color_profile != prev.color_profile { bump(3); }
        if self.light_profile != prev.light_profile { bump(20); }
        if self.local_layers != prev.local_layers || self.image_layers != prev.image_layers || self.smart_grade != prev.smart_grade {
            bump(crate::groups::LOCAL_ADJUSTMENTS);
        }
        min_group
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: usize, h: usize) -> crate::image::ImageF {
        let mut img = crate::image::ImageF::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.set(y * w + x, [x as f32 / w as f32, y as f32 / h as f32, 0.5]);
            }
        }
        img
    }

    #[test]
    fn zero_focus_coordinates_differ_from_unset_on_edit_and_reset() {
        for key in ["bg_focus_x","bg_focus_y","bg_focus_width","bg_focus_feather"] {
            let mut next=Params::default();
            next.set_f32(key,0.);
            assert_eq!(next.changed_processed_group(&Params::default()),Some(4));
            assert_eq!(Params::default().changed_processed_group(&next),Some(4));
        }
    }

    #[test]
    fn get_set_f32_matches_wire_map_for_all_numeric_keys() {
        let base = Params::original();
        let map = base.to_map();
        const V: f32 = 37.5;
        let mut numeric = 0usize;
        let mut refused = 0usize;
        for (_, names) in crate::groups::GROUPS {
            for name in *names {
                // get: identical to reading the serialised wire map
                let wire = map.get(*name).and_then(|v| v.as_f64()).map_or(0.0, |v| v as f32);
                assert_eq!(
                    base.get_f32(name).to_bits(),
                    wire.to_bits(),
                    "get_f32 differs from the wire map for {name}"
                );

                // set: identical to the old map round trip
                let mut via_map = base.clone();
                let mut m = via_map.to_map();
                m.insert((*name).to_string(), serde_json::json!(V));
                let map_ok = serde_json::from_value::<Params>(serde_json::Value::Object(
                    m.into_iter().collect(),
                ))
                .map(|next| {
                    via_map = next;
                })
                .is_ok();

                let mut via_typed = base.clone();
                let typed_ok = via_typed.set_f32(name, V);

                // `cube_preset_choice` now also accepts a number at the deserialisation layer,
                // but it stays a string field: `set_f32` must keep refusing it.
                let is_string_field = Params::is_non_numeric_wire_name(name);
                if is_string_field {
                    assert!(!typed_ok, "set_f32 must refuse the string/state field {name}");
                    assert_eq!(
                        via_typed.to_map(),
                        base.to_map(),
                        "set_f32 polluted the string/state field {name}"
                    );
                    refused += 1;
                } else if map_ok {
                    assert!(typed_ok, "set_f32 refused {name} but the wire map accepted it");
                    assert_eq!(
                        via_typed.to_map(),
                        via_map.to_map(),
                        "set_f32 and the wire map disagree for {name}"
                    );
                    numeric += 1;
                } else {
                    assert!(!typed_ok, "set_f32 accepted {name} but the wire map refused it");
                    assert_eq!(
                        via_typed.to_map(),
                        base.to_map(),
                        "set_f32 polluted {name} although it returned false"
                    );
                    refused += 1;
                }
            }
        }
        assert!(numeric > 100, "numeric coverage too small: {numeric}");
        assert!(refused > 0, "no string/state name was exercised");
    }

    #[test]
    fn cube_preset_choice_accepts_numbers_strings_and_null() {
        for (json, expected) in [
            ("0", "0"),
            ("\"0\"", "0"),
            ("\"1.日系薄荷色\"", "1.日系薄荷色"),
            ("null", ""),
            ("3", "3"),
            ("1.5", "1.5"),
        ] {
            let text = format!("{{\"cube_preset_choice\":{json}}}");
            let parsed: Params = serde_json::from_str(&text)
                .unwrap_or_else(|e| panic!("{text} must parse, got {e}"));
            assert_eq!(parsed.cube_preset_choice, expected, "for {json}");
        }
        // The string field is still protected from the typed writer.
        let mut p = Params::default();
        assert!(!p.set_f32("cube_preset_choice", 1.0));
        assert_eq!(p.cube_preset_choice, "");
    }

    #[test]
    fn for_native_apply_strips_image_id_and_epoch_but_keeps_the_rest() {
        let mut p = Params::default();
        p.exposure_c = 12.0;
        p.other.insert("image_id".into(), serde_json::json!("capture-1"));
        p.other.insert("epoch".into(), serde_json::json!(12345));

        let out = p.for_native_apply();
        assert!(!out.contains_key("image_id"), "image_id must never be replayed");
        assert!(!out.contains_key("epoch"), "epoch must never be replayed");
        assert_eq!(out.get("exposure_c").and_then(|v| v.as_f64()), Some(12.0));
        assert!(out.contains_key("cube_intensity"));
        assert!(out.contains_key("curve_state"));
    }

    #[test]
    fn reference_params_file_parses_when_present() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/reference-params.json");
        if !path.is_file() {
            return;
        }
        let text = std::fs::read_to_string(&path).expect("read reference params");
        let parsed: Params = serde_json::from_str(&text).expect("reference params must parse");
        assert!(parsed.for_native_apply().contains_key("exposure_c"));
    }

    #[test]
    fn defaults_are_identity_and_round_trip() {
        let p = Params::default();
        assert!(p.basic().is_identity());
        assert!(p.hsl().is_identity());
        assert!(p.grade().unwrap().is_identity());
        assert!(p.curves().unwrap().is_none());
        assert!(p.detail().is_identity());
        assert!(p.effects().is_identity());
        assert!(p.calibration().is_identity());
        let text = serde_json::to_string(&p).unwrap();
        let back: Params = serde_json::from_str(&text).unwrap();
        assert_eq!(back, p);
        assert!(text.contains("\"cube_intensity\":100.0"));
        assert!(text.contains("\"cg_shadows_l\":50.0"));
        assert_eq!(p.changed_group(&Params::default()), None);
    }

    #[test]
    fn partial_maps_of_the_original_format_load_and_keep_unknown_groups() {
        let text = r#"{"exposure_c": 0.5, "sewn_c": -12, "natural_saturation_c": 20, "sx_red": -30,
            "cg_midtones_h": 200, "cg_midtones_s": 25, "detail_sharp_amount": 80, "effects_grain_amount": 40,
            "cal_blue_sat": 10, "Remove_acne": 60, "lique_version": 2, "cube_intensity": 70}"#;
        let p: Params = serde_json::from_str(text).unwrap();
        assert_eq!(p.basic().exposure, 0.5);
        assert_eq!(p.basic().temp, -12.0);
        assert_eq!(p.basic().vibrance, 20.0);
        assert_eq!(p.hsl().hue.red, -30.0);
        assert_eq!(p.grade().unwrap().midtones.h, 200.0);
        assert_eq!(p.grade().unwrap().blending, 50.0);
        assert_eq!(p.detail().sharpen.amount, 80.0);
        assert_eq!(p.effects().grain.amount, 40.0);
        assert_eq!(p.calibration().blue_sat, 10.0);
        assert_eq!(p.cube_intensity, 70.0);
        assert_eq!(p.other["Remove_acne"], Value::from(60));
        assert_eq!(p.other["lique_version"], Value::from(2));
        let round: Params = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(round, p);
    }

    #[test]
    fn curve_state_and_curve_tables_describe_the_same_curves() {
        let state = r#"{"mode":"point","channel":"rgb","parametric":{"highlights":40,"lights":-25,"darks":60,"shadows":-80},
            "points":{"rgb":[[0,0],[64,90],[128,100],[255,230]],"red":[[0,0],[255,255]],"green":[[0,0],[255,255]],"blue":[[0,20],[255,245]]}}"#;
        let from_state = Params { curve_state: state.into(), ..Default::default() };
        let Curves16::State(c) = from_state.curves().unwrap().unwrap() else { panic!("expected the editor state") };
        let tables = c.luts().unwrap();
        let from_tables = Params {
            curve_rgb_lut: lut_string(&tables[0]),
            curve_red_lut: lut_string(&tables[1]),
            curve_green_lut: lut_string(&tables[2]),
            curve_blue_lut: lut_string(&tables[3]),
            ..Default::default()
        };
        assert_eq!(from_tables.curves().unwrap(), Some(Curves16::Tables(tables.clone())));
        let img = gradient(24, 16);
        assert_eq!(
            crate::engine::apply_group(16, &img, &from_state, None, 1.0).unwrap().unwrap().data,
            crate::engine::apply_group(16, &img, &from_tables, None, 1.0).unwrap().unwrap().data
        );
        // identity tables alone mean no curve work
        let flat = lut_string(&(0..256).map(|i| i as f32).collect::<Vec<_>>());
        let identity = Params { curve_rgb_lut: flat.clone(), curve_red_lut: flat.clone(), curve_green_lut: flat.clone(), curve_blue_lut: flat, ..Default::default() };
        assert!(identity.curves().unwrap().is_none());
        let bad = Params { curve_rgb_lut: "1,2,3".into(), ..Default::default() };
        assert!(bad.curves().is_err());
        assert_eq!(lut_string(&tables[0]).split(',').count(), 256);
    }

    #[test]
    fn colour_grade_state_overrides_the_flat_values() {
        let state = r#"{"colors":{"shadows":{"h":210,"s":30,"l":45},"midtones":{"h":60,"s":10,"l":50},"highlights":{"h":0,"s":0,"l":50},"global":{"h":0,"s":0,"l":50}},"blend":25,"balance":-30}"#;
        let p = Params { cg_state: state.into(), cg_blend: 90.0, ..Default::default() };
        let g = p.grade().unwrap();
        assert_eq!((g.shadows.h, g.shadows.s, g.shadows.l), (210.0, 30.0, 45.0));
        assert_eq!((g.blending, g.balance), (25.0, -30.0));
        assert!(!g.is_identity());
        assert!(Params { cg_state: "{not json".into(), ..Default::default() }.grade().is_err());
    }

    #[test]
    fn changed_group_is_the_smallest_group_that_differs() {
        let base = Params::default();
        let one = Params { exposure_c: 1.0, ..Default::default() };
        assert_eq!(one.changed_group(&base), Some(15));
        let two = Params { exposure_c: 1.0, effects_grain_amount: 10.0, sx_blue: 5.0, ..Default::default() };
        assert_eq!(two.changed_group(&one), Some(17));
        let mut version = base.clone();
        version.other.insert("lique_version".into(), Value::from(2));
        assert_eq!(version.changed_group(&base), Some(13));
        assert_eq!(version.changed_processed_group(&base), None, "group 13 alone recomputes nothing");
        let mut spot = base.clone();
        spot.other.insert("Remove_acne".into(), Value::from(40));
        assert_eq!(spot.changed_processed_group(&base), Some(1));
        let mut zero = base.clone();
        zero.other.insert("Remove_acne".into(), Value::from(0));
        assert_eq!(zero.changed_group(&base), None, "master disabled");
        let mut active = base.clone();
        active.set_f32("Remove_freckles_and_acne", 50.);
        zero.set_f32("Remove_freckles_and_acne", 50.);
        assert_eq!(zero.changed_processed_group(&active), Some(1), "Remove_acne defaults to 100");
        for (key, group) in [("idphoto_opacity", 4), ("High_frequency_abrasion", 2)] {
            let mut edit = base.clone();
            edit.set_f32(key, 0.);
            assert_eq!(edit.changed_processed_group(&base), Some(group));
            assert_eq!(base.changed_processed_group(&edit), Some(group));
        }
        let mut unedited = base.clone();
        unedited.set_f32("remove_red_eyes", 0.);
        assert_eq!(unedited.changed_processed_group(&base), None);
    }
}

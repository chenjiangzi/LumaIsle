//! Standard XMP interchange. Parse only named RDF properties, never resolve
//! external resources, and merge only explicitly supplied edit fields.
use crate::{
    crop::Crop,
    params::{Curves16, Params},
    project::Project,
    raw::Settings,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
use xml::reader::{EventReader, XmlEvent};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const CRS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const PS: &str = "http://ns.adobe.com/photoshop/1.0/";
const EXIF: &str = "http://ns.adobe.com/exif/1.0/";
const LR: &str = "http://ns.adobe.com/lightroom/1.0/";
const LIMIT: usize = 16 * 1024 * 1024;
type Tags = BTreeMap<String, Vec<String>>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Metadata {
    pub title: String,
    pub creator: String,
    pub description: String,
    pub copyright: String,
    pub keywords: Vec<String>,
    pub hierarchical: Vec<String>,
    pub city: String,
    pub country: String,
    pub collection: Vec<String>,
    pub rejected: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub captured: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordinates: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub customer_note: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub job: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client: String,
}
impl Metadata {
    pub fn empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    tags: Tags,
    pub ignored: Vec<String>,
}
/// Adjust a camera wall-clock timestamp without changing its UTC offset.
/// Daylight-saving guesses would corrupt photos made on travel.
pub fn shift_time(value: &str, seconds: i64) -> Result<String, String> {
    use chrono::{DateTime, NaiveDateTime, SecondsFormat, TimeDelta};
    let delta = TimeDelta::try_seconds(seconds).ok_or("时间偏移超出范围")?;
    if let Ok(t) = DateTime::parse_from_rfc3339(value.trim()) {
        let next = t.checked_add_signed(delta).ok_or("调整后时间超出范围")?;
        return Ok(next.to_rfc3339_opts(SecondsFormat::AutoSi, true));
    }
    for fmt in [
        "%Y:%m:%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(value.trim(), fmt) {
            return Ok(t
                .checked_add_signed(delta)
                .ok_or("调整后时间超出范围")?
                .format("%Y-%m-%dT%H:%M:%S%.f")
                .to_string());
        }
    }
    Err("时间格式无效，示例 2024-10-19T08:30:00".into())
}
fn coordinate(value: &str, lat: bool) -> Result<f64, String> {
    let t = value.trim();
    let bad = "GPS 坐标格式或数值无效";
    let positive = if lat { 'N' } else { 'E' };
    let negative = if lat { 'S' } else { 'W' };
    let limit = if lat { 90. } else { 180. };
    let mut sign = 1.;
    let tail = t.chars().last().ok_or(bad)?.to_ascii_uppercase();
    let value = if tail == positive || tail == negative {
        if tail == negative {
            sign = -1.;
        }
        let nums = t[..t.len() - 1]
            .split(',')
            .map(|s| s.trim().parse::<f64>().map_err(|_| bad))
            .collect::<Result<Vec<_>, _>>()?;
        if nums.len() > 3 || nums[0] < 0. || nums.iter().skip(1).any(|n| !(0.0..60.).contains(n)) {
            return Err(bad.into());
        }
        (nums[0]
            + nums.get(1).copied().unwrap_or(0.) / 60.
            + nums.get(2).copied().unwrap_or(0.) / 3600.)
            * sign
    } else {
        t.parse().map_err(|_| bad)?
    };
    if !value.is_finite() || value.abs() > limit {
        return Err(bad.into());
    }
    Ok(value)
}
fn write_coordinate(v: f64, lat: bool) -> Result<String, String> {
    if !v.is_finite() || v.abs() > if lat { 90. } else { 180. } {
        return Err("GPS 坐标超出范围".into());
    }
    let dir = match (lat, v < 0.) {
        (true, true) => 'S',
        (true, false) => 'N',
        (false, true) => 'W',
        (false, false) => 'E',
    };
    let scaled = (v.abs() * 60. * 1e8).round() as u64;
    Ok(format!(
        "{},{:.8}{}",
        scaled / 6_000_000_000,
        (scaled % 6_000_000_000) as f64 / 1e8,
        dir
    ))
}

pub fn sidecar_path(source: &Path) -> PathBuf {
    source.with_extension("xmp")
}
pub fn for_copy(source: &Path, copy: u32) -> PathBuf {
    if copy == 0 {
        return sidecar_path(source);
    }
    source.with_file_name(format!(
        "{}-V{copy}.xmp",
        source.file_stem().unwrap_or_default().to_string_lossy()
    ))
}

fn known(uri: Option<&str>, local: &str) -> Option<String> {
    let prefix = match uri? {
        CRS => "crs",
        DC => "dc",
        XMP => "xmp",
        PS => "ps",
        EXIF => "exif",
        LR => "lr",
        _ => return None,
    };
    Some(format!("{prefix}:{local}"))
}
fn insert(tags: &mut Tags, key: &str, text: &str) -> Result<(), String> {
    if text.len() > 65536 || tags.len() > 1024 {
        return Err("XMP 属性过多或过长".into());
    }
    let list = tags.entry(key.to_owned()).or_default();
    if list.len() >= 4096 {
        return Err("XMP 列表过长".into());
    }
    list.push(text.trim().to_owned());
    Ok(())
}

pub fn read(path: &Path) -> Result<Edit, String> {
    let mut buf = Vec::new();
    File::open(path)
        .and_then(|f| f.take((LIMIT + 1) as u64).read_to_end(&mut buf))
        .map_err(|e| format!("无法读取旁车，{e}"))?;
    if buf.len() > LIMIT {
        return Err("旁车文件超过 16 MiB".into());
    }
    let text = std::str::from_utf8(&buf)
        .map_err(|_| "只支持 UTF-8 XMP。二进制 ACR 中的蒙版需要原应用读取")?;
    parse(text)
}

pub fn parse(text: &str) -> Result<Edit, String> {
    if text.len() > LIMIT || text.contains("<!DOCTYPE") || text.contains("<!ENTITY") {
        return Err("不支持带文档类型、外部实体或过大的 XMP".into());
    }
    let mut tags = Tags::new();
    let mut stack: Vec<(Option<String>, String, bool)> = Vec::new();
    let mut rdf = false;
    let mut description = 0;
    for ev in EventReader::from_str(text.trim_start_matches('\u{feff}')) {
        match ev.map_err(|e| format!("XMP XML 格式错误，{e}"))? {
            XmlEvent::StartElement {
                name, attributes, ..
            } => {
                let ns = name.namespace.as_deref();
                let local = name.local_name.as_str();
                if stack.len() > 48 {
                    return Err("XMP 嵌套过深".into());
                }
                if ns == Some(RDF) && local == "RDF" {
                    rdf = true;
                }
                if ns == Some(RDF) && local == "Description" && description == 0 {
                    description = stack.len() + 1;
                    for a in &attributes {
                        if let Some(k) = known(a.name.namespace.as_deref(), &a.name.local_name) {
                            insert(&mut tags, &k, &a.value)?;
                        }
                    }
                }
                let key = if description > 0 && stack.len() == description {
                    known(ns, local)
                } else if ns == Some(RDF)
                    && local == "li"
                    && description > 0
                    && stack.len() <= description + 2
                {
                    stack.get(description).and_then(|v| v.0.clone())
                } else {
                    None
                };
                let primary = attributes
                    .iter()
                    .any(|a| a.name.local_name == "lang" && a.value == "x-default");
                stack.push((key, String::new(), primary));
            }
            XmlEvent::Characters(s) | XmlEvent::CData(s) => {
                if let Some((Some(_), v, _)) = stack.last_mut() {
                    v.push_str(&s);
                }
            }
            XmlEvent::EndElement { .. } => {
                if stack.len() == description {
                    description = 0;
                }
                if let Some((Some(k), v, primary)) = stack.pop() {
                    if !v.trim().is_empty() {
                        insert(&mut tags, &k, &v)?;
                        if primary {
                            tags.get_mut(&k).unwrap().rotate_right(1);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if !rdf || tags.is_empty() {
        return Err("没有找到 XMP 照片信息或相机参数".into());
    }
    Edit::from_tags(tags)
}

// Adobe values to LumaIsle slider units. Exposure is handled separately
// because RAW has an independent linear EV stage.
fn fields() -> Vec<(String, String, f32, f32)> {
    let mut data = Vec::new();
    let mut add = |name: &str, key: &str, scale, offset| {
        data.push((name.to_owned(), key.to_owned(), scale, offset))
    };
    for (name, key) in [
        ("Contrast2012", "contrast_c"),
        ("Highlights2012", "highlight_c"),
        ("Shadows2012", "shadow_c"),
        ("Whites2012", "white_c"),
        ("Blacks2012", "black_c"),
        ("Saturation", "saturation_c"),
        ("Vibrance", "natural_saturation_c"),
        ("Texture", "detail_texture"),
        ("Clarity2012", "light_clarity"),
        ("Dehaze", "light_dehaze"),
        ("Sharpness", "detail_sharp_amount"),
        ("SharpenDetail", "detail_sharp_detail"),
        ("SharpenEdgeMasking", "detail_sharp_mask"),
        ("LuminanceSmoothing", "detail_noise_luminance"),
        ("LuminanceNoiseReductionDetail", "detail_noise_detail"),
        ("LuminanceNoiseReductionContrast", "detail_noise_contrast"),
        ("ColorNoiseReduction", "detail_noise_color"),
        ("ColorNoiseReductionSmoothness", "detail_noise_smoothness"),
        ("GrainAmount", "effects_grain_amount"),
        ("GrainSize", "effects_grain_size"),
        ("GrainFrequency", "effects_grain_roughness"),
        ("ColorGradeBlending", "cg_blend"),
        ("SplitToningBalance", "cg_balance"),
        ("SplitToningShadowHue", "cg_shadows_h"),
        ("SplitToningShadowSaturation", "cg_shadows_s"),
        ("SplitToningHighlightHue", "cg_highlights_h"),
        ("SplitToningHighlightSaturation", "cg_highlights_s"),
        ("ColorGradeMidtoneHue", "cg_midtones_h"),
        ("ColorGradeMidtoneSat", "cg_midtones_s"),
        ("ColorGradeGlobalHue", "cg_global_h"),
        ("ColorGradeGlobalSat", "cg_global_s"),
        ("IncrementalTemperature", "sewen_c"),
        ("IncrementalTint", "sediao_c"),
    ] {
        add(name, key, 1., 0.);
    }
    add("SharpenRadius", "detail_sharp_radius", 10., 0.);
    add("PostCropVignetteAmount", "light_vignette", -1., 0.);
    for (name, key) in [
        ("Shadow", "shadows"),
        ("Midtone", "midtones"),
        ("Highlight", "highlights"),
        ("Global", "global"),
    ] {
        add(
            &format!("ColorGrade{name}Lum"),
            &format!("cg_{key}_l"),
            0.5,
            50.,
        );
    }
    for (token, wire) in [
        ("Red", "red"),
        ("Orange", "orange"),
        ("Yellow", "yellow"),
        ("Green", "green"),
        ("Aqua", "light_green"),
        ("Blue", "blue"),
        ("Purple", "purple"),
        ("Magenta", "magenta"),
    ] {
        for (group, key) in [("Hue", "sx"), ("Saturation", "bhd"), ("Luminance", "md")] {
            add(
                &format!("{group}Adjustment{token}"),
                &format!("{key}_{wire}"),
                1.,
                0.,
            );
        }
    }
    for token in ["Red", "Green", "Blue"] {
        for (label, wire) in [("Hue", "hue"), ("Saturation", "sat")] {
            add(
                &format!("{token}{label}"),
                &format!("cal_{}_{wire}", token.to_lowercase()),
                1.,
                0.,
            );
        }
    }
    data
}
const CURVES: [(&str, &str); 4] = [
    ("ToneCurvePV2012", "rgb"),
    ("ToneCurvePV2012Red", "red"),
    ("ToneCurvePV2012Green", "green"),
    ("ToneCurvePV2012Blue", "blue"),
];

impl Edit {
    fn from_tags(tags: Tags) -> Result<Self, String> {
        let mut used = fields()
            .into_iter()
            .map(|(n, _, _, _)| n)
            .collect::<Vec<_>>();
        used.extend(CURVES.iter().map(|c| c.0.to_string()));
        used.extend(
            [
                "Exposure2012",
                "Exposure",
                "Temperature",
                "Tint",
                "WhiteBalance",
                "HasCrop",
                "CropLeft",
                "CropTop",
                "CropRight",
                "CropBottom",
                "CropAngle",
                "Version",
                "ProcessVersion",
                "PresetType",
                "Name",
                "UUID",
                "HasSettings",
            ]
            .map(str::to_string),
        );
        let ignored = tags
            .keys()
            .filter_map(|k| k.strip_prefix("crs:"))
            .filter(|k| !used.iter().any(|u| u == k))
            .map(str::to_string)
            .collect();
        let out = Self { tags, ignored };
        out.apply(&mut Project::default(), true)?;
        Ok(out)
    }
    pub fn from_develop(values: &BTreeMap<String, String>) -> Result<Self, String> {
        let tags = values
            .iter()
            .map(|(key, v)| (format!("crs:{key}"), vec![v.clone()]))
            .collect();
        Self::from_tags(tags)
    }
    fn text(&self, key: &str) -> Option<&str> {
        self.tags.get(key)?.first().map(String::as_str)
    }
    pub fn title(&self) -> Option<&str> {
        self.text("crs:Name").or_else(|| self.text("dc:title"))
    }
    fn number(&self, key: &str) -> Result<Option<f32>, String> {
        self.text(key)
            .map(|s| {
                s.parse::<f32>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| format!("XMP 字段 {key} 数值无效"))
            })
            .transpose()
    }
    pub fn merge_tone(&self, p: &mut Params, r: &mut Settings, raw: bool) -> Result<(), String> {
        let settings = fields();
        if !p.cg_state.is_empty()
            && settings.iter().any(|(n, k, _, _)| {
                k.starts_with("cg_") && self.tags.contains_key(&format!("crs:{n}"))
            })
        {
            let g = p.grade()?;
            for (k, w) in [
                ("shadows", g.shadows),
                ("midtones", g.midtones),
                ("highlights", g.highlights),
                ("global", g.global),
            ] {
                for (suffix, n) in [("h", w.h), ("s", w.s), ("l", w.l)] {
                    p.set_f32(&format!("cg_{k}_{suffix}"), n);
                }
            }
            p.cg_balance = g.balance;
            p.cg_blend = g.blending;
            p.cg_state.clear();
        }
        for (a, k, m, b) in settings {
            if let Some(v) = self.number(&format!("crs:{a}"))? {
                let (min, max) = crate::spec::range(&k).unwrap_or((-100., 100.));
                p.set_f32(&k, (v * m + b).clamp(min, max));
            }
        }
        if let Some(v) = self
            .number("crs:Exposure2012")?
            .or(self.number("crs:Exposure")?)
        {
            if raw {
                r.exposure_ev = v.clamp(-5., 5.);
                p.exposure_c = 0.;
            } else {
                p.exposure_c = (v * 50.).clamp(-100., 100.);
            }
        }
        if self
            .text("crs:WhiteBalance")
            .is_some_and(|v| v.eq_ignore_ascii_case("As Shot"))
            && raw
        {
            r.kelvin = 0;
            r.tint = 0;
        } else {
            if let Some(k) = self.number("crs:Temperature")? {
                if raw {
                    r.kelvin = k.round().clamp(2500., 12000.) as u16;
                } else {
                    p.sewn_c = ((k - 5500.) / 45.).clamp(-100., 100.);
                }
            }
            if let Some(v) = self.number("crs:Tint")? {
                if raw {
                    r.tint = v.round().clamp(-100., 100.) as i16;
                } else {
                    p.sediao_c = v.clamp(-100., 100.);
                }
            }
        }
        if CURVES
            .iter()
            .any(|(k, _)| self.tags.contains_key(&format!("crs:{k}")))
        {
            let mut pts = serde_json::json!({});
            if let Ok(Some(Curves16::State(c))) = p.curves() {
                pts = serde_json::json!({"rgb":c.rgb,"red":c.red,"green":c.green,"blue":c.blue});
            }
            for (name, ch) in CURVES {
                if let Some(values) = self.tags.get(&format!("crs:{name}")) {
                    let mut list = Vec::new();
                    for v in values {
                        let nums = v
                            .split(',')
                            .map(|x| x.trim().parse::<f32>())
                            .collect::<Result<Vec<_>, _>>()
                            .map_err(|_| "曲线点无效")?;
                        if nums.len() != 2
                            || nums.iter().any(|v| !(0.0..=255.).contains(v))
                            || list.last().is_some_and(|p: &[f32; 2]| p[0] >= nums[0])
                        {
                            return Err("曲线点须为依次递增的 0–255 坐标".into());
                        }
                        list.push([nums[0], nums[1]]);
                    }
                    if !(2..=256).contains(&list.len()) {
                        return Err("曲线应包含 2–256 个点".into());
                    }
                    pts[ch] = serde_json::json!(list);
                }
            }
            p.curve_state = serde_json::json!({"mode":"point","points":pts}).to_string();
        }
        Ok(())
    }
    pub fn apply(&self, p: &mut Project, metadata: bool) -> Result<(), String> {
        let raw = crate::io::is_raw_path(&p.source);
        let mut next = p.clone();
        self.merge_tone(&mut next.params, &mut next.raw, raw)?;
        if metadata {
            if let Some(n) = self.number("xmp:Rating")? {
                next.rating = n.round().clamp(0., 5.) as u8;
                next.metadata.rejected = n < 0.;
            }
            if let Some(v) = self.text("xmp:Label") {
                match v.to_lowercase().as_str() {
                    "red" | "红色" | "红" => next.color_tag = Some("red".into()),
                    "green" | "绿色" | "绿" => next.color_tag = Some("green".into()),
                    "blue" | "蓝色" | "蓝" => next.color_tag = Some("blue".into()),
                    "yellow" | "黄色" | "黄" => next.color_tag = Some("yellow".into()),
                    "purple" | "紫色" | "紫" => next.color_tag = Some("purple".into()),
                    "" => next.color_tag = None,
                    _ => {}
                }
            }
            let m = &mut next.metadata;
            if let Some(t) = self
                .text("exif:DateTimeOriginal")
                .or_else(|| self.text("ps:DateCreated"))
                .or_else(|| self.text("xmp:CreateDate"))
            {
                m.captured = t.to_owned();
            }
            match (
                self.text("exif:GPSLatitude"),
                self.text("exif:GPSLongitude"),
            ) {
                (Some(lat), Some(lon)) => {
                    m.coordinates = Some([coordinate(lat, true)?, coordinate(lon, false)?])
                }
                (None, None) => {}
                _ => return Err("XMP 的经度或纬度缺失，未合并".into()),
            }
            for (key, field) in [
                ("dc:title", &mut m.title),
                ("dc:creator", &mut m.creator),
                ("dc:rights", &mut m.copyright),
                ("dc:description", &mut m.description),
                ("ps:City", &mut m.city),
                ("ps:Country", &mut m.country),
                ("ps:TransmissionReference", &mut m.job),
            ] {
                if let Some(v) = self.text(key) {
                    *field = v.into();
                }
            }
            for (k, field) in [
                ("dc:subject", &mut m.keywords),
                ("lr:hierarchicalSubject", &mut m.hierarchical),
            ] {
                if let Some(v) = self.tags.get(k) {
                    field.clone_from(v);
                }
            }
            if self
                .text("crs:HasCrop")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            {
                let mut values = [0., 0., 1., 1.];
                for (k, x) in ["CropLeft", "CropTop", "CropRight", "CropBottom"]
                    .into_iter()
                    .zip(&mut values)
                {
                    if let Some(v) = self.number(&format!("crs:{k}"))? {
                        *x = v;
                    }
                }
                let [x, y, right, bottom] = values;
                if x < 0. || y < 0. || right > 1. || bottom > 1. || right <= x || bottom <= y {
                    return Err("XMP 裁切范围无效".into());
                }
                let mut crop = Crop {
                    x,
                    y,
                    w: right - x,
                    h: bottom - y,
                    ..next.crop
                };
                if let Some(degrees) = self.number("crs:CropAngle")? {
                    crop.geometry[2] = degrees.clamp(-45., 45.);
                }
                next.crop = crop;
            } else if self
                .text("crs:HasCrop")
                .is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("false"))
            {
                next.crop.x = 0.;
                next.crop.y = 0.;
                next.crop.w = 1.;
                next.crop.h = 1.;
                next.crop.geometry[2] = 0.;
            }
        }
        *p = next;
        Ok(())
    }
    pub fn tone_only(&self) -> Self {
        let mut copy = self.clone();
        copy.tags.retain(|k, _| {
            k.starts_with("crs:")
                && !k.starts_with("crs:Crop")
                && !copy
                    .ignored
                    .iter()
                    .any(|v| k.strip_prefix("crs:") == Some(v.as_str()))
        });
        copy.ignored.clear();
        copy
    }
    pub fn has_edit(&self) -> bool {
        self.tags.keys().any(|k| {
            k.starts_with("crs:")
                && !self
                    .ignored
                    .iter()
                    .any(|a| k.strip_prefix("crs:") == Some(a.as_str()))
                && !matches!(
                    k.as_str(),
                    "crs:Name"
                        | "crs:PresetType"
                        | "crs:Version"
                        | "crs:ProcessVersion"
                        | "crs:UUID"
                        | "crs:HasSettings"
                )
        })
    }
}

fn escape(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn sequence(k: &str, kind: &str, values: &[String]) -> String {
    if values.is_empty() {
        return String::new();
    }
    let mut out = format!("<{k}><rdf:{kind}>");
    let lang = if kind == "Alt" {
        " xml:lang=\"x-default\""
    } else {
        ""
    };
    for v in values {
        out.push_str(&format!("<rdf:li{lang}>{}</rdf:li>", escape(v)));
    }
    out + &format!("</rdf:{kind}></{k}>\n")
}

pub fn document(project: &Project, preset: Option<&str>) -> Result<String, String> {
    let p = &project.params;
    let raw = crate::io::is_raw_path(&project.source);
    let crop = project.crop;
    let g = p.grade()?;
    let mut attributes = BTreeMap::new();
    attributes.insert("crs:Version".to_string(), "15.0".to_string());
    attributes.insert("crs:ProcessVersion".to_string(), "11.0".into());
    attributes.insert("crs:HasSettings".into(), "True".into());
    let mut lists = String::new();
    for (name, k, scale, bias) in fields() {
        let n = match k.as_str() {
            "cg_balance" => g.balance,
            "cg_blend" => g.blending,
            _ if k.starts_with("cg_") => {
                let w = if k.contains("shadows") {
                    g.shadows
                } else if k.contains("midtones") {
                    g.midtones
                } else if k.contains("highlights") {
                    g.highlights
                } else {
                    g.global
                };
                match k.chars().last() {
                    Some('h') => w.h,
                    Some('s') => w.s,
                    _ => w.l,
                }
            }
            _ => p.get_f32(&k),
        };
        attributes.insert(format!("crs:{name}"), ((n - bias) / scale).to_string());
    }
    attributes.insert(
        "crs:Exposure2012".into(),
        (project.raw.exposure_ev + p.exposure_c / 50.)
            .clamp(-5., 5.)
            .to_string(),
    );
    if raw && (project.raw.kelvin != 0 || project.raw.tint != 0) {
        attributes.insert("crs:WhiteBalance".into(), "Custom".into());
        if project.raw.kelvin != 0 {
            attributes.insert("crs:Temperature".into(), project.raw.kelvin.to_string());
        }
        attributes.insert("crs:Tint".into(), project.raw.tint.to_string());
    }
    if let Some(Curves16::State(c)) = p.curves()? {
        for ((name, _), points) in CURVES.into_iter().zip([c.rgb, c.red, c.green, c.blue]) {
            let values = points
                .iter()
                .map(|[x, y]| format!("{}, {}", x.round(), y.round()))
                .collect::<Vec<_>>();
            lists += &sequence(&format!("crs:{name}"), "Seq", &values);
        }
    }
    if let Some(name) = preset {
        attributes.insert("crs:PresetType".into(), "Normal".into());
        lists += &sequence("crs:Name", "Alt", &[name.into()]);
    } else {
        let m = &project.metadata;
        if let Some([lat, lon]) = m.coordinates {
            attributes.insert("exif:GPSLatitude".into(), write_coordinate(lat, true)?);
            attributes.insert("exif:GPSLongitude".into(), write_coordinate(lon, false)?);
        }
        attributes.insert(
            "xmp:Rating".into(),
            if m.rejected {
                "-1".into()
            } else {
                project.rating.min(5).to_string()
            },
        );
        if let Some(v) = &project.color_tag {
            let mut iter = v.chars();
            if let Some(ch) = iter.next() {
                attributes.insert(
                    "xmp:Label".into(),
                    format!("{}{}", ch.to_ascii_uppercase(), iter.as_str()),
                );
            }
        }
        for (k, field) in [
            ("photoshop:City", &m.city),
            ("photoshop:Country", &m.country),
            ("photoshop:TransmissionReference", &m.job),
            ("photoshop:DateCreated", &m.captured),
            ("exif:DateTimeOriginal", &m.captured),
        ] {
            if !field.is_empty() {
                attributes.insert(k.into(), field.clone());
            }
        }
        for (k, kind, field) in [
            ("dc:creator", "Seq", &m.creator),
            ("dc:title", "Alt", &m.title),
            ("dc:rights", "Alt", &m.copyright),
            ("dc:description", "Alt", &m.description),
        ] {
            if !field.is_empty() {
                lists += &sequence(k, kind, std::slice::from_ref(field));
            }
        }
        lists += &sequence("dc:subject", "Bag", &m.keywords);
        lists += &sequence("lr:hierarchicalSubject", "Bag", &m.hierarchical);
        let active =
            crop.x != 0. || crop.y != 0. || crop.w != 1. || crop.h != 1. || crop.geometry[2] != 0.;
        attributes.insert(
            "crs:HasCrop".into(),
            if active { "True" } else { "False" }.into(),
        );
        if active {
            for (k, v) in [
                ("CropLeft", crop.x),
                ("CropTop", crop.y),
                ("CropRight", crop.x + crop.w),
                ("CropBottom", crop.y + crop.h),
                ("CropAngle", crop.geometry[2]),
            ] {
                attributes.insert(format!("crs:{k}"), v.to_string());
            }
        }
    }
    let attrs = attributes
        .into_iter()
        .map(|(k, v)| format!("\n {k}=\"{}\"", escape(&v)))
        .collect::<String>();
    Ok(format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="LumaIsle">
<rdf:RDF xmlns:rdf="{RDF}">
<rdf:Description rdf:about="" xmlns:crs="{CRS}" xmlns:dc="{DC}" xmlns:xmp="{XMP}" xmlns:lr="{LR}" xmlns:photoshop="{PS}" xmlns:exif="{EXIF}"{attrs}>
{lists}</rdf:Description></rdf:RDF></x:xmpmeta>
"#
    ))
}

pub fn write(path: &Path, project: &Project, preset: Option<&str>) -> Result<PathBuf, String> {
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("xmp"))
    {
        return Err("请选择 .xmp 文件名".into());
    }
    crate::batch::write_new_output(path, document(project, preset)?.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamps_keep_offsets_and_locations_survive_hemisphere_changes() {
        assert_eq!(
            shift_time("2024:02:28 23:59:59", 1).unwrap(),
            "2024-02-29T00:00:00"
        );
        assert_eq!(
            shift_time("2025-01-01T00:00:10.123+08:00", -11).unwrap(),
            "2024-12-31T23:59:59.123+08:00"
        );
        assert!(shift_time("2024:02:31 10:01:03", 0).is_err());
        assert!(coordinate("22,99N", true).is_err());
        assert!(coordinate("181,0E", false).is_err());
        assert_eq!(coordinate("22,30,00S", true).unwrap(), -22.5);
        let mut a = Project::default();
        a.metadata.coordinates = Some([-22.5, -113.1234567]);
        a.metadata.captured = "2024-10-19T08:15:00".into();
        a.metadata.client = "private".into();
        a.metadata.customer_note = "private".into();
        let xml = document(&a, None).unwrap();
        assert!(!xml.contains("private"));
        assert!(!document(&a, Some("test")).unwrap().contains("GPSLatitude"));
        let mut b = Project::default();
        parse(&xml).unwrap().apply(&mut b, true).unwrap();
        assert_eq!(b.metadata.captured, a.metadata.captured);
        assert!((b.metadata.coordinates.unwrap()[1] + 113.1234567).abs() < 1e-8);
    }
    #[test]
    fn round_trip_common_lightroom_tags_and_crop() {
        let mut p = Project::new("a.RW2");
        p.params.sewn_c = 11.;
        p.params.contrast_c = -8.;
        p.params.sx_green = 28.;
        p.params.cg_midtones_l = 34.;
        p.params.curve_state =
            r#"{"mode":"point","points":{"rgb":[[0,0],[128,156],[255,255]]}}"#.into();
        p.raw.exposure_ev = 1.35;
        p.raw.kelvin = 4850;
        p.raw.tint = 8;
        p.crop = Crop::centred(0.7, 1.2);
        p.rating = 4;
        p.color_tag = Some("green".into());
        p.metadata.creator = r#"摄影师 "甲" & <乙> &amp; \archive"#.into();
        p.metadata.keywords = vec!["夏".into(), "旅行".into()];
        let mut target = Project::new("b.RW2");
        parse(&document(&p, None).unwrap())
            .unwrap()
            .apply(&mut target, true)
            .unwrap();
        assert!((target.crop.w - p.crop.w).abs() < 1e-6);
        assert_eq!(p.raw, target.raw);
        assert_eq!(target.rating, 4);
        assert_eq!(p.color_tag, target.color_tag);
        assert_eq!(target.metadata, p.metadata);
        assert_eq!(target.params.sewn_c, 11.);
        assert_eq!(target.params.sx_green, 28.);
        assert_eq!(target.params.cg_midtones_l, 34.);
        assert!(target.params.curve_state.contains("156"));
    }
    #[test]
    fn alternate_prefixes_and_partial_properties_preserve_unlisted_edits() {
        let xml = format!(
            r#"<r:RDF xmlns:r='{RDF}' xmlns:d='{CRS}' xmlns:z='{DC}'><r:Description d:Exposure2012 = '+1.25' d:OtherStyle='1'><d:Texture>21</d:Texture><z:description><r:Alt><r:li xml:lang='de'>hallo</r:li><r:li xml:lang='x-default'>甲 &amp; 乙</r:li></r:Alt></z:description></r:Description></r:RDF>"#
        );
        let mut p = Project::new("c.jpg");
        p.rating = 3;
        p.params.sewn_c = 17.;
        p.params.local_layers.push(Default::default());
        let edit = parse(&xml).unwrap();
        assert_eq!(edit.ignored, ["OtherStyle"]);
        edit.apply(&mut p, true).unwrap();
        assert_eq!(p.rating, 3);
        assert_eq!(p.params.local_layers.len(), 1);
        assert_eq!(p.params.sewn_c, 17.);
        assert_eq!(p.params.exposure_c, 62.5);
        assert_eq!(p.params.detail_texture, 21.);
        assert_eq!(p.metadata.description, "甲 & 乙");
        let preset = document(&p, Some("A & B")).unwrap();
        assert_eq!(parse(&preset).unwrap().title(), Some("A & B"));
        assert!(!preset.contains("甲") && !preset.contains("Rating"));
    }
    #[test]
    fn rejects_unrelated_invalid_and_dtd() {
        for bad in ["plain", "<xml/>", "<!DOCTYPE foo><foo/>", "<x:xmpmeta>"] {
            assert!(parse(bad).is_err());
        }
        let invalid = format!(
            "<r:RDF xmlns:r='{RDF}' xmlns:c='{CRS}'><r:Description c:Contrast2012='NaN'/></r:RDF>"
        );
        assert!(parse(&invalid).is_err());
    }
}

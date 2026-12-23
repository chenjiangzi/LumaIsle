//! 扩展包（packs）：用户自己放进去的技能包。
//!
//! 目录：`%APPDATA%\lumaisle\packs`（`LUMAISLE_PACKS` 覆盖），每个包一个 `.json`，形状见
//! [`Pack`]。规则借自 magpie 的插件运行时，按「现实里会出错的地方」定：
//!
//! - **id 唯一**：两个用户包同一个 id → 按文件名排序先到的生效，后到的记一条冲突。
//! - **用户覆盖内置**：包的技能 id 和内置技能撞了，用户包的生效，并在报告里说清覆盖了谁。
//! - **版本门**：`api` 只认 `^1` / `1` / 空；不匹配的包整包拒绝，不影响其它包。
//! - **读坏不崩**：解析失败、字段非法都只记问题并跳过，绝不 panic、绝不静默当成「没有」。
//! - **开关只记用户动过的**：`packs.json` 里只存 `off` 列表，默认值不写盘。
//!
//! 关掉的包**仍然解析并参与报告**，只是它的技能不进目录——用户能看到「装了什么、为什么没生效」。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ai;
use crate::params::Params;

/// 宿主 API 版本；包写 `"^1"` 表示兼容 1.x。
pub const API: &str = "1.0";

/// 一个技能包。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pack {
    /// 唯一 id（反向域名或短名都行）。
    pub id: String,
    /// 显示名。
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// 宿主 API 范围，空表示不检查。
    #[serde(default)]
    pub api: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub skills: Vec<PackSkill>,
    /// 参数预设（和内置人像预设同形）：一键把一组滑杆设成给定值。
    #[serde(default)]
    pub presets: Vec<PackPreset>,
    /// 滤镜（.cube）；`file` 相对包目录。
    #[serde(default)]
    pub luts: Vec<PackLut>,
    /// 配方：按顺序套用的参数步骤（以后可以带条件）。
    #[serde(default)]
    pub recipes: Vec<PackRecipe>,
    /// 贴图：妆容/腮红素材。装到用户贴图目录，优先于内置。
    #[serde(default)]
    pub textures: Vec<PackTexture>,
    /// 加载时发现的问题（未知参数、未知组），不致命。
    #[serde(skip)]
    pub warnings: Vec<String>,
    /// 包文件的路径（加载后填）。
    #[serde(skip)]
    pub path: PathBuf,
    /// 包所在目录（单文件包就是它所在的目录），用来解析 `luts[].file`。
    #[serde(skip)]
    pub base: PathBuf,
}

/// 包里的一个滤镜。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackLut {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// 相对包目录的 `.cube` 路径。
    pub file: String,
    /// 套用时默认的强度（0..100）。
    #[serde(default = "hundred")]
    pub intensity: f32,
}

fn hundred() -> f32 {
    100.0
}

/// 包里的贴图。`index` 对应 choice = index × 10（1..=99）。
/// 眼妆类左右各一张（`left`/`right`，缺省都用 `file`），腮红只有一张（`file`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackTexture {
    pub kind: String,
    pub index: u32,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub left: Option<String>,
    #[serde(default)]
    pub right: Option<String>,
}

/// 能放贴图的妆容项（和 `makeup::pick_patch` 一致）。
pub const TEXTURE_KINDS: &[&str] = &["eyemakeup", "eyeliner", "eyelash", "pupil", "undereye", "blush"];

/// 包里的一个配方：按顺序把每个步骤的参数写进参数表。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackRecipe {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub steps: Vec<PackStep>,
}

/// 配方的一步：一组参数改动。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackStep {
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, f32>,
    /// 这一步在什么条件下才做（不满足就跳过）。
    #[serde(default)]
    pub when: StepWhen,
}

/// 配方的步骤条件。没写的条件一律放行。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StepWhen {
    /// 需要有脸（true）/ 需要没有脸（false）；不知道（None）时放行。
    #[serde(default)]
    pub face: Option<bool>,
    /// `portrait` / `landscape`；尺寸未知时放行。
    #[serde(default)]
    pub orientation: Option<String>,
}

/// 套配方时的环境。
#[derive(Clone, Debug, Default)]
pub struct RecipeContext {
    pub face: Option<bool>,
    pub width: usize,
    pub height: usize,
}

impl RecipeContext {
    fn allows(&self, when: &StepWhen) -> bool {
        if let Some(want) = when.face {
            if let Some(have) = self.face {
                if want != have {
                    return false;
                }
            }
        }
        if let Some(orientation) = &when.orientation {
            if self.width > 0 && self.height > 0 {
                let landscape = self.width >= self.height;
                let want_landscape = orientation.eq_ignore_ascii_case("landscape");
                if want_landscape != landscape {
                    return false;
                }
            }
        }
        true
    }
}

/// 包里的一个参数预设。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackPreset {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// 参数名 → 数值；只写要设的项。
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, f32>,
}

impl PackPreset {
    pub fn to_preset(&self) -> crate::presets::Preset {
        crate::presets::Preset {
            id: self.id.clone(),
            name: if self.name.is_empty() { self.id.clone() } else { self.name.clone() },
            params: self.params.clone(), alias:String::new(), regions:Vec::new(),
        }
    }
}

/// 包里的一个技能，字段和内置技能一一对应。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackSkill {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// 只列这几组参数；空 = 全部。
    #[serde(default)]
    pub groups: Vec<u8>,
    #[serde(default)]
    pub params: Vec<String>,
    #[serde(default)]
    pub body: String,
}

impl PackSkill {
    fn to_skill(&self) -> ai::Skill {
        ai::Skill {
            id: self.id.clone(),
            title: if self.title.is_empty() { self.id.clone() } else { self.title.clone() },
            description: self.description.clone(),
            groups: self.groups.clone(),
            params: self.params.clone(),
            body: self.body.clone(),
        }
    }
}

/// 装好、检查过的一个包。
#[derive(Clone, Debug)]
pub struct LoadedPack {
    pub id: String,
    pub name: String,
    pub version: String,
    pub path: PathBuf,
    pub skills: Vec<ai::Skill>,
    pub presets: Vec<crate::presets::Preset>,
    pub textures: Vec<PackTexture>,
    pub enabled: bool,
}

/// 内置 + 用户包合并后的技能目录，外加所有「现实里会遇到的」问题。
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    /// 内置技能数。
    pub builtin: usize,
    pub packs: Vec<LoadedPack>,
    /// 合并后的技能（内置在前，包在后；被覆盖的内置已被替换）。
    pub skills: Vec<ai::Skill>,
    /// 读不出来的包、非法的字段、API 不匹配——一条一行，给人和 `doctor` 看。
    pub problems: Vec<String>,
    /// 被用户包覆盖掉的内置技能 id。
    pub overridden: Vec<String>,
    /// 两个包给同一个技能 id（后到的没生效）。
    pub conflicts: Vec<String>,
    /// 内置人像预设 + 包里的预设（用户包覆盖同 id 的内置）。
    pub presets: Vec<crate::presets::Preset>,
    /// 被用户包覆盖掉的内置预设 id。
    pub overridden_presets: Vec<String>,
    /// 包提供的滤镜（.cube）。
    pub luts: Vec<CatalogLut>,
    /// 包提供的配方。
    pub recipes: Vec<CatalogRecipe>,
    /// 包提供的贴图（安装后会被复制到用户贴图目录）。
    pub textures: Vec<CatalogTexture>,
}

/// 一张可安装的包贴图：目标文件名 → 源文件。
#[derive(Clone, Debug)]
pub struct CatalogTexture {
    pub pack: String,
    pub kind: String,
    pub index: u32,
    pub files: Vec<(String, PathBuf)>,
}

/// 一个可用的包滤镜。
#[derive(Clone, Debug)]
pub struct CatalogLut {
    pub pack: String,
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub intensity: f32,
}

/// 一个可用的配方。
#[derive(Clone, Debug)]
pub struct CatalogRecipe {
    pub pack: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub steps: Vec<PackStep>,
}

impl Catalog {
    /// 按 id 找技能；也接受 `包id/技能id` 和 `包id:技能id` 的写法。
    pub fn skill(&self, id: &str) -> Option<&ai::Skill> {
        let id = id.trim();
        if let Some((pack, name)) = split_qualified(id) {
            if let Some(pack) = self.packs.iter().find(|p| p.enabled && p.id.eq_ignore_ascii_case(pack)) {
                return pack.skills.iter().find(|s| s.id.eq_ignore_ascii_case(name));
            }
            return None;
        }
        self.skills.iter().find(|s| s.id.eq_ignore_ascii_case(id))
    }

    /// 按 id（或 `包id/滤镜id`）找滤镜。
    pub fn lut(&self, id: &str) -> Option<&CatalogLut> {
        let id = id.trim();
        if let Some((pack, name)) = split_qualified(id).filter(|_| !id.contains(" / ")) {
            return self.luts.iter().find(|l| l.pack.eq_ignore_ascii_case(pack) && l.id.eq_ignore_ascii_case(name));
        }
        // An existing extension ID still wins over a new short alias.
        self.luts.iter().find(|l| l.id.eq_ignore_ascii_case(id) || l.name.eq_ignore_ascii_case(id))
            .or_else(|| {
                let look = crate::cube::classic::resolve(id)?;
                self.luts.iter().find(|l| l.pack==crate::cube::classic::PACK && l.id==look.id)
            })
    }

    /// 按 id（或 `包id/配方id`）找配方。
    pub fn recipe(&self, id: &str) -> Option<&CatalogRecipe> {
        let id = id.trim();
        if let Some((pack, name)) = split_qualified(id) {
            return self.recipes.iter().find(|r| r.pack.eq_ignore_ascii_case(pack) && r.id.eq_ignore_ascii_case(name));
        }
        self.recipes.iter().find(|r| r.id.eq_ignore_ascii_case(id))
    }

    /// 这个技能来自哪个包；`None` 表示内置。
    pub fn source_of(&self, skill_id: &str) -> Option<&LoadedPack> {
        self.packs.iter().find(|p| p.enabled && p.skills.iter().any(|s| s.id == skill_id))
    }

    pub fn enabled_packs(&self) -> usize {
        self.packs.iter().filter(|p| p.enabled).count()
    }
}

/// 包目录：`LUMAISLE_PACKS` → `%APPDATA%\lumaisle\packs` → `~/.config/lumaisle/packs`。
pub fn packs_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LUMAISLE_PACKS") {
        if !dir.to_string_lossy().trim().is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        return Some(appdata.join("lumaisle").join("packs"));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    Some(base.join("lumaisle").join("packs"))
}

/// 开关文件：和包目录放在一起的 `packs.json`。
pub fn state_path() -> Option<PathBuf> {
    packs_dir().map(|dir| dir.join("packs.json"))
}

/// 只存用户动过的：关掉的包 id。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub off: Vec<String>,
}

pub fn load_state() -> State {
    match packs_dir() {
        Some(dir) => load_state_at(&dir),
        None => State::default(),
    }
}

/// 同 [`load_state`]，但读指定目录（测试用，不碰真实配置）。
pub fn load_state_at(dir: &Path) -> State {
    let Ok(text) = std::fs::read_to_string(dir.join("packs.json")) else { return State::default() };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_state(state: &State) -> Result<(), String> {
    let path = state_path().ok_or_else(|| "找不到配置目录".to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建 {}：{e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(state).map_err(|e| format!("序列化：{e}"))?;
    std::fs::write(&path, text).map_err(|e| format!("写 {}：{e}", path.display()))
}

/// 把版本范围粗判一下：空、`1`、`1.x`、`^1`、`~1` 都算兼容 1.x。
pub fn api_compatible(range: &str) -> bool {
    let text = range.trim();
    if text.is_empty() {
        return true;
    }
    let rest = text.trim_start_matches(['^', '~', '=', 'v', ' ']);
    match rest.split(['.', ',', ' ']).next().and_then(|v| v.parse::<u32>().ok()) {
        Some(1) => true,
        _ => false,
    }
}

/// 读默认目录（`%APPDATA%\lumaisle\packs`）。
pub fn load() -> Catalog {
    let mut catalog=match packs_dir() {
        Some(dir) => load_from(&dir),
        None => {
            let mut catalog = Catalog { builtin: ai::skills().len(), skills: ai::skills().to_vec(), presets:crate::presets::portrait().to_vec(), ..Catalog::default() };
            catalog.problems.push("找不到配置目录，跳过扩展包".into());
            catalog
        }
    };
    add_builtin_luts(&mut catalog);
    catalog
}

// Keep user packs independent. An explicit qualified ID still selects a
// user-supplied look even if a built-in has the same short name.
fn add_builtin_luts(catalog:&mut Catalog) {
    let mut items:Vec<_>=crate::cube::classic::looks().iter().map(|look|CatalogLut{
        id:look.id.clone(),name:look.name.clone(),intensity:look.intensity as f32,
        path:look.path(),pack:crate::cube::classic::PACK.into(),
    }).collect();
    items.append(&mut catalog.luts);
    catalog.luts=items;
}

/// 读指定目录。永远不返回 Err：坏的东西进 `problems`，绝不 panic。
pub fn load_from(dir: &Path) -> Catalog {
    let mut catalog = Catalog {
        builtin: ai::skills().len(),
        skills: ai::skills().to_vec(),
        presets: crate::presets::portrait().to_vec(),
        ..Catalog::default()
    };
    let state = load_state_at(dir);
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                if p.is_dir() {
                    return p.join("pack.json").is_file();
                }
                p.extension().map(|x| x.eq_ignore_ascii_case("json")).unwrap_or(false)
                    && p.file_name().map(|n| !n.eq_ignore_ascii_case("packs.json")).unwrap_or(true)
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    let mut seen_packs: Vec<String> = Vec::new();
    for path in files {
        let pack = match load_pack(&path) {
            Ok(pack) => pack,
            Err(reason) => {
                catalog.problems.push(format!("{}：{reason}", file_name(&path)));
                continue;
            }
        };
        if seen_packs.iter().any(|id| id == &pack.id) {
            catalog.problems.push(format!("{}：包 id {} 重复，已跳过", file_name(&path), pack.id));
            continue;
        }
        seen_packs.push(pack.id.clone());
        let enabled = !state.off.iter().any(|id| id == &pack.id);
        let skills: Vec<ai::Skill> = pack.skills.iter().map(|s| s.to_skill()).collect();
        for warning in &pack.warnings {
            catalog.problems.push(format!("{}：{warning}", file_name(&path)));
        }
        if enabled {
            for preset in &pack.presets {
                let merged = preset.to_preset();
                if let Some(idx) = catalog.presets.iter().position(|p| p.id == merged.id) {
                    if catalog.packs.iter().any(|p| p.enabled && p.presets.iter().any(|x| x.id == merged.id)) {
                        catalog.conflicts.push(format!("预设 {}：两个包都提供，{} 的没生效", merged.id, file_name(&path)));
                        continue;
                    }
                    catalog.overridden_presets.push(merged.id.clone());
                    catalog.presets[idx] = merged;
                } else {
                    catalog.presets.push(merged);
                }
            }
            for skill in &skills {
                if let Some(idx) = catalog.skills.iter().position(|s| s.id == skill.id) {
                    if catalog.packs.iter().any(|p| p.enabled && p.skills.iter().any(|s| s.id == skill.id)) {
                        catalog.conflicts.push(format!("技能 {}：两个包都提供，{} 的没生效", skill.id, file_name(&path)));
                        continue;
                    }
                    catalog.overridden.push(skill.id.clone());
                    catalog.skills[idx] = skill.clone();
                } else {
                    catalog.skills.push(skill.clone());
                }
            }
            for lut in &pack.luts {
                if catalog.luts.iter().any(|l| l.id == lut.id) {
                    catalog.conflicts.push(format!("滤镜 {}：两个包都提供，{} 的没生效", lut.id, file_name(&path)));
                    continue;
                }
                catalog.luts.push(CatalogLut {
                    pack: pack.id.clone(),
                    id: lut.id.clone(),
                    name: lut.name.clone(),
                    path: pack.base.join(&lut.file),
                    intensity: lut.intensity,
                });
            }
            for texture in &pack.textures {
                match resolve_texture(&pack, texture) {
                    Ok(files) => {
                        if catalog.textures.iter().any(|t| t.kind == texture.kind && t.index == texture.index) {
                            catalog.conflicts.push(format!("贴图 {} #{}：两个包都提供，{} 的没生效", texture.kind, texture.index, file_name(&path)));
                            continue;
                        }
                        catalog.textures.push(CatalogTexture { pack: pack.id.clone(), kind: texture.kind.clone(), index: texture.index, files });
                    }
                    Err(reason) => catalog.problems.push(format!("{}：{reason}", file_name(&path))),
                }
            }
            for recipe in &pack.recipes {
                if catalog.recipes.iter().any(|r| r.id == recipe.id) {
                    catalog.conflicts.push(format!("配方 {}：两个包都提供，{} 的没生效", recipe.id, file_name(&path)));
                    continue;
                }
                catalog.recipes.push(CatalogRecipe {
                    pack: pack.id.clone(),
                    id: recipe.id.clone(),
                    name: if recipe.name.is_empty() { recipe.id.clone() } else { recipe.name.clone() },
                    description: recipe.description.clone(),
                    steps: recipe.steps.clone(),
                });
            }
        }
        catalog.packs.push(LoadedPack {
            id: pack.id,
            name: pack.name,
            version: pack.version,
            path: pack.path.clone(),
            skills,
            presets: pack.presets.iter().map(|p| p.to_preset()).collect(),
            textures: pack.textures.clone(),
            enabled,
        });
    }
    catalog
}

/// 包引用的参数名必须在 21 组里；不在的记一条警告（不致命，方便跨版本复用）。
fn check_params(warnings: &mut Vec<String>, what: String, names: &[String]) {
    let unknown: Vec<&str> = names
        .iter()
        .map(|n| n.as_str())
        .filter(|n| crate::groups::group_of(n).is_none())
        .collect();
    if !unknown.is_empty() {
        warnings.push(format!("{what} 引用了未知参数 {}（会被忽略）", unknown.join("、")));
    }
}

/// 把包里的贴图声明解析成「目标文件名 → 源文件」。
fn resolve_texture(pack: &Pack, texture: &PackTexture) -> Result<Vec<(String, PathBuf)>, String> {
    if !TEXTURE_KINDS.contains(&texture.kind.as_str()) {
        return Err(format!("贴图类型 {} 不认识（可用：{}）", texture.kind, TEXTURE_KINDS.join("、")));
    }
    if texture.index == 0 || texture.index > 99 {
        return Err(format!("贴图 {} 的 index 要在 1..=99，收到 {}", texture.kind, texture.index));
    }
    let check = |file: &str| -> Result<PathBuf, String> {
        let path = pack.base.join(file);
        if path.is_file() {
            Ok(path)
        } else {
            Err(format!("贴图文件 {} 不存在", path.display()))
        }
    };
    if texture.kind == "blush" {
        let file = texture.file.as_deref().or(texture.left.as_deref()).or(texture.right.as_deref()).ok_or_else(|| "腮红贴图缺少 file".to_string())?;
        return Ok(vec![(format!("blush{}.png", texture.index), check(file)?)]);
    }
    let left = texture.left.as_deref().or(texture.file.as_deref());
    let right = texture.right.as_deref().or(texture.file.as_deref()).or(left);
    let (Some(left), Some(right)) = (left, right) else {
        return Err(format!("{} #{} 缺少 left/right（或 file）", texture.kind, texture.index));
    };
    Ok(vec![
        (format!("left_{}{}.png", texture.kind, texture.index), check(left)?),
        (format!("right_{}{}.png", texture.kind, texture.index), check(right)?),
    ])
}

/// 把启用着的包贴图同步到用户贴图目录：缺的复制、多余的删掉。
///
/// 只动 `textures.json` 里记过的文件（用户自己放进去的不碰）；同名冲突按包顺序先到先得。
pub fn sync_textures(catalog: &Catalog) -> Result<Vec<String>, String> {
    match crate::makeup::user_texture_dir() {
        Some(dir) => sync_textures_to(catalog, &dir),
        None => Ok(Vec::new()),
    }
}

/// 同 [`sync_textures`]，但写到指定目录（测试用，不碰真实配置）。
pub fn sync_textures_to(catalog: &Catalog, dir: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("创建 {}：{e}", dir.display()))?;
    let manifest_path = dir.join("textures.json");
    let mut manifest: std::collections::BTreeMap<String, String> = std::fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();

    let mut desired: std::collections::BTreeMap<String, (String, PathBuf)> = std::collections::BTreeMap::new();
    let mut notes = Vec::new();
    for texture in &catalog.textures {
        for (name, source) in &texture.files {
            if let Some((owner, _)) = desired.get(name) {
                notes.push(format!("贴图 {name} 由 {owner} 提供，忽略 {}", texture.pack));
                continue;
            }
            desired.insert(name.clone(), (texture.pack.clone(), source.clone()));
        }
    }

    for (name, (pack, source)) in &desired {
        let target = dir.join(name);
        let stale = match (std::fs::metadata(&target), std::fs::metadata(source)) {
            (Ok(a), Ok(b)) => a.len() != b.len(),
            _ => true,
        };
        if stale {
            std::fs::copy(source, &target).map_err(|e| format!("复制 {}：{e}", target.display()))?;
            notes.push(format!("贴图 {name} ← {pack}"));
        }
        manifest.insert(name.clone(), pack.clone());
    }
    for name in manifest.keys().cloned().collect::<Vec<_>>() {
        if !desired.contains_key(&name) {
            let _ = std::fs::remove_file(dir.join(&name));
            manifest.remove(&name);
            notes.push(format!("贴图 {name} 已移除"));
        }
    }
    let text = serde_json::to_string_pretty(&manifest).map_err(|e| format!("序列化贴图清单：{e}"))?;
    std::fs::write(&manifest_path, text).map_err(|e| format!("写 {}：{e}", manifest_path.display()))?;
    Ok(notes)
}

fn split_qualified(id: &str) -> Option<(&str, &str)> {
    id.split_once(['/', ':']).filter(|(a, b)| !a.is_empty() && !b.is_empty())
}

/// 把一个配方套到参数表上（无条件）；返回每处改动。
pub fn apply_recipe(params: &mut Params, recipe: &CatalogRecipe) -> Result<Vec<(String, f32, f32)>, String> {
    apply_recipe_in(params, recipe, &RecipeContext::default())
}

/// 带环境：不满足 `when` 的步骤跳过。
pub fn apply_recipe_in(params: &mut Params, recipe: &CatalogRecipe, context: &RecipeContext) -> Result<Vec<(String, f32, f32)>, String> {
    let mut changes = Vec::new();
    for step in &recipe.steps {
        if !context.allows(&step.when) {
            continue;
        }
        for (name, &value) in &step.params {
            let before = params.get_f32(name);
            if !params.set_f32(name, value) {
                return Err(format!("配方 {} 的参数 {name}：不是数值参数", recipe.id));
            }
            changes.push((name.clone(), before, value));
        }
    }
    Ok(changes)
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string())
}

/// 单个包：解析 + 字段检查 + 版本门。
pub fn load_pack(path: &Path) -> Result<Pack, String> {
    // 两种形态：`packs/foo.json`（单文件）和 `packs/foo/pack.json`（带 .cube 的目录包）
    let file = if path.is_dir() { path.join("pack.json") } else { path.to_path_buf() };
    let base = file.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let text = std::fs::read_to_string(&file).map_err(|e| format!("读不了 {}：{e}", file.display()))?;
    let text = text.trim_start_matches('\u{feff}');
    let mut pack: Pack = serde_json::from_str(text).map_err(|e| format!("解析失败：{e}"))?;
    if pack.id.trim().is_empty() {
        return Err("缺少 id".into());
    }
    if pack.name.trim().is_empty() {
        pack.name = pack.id.clone();
    }
    if !api_compatible(&pack.api) {
        return Err(format!("需要宿主 API {}，当前是 {API}", pack.api));
    }
    let mut warnings: Vec<String> = Vec::new();
    for skill in &mut pack.skills {
        if skill.id.trim().is_empty() {
            return Err("有技能缺少 id".into());
        }
        check_params(&mut warnings, format!("技能 {}", skill.id), &skill.params);
        if let Some(bad) = skill.groups.iter().find(|g| crate::groups::GROUPS.iter().all(|(known, _)| known != *g)) {
            warnings.push(format!("技能 {} 引用了不存在的组 {bad}（会被忽略）", skill.id));
            skill.groups.retain(|g| crate::groups::GROUPS.iter().any(|(known, _)| known == g));
        }
    }
    for preset in &pack.presets {
        if preset.id.trim().is_empty() {
            return Err("有预设缺少 id".into());
        }
        let names: Vec<String> = preset.params.keys().cloned().collect();
        check_params(&mut warnings, format!("预设 {}", preset.id), &names);
    }
    // 滤镜：文件必须在包目录里；缺文件只警告并丢掉这一条。
    pack.luts.retain(|lut| {
        if lut.id.trim().is_empty() {
            warnings.push("有滤镜缺少 id（已忽略）".into());
            return false;
        }
        let file = base.join(&lut.file);
        if file.is_file() {
            true
        } else {
            warnings.push(format!("滤镜 {} 找不到文件 {}（已忽略）", lut.id, file.display()));
            false
        }
    });
    for lut in &mut pack.luts {
        if lut.name.trim().is_empty() {
            lut.name = lut.id.clone();
        }
        lut.intensity = lut.intensity.clamp(0.0, 100.0);
    }
    // 配方：步骤里的参数要存在。
    for recipe in &pack.recipes {
        if recipe.id.trim().is_empty() {
            return Err("有配方缺少 id".into());
        }
        for (index, step) in recipe.steps.iter().enumerate() {
            let names: Vec<String> = step.params.keys().cloned().collect();
            check_params(&mut warnings, format!("配方 {} 第 {} 步", recipe.id, index + 1), &names);
        }
    }
    pack.warnings = warnings;
    pack.path = file;
    pack.base = base;
    Ok(pack)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("lumaisle-packs-{}-{}-{}", std::process::id(), crate::ai::now(), n));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(dir: &Path, name: &str, body: &str) {
        std::fs::write(dir.join(name), body).unwrap();
    }

    #[test]
    fn api_range_accepts_one_x() {
        for ok in ["", "1", "1.0", "^1", "^1.2", "~1", "v1"] {
            assert!(api_compatible(ok), "{ok}");
        }
        for bad in ["2", "^2", "0.9", "abc"] {
            assert!(!api_compatible(bad), "{bad}");
        }
    }

    #[test]
    fn a_pack_adds_and_overrides_skills() {
        let dir = dir();
        write(
            &dir,
            "studio.json",
            r#"{"id":"studio","name":"影楼","version":"1","api":"^1","skills":[
                {"id":"studio-soft","title":"影楼柔光","description":"低饱和","groups":[2,15],"body":"- 少动对比"}]}"#,
        );
        let catalog = load_from(&dir);
        assert_eq!(catalog.packs.len(), 1);
        assert!(catalog.problems.is_empty(), "{:?}", catalog.problems);
        let skill = catalog.skill("studio-soft").expect("skill");
        assert_eq!(skill.title, "影楼柔光");
        assert_eq!(skill.groups, vec![2, 15]);
    }

    #[test]
    fn a_pack_can_override_a_builtin_and_says_so() {
        let dir = dir();
        write(
            &dir,
            "mine.json",
            r#"{"id":"mine","name":"我的","skills":[{"id":"portrait","title":"我的人像","groups":[2]}]}"#,
        );
        let catalog = load_from(&dir);
        assert!(catalog.overridden.contains(&"portrait".to_string()));
        assert_eq!(catalog.skill("portrait").map(|s| s.title.as_str()), Some("我的人像"));
    }

    #[test]
    fn two_packs_with_one_skill_id_report_a_conflict() {
        let dir = dir();
        write(&dir, "a.json", r#"{"id":"a","name":"A","skills":[{"id":"dup","title":"先到"}]}"#);
        write(&dir, "b.json", r#"{"id":"b","name":"B","skills":[{"id":"dup","title":"后到"}]}"#);
        let catalog = load_from(&dir);
        assert_eq!(catalog.skill("dup").map(|s| s.title.as_str()), Some("先到"));
        assert_eq!(catalog.conflicts.len(), 1);
    }

    #[test]
    fn broken_and_incompatible_packs_are_reported_not_fatal() {
        let dir = dir();
        write(&dir, "broken.json", "{ nope");
        write(&dir, "future.json", r#"{"id":"future","name":"F","api":"^2","skills":[]}"#);
        write(&dir, "good.json", r#"{"id":"good","name":"G","skills":[{"id":"ok"}]}"#);
        let catalog = load_from(&dir);
        assert_eq!(catalog.packs.len(), 1, "{:?}", catalog.packs);
        assert!(catalog.problems.iter().any(|p| p.contains("broken.json")));
        assert!(catalog.problems.iter().any(|p| p.contains("future.json") && p.contains("API")));
        assert!(catalog.skill("ok").is_some());
    }

    #[test]
    fn a_disabled_pack_does_not_take_a_builtin_with_it() {
        let dir = dir();
        write(&dir, "mine.json", r#"{"id":"mine","name":"我的","skills":[{"id":"portrait","title":"我的人像"}]}"#);
        write(&dir, "packs.json", r#"{"off":["mine"]}"#);
        let catalog = load_from(&dir);
        assert_eq!(catalog.skill("portrait").map(|s| s.title.as_str()), Some("人像美化"));
        assert!(catalog.overridden.is_empty());
    }

    #[test]
    fn a_directory_pack_carries_luts_recipes_and_namespaced_skills() {
        let root = dir();
        let pack_dir = root.join("looks");
        std::fs::create_dir_all(&pack_dir).unwrap();
        std::fs::write(pack_dir.join("warm.cube"), "TITLE \"warm\"
LUT_3D_SIZE 2
0 0 0
1 0 0
0 1 0
1 1 0
0 0 1
1 0 1
0 1 1
1 1 1
").unwrap();
        write(
            &pack_dir,
            "pack.json",
            r#"{"id":"looks","name":"影楼","luts":[{"id":"warm","name":"暖调","file":"warm.cube","intensity":60}],
                "skills":[{"id":"warm-skill","title":"暖调技能"}],
                "recipes":[{"id":"portrait-basic","name":"人像基础","steps":[
                    {"params":{"whilening_skin_value":20}},{"params":{"texture_smooth_value":30}}]}]}"#,
        );
        let catalog = load_from(&root);
        assert!(catalog.problems.is_empty(), "{:?}", catalog.problems);
        let lut = catalog.lut("warm").expect("lut");
        assert!(lut.path.is_file());
        assert_eq!(lut.intensity, 60.0);
        assert!(catalog.lut("looks/warm").is_some(), "命名空间写法");
        // 命名空间找技能
        assert!(catalog.skill("looks/warm-skill").is_some());
        let recipe = catalog.recipe("portrait-basic").expect("recipe");
        let mut params = Params::default();
        let changes = apply_recipe(&mut params, recipe).expect("apply");
        assert_eq!(changes.len(), 2);
        let map = params.to_map();
        assert_eq!(map.get("whilening_skin_value").and_then(|v| v.as_f64()), Some(20.0));
        assert_eq!(map.get("texture_smooth_value").and_then(|v| v.as_f64()), Some(30.0));
    }

    #[test]
    fn pack_textures_are_copied_and_removed_by_sync() {
        let root = dir();
        let pack_dir = root.join("looks");
        std::fs::create_dir_all(&pack_dir).unwrap();
        // 2×2 的 PNG 就行
        let img = crate::image::ImageF::new(2, 2);
        let png = crate::io::encode(&img, &crate::io::ExportSettings { format: crate::io::Format::Png, ..Default::default() }, None).unwrap();
        std::fs::write(pack_dir.join("l.png"), &png).unwrap();
        std::fs::write(pack_dir.join("r.png"), &png).unwrap();
        write(
            &pack_dir,
            "pack.json",
            r#"{"id":"looks","name":"贴图包","textures":[
                {"kind":"eyemakeup","index":9,"left":"l.png","right":"r.png"},
                {"kind":"blush","index":13,"file":"l.png"}]}"#,
        );
        let catalog = load_from(&root);
        assert!(catalog.problems.is_empty(), "{:?}", catalog.problems);
        assert_eq!(catalog.textures.len(), 2);

        let dest = dir();
        let notes = sync_textures_to(&catalog, &dest).expect("sync");
        assert!(dest.join("left_eyemakeup9.png").is_file(), "{notes:?}");
        assert!(dest.join("right_eyemakeup9.png").is_file());
        assert!(dest.join("blush13.png").is_file());

        // 关掉这个包后，同步把文件删掉，但用户自己放的文件不碰
        std::fs::write(dest.join("mine.png"), b"x").unwrap();
        let mut off = catalog.clone();
        off.textures.clear();
        sync_textures_to(&off, &dest).expect("sync off");
        assert!(!dest.join("left_eyemakeup9.png").exists());
        assert!(dest.join("mine.png").is_file(), "不在清单里的文件不动");
    }

    #[test]
    fn a_texture_with_a_missing_file_is_a_problem() {
        let root = dir();
        let pack_dir = root.join("p");
        std::fs::create_dir_all(&pack_dir).unwrap();
        write(&pack_dir, "pack.json", r#"{"id":"p","name":"P","textures":[{"kind":"eyeliner","index":3,"left":"nope.png"}]}"#);
        let catalog = load_from(&root);
        assert!(catalog.textures.is_empty());
        assert!(catalog.problems.iter().any(|p| p.contains("nope.png")), "{:?}", catalog.problems);
    }

    #[test]
    fn recipe_steps_skip_when_their_condition_fails() {
        let recipe = CatalogRecipe {
            pack: "p".into(),
            id: "r".into(),
            name: "r".into(),
            description: String::new(),
            steps: vec![
                PackStep { note: String::new(), params: [("whilening_skin_value".to_string(), 10.0)].into_iter().collect(), when: StepWhen::default() },
                PackStep {
                    note: String::new(),
                    params: [("brightening_skin_tone_value".to_string(), 20.0)].into_iter().collect(),
                    when: StepWhen { face: Some(false), orientation: None },
                },
                PackStep {
                    note: String::new(),
                    params: [("exposure_c".to_string(), 5.0)].into_iter().collect(),
                    when: StepWhen { face: None, orientation: Some("landscape".into()) },
                },
            ],
        };
        let mut params = Params::default();
        let landscape_with_face = RecipeContext { face: Some(true), width: 1600, height: 1067 };
        let changes = apply_recipe_in(&mut params, &recipe, &landscape_with_face).expect("apply");
        let names: Vec<&str> = changes.iter().map(|c| c.0.as_str()).collect();
        assert!(names.contains(&"whilening_skin_value"));
        assert!(names.contains(&"exposure_c"), "横图：带 orientation 的步骤生效");
        assert!(!names.contains(&"brightening_skin_tone_value"), "有脸时跳过 face:false 的步骤");

        let mut portrait_without_face = Params::default();
        let context = RecipeContext { face: Some(false), width: 1000, height: 1500 };
        let changes = apply_recipe_in(&mut portrait_without_face, &recipe, &context).expect("apply");
        let names: Vec<&str> = changes.iter().map(|c| c.0.as_str()).collect();
        assert!(names.contains(&"brightening_skin_tone_value"));
        assert!(!names.contains(&"exposure_c"), "竖图：跳过 landscape 的步骤");
    }

    #[test]
    fn a_pack_id_wins_over_an_alias_and_print_pairs_work_as_names() {
        let mut catalog = Catalog::default();
        catalog.luts.push(CatalogLut {
            id: "cc".into(), name: "Custom".into(), pack: "mine".into(),
            path: "custom.cube".into(), intensity: 41.,
        });
        add_builtin_luts(&mut catalog);
        assert_eq!(catalog.lut("cc").unwrap().pack, "mine");
        assert_eq!(catalog.lut("mine/cc").unwrap().pack, "mine");
        assert_eq!(catalog.lut("富士CC").unwrap().id, "fuji-classic-chrome");
        assert_eq!(catalog.lut("250D / 2383").unwrap().id, "vision3-250d-2383");
        assert!(catalog.lut("Z:/looks/CC.cube").is_none());
    }

    #[test]
    fn a_missing_lut_file_is_a_warning() {
        let root = dir();
        let pack_dir = root.join("p");
        std::fs::create_dir_all(&pack_dir).unwrap();
        write(&pack_dir, "pack.json", r#"{"id":"p","name":"P","luts":[{"id":"gone","file":"gone.cube"}]}"#);
        let catalog = load_from(&root);
        assert!(catalog.luts.is_empty());
        assert!(catalog.problems.iter().any(|p| p.contains("gone.cube")), "{:?}", catalog.problems);
    }

    #[test]
    fn a_pack_adds_a_preset_and_can_override_a_builtin_one() {
        let dir = dir();
        write(
            &dir,
            "looks.json",
            r#"{"id":"looks","name":"我的预设","presets":[
                {"id":"1-preset","name":"我的特写","params":{"exposure_c":10,"contrast_c":5}},
                {"id":"my-look","name":"自定义","params":{"whilening_skin_value":30}}]}"#,
        );
        let catalog = load_from(&dir);
        assert!(catalog.problems.is_empty(), "{:?}", catalog.problems);
        assert!(catalog.presets.iter().any(|p| p.id == "my-look"));
        assert_eq!(catalog.presets.iter().find(|p| p.id == "1-preset").map(|p| p.name.as_str()), Some("我的特写"));
        assert!(catalog.overridden_presets.contains(&"1-preset".to_string()));
        // 原有 14 个内置 + 1 个新预设；覆盖不增加数量
        assert_eq!(catalog.presets.len(), crate::presets::portrait().len() + 1);
    }

    #[test]
    fn unknown_params_and_groups_are_warnings_not_failures() {
        let dir = dir();
        write(
            &dir,
            "sloppy.json",
            r#"{"id":"sloppy","name":"手写的","skills":[
                {"id":"s","groups":[2,99],"params":["no_such_param"],"body":"x"}],
                "presets":[{"id":"p","params":{"also_missing":3}}]}"#,
        );
        let catalog = load_from(&dir);
        assert_eq!(catalog.packs.len(), 1);
        assert!(catalog.problems.iter().any(|p| p.contains("no_such_param")), "{:?}", catalog.problems);
        assert!(catalog.problems.iter().any(|p| p.contains("also_missing")), "{:?}", catalog.problems);
        assert!(catalog.problems.iter().any(|p| p.contains("组 99")), "{:?}", catalog.problems);
        // 合法的组留下，非法的被剔除
        assert_eq!(catalog.skill("s").map(|s| s.groups.clone()), Some(vec![2]));
    }

    #[test]
    fn a_disabled_pack_keeps_its_skills_out_but_stays_listed() {
        let dir = dir();
        write(&dir, "p.json", r#"{"id":"p","name":"P","skills":[{"id":"p-skill"}]}"#);
        write(&dir, "packs.json", r#"{"off":["p"]}"#);
        let catalog = load_from(&dir);
        assert!(catalog.skill("p-skill").is_none());
        assert_eq!(catalog.packs.len(), 1);
        assert!(!catalog.packs[0].enabled);
    }
}

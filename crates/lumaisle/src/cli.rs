//! The command line: the same engine as the window, without the window.

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Args, Parser, Subcommand};
use lumacore::{
    batch::{self, BatchOptions},
    crop::Crop,
    io::{self, ExportSettings, Format},
    params::Params,
    presets,
    project::Project,
};

#[derive(Parser)]
#[command(name = "LumaIsle", version, about = "光屿修图 · LumaIsle", long_about = None)]
struct Cli {
    /// 使用 Windows DirectML 运行支持的本地模型
    #[arg(long,global=true,conflicts_with="cpu")]
    gpu: bool,
    /// 即使使用 DirectML，RGB AI 降噪也单独使用 CPU
    #[arg(long,global=true,conflicts_with="cpu")]
    cpu_denoise: bool,
    /// 强制只使用 CPU
    #[arg(long,global=true)]
    cpu: bool,
    /// 从拾帧 Framepick 导入选片清单（只读，不会删除清单）
    #[arg(long, global = true, value_name = "PATH")]
    import_manifest: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 启动图形界面
    Gui(GuiArgs),
    /// 处理一张图片并导出
    Process(ProcessArgs),
    /// 离线测光、比较六种智能调色，按需输出成片、工程或记录偏好
    Looks(crate::look_desk::LookArgs),
    /// 用同一组参数处理整个文件夹
    Batch(BatchArgs),
    /// 按每组标准片匹配、筛选异常片，写入可核对的新交付目录
    Deliver(crate::studio_batch::DeliverArgs),
    /// 用实拍与标准色卡图或 RGB 样本拟合线性相机标定矩阵
    Calibrate {
        /// 各色块的测量值与标准值 JSON
        #[arg(long,conflicts_with_all=["image","reference","columns","rows","name","project","working_space"])]
        chart: Option<PathBuf>,
        /// 实拍的正向色卡，画面刚好填满网格
        #[arg(short,long,visible_alias="input",requires="reference",required_unless_present="chart")]
        image: Option<PathBuf>,
        /// 相同排列的标准色卡图
        #[arg(long,requires="image")]
        reference: Option<PathBuf>,
        /// 网格列数，默认 6 列
        #[arg(long,value_parser=clap::value_parser!(u8).range(2..=64))]
        columns:Option<u8>,
        /// 网格行数，默认 4 行
        #[arg(long,value_parser=clap::value_parser!(u8).range(2..=64))]
        rows:Option<u8>,
        /// 如机身、光源和日期
        #[arg(long)]
        name:Option<String>,
        /// 仅沿用工程中的机身显影参数和工作空间
        #[arg(long)]
        project:Option<PathBuf>,
        #[arg(long,value_parser=parse_space)]
        working_space:Option<ColorSpace>,
        /// 输出新的 .json 标定配置，重名时另起文件
        #[arg(short,long)]
        output:PathBuf,
    },
    /// 将同机身、同工作空间的两份单光源标定合成一份可调光源色温的配置
    PairCalibration {
        #[arg(long)] warm:PathBuf,
        #[arg(long)] cool:PathBuf,
        #[arg(long)] warm_k:u16,
        #[arg(long)] cool_k:u16,
        #[arg(long)] light_k:u16,
        #[arg(short,long)] output:PathBuf,
    },
    /// 准备订阅修图工作目录，仅在本地生成底稿、提示词和可发送的 PNG
    PrepareEdit {
        #[command(flatten)]
        common: Common,
        #[arg(short,long)]
        input: PathBuf,
        #[arg(short,long)]
        output: PathBuf,
        #[arg(long, conflicts_with_all=["extend","full"],required_unless_present_any=["extend","full"])]
        selection: Option<std::num::NonZeroUsize>,
        /// 把选中蒙版上的调色保留在底稿里，回贴结果时保留原调色
        #[arg(long,requires="selection")]
        preserve_grade:bool,
        /// 限制选区范围，按裁后画面左、上、右、下输入 0..1 小数
        #[arg(long,requires="selection",value_delimiter=',',num_args=1..=4)]
        clip: Option<Vec<f32>>,
        /// 同组参考，使用个人选择的图片或之前的透明成片图层
        #[arg(long,requires_all=["selection","style_kind"])]
        style_image: Option<PathBuf>,
        #[arg(long,requires="style_image",value_parser=["outfit","background"])]
        style_kind: Option<String>,
        #[arg(long,value_delimiter=',',num_args=1..=4,conflicts_with="full")]
        extend: Option<Vec<u8>>,
        #[arg(long)]
        full: bool,
        #[arg(long)]
        prompt: String,
    },
    /// 将下载的成片按任务软蒙版回贴，不联网
    FinishEdit {
        #[arg(long)]
        task: PathBuf,
        #[arg(short,long)]
        input: PathBuf,
        #[arg(long)]
        center_crop: bool,
        /// 仅在本地重新融合轮廓，强度 0–100
        #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u8).range(0..=100))]
        blend_edge: u8,
        /// 使用选区外的原图和回图估算亮度与颜色偏移，限局部任务
        #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u8).range(0..=100))]
        match_light:u8,
        /// 对生成结果中识别出的衣料匹配目标 RGB，例如 2D3E61
        #[arg(long)]
        fabric_color:Option<String>,
        /// 本机衣色调整量，非零时只在可见衣物区域生效
        #[arg(long,requires="fabric_color",value_parser=clap::value_parser!(u8).range(0..=100))]
        fabric_amount:Option<u8>,

        /// 局部补边及保护笔触 JSON 数组，画布坐标和半径为百分比
        #[arg(long)]
        edge_strokes: Option<PathBuf>,
    },
    /// 离线检查已有回图与原任务的匹配程度
    InspectEdit {
        #[arg(long)]
        task: PathBuf,
        #[arg(short,long)]
        input: PathBuf,
    },
    /// 检查本机 Magpie 生图服务，不发送照片
    ImageProviders {
        /// 仅检查 Antigravity 的个人账号登录和基础额度
        #[arg(long)]
        google: bool,
    },
    /// 仅检查 Chrome 助手、Gemini 应用登录和新对话，不上传文件
    GeminiAppCheck,
    /// 从已提交的 Gemini 应用对话中取回成片，不提交新消息或图片
    GeminiAppRecover {
        #[arg(long)]
        task: PathBuf,
        #[arg(long)]
        conversation: Option<String>,
    },
    /// 使用 Chrome 内的 Gemini App 进行一次图片编辑
    GeminiAppEdit {
        #[arg(long)]
        task: PathBuf,
        #[arg(long,required=true)]
        confirm_send: bool,
    },
    /// 显式使用已登录的 Antigravity 账号请求一次图片编辑
    GeminiEdit {
        #[arg(long)]
        task: PathBuf,
        #[arg(long,required=true)]
        confirm_send: bool,
    },
    /// 仅通过本机 Magpie 指定的 ChatGPT 订阅通道生成一张图
    MagpieEdit {
        #[arg(long)]
        task: PathBuf,
        /// 确认发送本任务 upload 图片与提示词，消耗账号额度
        #[arg(long, required=true)]
        confirm_send: bool,
        /// 使用已有任务号取回图片，不重复生成
        #[arg(long)]
        result_id: Option<String>,
    },
    /// 本地创成式填充或向外扩图，输出新的 PNG，不覆盖旧文件
    Generate {
        #[command(flatten)]
        common: Common,
        #[arg(short,long)]
        input: PathBuf,
        #[arg(short,long)]
        output: PathBuf,
        /// 指定局部蒙版序号，从 1 开始
        #[arg(long,required_unless_present="extend", conflicts_with="extend")]
        selection: Option<std::num::NonZeroUsize>,
        /// 依次为左、上、右、下扩展比例，逗号分隔，每侧 0–60
        #[arg(long,value_delimiter=',',num_args=1..=4)]
        extend: Option<Vec<u8>>,
        #[arg(long)]
        prompt: String,
        #[arg(long,default_value_t=16)]
        steps: u8,
        #[arg(long,default_value_t=42)]
        seed: u32,
        /// 采用 LCM 低秩权重进行小尺寸预览，建议 4–6 步
        #[arg(long)]
        fast: bool,
        /// 本机生成模式。auto 会在平滑区域为新增物体收紧取景，original 沿用旧参数
        #[arg(long, default_value="auto",value_parser=["auto","object","original"])]
        fill_mode:String,
        /// 物体生成仅得到色块时在本机换种子再试一次
        #[arg(long,requires="selection")]
        retry_flat:bool,
        /// 对生成结果中识别出的衣料匹配目标 RGB，例如 2D3E61
        #[arg(long)]
        fabric_color:Option<String>,
        /// 本机衣色调整量，非零时只在可见衣物区域生效
        #[arg(long,requires="fabric_color",value_parser=clap::value_parser!(u8).range(0..=100))]
        fabric_amount:Option<u8>,

        /// 使用 1.7 版本的随机噪声序列
        #[arg(long)]
        legacy_noise:bool,
        /// 另存带透明度的独立生成图层并保留原调色，限局部任务
        #[arg(long,requires="selection")]
        layer:bool,
    },
    /// 提取支持的 PSD 或 PSB 普通像素图层到一个尚不存在的目录
    ExtractPsd {
        #[arg(short,long)]
        input: PathBuf,
        #[arg(short,long)]
        output: PathBuf,
    },
    /// 本地同人候选检查，只返回相似度与位置，不修改照片和工程
    FaceMatches {
        /// 已保存分人精修的来源工程
        #[arg(long)]
        project: PathBuf,
        /// 分人设置序号（从 1 开始）
        #[arg(long,default_value_t=1)]
        person: usize,
        /// 候选照片
        #[arg(required=true)]
        photos: Vec<PathBuf>,
    },
    /// 检查 .dcp 相机色彩配置的机型、光源与表格
    DcpInfo { file: PathBuf },
    /// 直接从 RAW 显影至 16 位 TIFF 母版，跳过后期图层和裁切
    RawMaster {
        #[arg(short,long)] input:PathBuf,
        #[arg(short,long)] output:PathBuf,
        #[arg(long)] project:Option<PathBuf>,
        #[command(flatten)] development:Development,
        #[arg(long,default_value="prophoto-rgb",value_parser=parse_space)] color_space: ColorSpace,
    },
    /// 导出 Lightroom / Camera Raw XMP 旁车文件
    XmpExport {
        /// 写成不含照片元数据和裁切的 Camera Raw 预设
        #[arg(long)] preset_name:Option<String>,
        #[arg(short,long)] input:PathBuf,
        #[arg(short,long)] output:Option<PathBuf>,
        #[arg(long)] project:Option<PathBuf>,
    },
    /// 读取 XMP 旁车文件并生成可继续编辑的光屿工程
    XmpImport {
        #[arg(long)] project:Option<PathBuf>,
        #[arg(short,long)] input:PathBuf,
        #[arg(long)] xmp:Option<PathBuf>,
        #[arg(short,long)] output:PathBuf,
    },
    /// 包围曝光合成。可输出线性 Radiance HDR，或映射后的 16 位 TIFF/PNG
    HdrMerge {
        #[arg(short,long)] output: PathBuf,
        #[arg(long)] deghost: bool,
        #[arg(long)] no_align:bool,
        #[arg(long)] crop:bool,
        #[arg(long,value_delimiter=',',allow_hyphen_values=true)] ev:Vec<f32>,
        #[arg(long,default_value_t=65)] strength:u8,
        #[arg(long,default_value_t=0)] long_edge:u32,
        #[arg(required=true)] input: Vec<PathBuf>,
    },
    /// 平面、圆柱或球面全景。分组包围曝光用 --bracket 3
    Panorama {
        #[arg(short,long)] output:PathBuf,
        #[arg(long,default_value="plane",value_parser=["plane","cylinder","sphere"])] projection:String,
        #[arg(long,default_value_t=0.9)] focal:f32,
        #[arg(long)] keep_edges:bool,
        #[arg(long,default_value_t=0)] bracket:u8,
        #[arg(long,default_value_t=0)] long_edge:u32,
        #[arg(required=true)] input:Vec<PathBuf>
    },
    /// 从 ICC/ICM 配置生成左右软打样对照图
    SoftProof{
        #[arg(short,long)] input:PathBuf,
        #[arg(short,long)] output:PathBuf,
        #[arg(long)] icc:PathBuf,
        #[arg(long)] gamut:bool,
        #[arg(long)] perceptual:bool,
        #[arg(long)] no_paper:bool,
        #[arg(long)] project:Option<PathBuf>,
    },
    /// 排版为打印 PDF 或单页 JPG
    PrintSheet{
        #[arg(short,long)] output:PathBuf,
        #[arg(long,default_value="a4")] sheet:String,
        #[arg(long,default_value_t=2)] columns:u8,
        #[arg(long,default_value_t=3)] rows:u8,
        #[arg(long,default_value_t=8)] margin:u8,
        #[arg(long,default_value_t=300)] dpi:u16,
        #[arg(long)] landscape:bool,
        #[arg(long)] fill:bool,
        #[arg(long)] no_numbers:bool,
        #[arg(long,default_value_t=35)] sharpen:u8,
        #[arg(required=true)] input:Vec<PathBuf>
    },
    /// 检测照片水平线与垂直线，以可编辑的工程保存透视建议
    Upright{#[arg(short,long)]input:PathBuf,#[arg(short,long)]output:PathBuf},
    /// 将多个单图工程保存到新建的光屿 SQLite 目录，不复制照片
    CatalogSave{
        #[arg(short,long)] output:PathBuf,
        #[arg(required=true)] projects:Vec<PathBuf>,
    },
    /// 只读扫描光屿或 Lightroom Classic 目录，可将本页记录导出到新的工程目录
    CatalogImport{
        #[arg(short,long)] input:PathBuf,
        #[arg(long)] root:Option<PathBuf>,
        #[arg(short,long)] output:Option<PathBuf>,
        #[arg(long,default_value_t=0)] offset:usize,
        #[arg(long,default_value_t=100,value_parser=clap::value_parser!(u16).range(1..=500))] limit:u16
    },
    /// 列出内置 RAW 镜头库，支持按镜头名称或厂商筛选
    LensCatalog { query: Option<String> },
    /// 查看图片信息
    Info {
        /// 图片文件
        file: PathBuf,
    },
    /// 起一个本地 HTTP 接口（/v1/render、/v1/ai…），给脚本和网页用
    Serve(ServeCliArgs),
    /// 逐个效果跑一遍，证明「已接入」不是文档里的一句话
    Verify(VerifyArgs),
    /// 管理扩展包（技能包）：列表 / 启用 / 关闭 / 安装 / 删除
    Packs(PacksArgs),
    /// 检查运行环境：模型、贴图、字体、ONNX 运行时、AI 网关
    Doctor(DoctorArgs),
    /// 用一句中文指令调用 AI 模型改参数（magpie 的 OpenAI 兼容接口）
    Ai(AiArgs),
    /// 列出可执行的 AI 修图工具、范围、别名和需要手动操作的功能
    AiTools,
    /// 列出内置经典 LUT 或将其中一个导出为标准 .cube
    Luts {
        /// 按品牌、胶片别名、型号或题材筛选，如 富士、CC、柯达 NC、500T
        #[arg(long,conflicts_with="export")] search:Option<String>,
        #[arg(long,requires="output")] export:Option<String>,
        #[arg(short,long,requires="export")] output:Option<PathBuf>,
        #[arg(long,conflicts_with="export")] json:bool,
    },
    /// 列出内置的人像预设
    /// 预设：默认列出内置预设；--export 导出成 JSON，--import 导入用户预设
    Presets {
        /// 把内置预设写成 JSON 文件
        #[arg(long)]
        export: Option<PathBuf>,
        /// 导入一份预设 JSON（保存到用户配置目录）
        #[arg(long)]
        import: Option<PathBuf>,
    },
}

/// What the window should do when it opens.
#[derive(Clone, Debug, Default, Args)]
pub struct GuiArgs {
    /// 仅本次预览使用 system / srgb 或 RGB 显示器 ICC 路径，不改工程或用户设置
    #[arg(long)]
    pub monitor_profile: Option<PathBuf>,
    /// 启动时导入 Framepick `.framepick.json` 清单
    #[arg(skip)]
    pub import_manifest: Option<PathBuf>,
    /// 打开之前准备的订阅任务，不会自动发送
    #[arg(long)]
    pub edit_task: Option<PathBuf>,
    /// 离线试修工具操作记录，须手动确认才能应用
    #[arg(long, requires="open", conflicts_with_all=["edit_task","queue_dir","export"])]
    pub review_plan: Option<PathBuf>,
    /// 读取本机批量任务，不保存发送授权，也不自动提交
    #[arg(long,conflicts_with="edit_task")]
    pub queue_dir: Option<PathBuf>,
    /// 启动时打开的图片
    #[arg(long)]
    pub open: Option<PathBuf>,
    /// 启动时载入的参数表或工程文件（JSON）
    #[arg(long)]
    pub params: Option<PathBuf>,
    /// 启动后按界面上的导出流程写到这个文件
    #[arg(long)]
    pub export: Option<PathBuf>,
    /// 把启动和导出的结果写进这个文件，供自动检查使用
    #[arg(long)]
    pub report: Option<PathBuf>,
    /// 导出完成后退出
    #[arg(long)]
    pub quit: bool,
    /// 打开时滚动到这一组（组名，如「曲线」，或组号）
    #[arg(long)]
    pub panel: Option<String>,
    /// 渲染首帧后截取窗口 PNG 保存到该路径（用于可视化验收）
    #[arg(long)]
    pub screenshot: Option<PathBuf>,
    /// 窗口初始宽度（逻辑像素）
    #[arg(long)]
    pub window_width: Option<f32>,
    /// 窗口初始高度（逻辑像素）
    #[arg(long)]
    pub window_height: Option<f32>,
    /// 初始主题：dark（默认清透暗玻璃）或 light（明亮冰川玻璃）
    #[arg(long, value_name = "dark|light")]
    pub theme: Option<String>,
}

use lumacore::io::ColorSpace;
use lumacore::lab::{self,Action,Request};

fn render_lab(input:Vec<PathBuf>,output:&Path,request:Request,project:Option<&Path>)->Result<String,String>{
    let mut inputs:Vec<_>=input.into_iter().map(lab::Input::source).collect();
    if let Some(path)=project{
        inputs[0].options=prepare(&Common{project:Some(path.to_owned()),engine:"rust".into(),..Default::default()},Some(Format::Tiff))?;
    }
    let result=lab::run(inputs,Some(output),&request,&false.into(),|_,_|{})?;
    serde_json::to_string(&result).map_err(|e|e.to_string())
}

fn parse_space(name:&str)->Result<ColorSpace,String>{
    match name.to_ascii_lowercase().replace(['-','_',' '],"").as_str(){
        "srgb"=>Ok(ColorSpace::Srgb),"displayp3"|"p3"=>Ok(ColorSpace::DisplayP3),
        "adobergb"=>Ok(ColorSpace::AdobeRgb),"prophotorgb"|"prophoto"=>Ok(ColorSpace::ProPhotoRgb),
        _=>Err("请选择 srgb、display-p3、adobe-rgb 或 prophoto-rgb".into())
    }
}

#[derive(Default,Args)]
struct Development {
    /// RAW 线性曝光补偿，−5 至 5 EV
    #[arg(long,allow_hyphen_values=true)] raw_ev:Option<f32>,
    /// RAW 色温 2500–12000 K，0 采用拍摄值
    #[arg(long)] raw_kelvin:Option<u16>,
    /// RAW 色调，−100 至 100
    #[arg(long,allow_hyphen_values=true)] raw_tint:Option<i16>,
    /// RAW 高光重建及压缩，0–100
    #[arg(long)] raw_recovery:Option<u8>,
    /// Bayer 去马赛克前降噪，0–100
    #[arg(long)] raw_denoise:Option<u8>,
    /// RawNIND 感光域 AI 降噪与去马赛克，开启后代替快速 RAW 降噪
    #[arg(long,conflicts_with="raw_denoise")] raw_ai_denoise:Option<u8>,
    /// 感光黑电平相对机身标定的偏移，单位 DN
    #[arg(long,allow_hyphen_values=true)] raw_black_offset:Option<i16>,
    /// 感光白电平相对机身标定的偏移，单位 DN
    #[arg(long,allow_hyphen_values=true)] raw_white_offset:Option<i16>,
    /// 三色 Bayer 去马赛克，支持 ppg 或 bilinear
    #[arg(long,value_parser=["ppg","bilinear"])] raw_demosaic:Option<String>,
    /// 与当前机型匹配的 DCP
    #[arg(long)] dcp:Option<PathBuf>,
    /// 同时启用 DCP 自带的风格表及曲线
    #[arg(long)] dcp_look:bool,
}
impl Development{
    fn apply(&self,r:&mut lumacore::raw::Settings)->Result<(),String>{
        if let Some(v)=self.raw_ev{r.exposure_ev=v;}
        if let Some(v)=self.raw_kelvin{r.kelvin=v;}
        if let Some(v)=self.raw_tint{r.tint=v;}
        if let Some(v)=self.raw_recovery{r.recovery=v;}
        if let Some(v)=self.raw_black_offset{r.black_offset=v;}
        if let Some(v)=self.raw_white_offset{r.white_offset=v;}
        if let Some(v)=&self.raw_demosaic{r.bilinear=v=="bilinear";}
        if let Some(v)=self.raw_denoise{r.denoise=v;r.neural=0;}
        if let Some(v)=self.raw_ai_denoise{r.neural=v;r.denoise=0;}
        if let Some(path)=&self.dcp {r.dcp=Some(std::path::absolute(path).map_err(|e|e.to_string())?);}
        r.look|=self.dcp_look;
        r.validate()
    }
}

#[derive(Default, Args)]
struct Common {
    #[command(flatten)]
    development: Development,
    /// 在转入 sRGB 之前选择工作空间，可用 srgb / display-p3 / adobe-rgb / prophoto-rgb
    #[arg(long,value_parser=parse_space)]
    working_space:Option<ColorSpace>,
    /// 载入 calibrate 命令生成的 JSON，默认使用该配置的工作空间
    #[arg(long,conflicts_with="clear_camera_profile")]
    camera_profile:Option<PathBuf>,
    /// 停用当前工程的相机标定
    #[arg(long)]
    clear_camera_profile:bool,
    /// 相机标定强度 0..100
    #[arg(long,conflicts_with="clear_camera_profile",value_parser=clap::value_parser!(u8).range(0..=100))]
    calibration_strength:Option<u8>,
    /// 双光源标定的场景色温，须介于两个实测色温之间。此参数不会改变白平衡
    #[arg(long,conflicts_with="clear_camera_profile")]
    light_k:Option<u16>,
    /// 线性曝光增益 −5..5 EV，适用于所有 RGB 和 RAW 原片
    #[arg(long,allow_hyphen_values=true)]
    linear_ev:Option<f32>,
    /// 线性色度 −100..100
    #[arg(long,allow_hyphen_values=true)]
    linear_chroma:Option<i16>,
    /// 输出色彩空间 srgb / display-p3 / adobe-rgb / prophoto-rgb
    #[arg(long,value_parser=parse_space)]
    color_space:Option<ColorSpace>,
    /// 根据 RAW 机身和镜头元数据自动选择畸变配置
    #[arg(long)]
    lens_profile: bool,
    /// 启用匹配的 RAW 镜头配置，同时校正畸变、横向色差与暗角
    #[arg(long)]
    lens_full: bool,
    /// 手动指定 RAW 镜头编号，用 lens-catalog 查询，JPEG 跳过
    #[arg(long, requires="lens_mm", conflicts_with_all=["lens_profile","lens_full"])]
    lens_id: Option<u32>,
    /// 手动镜头校正使用的实际焦距，单位为毫米
    #[arg(long, requires="lens_id")]
    lens_mm: Option<f32>,
    /// 参数文件（JSON）：原软件格式的参数表，或本软件保存的工程文件
    #[arg(long, conflicts_with = "project")]
    params: Option<PathBuf>,
    /// 工程文件（JSON）
    #[arg(long)]
    project: Option<PathBuf>,
    /// 从工程中调出命名版本，保留导出设置和原工程
    #[arg(long, requires = "project")]
    edit_version: Option<String>,
    /// 输出格式 jpg / png / tiff / psd；单张处理不写时按输出文件的扩展名，批量处理不写时为 jpg
    #[arg(long)]
    format: Option<String>,
    /// JPEG 质量 1..100（原软件固定 95）
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
    quality: Option<u8>,
    /// 输出 16 位 TIFF
    #[arg(long)]
    tiff16: bool,
    /// 输出 16 位分层 PSD，色域由 --color-space 指定
    #[arg(long)]
    psd16: bool,
    /// 限制导出长边，不会放大小图。省略时沿用工程设置，新工程默认保留裁切后尺寸
    #[arg(long)]
    long_edge: Option<u32>,
    /// 本地超分辨率，按工作图放大至多 2 倍，长边上限优先
    #[arg(long)]
    super_resolution: bool,
    /// 使用可选 RealPLKSR 2× 照片超分模型，优先于快速模式
    #[arg(long)] realplksr:bool,
    /// 导出时轻度去模糊，0 关闭，100 最强
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100))]
    deblur: Option<u8>,
    /// 导出时 AI 降噪，0 关闭，100 最强
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100))]
    ai_denoise: Option<u8>,
    /// AI 降噪时保护头发、眼眉与皮肤细节
    #[arg(long)] portrait_protect:bool,
    /// 缩放完成后，按屏幕、哑光纸或光面纸进行输出锐化
    #[arg(long,value_parser=["off","screen","matte","glossy"])]
    output_sharpen: Option<String>,
    /// 覆盖单个参数，如 --set exposure_c=10，可重复
    #[arg(long = "set", value_name = "NAME=VALUE", value_parser = parse_set)]
    set: Vec<(String, f32)>,
    /// 导出时不保留 EXIF
    #[arg(long)]
    drop_exif: bool,
    /// 工作图长边上限。新工程默认原尺寸，最高 6000 万像素，细节和颗粒按工作图换算
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    working_px: Option<u32>,
    /// 使用内置渲染器
    #[arg(long, value_parser = ["rust"], default_value = "rust")]
    engine: String,
    /// 「仿色」或「参考光线匹配」的参考图：把这张图的影调与颜色迁移过来
    #[arg(long)]
    reference: Option<PathBuf>,
    /// 套用一个人预设（内置或扩展包里的；按名字或 id）
    #[arg(long)]
    preset: Option<String>,
    /// 预设强度，0 保持当前效果，100 使用完整配方
    #[arg(long, requires="preset", value_parser=clap::value_parser!(u8).range(0..=100))]
    preset_amount: Option<u8>,
    /// 套用一个配方（扩展包里的；按 id 或 包id/配方id）
    #[arg(long)]
    recipe: Option<String>,
    /// 套用内置或扩展包滤镜 ID，或提供一个 .cube 路径。用 luts 查看内置列表。
    #[arg(long)]
    lut: Option<String>,
}

#[derive(Args)]
struct ProcessArgs {
    #[command(flatten)]
    common: Common,
    /// 输入图片
    #[arg(short, long)]
    input: PathBuf,
    /// 输出文件
    #[arg(short, long)]
    output: PathBuf,
    /// 按局部调色列表序号（从 1 开始）单独输出灰度蒙版 PNG
    #[arg(long, conflicts_with="cutout", value_name="N")]
    mask_png: Option<std::num::NonZeroUsize>,
    /// 按局部调色列表序号（从 1 开始）输出透明抠图 PNG，使用局部调色前的工作图
    #[arg(long, value_name="N")]
    cutout: Option<std::num::NonZeroUsize>,
    /// 裁切矩形，相对原图的比例 x,y,w,h
    #[arg(long, value_name = "X,Y,W,H", value_parser = parse_rect)]
    crop: Option<[f32; 4]>,
    /// 顺时针旋转 0 / 90 / 180 / 270
    #[arg(long)]
    rotate: Option<u32>,
}

#[derive(Args)]
struct BatchArgs {
    #[command(flatten)]
    common: Common,
    /// 装有照片的文件夹
    #[arg(short, long)]
    input: PathBuf,
    /// 输出文件夹
    #[arg(short, long)]
    output: PathBuf,
    /// 覆盖同名文件；不写则另起 "文件名 (1).jpg" 这样的名字
    #[arg(long)]
    overwrite: bool,
    /// 并行处理的线程数；0 表示按机器自动
    #[arg(long, default_value_t = 0)]
    jobs: usize,
    /// 限制同时处理的原图张数（仅 Rust 引擎）；0 沿用 --jobs 的默认行为
    #[arg(long, default_value_t = 0)]
    max_in_flight: usize,
    /// 输出命名规则，可用 {name} {index} {date}
    #[arg(long)]
    name_pattern: Option<String>,
}

#[derive(Args)]
struct DoctorArgs {
    /// 顺便跑一遍这张图，确认整条管线不崩
    #[arg(short, long)]
    input: Option<PathBuf>,
    /// 输出 JSON（给脚本用）
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct ServeCliArgs {
    #[command(flatten)]
    common: Common,
    /// 要渲染的图片（/v1/render 用；不给就只能查参数和技能）
    #[arg(short, long)]
    input: Option<PathBuf>,
    /// 监听地址，默认只监听本机
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    /// 端口
    #[arg(long, default_value_t = 8787)]
    port: u16,
    /// 访问令牌：给了就要求 Authorization: Bearer <token>
    #[arg(long)]
    token: Option<String>,
}

#[derive(Subcommand)]
enum PacksAction {
    /// 列出扩展包（默认）
    List,
    /// 启用一个包
    On { id: String },
    /// 关闭一个包（文件保留）
    Off { id: String },
    /// 安装一个包文件（JSON）
    Install { file: PathBuf },
    /// 删除一个包的文件
    Remove { id: String },
    /// 打印包目录（不存在就建）
    Open,
    /// 把启用包里的贴图复制到用户贴图目录（装/删/开关时自动做）
    Sync,
}

#[derive(Args)]
struct PacksArgs {
    #[command(subcommand)]
    action: Option<PacksAction>,
}

/// 递归复制（目录包安装用）。
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("创建 {}：{e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| format!("读 {}：{e}", from.display()))? {
        let entry = entry.map_err(|e| format!("读 {}：{e}", from.display()))?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &target)?;
        } else {
            std::fs::copy(&path, &target).map_err(|e| format!("复制 {}：{e}", path.display()))?;
        }
    }
    Ok(())
}

fn append_catalog_notes(text: &mut String, catalog: &lumacore::pack::Catalog) {
    for p in &catalog.problems {
        text.push_str(&format!("\n! {p}"));
    }
    for n in &catalog.overridden {
        text.push_str(&format!("\n~ {n}：被扩展包覆盖"));
    }
    for c in &catalog.conflicts {
        text.push_str(&format!("\n! {c}"));
    }
}

/// 状态变了就把贴图目录同步一遍，返回要显示的行。
fn sync_textures_note() -> String {
    match lumacore::pack::sync_textures(&lumacore::pack::load()) {
        Ok(notes) if notes.is_empty() => String::new(),
        Ok(notes) => format!("\n贴图：{}", notes.join("；")),
        Err(reason) => format!("\n贴图同步失败：{reason}"),
    }
}

fn set_pack_enabled(id: &str, enabled: bool) -> Result<String, String> {
    let catalog = lumacore::pack::load();
    let pack = catalog
        .packs
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
        .ok_or_else(|| format!("没有扩展包 {id}；先 packs 看列表"))?;
    let mut state = lumacore::pack::load_state();
    state.off.retain(|x| x != &pack.id);
    if !enabled {
        state.off.push(pack.id.clone());
    }
    lumacore::pack::save_state(&state)?;
    let note = sync_textures_note();
    Ok(format!(
        "{}（{}）已{}，{} 个技能{}",
        pack.id,
        pack.name,
        if enabled { "启用" } else { "关闭" },
        pack.skills.len(),
        if enabled { "" } else { "；下次运行生效" }
    ) + &note)
}

/// 起本地接口。阻塞到进程被杀。
fn serve_cmd(a: ServeCliArgs) -> Result<String, String> {
    let mut options = prepare(&a.common, Some(Format::Jpg))?;
    if let Some(path) = &a.input { bind_lens(&mut options.crop, path); }
    apply_recipe_now(&a.common, &mut options.params, None)?;
    crate::serve::run(crate::serve::ServeArgs {
        host: a.host,
        port: a.port,
        token: a.token,
        input: a.input,
        options,
    })
}

fn packs_cmd(a: PacksArgs) -> Result<String, String> {
    match a.action.unwrap_or(PacksAction::List) {
        PacksAction::List => {
            let catalog = lumacore::pack::load();
            let dir = lumacore::pack::packs_dir().map(|p| p.display().to_string()).unwrap_or_else(|| "（无配置目录）".into());
            let mut text = format!("扩展包（{dir}）\n");
            if catalog.packs.is_empty() {
                text.push_str("  （还没有包；把 JSON 放进这个目录，或 packs install <文件>）\n");
            }
            for pack in &catalog.packs {
                text.push_str(&format!(
                    "  {} {:<20} {:<14} {:<6} {:>2} 技能 {:>2} 预设 {:>2} 滤镜 {:>2} 配方 {:>2} 贴图  {}\n",
                    if pack.enabled { "✔" } else { "·" },
                    pack.id,
                    pack.name,
                    if pack.version.is_empty() { "-" } else { &pack.version },
                    pack.skills.len(),
                    pack.presets.len(),
                    catalog.luts.iter().filter(|l| l.pack == pack.id).count(),
                    catalog.recipes.iter().filter(|r| r.pack == pack.id).count(),
                    catalog.textures.iter().filter(|t| t.pack == pack.id).count(),
                    pack.path.display()
                ));
            }
            text.push_str(&format!(
                "内置技能 {} 个，合并后 {} 个；启用 {} 个包",
                catalog.builtin,
                catalog.skills.len(),
                catalog.enabled_packs()
            ));
            let builtin:Vec<_>=catalog.luts.iter().filter(|l|l.pack=="builtin-luts").map(|l|l.name.as_str()).collect();
            if !builtin.is_empty(){text.push_str(&format!("\n内置经典 LUT {} 个：{}",builtin.len(),builtin.join("、")));}
            append_catalog_notes(&mut text, &catalog);
            Ok(text)
        }
        PacksAction::On { id } => set_pack_enabled(&id, true),
        PacksAction::Off { id } => set_pack_enabled(&id, false),
        PacksAction::Install { file } => {
            let pack = lumacore::pack::load_pack(&file).map_err(|e| format!("{}：{e}", file.display()))?;
            let dir = lumacore::pack::packs_dir().ok_or_else(|| "找不到配置目录".to_string())?;
            std::fs::create_dir_all(&dir).map_err(|e| format!("创建 {}：{e}", dir.display()))?;
            let existing = lumacore::pack::load();
            if let Some(other) = existing.packs.iter().find(|p| p.id == pack.id) {
                return Err(format!("包 {} 已经装过：{}；先 packs remove {}", pack.id, other.path.display(), pack.id));
            }
            let safe = {
                let s: String = pack.id.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect();
                if s.is_empty() { "pack".to_string() } else { s }
            };
            let (target, target_dir) = (dir.join(format!("{safe}.json")), dir.join(&safe));
            if target.exists() || target_dir.exists() {
                return Err(format!("{} 已经存在，先 packs remove {}", pack.id, pack.id));
            }
            if file.is_dir() {
                copy_dir(&file, &target_dir)?;
            } else {
                std::fs::copy(&file, &target).map_err(|e| format!("复制到 {}：{e}", target.display()))?;
            }
            let installed = if file.is_dir() { target_dir.display().to_string() } else { target.display().to_string() };
            let catalog = lumacore::pack::load();
            let mut text = format!(
                "已安装 {}（{}：{} 技能、{} 预设、{} 滤镜、{} 配方、{} 贴图）到 {}",
                pack.id,
                pack.name,
                pack.skills.len(),
                pack.presets.len(),
                pack.luts.len(),
                pack.recipes.len(),
                pack.textures.len(),
                installed
            );
            for problem in &catalog.problems {
                text.push_str(&format!("\n! {problem}"));
            }
            text.push_str(&sync_textures_note());
            Ok(text)
        }
        PacksAction::Remove { id } => {
            let catalog = lumacore::pack::load();
            let pack = catalog
                .packs
                .iter()
                .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
                .ok_or_else(|| format!("没有扩展包 {id}"))?;
            let is_dir_pack = pack.path.file_name().map(|n| n.eq_ignore_ascii_case("pack.json")).unwrap_or(false);
            if is_dir_pack {
                if let Some(root) = pack.path.parent() {
                    std::fs::remove_dir_all(root).map_err(|e| format!("删除 {}：{e}", root.display()))?;
                }
            } else {
                std::fs::remove_file(&pack.path).map_err(|e| format!("删除 {}：{e}", pack.path.display()))?;
            }
            let mut state = lumacore::pack::load_state();
            state.off.retain(|x| x != &pack.id);
            let _ = lumacore::pack::save_state(&state);
            Ok(format!("已删除 {}（{}）", pack.id, pack.path.display()) + &sync_textures_note())
        }
        PacksAction::Open => {
            let dir = lumacore::pack::packs_dir().ok_or_else(|| "找不到配置目录".to_string())?;
            std::fs::create_dir_all(&dir).map_err(|e| format!("创建 {}：{e}", dir.display()))?;
            Ok(format!("扩展包目录：{}", dir.display()))
        }
        PacksAction::Sync => {
            let notes = lumacore::pack::sync_textures(&lumacore::pack::load())?;
            let dir = lumacore::makeup::user_texture_dir().map(|d| d.display().to_string()).unwrap_or_default();
            if notes.is_empty() {
                Ok(format!("贴图已是最新（{dir}）"))
            } else {
                Ok(format!("{}\n{}", notes.join("\n"), dir))
            }
        }
    }
}

#[derive(Args)]
struct AiArgs {
    #[command(flatten)]
    common: Common,
    /// 输入图片。本机人像、风光、祛雾和离线回放不会请求网络模型。
    #[arg(short, long)]
    input: Option<PathBuf>,
    /// 修图指令，例如「皮肤白一点，眼睛大一点」
    #[arg(long, default_value = "")]
    prompt: String,
    /// 离线人像试修。auto 比较三种风格，亦可选 natural、airy 或 editorial
    #[arg(long,requires="input",conflicts_with_all=["review","replay","dry_run","diagnose_portrait"])]
    portrait_style:Option<String>,
    /// 指定本机偏好文件或盲选 JSON。缺省时按测光和质量复核选档，不读取 GUI 记录
    #[arg(long,requires="portrait_style")]
    portrait_preferences:Option<PathBuf>,
    /// 人像试修力度上限 1–100
    #[arg(long,requires="portrait_style",value_parser=clap::value_parser!(u8).range(1..=100))]
    portrait_amount:Option<u8>,
    /// 本机风光 auto / natural / clear / golden / teal-orange / forest / blue-hour / mono / dehaze
    #[arg(long,requires="input",conflicts_with_all=["review","replay","dry_run","portrait_style","diagnose_portrait","only_layer","prompt"])]
    landscape_style:Option<String>,
    /// 风光试修力度 1–100
    #[arg(long,requires="landscape_style",value_parser=clap::value_parser!(u8).range(1..=100))]
    landscape_amount:Option<u8>,
    /// 一键祛雾，0 不会被当作自动值，允许的力度范围为 1–100
    #[arg(long,requires="input",value_parser=clap::value_parser!(u8).range(1..=100),conflicts_with_all=["review","replay","dry_run","portrait_style","diagnose_portrait","landscape_style","only_layer","prompt"])]
    dehaze:Option<u8>,
    /// 风光试修只用全局参数，不新增场景局部调色
    #[arg(long,requires="landscape_style")] no_scene_masks:bool,
    /// 仅测量本机人像并以 JSON 输出，不请求模型
    #[arg(long,requires="input",conflicts_with_all=["review","replay","dry_run"])]
    diagnose_portrait:bool,
    /// 首轮本地试修后，允许同一模型回看一次（共两次请求）
    #[arg(long, conflicts_with = "replay")]
    review: bool,
    /// 为缺少函数调用的模型使用受校验的 JSON 回复
    #[arg(long)]
    json_only: bool,
    /// 全程离线回放一次或两次工具操作，传入工具报告或操作数组
    #[arg(long)]
    replay: Option<PathBuf>,
    /// 写入工具操作、变化像素和回看测量值，不含预览和原图路径
    #[arg(long)]
    trace: Option<PathBuf>,
    /// 保存完整工程（含分人精修）
    #[arg(long)]
    out_project: Option<PathBuf>,
    /// 把改动后的完整参数表写到这个文件
    #[arg(long)]
    out_params: Option<PathBuf>,
    /// 改完直接渲染到这个文件
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// 只打印要发给模型的提示词，不联网
    #[arg(long)]
    dry_run: bool,
    /// 不把图片预览发给模型（纯文本模型用）
    #[arg(long)]
    no_image: bool,
    /// 模型服务地址，默认 LUMAISLE_AI_URL 或 magpie 的 127.0.0.1:3425/v1
    #[arg(long)]
    ai_url: Option<String>,
    /// 模型名，默认 LUMAISLE_AI_MODEL 或 auto/deepseek-v4.1-flash
    #[arg(long)]
    ai_model: Option<String>,
    /// 只允许调整这个可见图片图层，编号从 1 开始
    #[arg(long,conflicts_with_all=["portrait_style","diagnose_portrait"])]
    only_layer:Option<std::num::NonZeroUsize>,
    /// 内置技能 id（见 --list-skills）
    #[arg(long)]
    skill: Option<String>,
    /// 列出内置技能后退出
    #[arg(long)]
    list_skills: bool,
    /// 配置文件（JSON）；默认 %APPDATA%\lumaisle\ai.json
    #[arg(long)]
    config: Option<PathBuf>,
}

fn parse_set(text: &str) -> Result<(String, f32), String> {
    let (name, value) = text.split_once('=').ok_or_else(|| "应为 名称=数值，例如 exposure_c=10".to_string())?;
    let value: f32 = value.trim().parse().map_err(|_| format!("{} 不是数值", value.trim()))?;
    Ok((name.trim().to_string(), value))
}

fn parse_rect(text: &str) -> Result<[f32; 4], String> {
    let values: Vec<f32> = text.split(',').map(|p| p.trim().parse::<f32>().map_err(|_| format!("{text} 应为四个数字：x,y,w,h"))).collect::<Result<_, _>>()?;
    values.try_into().map_err(|values: Vec<f32>| format!("需要 4 个数字，收到 {}", values.len()))
}

fn parse_rotation(value: Option<u32>) -> Result<u8, String> {
    match value {
        None | Some(0) => Ok(0),
        Some(90) => Ok(1),
        Some(180) => Ok(2),
        Some(270) => Ok(3),
        Some(degrees) => Err(format!("旋转角度只能是 0、90、180、270，收到 {degrees}")),
    }
}

/// The parameters of §common§, the colour table they name and the export settings.
fn prepare(common: &Common, fallback: Option<Format>) -> Result<BatchOptions, String> {
    let mut project = match (&common.params, &common.project) {
        (Some(file), _) | (_, Some(file)) => Project::load_for_render(file)?.0,
        (None, None) => Project::default(),
    };
    if let Some(name) = common.edit_version.as_deref() { project.select_version(name)?; }
    if common.clear_camera_profile {project.raw.camera_profile=None;}
    if let Some(path)=&common.camera_profile {
        let p=lumacore::professional::CameraProfile::load(path)?;
        project.raw.working_space=p.space;
        project.raw.camera_profile=Some(p);
    }
    if let Some(space)=common.working_space {project.raw.working_space=space;}
    if let Some(ev)=common.linear_ev {project.raw.linear_ev=ev;}
    if let Some(chroma)=common.linear_chroma {project.raw.linear_chroma=chroma;}
    if let Some(k)=common.light_k {
        project.raw.camera_profile.as_mut().ok_or("请先载入双光源配置")?.set_light(k)?;
    }
    if let Some(strength)=common.calibration_strength {
        project.raw.camera_profile.as_mut().ok_or("请先载入相机配置")?.strength=strength;
    }
    common.development.apply(&mut project.raw)?;
    let catalog = lumacore::pack::load();
    if let Some(name) = &common.preset {
        let preset = catalog
            .presets
            .iter()
            .find(|p| p.matches(name))
            .ok_or_else(|| format!("没有预设 {name}；LumaIsle presets 看列表"))?;
        project.params.apply_preset_amount(preset,common.preset_amount.unwrap_or(100) as f32)?;
    }
    for (name, value) in &common.set {
        set_param(&mut project.params, name, *value)?;
    }
    if let Some(name) = &common.lut {
        let lookup=catalog.lut(name);
        let path = lookup.map(|l| l.path.clone()).unwrap_or_else(|| PathBuf::from(name));
        if let Some(l)=lookup.filter(|l|lumacore::cube::classic::from_path(&l.path).is_some()) {
            if !common.set.iter().any(|(key,_)|key=="cube_intensity"){project.params.cube_intensity=l.intensity;}
        }
        if !lumacore::cube::classic::is_reference(&path)&&!path.is_file() {
            return Err(format!("找不到滤镜 {name}（既不是扩展包里的，也不是存在的 .cube）"));
        }
        project.cube = Some(path);
    }
    let format = match (&common.format, fallback) {
        (Some(name), _) => Format::from_name(name).ok_or_else(|| format!("不支持的格式 {name}（可用 jpg、png、tiff、psd）"))?,
        (None, Some(format)) => format,
        (None, None) => return Err("无法从输出文件的扩展名判断输出格式，请写 --format jpg|png|tiff|psd".into()),
    };
    if common.psd16 && format != Format::Psd { return Err("--psd16 仅适用于 PSD 输出".into()); }
    if common.reference.is_some() { project.params.light_profile=None; }
    let reference = match &common.reference {
        Some(p) => Some(std::sync::Arc::new(lumacore::io::load(p).map_err(|e| format!("读参考图：{e}"))?.img)),
        None => None,
    };
    if let Some(img) = reference.as_deref() {
        project.params.color_profile = Some(lumacore::color_match::Profile::measure(img)?);
    }
    let mut opts = BatchOptions {
        raw:project.raw.clone(),
        params: project.params.clone(),
        crop: project.crop,
        export: ExportSettings {
            format,
            quality: common.quality.unwrap_or(project.export.quality),
            tiff_16_bit: common.tiff16 || project.export.tiff_16_bit,
            psd_16_bit: common.psd16 || project.export.psd_16_bit,
            long_edge: common.long_edge.or(project.export.long_edge),
            super_resolution: common.super_resolution || common.realplksr || project.export.super_resolution,
            realplksr:common.realplksr || project.export.realplksr && !common.super_resolution,
            deblur: common.deblur.unwrap_or(project.export.deblur),
            ai_denoise: common.ai_denoise.unwrap_or(project.export.ai_denoise),
            portrait_protect:common.portrait_protect||project.export.portrait_protect,
            output_sharpen:match common.output_sharpen.as_deref(){
                Some("off")=>io::OutputSharpen::Off,Some("screen")=>io::OutputSharpen::Screen,
                Some("matte")=>io::OutputSharpen::Matte,Some("glossy")=>io::OutputSharpen::Glossy,
                _=>project.export.output_sharpen,
            },
            keep_exif: !common.drop_exif && project.export.keep_exif,
            color_space: common.color_space.unwrap_or(project.export.color_space),
            watermark: project.export.watermark.clone(),
        },
        cube: project.load_cube(None)?,
        reference,
        liquify: project.liquify.clone(),
        anchors: project.anchors,
        working_px: common.working_px.unwrap_or(project.working_px),
        ..Default::default()
    };
    if let (Some(id), Some(mm)) = (common.lens_id, common.lens_mm) {
        let lens = lumacore::crop::lens_db::find(id).ok_or("镜头编号不存在，请用 lens-catalog 查询")?;
        let setting = lens.manual(mm).ok_or("焦距超出所选镜头的标定范围")?;
        opts.crop.select_lens(Some(setting));
    }
    if common.lens_profile || common.lens_full {
        opts.crop.lens_db = None;
        opts.crop.lumix_mm = lumacore::batch::AUTO_PROFILE;
    }
    if common.lens_full {
        opts.crop.lumix_tca = true;
        opts.crop.lumix_aperture = lumacore::batch::AUTO_PROFILE;
    }
    crate::runtime::ModelRegistry::global().apply_to(&mut opts);
    if common.reference.is_some() { opts.freeze_light()?; }
    Ok(opts)
}

fn set_param(params: &mut Params, name: &str, value: f32) -> Result<(), String> {
    if lumacore::groups::group_of(name).is_none() {
        return Err(format!("未知参数 {name}；参数名见 docs/spec/pipeline-params.json"));
    }
    if !params.set_f32(name, value) {
        return Err(format!("参数 {name} 不是数值参数"));
    }
    Ok(())
}

/// 工程文件里记的扩展包和这台机器对不上时的提醒（没记过就是空）。
fn pack_note(common: &Common) -> String {
    let Some(file) = common.params.as_ref().or(common.project.as_ref()) else { return String::new() };
    let Ok(project) = Project::load(file) else { return String::new() };
    let notes = project.stale_packs(&lumacore::pack::load());
    if notes.is_empty() {
        String::new()
    } else {
        format!("；{}", notes.join("；"))
    }
}

/// 套配方。条件（有脸 / 横竖幅）需要图片信息；没有图片时条件放行。
fn apply_recipe_now(common: &Common, params: &mut Params, image: Option<&lumacore::image::ImageF>) -> Result<(), String> {
    let Some(name) = &common.recipe else { return Ok(()) };
    let catalog = lumacore::pack::load();
    let recipe = catalog
        .recipe(name)
        .ok_or_else(|| format!("没有配方 {name}；LumaIsle packs 看扩展包"))?;
    let face = image.and_then(|img| {
        let model = lumacore::face::default_model()?;
        lumacore::face::detect_face(img, &model).ok().flatten().map(|_| true)
    });
    let context = lumacore::pack::RecipeContext {
        face,
        width: image.map(|img| img.w).unwrap_or(0),
        height: image.map(|img| img.h).unwrap_or(0),
    };
    lumacore::pack::apply_recipe_in(params, recipe, &context)?;
    Ok(())
}

fn unsupported_note(params: &Params) -> String {
    let list = lumacore::engine::unsupported(params);
    if list.is_empty() {
        return String::new();
    }
    let names: Vec<String> = list.iter().map(|(group, name, value)| format!("{name}={value}（第 {group} 组）")).collect();
    format!("；以下参数依赖原厂模型或人脸关键点，未生效：{}", names.join("、"))
}

fn bind_lens(crop: &mut Crop, path: &std::path::Path) {
    crop.bind_lens(path);
}

/// Preflight all destinations before any AI call, sidecar write or GUI capture.
pub(crate) fn check_outputs(inputs: &[Option<&Path>], outputs: &[Option<&Path>]) -> Result<(), String> {
    for (i, dst) in outputs.iter().enumerate() {
        let Some(dst) = dst else { continue };
        for src in inputs.iter().flatten() {
            batch::ensure_output_not_source(src, dst)?;
        }
        for other in outputs[..i].iter().flatten() {
            let name = |path: &Path| -> Result<PathBuf, String> {
                let full = std::path::absolute(path).map_err(|e| e.to_string())?;
                let parent = full.parent().and_then(|p| p.canonicalize().ok());
                let file = full.file_name().ok_or("输出路径缺少文件名")?;
                Ok(match parent { Some(dir) => dir.join(file), None => full })
            };
            let (left, right) = (name(dst)?, name(other)?);
            if left == right || cfg!(windows) && left.as_os_str().eq_ignore_ascii_case(right.as_os_str())
                || batch::ensure_output_not_source(other, dst).is_err()
            {
                return Err(format!("各项输出需使用不同的文件名：{}", dst.display()));
            }
        }
    }
    Ok(())
}

fn process(a: ProcessArgs) -> Result<String, String> {
    check_outputs(&[Some(&a.input), a.common.reference.as_deref(), a.common.project.as_deref(),
        a.common.params.as_deref(),a.common.camera_profile.as_deref(),a.common.development.dcp.as_deref()], &[Some(&a.output)])?;
    let mut options = prepare(&a.common, Format::from_path(&a.output))?;
    options.selection = a.mask_png.map(|n| batch::SelectionPng::Mask(n.get()-1))
        .or_else(|| a.cutout.map(|n| batch::SelectionPng::Cutout(n.get()-1)));
    if options.selection.is_some() {
        if !a.common.engine.eq_ignore_ascii_case("rust") || Format::from_path(&a.output) != Some(Format::Png) {
            return Err("蒙版与透明抠图需要内置引擎和 .png 输出路径".into());
        }
        options.export.long_edge = None;
    }
    if options.crop.lumix_mm != 0 || options.crop.lens_db.is_some() {
        bind_lens(&mut options.crop, &a.input);
        if let Some(s) = options.crop.lens_db {
            if let Some(lens) = lumacore::crop::lens_db::find(s.id) {
                eprintln!("镜头库 · {} · {} mm · 仅畸变校正", lens.label(), s.mm);
            }
        } else if options.crop.lumix_mm==0 { eprintln!("没有匹配的 RAW 镜头配置，已跳过自动校正"); }
        else {
            let c = options.crop;
            let aperture = if c.lumix_aperture == 0 { "关".into() } else { format!("F{:.1}",c.lumix_aperture as f32/10.) };
            eprintln!("已匹配 LUMIX S 20–60 mm，{} mm，色差{}，暗角{}", c.lumix_mm, if c.lumix_tca {"开"} else {"关"}, aperture);
        }
    }
    let source = io::load_edit(&a.input,&options.raw)?;
    apply_recipe_now(&a.common, &mut options.params, Some(&source.img))?;
    if let Some([x, y, w, h]) = a.crop {
        options.crop = Crop { x, y, w, h, source_aspect: source.img.w as f32 / source.img.h.max(1) as f32, ..options.crop };
    }
    if a.rotate.is_some() {
        options.crop.rotation = parse_rotation(a.rotate)?;
    }
    for face in &mut options.liquify.faces { face.check_frame(options.crop); }
    let rendered = batch::render_owned(source, &options)?;
    batch::write_file(&a.output, &rendered.bytes)?;
    let tail = format!("{}{}", pack_note(&a.common), unsupported_note(&options.params));
    Ok(format!(
        "已导出 {}：{}×{}，{}，{} 字节{tail}",
        a.output.display(),
        rendered.width,
        rendered.height,
        options.export.format.name(),
        rendered.bytes.len(),
    ))
}

fn batch_cmd(a: BatchArgs) -> Result<String, String> {
    let mut options = prepare(&a.common, Some(Format::Jpg))?;
    if !options.liquify.faces.is_empty() {
        options.liquify.faces.clear();
        eprintln!("批处理已跳过绑定单张照片的分人精修，各照片的独立设置请通过工作台批量导出。");
    }
    apply_recipe_now(&a.common, &mut options.params, None)?;
    let mut options = options;
    options.jobs = a.jobs;
    options.name_pattern = a.name_pattern.clone();
    let report = crate::runtime::render_batch_rust(&a.input, &a.output, &options, a.overwrite, a.max_in_flight, &|index, total, name| {
        if !name.is_empty() {
            println!("[{}/{}] {name}", index + 1, total);
        }
    });
    let mut text = format!("批量处理完成：成功 {} 张，失败 {} 张，输出到 {}", report.done.len(), report.failed.len(), a.output.display());
    for (name, reason) in &report.failed {
        text.push_str(&format!("\n  {name}：{reason}"));
    }
    let text = text + &pack_note(&a.common) + &unsupported_note(&options.params);
    if report.failed.is_empty() { Ok(text) } else { Err(text) }
}

fn info(path: &Path) -> Result<String, String> {
    let source = io::load(path)?;
    let format = source.format.map(|f| format!("{f:?}")).unwrap_or_else(|| "?".into());
    let shot=lumacore::capture::Capture::read(path).description();
    let suffix=if shot.is_empty(){String::new()}else{format!("\n{shot}")};
    Ok(format!(
        "{}：{}×{}（{:.1} 百万像素），{}，EXIF 方向 {}，EXIF {}{suffix}",
        path.display(),
        source.img.w,
        source.img.h,
        source.img.n() as f64 / 1e6,
        format,
        source.orientation,
        if source.exif_segment.is_some() { "已读取" } else { "无" }
    ))
}

/// 预设文件的存放位置（用户目录）。
pub fn user_presets_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "lumaisle-rust").map(|d| d.config_dir().join("presets.json"))
}

fn presets_command(export: Option<&Path>, import: Option<&Path>) -> Result<String, String> {
    if let Some(path) = export {
        let catalog = lumacore::pack::load();
        let json = serde_json::to_string_pretty(&catalog.presets).map_err(|e| format!("序列化预设：{e}"))?;
        std::fs::write(path, json).map_err(|e| format!("写 {}：{e}", path.display()))?;
        return Ok(format!("已导出 {} 个预设到 {}", catalog.presets.len(), path.display()));
    }
    if let Some(path) = import {
        let text = std::fs::read_to_string(path).map_err(|e| format!("读 {}：{e}", path.display()))?;
        let list: Vec<presets::Preset> = serde_json::from_str(&text).map_err(|e| format!("解析预设：{e}"))?;
        if list.is_empty() {
            return Err("预设文件是空的".into());
        }
        let mut unknown: Vec<String> = Vec::new();
        for p in &list {
            for name in p.params.keys() {
                if lumacore::groups::group_of(name).is_none() && !unknown.iter().any(|u| u == name) {
                    unknown.push(name.clone());
                }
            }
        }
        if !unknown.is_empty() {
            eprintln!("提示：以下参数不在当前版本的 21 组里，会被忽略：{}", unknown.join("、"));
        }
        let target = user_presets_path().ok_or_else(|| "找不到用户配置目录".to_string())?;
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("创建 {}：{e}", dir.display()))?;
        }
        std::fs::write(&target, &text).map_err(|e| format!("写 {}：{e}", target.display()))?;
        return Ok(format!("已导入 {} 个预设到 {}", list.len(), target.display()));
    }
    Ok(presets_text())
}

fn presets_text() -> String {
    let catalog = lumacore::pack::load();
    catalog
        .presets
        .iter()
        .map(|p| {
            let from_pack = catalog.packs.iter().any(|pack| pack.enabled && pack.presets.iter().any(|x| x.id == p.id));
            format!("{} {}{}（{} 项参数，{} 个局部）",p.id, p.name, if from_pack { "·包" } else { "" }, p.params.len(),p.regions.len())
        })
        .collect::<Vec<_>>()
        .join("、")
}

#[derive(Clone, Copy, PartialEq)]
enum Check {
    Ok,
    Warn,
    Fail,
}

impl Check {
    fn mark(self) -> &'static str {
        match self {
            Check::Ok => "✔",
            Check::Warn => "!",
            Check::Fail => "✘",
        }
    }
}

/// 找一个模型文件：`LUMAISLE_MODELS` → 可执行文件目录 → 工作目录的 tmp/models。
fn find_model(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("LUMAISLE_MODELS") {
        dirs.push(PathBuf::from(dir));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.to_path_buf());
            dirs.push(dir.join("models"));
        }
    }
    dirs.push(PathBuf::from("tmp/models"));
    dirs.push(PathBuf::from("crates/lumaisle/assets"));
    dirs.iter().map(|dir| dir.join(name)).find(|p| p.is_file())
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    }
}

/// 环境自检。失败的是「跑不起来」，警告的是「跑得起来但效果会打折」。
fn doctor_cmd(a: DoctorArgs) -> Result<String, String> {
    let mut rows: Vec<(Check, String, String)> = Vec::new();

    rows.push((Check::Ok, "程序".into(), format!("LumaIsle {}", env!("CARGO_PKG_VERSION"))));

    // ONNX 运行时
    match lumacore::face::runtime_path() {
        Some(path) => rows.push((Check::Ok, "onnxruntime".into(), path.display().to_string())),
        None => rows.push((Check::Fail, "onnxruntime".into(), "找不到 runtime/onnxruntime.dll，请完整解压或设置 LUMAISLE_ORT_DLL".into())),
    }

    // Only report models the current engine can actually use.
    let wanted = [
        ("facemesh.onnx", "第 5–9 组人脸网格"),
        ("yunet.onnx", "人脸检测"),
        ("modnet.onnx", "精细抠图、换底与边缘修整"),
        ("selfie_multiclass.onnx", "人像与服装分区"),
        ("pp-mobileseg-base.onnx", "场景分区"),
        ("deeplab-pets.onnx", "宠物分区"),
        ("super-resolution-10.onnx", "导出超分"),
        ("depth_anything_v2_small.onnx", "相对深度"),
        ("face_recognition_sface_2021dec.onnx", "同人同步"),
        ("gfpgan_1.4.onnx", "面部修复"),
        ("lama_fp32.onnx", "智能消除"),
        ("pose.onnx", "人体姿态"),
        ("person_det_mediapipe.onnx", "人体检测"),
    ];
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for (file, what) in wanted {
        match find_model(file) {
            Some(path) => {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                found.push(format!("{file}（{}，{what}）", human_size(size)));
            }
            None => missing.push(format!("{file}（{what}）")),
        }
    }
    rows.push((Check::Ok, "模型".into(), format!("{} 个：{}", found.len(), found.join("、"))));
    if !missing.is_empty() {
        let core_missing = missing
            .iter()
            .any(|m| m.starts_with("modnet") || m.starts_with("facemesh") || m.starts_with("yunet"));
        rows.push((
            if core_missing { Check::Fail } else { Check::Warn },
            "缺失模型".into(),
            format!("{}（相关组会退回近似或跳过）", missing.join("、")),
        ));
    }

    match lumacore::studio::location() {
        Some(dir) if dir.join("lcm.safetensors").is_file() =>
            rows.push((Check::Ok,"本地创意".into(),"SD 1.5 Inpainting 和 LCM 权重已就位".into())),
        _=>rows.push((Check::Warn,"本地创意".into(),"studio 组件不完整，请检查生成模型与运行库".into())),
    }
    // 妆容贴图
    match lumacore::makeup::texture_dir() {
        Some(dir) => {
            let count = std::fs::read_dir(&dir)
                .map(|it| {
                    it.filter_map(|e| e.ok())
                        .filter(|e| e.path().extension().map(|x| x.eq_ignore_ascii_case("png")).unwrap_or(false))
                        .count()
                })
                .unwrap_or(0);
            let status = if count >= 60 { Check::Ok } else { Check::Warn };
            rows.push((status, "妆容贴图".into(), format!("{}（{count} 张 PNG）", dir.display())));
        }
        None => rows.push((Check::Warn, "妆容贴图".into(), "没找到 resources/image，第 6 组会退回纯色近似".into())),
    }

    // 中文字体
    let fonts = ["C:/Windows/Fonts/simhei.ttf", "C:/Windows/Fonts/Deng.ttf", "C:/Windows/Fonts/simkai.ttf", "C:/Windows/Fonts/msyh.ttc", "C:/Windows/Fonts/simsun.ttc"];
    match fonts.iter().find(|p| Path::new(p).is_file()) {
        Some(path) => rows.push((Check::Ok, "中文字体".into(), (*path).to_string())),
        None => rows.push((Check::Warn, "中文字体".into(), "没找到中文字体，界面可能显示方块".into())),
    }

    // AI 网关
    let ai_config = lumacore::ai::Config::load();
    let client = lumacore::ai::Client::new(ai_config.clone());
    match client.probe() {
        Ok(models) => {
            let has = models.iter().any(|m| m == &ai_config.model);
            rows.push((
                if has { Check::Ok } else { Check::Warn },
                "AI 网关".into(),
                format!(
                    "{}，{} 个模型，{} {}",
                    ai_config.base_url,
                    models.len(),
                    ai_config.model,
                    if has { "可用" } else { "不在列表里（换 --ai-model 或检查网关）" }
                ),
            ));
        }
        Err(reason) => rows.push((Check::Warn, "AI 网关".into(), format!("不可用：{reason}（AI 修图会失败，其余功能不受影响）"))),
    }

    // AI 配置
    match lumacore::ai::config_path() {
        Some(path) => {
            let detail = if path.is_file() {
                match lumacore::ai::skill(&ai_config.skill) {
                    Some(skill) => format!("{}（技能 {}）", path.display(), skill.title),
                    None => format!("{}（技能 {} 不存在）", path.display(), ai_config.skill),
                }
            } else {
                format!("{}（未创建，用内置默认值）", path.display())
            };
            rows.push((Check::Ok, "AI 配置".into(), detail));
        }
        None => rows.push((Check::Warn, "AI 配置".into(), "找不到配置目录（%APPDATA%）".into())),
    }

    // 参数表一致性：面板和 AI 提示词用的是同一张表
    let missing = crate::panel::missing_specs();
    rows.push((
        Check::Ok,
        "参数表".into(),
        format!(
            "{} 项有精确范围（面板与提示词共用），{} 项按分组估计{}",
            lumacore::spec::PARAMS.len(),
            missing.len(),
            if missing.is_empty() {
                String::new()
            } else {
                format!("（例如 {}）", missing.iter().take(4).copied().collect::<Vec<_>>().join("、"))
            }
        ),
    ));

    // 扩展包
    let catalog = lumacore::pack::load();
    let pack_dir = lumacore::pack::packs_dir().map(|p| p.display().to_string()).unwrap_or_else(|| "（无配置目录）".into());
    let pack_skills = catalog.skills.len().saturating_sub(catalog.builtin);
    let pack_detail = format!(
        "{} 个包（{} 个启用，{} 个技能、{} 个滤镜、{} 个配方、{} 个贴图），{}{}",
        catalog.packs.len(),
        catalog.enabled_packs(),
        pack_skills,
        catalog.luts.len(),
        catalog.recipes.len(),
        catalog.textures.len(),
        pack_dir,
        if catalog.problems.is_empty() && catalog.conflicts.is_empty() {
            String::new()
        } else {
            format!("；{} 条问题，运行 `LumaIsle packs` 看详情", catalog.problems.len() + catalog.conflicts.len())
        }
    );
    let pack_status = if catalog.problems.is_empty() && catalog.conflicts.is_empty() { Check::Ok } else { Check::Warn };
    rows.push((pack_status, "扩展包".into(), pack_detail));

    // 临时目录可写
    let probe = std::env::temp_dir().join(format!("lumaisle-doctor-{}.tmp", std::process::id()));
    let writable = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    rows.push((if writable { Check::Ok } else { Check::Fail }, "临时目录".into(), std::env::temp_dir().display().to_string()));

    // 可选：拿一张图跑一遍
    if let Some(path) = &a.input {
        match io::load(path) {
            Ok(source) => {
                let common = Common { long_edge: Some(800), drop_exif: true, engine: "rust".into(), ..Default::default() };
                let options = prepare(&common, Some(Format::Jpg))?;
                match batch::render(&source, &options) {
                    Ok(out) => rows.push((Check::Ok, "试跑".into(), format!("{}：{}×{}，{} 字节", path.display(), out.width, out.height, out.bytes.len()))),
                    Err(reason) => rows.push((Check::Fail, "试跑".into(), format!("{}：{reason}", path.display()))),
                }
            }
            Err(reason) => rows.push((Check::Fail, "试跑".into(), format!("{}：{reason}", path.display()))),
        }
    }

    let failed = rows.iter().filter(|(s, _, _)| *s == Check::Fail).count();
    let warned = rows.iter().filter(|(s, _, _)| *s == Check::Warn).count();
    let summary = if failed > 0 {
        format!("{failed} 项失败、{warned} 项警告")
    } else if warned > 0 {
        format!("全部通过，{warned} 项警告")
    } else {
        "全部通过".to_string()
    };

    if a.json {
        let array: Vec<serde_json::Value> = rows
            .iter()
            .map(|(status, name, detail)| {
                serde_json::json!({
                    "status": match status { Check::Ok => "ok", Check::Warn => "warn", Check::Fail => "fail" },
                    "name": name,
                    "detail": detail,
                })
            })
            .collect();
        let text = serde_json::to_string_pretty(&serde_json::json!({ "checks": array, "summary": summary })).map_err(|e| format!("序列化：{e}"))?;
        if failed > 0 {
            println!("{text}");
            return Err(format!("环境自检未通过（{summary}）"));
        }
        return Ok(text);
    }

    let mut text = String::from("运行环境\n");
    for (status, name, detail) in &rows {
        text.push_str(&format!("  {} {:<12} {}\n", status.mark(), name, detail));
    }
    text.push_str(&format!("结论：{summary}"));
    if failed > 0 {
        return Err(text + "\n（先修失败项：缺 onnxruntime.dll 或核心模型时，1–9 组跑不起来）");
    }
    Ok(text)
}

/// 记一行调用账（`%APPDATA%\lumaisle\ai-calls.jsonl`，`LUMAISLE_AI_LOG=0` 关闭）。
fn log_ai_call(
    cfg: &lumacore::ai::Config,
    prompt: &str,
    skill: &lumacore::ai::Skill,
    image: bool,
    ms: u64,
    result: Result<(&lumacore::ai::guided::Outcome, usize), &str>,
) {
    let Some(path) = lumacore::ai::log_path() else { return };
    let (ok, changes, summary, error) = match result {
        Ok((plan, count)) => (true, count, plan.summary.clone(), String::new()),
        Err(reason) => (false, 0, String::new(), reason.to_string()),
    };
    let model = match result {
        Ok((plan, _)) if !plan.model.is_empty() => plan.model.clone(),
        _ => cfg.models.join(","),
    };
    lumacore::ai::record(
        &path,
        &lumacore::ai::CallRecord {
            at: lumacore::ai::now(),
            model,
            skill: skill.id.clone(),
            prompt_chars: prompt.chars().count(),
            image,
            ms,
            ok,
            changes,
            summary,
            error,
        },
    );
}

#[derive(Args)]
struct VerifyArgs {
    #[command(flatten)]
    common: Common,
    /// 用来验证的图片（人像最好）
    #[arg(short, long)]
    input: PathBuf,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
    /// 只验证名字里含这段文字的效果（可重复）
    #[arg(long)]
    only: Vec<String>,
}

/// 一个待验证的效果：名字、参数、以及「没改动是否可接受」。
struct Effect {
    name: &'static str,
    params: &'static [(&'static str, f32)],
    /// 检测型（祛痘/黑眼圈/碎发）：这张图没有目标时 0 改动是正常的。
    detect: bool,
}

const EFFECTS: &[Effect] = &[
    Effect { name: "眼影 80", params: &[("eyemakeup_choice", 80.0), ("eyemakeup_degree", 100.0)], detect: false },
    Effect { name: "眼线 70", params: &[("eyeliner_choice", 70.0), ("eyeliner_degree", 100.0)], detect: false },
    Effect { name: "睫毛 100", params: &[("eyelash_choice", 100.0), ("eyelash_degree", 100.0)], detect: false },
    Effect { name: "美瞳 10", params: &[("pupil_choice", 10.0), ("pupil_degree", 100.0)], detect: false },
    Effect { name: "卧蚕 10", params: &[("undereye_choice", 10.0), ("undereye_degree", 100.0)], detect: false },
    Effect { name: "腮红 20", params: &[("blush_choice", 20.0), ("blush_degree", 100.0)], detect: false },
    Effect { name: "口红 20", params: &[("lipstick_choice", 20.0), ("lipstick_degree", 100.0)], detect: false },
    Effect { name: "染发 80", params: &[("hair_color_choice", 80.0), ("hair_color_degree", 100.0)], detect: false },
    Effect { name: "祛痘", params: &[("Remove_freckles_and_acne", 100.0), ("Remove_acne", 100.0)], detect: true },
    Effect { name: "黑眼圈", params: &[("reduce_dark_circles", 100.0)], detect: true },
    Effect { name: "质感磨皮", params: &[("texture_smooth_value", 100.0)], detect: false },
    Effect { name: "美白", params: &[("whilening_skin_value", 100.0)], detect: false },
    Effect { name: "亮眼", params: &[("whitening_eyes", 100.0)], detect: false },
    Effect { name: "祛碎发", params: &[("stray_hairs", 100.0)], detect: true },
    Effect { name: "换白底", params: &[("idphoto_bg_color", 1.0)], detect: false },
    Effect { name: "曝光 +20", params: &[("exposure_c", 20.0)], detect: false },
];

fn render_pixels(bytes: &[u8]) -> Option<lumacore::image::ImageF> {
    lumacore::io::decode(bytes).ok().map(|s| s.img)
}

fn verify_cmd(a: VerifyArgs) -> Result<String, String> {
    use lumacore::image::ImageF;

    let mut options = prepare(&a.common, Some(Format::Jpg))?;
    options.export.long_edge = Some(options.export.long_edge.unwrap_or(600).max(64));
    bind_lens(&mut options.crop, &a.input);
    let source = io::load_edit(&a.input,&options.raw)?;
    apply_recipe_now(&a.common, &mut options.params, Some(&source.img))?;
    // 验证用低分辨率：处理也降到同一个尺寸，否则每项都要跑全图
    options.working_px = options.export.long_edge.unwrap_or(600);
    let base = batch::render(&source, &options)?;
    let base_px: ImageF = render_pixels(&base.bytes).ok_or_else(|| "解不开基准图".to_string())?;
    let mut rows = Vec::new();
    for effect in EFFECTS {
        let name = effect.name;
        if !a.only.is_empty() && !a.only.iter().any(|only| name.contains(only.as_str())) {
            continue;
        }
        let patch = effect.params;
        let mut options = options.clone();
        for (key, value) in patch {
            set_param(&mut options.params, key, *value)?;
        }
        let out = batch::render(&source, &options)?;
        let Some(px) = render_pixels(&out.bytes) else { continue };
        if px.w != base_px.w || px.h != base_px.h {
            return Err(format!("{name} 的输出尺寸和基准不一致"));
        }
        let (max_r, signed_r) = diff_planes(&base_px, &px);
        let m_r: Vec<bool> = max_r.iter().map(|v| *v > 1.0).collect();
        let (count, max, mean, signed) = summarize(&max_r, &signed_r, &m_r);
        let verdict = if count > 200 {
            "ok"
        } else if count > 0 {
            "weak"
        } else if effect.detect {
            "无目标"
        } else {
            "none"
        };
        rows.push((name.to_string(), count, max, mean, signed, verdict.to_string()));
    }

    let none: Vec<&str> = rows.iter().filter(|r| r.5 == "none").map(|r| r.0.as_str()).collect();
    let no_target: Vec<&str> = rows.iter().filter(|r| r.5 == "无目标").map(|r| r.0.as_str()).collect();
    let weak: Vec<&str> = rows.iter().filter(|r| r.5 == "weak").map(|r| r.0.as_str()).collect();
    let summary = format!(
        "{} 个效果：{} 个有改动，{} 个改动很小，{} 个没动{}",
        rows.len(),
        rows.len() - none.len() - weak.len() - no_target.len(),
        weak.len(),
        none.len() + no_target.len(),
        if none.is_empty() && no_target.is_empty() {
            String::new()
        } else {
            format!(
                "（{}{}）",
                none.join("、"),
                if no_target.is_empty() { String::new() } else { format!("；这张图没有可检测目标：{}", no_target.join("、")) }
            )
        }
    );

    if a.json {
        let list: Vec<serde_json::Value> = rows
            .iter()
            .map(|(name, count, max, mean, signed, verdict)| {
                serde_json::json!({
                    "effect": name, "pixels": count, "max": max, "mean": mean,
                    "signed": signed, "verdict": verdict,
                })
            })
            .collect();
        let text = serde_json::to_string_pretty(&serde_json::json!({ "effects": list, "summary": summary })).map_err(|e| format!("序列化：{e}"))?;
        if !none.is_empty() {
            println!("{text}");
            return Err(format!("有 {} 个效果完全没改动：{}", none.len(), none.join("、")));
        }
        return Ok(text);
    }

    let mut text = format!("效果验证（{}，长边 {}）\n", a.input.display(), options.export.long_edge.unwrap_or(0));
    text.push_str(&format!(
        "  {:<10} {:>7} {:>5} {:>6} {:>7}  {}\n",
        "效果", "改动px", "max", "mean", "signed", "判定",
    ));
    for (name, count, max, mean, signed, verdict) in &rows {
        text.push_str(&format!(
            "  {:<10} {:>7} {:>5.0} {:>6.2} {:>+7.2}  {:<5}\n",
            name, count, max, mean, signed, verdict
        ));
    }
    text.push_str(&summary);
    if !none.is_empty() {
        return Err(text + "\n（这些效果在 `--engine rust` 下没有改动：查模型/贴图是否就位，必要时跑 doctor）");
    }
    Ok(text)
}

/// 每像素的 `(最大分量差, 三通道平均带符号差)`，单位 0..255。
fn diff_planes(a: &lumacore::image::ImageF, b: &lumacore::image::ImageF) -> (Vec<f32>, Vec<f32>) {
    let n = a.w * a.h;
    let mut max = Vec::with_capacity(n);
    let mut signed = Vec::with_capacity(n);
    for i in 0..n {
        let (p, q) = (a.get(i), b.get(i));
        let mut biggest = 0.0f32;
        let mut s = 0.0f32;
        for c in 0..3 {
            let d = (q[c] - p[c]) * 255.0;
            biggest = biggest.max(d.abs());
            s += d;
        }
        max.push(biggest);
        signed.push(s / 3.0);
    }
    (max, signed)
}

/// `(改动像素数, 最大差, 平均差, 带符号平均)`。
fn summarize(max: &[f32], signed: &[f32], mask: &[bool]) -> (usize, f32, f32, f32) {
    let mut count = 0usize;
    let mut biggest = 0.0f32;
    let mut sum = 0.0f64;
    let mut s = 0.0f64;
    for i in 0..max.len() {
        biggest = biggest.max(max[i]);
        if mask[i] {
            count += 1;
            sum += max[i] as f64;
            s += signed[i] as f64;
        }
    }
    let mean = if count > 0 { (sum / count as f64) as f32 } else { 0.0 };
    let signed_mean = if count > 0 { (s / count as f64) as f32 } else { 0.0 };
    (count, biggest, mean, signed_mean)
}

fn fmt_num(value: f32) -> String {
    if (value - value.round()).abs() < 1e-3 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.2}")
    }
}

/// 一句话 → 参数改动。模型只负责「选哪些滑杆、给多少」，渲染仍由本地引擎做。
fn ai_cmd(a: AiArgs) -> Result<String, String> {
    check_outputs(&[a.input.as_deref(), a.common.reference.as_deref(), a.replay.as_deref(), a.config.as_deref(),
        a.common.camera_profile.as_deref(),a.common.development.dcp.as_deref()],
        &[a.output.as_deref(), a.out_project.as_deref(), a.out_params.as_deref(), a.trace.as_deref()])?;
    check_outputs(&[a.common.params.as_deref(), a.common.project.as_deref()],
        &[a.output.as_deref(), a.trace.as_deref()])?;
    let format = match a.output.as_deref() {
        Some(_) if a.input.is_none() => return Err("--output 需要同时给一张 -i/--input 图片".into()),
        Some(path) => Format::from_path(path)
            .ok_or_else(|| format!("无法从 {} 的扩展名判断格式", path.display()))?,
        None => Format::Jpg,
    };
    let mut options = prepare(&a.common, Some(format))?;
    if a.output.is_some() && options.export.format != format {
        return Err("--format 与输出文件扩展名不一致".into());
    }
    if let Some(path) = &a.input { bind_lens(&mut options.crop, path); }
    let source = match &a.input {
        Some(path) => Some(io::load_edit(path,&options.raw)?),
        None => None,
    };
    apply_recipe_now(&a.common, &mut options.params, source.as_ref().map(|s| &s.img))?;

    let mut cfg = lumacore::ai::Config::load_with(a.config.as_deref());
    if let Some(url) = &a.ai_url {
        if !url.trim().is_empty() {
            let url = url.trim().trim_end_matches('/');
            if url != cfg.base_url { cfg.api_key.clear(); }
            cfg.base_url = url.to_string();
        }
    }
    if let Some(model) = &a.ai_model {
        let models = lumacore::ai::split_models(model);
        if !models.is_empty() {
            cfg.models = models;
            cfg.model = cfg.models[0].clone();
        }
    }

    let catalog = lumacore::pack::load();

    if a.list_skills {
        let mut text = String::from("技能（内置 + 扩展包）：\n");
        for skill in &catalog.skills {
            let groups = if skill.groups.is_empty() {
                "全部组".to_string()
            } else {
                skill.groups.iter().map(|g| g.to_string()).collect::<Vec<_>>().join("/")
            };
            let source = match catalog.source_of(&skill.id) {
                Some(pack) => format!("包 {}", pack.name),
                None => "内置".to_string(),
            };
            text.push_str(&format!("  {:<12} {:<10} {:<12} 第 {} 组  {}\n", skill.id, skill.title, source, groups, skill.description));
        }
        append_catalog_notes(&mut text, &catalog);
        return Ok(text.trim_end().to_string());
    }

    let skill = match &a.skill {
        Some(id) => catalog
            .skill(id)
            .ok_or_else(|| format!("没有技能 {id}；可用：{}", catalog.skills.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join("、")))?,
        None => catalog
            .skill(&cfg.skill)
            .or_else(|| catalog.skill(lumacore::ai::DEFAULT_SKILL))
            .or_else(|| catalog.skills.first())
            .ok_or_else(|| "没有可用技能".to_string())?,
    };

    let scenic=a.landscape_style.is_some()||a.dehaze.is_some();
    if !a.diagnose_portrait && a.portrait_style.is_none() && !scenic && a.prompt.trim().is_empty() && a.replay.is_none() && a.common.reference.is_none() && !a.dry_run {
        return Err("请用 --prompt 填写修图指令，或提供 --reference / --replay".into());
    }
    cfg.with_image &= !a.no_image;
    let settings = lumacore::ai::guided::Settings { review:a.review, json_only:a.json_only };
    let meter=a.diagnose_portrait || a.portrait_style.is_some() || a.replay.as_deref().is_some_and(lumacore::ai::guided::uses_portrait_meter);
    let session = if meter {
        let image=&source.as_ref().ok_or("本机人像需要输入照片")?.img;
        lumacore::ai::guided::Session::prepare_portrait(options.clone(),image,&catalog)?
    }else{
        lumacore::ai::guided::Session::prepare(options.clone(),source.as_ref().map(|s|&s.img),&catalog)?
    };
    let session=if let Some(i)=a.only_layer{session.restrict_layer(i.get())?}else{session};
    if a.dry_run {
        let send=if cfg.with_image && (source.is_some() || options.reference.is_some()){"附带预览"}else{"仅文字与统计"};
        return Ok(format!("== {} · {send} · 最多 {} 次 ==\n{}\n{}",cfg.model,1+u8::from(a.review),session.dry_run(skill,settings),a.prompt));
    }
    let started=std::time::Instant::now();
    if a.diagnose_portrait{return serde_json::to_string_pretty(&session.diagnosis()?).map_err(|e|e.to_string());}
    let result=if scenic {
        let style=lumacore::ai::guided::landscape::Style::parse(a.landscape_style.as_deref().unwrap_or("dehaze"))
            .ok_or("风光风格可用 auto、natural、clear、golden、teal-orange、forest、blue-hour、mono 或 dehaze")?;
        session.landscape_trial(style,a.dehaze.or(a.landscape_amount).unwrap_or(65),!a.no_scene_masks,&false.into())
    }else if let Some(name)=&a.portrait_style {
        use lumacore::ai::guided::portrait::{Style,Recipe,Preferences};
        let automatic=matches!(name.as_str(),"auto"|"自动");
        let prefs=if let Some(file)=a.portrait_preferences.as_deref(){
            if !file.is_file(){return Err("没有找到指定的偏好文件".into());}
            Preferences::load(file)?
        }else{Preferences::default()};
        let style=if automatic{Style::Natural}else{Style::parse(name)?};
        session.ranked_portrait(Recipe{style,intensity:a.portrait_amount.unwrap_or(65)},automatic,&prefs,&std::sync::atomic::AtomicBool::new(false))
    }else if let Some(path)=&a.replay {
        session.replay_file(path)
    }else{
        let client=lumacore::ai::Client::new(cfg.clone());
        session.run(&client,skill,&a.prompt,options.reference.as_ref(),true,settings,&std::sync::atomic::AtomicBool::new(false))
    };
    let ms=started.elapsed().as_millis() as u64;
    let image=cfg.with_image && (source.is_some()||options.reference.is_some());
    if a.replay.is_none() && a.portrait_style.is_none() && !scenic{
        log_ai_call(&cfg,&a.prompt,skill,image,ms,result.as_ref().map(|p|(p,p.changes.len())).map_err(String::as_str));
    }
    let plan=result?;
    let changes=&plan.changes;
    if let Some(path)=&a.trace {
        let trace=serde_json::to_vec_pretty(&plan.report()).map_err(|e|e.to_string())?;
        batch::write_file(path,&trace)?;
    }
    let note=if plan.warning.is_empty(){plan.note()}else{format!("{} · {}",plan.note(),plan.warning)};
    let spatial_change=options.liquify!=plan.edits.liquify;
    options=plan.edits;
    let used_model=&plan.model;
    let mut text = format!("模型：{}（{}）
技能：{}（{}）
", used_model, if scenic||a.replay.is_some()||a.portrait_style.is_some(){"本机"}else{&cfg.base_url}, if scenic{"风光修图"}else{&skill.title},if scenic{"landscape"}else{&skill.id});
    text.push_str(&format!("{note}\n"));
    if changes.is_empty() {
        text.push_str("结构化修改已应用到滤镜、选区、图层、曲线、点修或分人记录\n");
    }
    if !plan.summary.is_empty() {
        text.push_str(&format!("方案：{}
", plan.summary));
    }
    if !changes.is_empty(){text.push_str("滑杆变化\n");}
    for change in changes.iter().take(14) {
        text.push_str(&format!(
            "  第{:>2}组  {:<32} {:>7} → {}
",
            change.group,
            change.name,
            fmt_num(change.before),
            fmt_num(change.after)
        ));
    }
    if changes.len() > 14 {
        text.push_str(&format!("  …还有 {} 项
", changes.len() - 14));
    }

    if let Some(path)=&a.out_project {
        let mut doc=if let Some(src)=a.common.project.as_ref().or(a.common.params.as_ref()) {
            Project::load_for_render(src)?.0
        }else{Project::default()};
        if let Some(name) = a.common.edit_version.as_deref() { doc.select_version(name)?; }
        if let Some(src)=&a.input {doc.source=std::path::absolute(src).map_err(|e|e.to_string())?;}
        if let Some(name)=&a.common.lut {
            let lut=catalog.lut(name).map(|l|l.path.clone()).unwrap_or_else(||PathBuf::from(name));
            doc.cube=Some(lumacore::cube::classic::saved_path(&lut));
        }
        if let Some(look)=options.cube.as_ref().and_then(|v|v.builtin.as_deref()).and_then(lumacore::cube::classic::by_id){
            doc.cube=Some(look.path());
        }
        doc.raw=options.raw.clone();
        doc.params=options.params.clone();
        doc.crop=options.crop;
        doc.anchors=options.anchors;
        doc.liquify=options.liquify.clone();
        doc.working_px=options.working_px;
        doc.export=options.export.clone();
        doc.save(path)?;
        text.push_str(&format!("工程已保存 {}\n",path.display()));
    }
    if spatial_change && a.out_project.is_none() {
        text.push_str("点修和分人精修随完整工程保存，参数预设不含空间定位\n");
    }
    if let Some(path) = &a.out_params {
        let value = serde_json::to_value(&options.params).map_err(|e| format!("序列化参数：{e}"))?;
        let json = serde_json::to_string_pretty(&value).map_err(|e| format!("序列化参数：{e}"))?;
        batch::write_file(path, json.as_bytes())?;
        text.push_str(&format!("参数已写入 {}
", path.display()));
    }

    if let Some(output) = &a.output {
        let Some(source) = source.as_ref() else {
            return Err("--output 需要同时给一张 -i/--input 图片".into());
        };
        let rendered = batch::render(source, &options)?;
        batch::write_file(output, &rendered.bytes)?;
        text.push_str(&format!(
            "已导出 {}：{}×{}，{} 字节",
            output.display(),
            rendered.width,
            rendered.height,
            rendered.bytes.len()
        ));
    }
    let note = unsupported_note(&options.params);
    if !note.is_empty() {
        text.push_str(&note);
    }
    Ok(text.trim_end().to_string())
}

fn finish(result: Result<String, String>) -> ExitCode {
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("错误：{reason}");
            ExitCode::FAILURE
        }
    }
}

fn launch(args: &GuiArgs) -> ExitCode {
    let project = args.params.as_deref().and_then(|p| Project::load_for_render(p).ok());
    let source = project.as_ref().map(|(p, _)| p.source.as_path());
    let live = args.report.as_ref().map(|p| p.with_extension("live.txt"));
    if let Err(reason) = check_outputs(&[args.open.as_deref(), args.params.as_deref(), source,
        args.review_plan.as_deref(), args.import_manifest.as_deref(), args.edit_task.as_deref()],
        &[args.export.as_deref(), args.screenshot.as_deref(), args.report.as_deref(), live.as_deref()]) {
        return finish(Err(reason));
    }
    let mut lines: Vec<String> = Vec::new();
    let outcome = crate::gui::run(args, &mut |line| lines.push(line));
    if let Err(reason) = &outcome {
        lines.push(format!("错误：{reason}"));
    }
    if let Some(path) = &args.report {
        let _ = batch::write_file(path, lines.join("\n").as_bytes());
    }
    let _ = Write::flush(&mut std::io::stdout());
    if outcome.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn face_matches(path:&std::path::Path,person:usize,photos:&[PathBuf])->Result<String,String>{
    let project=Project::load_for_render(path)?.0;
    let edit=person.checked_sub(1).and_then(|i|project.liquify.faces.get(i)).ok_or("找不到来源人物")?;
    if !edit.active(){return Err("请先启用来源人物的分人精修参数".into());}
    let base=io::load(&project.source)?.working(crate::gui::PREVIEW_EDGE);
    let primary=if project.crop.is_identity(){base}else{project.crop.apply(&base)};
    let search=lumacore::face_match::Search::start(&primary,edit)?;
    let mut output=Vec::new();
    for file in photos {
        let pic=io::load(file)?.working(crate::gui::PREVIEW_EDGE);
        let hit=search.find(&pic)?;
        output.push(serde_json::json!({"photo":file,"candidate":hit.map(|c|serde_json::json!({
            "bbox":c.bbox,"similarity":c.similarity,"ambiguous":c.ambiguous
        }))}));
    }
    serde_json::to_string_pretty(&output).map_err(|e|e.to_string())
}

fn parse_launch(mut argv:Vec<std::ffi::OsString>)->Result<Cli,clap::Error>{
    if argv.len()==2 && !argv[1].to_string_lossy().starts_with('-') && lumacore::framepick::is_manifest(Path::new(&argv[1])){
        argv.insert(1,"--import-manifest".into());
    }
    let mut cli=Cli::try_parse_from(argv)?;
    let conflict=||clap::Error::raw(clap::error::ErrorKind::ArgumentConflict,
        "拾帧清单用于打开照片，请勿同时指定其他命令、图片、工程或自动导出。\n");
    match &mut cli.command {
        Some(Command::Gui(args))=>{
            if args.open.as_deref().is_some_and(lumacore::framepick::is_manifest) {
                if cli.import_manifest.is_some(){return Err(conflict());}
                cli.import_manifest=args.open.take();
            }
            if cli.import_manifest.is_some() && (args.open.is_some() || args.params.is_some() ||
                args.export.is_some() || args.edit_task.is_some() || args.queue_dir.is_some() ||
                args.review_plan.is_some() || args.report.as_ref()==cli.import_manifest.as_ref() ||
                args.screenshot.as_ref()==cli.import_manifest.as_ref()) {return Err(conflict());}
        }
        None=>{},
        _ if cli.import_manifest.is_some()=>return Err(conflict()),
        _=>{}
    }
    Ok(cli)
}

pub fn run() -> ExitCode {
    let cli = parse_launch(std::env::args_os().collect()).unwrap_or_else(|e|e.exit());
    lumacore::onnx::configure_gpu(cli.gpu || !cli.cpu && crate::runtime::prefer_gpu());
    lumacore::onnx::configure_cpu_denoise(cli.cpu_denoise || (!cli.gpu && crate::runtime::cpu_denoise()));
    let import_manifest = cli.import_manifest;
    match cli.command {
        None => return launch(&GuiArgs { import_manifest, ..GuiArgs::default() }),
        Some(Command::Gui(mut args)) => {
            if args.import_manifest.is_none() { args.import_manifest = import_manifest; }
            return launch(&args);
        }
        Some(Command::Process(args)) => finish(process(args)),
        Some(Command::Looks(args)) => finish(crate::look_desk::command(args)),
        Some(Command::Batch(args)) => finish(batch_cmd(args)),
        Some(Command::Deliver(args)) => finish(crate::studio_batch::command(args)),
        Some(Command::PairCalibration{warm,cool,warm_k,cool_k,light_k,output})=>finish((||{
            use lumacore::professional::CameraProfile;
            check_outputs(&[Some(&warm),Some(&cool)],&[Some(&output)])?;
            let profile=CameraProfile::load(&warm)?.pair(warm_k,&CameraProfile::load(&cool)?,cool_k,light_k)?;
            let saved=profile.save_new(&output)?;
            Ok(serde_json::json!({"file":saved,"profile":profile}).to_string())
        })()),
        Some(Command::Calibrate{chart,image,reference,columns,rows,name,working_space,project,output})=>finish((||{
            check_outputs(&[chart.as_deref(),image.as_deref(),reference.as_deref(),project.as_deref()],&[Some(&output)])?;
            let profile=if let Some(path)=chart{
                lumacore::professional::Chart::load(&path)?.fit()?
            }else{
                let mut settings=project.as_deref().map(Project::load_for_render).transpose()?.map(|p|p.0.raw).unwrap_or_default();
                if let Some(space)=working_space{settings.working_space=space;}
                lumacore::professional::fit_images(image.as_deref().ok_or("请选择实拍色卡")?,
                    reference.as_deref().ok_or("请选择标准色卡图")?,&settings,
                    columns.unwrap_or(6) as usize,rows.unwrap_or(4) as usize,name.as_deref().unwrap_or("相机标定"))?
            };
            let saved=profile.save_new(&output)?;
            Ok(serde_json::json!({"file":saved,"profile":profile}).to_string())
        })()),
        Some(Command::PrepareEdit{common,input,output,selection,preserve_grade,clip,style_image,style_kind,extend,full,prompt}) => finish((|| {
            use lumacore::studio::{exchange,Target};
            if common.engine!="rust" {return Err("请使用内置引擎准备订阅任务".into());}
            let mut options=prepare(&common,Some(Format::Png))?;
            bind_lens(&mut options.crop,&input);
            for f in &mut options.liquify.faces { f.check_frame(options.crop); }
            let flag=std::sync::atomic::AtomicBool::new(false);
            let task=if full {
                exchange::prepare_full(&input,&output,&options,&prompt,&flag)?
            } else {
                let target=if let Some(n)=selection {
                    if let Some(bounds)=clip {
                        Target::Bounded(n.get()-1,bounds.try_into().map_err(|_|"请给出左、上、右、下四个坐标")?)
                    }else{Target::Selection(n.get()-1)}
                }
                    else {Target::Extend(extend.unwrap_or_default().try_into().map_err(|_|"扩图需要左、上、右、下四个百分数")?)};
                let target=if preserve_grade {lumacore::studio::preserve_grade(&mut options,target)?}else{target};
                if let Some(path)=style_image{
                    let kind=match style_kind.as_deref(){
                        Some("outfit")=>exchange::ReferenceKind::Outfit,
                        Some("background")=>exchange::ReferenceKind::Background,
                        _=>return Err("请指定 outfit 或 background".into()),
                    };
                    let reference=exchange::Reference::open(&path,kind)?;
                    exchange::prepare_series(&input,&output,&options,target,&prompt,&reference,&flag)?
                }else{
                    exchange::prepare(&input,&output,&options,target,&prompt,&flag)?
                }
            };
            serde_json::to_string(&task).map_err(|e|e.to_string())
        })()),
        Some(Command::FinishEdit{task,input,center_crop,blend_edge,match_light,fabric_color,fabric_amount,edge_strokes}) => finish((|| {
            use lumacore::studio::exchange;
            let spec=exchange::load(&task)?;
            let strokes=if let Some(file)=edge_strokes{
                serde_json::from_slice(&std::fs::read(file).map_err(|e|e.to_string())?).map_err(|e|format!("补边笔触无效，{e}"))?
            }else{Vec::new()};
            let fabric=fabric_color.as_deref().map(|s|lumacore::studio::Fabric::parse(s,fabric_amount.unwrap_or(76))).transpose()?;
            let settings=exchange::Refine{center_crop,amount:blend_edge,match_light,fabric,strokes};
            let output=exchange::finish_refined(&spec,&input,&settings,&std::sync::atomic::AtomicBool::new(false))?;
            serde_json::to_string(&output).map_err(|e|e.to_string())
        })()),
        Some(Command::InspectEdit{task,input})=>finish((||{
            let spec=lumacore::studio::exchange::load(&task)?;
            let warnings=lumacore::studio::quality::inspect(&spec,&input,&std::sync::atomic::AtomicBool::new(false))?;
            Ok(serde_json::json!({"needs_review":!warnings.is_empty(),"warnings":warnings}).to_string())
        })()),
        Some(Command::ImageProviders{google}) => finish(if google {crate::google_image::check()} else {crate::magpie_image::check()}),
        Some(Command::GeminiAppCheck) => finish(crate::gemini_app::run(None,&[],
            &std::sync::atomic::AtomicBool::new(false),|label|eprintln!("{label}"))
            .map(|_|"Chrome 助手与 Gemini 新对话已连接，未上传图片。".to_string())),
        Some(Command::GeminiAppRecover{task,conversation}) => finish((||{
            use lumacore::studio::exchange;
            let spec=exchange::load(&task)?;
            let id=conversation.or_else(||crate::gemini_app::last_conversation(&spec.dir)).ok_or("任务中未找到 Gemini 对话编号")?;
            let flag=std::sync::atomic::AtomicBool::new(false);
            let path=crate::gemini_app::recover(&spec,&id,&flag,|label|eprintln!("{label}"))?;
            serde_json::to_string(&exchange::finish(&spec,&path,&flag)?).map_err(|e|e.to_string())
        })()),
        Some(Command::GeminiAppEdit{task,confirm_send}) => finish((|| {
            use lumacore::studio::exchange;
            if !confirm_send {return Err("未确认发送".into());}
            let spec=exchange::load(&task)?;
            let flag=std::sync::atomic::AtomicBool::new(false);
            let path=crate::gemini_app::run(Some(&spec),&exchange::uploads(&spec)?,&flag,
                |label|eprintln!("{label}"))?.ok_or("没有返回图片")?;
            let output=exchange::finish(&spec,&path,&flag)?;
            serde_json::to_string(&output).map_err(|e|e.to_string())
        })()),
        Some(Command::GeminiEdit{task,confirm_send}) => finish((|| {
            use lumacore::studio::exchange;
            if !confirm_send {return Err("未确认发送".into());}
            let spec=exchange::load(&task)?;
            let flag=std::sync::atomic::AtomicBool::new(false);
            let input=crate::google_image::generate(&spec,&exchange::uploads(&spec)?,&flag)?;
            let output=exchange::finish(&spec,&input,&flag)?;
            serde_json::to_string(&output).map_err(|e|e.to_string())
        })()),
        Some(Command::MagpieEdit{task,confirm_send,result_id}) => finish((|| {
            use lumacore::studio::exchange;
            if !confirm_send {return Err("未确认发送".into());}
            let spec=exchange::load(&task)?;
            let flag=std::sync::atomic::AtomicBool::new(false);
            let input=crate::magpie_image::generate(&spec,&exchange::uploads(&spec)?,result_id.as_deref(),&flag)?;
            let output=exchange::finish(&spec,&input,&flag)?;
            serde_json::to_string(&output).map_err(|e|e.to_string())
        })()),
        Some(Command::Generate{common,input,output,selection,extend,prompt,steps,seed,fast,fill_mode,retry_flat,fabric_color,fabric_amount,legacy_noise,layer}) => finish((|| {
            use lumacore::studio::{Request,Target};
            if common.engine!="rust" { return Err("本地生成需要内置引擎".into()); }
            let mut options=prepare(&common,Some(Format::Png))?;
            bind_lens(&mut options.crop,&input);
            for f in &mut options.liquify.faces { f.check_frame(options.crop); }
            let target=if let Some(n)=selection {Target::Selection(n.get()-1)}
                else {Target::Extend(extend.unwrap_or_default().try_into().map_err(|_|"扩图需要左、上、右、下四个百分数")?)};
            let fabric=fabric_color.as_deref().map(|s|lumacore::studio::Fabric::parse(s,fabric_amount.unwrap_or(76))).transpose()?;
            let generated=lumacore::studio::generate_result(&input,&output,&options,&Request{target,prompt,steps,seed,fast,legacy_noise,mode:lumacore::studio::FillMode::parse(&fill_mode)?,retry_flat,fabric},layer,
                &std::sync::atomic::AtomicBool::new(false))?;
            if let Some(warning)=generated.warning{eprintln!("提示 · {warning}");}
            if layer{serde_json::to_string(&generated).map_err(|e|e.to_string())}else{Ok(generated.merged.display().to_string())}
        })()),
        Some(Command::ExtractPsd{input,output}) => finish(lumacore::psd_import::extract_project(&input,&output).map(|p|p.display().to_string())),
        Some(Command::FaceMatches{project,person,photos}) => finish(face_matches(&project,person,&photos)),
        Some(Command::DcpInfo {file})=>finish(lumacore::raw::profile_info(&file)),
        Some(Command::RawMaster{input,output,project,development,color_space})=>finish((||{
            if Format::from_path(&output)!=Some(Format::Tiff){return Err("母版请使用 .tif 或 .tiff 文件名".into());}
            let mut raw=project.as_deref().map(Project::load_for_render).transpose()?.map(|p|p.0.raw).unwrap_or_default();
            development.apply(&mut raw)?;
            let bytes=io::raw_master(&input,&raw,color_space)?;
            let saved=batch::write_new_output(&output,&bytes)?;
            Ok(format!("已导出 16 位 {} 母版 {}",color_space.label(),saved.display()))
        })()),
        Some(Command::XmpExport{input,output,project,preset_name})=>finish((||{
            let mut source=project.as_deref().map(Project::load_for_render).transpose()?.map(|v|v.0).unwrap_or_default();
            source.source=std::path::absolute(&input).map_err(|e|e.to_string())?;
            let sidecar=output.unwrap_or_else(||lumacore::xmp::for_copy(&input,source.variant));
            let saved=lumacore::xmp::write(&sidecar,&source,preset_name.as_deref())?;
            Ok(format!("已导出 XMP · {}",saved.display()))
        })()),
        Some(Command::XmpImport{input,xmp,output,project})=>finish((||{
            if !output.extension().is_some_and(|s|s.eq_ignore_ascii_case("json"))||lumacore::framepick::is_manifest(&output){return Err("请选择新的光屿工程 .json 文件名".into());}
            let sidecar=xmp.unwrap_or_else(||lumacore::xmp::sidecar_path(&input));
            let edit=lumacore::xmp::read(&sidecar)?;
            let mut doc=project.as_deref().map(Project::load_for_render).transpose()?.map(|p|p.0).unwrap_or_default();
            doc.source=std::path::absolute(&input).map_err(|e|e.to_string())?;
            edit.apply(&mut doc,true)?;
            let saved=batch::write_new_output(&output,doc.to_json()?.as_bytes())?;
            Ok(format!("已生成光屿工程 · {}，未映射 {} 个字段",saved.display(),edit.ignored.len()))
        })()),
        Some(Command::HdrMerge{output,deghost,no_align,crop,ev,strength,long_edge,input})=>finish(render_lab(input,&output,
            Request{kind:Action::Hdr,align:!no_align,deghost:if deghost{65}else{0},crop,strength,ev,long_edge,..Default::default()},None)),
        Some(Command::Panorama{output,projection,focal,keep_edges,bracket,long_edge,input})=>finish(render_lab(input,&output,
            Request{kind:if bracket>0{Action::HdrPano}else{Action::Pano},projection,focal,crop:!keep_edges,bracket,long_edge,..Default::default()},None)),
        Some(Command::SoftProof{input,output,icc,gamut,perceptual,no_paper,project})=>finish(render_lab(vec![input],&output,
            Request{kind:Action::Proof,icc:Some(icc),relative:!perceptual,gamut,paper:!no_paper,..Default::default()},project.as_deref())),
        Some(Command::PrintSheet{input,output,sheet,columns,rows,landscape,fill,no_numbers,dpi,margin,sharpen})=>finish(render_lab(input,&output,
            Request{kind:Action::Print,sheet,columns,rows,landscape,fill,numbers:!no_numbers,dpi,margin,sharpen,..Default::default()},None)),
        Some(Command::Upright{input,output})=>finish((||{
            if !output.extension().is_some_and(|s|s.eq_ignore_ascii_case("json"))||lumacore::framepick::is_manifest(&output){return Err("请选择光屿工程 .json".into());}
            let mut p=Project::new(std::path::absolute(&input).map_err(|e|e.to_string())?);
            let r=lab::run(vec![lab::Input::source(input)],None,&Request{kind:Action::Perspective,..Default::default()},&false.into(),|_,_|{})?;
            p.crop.geometry[1]=r.result["vertical"].as_f64().unwrap_or(0.)as f32;
            p.crop.geometry[2]=r.result["angle"].as_f64().unwrap_or(0.)as f32;
            let saved=batch::write_new_output(&output,p.to_json()?.as_bytes())?;
            Ok(serde_json::json!({"result":r.result,"project":saved}).to_string())
        })()),
        Some(Command::CatalogSave{output,projects})=>finish((||{
            let mut records=Vec::new();
            for file in projects{
                let (mut doc,params)=Project::load_for_render(&file)?;
                if params||doc.source.as_os_str().is_empty(){return Err("请选择带有原片路径的单图工程".into())}
                doc.source=std::path::absolute(&doc.source).map_err(|e|e.to_string())?;
                records.push(doc);
            }
            let name=lab::save_collection(&records,&output,&false.into())?;
            Ok(serde_json::json!({"photos":records.len(),"output":name}).to_string())
        })()),
        Some(Command::CatalogImport{input,root,output,offset,limit})=>finish((||{
            let data=lab::catalog(&input,root.as_deref(),offset,limit as usize,&false.into())?;
            if let Some(dir)=output{
                std::fs::create_dir(&dir).map_err(|e|format!("选择一个尚未使用的工程目录，{e}"))?;
                for (i,doc) in data.projects.iter().enumerate(){
                    let name=doc.source.file_stem().unwrap_or_default().to_string_lossy();
                    let file=dir.join(format!("{:06}-{name}.lumaisle.json",offset+i+1));
                    batch::write_new_output(&file,doc.to_json()?.as_bytes())?;
                }
            }
            serde_json::to_string(&data).map_err(|e|e.to_string())
        })()),
        Some(Command::LensCatalog { query }) => {
            let q = query.unwrap_or_default().to_lowercase();
            let rows: Vec<_> = lumacore::crop::lens_db::lenses().iter()
                .filter(|lens| format!("{} {}",lens.maker(),lens.name()).to_lowercase().contains(&q))
                .map(|lens| serde_json::json!({"id":lens.id(),"maker":lens.maker(),"model":lens.name(),
                    "crop_factor":lens.crop_factor(),"focal_mm":lens.range()})).collect();
            finish(serde_json::to_string_pretty(&rows).map_err(|e|e.to_string()))
        }
        Some(Command::Info { file }) => finish(info(&file)),
        Some(Command::Doctor(args)) => finish(doctor_cmd(args)),
        Some(Command::Serve(args)) => finish(serve_cmd(args)),
        Some(Command::Verify(args)) => finish(verify_cmd(args)),
        Some(Command::Packs(args)) => finish(packs_cmd(args)),
        Some(Command::Ai(args)) => finish(ai_cmd(args)),
        Some(Command::AiTools) => finish(serde_json::to_string_pretty(&lumacore::ai::tools::manifest()).map_err(|e|e.to_string())),
        Some(Command::Luts{export,output,json,search})=>finish((||{
            use lumacore::cube::classic;
            if let (Some(id),Some(dest))=(export,output){
                let entry=classic::resolve(&id).ok_or("没有对应的内置 LUT，请运行 luts 查看列表")?;
                return Ok(format!("已导出 {}",entry.export(&dest)?.display()));
            }
            let looks:Vec<_> = classic::looks().iter()
                .filter(|l| search.as_deref().is_none_or(|s|l.matches(s))).collect();
            if json{return serde_json::to_string_pretty(&looks).map_err(|e|e.to_string())}
            Ok(looks.iter().map(|l|format!("{}  {}  {:<24}  {} · {}%  {}",l.brand,l.family,l.id,l.name,l.intensity,l.description)).collect::<Vec<_>>().join("\n"))
        })()),
        Some(Command::Presets { export, import }) => finish(presets_command(export.as_deref(), import.as_deref())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_framepick_manifest_at_top_level_and_with_gui() {
        let cli = Cli::try_parse_from(["LumaIsle", "--import-manifest", "pick.framepick.json"]).unwrap();
        assert_eq!(cli.import_manifest, Some(PathBuf::from("pick.framepick.json")));
        assert!(cli.command.is_none());
        let parse=|args:&[&str]|parse_launch(args.iter().map(std::ffi::OsString::from).collect());
        assert!(parse(&["LumaIsle","资料 01.FRAMEPICK.JSON"]).unwrap().import_manifest.is_some());
        assert!(parse(&["LumaIsle","gui","--open","pick.framepick.json"]).unwrap().import_manifest.is_some());
        assert!(parse(&["LumaIsle","gui","--import-manifest","m.json","--open","file.jpg"]).is_err());
        assert!(parse(&["LumaIsle","--import-manifest","m.json","info","a.jpg"]).is_err());
        let cli = Cli::try_parse_from(["LumaIsle", "gui", "--import-manifest", "pick.framepick.json"]).unwrap();
        assert_eq!(cli.import_manifest, Some(PathBuf::from("pick.framepick.json")));
    }

    #[test]
    fn process_respects_project_crop_and_overrides_only_explicit_settings() {
        let dir = std::env::temp_dir().join(format!("lumaisle-process-{}", std::process::id()));
        let input = dir.join("source.png");
        let png = ExportSettings { format: Format::Png, ..Default::default() };
        let pixels = lumacore::image::ImageF::new(1200, 800);
        batch::write_file(&input, &io::encode(&pixels, &png, None).unwrap()).unwrap();
        let mut project = Project::new(&input);
        project.crop.w = 0.5;
        project.export.quality = 76;
        project.export.keep_exif = false;
        project.export.long_edge = Some(400);
        project.working_px = 1000;
        let path = dir.join("project.json");
        project.save(&path).unwrap();
        let output = dir.join("cropped.png");
        let common = Common { project: Some(path), ..Default::default() };
        let opts = prepare(&common, Some(Format::Png)).unwrap();
        assert_eq!(opts.export.quality, 76);
        assert!(!opts.export.keep_exif);
        assert_eq!(opts.working_px, 1000);
        let common = Common { quality: Some(96), ..common };
        assert_eq!(prepare(&common, Some(Format::Png)).unwrap().export.quality, 96);
        process(ProcessArgs { common, input, output: output.clone(), crop: None, rotate: None, mask_png: None, cutout: None }).unwrap();
        let img = io::load(&output).unwrap().img;
        assert_eq!((img.w, img.h), (300, 400));
        let _ = std::fs::remove_dir_all(dir);
    }
}

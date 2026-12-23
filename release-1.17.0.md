# 光屿修图 · LumaIsle 1.17.0

**Windows x64 便携版**请下载 `LumaIsle-1.17.0-Windows-x64.zip`，完整解压后运行 `LumaIsle.exe`。这份程序已内置全部 64 套 LUT。

**只需要色表**可下载 `LumaIsle-1.17.0-Film-55-sRGB.zip`，内含富士和柯达风格的 55 个标准 .cube 文件、建议强度、来源与许可。光屿用户无需重复安装。

## 新增内容

- 「滤镜」支持品牌和类型筛选。富士 25 套、柯达 30 套、其他 9 套。缩略图长边提升到 256 像素，竖幅照片的预览向上取景，方便比较面部肤色。
- 新增 CC 经典正片、NC 经典负片、NN 怀旧负片、ETERNA、REALA ACE、Pro Neg. Std 和 Hi 等光屿独立拟色。
- 柯达增加 Portra 800、160 NC / VC、400 NC / VC / UC、Kodachrome 25 / 200、Ektachrome、T-MAX 与 Double-X 等模拟。
- 电影组合包括柯达 VISION3 50D、250D、200T、500T 搭配 2383，250D、500T 搭配 2393，以及富士 ETERNA 500 搭配 3513DI。
- 支持搜「富士 CC」「柯达 NC」「500T」「5219」。工程与 AI 回放统一使用稳定 ID。原有 26 套 LUT 的内容与建议强度保持不变。

## 适用条件和实测

请用于正常显影的 sRGB 照片。风格均为模拟，未获厂商认证。LUT 只描述颜色和影调，颗粒与光晕需要单独调整。T-MAX 100、400 对反差较强的照片可能增加纯黑或纯白区域，请先看直方图。

- 570 项常规测试与 5 项额外测试通过。55 个导出表重新导入，与内置满强度色表的测试图逐像素一致。
- 55 个表在 6 张公开实拍上完成 330 次试色。30 张照片按原尺寸各测试两个表，包含 24 张中国人物题材照片，其中 12 张为合照。60 次工程重开结果一致。
- 原有 26 款各在一张人像、一张风光照上与 1.16 对照，52 次输出逐字节一致。另测 6 个带有局部蒙版和祛雾的组合工程，移动后均能重开和回放。

[胶片目录和示例](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.0/docs/film-117.md)　·　[逐项回归](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.0/docs/regression-117.json)　·　[来源和许可](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.0/THIRD_PARTY.md)

Film simulations from GlassMeter by Glass Works (glass-works.ai). 五套来自 GlassMeter 的色表按 CC BY 4.0 提供并转为 16 位网格。部分风格还采用 t3mujinpack 和 Spectral Film LUT，相关署名、源文件链接与变更说明随下载包提供。

# 光屿 1.17 胶片选择指南

在右侧「滤镜」先选富士或柯达，再输入缩写或型号。每张卡片显示同一张照片的试色结果。悬停可看画布大图，单击写入，随后可改强度。单击「无滤镜」只去掉 LUT。选中内置表后，可导出满强度的 .cube。

**使用前先完成曝光和白平衡。** 内置表使用正常显影后的 sRGB 图像。RAW 文件先由光屿显影，拍摄的 F-Log、V-Log 或其他 Log 素材需要先正确转换。相机直出若已经带有明显风格，建议从 20%–40% 起步，避免反复叠加反差。LUT 只描述色彩和影调，胶片颗粒、光晕与暗角可用独立工具调整。

## 先试这几款

| 查找词 | 对应色表 | 起步建议 | 复核重点 |
| --- | --- | ---: | --- |
| 富士 CC | Classic Chrome 经典正片 | 80% | 纪实街拍、灰蓝暗部，留意绿叶和肤色是否过淡 |
| 富士 NC | Classic Neg. 经典负片 | 72% | 青绿阴影、偏红亮部，强光人像可再减弱 |
| 富士 NN | Nostalgic Neg. 怀旧负片 | 72% | 暖色高光，日落时先看白衣是否偏黄 |
| Pro Neg. Std | 柔和影调的专业负片方向 | 72% | 低反差人像和棚拍 |
| Portra 160 NC、400 NC | 柯达自然色负片方向 | 65% | 日间肤色、白纱、多人合照 |
| Portra 800 | 柯达高感负片方向 | 60% | 暖灯、室内环境人像 |
| Gold 200 | 柯达日常负片方向 | 55% | 下午阳光、暖色街景 |
| 250D、5207 | VISION3 250D / 2383 | 57% | 日间电影感、绿植和蓝天 |
| 500T、5219 | VISION3 500T / 2383 | 53% | 霓虹、室内与混合光，复核暗部肤色 |

单独搜索 NC 会定位富士经典负片。切到柯达标签再搜 NC，或输入「柯达 NC」，就能找到 Portra 160 NC 和 400 NC。Portra 后缀 NC 指 Natural Color，VC 指 Vivid Color，UC 指 Ultra Color。三者是不同色表。富士 NN 是与 CC、NC 并列的另一种拟色。

## 目录

| 品牌 | 类型 | 名称 |
| --- | --- | --- |
| 富士 | 机内拟色 7 | CC、NC、NN、ETERNA、REALA ACE、Pro Neg. Std、Pro Neg. Hi |
| 富士 | 反转片 6 | Velvia 50 / 100、Provia 100F、Astia 100F、Fortia SP 50、Sensia 100 |
| 富士 | 负片 9 | Superia 100 / 200 / 400 / 800 / 1600、Pro 160C / 400H / 800Z、Industrial 100 |
| 富士 | 电影 1 | ETERNA 500 / 3513DI |
| 富士 | 黑白 2 | Acros 100、Neopan 1600 |
| 柯达 | 负片 12 | Portra 160 / 160 NC / 160 VC / 400 / 400 NC / 400 VC / 400 UC / 800、Gold 200、ColorPlus 200、Ultramax 400、Ektar 100 |
| 柯达 | 反转片 7 | Kodachrome 25 / 64 / 200、Ektachrome E100 / 100G / 100GX / 100VS |
| 柯达 | 电影 6 | VISION3 50D、250D、200T、500T 搭配 2383，另有 250D、500T 搭配 2393 |
| 柯达 | 黑白 5 | Double-X 5222、T-MAX 100 / 400 / 3200、Tri-X 400 |
| 其他 | 9 | Agfa Vista 200、Ilford HP5 Plus 400 和 Delta 3200，以及 6 套创意表 |

**共 64 套。** 富士与柯达两类共 55 套，在发布页另提供独立 sRGB .cube 压缩包。原有 55 套人像学习预设是另一套功能，保留其局部蒙版与可编辑参数。

## 输入、来源与限制

- 光屿拟色基于 sRGB 明暗曲线和色彩分区独立制作。风格可参照富士的 [Classic Chrome](https://www.fujifilm-x.com/global/products/film-simulation/classic-chrome/)、[Classic Neg.](https://www.fujifilm-x.com/global/products/film-simulation/classic-neg/) 与 [Nostalgic Neg.](https://www.fujifilm-x.com/global/products/film-simulation/nostalgic-neg/) 说明。没有做目标机身同景色卡标定，不能保证和厂商直出逐色一致。
- 电影组合利用 [Jan Lohse 的 Spectral Film LUT](https://github.com/JanLohse/spectral_film_lut/tree/dd6b3ff2131c3c52ffabcc72196d71d73e717a2c) 计算拍摄负片与拷贝片，再根据显示图像做适配。模型使用约 6500 K 的输入白点，保留拷贝片的色彩差异。为控制二次反差，输出亮度以模拟结果和输入亮度按 55 比 45 混合。不同 VISION3 胶片在部分中性色、肤色上的差异可能较小。
- [t3mujinpack](https://github.com/t3mujin/t3mujinpack/tree/0b421f3e25209ed78253d1724a29cc6255c5e7fe/haldcluts) 提供部分胶片模拟，另有 5 套来自 [GlassMeter by Glass Works](https://github.com/TrondW/glassmeter-film-looks/tree/6a65ee016120d6fc3e17219c8a7d7a1d187abd90)。Film simulations from GlassMeter by Glass Works (glass-works.ai). 署名和修改说明随表导出。完整许可见[组件清单](../THIRD_PARTY.md)。
- 如果自行使用 [abpy 社区富士配置](https://github.com/abpy/FujifilmCameraProfiles)，请按其原始输入条件区分线性对比主表和基于 Provia 的成片转换表，并留意该项目标注的 CC BY-NC-SA 4.0。光屿内置表和 55 套下载包均未加入这组文件。

## 命令行与工具回放

```powershell
.\LumaIsle.exe luts --search 富士
.\LumaIsle.exe luts --search "柯达 NC" --json
.\LumaIsle.exe process -i view.jpg --lut CC --set cube_intensity=70 -o street.jpg
.\LumaIsle.exe process -i scene.jpg --lut "500T / 2393" -o night.jpg
.\LumaIsle.exe luts --export "经典负片" -o NC.cube
```

命令行只接受不含歧义的名称、简称或 ID。搜索返回多个结果时可用完整 ID 指定。工具记录必须使用稳定 ID，不能任意指定外部文件路径。以下 JSON 可在「AI 修图 → 查看工具与使用条件」中作为本机工具记录打开。

```json
[
  {"name":"adjust_photo","arguments":{"use_lut":"fuji-classic-neg","lut_strength":62}}
]
```

## 复核

[版本测试记录](regression-117.json)列出实际运行的结果和技术边界。运行下列脚本可用色卡离线检查表、简称、工程和回放路径。自行重建色表需要固定版本的上游源文件和数值计算环境，日常使用无需安装这些依赖。

```powershell
python tools/verify_landscape.py .\LumaIsle.exe
```

开发者可按源码 [catalog.json](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.0/crates/lumacore/assets/luts/catalog.json) 获取对应版本的来源。将 t3mujinpack、glassmeter-film-looks、openluts 和 gtg-color-grading 置于相同上游目录。将锁定版本的 spectral_film_lut 的 src 目录加入 PYTHONPATH。再运行 `python tools/pack_classic_luts.py 上游目录`。电影和机内拟色的 source_sha256 为生成脚本的摘要。数值计算库和平台版本差异可能影响最后一位量化值。按文件核验请使用 sha256 字段。

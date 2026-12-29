# 专业显影与相机标定

想保留高饱和的花瓣、布料或霓虹灯颜色，先选工作空间，再调色。**工作空间决定精修时能保留的颜色，输出空间决定交给下游软件的颜色。** 已经被相机或旧文件裁掉的颜色无法靠转换恢复。

## 先完成一张 16 位精修

1. 打开 RAW 或带 RGB ICC 的照片。展开「色彩 → 专业显影」，选择 Display P3、Adobe RGB 或 ProPhoto RGB。普通网络图片可继续使用默认的 sRGB。
2. 可选载入相机标定配置。调整「线性曝光」和「线性色度」，点击「应用显影」。完成前先保留上一次画面。应用后可在「历史」撤销、重做或保存为命名版本。换图会放弃未应用的草稿。
3. 继续裁切、调色、加滤镜或局部图层。点击「输出设为同色域 16 位 PSD」或「输出设为同色域 16 位 TIFF」可将**全局导出**切换到当前照片已应用的工作空间。请同时检查导出尺寸与长边限制。
4. 将精修结果导出到新文件。网络分享可另外导出 sRGB JPEG。保留原片和工程，后续能从原片重新显影。矩阵直接保存在工程和命名版本中，DCP、外部色表和图层素材仍需一并保留。

![专业显影中的双光源标定、屏幕校色和 16 位输出](professional-210.png)

也可以在解压目录中运行以下 PowerShell 命令。将文件名替换为实际路径。

```powershell
.\LumaIsle.exe process -i portrait.dng --working-space prophoto-rgb --linear-ev -0.35 --linear-chroma 8 --color-space prophoto-rgb --tiff16 -o edited.tiff
```

只传 `--color-space` 会沿用原先的工作空间。新工程默认使用 sRGB。只需要传感器显影、跳过后期和裁切时可使用独立的 `raw-master` 命令，它也会跳过专业显影中的矩阵、线性曝光和线性色度。

## 用一组色卡校正偏色

**准备样本**　在目标光线下拍摄正对镜头、光照均匀且高光没有溢出的色卡。固定白平衡、曝光和 DCP。确保实拍与标准图的色块顺序一致，分别裁去外框，校正透视，每个色块占用同等大小的网格。标准图应来自可信的实测值或参考数据，并标明颜色空间。未嵌入 ICC 的常规图片会按 sRGB 读取。

**建立配置**　在「用色卡创建标定」输入列数、行数和名称，依次选择实拍图和标准图。程序读取所选文件的完整画面，取每格正中宽高各 40% 的区域，在选定工作空间中计算线性均值。界面中的裁切框不会代替对色卡文件的预裁切。默认 6 列 4 行，每边 2 至 64 格，总数至少 6，每格至少 8×8 像素。

**复核结果**　检查标定前后的线性 RGB 均方根误差。显示值对应全强度下的训练色块，高光溢出、色块顺序错误或灯光变化都可能影响实际结果。建议换一张未参与拟合的照片复核肤色、中性灰和高饱和区域。按需降低强度，点击「应用显影」。改变光源、相机、白平衡或 DCP 后请重新检查标定。

**保存与复用**　点击「另存配置」写入新的 JSON 文件。实拍文件带有机型信息时，配置绑定该机型。无法匹配的照片会提示错误，避免误套。缺少机型信息时需要自行确认。载入配置会使用它的工作空间，手动选择其他空间前请先移除标定。

```powershell
.\LumaIsle.exe calibrate -i shot.tiff --reference reference.tiff --columns 6 --rows 4 --working-space display-p3 --name "机身 A 日光" -o daylight.json
.\LumaIsle.exe process -i portrait.tiff --camera-profile daylight.json --calibration-strength 85 --color-space display-p3 --tiff16 -o corrected.tiff
```

使用 `calibrate --project` 可沿用工程中的传感器显影参数和工作空间。取样不应用已有的专业显影标定、线性曝光或线性色度。照片本身已带明显风格时，请使用相同流程的样片拟合。工程已有标定时，可在 `process` 中用 `--clear-camera-profile` 停用。

### 已有色块数值时

[色块样本示例](calibration-example.json)包含 24 对合成颜色，用于检查流程。请将数值替换为自己的测量结果。样本文件与拟合后的配置文件均使用 JSON，两者字段不同。

| 样本字段 | 填写方法 |
| --- | --- |
| `name` | 写明机身或光源，用于识别配置 |
| `space` | `srgb`、`display-p3`、`adobe-rgb` 或 `prophoto-rgb` |
| `camera` | 可选，应与原片 EXIF 的 Model 字段一致 |
| `patches` | 6 至 4096 组样本，每组包含 `measured` 和 `target` |
| `measured`、`target` | 在同一声明空间中编码的 RGB 三元组，范围 0 至 1。8 位通道除以 255，16 位通道除以 65535 |

```powershell
.\LumaIsle.exe calibrate --chart .\docs\calibration-example.json -o example-camera.json
```

程序将两个三元组转入线性 RGB，拟合一个带有弱单位矩阵约束的 3×3 变换。样本过暗、通道缺少独立变化、矩阵异常或拟合误差过大时会拒绝写入。该标定校正给定光照和显影条件下的色偏，不生成多光源 DCP 或打印机 ICC。

## 同一台相机在两种光线下的标定

例如在 3200 K 棚灯和 4800 K 日光灯下各拍一张色卡。两张照片保持机身、镜头、白平衡、DCP、工作空间与取样方式一致，分别拟合为两份单光源标定。**色温对应标定时的实际光源**。机身未绑定时，请自行核对两份标定来自同一台相机。

1. 在「色彩 → 专业显影 → 载入配置」中选择较暖的配置。
2. 展开「添加第二种光源」，输入两次实测色温，点「载入冷光配置」。两份配置的工作空间和机身绑定必须匹配。
3. 用「拍摄光源」或「暖光端／中间值／冷光端」指定场景的主光源，检查灰阶和肤色后点击「应用显影」。可以另存双光源配置，下次直接载入。
4. 单份标定的原始矩阵分别控制两个端点。中间值按倒色温插值，3200 K 和 4800 K 的等权点为 3840 K。最终标定强度沿用暖光配置，可另行调节。光屿拒绝超出标定范围的色温，RAW 白平衡保持原值。

```powershell
.\LumaIsle.exe pair-calibration --warm warm.json --cool cool.json --warm-k 3200 --cool-k 4800 --light-k 3840 -o studio.json
.\LumaIsle.exe process -i portrait.dng --camera-profile studio.json --light-k 4100 --color-space display-p3 --psd16 -o portrait.psd
```

此方式假设全图由一种主要光源照亮。人物和背景分别受窗光和室内灯照明时，应另外检查局部区域。两份标定不能自动推断光源光谱，也不能代替现场灰卡与机身实测。

## 让显示器与导出各用自己的色彩配置

「设置」和「专业显影」中的「屏幕校色」共用本机偏好。默认读取 [Windows 当前屏幕的 ICC](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-geticmprofilew)，换屏后会重新检测。手动文件只接受 RGB 显示器配置，最大 16 MiB。系统没有可用配置或已选文件失效时，画布回退 sRGB 并显示原因。若系统另有色彩管理，请核对系统设置和显示器实际校准情况。

- 主画布、原图对比、裁切预览、动态缩略图和智能候选使用屏幕配置。AI 试修的参考图先以 sRGB 生成，显示时再套用屏幕转换。直方图和示波器以 sRGB 参考图计算。
- 显示器配置路径只保存在本机，不随照片、预设和工程写出。命令行的 `--monitor-profile` 只作用于本次启动。使用 `system`、`srgb` 或指定的 ICC／ICM 文件路径。
- 屏幕预览仍使用 8 位显示纹理。不能凭此判断显示器已经校准、支持 10 位显示或 HDR。打印用的配置请在「摄影工具 → 软打样」中使用。

```powershell
.\LumaIsle.exe gui --open portrait.dng --panel 专业显影 --monitor-profile system
.\LumaIsle.exe gui --open portrait.dng --monitor-profile screen.icm
```

## 保留可编辑的 PSD 图层

选中 PSD 后勾选「PSD 16 位」，或在专业显影中选同色域输出。默认沿用 8 位。建议让工作空间与导出空间一致，尤其是带半透明图片图层的工程。16 位 PSD 和宽色域 PSD 内嵌 RGB ICC。光屿在生成内置配置时按 [ICC.1:2022](https://archive.color.org/specification/ICC.1-2022-05.pdf) 写入 D50 连接空间白点和四字节对齐的标签，保留旧版配置的识别能力。导出遵循 [Adobe PSD 文件格式](https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/)，使用未压缩通道，16 位图层栈写入 `Lr16`。

- 打开 PSD 优先显示合并图。拆分到新目录会生成 `base.png`、图层 PNG 和 `layers.lumaisle.json`。支持普通 RGB 像素图层、可见性、位置、透明度和受支持的混合模式。16 位像素和透明通道保留 16 位，图层不透明度遵循 PSD 的 8 位字段。
- 使用增强、水印、缩放或跨色域图层混合时，顶层可能带有「导出效果」合成结果。继续修改下方图层前请先隐藏该层。图片图层校色与底图精修已写入像素。智能对象、文字和调整图层等不能原样还原。
- 内置 ICC 可自动恢复对应工作空间。其他 RGB ICC 随拆出的 PNG 保存，重开该工程时按 sRGB 工作空间解释转换。8 位 sRGB PSD 为兼容旧流程不强制嵌入配置。
- PSD 单边最多 30000 像素，总像素不超过 6000 万，图层与合成数据另有约 15 亿字节的上限。16 位多层文件可能提前触及限制。可减少图层、缩小长边，或另存 16 位 TIFF。

```powershell
.\LumaIsle.exe process -i source.tif --working-space display-p3 --color-space display-p3 --psd16 -o edited.psd
.\LumaIsle.exe extract-psd -i edited.psd -o recovered
```

## 颜色和性能边界

- 支持的 RAW 从传感器显影到所选工作空间。常规 RGB 图片从嵌入的 ICC 直接转换，未标记图片按 sRGB 解释。带 RGB ICC 的 8／16 位 PSD 合成图支持直接转到工作空间，浮点、灰度和 CMYK 沿用近似读取方式。推荐保留带 RGB ICC 的源文件。
- 精修使用 32 位浮点通道，颜色限制在所选空间内的 0 到 1。矩阵、曝光和色度在同一次线性计算中合并。线性曝光每增加 1 EV 增益翻倍，线性色度 −100 为等亮度灰色。传统滑杆和部分人像模型按编码后的通道工作，切换空间后应复查风格和肤色。
- 屏幕上看不到的宽色域颜色仍可通过同色域 16 位 TIFF 或 PSD 保留。摄影工具的中间图、网络版和小样使用 sRGB。
- 显影区显示本次会话主预览的最近耗时和均值，包含主预览渲染与屏幕转换，文件解码、排队和纹理上传另计。鼠标悬停可查看帧数与峰值。
- 桌面程序缓存固定工作空间的转换，按 8192 像素一块并行处理，16 位 TIFF 编码直接借用通道缓冲区。实际速度与照片、硬件和启用的模型有关。见[2.0 性能数据](regression-200.json)和[2.1 回归数据](regression-210.json)。

- 批量导出会先规划文件名。默认会依据 Windows 可用内存和抽样照片尺寸限制同时处理的原图张数，PSD、超分和 AI 降噪更保守。需要固定并发时可以指定 max-in-flight。覆盖模式下，同批次重名会在开始前拒绝。

在支持 DirectML 的电脑上，如果降噪比 CPU 慢，可在设置中勾选「RGB 降噪单独使用 CPU」，重启后生效。命令行可用 `--gpu --cpu-denoise`。本次推理设备列表显示每个模型最近成功加载时选择的后端，实际算子仍可能回退至 CPU。

## 在便携目录复验

```powershell
.\lab\python.exe .\tools\verify_pro_engine.py .\LumaIsle.exe --gui
.\lab\python.exe .\tools\verify_colour_workflow.py .\LumaIsle.exe --gui
.\lab\python.exe .\tools\benchmark_rgb.py ..\LumaIsle-1.20.0\LumaIsle.exe .\LumaIsle.exe --width 6000 --rounds 7
```

把最后一条命令中的旧版本路径改成实际位置。计时包括进程启动、解码、颜色转换、编码和写盘，先分别预热，再交替执行并核对每次 TIFF 的完整像素摘要。Windows 下还会记录进程峰值工作集。

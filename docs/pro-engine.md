# 专业显影与相机标定

想保留高饱和的花瓣、布料或霓虹灯颜色，先选工作空间，再调色。**工作空间决定精修时能保留的颜色，输出空间决定交给下游软件的颜色。** 已经被相机或旧文件裁掉的颜色无法靠转换恢复。

## 先完成一张 16 位精修

1. 打开 RAW 或带 RGB ICC 的照片。展开「色彩 → 专业显影」，选择 Display P3、Adobe RGB 或 ProPhoto RGB。普通网络图片可继续使用默认的 sRGB。
2. 可选载入相机标定配置。调整「线性曝光」和「线性色度」，点击「应用显影」。完成前先保留上一次画面。应用后可在「历史」撤销、重做或保存为命名版本。换图会放弃未应用的草稿。
3. 继续裁切、调色、加滤镜或局部图层。点击「输出设为同色域 16 位 TIFF」可将**全局导出**切换到当前照片已应用的工作空间。请同时检查导出尺寸与长边限制。
4. 将精修结果导出到新文件。网络分享可另外导出 sRGB JPEG。保留原片和工程，后续能从原片重新显影。矩阵直接保存在工程和命名版本中，DCP、外部色表和图层素材仍需一并保留。

![专业显影中的工作空间、标定强度、输出和预览计时](professional-200.png)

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

## 颜色和性能边界

- 支持的 RAW 从传感器显影到所选工作空间。常规 RGB 图片从嵌入的 ICC 直接转换，未标记图片按 sRGB 解释。PSD 合成预览、灰度和 CMYK 解码结果按 sRGB 处理。推荐保留带 RGB ICC 的源文件。
- 精修使用 32 位浮点通道，颜色限制在所选空间内的 0 到 1。矩阵、曝光和色度在同一次线性计算中合并。线性曝光每增加 1 EV 增益翻倍，线性色度 −100 为等亮度灰色。传统滑杆和部分人像模型按编码后的通道工作，切换空间后应复查风格和肤色。
- 画布、前后对照和缩略图使用 sRGB 预览。屏幕上看不到的宽色域颜色仍可通过 16 位 TIFF 保留。当前不读取显示器校准配置。8 位分层 PSD、摄影工具的中间图、网络版和小样使用 sRGB。支持宽色域标记的输出包括 TIFF、JPEG、PNG。
- 显影区显示本次会话主预览的最近耗时和均值，包含主预览渲染与屏幕转换，文件解码、排队和纹理上传另计。鼠标悬停可查看帧数与峰值。
- 桌面程序缓存固定工作空间的转换，按 8192 像素一块并行处理，16 位 TIFF 编码直接借用通道缓冲区。实际速度与照片、硬件和启用的模型有关。见[回归与性能数据](regression-200.json)。

## 在便携目录复验

```powershell
.\lab\python.exe .\tools\verify_pro_engine.py .\LumaIsle.exe --gui
.\lab\python.exe .\tools\benchmark_rgb.py ..\LumaIsle-1.20.0\LumaIsle.exe .\LumaIsle.exe --width 6000 --rounds 7
```

把第二条命令中的旧版本路径改成实际位置。计时包括进程启动、解码、颜色转换、编码和写盘，先分别预热，再交替执行并核对每次 TIFF 的完整像素摘要。Windows 下还会记录进程峰值工作集。

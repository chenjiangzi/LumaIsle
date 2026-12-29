<p align="center"><img src="crates/lumaisle/assets/lumaisle.png" width="76" alt="光屿图标"></p>
<h1 align="center">光屿修图 · LumaIsle</h1>
<p align="center">Windows 风光调色、人像精修、RAW 显影和可撤销的 AI 试修</p>
<p align="center"><a href="https://github.com/chenjiangzi/LumaIsle/releases/latest">下载 Windows 便携版</a>　·　<a href="docs/engineering.md">助手怎样工作</a>　·　<a href="release-2.2.0.md">本版说明</a>　·　<a href="THIRD_PARTY.md">组件与许可</a></p>

![光屿修图的原图、首轮试修和回看候选](docs/workspace.png)

光屿把一句修图要求变成可以继续编辑的滑杆、选区、曲线或笔触。它先渲染当前工程，检查模型选择的工具，在本机试修，再由你决定是否写回。无需联网就能手动修图、编辑工程和回放已有记录。

## 2.2.0 批量稳定性、屏幕校色、双光源标定与分层交付

在「色彩 → 专业显影」中，可以用两份实测色卡标定覆盖一段光源色温范围。选好工作空间并应用显影后，点击「输出设为同色域 16 位 PSD」，即可保留裁切后的原片、精修层和图片图层。

- 屏幕校色默认跟随 Windows 当前显示器，也可以指定 RGB ICC 或切到 sRGB。切换屏幕配置只改变预览。直方图与示波器使用固定的 sRGB 参考画面，导出按文件的输出色域处理。
- 分层 PSD 支持 8 位或 16 位 RGB。拆分支持的像素图层后，可以在光屿重新编辑位置、不透明度及混合模式。需要调整原精修滑杆时，请保留光屿工程。
- 可以让 RGB 降噪单独使用 CPU，其他模型仍可用 DirectML。个人预设在增删后保留分类和来源。预设库读取失败或其他窗口改过文件时，光屿会提示并停止写入。

[更新说明](release-2.2.0.md)　·　[操作与命令行指南](docs/pro-engine.md)　·　[专业显影界面](docs/professional-210.png)　·　[验证记录](docs/regression-220.json)

## 2.0.0 宽色域精修与相机标定

在「色彩 → 专业显影」选择工作空间，按需用色卡校正偏色，再进行精修。可一键将全局导出设为与当前工作空间一致的 16 位 TIFF。 [查看更新说明](https://github.com/chenjiangzi/LumaIsle/blob/v2.0.0/release-2.0.0.md)

- 支持 Display P3、Adobe RGB 和 ProPhoto RGB 的浮点精修。2.0.0 的画布按 sRGB 预览。旧工程沿用原有设置。
- 可用实拍和标准色卡图或成对 RGB 样本建立相机配置。标定、线性曝光和线性色度支持历史记录和命名版本。
- 同机 6000×4000 合成 PNG 转 Display P3 16 位 TIFF 的测试中，7 轮耗时中位数较 1.20.0 缩短 37.4%，输出像素一致。

[操作与命令行指南](docs/pro-engine.md)　·　[专业显影界面](docs/professional-200.png)　·　[复测数据](docs/regression-200.json)

## 1.20.0 组照一致性与异常片交付

从「任务」打开「组照交付」，或右键照片将它作为标准片。每组可以有不同的标准片。先复测并按原因检查异常片，最后只交付勾选项。 [查看更新说明](https://github.com/chenjiangzi/LumaIsle/blob/v1.20.0/release-1.20.0.md)

## 1.19.0 智能候选与局部锁定

打开右侧「候选」，在本机比较六种根据当前照片测光的调色。选中一项可在主画布预览，单独调整强度。点击「记录偏好」后，光屿才会学习这次选择。 [查看更新说明](https://github.com/chenjiangzi/LumaIsle/blob/v1.19.0/release-1.19.0.md)

## 1.18.0 编辑历史与命名版本

在右侧选择「历史」或按 Ctrl+H，直接跳到任意一步。把满意的调整记为命名版本，保存工程后，下一次打开仍能调出。 [查看更新说明](https://github.com/chenjiangzi/LumaIsle/blob/v1.18.0/release-1.18.0.md)

## 1.17.1 原片保护和工程恢复

- **导出前核对尺寸**　新工程默认保留裁切后的分辨率，工作图和超分输出上限为 6000 万像素。导出按钮会显示预计尺寸。旧工程保留原设置，必要时在导出设置中选择「仅本次按原尺寸导出」。单图和批处理都会拦截对原片的覆盖。
- **带走工程和素材**　把照片、图层、外部色表等素材放在工程目录或子目录中，保存后可以整夹搬迁。打开时会核对原片内容。新版保存仿色统计值，移走参考图也能继续调整。缺少这些数据的旧工程需要重新选择参考图并保存一次，或关闭仿色。
- **在主画布看试修**　切换首轮和回看候选时，可在同一位置放大、滑动比较或按住查看调整前。滤镜缩略图也会跟随当前裁切和调色更新。

[更新和升级说明](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.1/release-1.17.1.md)　·　[试修界面](docs/trial-1171.png)　·　[离线验收记录](docs/regression-1171.json)　·　[交付检查脚本](tools/verify_delivery.py)

## 1.17 富士与柯达胶片库

打开「滤镜」选品牌，或直接搜索 CC、NC、NN、Portra、500T 和 5219。经典正片、经典负片、怀旧负片使用光屿自制的显示色彩拟色。机内同名模式、第三方胶片模拟和实体胶片在不同输入上的表现会有差异。

| 想试的颜色 | 推荐先试 |
| --- | --- |
| 低饱和街拍、阴天纪实 | 富士 CC · 经典正片 |
| 偏青绿的暗部、浓一些的色彩对比 | 富士 NC · 经典负片 |
| 琥珀亮部、暖调生活感 | 富士 NN · 怀旧负片 |
| 自然肤色、多人合照 | 柯达 Portra 160 NC、400 NC |
| 夜色、日光电影感 | 柯达 VISION3 500T / 2383、250D / 2383 |

内置 64 套 LUT，其中 25 套富士、30 套柯达。需要在其他软件使用时，可以单独下载 [55 份 .cube 色表](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.17.0/LumaIsle-1.17.0-Film-55-sRGB.zip)。光屿 1.17 系列已内置这批色表。点击滤镜应用，拖动强度微调，选择「无滤镜」保留其余调整。

[胶片目录与输入条件](docs/film-117.md)　·　[实测数据](docs/regression-117.json)　·　[滤镜与风光回归](tools/verify_landscape.py)

## 风光与祛雾

打开照片，在「色彩」上方拖动**智能祛雾**，或点「一键祛雾」先看对照。想保留云海或前景雾气，可以在「局部调色」选中山体，再展开「局部黑白场与细节」。全局和局部智能祛雾默认关闭。

「AI 修图 → 风光修图」的**分析并试修**在电脑上完成。先用自动模式测光，或选自然风光、清透山水、林间青绿、金色日落、蓝调夜景、青橙电影、黑白地貌。开启智能分区后，程序会按实际画面选择天空、水面、山体、植被和建筑。点「应用到照片」后仍可逐层微调，Ctrl+Z 可撤销。

[风光用法与限制](docs/landscape-116.md)　·　[1.16 祛雾回归](docs/regression-116.json)

## 摄影工作台

| 要做的事 | 在哪里找 |
| --- | --- |
| 处理包围曝光、全景、HDR 全景，校正建筑线条 | 摄影 → 合成 |
| 打开拾帧清单，批量校正曝光或肤色 | 顶栏「拾帧」与底片右键「组照匹配」 |
| 留住发丝，检查局部肤色和曝光 | 色彩 → 局部调色、示波器与曝光警告 |
| 编辑、交换 XMP 和署名信息，保存虚拟副本和相册 | 摄影 → XMP、目录、筛选 |
| 对比 AI 降噪处理，选用输出锐化 | 设置 → 导出 |
| 检查打印色域，导出多页 PDF | 摄影 → 软打样、排版 |

[摄影工作台说明与已知限制](docs/development-115.md)　·　[可复现的本地回归](tools/verify_lab.py)　·　[公开人像和合照测试记录](docs/regression-115.json)

## 三条人像修图路径

- **按你喜欢的效果试修。** 在「AI 修图 → 本机人像」选择「自动」，程序会实际渲染自然、明透、质感三种风格，每种最多两档。可以逐人查看或跳过。盲选时点「选中并记住」才更新本机偏好，应用到照片还需单独确认。
- **细修遮挡和碎发。** 在「人像 → 分人精修」按需保护手指、手掌、镜框和镜片。模型漏掉的饰品和手臂可以画入当前人物的「手绘保护区」。在「色彩 → 局部调色」用小范围的碎发选区处理细线，先放大看轮廓。
- **换衣色或换款。** 局部衣服选区支持「只换衣色 · 保持原款」。从已导入的照片或本次服装参考图取色后，可在同组照片中沿用该色样。要换款或增加物体，可以用选装的本机生成功能，或在核对附件后使用订阅修图。选择本机独立图层时，生成后先检查，点「添加为独立图层」才写入工程。

[查看 1.12 的用法、实测和限制](docs/lighting-112.md)　·　人像预设面板已内置原有14套加55套审美配方　·　[逐项数据](docs/checks-19.json)　·　[星海Photo完整合集审美配方](docs/portrait-study/星海Photo完整提炼报告.md)

### 同一张底图上新增花瓶

| 原始模式 | 新增物体模式 |
| --- | --- |
| ![原始模式的平滑色块](docs/lab/object-original.png) | ![新增物体模式生成的花瓶](docs/lab/object-vase.png) |

两次都使用同一张 960 × 720 渐变底图、同一选区、相同提示词、种子 17 和 6 步快速采样。两版都只运行一轮。下载后打开 [本机生成对照页](docs/lab/objects.html)，可拖动分界线，另有杯子、玩具鸭和重试案例。

## 第一次使用

1. 在 [Releases](https://github.com/chenjiangzi/LumaIsle/releases/latest) 下载 `LumaIsle-2.2.0-Windows-x64.zip`，解压到可写目录，运行 `LumaIsle.exe`。请保留相邻的 models、runtime、lab 和扩展文件夹。便携版包含摄影工具运行环境，无需另装 Python。
2. 拖入照片，先试「人像 → 分人精修」「色彩 → 局部调色」或「背景 → 镜头虚化」。照片和参数保存在不同文件中，导出请另选目标位置。
3. 想离线查看模型能做什么，打开压缩包里的 `docs/lab/index.html`。选一个案例，拖动分界线，切换首轮和回看版本。把对应色卡拖入光屿，在「AI 修图 → 查看工具与使用条件 → 打开本机工具记录」中选择同目录 JSON，即可重放。

## 修图助手

本机人像、本机风光和一键祛雾都可以离线使用。发送文字指令时，「AI 修图」通过 OpenAI 兼容的 Chat Completions 服务调用本机工具。默认接入运行在本机的 Magpie 网关 `http://127.0.0.1:3425/v1`，默认路由为 `auto/deepseek-v4.1-flash`。点「刷新模型」可读取网关实际提供的列表。使用本地网关时，照片预览仍可能转发至你选用的服务。

- **发送预览** 开启时发送最长边 768 像素的预览和你选择的参考图。关闭后两种图片都留在设备上，仍会传输文字、可用工具、当前参数与亮度统计。
- **回看一次** 允许同一路由在本机试修后再检查一轮。默认只发一次请求。启用回看时最多两次，失败后不会自动切换服务。实际用量由服务商计算。
- **应用前确认** 默认开启。你可以比较候选、放弃结果、保存记录，或应用到照片并用 Ctrl+Z 整体撤销。点修及分人定位请保存完整工程。
- **JSON 兼容** 用于缺少函数调用能力的模型。服务仍需支持结构化 JSON。遇到未知参数、越界值、过期目标或不可用工具时，应用会保留原工程。

可以试试「只降低天空饱和度，地面不变」「把第一张已选人脸提亮 12，其他人保持不动」「保留当前曲线，把蓝色明度再提高 10」。人像和场景分割依赖本地模型，复杂遮挡与小脸请放大核对。

[工具清单及限制](docs/engineering.md)涵盖 221 个独立数值控件、33 种选区、31 个分人参数、点修笔和可见图层。裁切、液化、生成式换装、批量同步、文件读写和导出由用户操作。

## 从选片到交付

1. 在拾帧将选中照片发送给光屿，或拖入一份选片清单。右键缩略图查看诊断、创建虚拟副本或按同组同步调色。
2. 进入「色彩 → RAW 显影」，调整拍摄白平衡、曝光、高光恢复和 Bayer 降噪。可以导入匹配机型的 DCP，并直接保存 16 位 TIFF 母版。
3. 使用「点颜色」分别调节色样权重，按深度取样并与人物选区求交。开启示波器、肤色参考线和红蓝警告复核亮部及暗部。
4. 右键标准照片，打开「组照匹配」。程序按场景试修、重新测量，并让你勾选要写回的照片。导出可同时保留主规格、网络版与小样。

[1.14 详细用法与边界](docs/development-114.md)　·　[拾帧协议和入口](docs/framepick.md)　·　[公开试片与测量数据](docs/regression-114.json)

默认精修使用 sRGB，也可在「专业显影」选择 Display P3、Adobe RGB 或 ProPhoto RGB。独立的 RAW 母版命令仅导出传感器显影结果。DCP 提供部分三通道配置支持。多张合成、软打样和打印排版在摄影工具中处理。XMP 可交换常用调色和元数据，Adobe 专有蒙版和旧版本数据库之间的完整互通尚未验证。

## 光影与光线复查

在「色彩调整 → 光影效果」里可以使用三组新工具。

- 五官定向补光沿人脸网格分开调整额头、眼周、鼻梁、面颊和下巴，支持补光方向、冷暖、柔和度和眼神光。合照可以先点「选择人脸」再调整。
- 人物与背景分光使用人物蒙版，把人物和环境分开提亮或压暗，带边缘过渡和逆光平衡。缺少可靠人物蒙版时会提示，保持原图不变。
- 参考光线匹配会在本机提取亮度分位、冷暖倾向、上下左右亮度差，并可按人物和背景分别匹配。工程只保存测光数据，不保存参考图片像素。

点击「光线复查」会生成关闭光影和当前光影两版同构图预览。可以在两张图上依次点击亮面、中间调和暗面。程序会检查明暗层次是否被压平、反转、裁切或被纹理干扰。这个提示来自同一位置的 L* 对比，只作为复核辅助。

这些功能会在预览、工程重开和导出中使用同一处理顺序。默认参数保持关闭。复杂遮挡、小脸和发丝边缘仍建议放大检查。

## 订阅修图

「订阅修图」用于生成式局部替换、整图、换装或扩图。可使用 Magpie 的 ChatGPT 图像通道或 [Gemini App 浏览器扩展](crates/lumaisle/gemini-app/README.md)，另有独立的 Antigravity CLI 选项。三者的账号状态和用量由各自服务决定。首次使用需要用户自行完成相应客户端登录及配对。生成服务接收的是你确认的图片和指令，不能操作本地滑杆。

操作前核对实际发送范围。网页适配可能因站点更新而失效。不要分享本机生成的配对文件、账号配置或带有私人图像的任务目录。

## 模型与校验

Windows 便携版含 17 个辅助模型和 CPU 推理库。可选大模型按需下载。查看 [第三方说明](THIRD_PARTY.md) 和 [文件清单](tools/models.json)，按需运行下面的 PowerShell 命令。只做校验不会联网。

```powershell
.\tools\Models.ps1
.\tools\Models.ps1 -Group erase -Install
.\tools\Models.ps1 -Group restore -Install
.\tools\Models.ps1 -Group clothes -Install
.\tools\Models.ps1 -Group studio -Install
```

`erase` 用于智能消除，`restore` 用于生成式面部修复，`clothes` 为可选的服装细分，`studio` 用于本地填充和扩图，后者另外需要约 2 GB 空间。仅在核对模型许可并需要该功能时执行对应的一行。脚本检查 SHA-256，不覆盖不一致的文件。

## 命令行

在 Git Bash 或终端运行。PowerShell 调用 Windows 图形子系统程序时，可在命令末尾追加 `| Out-Host` 等待输出。

拾帧 Framepick 可以把选片结果以只读清单交给光屿。清单扩展名为 `.framepick.json`，协议版本为 `schema_version: 1`。清单导入会优先打开 RAW 原片，找不到 RAW 时使用 JPG/PNG。缺失文件会跳过并在状态栏报告，清单本身不会被改写。

```powershell
.\LumaIsle.exe --import-manifest "D:\Photos\2024-10-19\select.framepick.json"
```

也可以点击窗口顶部的“拾帧清单”，或把 `.framepick.json` 直接拖到窗口。每张照片的相似组号、推荐标记、选片理由和 AI 诊断会保存到照片工程与自动暂存中，缩略图会显示 `G组号` 和推荐星标。右键缩略图可以查看诊断，并把该照片的调色同步到同一份清单的同组照片。各张的裁切、图层、评分和精修保持独立。详见[拾帧联动说明](docs/framepick.md)。

```powershell
.\LumaIsle.exe ai-tools | Out-Host
.\LumaIsle.exe ai -i .\docs\lab\a.png --replay .\docs\lab\tone.json -o .\result.png | Out-Host
.\LumaIsle.exe gui --open .\docs\lab\c.png --review-plan .\docs\lab\teal.json
.\LumaIsle.exe ai -i .\docs\lab\a.png --prompt "轻微调暖，保持高光" --dry-run | Out-Host
```

去掉 `--dry-run` 才会调用所配置的模型。可加 `--review`、`--no-image`、`--trace actions.json`、`--out-project photo.lumaisle.json` 和 `-o result.png`。照片路径、图层路径和人物坐标可能保存在工程里，公开分享前请检查内容。自有 API 配置使用 `LUMAISLE_AI_URL`、`LUMAISLE_AI_MODEL` 和 `LUMAISLE_AI_KEY`，建议使用可信的本机网关。仓库没有预置密钥。

## 从源码构建

需要 Windows x64、Rust 1.92 或更高版本、可用的 Windows 链接器和资源编译器。发布版在 Rust 1.100.0 与 MinGW-w64 下验证，GNU 工具链需要 `gcc` 和 `windres`。MSVC 构建脚本使用 `rc.exe`，本次未验证该工具链。

```powershell
cargo build --locked --workspace --release
cargo test --locked --workspace --release
python tools/verify_assistant.py target/release/LumaIsle.exe
python tools/verify_framepick.py target/release/LumaIsle.exe
```

模型和运行库未提交进 Git。可以把新编译的程序放入便携包根目录运行，或把包中的 `models`、`runtime`、`lab`、`yunet.onnx` 和未配对的 `LumaIsleChrome` 放到程序旁。助手的离线验证脚本只用 Python 标准库，自建回环服务，运行时无需真实账号。人像与图层检查另需 Python 3.11+、Pillow 和 NumPy。把可执行文件路径换成自己的便携版位置，末尾可加本地照片。

```powershell
python tools/verify_portrait.py .\LumaIsle.exe
```

## 验证范围

[1.15 使用与验收](docs/development-115.md)涵盖合成、打印、相机显影、目录和文件交换。[1.14 显影与交付](docs/development-114.md)、[1.12 光线复查](docs/lighting-112.md)、[1.10 人像预设](docs/portrait-110.md)、[1.8 试修与图层](docs/portrait-18.md)和[早期工具验证](docs/validation.md)保留各版本当时的测量条件。[控件数据](docs/control-checks.json)和[模型任务](docs/model-checks.json)可与[本机对比页](docs/lab/index.html)一起查阅。

## 许可协议

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](./LICENSE)

本项目原创源代码与文档采用 [MIT + NO CLAUDE License (MITNC-1.0)](./LICENSE)（`SPDX-License-Identifier: LicenseRef-MITNC-1.0`）发布。项目中引用的第三方算法、模型、数据与运行库保留其各自原有许可，详见 [第三方组件说明](THIRD_PARTY.md) 与 `crates/lumacore/licenses/`。

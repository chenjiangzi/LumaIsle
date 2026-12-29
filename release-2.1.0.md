# 光屿修图 · LumaIsle 2.1.0

[下载 Windows x64 便携包](https://github.com/chenjiangzi/LumaIsle/releases/download/v2.1.0/LumaIsle-2.1.0-Windows-x64.zip)　·　[SHA-256](https://github.com/chenjiangzi/LumaIsle/releases/download/v2.1.0/LumaIsle-2.1.0-Windows-x64.zip.sha256)　·　[图文操作指南](https://github.com/chenjiangzi/LumaIsle/blob/v2.1.0/docs/pro-engine.md)　·　[回归数据](https://github.com/chenjiangzi/LumaIsle/blob/v2.1.0/docs/regression-210.json)

## 从显影到分层交付

- 在「色彩 → 专业显影」选择工作空间。屏幕校色默认跟随 Windows 当前显示器，也可手动指定 RGB ICC 或选择 sRGB。无法使用时会回退 sRGB 并提示原因。直方图与示波器基于固定的 sRGB 参考画面。
- 载入暖光标定后，展开「添加第二种光源」，选择同机身、同空间的冷光标定。在两种实测光源之间调节拍摄色温，继续使用原有的 RAW 白平衡。光屿可将两端矩阵连同选定色温一起存进工程。
- 点击「输出设为同色域 16 位 PSD」，保留原片、精修层、图片图层和透明通道。支持 sRGB、Display P3、Adobe RGB 和 ProPhoto RGB。适合继续调色的底片可另存 16 位 TIFF。
- 修正新生成 RGB ICC 的白点与标签对齐。能直接识别 2.0.0 的旧配置，避免同色域重开损失精度。复杂 PSD 可使用合并图，拆分仅支持普通 RGB 像素图层。保留工程才能继续调整原来的滑杆。

## 日常修图

- 使用 DirectML 时，可以让 RGB 降噪单独走 CPU。设置里可查看每个模型最近一次加载时的推理设备。实际加速取决于显卡和模型，部分算子仍可能回退到 CPU。
- 增删个人预设时保留分类和来源。当文件已被其他窗口更改或读取失败时，界面会停止保存并提示。
- Gemini App 助手 1.1.3 区分登录提示、页面加载超时和编辑区未就绪。改善订阅修图错误提示，避免重复发送。使用旧扩展的用户可按[扩展说明](https://github.com/chenjiangzi/LumaIsle/blob/v2.1.0/crates/lumaisle/gemini-app/README.md)更新并保留本机配对文件。

## 验证范围

- 619 项 Rust 和专用环境测试通过，包含本机人像、景深、组照、降噪与隔离 Chromium 队列。用合成图和公开样片检查了 221 个滑杆的像素变化。订阅网站测试采用本地模拟，没有对第三方服务可用性作保证。
- 58 张公开人物题材照片和 2 张 RAW 原尺寸处理，包含 20 张合照。16 位 PSD 合并图重开与直接导出的同色域 TIFF 逐像素一致。在 8 份独立的三层文件上用 psd-tools 复核了图层、透明度和合成图。未使用 Photoshop 桌面版验收。
- [Middlebury 公开色卡](https://vision.middlebury.edu/color/data/)中 24 款相机、两种光源的 48 组留出曝光，匹配光源后平均线性 RGB 均方根误差从 0.04018 降至 0.01293。该数据是对齐后的色卡图，未验证第三种实拍光源或同一画面内多种光源的分区校正。
- 单台 Intel Iris Xe 上，6 次小图 RGB 降噪测试中，首张之后的输出间隔中位数为 DirectML 3.125 秒、单独指定 CPU 0.328 秒。后者与纯 CPU 输出完全一致。不同设备表现可能不同。

## 安装

把 ZIP 解压到新的可写目录，保留模型、运行时、摄影工具和扩展子目录，然后启动 `LumaIsle.exe`。旧版本个人预设与暂存沿用原配置目录。请保留原工程，按需迁移自己另装的模型及本机配对文件。不要把配对文件或账号配置放入共享包。

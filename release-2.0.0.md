# 光屿修图 · LumaIsle 2.0.0

[下载 Windows x64 便携版](https://github.com/chenjiangzi/LumaIsle/releases/download/v2.0.0/LumaIsle-2.0.0-Windows-x64.zip)　·　[下载 SHA-256 校验文件](https://github.com/chenjiangzi/LumaIsle/releases/download/v2.0.0/LumaIsle-2.0.0-Windows-x64.zip.sha256)

在「色彩 → 专业显影」选择工作空间，按需用色卡校正偏色，再进行精修。可一键将全局导出设为与当前工作空间一致的 16 位 TIFF。 解压到新的可写目录，打开 `LumaIsle.exe`。请保留相邻的模型、运行库和工具文件夹。重要工程建议先备份，新功能的参数在旧版本中可能无法识别。

## 从原片到精修成片

- 支持 sRGB、Display P3、Adobe RGB 和 ProPhoto RGB。支持的 RAW 和带 RGB ICC 的图片可直接进入所选工作空间，保留超出 sRGB 的颜色。未标记的常规图片按 sRGB 解释。
- 新增线性曝光、线性色度和相机标定。可以导入测量样本，或选择一对裁好的实拍色卡与标准图。拟合后显示色块数、误差和校正矩阵。点「应用显影」后可随时撤销，工程和命名版本会保存标定结果。
- 画布、对照、缩略图和分层 PSD 使用 sRGB。精修主文件推荐选择同色域 16 位 TIFF。输出空间和工作空间独立设置。旧工程默认继续使用 sRGB，早期未保存仿色统计量的工程需要重新选择参考图。

[显影与色卡操作指南](https://github.com/chenjiangzi/LumaIsle/blob/v2.0.0/docs/pro-engine.md)　·　[合成色块示例](https://github.com/chenjiangzi/LumaIsle/blob/v2.0.0/docs/calibration-example.json)

## 性能和验证

固定空间的颜色转换可以复用，图像按块并行转换。16 位 TIFF 编码减少一次整图复制。专业显影面板也会显示主预览实际耗时。

在同一台 Windows 电脑用 4 个 CPU 线程将 6000×4000 合成 PNG 转为 Display P3 16 位 TIFF。对 1.20.0 和 2.0.0 分别预热后各跑 7 次，端到端耗时中位数从 1063.45 ms 降到 665.68 ms，缩短 37.4%。峰值工作集中位数从 946.67 MiB 降到 673.62 MiB。所有输出的 16 位像素摘要一致。其他照片、硬件和处理步骤的收益会有差异。

三个宽色域的同空间测试均保留原始通道值。合成 Bayer DNG 的中性显影与 ProPhoto RGB 母版逐通道一致。标定使用合成色卡复核，实际拍摄请用另一张照片确认肤色与中性灰。

[完整测试记录](https://github.com/chenjiangzi/LumaIsle/blob/v2.0.0/docs/regression-200.json)　·　[本机复测脚本](https://github.com/chenjiangzi/LumaIsle/blob/v2.0.0/tools/verify_pro_engine.py)

## 这次升级还包括

保留 1.17.1 的原片保护、仿色恢复和导出尺寸提示，1.18 的主画布试修、动态滤镜预览和可跳转历史，1.19 的六种智能候选、偏好学习与选区锁定，以及 1.20 的组照标准片、异常片复核和批量交付。偏好只在主动记录时更新并保存在本机。

## 组件和许可

内置 64 套色表，无需另装色表包。Film simulations from GlassMeter by Glass Works (glass-works.ai). 其中五套源于 GlassMeter，按 CC BY 4.0 提供并转为 16 位网格。其他风格含 t3mujinpack 和 Spectral Film LUT 的作品。详见[来源、变更与许可](https://github.com/chenjiangzi/LumaIsle/blob/v2.0.0/THIRD_PARTY.md)。

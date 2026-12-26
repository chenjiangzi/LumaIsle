# 光屿修图 · LumaIsle 1.17.1

**Windows x64 便携版**　下载 [LumaIsle-1.17.1-Windows-x64.zip](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.17.1/LumaIsle-1.17.1-Windows-x64.zip)，解压到新的可写目录，运行 `LumaIsle.exe`。模型、运行库和摄影工具已随包提供。可用同名 [SHA-256 校验文件](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.17.1/LumaIsle-1.17.1-Windows-x64.zip.sha256) 核对下载内容。

## 导出和工程

- **保护原片**　单图处理、AI 输出、图形界面和批处理会拒绝覆盖原片，包含相对路径、Windows 大小写别名和硬链接。另存时默认加上「-光屿」。批处理默认自动编号，部分失败时命令返回非零退出码。
- **按实际尺寸导出**　新工程默认保留裁切后的像素。顶部和导出设置显示预计尺寸，工作长边、导出上限、旋转和超分都会计入。已设置较小工作尺寸的工程仍沿用原值，可选「仅本次按原尺寸导出」。工作图与超分输出仍受 6000 万像素上限约束。
- **仿色随工程保存**　工程保存带版本的全图和肤色 Oklab 统计值，参考图的路径与像素不会写入仿色数据。重开时仍能调整分区和强度。AI 命令导出 PNG 等格式时，工程会记录相同的格式。
- **整夹迁移**　同一工程目录内的原片、图层、背景、外部 LUT、DCP 和水印标志使用相对路径。打开时核对原片摘要。依赖缺失时，图形界面会列出文件供重新关联，取消后保留当前工作区。

## 预览和试修

- 滤镜卡片从当前裁切和编辑状态开始，替换正在使用的 LUT。先更新可见卡片，快速切图时丢弃过期结果。
- 试修待确认时，助手停靠右侧，主画布显示当前候选。可以拖动分界线、按住查看调整前、滚轮放大和拖动画面。切换候选保留观察位置，放弃试修不会新增撤销记录。

[查看试修界面截图](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.1/docs/trial-1171.png)

## 旧工程与升级

旧工程若没有保存仿色数据，请重新选择原参考图并保存一次，或停用仿色。旧版已丢失的参考信息无法自动还原。旧工程未记录原片摘要，手动关联时请核对照片。工程目录以外的文件仍需保留原路径或重新关联。建议先备份重要工程，使用新版另存后再迁移。

## 离线自检

在解压后的 `LumaIsle` 目录中打开 PowerShell，执行下列命令。脚本在临时目录中创建副本，检查原片保护、成片尺寸、仿色恢复、工程迁移、滤镜缩略图和试修画布。附加源码中的 `--covers <preset-covers 目录>` 可再检查 14 组人像。

```powershell
.\lab\python.exe .\tools\verify_delivery.py .\LumaIsle.exe --gui --strict
```

## 色表与许可

本版仍内置 64 套 LUT。单独使用富士与柯达的 55 个 .cube 文件时，可下载未变更的 [1.17.0 独立色表包](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.17.0/LumaIsle-1.17.0-Film-55-sRGB.zip)。[来源与许可](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.1/THIRD_PARTY.md) · [回归记录](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.1/docs/regression-1171.json) · [离线验收脚本](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.1/tools/verify_delivery.py)

Film simulations from GlassMeter by Glass Works (glass-works.ai). 五套来自 GlassMeter 的色表按 CC BY 4.0 提供并转为 16 位网格。部分风格采用 t3mujinpack 和 Spectral Film LUT，署名和变更说明随包提供。

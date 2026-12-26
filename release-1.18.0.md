# 光屿修图 · LumaIsle 1.18.0

[下载 Windows x64 便携版](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.18.0/LumaIsle-1.18.0-Windows-x64.zip)　·　[下载 SHA-256 校验文件](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.18.0/LumaIsle-1.18.0-Windows-x64.zip.sha256)

在右侧选择「历史」或按 Ctrl+H，直接跳到任意一步。把满意的调整记为命名版本，保存工程后，下一次打开仍能调出。 解压到新的可写目录，打开 `LumaIsle.exe`。请保留相邻的模型、运行库和工具文件夹。重要工程建议先备份，新功能的参数在旧版本中可能无法识别。

## 看清调整再决定

试修时，右侧显示候选与改动，主画布可以缩放、拖动分界线、按住查看调整前。切换首轮与回看时保留观察位置，放弃试修不会增加历史步骤。滤镜缩略图会按当前裁切和调色重新渲染，更换滤镜时替换已有 LUT。

## 每张照片都有自己的历史

- 每张照片在当前会话最多保留 50 步。连续拖动滑杆记为一步，点击历史条目可以前后跳转，撤销、重做和历史面板使用同一份记录。
- 回退后继续编辑会清除后续步骤。需要比较多种方案时，先给方案命名，再点「记下当前」。每张照片可留 12 个命名版本，随工程保存，也会随本机自动暂存恢复。
- 命名版本包含调色、局部编辑、裁切、RAW 参数、滤镜和人像定位。恢复会新增可撤销的一步，保留当前星级、标签、元数据和导出设置。只在恢复某版本时才需要该版本专用的外部素材。
- 「本次编辑」只留在当前会话。要带到其他电脑，请保存完整工程并带走素材。1.17 及更早版本另存时会丢失命名版本。

## 从命令行导出指定版本

```powershell
.\LumaIsle.exe process -i ".\原片.jpg" --project ".\工程.json" --edit-version "暖调" -o ".\暖调.png"
.\lab\python.exe .\tools\verify_versions.py .\LumaIsle.exe --gui
```

脚本在临时目录检查命名版本、当前编辑、缺失色表、未知版本和原文件完整性。

## 组件和许可

内置 64 套色表，无需另装色表包。Film simulations from GlassMeter by Glass Works (glass-works.ai). 其中五套源于 GlassMeter，按 CC BY 4.0 提供并转为 16 位网格。其他风格含 t3mujinpack 和 Spectral Film LUT 的作品。详见[来源、变更与许可](https://github.com/chenjiangzi/LumaIsle/blob/v1.18.0/THIRD_PARTY.md)。

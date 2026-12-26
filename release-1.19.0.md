# 光屿修图 · LumaIsle 1.19.0

[下载 Windows x64 便携版](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.19.0/LumaIsle-1.19.0-Windows-x64.zip)　·　[下载 SHA-256 校验文件](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.19.0/LumaIsle-1.19.0-Windows-x64.zip.sha256)

打开右侧「候选」，在本机比较六种根据当前照片测光的调色。选中一项可在主画布预览，单独调整强度。点击「记录偏好」后，光屿才会学习这次选择。 解压到新的可写目录，打开 `LumaIsle.exe`。请保留相邻的模型、运行库和工具文件夹。重要工程建议先备份，新功能的参数在旧版本中可能无法识别。

## 先试色，再决定

- 六张候选分别为自然平衡、明净通透、暖调胶片、沉静浓郁、青蓝冷调和柔和低反差。程序按中位亮度、明暗跨度、色度与接近黑白端点的像素比例进行试算。端点损失较多的候选会减弱力度或降低排序。
- 点击卡片后，主画布显示预览。可以拖动强度、按住查看当前工程。点「应用到照片」才写入，支持一步撤销。切换照片或改动原参数后，旧候选自动失效。再次应用会替换此前的智能调色。
- 点击「设置局部锁定」进入局部调色，勾选「锁定选区」。智能调色按选区及羽化权重保留原有效果。可叠加多个锁定选区，覆盖全图时会停止推荐。修图助手也不能直接改写被锁定的选区。该锁定独立于图层显示开关，手动编辑和其他全局操作仍然有效。

## 偏好留在本机

选择一张候选，指定它优于哪一张，再点击「记录偏好」。本机用成对选择更新共同权重和暗、中、亮三组场景权重，只保留权重与总次数。可以关闭个性排序、撤回最近一次记录或清空偏好。原有的人像盲选偏好仍可独立使用。工程保存最终调色参数，不携带个人偏好文件。

## 离线复核

```powershell
.\LumaIsle.exe looks -i ".\照片.jpg" --style auto --out-project ".\方案.json" -o ".\候选.png"
.\LumaIsle.exe looks -i ".\照片.jpg" --taste-file ".\偏好.json" --prefer warm --over cool
.\lab\python.exe .\tools\verify_looks.py .\LumaIsle.exe --gui
```

候选按缩小的实际渲染图计算，分数只用于同张照片内排序。皮肤、边缘和高光请放大复核。

## 组件和许可

内置 64 套色表，无需另装色表包。Film simulations from GlassMeter by Glass Works (glass-works.ai). 其中五套源于 GlassMeter，按 CC BY 4.0 提供并转为 16 位网格。其他风格含 t3mujinpack 和 Spectral Film LUT 的作品。详见[来源、变更与许可](https://github.com/chenjiangzi/LumaIsle/blob/v1.19.0/THIRD_PARTY.md)。

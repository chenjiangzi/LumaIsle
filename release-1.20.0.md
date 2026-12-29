# 光屿修图 · LumaIsle 1.20.0

[下载 Windows x64 便携版](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.20.0/LumaIsle-1.20.0-Windows-x64.zip)　·　[下载 SHA-256 校验文件](https://github.com/chenjiangzi/LumaIsle/releases/download/v1.20.0/LumaIsle-1.20.0-Windows-x64.zip.sha256)

从「任务」打开「组照交付」，或右键照片将它作为标准片。每组可以有不同的标准片。先复测并按原因检查异常片，最后只交付勾选项。 解压到新的可写目录，打开 `LumaIsle.exe`。请保留相邻的模型、运行库和工具文件夹。重要工程建议先备份，新功能的参数在旧版本中可能无法识别。

## 多组照片，一次复核

- 可以使用已选照片、全部可见照片、拾帧分组或相似场景分组。拖动组号调整归属，再为每组点选标准片。
- 可分别跟随标准片的滤镜、曲线及调色、白平衡、智能调色。每张照片独有的裁切、人物定位、修复笔触和局部图层都会保留。
- 逐张测光并试算曝光和肤色补偿，复测后只保留有改善的调整。「只看异常片」可按曝光、肤色、场景、尺寸与文件、局部调整分类。高光和暗部问题可点击放大检查。复测在最长边 800 像素的预览上进行，不能替代原尺寸对焦检查。
- 异常片默认不勾选，检查后可以单独放行。文件缺失或与已保存的原片校验值不一致时不能放行。可直接交付，也可将勾选的改动写回当前会话。整组撤销会检查这批照片是否又被改动，避免覆盖后续操作。

## 成片与核对

成片沿用导出设置，可加选最长边 2048 像素的网络版和 960 像素的小样。两种附加版本使用 sRGB JPEG，去除 EXIF。每次只写入新目录，原片与已有交付目录不变。下列文件供摄影师复核，包含原文件名与未交付原因，请检查后再分享。

- `index.html` 离线预览与文件链接。
- `manifest.json` 每张照片的状态、交付尺寸和校验值。
- `SHA256SUMS.txt` 已写入且核对通过的交付文件摘要。

## 可重复的命令行交付

把下列清单另存为 `组照.json`，原片路径相对清单文件，工程内的相对路径按工程所在目录解释。

```json
{
  "policy": {"inherit_wb": true, "min_long_edge": 1800, "web": true, "proof": true},
  "export": {"format": "jpg", "quality": 95, "keep_exif": false},
  "items": [
    {"project": "标准片.json", "group": 1, "standard": true},
    {"source": "第二张.jpg", "group": 1},
    {"source": "另一场景.jpg", "group": 2, "standard": true}
  ]
}
```

```powershell
.\LumaIsle.exe deliver --plan .\组照.json
.\LumaIsle.exe deliver --plan .\组照.json --output .\交付
.\lab\python.exe .\tools\verify_studio_batch.py .\LumaIsle.exe --gui
```

第一条只打印复核结果。交付时可用 `--approve 2,3` 放行已检查的异常片，编号从 1 开始。清单中 `exclude` 为真的照片不会交付。使用 `edit_version` 可以选择工程中的命名版本。

## 组件和许可

内置 64 套色表，无需另装色表包。Film simulations from GlassMeter by Glass Works (glass-works.ai). 其中五套源于 GlassMeter，按 CC BY 4.0 提供并转为 16 位网格。其他风格含 t3mujinpack 和 Spectral Film LUT 的作品。详见[来源、变更与许可](https://github.com/chenjiangzi/LumaIsle/blob/v1.20.0/THIRD_PARTY.md)。

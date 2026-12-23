# 风光修图、智能祛雾与经典 LUT

适用于光屿修图 1.16.0 的 Windows 便携版。

## 选哪一个入口

| 照片情况 | 建议操作 | 需要看哪里 |
| --- | --- | --- |
| 城市薄霾，远处高楼发灰 | 色彩 → 一键祛雾，先比较效果 | 楼顶、电线、天空交界有没有暗边 |
| 云海、晨雾或逆光山林 | 色彩 → 局部调色，选山体，展开「局部黑白场与细节」，轻推「智能祛雾」 | 云带是否保留，近处树影是否发黑 |
| 雪山、海边或白色建筑 | 色彩 → 智能祛雾，从 10–25 试起 | 雪面是否发灰，白墙有没有染色 |
| 旅行照片还要调整光比与色彩 | AI 修图 → 风光修图 → 自动 → 分析并试修 | 检查明暗统计和实际生成的分区，再应用 |
| 已经有满意的影调，只想试胶片色彩 | 右侧滤镜 → 选择分类或搜索胶片名 | 悬停比较，单击应用，在上方改强度 |

以上力度是操作建议。雾可以表现远近关系，特别是在低反差的山林里。涉及人物的风光照要看清脸部和肤色。风光模式不添加美颜或脸形调整，全局调色仍会影响人物。

## 实际处理过程

- **只祛雾**。手动滑杆 0–100，零值停用。按钮使用风光面板的试修力度作为上限，初始为 65。程序依据雾感估计一个实际滑杆值并回看亮暗变化，只写入 `light_defog`。如果当前数值已达到建议值，程序保留现有照片。手动拖动可减弱效果。原来的 `light_dehaze` 保留给旧工程。两种效果会叠加，建议先单独用其中一种。
- **分区祛雾**。同一组局部调色共享一份空气光和透射估计。算法只在蒙版内混合，边缘按蒙版透明度过渡。选区羽化、反选、画笔加减和蒙版组合可用于修正误选。局部工具参数叫 `defog`。
- **风光试修**。自动模式参考明暗分布、雾感、暖色与绿植占比以及可选的场景分割。手动可选自然风光、清透山水、林间青绿、金色日落、蓝调夜景、青橙电影、黑白地貌。黑白方向在低力度时保留部分颜色。开启智能分区会检查天空、水面、林木、草地、山体和建筑，按面积及亮度挑选最多三个局部调整，避开已有的同类选区。关闭分区或缺少场景模型时，仍可做全局调整。分区识别会受反射、薄雾、玻璃和夜色影响。
- **试算和确认**。程序在当前工程的渲染预览上检查高光、暗部、平均亮度和通道截断。如果变化过大，会降低力度重试。常规风光试修还会尝试仅平衡明暗的备选方案，并在预览标明。仍有风险时会保留原图。本机试修必须确认后才写回，可撤销。手动滑杆直接预览，单层限定模式不能运行全图试修。
- **使用范围**。本机风光、按钮祛雾和滤镜无需账号、订阅或网络。输入文字指令并点发送时会使用设置的模型服务。勾选发送预览时，预览和已选参考图也会发送。风光技能向模型提供可用工具与风格提示。

雾感指数是程序的相对估计，不能换算为气象能见度。算法参考[暗通道先验](https://people.csail.mit.edu/kaiming/cvpr09/index.html)与[导向滤波](https://people.csail.mit.edu/kaiming/eccv10/index.html)。在长边最多 1280 像素的图上估计空气光和引导系数，在实际工作尺寸上逐像素处理，限制暗边增益和近白区域的变化。压缩伪影、噪点和色偏仍可能被放大。完全被雾遮住或已过曝的区域无法从单张照片恢复真实纹理。

## 26 套内置色表

| 分类 | 色表 |
| --- | --- |
| 反转片 · 7 | Velvia 50、Provia 100F、Astia 100F、Kodachrome 64、Ektachrome 100VS、Fortia SP 50、Sensia 100 |
| 负片 · 9 | Portra 160、Portra 400、Gold 200、Ektar 100、Superia 400、Pro 400H、Vista 200、Ultramax 400、ColorPlus 200 |
| 黑白 · 4 | Tri-X 400、HP5 Plus 400、Acros 100、Delta 3200 |
| 创意 · 6 | 青橙电影、柔和光比、压光、琥珀青影、雨夜冷光、暖色留彩 |

分别来自 [t3mujinpack](https://github.com/t3mujin/t3mujinpack/tree/0b421f3e25209ed78253d1724a29cc6255c5e7fe/haldcluts)、[OpenLUTs](https://github.com/darkyboys/openluts/tree/b30533c4d292a66e0733b69981bde709cc3fda68) 和 [GTG Color Grading](https://github.com/darkyboys/gtg-color-grading/tree/62fe12d95099b6ce4b0e495e80a13b3f85e23017)。胶片名称表示开源作者模拟的风格。先把 RAW 或 Log 素材显影至正常的照片色彩，再套用风格。硬件相机配置、Log 解码和打印 ICC 各有独立用途。

搜索支持名称、ID、分类与适用题材。使用内置色表时，工程记录固定 ID 和实际强度。原片和其他调整保留，点击「原图（无滤镜）」只移除滤镜。内置色表导出为完整强度的三维 `.cube`，导出的表不包含滑杆混合量。导入自己的外部 LUT 时，工程重开仍需要对应文件。命令行裸 ID 优先匹配内置表，扩展包同名时可写 `包ID/滤镜ID`。

## 命令行与工具记录

```powershell
.\LumaIsle.exe ai -i view.jpg --dehaze 65 --out-project haze.json --trace actions.json -o haze.png
.\LumaIsle.exe ai -i view.jpg --landscape-style auto --landscape-amount 65 -o trial.jpg
.\LumaIsle.exe ai -i view.jpg --landscape-style clear --no-scene-masks -o clear.png
.\LumaIsle.exe process -i view.jpg --set light_defog=35 -o manual.png
.\LumaIsle.exe luts --json
.\LumaIsle.exe process -i view.jpg --lut velvia-50 --set cube_intensity=45 -o slide.jpg
.\LumaIsle.exe luts --export velvia-50 -o velvia.cube
.\LumaIsle.exe ai -i view.jpg --replay actions.json -o replay.png
```

`--landscape-style` 接受 `auto`、`natural`、`clear`、`forest`、`golden`、`blue-hour`、`teal-orange`、`mono`。`--dehaze` 和 `--landscape-amount` 接受 1–100。工具记录回放采用写入的数值。想重新测光时，重新运行风光试修。单独套用 LUT 可以只传内置 ID 和强度。以下示例适合画面内有山体的照片。

```json
[
  {"name":"adjust_photo","arguments":{"use_lut":"provia-100f","lut_strength":35}},
  {"name":"grade_region","arguments":{"shape":"mountain","params":{"defog":28,"edge_feather":6}}}
]
```

## 复核方法

[1.16 回归记录](regression-116.json)包含实际构建的 SHA-256、样片来源、数值与已知退步。以下命令使用 Python 3.11 或更新版本以及 Pillow。配对评估另需 NumPy 和 OpenCV，测试集由使用者从 [O-HAZE 项目页](https://data.vision.ee.ethz.ch/cvl/ntire18/o-haze/)自行获取。

```powershell
python tools/verify_landscape.py .\LumaIsle.exe
python tools/verify_dehaze.py .\LumaIsle.exe .\O-HAZE.zip
```

配对评估将长边限制在 960 像素，记录每组 RGB 平均绝对误差、RGB PSNR 和亮度 SSIM。首 12 对用于调整算法，余下 33 对单列复核。O-HAZE 是室外实景的人工造雾对照，不能代表每一种天气。实拍风光另测原尺寸导出、工程重开和工具记录回放。没有用测试照片训练模型。

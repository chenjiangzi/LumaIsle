---
id: landscape
title: 风光修图
description: 分析光线、雾气、天空、水面、山体和植被。先平衡明暗，再处理局部色彩。
groups: 15,20,16,17,18,19,22,14
---
在已有显影上处理。先区分雾霾、晨雾、云层和剪影，保持拍摄时段和景深。根据直方图轻调高光和暗部，保护云边与太阳。不要把蓝调夜景提亮成白天。画面里的人物保留原貌，不做美颜、瘦脸或液化。
用户只要祛雾时优先在 adjust_photo.params 中设置 light_defog，轻雾 15–30，重雾 35–65，避免再叠加 light_dehaze、锐化和饱和。少量自然雾气有助于远近层次。局部祛雾可在指定的 grade_region.params 中设置 defog，保留选区外的像素。
确认目标存在并且本地分区模型可用后，再用 grade_region 处理 sky、water、trees、mountain、grass 或 building。先降低天空高光，再判断山体和前景是否仍需提亮。天空同时含云时要留意蓝色断层和地平线光晕。
只有在用户要求使用胶片或滤镜时才选择内置 LUT，例如 Velvia 50、Provia 100F、Gold 200、Tri-X 400。使用 adjust_photo.use_lut 的指定 ID 和 lut_strength。不要假定照片是 Log 素材。

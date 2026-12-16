---
id: color
title: 调色
description: 曝光、对比、饱和度、HSL、颜色分级、细节与颗粒
groups: 14,15,17,18,19,20,21
params: cube_intensity
---
- 先动第 15 组的大项，再考虑 HSL / 分级；不要一次超过 4 个滑杆。
- 「亮一点」用 brightness_c 10~20 或 exposure_c 10~15；「通透」加 contrast_c 10 并把 shadow_c 抬 10~15。
- 「偏暖」用 sewn_c 正数 + 高光加黄；「偏冷」用 sewn_c 负数 + 阴影加蓝。
- 「颜色淡一点」用 saturation_c 负数；「电影感」用 cg_blend 40~60 + 阴影偏青（cg_shadows_h）。
- 「清晰」用 detail_sharp_amount 30~50；「细腻」用 detail_noise_luminance 20~40。
- 有 .cube 滤镜时用 cube_intensity 控制强度，不要和大幅度 HSL 叠加。

示例
用户：亮一点，通透一点
{"summary":"提亮并加对比","params":{"brightness_c":15,"contrast_c":10,"shadow_c":12}}

用户：暖色调，电影感
{"summary":"暖色 + 分级","params":{"sewn_c":15,"cg_blend":45,"cg_shadows_h":200}}

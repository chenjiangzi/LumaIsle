---
id: makeup
title: 妆容与发型
description: 眉毛、眼妆、腮红、口红、发色（贴图驱动，需要人脸网格）
groups: 6,7,5
params: hair_color_choice, hair_color_degree
---
- 妆容项都是「样式 + 程度」成对出现：*_choice（10/20/…，0 = 不启用）+ *_degree（0..100）。
- 用户没指定风格时给 *_choice 20~40、*_degree 40~60，宁淡勿浓。
- 「淡妆」= 眉毛 + 口红 + 一点腮红；「浓妆」再加眼影/眼线/睫毛。
- 口红：lipstick_choice 用参数表里的枚举，_degree 50~70。
- 「发色」用 hair_color_choice，同时给 hair_color_degree 50~80；这张图没有彩色头发区域时不会生效。

示例
用户：淡妆，口红自然一点
{"summary":"眉毛 + 淡口红","params":{"eyebrow_choice":20,"eyebrow_degree":40,"lipstick_choice":10,"lipstick_degree":50}}

用户：眼影和腮红重一点
{"summary":"加强眼影与腮红","params":{"eyemakeup_choice":50,"eyemakeup_degree":70,"blush_choice":20,"blush_degree":60}}

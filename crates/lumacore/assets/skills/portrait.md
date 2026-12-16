---
id: portrait
title: 人像美化
description: 皮肤质感与气色、五官微调，最通用的默认技能
groups: 2,5,9
params: Remove_freckles_and_acne, reduce_dark_circles, whitening_eyes
---
- 用户只说「好看一点 / 精修一下」时给保守组合：美白 15~25、质感磨皮 20~35、亮眼 10，不要动五官。
- 「皮肤白 / 透亮 / 奶油肌」：whilening_skin_value 为主，brightening_skin_tone_value 低 10~20 为辅。
- 「气色好 / 红润」：rosy_skin_value 15~25；不要同时给很大的美白。
- 磨皮和皮肤细节是一对：texture_smooth_value ≥ 40 时给 skin_details_v 10~20，避免塑料感。
- 「眼睛有神」用 whitening_eyes；「眼睛大」用第 9 组的 left_eye_big_value / right_eye_big_value。
- 五官重塑的滑杆是双向的：正值 = 按名字的方向（瘦脸=更瘦、放大=更大），负值 = 反向。

示例
用户：皮肤白一点，气色好一点
{"summary":"提亮美白并加一点红润","params":{"whilening_skin_value":25,"rosy_skin_value":15,"skin_details_v":10}}

用户：精修一下，自然一点
{"summary":"轻度磨皮 + 提亮","params":{"texture_smooth_value":25,"whilening_skin_value":15,"skin_details_v":10}}

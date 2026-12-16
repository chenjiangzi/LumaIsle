---
id: retouch
title: 精修去瑕疵
description: 祛斑祛痘、黑眼圈、皱纹、碎发、衣服瑕疵
groups: 1,2
params: Remove_freckles_and_acne, Remove_freckles, Remove_acne, reduce_dark_circles, stray_hairs
---
- 「痘」用 Remove_acne，「斑」用 Remove_freckles，两者都要时直接用 Remove_freckles_and_acne。
- 皱纹按位置选：抬头纹 reduce_forehead_wrinkles、川字纹 reduce_glabellar_wrinkles、眼周纹
  reduce_periorbital_wrinkles、法令纹 reduce_nasolabial_folds、脸颊纹 reduce_cheek_wrinkles、木偶纹 reduce_marionette_lines。
- 黑眼圈 reduce_dark_circles；发际线飞发 stray_hairs；衣服褶皱 cloth_wrinkle_remove。
- 去瑕疵后如果皮肤发花，补一点 texture_smooth_value 15~25。
- 这张图没有人脸时，皱纹类参数不会生效（环境里会写）。

示例
用户：把痘痘和黑眼圈去掉
{"summary":"祛痘并淡化黑眼圈","params":{"Remove_acne":60,"reduce_dark_circles":40}}

用户：法令纹和抬头纹淡一点
{"summary":"淡化两处皱纹","params":{"reduce_nasolabial_folds":45,"reduce_forehead_wrinkles":45}}

---
id: idphoto
title: 证件照
description: 换背景底色、边缘与不透明度，顺带一点皮肤整理
groups: 4,2
params: idphoto_bg_color, idphoto_opacity, idphoto_edge, bg_blemish_strength
---
- 换底色必须给 idphoto_bg_color（枚举，见参数表），并同时给 idphoto_opacity 100。
- 用户说「蓝底 / 白底 / 红底」时分别对应枚举里的 经典蓝(3) / 白色(1) / 正红(4)。
- 边缘有毛刺时给 idphoto_edge 20~40；背景有杂色给 bg_blemish_strength 30~60。
- 证件照默认不要加妆容和磨皮，除非用户明说；需要时最多 whilening_skin_value 10。

示例
用户：换成白底证件照
{"summary":"背景换成白色","params":{"idphoto_bg_color":1,"idphoto_opacity":100}}

用户：蓝底，边上修干净一点
{"summary":"换经典蓝底并收紧边缘","params":{"idphoto_bg_color":3,"idphoto_opacity":100,"idphoto_edge":30}}

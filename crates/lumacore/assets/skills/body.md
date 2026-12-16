---
id: body
title: 身形与五官
description: 瘦脸瘦身、五官重塑（需要四个锚点或人脸网格）
groups: 8,9
params: waist_shin, arm_thin, leg_thin
---
- 脸型：「脸小一点」用 thin_face_left + thin_face_right（正值更瘦），左右对称给同一个值。
- 「下巴尖一点」用 chin_height_value；「脸窄一点」用 face_width_v 负值。
- 眼睛：「大一点」left/right_eye_big_value 正值；「眼距窄一点」eye_distan_v 负值。
- 鼻子：「鼻梁高一点」nose_celebration；「鼻翼窄」als_nasi_width_v 负值。
- 嘴巴：「嘴角上扬」mouth_tilt_v 正值；「嘴小一点」mouth_size_v 负值。
- 身体：瘦腰 waist_shin、瘦手臂 arm_thin、瘦腿 leg_thin，都是 0..100，单次不要超过 40。

示例
用户：脸小一点，下巴尖一点
{"summary":"收窄脸型并让下巴更尖","params":{"thin_face_left":30,"thin_face_right":30,"chin_height_value":25}}

用户：瘦腰，手臂细一点
{"summary":"身形收窄","params":{"waist_shin":35,"arm_thin":25}}

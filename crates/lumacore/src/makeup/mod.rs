//! 妆容与染发（第 6、7 组）。
//!
//! 原版这两组在 native 里本地执行（贴图资源在 `resources/image/`），**不依赖远程**：
//! - 口红：`sub_18008f5b0` 用 `switch(choice)` 选色，再把「唇部 mask」区域按
//!   `out = (1-w)·原图 + w·染后`、`w = min(mask,1)` 合成；
//! - 染发：`sub_1800a9e40` 用 `switch(choice)` 选一对「色调/饱和」偏移，再同样按 mask 合成。
//!
//! 这里复刻两件事：配色表和混合方式。区域掩膜由本仓库自己算
//! （原版用 MediaPipe 的 `mp_lips_mask` / `mp_hair_mask`，我们没有）。
//!
//! 代码按职责拆成三个子模块，公开 API 与拆分前完全一致。

mod masks;
mod hair;
mod blend;

// 这些原本是 pub(crate)，外部模块经 crate::makeup 路径引用，拆分后保持同样可达。
pub(crate) use masks::polygon_mask;
pub(crate) use masks::iris_tint_mask;
pub(crate) use blend::apply_undereye_style;
pub use blend::UNDEREYE_COLOURS;

pub use masks::{BROW_LEFT, BROW_RIGHT, EYE_LEFT, EYE_RIGHT, FACE_OVAL, LIPS_INNER, LIPS_OUTER, blush_mask_from, brows_mask_from, brows_mask_soft_from, eyelash_mask_from, eyeliner_mask_from, eyes_mask_from, eyeshadow_mask_from, hair_mask, hair_mask_from, iris_mask_from, lips_mask, lips_mask_from, undereye_mask_from};
pub use hair::{HAIR_LAB_OFFSETS, apply_hair_colour};
pub use blend::{BLUSH_COLOURS, BROW_COLOURS, EYELASH_COLOURS, EYELINER_COLOURS, EYESHADOW_COLOURS, IRIS_COLOURS, LIPSTICK_COLOURS, apply_blush, apply_blush_patch, apply_brow, apply_eye_patch, apply_eyelash, apply_eyeliner, apply_eyeshadow, apply_iris, apply_lipstick, apply_undereye, find_texture, has_textures, overlay_patch, overlay_patch_in_place, pick_patch, texture_dir, user_texture_dir};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::ImageF;

    #[test]
    fn missing_texture_styles_have_distinct_local_fallbacks() {
        let img=ImageF::from_u8(2,1,&[108,91,76,152,106,74]);
        type Style=fn(&ImageF,&[f32],f32,f32)->Option<ImageF>;
        for style in [apply_iris as Style,apply_brow,apply_eyelash,apply_undereye_style,apply_blush] {
            let mut seen=std::collections::HashSet::new();
            for n in 1..=11 {
                let choice=10.*n as f32;
                let result=style(&img,&[1.,0.],choice,90.).unwrap();
                assert_eq!(result.get(1),img.get(1));
                assert_ne!(result.get(0),img.get(0));
                assert!(seen.insert(result.to_u8()),"duplicate style {choice}");
                assert!(style(&img,&[1.,0.],choice,0.).is_none());
            }
        }
    }

    #[test]
    fn cosmetic_lenses_and_lower_lid_highlights_stay_separate() {
        let mut lm=vec![[0.,0.];478];
        lm[10]=[0.5,0.1];
        lm[152]=[0.5,0.9];
        for (j,&id) in EYE_LEFT.iter().enumerate() {
            let t=j as f32*std::f32::consts::TAU/16.;
            lm[id]=[0.5-0.24*t.cos(),0.5+0.10*t.sin()];
        }
        lm[468]=[0.5,0.5];
        lm[469..473].copy_from_slice(&[[0.58,0.5],[0.5,0.42],[0.42,0.5],[0.5,0.58]]);
        let iris=iris_tint_mask(&lm,100,100);
        assert_eq!(iris[5050],0.);
        assert!(iris[5055]>0.9);
        assert_eq!(iris[5065],0.);
        let under=undereye_mask_from(&lm,100,100);
        assert!(under[6650]>0.5);
        assert_eq!(under[5050],0.);
        assert_eq!(under[4050],0.);
        assert!(eyelash_mask_from(&lm,100,100)[4050]>0.);
    }
}

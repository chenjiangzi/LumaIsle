//! One person's hand-painted occlusion protection. Strokes are relative to
//! the exact head view shown by the editor, not to the preview resolution.
use crate::image::ImageF;
use crate::local::{paint_rows, BrushStroke};

#[derive(Clone, Copy)]
pub struct View {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
}
impl View {
    pub fn for_frame(w: usize, h: usize, [x, y, bw, bh]: [f32; 4]) -> Option<Self> {
        if w == 0 || h == 0 || bw <= 0. || bh <= 0. || ![x, y, bw, bh].iter().all(|v| v.is_finite())
        {
            return None;
        }
        let left = ((x - 0.16 * bw) * w as f32).floor().max(0.) as usize;
        let top = ((y - 0.21 * bh) * h as f32).floor().max(0.) as usize;
        let right = (((x + 1.16 * bw) * w as f32).ceil() as usize).min(w);
        let bottom = (((y + 1.18 * bh) * h as f32).ceil() as usize).min(h);
        if left >= right || top >= bottom {
            return None;
        }
        Some(Self {
            left,
            top,
            width: right - left,
            height: bottom - top,
        })
    }

    pub fn patch(self, image: &ImageF) -> ImageF {
        image.crop(self.left, self.top, self.width, self.height)
    }
}

pub struct Mask {
    view: View,
    rows: Vec<Vec<[u8; 2]>>,
    width: usize,
    height: usize,
}
impl Mask {
    pub fn new(view: View, strokes: &[BrushStroke]) -> Self {
        let scale = (1024. / view.width.max(view.height) as f32).min(1.);
        let width = ((view.width as f32 * scale).round() as usize).max(1);
        let height = ((view.height as f32 * scale).round() as usize).max(1);
        Self {
            view,
            rows: paint_rows(strokes, width, height),
            width,
            height,
        }
    }
    pub fn amount(&self, x: usize, y: usize) -> f32 {
        let Some(i) = x.checked_sub(self.view.left) else {
            return 0.;
        };
        let Some(j) = y.checked_sub(self.view.top) else {
            return 0.;
        };
        if i >= self.view.width || j >= self.view.height {
            return 0.;
        }
        let u = ((i as f32 + 0.5) * self.width as f32 / self.view.width as f32 - 0.5).max(0.);
        let v = ((j as f32 + 0.5) * self.height as f32 / self.view.height as f32 - 0.5).max(0.);
        let column = (u as usize).min(self.width - 1);
        let row = (v as usize).min(self.height - 1);
        let mix = |j: usize| {
            let r = &self.rows[j];
            if r.is_empty() {
                return 0.;
            }
            let a = r[column][0] as f32;
            let b = r[(column + 1).min(self.width - 1)][0] as f32;
            a + (b - a) * u.fract()
        };
        let a = mix(row);
        (a + (mix((row + 1).min(self.height - 1)) - a) * v.fract()) / 255.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drawn_occlusion_follows_the_head_and_eraser_at_three_scales() {
        let add = BrushStroke {
            points: vec![[24., 50.], [80., 50.]],
            radius: 9.,
            feather: 25.,
            erase: false,
        };
        let erase = BrushStroke {
            points: vec![[50., 50.]],
            radius: 5.,
            feather: 10.,
            erase: true,
        };
        for (w, h) in [(320, 240), (1024, 1536), (5800, 4200)] {
            let view = View::for_frame(w, h, [0.24, 0.13, 0.43, 0.5]).unwrap();
            let mask = Mask::new(view, &[add.clone(), erase.clone()]);
            let y = view.top + view.height / 2;
            assert!(mask.amount(view.left + view.width / 3, y) > 0.96);
            assert_eq!(mask.amount(view.left + view.width / 2, y), 0.);
            assert_eq!(mask.amount(view.left + view.width / 3, view.top + 3), 0.);
            assert_eq!(mask.amount(0, 0), 0.);
        }
    }
}

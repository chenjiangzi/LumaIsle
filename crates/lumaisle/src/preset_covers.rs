//! Built-in 100% original editorial portrait cover thumbnails for the 14 portrait presets.
//!
//! Embedded at compile time (~117 KB total) so「人像预设」always displays rich studio portrait
//! covers in the three-column gallery even before any photo is imported.

use std::collections::HashMap;

use eframe::egui::{self, TextureHandle};

use crate::preview::PreviewFrame;

const EMBEDDED_COVERS: &[(&str, &[u8])] = &[
    ("1-preset", include_bytes!("../assets/preset-covers/1-preset.jpg")),
    ("2-preset", include_bytes!("../assets/preset-covers/2-preset.jpg")),
    ("3-preset", include_bytes!("../assets/preset-covers/3-preset.jpg")),
    ("4-preset", include_bytes!("../assets/preset-covers/4-preset.jpg")),
    ("5-preset", include_bytes!("../assets/preset-covers/5-preset.jpg")),
    ("6-preset", include_bytes!("../assets/preset-covers/6-preset.jpg")),
    ("7-preset", include_bytes!("../assets/preset-covers/7-preset.jpg")),
    ("8-preset", include_bytes!("../assets/preset-covers/8-preset.jpg")),
    ("9-preset", include_bytes!("../assets/preset-covers/9-preset.jpg")),
    ("10-preset", include_bytes!("../assets/preset-covers/10-preset.jpg")),
    ("11-preset", include_bytes!("../assets/preset-covers/11-preset.jpg")),
    ("12-preset", include_bytes!("../assets/preset-covers/12-preset.jpg")),
    ("13-preset", include_bytes!("../assets/preset-covers/13-preset.jpg")),
    ("14-preset", include_bytes!("../assets/preset-covers/14-preset.jpg")),
];

/// Lazy GPU texture cache for the 14 built-in editorial portrait preset covers.
#[derive(Default)]
pub struct PresetCoverCache {
    textures: HashMap<&'static str, TextureHandle>,
    loaded: bool,
}

impl PresetCoverCache {
    pub fn ensure_loaded(&mut self, ctx: &egui::Context) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        for &(id, bytes) in EMBEDDED_COVERS {
            if let Ok(src) = lumacore::io::decode(bytes) {
                let frame = PreviewFrame::from_image_f(&src.img);
                let tex = ctx.load_texture(
                    format!("preset-cover-{id}"),
                    frame.into_color_image(),
                    egui::TextureOptions::LINEAR,
                );
                self.textures.insert(id, tex);
            }
        }
    }

    pub fn get(&self, preset_id: &str) -> Option<&TextureHandle> {
        self.textures.get(preset_id)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.textures.len()
    }

    #[cfg(test)]
    pub fn is_loaded(&self) -> bool {
        self.loaded && self.textures.len() == EMBEDDED_COVERS.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_14_embedded_editorial_preset_covers_decode_cleanly() {
        let ctx = egui::Context::default();
        let mut cache = PresetCoverCache::default();
        cache.ensure_loaded(&ctx);
        assert_eq!(cache.len(), 14, "all 14 embedded portrait preset covers must decode");
        for i in 1..=14 {
            let key = format!("{i}-preset");
            let tex = cache.get(&key).expect("cover texture present");
            assert_eq!(tex.size(), [192, 192]);
        }
    }
}

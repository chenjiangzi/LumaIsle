//! Built-in portrait cover thumbnails for the legacy and study preset galleries.
//!
//! Embedded at compile time so「人像预设」displays distinct examples before a photo is imported.
//! Study thumbnails are low-resolution public episode covers with source metadata in docs.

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

const STUDY_COVERS: &[(&str, &[u8])] = &[
    ("study-01", include_bytes!("../assets/preset-covers/29-study.jpg")),
    ("study-02", include_bytes!("../assets/preset-covers/30-study.jpg")),
    ("study-03", include_bytes!("../assets/preset-covers/31-study.jpg")),
    ("study-04", include_bytes!("../assets/preset-covers/32-study.jpg")),
    ("study-05", include_bytes!("../assets/preset-covers/33-study.jpg")),
    ("study-06", include_bytes!("../assets/preset-covers/34-study.jpg")),
    ("study-07", include_bytes!("../assets/preset-covers/35-study.jpg")),
    ("study-08", include_bytes!("../assets/preset-covers/36-study.jpg")),
    ("study-09", include_bytes!("../assets/preset-covers/37-study.jpg")),
    ("study-10", include_bytes!("../assets/preset-covers/38-study.jpg")),
    ("study-11", include_bytes!("../assets/preset-covers/39-study.jpg")),
    ("study-12", include_bytes!("../assets/preset-covers/40-study.jpg")),
    ("study-13", include_bytes!("../assets/preset-covers/41-study.jpg")),
    ("study-14", include_bytes!("../assets/preset-covers/42-study.jpg")),
    ("study-15", include_bytes!("../assets/preset-covers/43-study.jpg")),
    ("study-16", include_bytes!("../assets/preset-covers/44-study.jpg")),
    ("study-17", include_bytes!("../assets/preset-covers/45-study.jpg")),
    ("study-18", include_bytes!("../assets/preset-covers/46-study.jpg")),
    ("study-19", include_bytes!("../assets/preset-covers/47-study.jpg")),
    ("study-20", include_bytes!("../assets/preset-covers/48-study.jpg")),
    ("study-21", include_bytes!("../assets/preset-covers/49-study.jpg")),
    ("study-22", include_bytes!("../assets/preset-covers/50-study.jpg")),
    ("study-23", include_bytes!("../assets/preset-covers/51-study.jpg")),
    ("study-24", include_bytes!("../assets/preset-covers/52-study.jpg")),
    ("study-25", include_bytes!("../assets/preset-covers/53-study.jpg")),
    ("study-26", include_bytes!("../assets/preset-covers/54-study.jpg")),
    ("study-27", include_bytes!("../assets/preset-covers/55-study.jpg")),
];

/// Lazy GPU texture cache for the legacy and study portrait preset covers.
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
        for &(id, bytes) in EMBEDDED_COVERS.iter().chain(STUDY_COVERS.iter()) {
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
        self.loaded && self.textures.len() == EMBEDDED_COVERS.len() + STUDY_COVERS.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_embedded_preset_covers_decode_cleanly() {
        let ctx = egui::Context::default();
        let mut cache = PresetCoverCache::default();
        cache.ensure_loaded(&ctx);
        assert_eq!(cache.len(), EMBEDDED_COVERS.len() + STUDY_COVERS.len(), "all embedded portrait preset covers must decode");
        for i in 1..=14 {
            let key = format!("{i}-preset");
            let tex = cache.get(&key).expect("legacy cover texture present");
            assert_eq!(tex.size(), [192, 192]);
        }
        for i in 1..=27 {
            let key = format!("study-{i:02}");
            let tex = cache.get(&key).expect("study cover texture present");
            assert_eq!(tex.size(), [192, 192]);
        }
    }
}


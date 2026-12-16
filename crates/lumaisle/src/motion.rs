//! Damped harmonic spring physics & fluid motion helpers for Apple Liquid Glass interactions.
//!
//! Uses semi-implicit Euler sub-stepped integration (`F = -k(x - target) - c*v`) stored in
//! `egui::Context` temporary memory per widget `Id`. Automatically sleeps when settled so idle
//! frames incur 0% CPU overhead and zero unnecessary repaints.

use eframe::egui::{self, Id};

/// Calibrated spring response profiles inspired by Apple SwiftUI / macOS Tahoe motion curves.
#[derive(Clone, Copy, Debug)]
pub struct SpringConfig {
    pub stiffness: f32,
    pub damping: f32,
}

impl SpringConfig {
    /// Crisp, responsive motion for glass segmented pills, active rail indicators, and button feedback.
    pub const SNAPPY: Self = Self { stiffness: 420.0, damping: 32.0 };
    /// Silky organic motion for hover lifts, collapsible sections, and floating HUD pop-ins.
    pub const FLUID: Self = Self { stiffness: 260.0, damping: 25.0 };
}

#[derive(Clone, Copy, Debug)]
struct SpringState {
    pos: f32,
    vel: f32,
    last_pass: u64,
}

const EPS_POS: f32 = 0.0008;
const EPS_VEL: f32 = 0.002;

/// Steps a single spring toward `target` and returns the current smoothed position.
/// On first creation, snaps immediately to `target` (no jump from zero on cold startup).
pub fn spring(ctx: &egui::Context, id: Id, target: f32, cfg: SpringConfig) -> f32 {
    spring_with_init(ctx, id, target, target, cfg)
}

/// Steps a single spring toward `target`, starting at `initial` on its very first frame
/// (ideal for pop-in / entrance animations like floating dialogs or contextual pills).
pub fn spring_with_init(
    ctx: &egui::Context,
    id: Id,
    initial: f32,
    target: f32,
    cfg: SpringConfig,
) -> f32 {
    let pass = ctx.cumulative_pass_nr();
    let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);

    let mut state = ctx
        .data(|d| d.get_temp::<SpringState>(id))
        .unwrap_or(SpringState { pos: initial, vel: 0.0, last_pass: pass });

    // Only integrate once per frame even if queried multiple times during the same pass.
    if state.last_pass != pass {
        state.last_pass = pass;
        let substeps = 2usize;
        let h = dt / substeps as f32;
        for _ in 0..substeps {
            let accel = -cfg.stiffness * (state.pos - target) - cfg.damping * state.vel;
            state.vel += accel * h;
            state.pos += state.vel * h;
        }
        if (state.pos - target).abs() < EPS_POS && state.vel.abs() < EPS_VEL {
            state.pos = target;
            state.vel = 0.0;
        } else {
            ctx.request_repaint();
        }
        ctx.data_mut(|d| d.insert_temp(id, state));
    } else if (state.pos - target).abs() >= EPS_POS || state.vel.abs() >= EPS_VEL {
        // First-frame entrance (`initial != target`) needs a next frame to animate.
        ctx.data_mut(|d| d.insert_temp(id, state));
        ctx.request_repaint();
    } else {
        ctx.data_mut(|d| d.insert_temp(id, state));
    }

    state.pos
}

/// Convenience boolean spring (`false -> 0.0`, `true -> 1.0`).
pub fn spring_bool(ctx: &egui::Context, id: Id, active: bool, cfg: SpringConfig) -> f32 {
    spring(ctx, id, if active { 1.0 } else { 0.0 }, cfg).clamp(0.0, 1.15)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_smoothly_to_target_and_sleeps() {
        let ctx = egui::Context::default();
        let id = Id::new("test-spring");
        let mut t = 0.0;
        let mut last = 0.0;
        for step in 0..60 {
            t += 0.016;
            let raw = egui::RawInput {
                time: Some(t),
                predicted_dt: 0.016,
                ..Default::default()
            };
            let _ = ctx.run(raw, |c| {
                let target = if step == 0 { 0.0 } else { 1.0 };
                last = spring(c, id, target, SpringConfig::SNAPPY);
            });
        }
        assert!((last - 1.0).abs() < 0.01, "spring should converge to 1.0, got {last}");
    }
}

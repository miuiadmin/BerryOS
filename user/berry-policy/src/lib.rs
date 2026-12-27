//! Runtime tier projection helpers for GUI consumers.
//!
//! The kernel's `TierReceipt` is the only input accepted here. This crate
//! deliberately has no `HardwareCaps` entry point: GUI services consume the
//! already projected receipt and never reconstruct policy from raw caps.

#![no_std]
#![forbid(unsafe_code)]

use berry_sys::{berry_tier_receipt, Handle, TierReceipt};
pub use berry_tierface::GfxBackend;
use berry_tierface::{
    spring_allowed, AnimStyle, BlurMode, EffectsPolicy, EffectsTier, GpuTier,
    EFFECTS_FLAG_NO_BLUR,
};

/// A receipt plus the animation/effects projection consumed by GUI services.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierProjection {
    /// The immutable kernel projection used as the source of truth.
    pub receipt: TierReceipt,
    /// Effects policy reconstructed from receipt fields only.
    pub effects: EffectsPolicy,
    /// Pressure-projected refresh ceiling copied from the receipt (0 = no cap).
    pub max_refresh_hz: u16,
    /// Pressure-projected target render FPS copied from the receipt (0 = no cap).
    pub target_fps_cap: u16,
    /// Strict background freeze bit copied from the receipt.
    pub freeze_bg_strict: bool,
    /// Aggressive deep-idle bit copied from the receipt.
    pub sched_deep_idle: bool,
}

impl TierProjection {
    /// Decode a receipt without consulting raw capabilities.
    pub const fn from_receipt(receipt: TierReceipt) -> Self {
        Self {
            effects: effects_from_receipt(&receipt),
            max_refresh_hz: receipt.max_refresh_hz,
            target_fps_cap: receipt.target_fps_cap,
            freeze_bg_strict: receipt.freeze_bg_strict != 0,
            sched_deep_idle: receipt.sched_deep_idle != 0,
            receipt,
        }
    }

    /// GUI is permitted only when the projected screen tier is non-headless.
    pub const fn gui_enabled(&self) -> bool {
        self.receipt.screen_tier >= 1
            && self.receipt.screen_tier <= 4
            && self.receipt.gpu_tier >= 1
            && self.receipt.gpu_tier <= 4
    }

    /// Both current scanouts use CPU pixels. Intersect the receipt with the
    /// installed renderer without changing the kernel snapshot or its caps.
    pub const fn for_gfx(mut self) -> Option<(GfxBackend, Self)> {
        if !self.gui_enabled() {
            return None;
        }
        let backend = GfxBackend::Raster2d;
        if self.receipt.gpu_tier > backend.gpu_tier() as u8 {
            self.effects = effects_from_receipt(&TierReceipt {
                gpu_tier: backend.gpu_tier() as u8,
                ..self.receipt
            });
        }
        Some((backend, self))
    }
}

/// Read the current same-generation TierReceipt through the caller's process
/// handle. A missing handle or failed read is a fail-closed `None`.
pub fn read_tier_projection(auth: Handle) -> Option<TierProjection> {
    if auth == 0 {
        return None;
    }
    let mut receipt = TierReceipt::zeroed();
    if berry_tier_receipt(auth, &mut receipt) != 0 {
        return None;
    }
    Some(TierProjection::from_receipt(receipt))
}

/// Apply the receipt refresh ceiling to a panel's boot-selected rate.
/// A zero receipt cap preserves the panel-selected rate.
pub const fn clamp_refresh_hz(panel_hz: u16, max_refresh_hz: u16) -> u16 {
    if max_refresh_hz == 0 || panel_hz == 0 {
        panel_hz
    } else if max_refresh_hz < panel_hz {
        max_refresh_hz
    } else {
        panel_hz
    }
}

/// Map the projected effects tier and receipt caps to the animation policy.
///
/// This is intentionally a receipt-only function. It preserves the spec
/// thresholds (`E0/E1` instant, `E2` 150 ms, `E3/E4` 380 ms), clamps malformed
/// or headless receipts to E0, and never promotes a pressure-downshifted tier.
pub const fn effects_from_receipt(receipt: &TierReceipt) -> EffectsPolicy {
    let tier = if receipt.screen_tier == 0 || receipt.gpu_tier == 0 {
        EffectsTier::E0None
    } else {
        let requested = effects_tier_from_u8(receipt.effects_tier);
        min_effects(requested, min_effects(gpu_effects_cap(receipt.gpu_tier), screen_effects_cap(receipt.screen_tier)))
    };
    let anim = anim_style(tier);
    let blur = blur_mode(tier);
    let gpu = gpu_tier_from_u8(receipt.gpu_tier);
    let flags = if (tier as u8) <= EffectsTier::E2SimpleFadeSlide as u8 {
        EFFECTS_FLAG_NO_BLUR
    } else {
        0
    };
    EffectsPolicy {
        tier,
        app_launch: anim,
        app_exit: anim,
        page_transition: anim,
        recents_cards: anim,
        blur_mode: blur,
        shadow_layers: match tier {
            EffectsTier::E0None | EffectsTier::E1InstantCut => 0,
            EffectsTier::E2SimpleFadeSlide => 1,
            EffectsTier::E3SpringFluid | EffectsTier::E4LiquidGlassOptical => 2,
        },
        glass_passes: match blur {
            BlurMode::None | BlurMode::TranslucentScrim => 0,
            BlurMode::SinglePassCached => 1,
            BlurMode::DualKawaseOptical => 6,
        },
        spring_physics: spring_allowed(gpu, tier, false),
        edge_refraction: matches!(tier, EffectsTier::E4LiquidGlassOptical),
        light_field_ripple: matches!(tier, EffectsTier::E4LiquidGlassOptical),
        flags,
        target_fps_cap: receipt.target_fps_cap,
        transition_duration_ms: match tier {
            EffectsTier::E0None | EffectsTier::E1InstantCut => 0,
            EffectsTier::E2SimpleFadeSlide => 150,
            EffectsTier::E3SpringFluid | EffectsTier::E4LiquidGlassOptical => 380,
        },
    }
}

const fn effects_tier_from_u8(raw: u8) -> EffectsTier {
    match raw {
        1 => EffectsTier::E1InstantCut,
        2 => EffectsTier::E2SimpleFadeSlide,
        3 => EffectsTier::E3SpringFluid,
        4 => EffectsTier::E4LiquidGlassOptical,
        _ => EffectsTier::E0None,
    }
}

const fn gpu_tier_from_u8(raw: u8) -> GpuTier {
    match raw {
        1 => GpuTier::G1SwRaster,
        2 => GpuTier::G2EntryGpu,
        3 => GpuTier::G3MidGpu,
        4 => GpuTier::G4FlagshipGpu,
        _ => GpuTier::G0None,
    }
}

const fn anim_style(tier: EffectsTier) -> AnimStyle {
    match tier {
        EffectsTier::E0None => AnimStyle::None,
        EffectsTier::E1InstantCut => AnimStyle::InstantCut,
        EffectsTier::E2SimpleFadeSlide => AnimStyle::SimpleFadeSlide,
        EffectsTier::E3SpringFluid => AnimStyle::SpringFluid,
        EffectsTier::E4LiquidGlassOptical => AnimStyle::LiquidGlassOptical,
    }
}

const fn blur_mode(tier: EffectsTier) -> BlurMode {
    match tier {
        EffectsTier::E0None | EffectsTier::E1InstantCut => BlurMode::None,
        EffectsTier::E2SimpleFadeSlide => BlurMode::TranslucentScrim,
        EffectsTier::E3SpringFluid => BlurMode::SinglePassCached,
        EffectsTier::E4LiquidGlassOptical => BlurMode::DualKawaseOptical,
    }
}

/// Backend/display caps are part of the projected receipt axes.  This keeps a
/// malformed G1/S2 receipt from promoting a soft/virtio-2D consumer to E4.
const fn gpu_effects_cap(raw: u8) -> EffectsTier {
    match raw {
        3 => EffectsTier::E3SpringFluid,
        4 => EffectsTier::E4LiquidGlassOptical,
        1 | 2 => EffectsTier::E2SimpleFadeSlide,
        _ => EffectsTier::E0None,
    }
}

const fn screen_effects_cap(raw: u8) -> EffectsTier {
    match raw {
        1 => EffectsTier::E2SimpleFadeSlide,
        2..=4 => EffectsTier::E4LiquidGlassOptical,
        _ => EffectsTier::E0None,
    }
}

const fn min_effects(a: EffectsTier, b: EffectsTier) -> EffectsTier {
    if (a as u8) <= (b as u8) { a } else { b }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(screen: u8, gpu: u8, effects: u8) -> TierReceipt {
        TierReceipt {
            screen_tier: screen,
            gpu_tier: gpu,
            effects_tier: effects,
            target_fps_cap: 60,
            ..TierReceipt::zeroed()
        }
    }

    #[test]
    fn headless_receipt_forces_zero_effects() {
        let p = TierProjection::from_receipt(receipt(0, 4, 4));
        assert!(!p.gui_enabled());
        assert_eq!(p.effects.tier, EffectsTier::E0None);
        assert_eq!(p.effects.app_launch, AnimStyle::None);
        assert_eq!(p.effects.transition_duration_ms, 0);
    }

    #[test]
    fn unbacked_screen_projection_is_not_gui_enabled() {
        let p = TierProjection::from_receipt(receipt(4, 0, 4));
        assert!(!p.gui_enabled());
        assert_eq!(p.effects.tier, EffectsTier::E0None);
    }

    #[test]
    fn thresholds_match_spec() {
        let e1 = effects_from_receipt(&receipt(4, 1, 1));
        assert_eq!(e1.transition_duration_ms, 0);
        assert_eq!(e1.app_launch, AnimStyle::InstantCut);
        let e2 = effects_from_receipt(&receipt(4, 1, 2));
        assert_eq!(e2.transition_duration_ms, 150);
        assert_eq!(e2.blur_mode, BlurMode::TranslucentScrim);
        let e3 = effects_from_receipt(&receipt(4, 3, 3));
        assert_eq!(e3.transition_duration_ms, 380);
        assert!(e3.spring_physics);
        let e4 = effects_from_receipt(&receipt(4, 4, 4));
        assert_eq!(e4.glass_passes, 6);
        assert!(e4.edge_refraction && e4.light_field_ripple);
    }

    #[test]
    fn pressure_downshift_never_promotes_effects() {
        let base = effects_from_receipt(&receipt(4, 4, 4));
        let down = effects_from_receipt(&receipt(4, 4, 2));
        let off = effects_from_receipt(&receipt(4, 4, 0));
        assert!(down.tier <= base.tier);
        assert!(off.tier <= down.tier);
        assert_eq!(down.transition_duration_ms, 150);
        assert_eq!(off.transition_duration_ms, 0);
    }

    #[test]
    fn malformed_projection_is_conservative() {
        let p = effects_from_receipt(&receipt(4, 4, 99));
        assert_eq!(p.tier, EffectsTier::E0None);
        assert_eq!(p.blur_mode, BlurMode::None);
        assert_eq!(p.glass_passes, 0);
    }

    #[test]
    fn soft_gpu_caps_high_receipt_effects() {
        let p = effects_from_receipt(&receipt(4, 1, 4));
        assert_eq!(p.tier, EffectsTier::E2SimpleFadeSlide);
        assert!(!p.spring_physics);
    }

    #[test]
    fn gfx_requires_display_and_intersects_the_provider_with_pressure() {
        for (s, g) in [(0, 1), (4, 0), (5, 1), (4, 5)] {
            assert!(TierProjection::from_receipt(receipt(s, g, 2)).for_gfx().is_none());
        }
        for gpu in 1..=4 {
            for effects in 0..=4 {
                let r = receipt(4, gpu, effects);
                let (backend, p) = TierProjection::from_receipt(r).for_gfx().unwrap();
                assert_eq!(p.receipt, r);
                assert_eq!(backend.gpu_tier(), GpuTier::G1SwRaster);
                assert!(!backend.supports_3d());
                assert_eq!(p.effects.tier as u8, effects.min(2));
                assert_eq!(p.effects.transition_duration_ms, if effects < 2 { 0 } else { 150 });
                assert!(!p.effects.spring_physics && p.effects.glass_passes == 0);
            }
        }
    }

    #[test]
    fn projection_copies_refresh_and_freeze_fields() {
        let mut r = receipt(4, 1, 2);
        r.max_refresh_hz = 30;
        r.target_fps_cap = 24;
        r.freeze_bg_strict = 1;
        r.sched_deep_idle = 1;
        let p = TierProjection::from_receipt(r);
        assert_eq!(p.max_refresh_hz, 30);
        assert_eq!(p.target_fps_cap, 24);
        assert!(p.freeze_bg_strict && p.sched_deep_idle);
    }

    #[test]
    fn malformed_screen_or_gpu_cannot_enable_gui() {
        assert!(!TierProjection::from_receipt(receipt(5, 1, 2)).gui_enabled());
        assert!(!TierProjection::from_receipt(receipt(1, 5, 2)).gui_enabled());
    }

    #[test]
    fn refresh_cap_clamps_interval_source() {
        assert_eq!(clamp_refresh_hz(120, 30), 30);
        assert_eq!(clamp_refresh_hz(30, 60), 30);
        assert_eq!(clamp_refresh_hz(120, 0), 120);
    }
}

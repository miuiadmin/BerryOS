//! Host side of the negotiation used by vgpud and guifbd, without guest MMIO.
use berry_gpuproto::FEAT_VIRGL;
use berry_tierface::{EffectsTier, GpuTier};
use berry_virtio::gpu::{scanout_features, VgpuTierState};
use berry_virtio::{FEAT_INDIRECT_DESC, FEAT_VERSION_1};

#[test]
fn direct_and_indirect_queues_never_accept_render_features() {
    for low in [0, FEAT_VIRGL, FEAT_INDIRECT_DESC | FEAT_VIRGL, u32::MAX] {
        assert_eq!(scanout_features(low, !FEAT_VERSION_1), None);
        for high in [FEAT_VERSION_1, u32::MAX] {
            let accepted = scanout_features(low, high).unwrap();
            assert_eq!(accepted, [low & FEAT_INDIRECT_DESC, FEAT_VERSION_1]);
            assert_eq!(accepted[0] & FEAT_VIRGL, 0);
        }
    }
}

#[test]
fn a_larger_scanout_is_not_a_renderer_upgrade() {
    for width in [0, 800, 3840] {
        let profile = VgpuTierState::for_virtio_2d(16, 32768, width).profile;
        assert_eq!(profile.gpu, if width == 0 { GpuTier::G0None } else { GpuTier::G1SwRaster });
        assert!(profile.effects <= EffectsTier::E2SimpleFadeSlide);
    }
}

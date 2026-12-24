//! Windows zero-airspace native video surface (`ecclesia.video-surface` Direct2D NSH 0.11
//! `NativeComponent` drawing live `libmpv` BGRA frames directly into NSH's active Direct2D device
//! context) plus DXGI/DirectComposition support utilities.
//!
//! All Win32/Direct2D/DXGI/DirectComposition FFI stays isolated inside this crate so NSH Rust
//! controls, SponsorBlock overlays, popovers, Cinema Dimming, and Fullscreen HUDs composite
//! natively over video with zero child HWNDs and zero browser subprocesses.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod dcomp_host;
#[cfg(target_os = "windows")]
mod video_surface;

use std::sync::Arc;

use ecclesia_tube_core::PlayerEngineKind;
use thiserror::Error;

pub use dcomp_host::{
    D3D11CompositionBridge, DCompSurfacePlacement, MPV_RENDER_API_TYPE_D3D11,
    MPV_RENDER_PARAM_API_TYPE, MPV_RENDER_PARAM_D3D11_INIT_PARAMS, MPV_RENDER_PARAM_INVALID,
    MpvD3D11InitParams, MpvD3D11RenderDescriptor, MpvRenderParam, PresentOutcome,
};

/// Registered NSH 0.11 native component name for the Direct2D `libmpv` video surface.
pub const VIDEO_SURFACE_COMPONENT_NAME: &str = "ecclesia.video-surface";

/// User pointer and mouse-wheel interaction routed from [`VIDEO_SURFACE_COMPONENT_NAME`] to the UI.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VideoSurfaceInteraction {
    /// Mouse wheel or precision touchpad scroll over the video surface.
    Wheel {
        /// Vertical wheel notches (negative = scroll up, positive = scroll down).
        notches_y: f32,
        /// Vertical scroll delta in logical points.
        dy: f32,
        /// Whether the Shift modifier key was held.
        shift: bool,
        /// Whether the Ctrl modifier key was held.
        ctrl: bool,
    },
    /// Single primary-button click on the video surface (for example Play/Pause toggle).
    Click,
    /// Double primary-button click on the video surface (for example Fullscreen toggle).
    DoubleClick,
    /// Throttled mouse motion over the video surface (for example Fullscreen HUD reveal).
    PointerMove,
}

/// Shared callback invoked when the user clicks, double-clicks, moves, or scrolls over the surface.
pub type InteractionCallback = Arc<dyn Fn(VideoSurfaceInteraction) + Send + Sync>;

/// Registers the pure-native Direct2D `ecclesia.video-surface` [`nsh_platform_windows::NativeComponent`]
/// with NSH's `Components` registry, sharing `engine` and routing pointer/wheel interactions to
/// `on_interaction`.
#[cfg(target_os = "windows")]
pub fn register(
    components: &nsh_platform_windows::Components,
    engine: Arc<ecclesia_tube_player::MpvRenderEngine>,
    on_interaction: InteractionCallback,
) {
    use std::rc::Rc;

    use nsh_platform_windows::{ComponentContext, NativeComponent};

    components.register(
        VIDEO_SURFACE_COMPONENT_NAME,
        Rc::new(
            move |context: ComponentContext| -> Box<dyn NativeComponent> {
                Box::new(video_surface::VideoSurfaceComponent::new(
                    context,
                    Arc::clone(&engine),
                    Arc::clone(&on_interaction),
                ))
            },
        ),
    );
}

/// Requested logical geometry and DPI scale for the composed video surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceMetrics {
    /// Physical backing width in pixels (`>= 1`).
    pub width_px: u32,
    /// Physical backing height in pixels (`>= 1`).
    pub height_px: u32,
    /// Monitor DPI scale factor (`1.0` at 96 DPI).
    pub scale_factor: f32,
}

impl SurfaceMetrics {
    /// Computes physical pixel backing dimensions from logical DIPs and monitor DPI scale.
    #[must_use]
    pub fn from_logical_dips(width_dip: f32, height_dip: f32, scale_factor: f32) -> Self {
        let safe_scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let w = (width_dip.max(1.0) * safe_scale).round().max(1.0) as u32;
        let h = (height_dip.max(1.0) * safe_scale).round().max(1.0) as u32;
        Self {
            width_px: w,
            height_px: h,
            scale_factor: safe_scale,
        }
    }
}

impl Default for SurfaceMetrics {
    fn default() -> Self {
        Self {
            width_px: 1280,
            height_px: 720,
            scale_factor: 1.0,
        }
    }
}

/// Configuration for creating a Windows zero-airspace composed video host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CompositionSurfaceConfig {
    /// Enable 10-bit/HDR DXGI swap chain format (`R10G10B10A2_UNORM`) when supported.
    pub prefer_hdr: bool,
    /// Present using flip-discard swap effect for low-latency 60-120 Hz video.
    pub low_latency_present: bool,
}

/// Error returned while creating, placing, presenting, or resizing the Windows composed surface.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PlayerWinError {
    /// Surface dimensions were invalid (`0` width or height).
    #[error("video surface dimensions must be non-zero ({width}x{height})")]
    InvalidDimensions {
        /// Supplied width.
        width: u32,
        /// Supplied height.
        height: u32,
    },
    /// Current host platform is not Windows.
    #[error("DirectComposition video surface is only available on Windows")]
    UnsupportedPlatform,
    /// Direct3D 11, DXGI, or DirectComposition initialization or operation failed.
    #[error("windows graphics initialization failed: {0}")]
    Graphics(String),
    /// GPU device was removed or reset and recovery failed.
    #[error("D3D11 device lost and recovery failed: {0}")]
    DeviceLost(String),
}

/// Host state for an NSH composed video surface (`ecclesia.video-surface`).
#[derive(Debug)]
pub struct VideoSurfaceHost {
    config: CompositionSurfaceConfig,
    metrics: SurfaceMetrics,
    bridge: Option<D3D11CompositionBridge>,
}

impl VideoSurfaceHost {
    /// Validates geometry and initializes a composed video surface host descriptor.
    ///
    /// # Errors
    /// Returns [`PlayerWinError::InvalidDimensions`] when width or height is zero.
    pub fn new(
        config: CompositionSurfaceConfig,
        metrics: SurfaceMetrics,
    ) -> Result<Self, PlayerWinError> {
        if metrics.width_px == 0 || metrics.height_px == 0 {
            return Err(PlayerWinError::InvalidDimensions {
                width: metrics.width_px,
                height: metrics.height_px,
            });
        }
        Ok(Self {
            config,
            metrics,
            bridge: None,
        })
    }

    /// Initializes the live D3D11 device and DXGI composition swap chain on Windows.
    ///
    /// # Errors
    /// Returns [`PlayerWinError::UnsupportedPlatform`] off Windows, or
    /// [`PlayerWinError::Graphics`] if D3D11/DXGI creation fails.
    pub fn initialize_gpu(&mut self) -> Result<&mut D3D11CompositionBridge, PlayerWinError> {
        if self.bridge.is_none() {
            self.bridge = Some(D3D11CompositionBridge::new(self.config, self.metrics)?);
        }
        self.bridge
            .as_mut()
            .ok_or_else(|| PlayerWinError::Graphics("bridge not initialized".to_owned()))
    }

    /// Returns an immutable reference to the live [`D3D11CompositionBridge`], if initialized.
    #[must_use]
    pub fn bridge(&self) -> Option<&D3D11CompositionBridge> {
        self.bridge.as_ref()
    }

    /// Returns a mutable reference to the live [`D3D11CompositionBridge`], if initialized.
    #[must_use]
    pub fn bridge_mut(&mut self) -> Option<&mut D3D11CompositionBridge> {
        self.bridge.as_mut()
    }

    /// Returns the active [`CompositionSurfaceConfig`].
    #[must_use]
    pub const fn config(&self) -> CompositionSurfaceConfig {
        self.config
    }

    /// Returns the current [`SurfaceMetrics`].
    #[must_use]
    pub const fn metrics(&self) -> SurfaceMetrics {
        self.metrics
    }

    /// Updates physical backing metrics and resizes the DXGI composition swap chain when active.
    ///
    /// # Errors
    /// Returns [`PlayerWinError::InvalidDimensions`] if either dimension is zero, or
    /// [`PlayerWinError::Graphics`] / [`PlayerWinError::DeviceLost`] if swap-chain resize fails.
    pub fn resize(&mut self, metrics: SurfaceMetrics) -> Result<(), PlayerWinError> {
        if metrics.width_px == 0 || metrics.height_px == 0 {
            return Err(PlayerWinError::InvalidDimensions {
                width: metrics.width_px,
                height: metrics.height_px,
            });
        }
        self.metrics = metrics;
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.resize(metrics)?;
        }
        Ok(())
    }

    /// Reports the primary engine kind hosted by this video surface.
    #[must_use]
    pub const fn engine_kind(&self) -> PlayerEngineKind {
        PlayerEngineKind::Libmpv
    }

    /// Probes whether Windows DXGI factory creation succeeds on the current host.
    #[must_use]
    pub fn probe_dxgi_available() -> bool {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory2};
            // SAFETY: `CreateDXGIFactory1` creates a COM DXGI factory without external pointers;
            // the returned COM wrapper releases automatically on drop.
            unsafe { CreateDXGIFactory1::<IDXGIFactory2>().is_ok() }
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_dimensions_and_scales_logical_dips() {
        let bad = SurfaceMetrics {
            width_px: 0,
            height_px: 720,
            scale_factor: 1.0,
        };
        assert!(VideoSurfaceHost::new(CompositionSurfaceConfig::default(), bad).is_err());

        let scaled = SurfaceMetrics::from_logical_dips(640.0, 360.0, 1.5);
        assert_eq!(scaled.width_px, 960);
        assert_eq!(scaled.height_px, 540);
        assert_eq!(scaled.scale_factor, 1.5);
    }
}

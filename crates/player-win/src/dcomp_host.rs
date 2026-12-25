//! DirectComposition (`IDCompositionVisual2`) + DXGI `CreateSwapChainForComposition` + D3D11
//! device + `libmpv` `MPV_RENDER_API_TYPE_D3D11` zero-airspace composition host.
//!
//! Designed to mount directly inside NSH 0.11's `NativeComponent::composed()`:
//! - `NativeComponent::visual(&mut self, device)` calls [`D3D11CompositionBridge::attach_to_dcomp_device`].
//! - `NativeComponent::placed(&mut self, at)` maps `Placement` into [`DCompSurfacePlacement`] and
//!   calls [`D3D11CompositionBridge::apply_placement`].
//! - `libmpv` renders hardware-decoded video frames directly into the DXGI composition swap chain
//!   using [`MpvD3D11RenderDescriptor`], with automatic resize, DPI scaling, device-lost recovery,
//!   and RAII [`Drop`] teardown.

use std::ffi::{c_char, c_int, c_void};

use crate::{CompositionSurfaceConfig, PlayerWinError, SurfaceMetrics};

/// `libmpv` render API type string for Direct3D 11 / DXGI (`MPV_RENDER_API_TYPE_D3D11`).
pub const MPV_RENDER_API_TYPE_D3D11: &str = "d3d11";

/// `libmpv` `mpv_render_param_type::MPV_RENDER_PARAM_INVALID` sentinel (`0`).
pub const MPV_RENDER_PARAM_INVALID: c_int = 0;

/// `libmpv` `mpv_render_param_type::MPV_RENDER_PARAM_API_TYPE` (`1`).
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;

/// `libmpv` `mpv_render_param_type` tag for D3D11 initialization parameters (`MPV_RENDER_PARAM_D3D11_INIT_PARAMS`).
pub const MPV_RENDER_PARAM_D3D11_INIT_PARAMS: c_int = 21;

/// C-ABI `mpv_render_param` tuple passed to `mpv_render_context_create` / `mpv_render_context_render`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MpvRenderParam {
    /// Parameter type discriminant (`MPV_RENDER_PARAM_*`).
    pub param_type: c_int,
    /// Pointer to the typed parameter payload (`null` for terminator).
    pub data: *mut c_void,
}

/// C-ABI initialization struct binding `libmpv` to our multithread-protected D3D11 device and
/// DXGI composition swap chain.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MpvD3D11InitParams {
    /// Borrowed raw `ID3D11Device*` owned by [`D3D11CompositionBridge`].
    pub device: *mut c_void,
    /// Borrowed raw `IDXGISwapChain1*` owned by [`D3D11CompositionBridge`].
    pub swap_chain: *mut c_void,
    /// Current physical width in pixels.
    pub width_px: u32,
    /// Current physical height in pixels.
    pub height_px: u32,
}

/// Snapshot of borrowed COM handles and generation epoch passed to `libmpv`'s D3D11 render API.
#[derive(Debug, Clone, Copy)]
pub struct MpvD3D11RenderDescriptor {
    /// API type identifier (`MPV_RENDER_API_TYPE_D3D11`).
    pub api_type: &'static str,
    /// C-ABI `MpvD3D11InitParams` containing raw `ID3D11Device*` and `IDXGISwapChain1*`.
    pub init_params: MpvD3D11InitParams,
    /// Borrowed raw `ID3D11Texture2D*` back buffer for frame render targeting.
    pub back_buffer_texture: *mut c_void,
    /// Monotonic GPU device generation counter (increments on device-lost recovery).
    pub device_generation: u64,
    /// True when the active swap chain uses 10-bit HDR (`DXGI_FORMAT_R10G10B10A2_UNORM`).
    pub hdr_active: bool,
}

impl MpvD3D11RenderDescriptor {
    /// Builds a NUL-terminated `[MpvRenderParam; 3]` array ready for `mpv_render_context_create`.
    ///
    /// # Safety
    /// Returned pointers borrow `api_type_cstr` and `init_params`, which must outlive the FFI call.
    #[must_use]
    pub fn build_create_params(
        api_type_cstr: &std::ffi::CStr,
        init_params: &mut MpvD3D11InitParams,
    ) -> [MpvRenderParam; 3] {
        [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: api_type_cstr.as_ptr().cast::<c_void>().cast_mut(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_D3D11_INIT_PARAMS,
                data: std::ptr::from_mut(init_params).cast::<c_void>(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ]
    }
}

/// Result of presenting a video frame on the DXGI composition swap chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentOutcome {
    /// Frame presented normally.
    Presented,
    /// GPU device was lost and automatically recovered; caller must rebind `libmpv` render context.
    RecoveredDeviceLost {
        /// New monotonic device generation counter.
        new_generation: u64,
    },
}

/// Platform-neutral placement mirror of NSH's `nsh_platform_windows::Placement`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DCompSurfacePlacement {
    /// 2D affine matrix `[m11, m12, m21, m22, m31, m32]` mapping surface pixels to window pixels.
    pub matrix: [f32; 6],
    /// Physical surface backing size `(width_px, height_px)`.
    pub size_px: (u32, u32),
    /// Clipping ancestor rectangle `[left, top, right, bottom]` in window physical pixels.
    pub clip_rect: [f32; 4],
    /// Rounded corner radii `[top_left, top_right, bottom_right, bottom_left]` in physical pixels.
    pub corner_radii: [f32; 4],
    /// Effective opacity (`0.0..=1.0`).
    pub opacity: f32,
    /// Monitor DPI scale factor (`1.0` at 96 DPI).
    pub scale_factor: f32,
}

impl Default for DCompSurfacePlacement {
    fn default() -> Self {
        Self {
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            size_px: (1280, 720),
            clip_rect: [0.0, 0.0, 1280.0, 720.0],
            corner_radii: [0.0; 4],
            opacity: 1.0,
            scale_factor: 1.0,
        }
    }
}

/// Live Windows DirectComposition + DXGI composition swap chain + D3D11 device bridge.
#[cfg(target_os = "windows")]
pub struct D3D11CompositionBridge {
    config: CompositionSurfaceConfig,
    metrics: SurfaceMetrics,
    device_generation: u64,
    hdr_active: bool,
    d3d_device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    d3d_context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    swap_chain: windows::Win32::Graphics::Dxgi::IDXGISwapChain1,
    dcomp_attachment: Option<DCompAttachment>,
    last_placement: Option<DCompSurfacePlacement>,
}

#[cfg(target_os = "windows")]
struct DCompAttachment {
    device: windows::Win32::Graphics::DirectComposition::IDCompositionDesktopDevice,
    outer: windows::Win32::Graphics::DirectComposition::IDCompositionVisual2,
    inner: windows::Win32::Graphics::DirectComposition::IDCompositionVisual2,
    transform: windows::Win32::Graphics::DirectComposition::IDCompositionMatrixTransform,
    corners: windows::Win32::Graphics::DirectComposition::IDCompositionRectangleClip,
}

#[cfg(target_os = "windows")]
impl std::fmt::Debug for D3D11CompositionBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("D3D11CompositionBridge")
            .field("metrics", &self.metrics)
            .field("device_generation", &self.device_generation)
            .field("hdr_active", &self.hdr_active)
            .field("attached", &self.dcomp_attachment.is_some())
            .finish()
    }
}

#[cfg(target_os = "windows")]
impl D3D11CompositionBridge {
    /// Creates a multithread-protected D3D11 device and DXGI composition swap chain.
    ///
    /// # Errors
    /// Returns [`PlayerWinError::InvalidDimensions`] when width or height is zero, or
    /// [`PlayerWinError::Graphics`] if D3D11 or DXGI swap-chain creation fails.
    pub fn new(
        config: CompositionSurfaceConfig,
        metrics: SurfaceMetrics,
    ) -> Result<Self, PlayerWinError> {
        validate_metrics(metrics)?;
        let (d3d_device, d3d_context) = create_d3d11_device()?;
        let (swap_chain, hdr_active) = create_composition_swap_chain(&d3d_device, config, metrics)?;
        Ok(Self {
            config,
            metrics,
            device_generation: 1,
            hdr_active,
            d3d_device,
            d3d_context,
            swap_chain,
            dcomp_attachment: None,
            last_placement: None,
        })
    }

    /// Returns the monotonic GPU device generation counter (increments on device-lost recovery).
    #[must_use]
    pub const fn device_generation(&self) -> u64 {
        self.device_generation
    }

    /// Returns whether 10-bit HDR swap-chain format is active.
    #[must_use]
    pub const fn is_hdr_active(&self) -> bool {
        self.hdr_active
    }

    /// Returns the current physical surface metrics.
    #[must_use]
    pub const fn metrics(&self) -> SurfaceMetrics {
        self.metrics
    }

    /// Attaches this swap chain to the NSH window's `IDCompositionDesktopDevice` and returns the
    /// outer [`IDCompositionVisual2`] to return from `NativeComponent::visual(&mut self, device)`.
    ///
    /// # Errors
    /// Returns [`PlayerWinError::Graphics`] if DirectComposition visual creation fails.
    pub fn attach_to_dcomp_device(
        &mut self,
        device: &windows::Win32::Graphics::DirectComposition::IDCompositionDesktopDevice,
    ) -> Result<windows::Win32::Graphics::DirectComposition::IDCompositionVisual2, PlayerWinError>
    {
        // Detach any prior visual attachment cleanly when re-binding across windows.
        self.detach_visual();

        // SAFETY: Plain DirectComposition object creation on the caller's live window device.
        let attachment = unsafe {
            let outer = device
                .CreateVisual()
                .map_err(|e| PlayerWinError::Graphics(format!("CreateVisual(outer): {e}")))?;
            let inner = device
                .CreateVisual()
                .map_err(|e| PlayerWinError::Graphics(format!("CreateVisual(inner): {e}")))?;
            let transform = device
                .CreateMatrixTransform()
                .map_err(|e| PlayerWinError::Graphics(format!("CreateMatrixTransform: {e}")))?;
            let corners = device
                .CreateRectangleClip()
                .map_err(|e| PlayerWinError::Graphics(format!("CreateRectangleClip: {e}")))?;

            inner
                .SetContent(&self.swap_chain)
                .map_err(|e| PlayerWinError::Graphics(format!("SetContent(swap_chain): {e}")))?;
            inner
                .SetTransform(&transform)
                .map_err(|e| PlayerWinError::Graphics(format!("SetTransform: {e}")))?;
            inner
                .SetClip(&corners)
                .map_err(|e| PlayerWinError::Graphics(format!("SetClip(corners): {e}")))?;
            outer
                .AddVisual(&inner, true, None)
                .map_err(|e| PlayerWinError::Graphics(format!("AddVisual: {e}")))?;

            DCompAttachment {
                device: device.clone(),
                outer,
                inner,
                transform,
                corners,
            }
        };

        let outer_ret = attachment.outer.clone();
        self.dcomp_attachment = Some(attachment);
        self.last_placement = None;
        Ok(outer_ret)
    }

    /// Applies NSH's per-frame composed [`DCompSurfacePlacement`] (affine transform, rounded
    /// corners, ancestor clip rect, opacity, and DPI-scaled backing resize).
    ///
    /// # Errors
    /// Returns [`PlayerWinError::Graphics`] or [`PlayerWinError::DeviceLost`] on resize failure.
    pub fn apply_placement(
        &mut self,
        placement: Option<DCompSurfacePlacement>,
    ) -> Result<(), PlayerWinError> {
        let Some(p) = placement else {
            self.last_placement = None;
            return Ok(());
        };
        if self.last_placement == Some(p) {
            return Ok(());
        }

        let target_w = p.size_px.0.max(1);
        let target_h = p.size_px.1.max(1);
        if target_w != self.metrics.width_px
            || target_h != self.metrics.height_px
            || (p.scale_factor - self.metrics.scale_factor).abs() > 0.001
        {
            self.resize(SurfaceMetrics {
                width_px: target_w,
                height_px: target_h,
                scale_factor: if p.scale_factor.is_finite() && p.scale_factor > 0.0 {
                    p.scale_factor
                } else {
                    self.metrics.scale_factor
                },
            })?;
        }

        if let Some(att) = &self.dcomp_attachment {
            use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
            use windows::Win32::Graphics::DirectComposition::IDCompositionVisual3;
            use windows::core::Interface;

            let [m11, m12, m21, m22, m31, m32] = p.matrix;
            let [tl, tr, br, bl] = p.corner_radii;
            let clip = D2D_RECT_F {
                left: p.clip_rect[0],
                top: p.clip_rect[1],
                right: p.clip_rect[2],
                bottom: p.clip_rect[3],
            };
            let w = target_w as f32;
            let h = target_h as f32;

            // SAFETY: Calls on live DirectComposition visuals owned by `self.dcomp_attachment`.
            unsafe {
                let _ = att.transform.SetMatrixElement2(0, 0, m11);
                let _ = att.transform.SetMatrixElement2(0, 1, m12);
                let _ = att.transform.SetMatrixElement2(1, 0, m21);
                let _ = att.transform.SetMatrixElement2(1, 1, m22);
                let _ = att.transform.SetMatrixElement2(2, 0, m31);
                let _ = att.transform.SetMatrixElement2(2, 1, m32);

                let _ = att.corners.SetLeft2(0.0);
                let _ = att.corners.SetTop2(0.0);
                let _ = att.corners.SetRight2(w);
                let _ = att.corners.SetBottom2(h);
                let _ = att.corners.SetTopLeftRadiusX2(tl);
                let _ = att.corners.SetTopLeftRadiusY2(tl);
                let _ = att.corners.SetTopRightRadiusX2(tr);
                let _ = att.corners.SetTopRightRadiusY2(tr);
                let _ = att.corners.SetBottomRightRadiusX2(br);
                let _ = att.corners.SetBottomRightRadiusY2(br);
                let _ = att.corners.SetBottomLeftRadiusX2(bl);
                let _ = att.corners.SetBottomLeftRadiusY2(bl);

                let _ = att.outer.SetClip2(&clip);
                if let Ok(vis3) = att.outer.cast::<IDCompositionVisual3>() {
                    let _ = vis3.SetOpacity2(p.opacity.clamp(0.0, 1.0));
                }
            }
        }

        self.last_placement = Some(p);
        Ok(())
    }

    /// Commits pending DirectComposition visual updates on the attached device.
    ///
    /// # Errors
    /// Returns [`PlayerWinError::Graphics`] if `IDCompositionDevice::Commit` fails.
    pub fn commit(&self) -> Result<(), PlayerWinError> {
        if let Some(att) = &self.dcomp_attachment {
            // SAFETY: Plain commit call on the live attached DirectComposition device.
            unsafe {
                att.device
                    .Commit()
                    .map_err(|e| PlayerWinError::Graphics(format!("Commit failed: {e}")))?;
            }
        }
        Ok(())
    }

    /// Resizes the DXGI composition swap chain backing buffers, automatically recovering on
    /// `DXGI_ERROR_DEVICE_REMOVED` / `DXGI_ERROR_DEVICE_RESET`.
    ///
    /// # Errors
    /// Returns [`PlayerWinError::InvalidDimensions`], [`PlayerWinError::Graphics`], or
    /// [`PlayerWinError::DeviceLost`].
    pub fn resize(&mut self, metrics: SurfaceMetrics) -> Result<(), PlayerWinError> {
        validate_metrics(metrics)?;
        self.metrics = metrics;

        // SAFETY: Flushes immediate context state so no stale backbuffer views block `ResizeBuffers`.
        let resize_res = unsafe {
            self.d3d_context.ClearState();
            self.d3d_context.Flush();
            self.swap_chain.ResizeBuffers(
                0,
                metrics.width_px,
                metrics.height_px,
                windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN,
                windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FLAG(0),
            )
        };

        match resize_res {
            Ok(()) => Ok(()),
            Err(err) if is_device_lost_hr(err.code()) => {
                log::warn!("DXGI device lost during resize ({err}); recovering D3D11 bridge");
                self.recover_device_lost()
            }
            Err(err) => Err(PlayerWinError::Graphics(format!(
                "IDXGISwapChain1::ResizeBuffers({}x{}) failed: {err}",
                metrics.width_px, metrics.height_px
            ))),
        }
    }

    /// Rebuilds the D3D11 device and DXGI composition swap chain after GPU removal or TDR reset,
    /// rebinding the attached DirectComposition visual and incrementing [`Self::device_generation`].
    ///
    /// # Errors
    /// Returns [`PlayerWinError::DeviceLost`] if re-creation fails.
    pub fn recover_device_lost(&mut self) -> Result<(), PlayerWinError> {
        let (new_device, new_context) =
            create_d3d11_device().map_err(|e| PlayerWinError::DeviceLost(e.to_string()))?;
        let (new_swap, hdr_active) =
            create_composition_swap_chain(&new_device, self.config, self.metrics)
                .map_err(|e| PlayerWinError::DeviceLost(e.to_string()))?;

        if let Some(att) = &self.dcomp_attachment {
            // SAFETY: Rebinds live DirectComposition inner visual to the newly built swap chain.
            unsafe {
                att.inner.SetContent(&new_swap).map_err(|e| {
                    PlayerWinError::DeviceLost(format!("rebind SetContent failed: {e}"))
                })?;
                let _ = att.device.Commit();
            }
        }

        self.d3d_device = new_device;
        self.d3d_context = new_context;
        self.swap_chain = new_swap;
        self.hdr_active = hdr_active;
        self.device_generation = self.device_generation.saturating_add(1);
        Ok(())
    }

    /// Presents the latest rendered video frame (`sync_interval = 0` or `1`), triggering
    /// automatic GPU recovery if `DXGI_ERROR_DEVICE_REMOVED` / `DXGI_ERROR_DEVICE_RESET` occurs.
    ///
    /// # Errors
    /// Returns [`PlayerWinError::Graphics`] or [`PlayerWinError::DeviceLost`] on unrecoverable error.
    pub fn present(&mut self, sync_interval: u32) -> Result<PresentOutcome, PlayerWinError> {
        use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;

        // SAFETY: `self.swap_chain` is a live DXGI composition swap chain.
        let hr = unsafe { self.swap_chain.Present(sync_interval, DXGI_PRESENT(0)) };
        if hr.is_ok() {
            return Ok(PresentOutcome::Presented);
        }
        if is_device_lost_hr(hr) {
            log::warn!("DXGI device lost during Present ({hr:?}); recovering D3D11 bridge");
            self.recover_device_lost()?;
            return Ok(PresentOutcome::RecoveredDeviceLost {
                new_generation: self.device_generation,
            });
        }
        Err(PlayerWinError::Graphics(format!(
            "IDXGISwapChain1::Present failed with HRESULT 0x{:08x}",
            hr.0 as u32
        )))
    }

    /// Builds a [`MpvD3D11RenderDescriptor`] exposing the borrowed `ID3D11Device*`,
    /// `IDXGISwapChain1*`, and current backbuffer `ID3D11Texture2D*` for `libmpv`'s D3D11 render API.
    ///
    /// # Errors
    /// Returns [`PlayerWinError::Graphics`] if acquiring backbuffer 0 fails.
    pub fn mpv_d3d11_render_descriptor(&self) -> Result<MpvD3D11RenderDescriptor, PlayerWinError> {
        use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
        use windows::core::Interface;

        // SAFETY: Queries buffer 0 (`ID3D11Texture2D`) from the live swap chain.
        let back_buffer: ID3D11Texture2D = unsafe {
            self.swap_chain
                .GetBuffer(0)
                .map_err(|e| PlayerWinError::Graphics(format!("GetBuffer(0): {e}")))?
        };
        let back_buffer_raw = back_buffer.as_raw();
        let _ = back_buffer;

        Ok(MpvD3D11RenderDescriptor {
            api_type: MPV_RENDER_API_TYPE_D3D11,
            init_params: MpvD3D11InitParams {
                device: self.d3d_device.as_raw(),
                swap_chain: self.swap_chain.as_raw(),
                width_px: self.metrics.width_px,
                height_px: self.metrics.height_px,
            },
            back_buffer_texture: back_buffer_raw,
            device_generation: self.device_generation,
            hdr_active: self.hdr_active,
        })
    }

    fn detach_visual(&mut self) {
        if let Some(att) = self.dcomp_attachment.take() {
            // SAFETY: Clears visual swap-chain reference before releasing D3D11/DXGI resources.
            unsafe {
                let _ = att.inner.SetContent(None);
                let _ = att.device.Commit();
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for D3D11CompositionBridge {
    fn drop(&mut self) {
        self.detach_visual();
        // SAFETY: Clears and flushes immediate D3D11 pipeline state before COM release.
        unsafe {
            self.d3d_context.ClearState();
            self.d3d_context.Flush();
        }
    }
}

/// Non-Windows placeholder bridge returning [`PlayerWinError::UnsupportedPlatform`].
#[cfg(not(target_os = "windows"))]
#[derive(Debug)]
pub struct D3D11CompositionBridge {
    metrics: SurfaceMetrics,
}

#[cfg(not(target_os = "windows"))]
impl D3D11CompositionBridge {
    /// Returns [`PlayerWinError::UnsupportedPlatform`] on non-Windows hosts.
    ///
    /// # Errors
    /// Always returns [`PlayerWinError::UnsupportedPlatform`].
    pub fn new(
        _config: CompositionSurfaceConfig,
        _metrics: SurfaceMetrics,
    ) -> Result<Self, PlayerWinError> {
        Err(PlayerWinError::UnsupportedPlatform)
    }

    /// Returns the surface metrics.
    #[must_use]
    pub const fn metrics(&self) -> SurfaceMetrics {
        self.metrics
    }

    /// Returns [`PlayerWinError::UnsupportedPlatform`] on non-Windows hosts.
    ///
    /// # Errors
    /// Always returns [`PlayerWinError::UnsupportedPlatform`].
    pub fn resize(&mut self, _metrics: SurfaceMetrics) -> Result<(), PlayerWinError> {
        Err(PlayerWinError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "windows")]
fn validate_metrics(metrics: SurfaceMetrics) -> Result<(), PlayerWinError> {
    if metrics.width_px == 0 || metrics.height_px == 0 {
        return Err(PlayerWinError::InvalidDimensions {
            width: metrics.width_px,
            height: metrics.height_px,
        });
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn is_device_lost_hr(hr: windows::core::HRESULT) -> bool {
    use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET};
    hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET
}

#[cfg(target_os = "windows")]
fn create_d3d11_device() -> Result<
    (
        windows::Win32::Graphics::Direct3D11::ID3D11Device,
        windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    ),
    PlayerWinError,
> {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_11_1,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    };
    use windows::core::Interface;

    let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    let attempts = [
        (
            D3D_DRIVER_TYPE_HARDWARE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        ),
        (D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT),
        (D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT),
    ];

    let mut last_err = String::from("no D3D11 driver available");
    for (driver_type, flags) in attempts {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: Standard `D3D11CreateDevice` call with valid stack out-parameters.
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver_type,
                HMODULE::default(),
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                Some(&raw mut context),
            )
        };
        match res {
            Ok(()) => {
                if let (Some(dev), Some(ctx)) = (device, context) {
                    if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
                        // SAFETY: Enables D3D11 multithread locking required by `libmpv` render threads.
                        unsafe {
                            let _ = mt.SetMultithreadProtected(true);
                        }
                    }
                    return Ok((dev, ctx));
                }
            }
            Err(err) => {
                last_err = err.to_string();
            }
        }
    }

    Err(PlayerWinError::Graphics(format!(
        "D3D11CreateDevice failed across hardware and WARP adapters: {last_err}"
    )))
}

#[cfg(target_os = "windows")]
fn create_composition_swap_chain(
    d3d_device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
    config: CompositionSurfaceConfig,
    metrics: SurfaceMetrics,
) -> Result<(windows::Win32::Graphics::Dxgi::IDXGISwapChain1, bool), PlayerWinError> {
    use windows::Win32::Graphics::Dxgi::{
        Common::{
            DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_SAMPLE_DESC,
        },
        CreateDXGIFactory1, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
        DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2,
    };

    // SAFETY: Standard DXGI factory creation.
    let factory: IDXGIFactory2 = unsafe {
        CreateDXGIFactory1()
            .map_err(|e| PlayerWinError::Graphics(format!("CreateDXGIFactory1: {e}")))?
    };

    let swap_effect = if config.low_latency_present {
        DXGI_SWAP_EFFECT_FLIP_DISCARD
    } else {
        DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL
    };

    let formats: &[(windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT, bool)] =
        if config.prefer_hdr {
            &[
                (DXGI_FORMAT_R10G10B10A2_UNORM, true),
                (DXGI_FORMAT_B8G8R8A8_UNORM, false),
            ]
        } else {
            &[(DXGI_FORMAT_B8G8R8A8_UNORM, false)]
        };

    let mut last_err = String::from("no supported DXGI swap chain format");
    for &(format, is_hdr) in formats {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: metrics.width_px,
            Height: metrics.height_px,
            Format: format,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: swap_effect,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };
        // SAFETY: Creates a zero-airspace composition swap chain on the live D3D11 device.
        match unsafe { factory.CreateSwapChainForComposition(d3d_device, &desc, None) } {
            Ok(swap) => return Ok((swap, is_hdr)),
            Err(err) => last_err = err.to_string(),
        }
    }

    Err(PlayerWinError::Graphics(format!(
        "CreateSwapChainForComposition({}x{}) failed: {last_err}",
        metrics.width_px, metrics.height_px
    )))
}

/// Ensures `MPV_RENDER_API_TYPE_D3D11` matches C-string conventions for `libmpv`.
#[must_use]
pub const fn mpv_render_api_cstr_bytes() -> &'static [u8] {
    b"d3d11\0"
}

/// Helper verifying C-ABI `c_char` compatibility on the active target.
const _: fn() = || {
    let _: *const c_char = std::ptr::null();
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpv_render_param_layout_and_builder_match_c_abi() {
        let api_cstr =
            std::ffi::CStr::from_bytes_with_nul(mpv_render_api_cstr_bytes()).expect("valid cstr");
        assert_eq!(api_cstr.to_str().expect("utf8"), MPV_RENDER_API_TYPE_D3D11);

        let mut init = MpvD3D11InitParams {
            device: std::ptr::null_mut(),
            swap_chain: std::ptr::null_mut(),
            width_px: 1920,
            height_px: 1080,
        };
        let params = MpvD3D11RenderDescriptor::build_create_params(api_cstr, &mut init);
        assert_eq!(params[0].param_type, MPV_RENDER_PARAM_API_TYPE);
        assert!(!params[0].data.is_null());
        assert_eq!(params[1].param_type, MPV_RENDER_PARAM_D3D11_INIT_PARAMS);
        assert!(!params[1].data.is_null());
        assert_eq!(params[2].param_type, MPV_RENDER_PARAM_INVALID);
        assert!(params[2].data.is_null());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn d3d11_composition_bridge_initializes_attaches_resizes_presents_and_recovers() {
        use windows::Win32::Graphics::DirectComposition::{
            DCompositionCreateDevice2, IDCompositionDesktopDevice,
        };

        let mut bridge = D3D11CompositionBridge::new(
            CompositionSurfaceConfig {
                prefer_hdr: false,
                low_latency_present: true,
            },
            SurfaceMetrics {
                width_px: 640,
                height_px: 360,
                scale_factor: 1.0,
            },
        )
        .expect("create D3D11CompositionBridge");

        assert_eq!(bridge.device_generation(), 1);

        // SAFETY: Creates a standalone DirectComposition device for unit testing visual attachment.
        let dcomp_dev: IDCompositionDesktopDevice =
            unsafe { DCompositionCreateDevice2(None) }.expect("DCompositionCreateDevice2");
        let _visual = bridge
            .attach_to_dcomp_device(&dcomp_dev)
            .expect("attach to IDCompositionDesktopDevice");

        bridge
            .apply_placement(Some(DCompSurfacePlacement {
                matrix: [1.0, 0.0, 0.0, 1.0, 24.0, 48.0],
                size_px: (960, 540),
                clip_rect: [0.0, 0.0, 1280.0, 720.0],
                corner_radii: [12.0, 12.0, 12.0, 12.0],
                opacity: 1.0,
                scale_factor: 1.5,
            }))
            .expect("apply placement with DPI resize");
        assert_eq!(bridge.metrics().width_px, 960);
        assert_eq!(bridge.metrics().height_px, 540);
        bridge.commit().expect("commit visual");

        let desc = bridge
            .mpv_d3d11_render_descriptor()
            .expect("build mpv render descriptor");
        assert!(!desc.init_params.device.is_null());
        assert!(!desc.init_params.swap_chain.is_null());
        assert!(!desc.back_buffer_texture.is_null());
        assert_eq!(desc.device_generation, 1);

        let present = bridge.present(0).expect("present frame");
        assert_eq!(present, PresentOutcome::Presented);

        bridge
            .recover_device_lost()
            .expect("recover device lost cleanly");
        assert_eq!(bridge.device_generation(), 2);
    }
}

//! NSH 0.11 Direct2D [`NativeComponent`] (`ecclesia.video-surface`) rendering live BGRA frames
//! from [`ecclesia_tube_player::MpvRenderEngine`] directly into NSH's active Direct2D device
//! context via a reused `ID2D1Bitmap1` (`CopyFromMemory`).
//!
//! Zero child HWND, zero airspace, zero browser subprocesses: NSH HUD controls, SponsorBlock
//! overlays, popovers, Cinema Dimming, and Fullscreen controls composite natively over video.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use ecclesia_tube_player::MpvRenderEngine;
use nsh_core::{Cursor, JsonValue, MouseButton};
use nsh_platform_windows::{ComponentContext, NativeComponent, Pointer, PointerKind, Wheel};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_PROPERTIES1, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_PRIMITIVE_BLEND_SOURCE_OVER, ID2D1Bitmap1, ID2D1DeviceContext, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::core::Interface;
use windows_numerics::Matrix3x2;

use crate::{InteractionCallback, VideoSurfaceInteraction};

/// Minimum interval between emitted [`VideoSurfaceInteraction::PointerMove`] notifications.
const POINTER_MOVE_THROTTLE_MS: u32 = 150;

/// Cached per-component GPU Direct2D resources bound to one `ID2D1Device` identity.
#[derive(Default)]
struct D2dVideoCache {
    device_ptr: usize,
    black_brush: Option<ID2D1SolidColorBrush>,
    bitmap: Option<ID2D1Bitmap1>,
    bitmap_size: (u32, u32),
    uploaded_generation: u64,
}

impl D2dVideoCache {
    fn reset_device(&mut self) {
        self.black_brush = None;
        self.bitmap = None;
        self.bitmap_size = (0, 0);
        self.uploaded_generation = 0;
        self.device_ptr = 0;
    }

    fn sync_device(&mut self, dc: &ID2D1DeviceContext) -> bool {
        // SAFETY: Standard COM getter on the live Direct2D context NSH passed for this frame.
        let Ok(device) = (unsafe { dc.GetDevice() }) else {
            return false;
        };
        let ptr = device.as_raw() as usize;
        if self.device_ptr != 0 && self.device_ptr != ptr {
            self.reset_device();
        }
        if self.device_ptr != ptr || self.black_brush.is_none() {
            let black = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            };
            // SAFETY: Creates a solid-color brush on the live Direct2D context.
            match unsafe { dc.CreateSolidColorBrush(&black, None) } {
                Ok(brush) => {
                    self.black_brush = Some(brush);
                    self.device_ptr = ptr;
                }
                Err(err) => {
                    log::warn!("video surface: CreateSolidColorBrush failed: {err}");
                    self.reset_device();
                    return false;
                }
            }
        }
        true
    }
}

/// Direct2D video surface component registered under [`crate::VIDEO_SURFACE_COMPONENT_NAME`].
pub(crate) struct VideoSurfaceComponent {
    engine: Arc<MpvRenderEngine>,
    on_interaction: InteractionCallback,
    waker_id: u64,
    gpu: RefCell<D2dVideoCache>,
    wheel_enabled: Cell<bool>,
    interactive: Cell<bool>,
    last_move_ms: Cell<u32>,
}

impl VideoSurfaceComponent {
    /// Creates a new video surface component wired to `engine` and `context.redraw()`.
    pub(crate) fn new(
        context: ComponentContext,
        engine: Arc<MpvRenderEngine>,
        on_interaction: InteractionCallback,
    ) -> Self {
        let redraw_ctx = context;
        let waker_id = engine.register_frame_waker(Arc::new(move || {
            redraw_ctx.redraw();
        }));
        Self {
            engine,
            on_interaction,
            waker_id,
            gpu: RefCell::new(D2dVideoCache::default()),
            wheel_enabled: Cell::new(true),
            interactive: Cell::new(true),
            last_move_ms: Cell::new(0),
        }
    }
}

impl Drop for VideoSurfaceComponent {
    fn drop(&mut self) {
        self.engine.unregister_frame_waker(self.waker_id);
    }
}

impl NativeComponent for VideoSurfaceComponent {
    fn draw(&self, dc: &ID2D1DeviceContext, size: (f32, f32)) {
        if !(size.0.is_finite() && size.1.is_finite() && size.0 > 0.0 && size.1 > 0.0) {
            return;
        }

        let (mut dpi_x, mut dpi_y) = (96.0_f32, 96.0_f32);
        // SAFETY: COM getter on the live Direct2D context passed by NSH for this frame.
        unsafe {
            dc.GetDpi(&mut dpi_x, &mut dpi_y);
        }
        let scale_x = if dpi_x.is_finite() && dpi_x > 0.0 {
            (dpi_x / 96.0).max(0.5)
        } else {
            1.0
        };
        let scale_y = if dpi_y.is_finite() && dpi_y > 0.0 {
            (dpi_y / 96.0).max(0.5)
        } else {
            1.0
        };

        let phys_w = (size.0 * scale_x).round().max(1.0);
        let phys_h = (size.1 * scale_y).round().max(1.0);
        let phys_w_u32 = phys_w as u32;
        let phys_h_u32 = phys_h as u32;

        let Ok(mut cache) = self.gpu.try_borrow_mut() else {
            return;
        };
        if !cache.sync_device(dc) {
            return;
        }

        let mut prev_transform = Matrix3x2::default();
        // SAFETY: Saving and configuring Direct2D context state inside NSH's active draw pass.
        let (prev_aa, prev_blend) = unsafe {
            dc.GetTransform(&mut prev_transform);
            let prev_aa = dc.GetAntialiasMode();
            let prev_blend = dc.GetPrimitiveBlend();
            let px_xform = pixel_transform(&prev_transform, scale_x, scale_y);
            dc.SetTransform(&px_xform);
            dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
            (prev_aa, prev_blend)
        };

        // Never call `dc.Clear`: NSH owns the render target and clip stack. Fill exact bounds.
        if let Some(brush) = cache.black_brush.as_ref() {
            let full = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: phys_w,
                bottom: phys_h,
            };
            // SAFETY: Drawing inside NSH's active Direct2D draw pass with a brush owned by `dc`.
            unsafe {
                dc.FillRectangle(&full, brush);
            }
        }

        self.engine.render_and_borrow_frame_for_surface(
            self.waker_id,
            phys_w_u32,
            phys_h_u32,
            |maybe_frame| {
                let Some(frame) = maybe_frame else {
                    return;
                };
                if frame.width == 0 || frame.height == 0 {
                    return;
                }

                let needs_create =
                    cache.bitmap.is_none() || cache.bitmap_size != (frame.width, frame.height);
                if needs_create {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_IGNORE,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        ..Default::default()
                    };
                    // SAFETY: `frame.bgra` holds `frame.height` rows of `frame.stride` bytes.
                    let created = unsafe {
                        dc.CreateBitmap(
                            D2D_SIZE_U {
                                width: frame.width,
                                height: frame.height,
                            },
                            Some(frame.bgra.as_ptr().cast()),
                            frame.stride,
                            &props,
                        )
                    };
                    match created {
                        Ok(bmp) => {
                            cache.bitmap = Some(bmp);
                            cache.bitmap_size = (frame.width, frame.height);
                            cache.uploaded_generation = frame.generation;
                        }
                        Err(err) => {
                            log::warn!("video surface: CreateBitmap failed: {err}");
                            cache.bitmap = None;
                            cache.bitmap_size = (0, 0);
                            cache.uploaded_generation = 0;
                            return;
                        }
                    }
                } else if cache.uploaded_generation != frame.generation
                    && let Some(bmp) = cache.bitmap.as_ref()
                {
                    // SAFETY: `frame.bgra` matches `bmp` dimensions (`width x height`, `stride`).
                    let copied = unsafe {
                        bmp.CopyFromMemory(None, frame.bgra.as_ptr().cast(), frame.stride)
                    };
                    if let Err(err) = copied {
                        log::warn!("video surface: CopyFromMemory failed: {err}");
                        cache.bitmap = None;
                        cache.bitmap_size = (0, 0);
                        cache.uploaded_generation = 0;
                        return;
                    }
                    cache.uploaded_generation = frame.generation;
                }

                if let Some(bmp) = cache.bitmap.as_ref() {
                    let dest = aspect_fit_rect(phys_w, phys_h, frame.width, frame.height);
                    // SAFETY: Active Direct2D draw pass with live bitmap owned by `dc`.
                    unsafe {
                        dc.DrawBitmap(
                            bmp,
                            Some(std::ptr::from_ref(&dest)),
                            1.0,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            None,
                            None,
                        );
                    }
                }
            },
        );

        // SAFETY: Restoring the exact Direct2D context state NSH held prior to `draw`.
        unsafe {
            dc.SetTransform(&prev_transform);
            dc.SetAntialiasMode(prev_aa);
            dc.SetPrimitiveBlend(prev_blend);
        }
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        match name {
            "wheelEnabled" => {
                let enabled = value.and_then(JsonValue::as_bool).unwrap_or(true);
                self.wheel_enabled.set(enabled);
            }
            "interactive" => {
                let enabled = value.and_then(JsonValue::as_bool).unwrap_or(true);
                self.interactive.set(enabled);
            }
            _ => {}
        }
    }

    fn hit(&self, _x: f32, _y: f32, size: (f32, f32)) -> bool {
        self.interactive.get() && size.0 > 0.0 && size.1 > 0.0
    }

    fn pointer(&mut self, event: &Pointer) -> bool {
        if !self.interactive.get() {
            return false;
        }
        match event.kind {
            PointerKind::Down => {
                if !matches!(event.button, Some(MouseButton::Left) | None) {
                    return false;
                }
                if event.clicks >= 2 {
                    (self.on_interaction)(VideoSurfaceInteraction::DoubleClick);
                } else {
                    (self.on_interaction)(VideoSurfaceInteraction::Click);
                }
                true
            }
            PointerKind::Move => {
                let now = tick_ms();
                let prev = self.last_move_ms.get();
                if now.wrapping_sub(prev) >= POINTER_MOVE_THROTTLE_MS {
                    self.last_move_ms.set(now);
                    (self.on_interaction)(VideoSurfaceInteraction::PointerMove);
                }
                true
            }
            PointerKind::Up | PointerKind::Cancel | PointerKind::Leave => true,
            _ => false,
        }
    }

    fn wheel(&mut self, event: &Wheel) -> bool {
        if !self.interactive.get() || !self.wheel_enabled.get() {
            return false;
        }
        (self.on_interaction)(VideoSurfaceInteraction::Wheel {
            notches_y: event.notches_y,
            dy: event.dy,
            shift: event.shift,
            ctrl: event.ctrl,
        });
        true
    }

    fn cursor(&self, _x: f32, _y: f32) -> Option<Cursor> {
        self.interactive.get().then_some(Cursor::Pointer)
    }
}

/// Builds the Direct2D transform mapping local physical pixels `(px, py)` through
/// `(1 / scale_x, 1 / scale_y)` into local DIPs before applying NSH's world transform `prev`.
fn pixel_transform(prev: &Matrix3x2, scale_x: f32, scale_y: f32) -> Matrix3x2 {
    Matrix3x2 {
        M11: prev.M11 / scale_x,
        M12: prev.M12 / scale_x,
        M21: prev.M21 / scale_y,
        M22: prev.M22 / scale_y,
        M31: prev.M31,
        M32: prev.M32,
    }
}

/// Computes a centered aspect-ratio-preserving destination rectangle inside `(view_w, view_h)`.
pub(crate) fn aspect_fit_rect(view_w: f32, view_h: f32, frame_w: u32, frame_h: u32) -> D2D_RECT_F {
    let fw = (frame_w.max(1)) as f32;
    let fh = (frame_h.max(1)) as f32;
    let scale = (view_w / fw).min(view_h / fh);
    let draw_w = (fw * scale).min(view_w);
    let draw_h = (fh * scale).min(view_h);
    let left = ((view_w - draw_w) * 0.5).max(0.0);
    let top = ((view_h - draw_h) * 0.5).max(0.0);
    D2D_RECT_F {
        left,
        top,
        right: left + draw_w,
        bottom: top + draw_h,
    }
}

fn tick_ms() -> u32 {
    // SAFETY: Plain Win32 uptime query returning milliseconds.
    unsafe { GetTickCount() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_fit_centers_letterbox_and_pillarbox_frames() {
        let wide = aspect_fit_rect(1000.0, 1000.0, 1920, 1080);
        assert!((wide.left - 0.0).abs() < 0.01);
        assert!((wide.right - 1000.0).abs() < 0.01);
        assert!(((wide.bottom - wide.top) - 562.5).abs() < 0.1);

        let tall = aspect_fit_rect(1600.0, 900.0, 1080, 1920);
        assert!((tall.top - 0.0).abs() < 0.01);
        assert!((tall.bottom - 900.0).abs() < 0.01);
        assert!(((tall.right - tall.left) - 506.25).abs() < 0.1);
    }
}

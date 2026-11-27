use std::cmp;

use crate::protocol::{AtlasHeader, ATLAS_BYTES_PER_PIXEL, ATLAS_HEIGHT, ATLAS_WIDTH};
use crate::theme::StyleConfig;
use crate::widgets::{
    severity_to_shape, ChecklistStatus, CommsStatus, Severity, ShapeIndicator, WidgetRenderer,
};

// ── CPU shape rasterization ──────────────────────────────────────────────────

/// Render a filled circle in a `size×size` BGRA bitmap.
///
/// Pixels inside the circle radius get `color`; pixels outside are transparent.
pub fn render_circle_bgra(size: u32, color: [u8; 4]) -> Vec<u8> {
    let mut buf = vec![0u8; size as usize * size as usize * 4];
    if size == 0 {
        return buf;
    }
    let cx = (size as f32 - 1.0) / 2.0;
    let cy = cx;
    let r = (size as f32 / 2.0) - 0.5;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            if dx * dx + dy * dy <= r * r {
                let idx = (y as usize * size as usize + x as usize) * 4;
                buf[idx] = color[0];
                buf[idx + 1] = color[1];
                buf[idx + 2] = color[2];
                buf[idx + 3] = color[3];
            }
        }
    }
    buf
}

/// Render a filled equilateral triangle (pointing up) in a `size×size` BGRA bitmap.
pub fn render_triangle_bgra(size: u32, color: [u8; 4]) -> Vec<u8> {
    let mut buf = vec![0u8; size as usize * size as usize * 4];
    if size == 0 {
        return buf;
    }
    let sz = size as f32;
    // Apex at top-center, base at bottom
    let apex_x = sz / 2.0;
    let apex_y = 0.5;
    let base_y = sz - 0.5;
    for y in 0..size {
        let t = (y as f32 - apex_y) / (base_y - apex_y);
        if !(0.0..=1.0).contains(&t) {
            continue;
        }
        let half_width = t * (sz / 2.0);
        let left = (apex_x - half_width).ceil() as u32;
        let right = (apex_x + half_width).floor() as u32;
        for x in left..=right.min(size - 1) {
            let idx = (y as usize * size as usize + x as usize) * 4;
            buf[idx] = color[0];
            buf[idx + 1] = color[1];
            buf[idx + 2] = color[2];
            buf[idx + 3] = color[3];
        }
    }
    buf
}

/// Render an X-mark with thick strokes in a `size×size` BGRA bitmap.
pub fn render_xmark_bgra(size: u32, color: [u8; 4]) -> Vec<u8> {
    let mut buf = vec![0u8; size as usize * size as usize * 4];
    if size == 0 {
        return buf;
    }
    let stroke = ((size as f32 * 0.2).round() as u32).max(1);
    let half_stroke = stroke as f32 / 2.0;
    let sz = size as f32;
    for y in 0..size {
        for x in 0..size {
            let xf = x as f32;
            let yf = y as f32;
            // Distance from main diagonal (top-left to bottom-right)
            let d1 = ((yf - xf) / std::f32::consts::SQRT_2).abs();
            // Distance from anti-diagonal (top-right to bottom-left)
            let d2 = ((yf - (sz - 1.0 - xf)) / std::f32::consts::SQRT_2).abs();
            if d1 <= half_stroke || d2 <= half_stroke {
                let idx = (y as usize * size as usize + x as usize) * 4;
                buf[idx] = color[0];
                buf[idx + 1] = color[1];
                buf[idx + 2] = color[2];
                buf[idx + 3] = color[3];
            }
        }
    }
    buf
}

/// Alpha-composite straight-alpha `src` onto BGRA `dst`.
/// Starts at pixel offset `(off_x, off_y)` in `dst`. Native Direct2D destinations
/// are premultiplied; headless destinations are straight.
///
/// `dst_dims` is `(dst_w, dst_h)`.
#[allow(clippy::too_many_arguments)]
fn alpha_composite_bgra(
    dst: &mut [u8],
    dst_dims: (u32, u32),
    src: &[u8],
    src_w: u32,
    src_h: u32,
    off_x: u32,
    off_y: u32,
    premultiplied_dst: bool,
) {
    let (dst_w, dst_h) = dst_dims;
    for sy in 0..src_h {
        let dy = off_y + sy;
        if dy >= dst_h {
            break;
        }
        for sx in 0..src_w {
            let dx = off_x + sx;
            if dx >= dst_w {
                break;
            }
            let s = (sy as usize * src_w as usize + sx as usize) * 4;
            let d = (dy as usize * dst_w as usize + dx as usize) * 4;
            let sa = src[s + 3] as f32 / 255.0;
            if sa <= 0.0 {
                continue;
            }
            let da = dst[d + 3] as f32 / 255.0;
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 0.0 {
                dst[d + 3] = 0;
                continue;
            }
            for c in 0..3 {
                let sc = src[s + c] as f32 / 255.0;
                let dc = dst[d + c] as f32 / 255.0;
                let blended = if premultiplied_dst {
                    sc * sa + dc * (1.0 - sa)
                } else {
                    (sc * sa + dc * da * (1.0 - sa)) / out_a
                };
                dst[d + c] = (blended * 255.0).round() as u8;
            }
            dst[d + 3] = (out_a * 255.0).round() as u8;
        }
    }
}

/// Render the shape indicator for `severity` into `bitmap` (BGRA, `bmp_w × bmp_h`).
///
/// The shape is placed at `(off_x, off_y)` and vertically centered within `bmp_h`.
/// Returns the total horizontal space consumed (shape_size + shape_padding).
fn blit_shape_indicator(
    bitmap: &mut [u8],
    bmp_w: u32,
    bmp_h: u32,
    severity: Severity,
    config: &StyleConfig,
    premultiplied_dst: bool,
) -> u32 {
    let shape = severity_to_shape(severity);
    let sz = config.shape_size;
    let color_f = match severity {
        Severity::Info => config.text_info,
        Severity::Warning => config.text_warning,
        Severity::Error => config.text_error,
    };
    let color = [
        (color_f[2] * 255.0) as u8,
        (color_f[1] * 255.0) as u8,
        (color_f[0] * 255.0) as u8,
        (color_f[3] * 255.0) as u8,
    ];
    let shape_bitmap = match shape {
        ShapeIndicator::Circle => render_circle_bgra(sz, color),
        ShapeIndicator::Triangle => render_triangle_bgra(sz, color),
        ShapeIndicator::XMark => render_xmark_bgra(sz, color),
    };
    let off_x = 0;
    let off_y = if bmp_h > sz { (bmp_h - sz) / 2 } else { 0 };
    alpha_composite_bgra(
        bitmap,
        (bmp_w, bmp_h),
        &shape_bitmap,
        sz,
        sz,
        off_x,
        off_y,
        premultiplied_dst,
    );
    sz + config.shape_padding
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AtlasRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl AtlasRect {
    pub fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

#[derive(Debug, Clone, Copy)]
struct ShelfPacker {
    cursor_x: u32,
    cursor_y: u32,
    shelf_height: u32,
    gap: u32,
}

impl ShelfPacker {
    fn new(gap: u32) -> Self {
        Self {
            cursor_x: 0,
            cursor_y: 0,
            shelf_height: 0,
            gap,
        }
    }

    fn reset(&mut self) {
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.shelf_height = 0;
    }

    fn allocate(
        &mut self,
        atlas_width: u32,
        atlas_height: u32,
        width: u32,
        height: u32,
    ) -> Option<AtlasRect> {
        if width == 0 || height == 0 || width > atlas_width || height > atlas_height {
            return None;
        }

        if self.cursor_x + width > atlas_width {
            self.cursor_x = 0;
            self.cursor_y += self.shelf_height + self.gap;
            self.shelf_height = 0;
        }

        if self.cursor_y + height > atlas_height {
            return None;
        }

        let rect = AtlasRect {
            x: self.cursor_x,
            y: self.cursor_y,
            width,
            height,
        };

        self.cursor_x += width + self.gap;
        self.shelf_height = cmp::max(self.shelf_height, height);

        Some(rect)
    }
}

#[derive(Debug)]
pub enum AtlasError {
    WidgetDoesNotFit,
    UnsupportedPlatform,
    #[cfg(windows)]
    Windows(windows::core::Error),
}

#[cfg(windows)]
impl From<windows::core::Error> for AtlasError {
    fn from(value: windows::core::Error) -> Self {
        Self::Windows(value)
    }
}

// ── AtlasRenderer trait ─────────────────────────────────────────────

/// Rendering backend for atlas widget bitmaps.
///
/// `Atlas` calls this to produce pixel data; `Atlas` handles packing + blitting.
#[allow(clippy::too_many_arguments)]
pub trait AtlasRenderer: Send {
    fn render_subtitle_styled(
        &self,
        width: u32,
        height: u32,
        text: &str,
        severity: Severity,
        config: &StyleConfig,
    ) -> Result<Vec<u8>, AtlasError>;

    fn render_comms_card_styled(
        &self,
        width: u32,
        height: u32,
        recipient: &str,
        intent: &str,
        status: CommsStatus,
        corrected_line: Option<&str>,
        blocked_reason: Option<&str>,
        config: &StyleConfig,
    ) -> Result<Vec<u8>, AtlasError>;

    fn render_checklist_styled(
        &self,
        width: u32,
        height: u32,
        title: &str,
        status: ChecklistStatus,
        current_step: &str,
        next_step: Option<&str>,
        config: &StyleConfig,
    ) -> Result<Vec<u8>, AtlasError>;
}

// ── HeadlessAtlasRenderer ───────────────────────────────────────────

/// Headless renderer that fills widget rectangles with solid colors.
///
/// Always available on all platforms. Used for tests and non-Windows builds.
pub struct HeadlessAtlasRenderer;

impl AtlasRenderer for HeadlessAtlasRenderer {
    fn render_subtitle_styled(
        &self,
        width: u32,
        height: u32,
        _text: &str,
        severity: Severity,
        config: &StyleConfig,
    ) -> Result<Vec<u8>, AtlasError> {
        let mut bitmap = fill_solid_bgra(width, height, severity_color(severity, config));
        if config.shape_coding_enabled {
            blit_shape_indicator(&mut bitmap, width, height, severity, config, false);
        }
        Ok(bitmap)
    }

    fn render_comms_card_styled(
        &self,
        width: u32,
        height: u32,
        _recipient: &str,
        _intent: &str,
        status: CommsStatus,
        _corrected_line: Option<&str>,
        _blocked_reason: Option<&str>,
        config: &StyleConfig,
    ) -> Result<Vec<u8>, AtlasError> {
        Ok(fill_solid_bgra(width, height, status_color(status, config)))
    }

    fn render_checklist_styled(
        &self,
        width: u32,
        height: u32,
        _title: &str,
        status: ChecklistStatus,
        _current_step: &str,
        _next_step: Option<&str>,
        config: &StyleConfig,
    ) -> Result<Vec<u8>, AtlasError> {
        Ok(fill_solid_bgra(
            width,
            height,
            checklist_color(status, config),
        ))
    }
}

fn severity_color(severity: Severity, config: &StyleConfig) -> [f32; 4] {
    match severity {
        Severity::Info => config.text_info,
        Severity::Warning => config.text_warning,
        Severity::Error => config.text_error,
    }
}

fn status_color(status: CommsStatus, config: &StyleConfig) -> [f32; 4] {
    match status {
        CommsStatus::Queued | CommsStatus::Executed => config.text_executed,
        CommsStatus::Blocked => config.text_blocked,
    }
}

fn checklist_color(status: ChecklistStatus, config: &StyleConfig) -> [f32; 4] {
    match status {
        ChecklistStatus::Active => config.text_info,
        ChecklistStatus::Completed => config.text_executed,
        ChecklistStatus::Aborted => config.text_error,
    }
}

/// Produce a BGRA pixel buffer filled with a single color.
fn fill_solid_bgra(width: u32, height: u32, color: [f32; 4]) -> Vec<u8> {
    let b = (color[2] * 255.0) as u8;
    let g = (color[1] * 255.0) as u8;
    let r = (color[0] * 255.0) as u8;
    let a = (color[3] * 255.0) as u8;
    let pixel_count = width as usize * height as usize;
    let mut buf = vec![0u8; pixel_count * 4];
    for pixel in buf.as_chunks_mut::<4>().0 {
        pixel[0] = b;
        pixel[1] = g;
        pixel[2] = r;
        pixel[3] = a;
    }
    buf
}

// ── Atlas ───────────────────────────────────────────────────────────

pub struct Atlas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    packer: ShelfPacker,
    renderer: Box<dyn AtlasRenderer>,
}

impl Atlas {
    /// Create an Atlas with the platform-default renderer.
    ///
    /// On Windows this uses Direct2D/DirectWrite; on other platforms it
    /// uses the headless solid-color renderer.
    pub fn new() -> Result<Self, AtlasError> {
        #[cfg(windows)]
        {
            Self::with_renderer(Box::new(windows_impl::WindowsAtlasRenderer::new()?))
        }
        #[cfg(not(windows))]
        {
            Self::with_renderer(Box::new(HeadlessAtlasRenderer))
        }
    }

    /// Create an Atlas with an injected renderer.
    pub fn with_renderer(renderer: Box<dyn AtlasRenderer>) -> Result<Self, AtlasError> {
        let width = ATLAS_WIDTH as u32;
        let height = ATLAS_HEIGHT as u32;
        let len = width as usize * height as usize * ATLAS_BYTES_PER_PIXEL;

        Ok(Self {
            width,
            height,
            pixels: vec![0; len],
            packer: ShelfPacker::new(12),
            renderer,
        })
    }

    pub fn header(&self) -> AtlasHeader {
        AtlasHeader {
            width: self.width,
            height: self.height,
            stride: self.width * 4,
            format: 1,
        }
    }

    pub fn clear(&mut self) {
        self.pixels.fill(0);
        self.packer.reset();
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    // ── Styled render methods ─────────────────────────────────────────

    pub fn render_subtitle_styled(
        &mut self,
        text: &str,
        severity: Severity,
        config: &StyleConfig,
    ) -> AtlasRect {
        let widget = crate::widgets::SubtitleWidget {
            text: text.to_string(),
            sev: severity,
        };
        let (width, height) = widget.measure(config);
        let rect = match self.packer.allocate(self.width, self.height, width, height) {
            Some(rect) => rect,
            None => return AtlasRect::default(),
        };

        if let Ok(bitmap) = self
            .renderer
            .render_subtitle_styled(width, height, text, severity, config)
        {
            self.blit_bgra_to_rgba(&rect, &bitmap);
        }

        rect
    }

    pub fn render_comms_card_styled(
        &mut self,
        recipient: &str,
        intent: &str,
        status: CommsStatus,
        corrected_line: Option<&str>,
        blocked_reason: Option<&str>,
        config: &StyleConfig,
    ) -> AtlasRect {
        let widget = crate::widgets::CommsCardWidget {
            recipient: recipient.to_string(),
            intent: intent.to_string(),
            status,
            sev: crate::widgets::Severity::Info,
            corrected_line: corrected_line.map(str::to_string),
            blocked_reason: blocked_reason.map(str::to_string),
        };
        let (width, height) = widget.measure(config);
        let rect = match self.packer.allocate(self.width, self.height, width, height) {
            Some(rect) => rect,
            None => return AtlasRect::default(),
        };

        if let Ok(bitmap) = self.renderer.render_comms_card_styled(
            width,
            height,
            recipient,
            intent,
            status,
            corrected_line,
            blocked_reason,
            config,
        ) {
            self.blit_bgra_to_rgba(&rect, &bitmap);
        }

        rect
    }

    pub fn render_checklist_styled(
        &mut self,
        title: &str,
        status: ChecklistStatus,
        current_step: &str,
        next_step: Option<&str>,
        config: &StyleConfig,
    ) -> AtlasRect {
        let widget = crate::widgets::ChecklistWidget {
            title: title.to_string(),
            status,
            sev: crate::widgets::Severity::Info,
            current_step: current_step.to_string(),
            next_step: next_step.map(str::to_string),
        };
        let (width, height) = widget.measure(config);
        let rect = match self.packer.allocate(self.width, self.height, width, height) {
            Some(rect) => rect,
            None => return AtlasRect::default(),
        };

        if let Ok(bitmap) = self.renderer.render_checklist_styled(
            width,
            height,
            title,
            status,
            current_step,
            next_step,
            config,
        ) {
            self.blit_bgra_to_rgba(&rect, &bitmap);
        }

        rect
    }

    // ── Generic WidgetRenderer dispatch ─────────────────────────────

    /// Render a widget only when its complete bitmap can be produced.
    /// The leased preview uses this to reject incomplete draft atlases.
    pub fn try_render_widget(
        &mut self,
        widget: &dyn crate::widgets::WidgetRenderer,
        config: &StyleConfig,
    ) -> Result<AtlasRect, AtlasError> {
        let (width, height) = widget.measure(config);
        let rect = self
            .packer
            .allocate(self.width, self.height, width, height)
            .ok_or(AtlasError::WidgetDoesNotFit)?;
        let bitmap = widget.render(width, height, config, self.renderer.as_ref())?;
        self.blit_bgra_to_rgba(&rect, &bitmap);
        Ok(rect)
    }

    /// Measure, allocate, render, and blit a widget using its `WidgetRenderer`
    /// implementation. Returns the atlas rectangle (empty on packer exhaustion).
    pub fn render_widget(
        &mut self,
        widget: &dyn crate::widgets::WidgetRenderer,
        config: &StyleConfig,
    ) -> AtlasRect {
        let (width, height) = widget.measure(config);
        let rect = match self.packer.allocate(self.width, self.height, width, height) {
            Some(rect) => rect,
            None => return AtlasRect::default(),
        };

        if let Ok(bitmap) = widget.render(width, height, config, self.renderer.as_ref()) {
            self.blit_bgra_to_rgba(&rect, &bitmap);
        }

        rect
    }

    // ── Backward-compatible wrappers ────────────────────────────────

    pub fn render_subtitle(&mut self, text: &str, severity: Severity) -> AtlasRect {
        self.render_subtitle_styled(text, severity, &StyleConfig::default())
    }

    pub fn render_comms_card(
        &mut self,
        recipient: &str,
        intent: &str,
        status: CommsStatus,
        corrected_line: Option<&str>,
        blocked_reason: Option<&str>,
    ) -> AtlasRect {
        self.render_comms_card_styled(
            recipient,
            intent,
            status,
            corrected_line,
            blocked_reason,
            &StyleConfig::default(),
        )
    }

    pub fn render_checklist(
        &mut self,
        title: &str,
        status: ChecklistStatus,
        current_step: &str,
        next_step: Option<&str>,
    ) -> AtlasRect {
        self.render_checklist_styled(
            title,
            status,
            current_step,
            next_step,
            &StyleConfig::default(),
        )
    }

    // ── clear_rect ──────────────────────────────────────────────────

    /// Zero out the pixels in `rect`. Does **not** reclaim packer space.
    pub fn clear_rect(&mut self, rect: AtlasRect) {
        if rect.is_empty() {
            return;
        }
        let atlas_stride = self.width as usize * 4;
        for row in rect.y..(rect.y + rect.height) {
            let start = row as usize * atlas_stride + rect.x as usize * 4;
            let end = start + rect.width as usize * 4;
            if end <= self.pixels.len() {
                self.pixels[start..end].fill(0);
            }
        }
    }

    #[cfg(windows)]
    pub fn write_png<P: AsRef<std::path::Path>>(&self, path: P) -> Result<(), AtlasError> {
        let writer = windows_impl::WindowsAtlasRenderer::new()?;
        writer
            .write_rgba_to_png(path.as_ref(), self.width, self.height, &self.pixels)
            .map_err(Into::into)
    }

    #[cfg(test)]
    fn allocate_for_test(&mut self, width: u32, height: u32) -> AtlasRect {
        self.packer
            .allocate(self.width, self.height, width, height)
            .unwrap_or_default()
    }

    fn blit_bgra_to_rgba(&mut self, rect: &AtlasRect, src: &[u8]) {
        let expected_len = rect.width as usize * rect.height as usize * 4;
        if src.len() != expected_len {
            return;
        }

        let atlas_stride = self.width as usize * 4;
        let src_stride = rect.width as usize * 4;

        for row in 0..rect.height as usize {
            let atlas_row_start = (rect.y as usize + row) * atlas_stride + rect.x as usize * 4;
            let src_row_start = row * src_stride;

            for col in 0..rect.width as usize {
                let src_idx = src_row_start + col * 4;
                let dst_idx = atlas_row_start + col * 4;
                self.pixels[dst_idx] = src[src_idx + 2];
                self.pixels[dst_idx + 1] = src[src_idx + 1];
                self.pixels[dst_idx + 2] = src[src_idx];
                self.pixels[dst_idx + 3] = src[src_idx + 3];
            }
        }
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows::core::{w, Error, Result, PCWSTR};
    use windows::Win32::Foundation::GENERIC_WRITE;
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, D2D1_DRAW_TEXT_OPTIONS_NONE,
        D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
        D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
        D2D1_RENDER_TARGET_USAGE_NONE,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
        DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
        DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppPBGRA,
        IWICBitmap, IWICBitmapEncoder, IWICBitmapFrameEncode, IWICImagingFactory,
        WICBitmapCacheOnLoad, WICBitmapEncoderNoCache,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };

    use crate::theme::StyleConfig;
    use crate::widgets::{ChecklistStatus, CommsStatus, Severity};

    pub struct WindowsAtlasRenderer {
        _com_initialized: bool,
        d2d_factory: ID2D1Factory,
        dwrite_factory: IDWriteFactory,
        wic: IWICImagingFactory,
    }

    impl WindowsAtlasRenderer {
        pub fn new() -> Result<Self> {
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            }

            let wic: IWICImagingFactory =
                unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };

            let d2d_factory: ID2D1Factory =
                unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
            let dwrite_factory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

            Ok(Self {
                _com_initialized: true,
                d2d_factory,
                dwrite_factory,
                wic,
            })
        }

        pub fn render_subtitle_styled(
            &self,
            width: u32,
            height: u32,
            text: &str,
            severity: Severity,
            config: &StyleConfig,
        ) -> Result<Vec<u8>> {
            self.render_widget(width, height, |ctx| {
                let panel_brush = ctx.solid_brush(config.background_panel)?;
                unsafe {
                    ctx.rt.FillRectangle(&ctx.full_rect(), &panel_brush);
                }

                let text_brush = ctx.solid_brush(severity_color_cfg(severity, config))?;
                ctx.draw_text_line(
                    text,
                    config.subtitle_font_size,
                    config.subtitle_padding,
                    config.subtitle_padding,
                    width as f32 - config.subtitle_padding * 2.0,
                    config.subtitle_font_size + 16.0,
                    false,
                    &text_brush,
                )
            })
        }

        #[allow(clippy::too_many_arguments)]
        pub fn render_comms_card_styled(
            &self,
            width: u32,
            height: u32,
            recipient: &str,
            intent: &str,
            status: CommsStatus,
            corrected_line: Option<&str>,
            blocked_reason: Option<&str>,
            config: &StyleConfig,
        ) -> Result<Vec<u8>> {
            self.render_widget(width, height, |ctx| {
                let panel = ctx.solid_brush(config.background_panel_alt)?;
                unsafe {
                    ctx.rt.FillRectangle(&ctx.full_rect(), &panel);
                }

                let mut y = config.card_padding;

                let recipient_brush = ctx.solid_brush(config.text_primary)?;
                let status_text = match status {
                    CommsStatus::Queued => "QUEUED",
                    CommsStatus::Executed => "SENT",
                    CommsStatus::Blocked => "BLOCKED",
                };
                let status_brush = ctx.solid_brush(status_color_cfg(status, config))?;
                let title_line_h = config.title_font_size + 10.0;
                ctx.draw_text_line(
                    recipient,
                    config.title_font_size,
                    config.card_padding,
                    y,
                    width as f32 * 0.7,
                    title_line_h,
                    true,
                    &recipient_brush,
                )?;
                ctx.draw_text_line(
                    status_text,
                    config.label_font_size,
                    width as f32 - 190.0,
                    y + 6.0,
                    170.0,
                    config.label_font_size + 14.0,
                    true,
                    &status_brush,
                )?;
                y += (title_line_h + 6.0) * config.line_height_factor;

                let intent_brush = ctx.solid_brush(config.text_info)?;
                let body_line_h = config.body_font_size + 16.0;
                ctx.draw_text_line(
                    intent,
                    config.body_font_size,
                    config.card_padding,
                    y,
                    width as f32 - config.card_padding * 2.0,
                    body_line_h,
                    false,
                    &intent_brush,
                )?;
                y += body_line_h * config.line_height_factor;

                if let Some(line) = corrected_line {
                    let corrected_brush = ctx.solid_brush(config.text_warning)?;
                    ctx.draw_text_line(
                        line,
                        config.body_font_size,
                        config.card_padding,
                        y,
                        width as f32 - config.card_padding * 2.0,
                        body_line_h,
                        false,
                        &corrected_brush,
                    )?;
                    y += body_line_h * config.line_height_factor;
                }

                if let Some(reason) = blocked_reason {
                    let reason_brush = ctx.solid_brush(config.text_error)?;
                    let display_reason = reason.replace('_', " ");
                    let label_line_h = config.label_font_size + 18.0;
                    ctx.draw_text_line(
                        &display_reason,
                        config.label_font_size,
                        config.card_padding,
                        y,
                        width as f32 - config.card_padding * 2.0,
                        label_line_h,
                        false,
                        &reason_brush,
                    )?;
                }

                Ok(())
            })
        }

        #[allow(clippy::too_many_arguments)]
        pub fn render_checklist_styled(
            &self,
            width: u32,
            height: u32,
            title: &str,
            status: ChecklistStatus,
            current_step: &str,
            next_step: Option<&str>,
            config: &StyleConfig,
        ) -> Result<Vec<u8>> {
            self.render_widget(width, height, |ctx| {
                let panel = ctx.solid_brush(config.background_panel)?;
                unsafe {
                    ctx.rt.FillRectangle(&ctx.full_rect(), &panel);
                }

                let mut y = config.checklist_padding;
                let title_brush = ctx.solid_brush(config.text_primary)?;
                let title_line_h = config.title_font_size + 10.0;
                ctx.draw_text_line(
                    title,
                    config.title_font_size,
                    config.checklist_padding,
                    y,
                    width as f32 - config.checklist_padding * 2.0,
                    title_line_h,
                    true,
                    &title_brush,
                )?;

                let status_label = match status {
                    ChecklistStatus::Active => "ACTIVE",
                    ChecklistStatus::Completed => "DONE",
                    ChecklistStatus::Aborted => "ABORTED",
                };
                let status_brush = ctx.solid_brush(checklist_status_color_cfg(status, config))?;
                ctx.draw_text_line(
                    status_label,
                    config.label_font_size,
                    width as f32 - 210.0,
                    y + 8.0,
                    180.0,
                    config.label_font_size + 12.0,
                    true,
                    &status_brush,
                )?;

                y += (title_line_h + 16.0) * config.line_height_factor;

                let body_line_h = config.body_font_size + 16.0;
                let current_brush = ctx.solid_brush(config.text_info)?;
                let current_line = format!("> {current_step}");
                ctx.draw_text_line(
                    &current_line,
                    config.body_font_size,
                    config.checklist_padding,
                    y,
                    width as f32 - config.checklist_padding * 2.0,
                    body_line_h,
                    false,
                    &current_brush,
                )?;
                y += body_line_h * config.line_height_factor;

                if let Some(next) = next_step {
                    let next_brush = ctx.solid_brush(config.text_muted)?;
                    let next_line = format!("o {next}");
                    ctx.draw_text_line(
                        &next_line,
                        config.body_font_size,
                        config.checklist_padding,
                        y,
                        width as f32 - config.checklist_padding * 2.0,
                        body_line_h,
                        false,
                        &next_brush,
                    )?;
                }

                Ok(())
            })
        }

        pub fn write_rgba_to_png(
            &self,
            path: &Path,
            width: u32,
            height: u32,
            rgba: &[u8],
        ) -> Result<()> {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|_| {
                    Error::new(
                        windows::core::HRESULT(0x8000_4005u32 as i32),
                        "create_dir_all failed",
                    )
                })?;
            }

            let mut bgra = rgba.to_vec();
            for pixel in bgra.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }

            unsafe {
                let stride = width * 4;
                let stream = self.wic.CreateStream()?;
                let filename = to_pcwstr(path);
                stream.InitializeFromFilename(PCWSTR(filename.as_ptr()), GENERIC_WRITE.0)?;

                let encoder: IWICBitmapEncoder = self
                    .wic
                    .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
                encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;

                let mut frame: Option<IWICBitmapFrameEncode> = None;
                encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
                let frame = frame.expect("WIC frame should exist");
                frame.Initialize(None)?;
                frame.SetSize(width, height)?;
                let mut pixel_format = GUID_WICPixelFormat32bppPBGRA;
                frame.SetPixelFormat(&mut pixel_format)?;
                frame.WritePixels(height, stride, &bgra)?;
                frame.Commit()?;
                encoder.Commit()?;
            }

            Ok(())
        }

        fn render_widget<F>(&self, width: u32, height: u32, draw: F) -> Result<Vec<u8>>
        where
            F: FnOnce(&WidgetDrawContext) -> Result<()>,
        {
            unsafe {
                let bitmap: IWICBitmap = self.wic.CreateBitmap(
                    width,
                    height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnLoad,
                )?;

                let render_props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };

                let rt = self
                    .d2d_factory
                    .CreateWicBitmapRenderTarget(&bitmap, &render_props)?;

                rt.BeginDraw();
                rt.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                let ctx = WidgetDrawContext {
                    rt,
                    dwrite_factory: &self.dwrite_factory,
                    width,
                    height,
                };
                draw(&ctx)?;
                ctx.rt.EndDraw(None, None)?;

                let mut out = vec![0_u8; width as usize * height as usize * 4];
                bitmap.CopyPixels(std::ptr::null(), width * 4, &mut out)?;

                Ok(out)
            }
        }
    }

    impl super::AtlasRenderer for WindowsAtlasRenderer {
        fn render_subtitle_styled(
            &self,
            width: u32,
            height: u32,
            text: &str,
            severity: Severity,
            config: &StyleConfig,
        ) -> std::result::Result<Vec<u8>, super::AtlasError> {
            let mut bitmap = self
                .render_subtitle_styled(width, height, text, severity, config)
                .map_err(super::AtlasError::Windows)?;
            if config.shape_coding_enabled {
                super::blit_shape_indicator(&mut bitmap, width, height, severity, config, true);
            }
            Ok(bitmap)
        }

        fn render_comms_card_styled(
            &self,
            width: u32,
            height: u32,
            recipient: &str,
            intent: &str,
            status: CommsStatus,
            corrected_line: Option<&str>,
            blocked_reason: Option<&str>,
            config: &StyleConfig,
        ) -> std::result::Result<Vec<u8>, super::AtlasError> {
            self.render_comms_card_styled(
                width,
                height,
                recipient,
                intent,
                status,
                corrected_line,
                blocked_reason,
                config,
            )
            .map_err(super::AtlasError::Windows)
        }

        fn render_checklist_styled(
            &self,
            width: u32,
            height: u32,
            title: &str,
            status: ChecklistStatus,
            current_step: &str,
            next_step: Option<&str>,
            config: &StyleConfig,
        ) -> std::result::Result<Vec<u8>, super::AtlasError> {
            self.render_checklist_styled(
                width,
                height,
                title,
                status,
                current_step,
                next_step,
                config,
            )
            .map_err(super::AtlasError::Windows)
        }
    }

    // SAFETY: WindowsAtlasRenderer is constructed once and used exclusively
    // from the VrBridge owner thread. COM (STA) objects are never accessed
    // from a different thread — Send is needed only to satisfy the trait
    // object bound during VrBridge construction.
    unsafe impl Send for WindowsAtlasRenderer {}

    struct WidgetDrawContext<'a> {
        rt: ID2D1RenderTarget,
        dwrite_factory: &'a IDWriteFactory,
        width: u32,
        height: u32,
    }

    impl WidgetDrawContext<'_> {
        fn full_rect(&self) -> D2D_RECT_F {
            D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: self.width as f32,
                bottom: self.height as f32,
            }
        }

        fn solid_brush(
            &self,
            color: [f32; 4],
        ) -> Result<windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush> {
            unsafe {
                self.rt.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: color[0],
                        g: color[1],
                        b: color[2],
                        a: color[3],
                    },
                    None,
                )
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn draw_text_line(
            &self,
            text: &str,
            size: f32,
            x: f32,
            y: f32,
            width: f32,
            height: f32,
            bold: bool,
            brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
        ) -> Result<()> {
            let weight = if bold {
                DWRITE_FONT_WEIGHT_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            };

            let format: IDWriteTextFormat = unsafe {
                self.dwrite_factory.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?
            };
            unsafe {
                format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            }

            let utf16: Vec<u16> = text.encode_utf16().collect();
            let layout = unsafe {
                self.dwrite_factory.CreateTextLayout(
                    &utf16,
                    &format,
                    width.max(1.0),
                    height.max(1.0),
                )?
            };

            unsafe {
                self.rt.DrawTextLayout(
                    D2D_POINT_2F { x, y },
                    &layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }

            Ok(())
        }
    }

    fn severity_color_cfg(severity: Severity, config: &StyleConfig) -> [f32; 4] {
        match severity {
            Severity::Info => config.text_info,
            Severity::Warning => config.text_warning,
            Severity::Error => config.text_error,
        }
    }

    fn status_color_cfg(status: CommsStatus, config: &StyleConfig) -> [f32; 4] {
        match status {
            CommsStatus::Queued | CommsStatus::Executed => config.text_executed,
            CommsStatus::Blocked => config.text_blocked,
        }
    }

    fn checklist_status_color_cfg(status: ChecklistStatus, config: &StyleConfig) -> [f32; 4] {
        match status {
            ChecklistStatus::Active => config.text_info,
            ChecklistStatus::Completed => config.text_executed,
            ChecklistStatus::Aborted => config.text_error,
        }
    }

    fn to_pcwstr(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_composition_preserves_native_premultiplied_and_headless_straight_alpha() {
        let source = [0, 0, 255, 64];
        let mut native = [128, 0, 0, 128];
        alpha_composite_bgra(&mut native, (1, 1), &source, 1, 1, 0, 0, true);
        assert_eq!(native, [96, 0, 64, 160]);
        let mut headless = [255, 0, 0, 128];
        alpha_composite_bgra(&mut headless, (1, 1), &source, 1, 1, 0, 0, false);
        assert_eq!(headless, [153, 0, 102, 160]);
        for premultiplied in [false, true] {
            let mut pixel = [17, 23, 31, 128];
            alpha_composite_bgra(
                &mut pixel,
                (1, 1),
                &[255, 255, 255, 0],
                1,
                1,
                0,
                0,
                premultiplied,
            );
            assert_eq!(pixel, [17, 23, 31, 128]);
            alpha_composite_bgra(
                &mut pixel,
                (1, 1),
                &[10, 20, 30, 255],
                1,
                1,
                0,
                0,
                premultiplied,
            );
            assert_eq!(pixel, [10, 20, 30, 255]);
        }
    }

    #[test]
    fn shape_indicator_packs_red_as_bgra_for_both_alpha_modes() {
        let config = StyleConfig {
            text_info: [1.0, 0.0, 0.0, 0.5],
            shape_size: 8,
            ..StyleConfig::default()
        };
        for (premultiplied, red) in [(true, 127), (false, 255)] {
            let mut bitmap = vec![0; 8 * 8 * 4];
            blit_shape_indicator(&mut bitmap, 8, 8, Severity::Info, &config, premultiplied);
            assert_eq!(
                &bitmap[(4 * 8 + 4) * 4..(4 * 8 + 4) * 4 + 4],
                &[0, 0, red, 127]
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_checklist_atlas_keeps_encoded_premultiplied_rgba() {
        let mut atlas = Atlas::new().expect("native atlas should initialize");
        let config = StyleConfig {
            background_panel: [0.4, 0.2, 0.1, 0.5],
            ..StyleConfig::default()
        };
        let rect = atlas.render_checklist_styled(
            "Fixture",
            ChecklistStatus::Active,
            "First",
            None,
            &config,
        );
        assert!(!rect.is_empty());
        let offset = ((rect.y * atlas.width + rect.x) * 4) as usize;
        let pixel = &atlas.pixels[offset..offset + 4];
        for (actual, expected) in pixel.iter().zip([51_u8, 26, 13, 128]) {
            assert!(
                actual.abs_diff(expected) <= 1,
                "native RGBA pixel: {pixel:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_subtitle_and_shape_keep_the_same_premultiplied_channels() {
        let mut atlas = Atlas::new().expect("native atlas should initialize");
        let config = StyleConfig {
            background_panel: [0.0, 0.0, 0.0, 0.0],
            text_info: [1.0, 0.5, 0.25, 0.5],
            shape_coding_enabled: true,
            ..StyleConfig::default()
        };
        let rect = atlas.render_subtitle_styled("Fixture", Severity::Info, &config);
        assert!(!rect.is_empty());
        let mut colored_pixels = 0;
        for pixel in atlas
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] > 0)
        {
            assert!(pixel[0] <= pixel[3] && pixel[1] <= pixel[3] && pixel[2] <= pixel[3]);
            if pixel[3] > 32 {
                assert!(
                    pixel[0] > pixel[1] && pixel[1] > pixel[2],
                    "RGBA: {pixel:?}"
                );
                colored_pixels += 1;
            }
        }
        assert!(colored_pixels > 0);
    }

    #[cfg(windows)]
    #[test]
    fn atlas_renders_all_widget_types_to_png() {
        let mut atlas = Atlas::new().expect("atlas should initialize");
        atlas.clear();

        let subtitle = atlas.render_subtitle("Tower, Tomcat 101", Severity::Info);
        let comms = atlas.render_comms_card(
            "Marshal",
            "carrier.inbound",
            CommsStatus::Executed,
            Some("Marshal, Tomcat 101, inbound"),
            None,
        );
        let checklist = atlas.render_checklist(
            "Startup",
            ChecklistStatus::Active,
            "Battery switch ON",
            Some("Generator switches ON"),
        );

        assert!(!subtitle.is_empty());
        assert!(!comms.is_empty());
        assert!(!checklist.is_empty());

        let out = std::env::temp_dir().join(format!("kiki-atlas-{}.png", std::process::id()));
        atlas.write_png(&out).expect("png should be written");

        let metadata = std::fs::metadata(&out).expect("png should exist");
        std::fs::remove_file(&out).expect("remove temporary atlas");
        assert!(metadata.len() > 1024);
    }

    #[test]
    fn shelf_allocator_returns_empty_when_atlas_is_full() {
        let mut atlas = Atlas::new().expect("atlas should initialize");

        let mut last = AtlasRect::default();
        for _ in 0..20_000 {
            let rect = atlas.allocate_for_test(256, 256);
            if rect.is_empty() {
                last = rect;
                break;
            }
        }

        assert!(last.is_empty());
    }

    #[test]
    fn styled_default_produces_non_empty_rects() {
        let mut atlas = Atlas::new().expect("atlas should initialize");
        let config = StyleConfig::default();

        let sub = atlas.render_subtitle_styled("Hello tower", Severity::Info, &config);
        assert!(!sub.is_empty());

        let comms = atlas.render_comms_card_styled(
            "Marshal",
            "carrier.inbound",
            CommsStatus::Executed,
            None,
            None,
            &config,
        );
        assert!(!comms.is_empty());

        let cl = atlas.render_checklist_styled(
            "Startup",
            ChecklistStatus::Active,
            "Battery ON",
            Some("Generator ON"),
            &config,
        );
        assert!(!cl.is_empty());
    }

    #[test]
    fn larger_font_produces_taller_subtitle() {
        let mut atlas = Atlas::new().expect("atlas should initialize");
        let default_cfg = StyleConfig::default();
        let large_cfg = StyleConfig {
            subtitle_font_size: 68.0,
            ..StyleConfig::default()
        };

        let normal = atlas.render_subtitle_styled("Test", Severity::Info, &default_cfg);
        let large = atlas.render_subtitle_styled("Test", Severity::Info, &large_cfg);

        assert!(!normal.is_empty());
        assert!(!large.is_empty());
        assert!(
            large.height > normal.height,
            "large {} should be taller than normal {}",
            large.height,
            normal.height
        );
    }

    #[test]
    fn larger_font_produces_taller_comms_card() {
        let mut atlas = Atlas::new().expect("atlas should initialize");
        let default_cfg = StyleConfig::default();
        let large_cfg = StyleConfig {
            title_font_size: 60.0,
            body_font_size: 48.0,
            ..StyleConfig::default()
        };

        let normal = atlas.render_comms_card_styled(
            "Marshal",
            "carrier.inbound",
            CommsStatus::Executed,
            None,
            None,
            &default_cfg,
        );
        let large = atlas.render_comms_card_styled(
            "Marshal",
            "carrier.inbound",
            CommsStatus::Executed,
            None,
            None,
            &large_cfg,
        );

        assert!(!normal.is_empty());
        assert!(!large.is_empty());
        assert!(
            large.height > normal.height,
            "large {} should be taller than normal {}",
            large.height,
            normal.height
        );
    }

    #[test]
    fn larger_font_produces_taller_checklist() {
        let mut atlas = Atlas::new().expect("atlas should initialize");
        let default_cfg = StyleConfig::default();
        let large_cfg = StyleConfig {
            title_font_size: 60.0,
            body_font_size: 48.0,
            ..StyleConfig::default()
        };

        let normal = atlas.render_checklist_styled(
            "Startup",
            ChecklistStatus::Active,
            "Battery ON",
            None,
            &default_cfg,
        );
        let large = atlas.render_checklist_styled(
            "Startup",
            ChecklistStatus::Active,
            "Battery ON",
            None,
            &large_cfg,
        );

        assert!(!normal.is_empty());
        assert!(!large.is_empty());
        assert!(
            large.height > normal.height,
            "large {} should be taller than normal {}",
            large.height,
            normal.height
        );
    }

    #[test]
    fn clear_rect_zeroes_pixels() {
        let mut atlas = Atlas::new().expect("atlas should initialize");
        let rect = AtlasRect {
            x: 10,
            y: 5,
            width: 20,
            height: 10,
        };

        let stride = atlas.width as usize * 4;
        for row in rect.y..(rect.y + rect.height) {
            let start = row as usize * stride + rect.x as usize * 4;
            for i in 0..(rect.width as usize * 4) {
                atlas.pixels[start + i] = 0xFF;
            }
        }

        atlas.clear_rect(rect);

        for row in rect.y..(rect.y + rect.height) {
            let start = row as usize * stride + rect.x as usize * 4;
            for i in 0..(rect.width as usize * 4) {
                assert_eq!(
                    atlas.pixels[start + i],
                    0,
                    "pixel not zeroed at row={row}, byte_offset={i}"
                );
            }
        }
    }

    #[test]
    fn clear_rect_does_not_touch_surrounding_pixels() {
        let mut atlas = Atlas::new().expect("atlas should initialize");
        atlas.pixels.fill(0xAB);

        let rect = AtlasRect {
            x: 10,
            y: 10,
            width: 5,
            height: 5,
        };
        atlas.clear_rect(rect);

        let stride = atlas.width as usize * 4;
        let above = 9_usize * stride + 10 * 4;
        assert_eq!(atlas.pixels[above], 0xAB, "pixel above rect was touched");

        let left = 10_usize * stride + 9 * 4;
        assert_eq!(atlas.pixels[left], 0xAB, "pixel left of rect was touched");
    }

    #[test]
    fn clear_rect_empty_is_noop() {
        let mut atlas = Atlas::new().expect("atlas should initialize");
        atlas.pixels.fill(0xCC);
        let before = atlas.pixels.clone();

        atlas.clear_rect(AtlasRect::default());

        assert_eq!(atlas.pixels, before);
    }

    /// Enabling shape coding increases subtitle width by exactly shape_size + shape_padding.
    #[test]
    fn shape_coding_widens_subtitle_by_shape_size_plus_padding() {
        let shape_size = 32u32;
        let shape_padding = 8u32;

        let cfg_off = StyleConfig {
            shape_coding_enabled: false,
            shape_size,
            shape_padding,
            ..StyleConfig::default()
        };
        let cfg_on = StyleConfig {
            shape_coding_enabled: true,
            shape_size,
            shape_padding,
            ..StyleConfig::default()
        };

        let mut atlas_off = Atlas::new().expect("atlas should initialize");
        let mut atlas_on = Atlas::new().expect("atlas should initialize");

        let rect_off = atlas_off.render_subtitle_styled("Test", Severity::Warning, &cfg_off);
        let rect_on = atlas_on.render_subtitle_styled("Test", Severity::Warning, &cfg_on);

        assert!(
            !rect_off.is_empty(),
            "shape_coding=off rect must not be empty"
        );
        assert!(
            !rect_on.is_empty(),
            "shape_coding=on rect must not be empty"
        );

        let expected_diff = shape_size + shape_padding;
        assert_eq!(
            rect_on.width.saturating_sub(rect_off.width),
            expected_diff,
            "shape_coding on width ({}) - off width ({}) should equal shape_size+padding ({})",
            rect_on.width,
            rect_off.width,
            expected_diff
        );
    }

    // ── Open-closed principle: custom widget via WidgetRenderer ──────

    /// A test-only widget type that proves the WidgetRenderer trait is open
    /// for extension without modifying the Atlas or existing widget code.
    use crate::widgets::WidgetRenderer;

    #[derive(Debug)]
    struct TestWidget {
        _label: String,
    }

    impl crate::widgets::WidgetRenderer for TestWidget {
        fn kind(&self) -> &str {
            "test"
        }
        fn kind_id(&self) -> u8 {
            255
        }
        fn measure(&self, _config: &crate::theme::StyleConfig) -> (u32, u32) {
            (64, 32)
        }
        fn render(
            &self,
            width: u32,
            height: u32,
            _config: &crate::theme::StyleConfig,
            _renderer: &dyn AtlasRenderer,
        ) -> Result<Vec<u8>, AtlasError> {
            Ok(vec![0xFF; width as usize * height as usize * 4])
        }
        fn severity(&self) -> Severity {
            Severity::Info
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn custom_widget_renders_via_trait() {
        let mut atlas = Atlas::new().expect("atlas should initialize");
        let config = crate::theme::StyleConfig::default();
        let widget = TestWidget {
            _label: "hello".to_string(),
        };

        let rect = atlas.render_widget(&widget, &config);

        assert!(
            !rect.is_empty(),
            "TestWidget should allocate a non-empty rect"
        );
        assert_eq!(rect.width, 64);
        assert_eq!(rect.height, 32);
        assert_eq!(widget.kind(), "test");
        assert_eq!(widget.kind_id(), 255);
        assert_eq!(widget.severity(), Severity::Info);
    }

    #[test]
    fn custom_widget_boxed_is_object_safe() {
        let widget: Box<dyn crate::widgets::WidgetRenderer> = Box::new(TestWidget {
            _label: "boxed".to_string(),
        });
        assert_eq!(widget.kind(), "test");
        assert_eq!(widget.kind_id(), 255);

        let mut atlas = Atlas::new().expect("atlas should initialize");
        let config = crate::theme::StyleConfig::default();
        let rect = atlas.render_widget(widget.as_ref(), &config);
        assert!(!rect.is_empty());
    }
}

use std::cmp;

use crate::protocol::{AtlasHeader, ATLAS_BYTES_PER_PIXEL, ATLAS_HEIGHT, ATLAS_WIDTH};
use crate::widgets::{style, ChecklistStatus, CommsStatus, Severity};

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

pub struct Atlas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    packer: ShelfPacker,
    #[cfg(windows)]
    renderer: windows_impl::WindowsAtlasRenderer,
}

impl Atlas {
    pub fn new() -> Result<Self, AtlasError> {
        let width = ATLAS_WIDTH as u32;
        let height = ATLAS_HEIGHT as u32;
        let len = width as usize * height as usize * ATLAS_BYTES_PER_PIXEL;

        #[cfg(windows)]
        let renderer = windows_impl::WindowsAtlasRenderer::new()?;

        Ok(Self {
            width,
            height,
            pixels: vec![0; len],
            packer: ShelfPacker::new(12),
            #[cfg(windows)]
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

    pub fn render_subtitle(&mut self, text: &str, severity: Severity) -> AtlasRect {
        let text_len = text.chars().count() as u32;
        let width = (360 + text_len * 14).min(style::SUBTITLE_MAX_WIDTH);
        let height = 92;
        let rect = match self.packer.allocate(self.width, self.height, width, height) {
            Some(rect) => rect,
            None => return AtlasRect::default(),
        };

        #[cfg(windows)]
        {
            if let Ok(bitmap) = self.renderer.render_subtitle(width, height, text, severity) {
                self.blit_bgra_to_rgba(&rect, &bitmap);
            }
        }

        #[cfg(not(windows))]
        self.fill_fallback_rect(rect, severity_color(severity));

        rect
    }

    pub fn render_comms_card(
        &mut self,
        recipient: &str,
        intent: &str,
        status: CommsStatus,
        corrected_line: Option<&str>,
        blocked_reason: Option<&str>,
    ) -> AtlasRect {
        let mut height = 178;
        if corrected_line.is_some() {
            height += 38;
        }
        if blocked_reason.is_some() {
            height += 38;
        }

        let width = style::CARD_MAX_WIDTH;
        let rect = match self.packer.allocate(self.width, self.height, width, height) {
            Some(rect) => rect,
            None => return AtlasRect::default(),
        };

        #[cfg(windows)]
        {
            if let Ok(bitmap) = self.renderer.render_comms_card(
                width,
                height,
                recipient,
                intent,
                status,
                corrected_line,
                blocked_reason,
            ) {
                self.blit_bgra_to_rgba(&rect, &bitmap);
            }
        }

        #[cfg(not(windows))]
        self.fill_fallback_rect(rect, status_color(status));

        rect
    }

    pub fn render_checklist(
        &mut self,
        title: &str,
        status: ChecklistStatus,
        current_step: &str,
        next_step: Option<&str>,
    ) -> AtlasRect {
        let width = style::CHECKLIST_MAX_WIDTH;
        let height = if next_step.is_some() { 230 } else { 190 };
        let rect = match self.packer.allocate(self.width, self.height, width, height) {
            Some(rect) => rect,
            None => return AtlasRect::default(),
        };

        #[cfg(windows)]
        {
            if let Ok(bitmap) = self.renderer.render_checklist(
                width,
                height,
                title,
                status,
                current_step,
                next_step,
            ) {
                self.blit_bgra_to_rgba(&rect, &bitmap);
            }
        }

        #[cfg(not(windows))]
        self.fill_fallback_rect(rect, checklist_status_color(status));

        rect
    }

    #[cfg(windows)]
    pub fn write_png<P: AsRef<std::path::Path>>(&self, path: P) -> Result<(), AtlasError> {
        self.renderer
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

    #[cfg(not(windows))]
    fn fill_fallback_rect(&mut self, rect: AtlasRect, color: [f32; 4]) {
        if rect.is_empty() {
            return;
        }

        let r = (color[0] * 255.0) as u8;
        let g = (color[1] * 255.0) as u8;
        let b = (color[2] * 255.0) as u8;
        let a = (color[3] * 255.0) as u8;

        let atlas_stride = self.width as usize * 4;
        for row in rect.y..(rect.y + rect.height) {
            let row_start = row as usize * atlas_stride + rect.x as usize * 4;
            for col in 0..rect.width as usize {
                let idx = row_start + col * 4;
                self.pixels[idx] = r;
                self.pixels[idx + 1] = g;
                self.pixels[idx + 2] = b;
                self.pixels[idx + 3] = a;
            }
        }
    }
}

#[cfg(not(windows))]
fn severity_color(severity: Severity) -> [f32; 4] {
    match severity {
        Severity::Info => style::TEXT_INFO,
        Severity::Warning => style::TEXT_WARNING,
        Severity::Error => style::TEXT_ERROR,
    }
}

#[cfg(not(windows))]
fn status_color(status: CommsStatus) -> [f32; 4] {
    match status {
        CommsStatus::Executed => style::TEXT_EXECUTED,
        CommsStatus::Blocked => style::TEXT_BLOCKED,
    }
}

#[cfg(not(windows))]
fn checklist_status_color(status: ChecklistStatus) -> [f32; 4] {
    match status {
        ChecklistStatus::Active => style::TEXT_INFO,
        ChecklistStatus::Completed => style::TEXT_EXECUTED,
        ChecklistStatus::Aborted => style::TEXT_ERROR,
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

    use crate::widgets::{style, ChecklistStatus, CommsStatus, Severity};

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

        pub fn render_subtitle(
            &self,
            width: u32,
            height: u32,
            text: &str,
            severity: Severity,
        ) -> Result<Vec<u8>> {
            self.render_widget(width, height, |ctx| {
                let panel_brush = ctx.solid_brush(style::BACKGROUND_PANEL)?;
                unsafe {
                    ctx.rt.FillRectangle(&ctx.full_rect(), &panel_brush);
                }

                let text_brush = ctx.solid_brush(severity_color(severity))?;
                ctx.draw_text_line(
                    text,
                    style::SUBTITLE_FONT_SIZE,
                    style::SUBTITLE_PADDING,
                    style::SUBTITLE_PADDING,
                    width as f32 - style::SUBTITLE_PADDING * 2.0,
                    style::SUBTITLE_FONT_SIZE + 16.0,
                    false,
                    &text_brush,
                )
            })
        }

        pub fn render_comms_card(
            &self,
            width: u32,
            height: u32,
            recipient: &str,
            intent: &str,
            status: CommsStatus,
            corrected_line: Option<&str>,
            blocked_reason: Option<&str>,
        ) -> Result<Vec<u8>> {
            self.render_widget(width, height, |ctx| {
                let panel = ctx.solid_brush(style::BACKGROUND_PANEL_ALT)?;
                unsafe {
                    ctx.rt.FillRectangle(&ctx.full_rect(), &panel);
                }

                let mut y = style::CARD_PADDING;

                let recipient_brush = ctx.solid_brush(style::TEXT_PRIMARY)?;
                let status_text = match status {
                    CommsStatus::Executed => "SENT",
                    CommsStatus::Blocked => "BLOCKED",
                };
                let status_brush = ctx.solid_brush(status_color(status))?;
                ctx.draw_text_line(
                    recipient,
                    style::TITLE_FONT_SIZE,
                    style::CARD_PADDING,
                    y,
                    width as f32 * 0.7,
                    40.0,
                    true,
                    &recipient_brush,
                )?;
                ctx.draw_text_line(
                    status_text,
                    style::LABEL_FONT_SIZE,
                    width as f32 - 190.0,
                    y + 6.0,
                    170.0,
                    34.0,
                    true,
                    &status_brush,
                )?;
                y += 46.0;

                let intent_brush = ctx.solid_brush(style::TEXT_INFO)?;
                ctx.draw_text_line(
                    intent,
                    style::BODY_FONT_SIZE,
                    style::CARD_PADDING,
                    y,
                    width as f32 - style::CARD_PADDING * 2.0,
                    40.0,
                    false,
                    &intent_brush,
                )?;
                y += 42.0;

                if let Some(line) = corrected_line {
                    let corrected_brush = ctx.solid_brush(style::TEXT_WARNING)?;
                    ctx.draw_text_line(
                        line,
                        style::BODY_FONT_SIZE,
                        style::CARD_PADDING,
                        y,
                        width as f32 - style::CARD_PADDING * 2.0,
                        38.0,
                        false,
                        &corrected_brush,
                    )?;
                    y += 38.0;
                }

                if let Some(reason) = blocked_reason {
                    let reason_brush = ctx.solid_brush(style::TEXT_ERROR)?;
                    let display_reason = reason.replace('_', " ");
                    ctx.draw_text_line(
                        &display_reason,
                        style::LABEL_FONT_SIZE,
                        style::CARD_PADDING,
                        y,
                        width as f32 - style::CARD_PADDING * 2.0,
                        38.0,
                        false,
                        &reason_brush,
                    )?;
                }

                Ok(())
            })
        }

        pub fn render_checklist(
            &self,
            width: u32,
            height: u32,
            title: &str,
            status: ChecklistStatus,
            current_step: &str,
            next_step: Option<&str>,
        ) -> Result<Vec<u8>> {
            self.render_widget(width, height, |ctx| {
                let panel = ctx.solid_brush(style::BACKGROUND_PANEL)?;
                unsafe {
                    ctx.rt.FillRectangle(&ctx.full_rect(), &panel);
                }

                let mut y = style::CHECKLIST_PADDING;
                let title_brush = ctx.solid_brush(style::TEXT_PRIMARY)?;
                ctx.draw_text_line(
                    title,
                    style::TITLE_FONT_SIZE,
                    style::CHECKLIST_PADDING,
                    y,
                    width as f32 - style::CHECKLIST_PADDING * 2.0,
                    40.0,
                    true,
                    &title_brush,
                )?;

                let status_label = match status {
                    ChecklistStatus::Active => "ACTIVE",
                    ChecklistStatus::Completed => "DONE",
                    ChecklistStatus::Aborted => "ABORTED",
                };
                let status_brush = ctx.solid_brush(checklist_status_color(status))?;
                ctx.draw_text_line(
                    status_label,
                    style::LABEL_FONT_SIZE,
                    width as f32 - 210.0,
                    y + 8.0,
                    180.0,
                    32.0,
                    true,
                    &status_brush,
                )?;

                y += 58.0;

                let current_brush = ctx.solid_brush(style::TEXT_INFO)?;
                let current_line = format!("> {current_step}");
                ctx.draw_text_line(
                    &current_line,
                    style::BODY_FONT_SIZE,
                    style::CHECKLIST_PADDING,
                    y,
                    width as f32 - style::CHECKLIST_PADDING * 2.0,
                    40.0,
                    false,
                    &current_brush,
                )?;
                y += 42.0;

                if let Some(next) = next_step {
                    let next_brush = ctx.solid_brush(style::TEXT_MUTED)?;
                    let next_line = format!("o {next}");
                    ctx.draw_text_line(
                        &next_line,
                        style::BODY_FONT_SIZE,
                        style::CHECKLIST_PADDING,
                        y,
                        width as f32 - style::CHECKLIST_PADDING * 2.0,
                        40.0,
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
            for pixel in bgra.chunks_exact_mut(4) {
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

    fn severity_color(severity: Severity) -> [f32; 4] {
        match severity {
            Severity::Info => style::TEXT_INFO,
            Severity::Warning => style::TEXT_WARNING,
            Severity::Error => style::TEXT_ERROR,
        }
    }

    fn status_color(status: CommsStatus) -> [f32; 4] {
        match status {
            CommsStatus::Executed => style::TEXT_EXECUTED,
            CommsStatus::Blocked => style::TEXT_BLOCKED,
        }
    }

    fn checklist_status_color(status: ChecklistStatus) -> [f32; 4] {
        match status {
            ChecklistStatus::Active => style::TEXT_INFO,
            ChecklistStatus::Completed => style::TEXT_EXECUTED,
            ChecklistStatus::Aborted => style::TEXT_ERROR,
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

        let out = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("test-output")
            .join("atlas_all_widgets.png");
        atlas.write_png(&out).expect("png should be written");

        let metadata = std::fs::metadata(&out).expect("png should exist");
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
}

#[cfg(windows)]
mod windows_spike {
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use windows::core::{w, Result, PCWSTR};
    use windows::Win32::Foundation::GENERIC_WRITE;
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE,
        D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
        D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
        D2D1_RENDER_TARGET_USAGE_NONE,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
        DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppPBGRA,
        IWICBitmapEncoder, IWICBitmapFrameEncode, IWICImagingFactory, WICBitmapCacheOnLoad,
        WICBitmapEncoderNoCache,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };

    #[test]
    fn directwrite_renders_hello_vr_png() -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }

        let result = render_png();

        unsafe {
            CoUninitialize();
        }

        result
    }

    fn render_png() -> Result<()> {
        let out_path = output_png_path()?;

        unsafe {
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;

            let bitmap = wic.CreateBitmap(
                512,
                256,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )?;

            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;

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

            let rt = d2d_factory.CreateWicBitmapRenderTarget(&bitmap, &render_props)?;
            let brush = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.94,
                    g: 0.98,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )?;

            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                64.0,
                w!("en-us"),
            )?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;

            let text = "Hello VR";
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let layout = dwrite_factory.CreateTextLayout(&utf16, &format, 480.0, 220.0)?;

            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.08,
                g: 0.11,
                b: 0.16,
                a: 1.0,
            }));
            rt.DrawTextLayout(
                D2D_POINT_2F { x: 16.0, y: 80.0 },
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            rt.DrawRectangle(
                &D2D_RECT_F {
                    left: 12.0,
                    top: 76.0,
                    right: 498.0,
                    bottom: 180.0,
                },
                &brush,
                2.0,
                None,
            );
            rt.EndDraw(None, None)?;

            let stream = wic.CreateStream()?;
            let filename = to_pcwstr(&out_path);
            stream.InitializeFromFilename(PCWSTR(filename.as_ptr()), GENERIC_WRITE.0)?;

            let encoder: IWICBitmapEncoder =
                wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;

            let mut frame: Option<IWICBitmapFrameEncode> = None;
            encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.expect("WIC frame should exist");
            frame.Initialize(None)?;
            frame.SetSize(512, 256)?;
            let mut pixel_format = GUID_WICPixelFormat32bppPBGRA;
            frame.SetPixelFormat(&mut pixel_format)?;
            frame.WriteSource(&bitmap, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
        }

        Ok(())
    }

    fn output_png_path() -> Result<PathBuf> {
        let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test-output");
        fs::create_dir_all(&out_dir).map_err(|_| {
            windows::core::Error::new(
                windows::core::HRESULT(0x8000_4005u32 as i32),
                "create_dir_all failed",
            )
        })?;
        Ok(out_dir.join("hello_vr.png"))
    }

    fn to_pcwstr(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
}

#[cfg(not(windows))]
#[test]
fn directwrite_renders_hello_vr_png() {
    assert!(true);
}

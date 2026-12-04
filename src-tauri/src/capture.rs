use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

use crate::ocr::{CapturedImage, Rect};

/// Physical-pixel geometry & metadata of the clicked window and its monitor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetWindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub process_name: String,
    /// Visible window frame in physical screen pixels (`DWMWA_EXTENDED_FRAME_BOUNDS`).
    pub window_rect: Rect,
    /// Full Win32 `GetWindowRect` (may include invisible shadow borders).
    pub raw_window_rect: Rect,
    /// Monitor work area excluding taskbar in physical screen pixels.
    pub monitor_work_area: Rect,
    /// Monitor effective DPI scale factor (`dpi / 96.0`, e.g. `1.0`, `1.25`, `1.5`, `2.0`).
    pub scale_factor: f64,
    /// True when the target process appears elevated relative to us (UIPI advisory).
    pub possibly_elevated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMethod {
    WindowsGraphicsCapture,
    PrintWindow,
    ScreenBitBlt,
}

impl CaptureMethod {
    pub fn label(self) -> &'static str {
        match self {
            CaptureMethod::WindowsGraphicsCapture => "WGC (GPU)",
            CaptureMethod::PrintWindow => "PrintWindow",
            CaptureMethod::ScreenBitBlt => "Screen BitBlt",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CaptureResult {
    pub image: CapturedImage,
    pub window: TargetWindowInfo,
    pub method: CaptureMethod,
    pub fingerprint: FrameFingerprint,
}

/// Compact 64x64 grayscale thumbnail fingerprint of the central reading region
/// used to detect whether the user has turned the page (same-page cache hit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameFingerprint {
    pub grid: Vec<u8>,
}

impl FrameFingerprint {
    const DIM: usize = 64;

    /// Compute a 64x64 luma fingerprint over the interior 84% of the captured frame
    /// (ignoring outer title bars, scrollbars, and window chrome).
    pub fn compute(image: &CapturedImage) -> Self {
        let mut grid = vec![0u8; Self::DIM * Self::DIM];
        if image.width == 0 || image.height == 0 {
            return Self { grid };
        }

        let x_start = (image.width as f64 * 0.08).floor() as u32;
        let y_start = (image.height as f64 * 0.08).floor() as u32;
        let roi_w = ((image.width as f64 * 0.84).floor() as u32).max(1);
        let roi_h = ((image.height as f64 * 0.84).floor() as u32).max(1);

        for gy in 0..Self::DIM {
            let py = (y_start + ((gy as u32 * roi_h) / Self::DIM as u32)).min(image.height - 1);
            for gx in 0..Self::DIM {
                let px = (x_start + ((gx as u32 * roi_w) / Self::DIM as u32)).min(image.width - 1);
                let idx = ((py * image.width + px) * 4) as usize;
                let b = image.bgra[idx] as u32;
                let g = image.bgra[idx + 1] as u32;
                let r = image.bgra[idx + 2] as u32;
                // BT.601 integer luminance approximation
                let luma = ((77 * r + 150 * g + 29 * b) >> 8) as u8;
                grid[gy * Self::DIM + gx] = luma;
            }
        }

        Self { grid }
    }

    /// Mean Absolute Difference (`0.0..=255.0`) between two fingerprints.
    pub fn mean_abs_diff(&self, other: &Self) -> f64 {
        if self.grid.len() != other.grid.len() || self.grid.is_empty() {
            return 255.0;
        }
        let sum: u64 = self
            .grid
            .iter()
            .zip(other.grid.iter())
            .map(|(&a, &b)| a.abs_diff(b) as u64)
            .sum();
        sum as f64 / self.grid.len() as f64
    }

    /// True if both frames likely depict the same reading page.
    pub fn is_same_page(&self, other: &Self, mad_threshold: f64) -> bool {
        self.mean_abs_diff(other) <= mad_threshold
    }
}

/// Enable Per-Monitor V2 DPI Awareness at process startup so all Win32 coordinates
/// (`WH_MOUSE_LL`, `DWMWA_EXTENDED_FRAME_BOUNDS`, `MonitorFromPoint`) use true physical pixels.
pub fn enable_per_monitor_v2_dpi() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Read a window's title without sending cross-process `WM_GETTEXT` messages.
#[cfg(windows)]
pub fn read_window_title(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len > 0 {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    }
}

/// Read a process's executable file name (e.g. `WeRead.exe` or `AndroidEmulatorEx.exe`).
#[cfg(windows)]
pub fn read_process_name_by_pid(pid: u32) -> String {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || size == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&full)
            .to_string()
    }
}

/// Lightweight query for the monitor's effective DPI scale factor at physical point `(x, y)`.
/// Used by drag-preview overlays without performing a full window capture.
pub fn monitor_scale_for_point(x: i32, y: i32) -> f64 {
    #[cfg(not(windows))]
    {
        let _ = (x, y);
        return 1.0;
    }

    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x >= 48
        {
            dpi_x as f64 / 96.0
        } else {
            1.0
        }
    }
}

/// Inspect physical window geometry, DPI scale factor, monitor WorkArea, and elevation status.
pub fn inspect_target_window(
    target_hwnd: isize,
    click_x: i32,
    click_y: i32,
) -> Result<TargetWindowInfo> {
    #[cfg(not(windows))]
    {
        let _ = (target_hwnd, click_x, click_y);
        return Err(anyhow!("Window inspection is only supported on Windows"));
    }

    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows::Win32::Foundation::{CloseHandle, HWND, POINT, RECT};
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, GetWindowThreadProcessId};

        let hwnd = HWND(target_hwnd as *mut c_void);
        anyhow::ensure!(!hwnd.0.is_null(), "target HWND is null");

        let mut raw_rc = RECT::default();
        GetWindowRect(hwnd, &mut raw_rc)?;
        let raw_window_rect = Rect::new(
            raw_rc.left as f64,
            raw_rc.top as f64,
            raw_rc.right as f64,
            raw_rc.bottom as f64,
        );

        let mut dwm_rc = RECT::default();
        let window_rect = if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut dwm_rc as *mut RECT).cast::<c_void>(),
            size_of::<RECT>() as u32,
        )
        .is_ok()
            && dwm_rc.right > dwm_rc.left
            && dwm_rc.bottom > dwm_rc.top
        {
            Rect::new(
                dwm_rc.left as f64,
                dwm_rc.top as f64,
                dwm_rc.right as f64,
                dwm_rc.bottom as f64,
            )
        } else {
            raw_window_rect
        };

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let title = read_window_title(hwnd);
        let process_name = read_process_name_by_pid(pid);

        let possibly_elevated = if pid != 0 {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(h) => {
                    let _ = CloseHandle(h);
                    false
                }
                Err(_) => true,
            }
        } else {
            false
        };

        let hmon = MonitorFromPoint(POINT { x: click_x, y: click_y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor_work_area = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            Rect::new(
                mi.rcWork.left as f64,
                mi.rcWork.top as f64,
                mi.rcWork.right as f64,
                mi.rcWork.bottom as f64,
            )
        } else {
            Rect::new(0.0, 0.0, 1920.0, 1040.0)
        };

        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let scale_factor = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y)
            .is_ok()
            && dpi_x >= 48
        {
            dpi_x as f64 / 96.0
        } else {
            1.0
        };

        Ok(TargetWindowInfo {
            hwnd: target_hwnd,
            pid,
            title,
            process_name,
            window_rect,
            raw_window_rect,
            monitor_work_area,
            scale_factor,
            possibly_elevated,
        })
    }
}

/// Capture the target window using an anti-black-screen fallback chain:
/// 1. Windows Graphics Capture (WGC) — supports GPU/DirectX/OpenGL surfaces (e.g. YingYongBao)
/// 2. `PrintWindow(PW_RENDERFULLCONTENT)` — DWM composition fallback
/// 3. Screen DC `BitBlt` crop — last-resort visible desktop fallback
pub fn capture_target_window(
    target_hwnd: isize,
    click_x: i32,
    click_y: i32,
) -> Result<CaptureResult> {
    let window = inspect_target_window(target_hwnd, click_x, click_y)?;

    #[cfg(not(windows))]
    {
        return Err(anyhow!("Screen capture is only supported on Windows"));
    }

    #[cfg(windows)]
    {
        let hwnd = windows::Win32::Foundation::HWND(target_hwnd as *mut std::ffi::c_void);

        // 1. Primary: WGC
        match capture_window_wgc(hwnd, &window) {
            Ok(img) if !is_effectively_blank(&img) => {
                let fingerprint = FrameFingerprint::compute(&img);
                return Ok(CaptureResult {
                    image: img,
                    window,
                    method: CaptureMethod::WindowsGraphicsCapture,
                    fingerprint,
                });
            }
            Ok(_) => {
                tracing::warn!("WGC returned blank frame; falling back to PrintWindow");
            }
            Err(err) => {
                tracing::warn!("WGC capture failed ({err}); falling back to PrintWindow");
            }
        }

        // 2. Fallback: PrintWindow with PW_RENDERFULLCONTENT
        match capture_window_print_window(hwnd, &window) {
            Ok(img) if !is_effectively_blank(&img) => {
                let fingerprint = FrameFingerprint::compute(&img);
                return Ok(CaptureResult {
                    image: img,
                    window,
                    method: CaptureMethod::PrintWindow,
                    fingerprint,
                });
            }
            Ok(_) => {
                tracing::warn!("PrintWindow returned blank frame; falling back to Screen BitBlt");
            }
            Err(err) => {
                tracing::warn!("PrintWindow failed ({err}); falling back to Screen BitBlt");
            }
        }

        // 3. Last resort: visible desktop BitBlt of the window's physical rect
        let img = capture_screen_rect_bitblt(window.window_rect)?;
        let fingerprint = FrameFingerprint::compute(&img);
        Ok(CaptureResult {
            image: img,
            window,
            method: CaptureMethod::ScreenBitBlt,
            fingerprint,
        })
    }
}

/// Detect completely solid-black or fully transparent frames (classic GPU capture failure).
fn is_effectively_blank(image: &CapturedImage) -> bool {
    if image.width < 4 || image.height < 4 {
        return true;
    }
    let step_x = (image.width / 16).max(1);
    let step_y = (image.height / 16).max(1);
    let mut min_luma = 255u8;
    let mut max_luma = 0u8;
    let mut non_zero_rgb = false;

    let mut y = 0;
    while y < image.height {
        let mut x = 0;
        while x < image.width {
            let i = ((y * image.width + x) * 4) as usize;
            let b = image.bgra[i];
            let g = image.bgra[i + 1];
            let r = image.bgra[i + 2];
            if b != 0 || g != 0 || r != 0 {
                non_zero_rgb = true;
            }
            let luma = ((77 * r as u32 + 150 * g as u32 + 29 * b as u32) >> 8) as u8;
            min_luma = min_luma.min(luma);
            max_luma = max_luma.max(luma);
            x += step_x;
        }
        y += step_y;
    }

    !non_zero_rgb || (max_luma == 0 && min_luma == 0)
}

/// Align a full-window capture (`raw_window_rect`) down to `window_rect` (DWM extended bounds)
/// if invisible window drop-shadow margins were included.
fn align_to_extended_bounds(image: CapturedImage, window: &TargetWindowInfo) -> CapturedImage {
    let ext_w = window.window_rect.width().round() as u32;
    let ext_h = window.window_rect.height().round() as u32;
    let raw_w = window.raw_window_rect.width().round() as u32;
    let raw_h = window.raw_window_rect.height().round() as u32;

    if image.width.abs_diff(ext_w) <= 2 && image.height.abs_diff(ext_h) <= 2 {
        return image;
    }

    if image.width.abs_diff(raw_w) <= 2 && image.height.abs_diff(raw_h) <= 2 {
        let dx = (window.window_rect.x1 - window.raw_window_rect.x1)
            .max(0.0)
            .round() as u32;
        let dy = (window.window_rect.y1 - window.raw_window_rect.y1)
            .max(0.0)
            .round() as u32;
        if let Ok(cropped) = image.crop(dx, dy, ext_w, ext_h) {
            return cropped;
        }
    }

    image
}

#[cfg(windows)]
fn capture_window_wgc(
    hwnd: windows::Win32::Foundation::HWND,
    window: &TargetWindowInfo,
) -> Result<CapturedImage> {
    use std::time::Duration;
    use windows::core::{IInspectable, Interface};
    use windows::Foundation::TypedEventHandler;
    use windows::Graphics::Capture::{
        Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
        GraphicsCaptureSession,
    };
    use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
    use windows::Graphics::DirectX::DirectXPixelFormat;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
        D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    use windows::Win32::System::WinRT::Direct3D11::{
        CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
    };
    use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

    crate::ocr::win_ocr::WinOcrEngine::ensure_process_mta();

    if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        return Err(anyhow!("Windows Graphics Capture is not supported"));
    }

    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd)? };
    let size = item.Size()?;
    anyhow::ensure!(size.Width > 0 && size.Height > 0, "WGC item size is zero");

    let mut d3d_device: Option<ID3D11Device> = None;
    let mut d3d_context: Option<ID3D11DeviceContext> = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d_device),
            None,
            Some(&mut d3d_context),
        )
        .or_else(|_| {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                Some(&mut d3d_context),
            )
        })?;
    }

    let d3d_device = d3d_device.ok_or_else(|| anyhow!("D3D11CreateDevice returned no device"))?;
    let d3d_context =
        d3d_context.ok_or_else(|| anyhow!("D3D11CreateDevice returned no context"))?;

    let dxgi_device: IDXGIDevice = d3d_device.cast()?;
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)? };
    let winrt_device: IDirect3DDevice = inspectable.cast()?;

    let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )?;
    let session = frame_pool.CreateCaptureSession(&item)?;
    let _ = session.SetIsCursorCaptureEnabled(false);
    let _ = session.SetIsBorderRequired(false);

    let (tx, rx) = std::sync::mpsc::sync_channel::<Direct3D11CaptureFrame>(1);
    let token = frame_pool.FrameArrived(&TypedEventHandler::<
        Direct3D11CaptureFramePool,
        IInspectable,
    >::new(move |pool, _| {
        if let Some(pool) = pool {
            if let Ok(frame) = pool.TryGetNextFrame() {
                let _ = tx.try_send(frame);
            }
        }
        Ok(())
    }))?;

    session.StartCapture()?;

    let frame_res = rx
        .recv_timeout(Duration::from_millis(900))
        .map_err(|e| anyhow!("WGC timed out waiting for frame: {e}"));

    let _ = frame_pool.RemoveFrameArrived(token);
    let _ = session.Close();
    let _ = frame_pool.Close();

    let frame = frame_res?;
    let surface = frame.Surface()?;
    let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
    let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };

    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };

    let mut staging_desc = desc;
    staging_desc.Usage = D3D11_USAGE_STAGING;
    staging_desc.BindFlags = 0;
    staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    staging_desc.MiscFlags = 0;

    let mut staging: Option<ID3D11Texture2D> = None;
    unsafe { d3d_device.CreateTexture2D(&staging_desc, None, Some(&mut staging))? };
    let staging = staging.ok_or_else(|| anyhow!("CreateTexture2D returned None"))?;

    let bgra = unsafe {
        d3d_context.CopyResource(&staging, &texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        d3d_context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;

        let width = desc.Width as usize;
        let height = desc.Height as usize;
        let row_bytes = width * 4;
        let pitch = mapped.RowPitch as usize;
        let mut out = Vec::with_capacity(row_bytes * height);
        let src_ptr = mapped.pData as *const u8;
        for y in 0..height {
            let row = std::slice::from_raw_parts(src_ptr.add(y * pitch), row_bytes);
            out.extend_from_slice(row);
        }
        d3d_context.Unmap(&staging, 0);
        out
    };
    let _ = frame.Close();

    let image = CapturedImage::new_bgra(desc.Width, desc.Height, bgra)?;
    Ok(align_to_extended_bounds(image, window))
}

#[cfg(windows)]
fn capture_window_print_window(
    hwnd: windows::Win32::Foundation::HWND,
    window: &TargetWindowInfo,
) -> Result<CapturedImage> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};

    const PW_RENDERFULLCONTENT: u32 = 0x00000002;

    let w = window.raw_window_rect.width().round() as i32;
    let h = window.raw_window_rect.height().round() as i32;
    anyhow::ensure!(w > 0 && h > 0, "window has zero dimensions");

    unsafe {
        let screen_dc = GetDC(None);
        anyhow::ensure!(!screen_dc.is_invalid(), "GetDC(NULL) failed");
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return Err(anyhow!("CreateCompatibleDC failed"));
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0);
        let hbm = match hbm {
            Ok(b) if !b.is_invalid() && !bits_ptr.is_null() => b,
            _ => {
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return Err(anyhow!("CreateDIBSection failed"));
            }
        };

        let old = SelectObject(mem_dc, hbm);
        let ok = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();

        let bytes_len = (w as usize) * (h as usize) * 4;
        let bgra = if ok {
            let mut buf = std::slice::from_raw_parts(bits_ptr as *const u8, bytes_len).to_vec();
            // Ensure alpha channel is opaque for WinRT SoftwareBitmap consumption.
            for px in buf.chunks_exact_mut(4) {
                px[3] = 255;
            }
            Some(buf)
        } else {
            None
        };

        SelectObject(mem_dc, old);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);

        let bgra = bgra.ok_or_else(|| anyhow!("PrintWindow returned FALSE"))?;
        let image = CapturedImage::new_bgra(w as u32, h as u32, bgra)?;
        Ok(align_to_extended_bounds(image, window))
    }
}

#[cfg(windows)]
fn capture_screen_rect_bitblt(rect: Rect) -> Result<CapturedImage> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
    };

    let x = rect.x1.round() as i32;
    let y = rect.y1.round() as i32;
    let w = rect.width().round() as i32;
    let h = rect.height().round() as i32;
    anyhow::ensure!(w > 0 && h > 0, "capture rect has zero dimensions");

    unsafe {
        let screen_dc = GetDC(None);
        anyhow::ensure!(!screen_dc.is_invalid(), "GetDC(NULL) failed");
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return Err(anyhow!("CreateCompatibleDC failed"));
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0);
        let hbm = match hbm {
            Ok(b) if !b.is_invalid() && !bits_ptr.is_null() => b,
            _ => {
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return Err(anyhow!("CreateDIBSection failed"));
            }
        };

        let old = SelectObject(mem_dc, hbm);
        let blt_res = BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY);

        let bytes_len = (w as usize) * (h as usize) * 4;
        let bgra = if blt_res.is_ok() {
            let mut buf = std::slice::from_raw_parts(bits_ptr as *const u8, bytes_len).to_vec();
            for px in buf.chunks_exact_mut(4) {
                px[3] = 255;
            }
            Some(buf)
        } else {
            None
        };

        SelectObject(mem_dc, old);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);

        let bgra = bgra.ok_or_else(|| anyhow!("BitBlt failed"))?;
        CapturedImage::new_bgra(w as u32, h as u32, bgra)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_distinguishes_same_page_vs_page_turn() {
        let mut page_a = vec![240u8; 200 * 200 * 4];
        // Draw dark band in top half
        for y in 40..80 {
            for x in 30..170 {
                let idx = (y * 200 + x) * 4;
                page_a[idx] = 20;
                page_a[idx + 1] = 20;
                page_a[idx + 2] = 20;
                page_a[idx + 3] = 255;
            }
        }
        let img_a = CapturedImage::new_bgra(200, 200, page_a.clone()).unwrap();

        // Slight cursor/highlight perturbation on same page
        let mut page_a_slightly_changed = page_a;
        for y in 2..6 {
            for x in 2..6 {
                let idx = (y * 200 + x) * 4;
                page_a_slightly_changed[idx] = 0;
            }
        }
        let img_a2 = CapturedImage::new_bgra(200, 200, page_a_slightly_changed).unwrap();

        // Different page: dark band in bottom half
        let mut page_b = vec![240u8; 200 * 200 * 4];
        for y in 120..170 {
            for x in 30..170 {
                let idx = (y * 200 + x) * 4;
                page_b[idx] = 20;
                page_b[idx + 1] = 20;
                page_b[idx + 2] = 20;
                page_b[idx + 3] = 255;
            }
        }
        let img_b = CapturedImage::new_bgra(200, 200, page_b).unwrap();

        let fp_a = FrameFingerprint::compute(&img_a);
        let fp_a2 = FrameFingerprint::compute(&img_a2);
        let fp_b = FrameFingerprint::compute(&img_b);

        assert!(fp_a.is_same_page(&fp_a2, 2.5));
        assert!(!fp_a.is_same_page(&fp_b, 2.5));
    }
}

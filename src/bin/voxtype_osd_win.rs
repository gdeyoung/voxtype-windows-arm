//! Native Windows on-screen display for the audio level overlay.
//!
//! The daemon publishes 16-byte [`AudioFrame`]s at 100 Hz over a named
//! pipe (`\\.\pipe\voxtype-audio-<user>`); this binary connects, keeps the
//! last few seconds in a ring buffer, and paints a scrolling waveform.
//!
//! Rendering follows the pattern that works in the Rust ecosystem
//! (`clickless-windows`, `rightkit-overlay-win`): the panel is software
//! painted into a 32bpp DIB and pushed to the screen with
//! `UpdateLayeredWindow`. There is no `WM_PAINT` round trip, so a frame
//! can never be lost between the timer and the compositor.
//!
//! The window is click-through: `WS_EX_TRANSPARENT` plus a `WM_NCHITTEST`
//! answer of `HTTRANSPARENT`, so it never steals a click from the app
//! underneath.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

use voxtype::audio::levels::AudioFrame;
use voxtype::osd::ipc::{run_one_connection, ConnectionOutcome, FrameRing};
use voxtype::osd::visual::{project_envelope, waveform_level};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDeviceCaps,
    GetMonitorInfoW, MonitorFromPoint, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
    BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, HGDIOBJ, MONITOR_DEFAULTTONEAREST,
    MONITORINFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, PostQuitMessage,
    RegisterClassW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow, HMENU,
    HWND_TOPMOST, MSG, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, ULW_ALPHA, WINDOW_EX_STYLE,
    WM_ERASEBKGND, WM_NCHITTEST, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const CLASS_NAME: PCWSTR = w!("VoxtypeOsdWin");
/// Base size at 96 DPI; scaled by the monitor's DPI at runtime.
const BASE_W: i32 = 360;
const BASE_H: i32 = 76;
/// Distance from the bottom of the work area, in base pixels.
const BASE_MARGIN_BOTTOM: i32 = 96;
const TIMER_ID: usize = 1;
/// Redraw interval.
const FRAME_INTERVAL_MS: u32 = 40;
/// Hide this long after the last frame.
const IDLE_HIDE_MS: u64 = 400;
/// Corner radius in base pixels.
const BASE_CORNER_RADIUS: i32 = 16;

const COLOR_PANEL: (u8, u8, u8) = (13, 15, 19);
const COLOR_BORDER: (u8, u8, u8) = (120, 170, 220);
const COLOR_BAR_COOL: (u8, u8, u8) = (61, 220, 151);
const COLOR_BAR_HOT: (u8, u8, u8) = (250, 190, 80);

/// Decoded frames, oldest first.
static FRAMES: Mutex<Option<FrameRing>> = Mutex::new(None);
/// Timestamp (ms) of the most recent frame.
static LAST_FRAME_MS: AtomicU64 = AtomicU64::new(0);
/// 1 while the overlay is on screen.
static VISIBLE: AtomicU32 = AtomicU32::new(0);
/// Last placement, so the window is only moved when it needs to be.
static LAST_POS: Mutex<Option<(i32, i32)>> = Mutex::new(None);
/// One-shot flag so placement diagnostics print once.
static LOGGED_PLACEMENT: AtomicBool = AtomicBool::new(false);
/// Number of frames pushed to the compositor.
static PRESENTS: AtomicU32 = AtomicU32::new(0);
static TICKS: AtomicU32 = AtomicU32::new(0);
static IPC_FRAMES: AtomicU64 = AtomicU64::new(0);
static PRESENT_FAILS: AtomicU32 = AtomicU32::new(0);

/// Verbose overlay diagnostics (`VOXTYPE_OSD_DEBUG=1`).
fn debug_enabled() -> bool {
    static DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEBUG.get_or_init(|| std::env::var_os("VOXTYPE_OSD_DEBUG").is_some())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn main() {
    #[cfg(not(windows))]
    {
        eprintln!("voxtype-osd-win: Windows-only binary; nothing to do.");
        return;
    }

    #[cfg(windows)]
    unsafe {
        // Per-monitor v2 so every coordinate is a physical pixel on this
        // display (175% scaling here); the panel then lands where the
        // arithmetic says it does.
        let dpi_ok = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
        .is_ok()
            || windows::Win32::UI::WindowsAndMessaging::SetProcessDPIAware().as_bool();
        eprintln!("voxtype-osd-win: dpi_aware={dpi_ok}");

        let hinstance =
            windows::Win32::System::LibraryLoader::GetModuleHandleW(None).expect("GetModuleHandleW");

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        // Layered + transparent + topmost + no-activate + tool window.
        let ex_style = WINDOW_EX_STYLE(
            (WS_EX_LAYERED.0
                | WS_EX_TRANSPARENT.0
                | WS_EX_TOPMOST.0
                | WS_EX_NOACTIVATE.0
                | WS_EX_TOOLWINDOW.0) as u32,
        );

        let hwnd = CreateWindowExW(
            ex_style,
            CLASS_NAME,
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        )
        .expect("CreateWindowExW");

        {
            let screen_dc = GetDC(HWND::default());
            let dpi_x = GetDeviceCaps(screen_dc, windows::Win32::Graphics::Gdi::LOGPIXELSX);
            let cx = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
            );
            let cy = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
            );
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut mi);
            eprintln!(
                "voxtype-osd-win: dpi_x={dpi_x} screen={cx}x{cy} cursor=({},{}) work=({},{})-({},{})",
                cursor.x,
                cursor.y,
                mi.rcWork.left,
                mi.rcWork.top,
                mi.rcWork.right,
                mi.rcWork.bottom
            );
            let _ = ReleaseDC(HWND::default(), screen_dc);
        }

        SetTimer(hwnd, TIMER_ID, FRAME_INTERVAL_MS, None);

        // The IPC reader runs on its own thread with its own runtime; the
        // UI thread stays in the message loop.
        std::thread::spawn(ipc_thread);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Read frames from the daemon until the pipe closes (daemon gone), then
/// exit so the supervisor can respawn a fresh overlay.
fn ipc_thread() {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("voxtype-osd-win: cannot start tokio runtime: {e}");
            return;
        }
    };

    runtime.block_on(async {
        let path = voxtype::osd::ipc::resolve_socket_path(None);
        loop {
            let outcome = run_one_connection(&path, |frame: AudioFrame| {
                LAST_FRAME_MS.store(now_ms(), Ordering::Relaxed);
                let n = IPC_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
                if debug_enabled() && (n == 1 || n % 100 == 0) {
                    eprintln!("voxtype-osd-win: ipc frame {n} (seq={})", frame.seq);
                }
                if let Ok(mut ring) = FRAMES.lock() {
                    if ring.is_none() {
                        *ring = Some(FrameRing::for_window(2.8));
                    }
                    if let Some(ring) = ring.as_mut() {
                        ring.push(frame);
                    }
                }
            })
            .await;

            match outcome {
                // The daemon closed the pipe: it is gone. Exit and let the
                // supervisor restart us.
                ConnectionOutcome::Eof => return,
                _ => {
                    eprintln!(
                        "voxtype-osd-win: ipc connection ended ({outcome:?}), reconnecting"
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            }
        }
    });
}

#[cfg(windows)]
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            tick(hwnd);
            LRESULT(0)
        }
        WM_NCHITTEST => {
            // Click-through: never take the click.
            LRESULT(-1)
        }
        WM_ERASEBKGND => {
            LRESULT(1)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Timer tick: hide the overlay once the audio stops, otherwise render a
/// fresh frame and push it to the compositor.
#[cfg(windows)]
unsafe fn tick(hwnd: HWND) {
    let ticks = TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    let last = LAST_FRAME_MS.load(Ordering::Relaxed);
    let active = last != 0 && now_ms().saturating_sub(last) < IDLE_HIDE_MS;
    if ticks % 60 == 0 && debug_enabled() {
        eprintln!(
            "voxtype-osd-win: tick {ticks} active={active} last={last} ipc_frames={} presents={}",
            IPC_FRAMES.load(Ordering::Relaxed),
            PRESENTS.load(Ordering::Relaxed)
        );
    }

    if !active {
        if VISIBLE.swap(0, Ordering::Relaxed) == 1 {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        return;
    }

    let (x, y, w, h, scale) = place();
    if w <= 0 || h <= 0 {
        return;
    }

    let frames: Vec<AudioFrame> = match FRAMES.lock() {
        Ok(ring) => ring.as_ref().map(|r| r.iter().collect()).unwrap_or_default(),
        Err(_) => Vec::new(),
    };

    let mut buf = vec![0u8; (w * h * 4) as usize];
    render(&frames, &mut buf, w as usize, h as usize, scale);

    present(hwnd, x, y, w, h, &buf);

    if VISIBLE.swap(1, Ordering::Relaxed) == 0 {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

/// Move the panel to the bottom centre of the work area under the cursor.
/// Returns the physical placement and the DPI scale.
#[cfg(windows)]
unsafe fn place() -> (i32, i32, i32, i32, f32) {
    let screen_dc = GetDC(HWND::default());
    if screen_dc.is_invalid() {
        return (0, 0, 0, 0, 1.0);
    }
    let dpi_x = GetDeviceCaps(screen_dc, windows::Win32::Graphics::Gdi::LOGPIXELSX);
    let scale = if dpi_x > 0 {
        dpi_x as f32 / 96.0
    } else {
        1.0
    };
    let w = (BASE_W as f32 * scale).round() as i32;
    let h = (BASE_H as f32 * scale).round() as i32;

    let mut cursor = POINT::default();
    let _ = GetCursorPos(&mut cursor);
    let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = GetMonitorInfoW(monitor, &mut mi);
    let work = mi.rcWork;
    let margin = (BASE_MARGIN_BOTTOM as f32 * scale).round() as i32;
    let x = work.left + (work.right - work.left - w) / 2;
    let y = work.bottom - h - margin;

    {
        let mut last_pos = LAST_POS.lock().unwrap();
        let moved = *last_pos != Some((x, y));
        *last_pos = Some((x, y));
        if moved && !LOGGED_PLACEMENT.swap(true, Ordering::Relaxed) {
            eprintln!("voxtype-osd-win: placement x={x} y={y} w={w} h={h} scale={scale}");
        }
    }

    let _ = ReleaseDC(HWND::default(), screen_dc);
    (x, y, w, h, scale)
}

/// Push a premultiplied BGRA frame to the screen with `UpdateLayeredWindow`.
#[cfg(windows)]
unsafe fn present(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, buf: &[u8]) {
    let screen_dc = GetDC(HWND::default());
    if screen_dc.is_invalid() {
        report_present_failure("GetDC");
        return;
    }
    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_invalid() {
        report_present_failure("CreateCompatibleDC");
        let _ = ReleaseDC(HWND::default(), screen_dc);
        return;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: windows::Win32::Graphics::Gdi::BI_RGB.0,
            ..Default::default()
        },
        bmiColors: [windows::Win32::Graphics::Gdi::RGBQUAD::default(); 1],
    };

    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let dib = match CreateDIBSection(
        mem_dc,
        &bmi,
        DIB_RGB_COLORS,
        &mut bits,
        HANDLE::default(),
        0,
    ) {
        Ok(dib) => dib,
        Err(e) => {
            eprintln!("voxtype-osd-win: CreateDIBSection failed: {e}");
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(HWND::default(), screen_dc);
            return;
        }
    };
    let previous = SelectObject(mem_dc, dib);

    if !bits.is_null() {
        std::ptr::copy_nonoverlapping(buf.as_ptr(), bits as *mut u8, buf.len());
    }

    // Topmost, no activation, and sized to the frame.
    let _ = SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        x,
        y,
        w,
        h,
        SWP_NOACTIVATE,
    );

    let dest = POINT { x, y };
    let size = SIZE { cx: w, cy: h };
    let source = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };

    let result = UpdateLayeredWindow(
        hwnd,
        screen_dc,
        Some(&dest),
        Some(&size),
        mem_dc,
        Some(&source),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );

    let count = PRESENTS.fetch_add(1, Ordering::Relaxed) + 1;
    if count == 1 || count % 250 == 0 {
        match &result {
            Ok(()) => eprintln!("voxtype-osd-win: presented frame {count} at ({x},{y}) {w}x{h}"),
            Err(e) => eprintln!("voxtype-osd-win: UpdateLayeredWindow failed: {e}"),
        }
    }

    let _ = SelectObject(mem_dc, previous);
    let _ = DeleteObject(HGDIOBJ(dib.0));
    let _ = DeleteDC(mem_dc);
    let _ = ReleaseDC(HWND::default(), screen_dc);
}

/// Report a presentation failure without flooding the log.
fn report_present_failure(stage: &str) {
    let n = PRESENT_FAILS.fetch_add(1, Ordering::Relaxed) + 1;
    if n <= 3 || n % 100 == 0 {
        eprintln!(
            "voxtype-osd-win: present failed at {stage} (failures={n}) last_error={:?}",
            unsafe { windows::Win32::Foundation::GetLastError() }
        );
    }
}

/// Composite a source colour over the destination using premultiplied
/// alpha (what `UpdateLayeredWindow` expects with `ULW_ALPHA`).
fn blend(buf: &mut [u8], idx: usize, r: u8, g: u8, b: u8, a: f32) {
    if a <= 0.0 {
        return;
    }
    let sa = a.clamp(0.0, 1.0);
    let i = idx * 4;
    let dr = buf[i + 2] as f32;
    let dg = buf[i + 1] as f32;
    let db = buf[i] as f32;
    // Source is straight alpha; the destination is premultiplied.
    let out_r = r as f32 * sa + dr * (1.0 - sa);
    let out_g = g as f32 * sa + dg * (1.0 - sa);
    let out_b = b as f32 * sa + db * (1.0 - sa);
    buf[i] = (out_b * sa).round().clamp(0.0, 255.0) as u8;
    buf[i + 1] = (out_g * sa).round().clamp(0.0, 255.0) as u8;
    buf[i + 2] = (out_r * sa).round().clamp(0.0, 255.0) as u8;
    buf[i + 3] = (sa * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Is the pixel inside a rounded rectangle of the given size and radius?
fn inside_rounded(x: i32, y: i32, w: i32, h: i32, r: i32) -> bool {
    if r <= 0 {
        return true;
    }
    let cx = if x < r {
        r
    } else if x >= w - r {
        w - r - 1
    } else {
        x
    };
    let cy = if y < r {
        r
    } else if y >= h - r {
        h - r - 1
    } else {
        y
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

/// Number of waveform columns across the panel.
const WAVEFORM_COLUMNS: usize = 64;

/// How much history the waveform shows, in level frames (100 Hz, so 280
/// frames is 2.8 seconds).
const WAVEFORM_WINDOW_FRAMES: f64 = 280.0;

/// Display gain applied on top of the shared curve's neutral setting.
///
/// The shared curve puts its floor at -48 dBFS, which a laptop mic only
/// reaches in a shout: normal speech peaks around -40 dBFS and would draw
/// as a sliver. 12 dB of extra gain moves the floor to -60 dBFS and full
/// scale to -12 dBFS, so ordinary speech fills a readable part of the card.
const WAVEFORM_GAIN_DB: f32 = 12.0;

/// Draw the waveform panel into the premultiplied BGRA buffer.
fn render(frames: &[AudioFrame], buf: &mut [u8], w: usize, h: usize, scale: f32) {
    buf.fill(0);

    let wf = w as f32;
    let hf = h as f32;
    let radius = (BASE_CORNER_RADIUS as f32 * scale).round() as i32;

    // Panel: dark background, rounded corners cut out with alpha 0.
    for y in 0..h {
        for x in 0..w {
            if !inside_rounded(x as i32, y as i32, w as i32, h as i32, radius) {
                continue;
            }
            let idx = y * w + x;
            blend(buf, idx, COLOR_PANEL.0, COLOR_PANEL.1, COLOR_PANEL.2, 1.0);
        }
    }

    // Faint border ring just inside the edge.
    let border = (1.0 * scale).max(1.0);
    for y in 0..h {
        for x in 0..w {
            let edge = (x as f32)
                .min((w - 1 - x) as f32)
                .min(y as f32)
                .min((h - 1 - y) as f32);
            if edge < border {
                let idx = y * w + x;
                blend(buf, idx, COLOR_BORDER.0, COLOR_BORDER.1, COLOR_BORDER.2, 0.30);
            }
        }
    }

    if frames.is_empty() {
        return;
    }

    // Waveform area inside the panel.
    let pad_x = 14.0 * scale;
    let pad_y = 12.0 * scale;
    let area_x0 = pad_x;
    let area_w = (wf - pad_x * 2.0).max(1.0);
    let area_y0 = pad_y;
    let area_h = (hf - pad_y * 2.0).max(1.0);
    let mid = area_y0 + area_h / 2.0;
    let half_max = area_h / 2.0;

    // Scrolling envelope, projected with the same shared math the Linux
    // frontends use: the newest `WAVEFORM_WINDOW_FRAMES` frames land on
    // pixel columns, oldest on the left.
    let columns = project_envelope(
        &frames,
        WAVEFORM_COLUMNS,
        WAVEFORM_WINDOW_FRAMES,
        0.0,
    );
    let step = area_w / WAVEFORM_COLUMNS as f32;
    let bar_w = (step * 0.55).max(1.0);

    // Dim zero line so the panel reads as a waveform display at rest.
    let base_y = mid.round() as i32;
    let x_lo = area_x0 as i32;
    let x_hi = (area_x0 + area_w) as i32;
    for px in x_lo..x_hi {
        if px < 0 || px as usize >= w {
            continue;
        }
        if base_y < 0 || base_y as usize >= h {
            continue;
        }
        blend(
            buf,
            base_y as usize * w + px as usize,
            COLOR_BAR_COOL.0,
            COLOR_BAR_COOL.1,
            COLOR_BAR_COOL.2,
            0.18,
        );
    }

    for (col, column) in columns.iter().enumerate() {
        // Signed display heights: `max` is the top of the bar, `min` the
        // bottom, both relative to the centre line.
        let top = waveform_level(column.max, WAVEFORM_GAIN_DB);
        let bottom = waveform_level(column.min, WAVEFORM_GAIN_DB);
        if top <= 0.002 && bottom >= -0.002 {
            continue;
        }

        // Cool green at low levels, amber when the signal is hot.
        let level = top.max(-bottom);
        let color = if level > 0.75 {
            COLOR_BAR_HOT
        } else {
            COLOR_BAR_COOL
        };

        let x_center = area_x0 + (col as f32 + 0.5) * step;
        let half_w = bar_w / 2.0;
        let x_start = (x_center - half_w).floor() as i32;
        let x_end = (x_center + half_w).ceil() as i32;
        let y_start = (mid - top * half_max).floor() as i32;
        let y_end = (mid - bottom * half_max).ceil() as i32;

        for px in x_start..x_end {
            if px < 0 || px as usize >= w {
                continue;
            }
            for py in y_start..y_end {
                if py < 0 || py as usize >= h {
                    continue;
                }
                blend(buf, py as usize * w + px as usize, color.0, color.1, color.2, 0.95);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 630;
    const H: usize = 133;
    const SCALE: f32 = 1.75;

    fn frames(amplitude: f32, count: u32) -> Vec<AudioFrame> {
        (0..count)
            .map(|seq| AudioFrame {
                seq,
                min: -amplitude,
                max: amplitude,
                peak_dbfs: if amplitude > 0.0 {
                    20.0 * amplitude.log10()
                } else {
                    -120.0
                },
            })
            .collect()
    }

    /// Rows that hold a bright waveform pixel (not the dim zero line).
    fn waveform_rows(buf: &[u8]) -> Vec<usize> {
        let mut rows = Vec::new();
        for y in 0..H {
            for x in 0..W {
                let i = (y * W + x) * 4;
                let b = buf[i];
                let g = buf[i + 1];
                let r = buf[i + 2];
                let a = buf[i + 3];
                if a > 100 && g > 120 && g > r + 40 && g > b + 40 {
                    rows.push(y);
                }
            }
        }
        rows
    }

    fn render_to_buf(frames: &[AudioFrame]) -> Vec<u8> {
        let mut buf = vec![0u8; W * H * 4];
        render(frames, &mut buf, W, H, SCALE);
        buf
    }

    /// A laptop mic at normal speaking distance peaks around -40 dBFS.
    /// That has to draw a clearly visible band, not a flat line: the old
    /// linear-amplitude rendering made ordinary speech look like silence.
    #[test]
    fn quiet_speech_draws_a_visible_waveform() {
        let buf = render_to_buf(&frames(0.01, 280));
        let rows = waveform_rows(&buf);
        assert!(!rows.is_empty(), "no waveform pixels drawn for -40 dBFS");
        let extent = rows.iter().max().unwrap() - rows.iter().min().unwrap() + 1;
        assert!(
            extent >= 24,
            "waveform spans only {extent} rows; expected a clearly visible band"
        );
    }

    /// The noise floor must stay out of the way.
    #[test]
    fn noise_floor_draws_nothing() {
        let buf = render_to_buf(&frames(0.0001, 280));
        assert!(
            waveform_rows(&buf).is_empty(),
            "noise floor should not draw waveform pixels"
        );
    }

    /// Silence keeps the panel alive with the dim zero line only.
    #[test]
    fn silence_draws_only_the_zero_line() {
        let buf = render_to_buf(&frames(0.0, 280));
        assert!(
            waveform_rows(&buf).is_empty(),
            "silence should not draw waveform pixels"
        );
    }
}


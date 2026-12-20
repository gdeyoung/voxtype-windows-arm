//! Windows text-output test.
//!
//! The SendInput path has to land real characters in a real window. This
//! creates a plain Win32 EDIT control, gives it focus, runs the output
//! chain, and reads the control's text back.
//!
//! That is the only honest check: a `SendInput` call that returns 1 proves
//! the call was accepted, not that a character was delivered. The first
//! version of the Windows injector omitted `KEYEVENTF_UNICODE` and sent only
//! a key-up, so `SendInput` returned success and nothing ever appeared.
//!
//! Run:  target/aarch64-pc-windows-msvc/release/test-output.exe

use voxtype::output::windows::WindowsOutput;
use voxtype::output::TextOutput;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetWindowTextW,
    GetWindowThreadProcessId, HMENU, PeekMessageW, RegisterClassExW, SetForegroundWindow,
    SetWindowTextW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSEXW, WS_CHILD,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE, ES_MULTILINE, PM_REMOVE,
};

const EDIT_CLASS: &str = "EDIT";
const PARENT_CLASS: &str = "VoxTypeOutputTestParent";

unsafe extern "system" fn parent_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn make_class(name: &str, hinstance: HINSTANCE) {
    // Keep the wide string alive: a temporary Vec would be dropped before
    // RegisterClassExW reads the pointer and the class name would be garbage.
    let class_name = wide(name);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(parent_wndproc),
        hInstance: hinstance,
        lpszClassName: windows::core::PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        let atom = RegisterClassExW(&wc);
        assert_ne!(atom, 0, "RegisterClassExW failed for {name}");
    }
}

/// Create an EDIT control, focus it, and hand back the HWND.
fn create_focused_edit() -> HWND {
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let hinstance = HINSTANCE(hinstance.0);
        make_class(PARENT_CLASS, hinstance);

        let parent_name = wide("test");
        let parent = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            windows::core::PCWSTR(wide(PARENT_CLASS).as_ptr()),
            windows::core::PCWSTR(parent_name.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100,
            100,
            600,
            200,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        )
        .expect("create parent window");

        let edit_class = wide(EDIT_CLASS);
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            windows::core::PCWSTR(edit_class.as_ptr()),
            windows::core::PCWSTR(std::ptr::null()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_MULTILINE as u32),
            0,
            0,
            500,
            100,
            parent,
            HMENU::default(),
            hinstance,
            None,
        )
        .expect("create edit control");

        SetForegroundWindow(parent).ok();

        // SetForegroundWindow is refused when the calling process is not the
        // foreground one. Attach our thread to the current foreground
        // thread's input queue first, then the call is honoured.
        let fg = GetForegroundWindow();
        let fg_thread = GetWindowThreadProcessId(fg, None);
        let our_thread = GetCurrentThreadId();
        if fg_thread != 0 && fg_thread != our_thread {
            AttachThreadInput(our_thread, fg_thread, true);
        }
        SetForegroundWindow(parent).ok();
        SetFocus(edit).ok();
        if fg_thread != 0 && fg_thread != our_thread {
            AttachThreadInput(our_thread, fg_thread, false);
        }
        assert_eq!(GetFocus(), edit, "edit control did not take focus");
        assert_eq!(
            GetForegroundWindow(),
            parent,
            "parent window did not become foreground"
        );

        edit
    }
}

/// Pump the message queue for a while so the edit control actually processes
/// the `WM_CHAR` messages the injected keys generate.
fn pump(ms: u64) {
    unsafe {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < deadline {
            let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

fn read_text(hwnd: HWND) -> String {
    unsafe {
        let mut buf = vec![0u16; 1024];
        let n = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn main() {
    let edit = create_focused_edit();

    let cases = [
        ("ascii", "hello voxtype"),
        ("punctuation", "line one, line two! (really?) [yes] #1 50% $9.99"),
        ("unicode", "café naïve ünïcode ✓ 日本語"),
        ("emoji", "ship it 🚀🎉 done"),
        ("whitespace", "tab\tseparated and trailing space "),
    ];

    let mut failures = Vec::new();
    for (name, text) in cases {
        // Clear the control first.
        unsafe {
            SetWindowTextW(edit, windows::core::PCWSTR(std::ptr::null()));
        }
        let before = read_text(edit);

        let out = WindowsOutput::new(false, None, 0);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let result = rt.block_on(out.output(text));
        pump(250);

        let got = read_text(edit);
        let fg = unsafe { GetForegroundWindow() };
        let ok = result.is_ok() && got == text;
        println!(
            "{name:12} ok={ok} got={got:?} expected={text:?} fg={:?} edit={:?}",
            fg.0, edit.0
        );
        if !ok {
            if let Err(e) = &result {
                println!("               error: {e}");
            }
            failures.push(name);
        }
    }

    if failures.is_empty() {
        println!("ALL CHECKS PASSED");
    } else {
        println!("FAILED: {failures:?}");
        std::process::exit(1);
    }
}

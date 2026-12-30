//! The Windows notification-area (tray) icon.
//!
//! The daemon owns the icon, because the daemon is the thing that is always
//! running. That makes the icon the app's one front door on Windows: clicking
//! it opens the settings window, and the context menu carries the actions
//! that would otherwise need a terminal.
//!
//! The implementation is native Win32 -- `Shell_NotifyIconW` over a hidden
//! message window -- so it costs one window and one thread in the daemon, and
//! it behaves like every other notification-area icon on the desktop.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetMessageW, LoadImageW, PostMessageW, RegisterClassW, SetForegroundWindow,
    TrackPopupMenu, TranslateMessage, HMENU, IDI_APPLICATION, IMAGE_ICON, IMAGE_FLAGS,
    LR_DEFAULTSIZE, LR_LOADFROMFILE, MF_SEPARATOR, MF_STRING, MSG, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TRACK_POPUP_MENU_FLAGS, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
};

use crate::tray_state::TrayState;

/// The message the icon sends back when the user clicks it.
const WM_TRAY: u32 = WM_APP + 1;
/// The message that tells the tray the daemon's state changed.
const WM_TRAY_STATE: u32 = WM_APP + 2;

/// The id Windows gives our icon in the notification area.
const TRAY_ICON_ID: u32 = 1;
/// The window class the tray's hidden window registers under.
const TRAY_CLASS: &str = "VoxtypeTrayWindow";

/// Menu command ids.
const MENU_SETTINGS: u32 = 100;
const MENU_TOGGLE_RECORDING: u32 = 101;
const MENU_OPEN_LOGS: u32 = 102;
const MENU_QUIT: u32 = 103;
const MENU_RESTART: u32 = 104;
const MENU_FIX_MIC: u32 = 105;

/// A double click sends the button-up that ends the first click, then the
/// double click itself, then another button-up. This remembers that a double
/// click is in progress so the window opens once and not twice.
static DOUBLE_CLICK: AtomicBool = AtomicBool::new(false);

/// What the tray icon and the daemon share.
struct Shared {
    /// The state the icon is showing.
    state: Mutex<TrayState>,
    /// Set when the user asks the daemon to quit from the menu.
    quit: AtomicBool,
    /// Set when the user asks the daemon to restart from the menu. A
    /// restart is how a setting that needs one takes effect.
    restart: AtomicBool,
    /// Set when the user asks for the microphone fix from the menu: the
    /// audio service restart that unwedges a silent mic (`audio.mic_autofix`).
    fix_mic: AtomicBool,
    /// The tray's hidden window, once it exists. Kept as an integer because
    /// `HWND` holds a raw pointer, which cannot cross a thread boundary.
    hwnd: AtomicIsize,
    /// Where the daemon writes its state, so the menu can tell whether a
    /// recording is in progress.
    state_file: Mutex<Option<PathBuf>>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            state: Mutex::new(TrayState::Idle),
            quit: AtomicBool::new(false),
            restart: AtomicBool::new(false),
            fix_mic: AtomicBool::new(false),
            hwnd: AtomicIsize::new(0),
            state_file: Mutex::new(None),
        }
    }
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

fn shared() -> &'static Arc<Shared> {
    SHARED.get_or_init(|| Arc::new(Shared::default()))
}

/// The daemon's handle on the notification-area icon.
pub struct TrayRuntime {
    shared: Arc<Shared>,
    /// The thread running the message loop. It ends when the daemon exits.
    _thread: Option<std::thread::JoinHandle<()>>,
}

impl TrayRuntime {
    /// Start the notification-area icon.
    ///
    /// Returns `None` when the icon could not be created. The daemon has to
    /// keep running either way: a missing tray icon is an inconvenience, not
    /// a reason to stop dictating.
    pub fn start_for_daemon(config: &crate::config::Config) -> Option<Self> {
        if !config.tray.enabled {
            tracing::info!("Notification-area icon disabled by configuration");
            return None;
        }

        let shared = shared().clone();
        if let Ok(mut slot) = shared.state_file.lock() {
            *slot = config.resolve_state_file();
        }
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("voxtype-tray".into())
            .spawn(move || run(thread_shared))
            .ok()?;

        Some(Self {
            shared,
            _thread: Some(thread),
        })
    }

    /// Show a new state. The icon and the tooltip follow it.
    pub fn update(&self, state: TrayState) {
        if let Ok(mut current) = self.shared.state.lock() {
            if *current == state {
                return;
            }
            *current = state;
        }
        self.post(WM_TRAY_STATE);
    }

    /// Whether the user asked the daemon to quit from the tray menu.
    pub fn quit_requested(&self) -> bool {
        self.shared.quit.load(Ordering::SeqCst)
    }

    /// Whether the user asked the daemon to restart from the tray menu.
    pub fn restart_requested(&self) -> bool {
        self.shared.restart.load(Ordering::SeqCst)
    }

    /// Whether the user asked for the microphone fix from the tray menu.
    /// Reading it clears the request: the daemon keeps running after it.
    pub fn fix_mic_requested(&self) -> bool {
        self.shared.fix_mic.swap(false, Ordering::SeqCst)
    }

    fn post(&self, message: u32) {
        let hwnd = self.shared.hwnd.load(Ordering::SeqCst);
        if hwnd == 0 {
            return;
        }
        unsafe {
            let _ = PostMessageW(HWND(hwnd as *mut _), message, WPARAM(0), LPARAM(0));
        }
    }
}

/// Run the tray's message loop until the process ends.
fn run(shared: Arc<Shared>) {
    unsafe {
        let Ok(instance) = GetModuleHandleW(None) else {
            tracing::warn!("Could not read the module handle for the tray icon");
            return;
        };

        let class = wide(TRAY_CLASS);
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        // Registering twice is only an error in the sense that the class
        // already exists; the window still comes up.
        let _ = RegisterClassW(&window_class);

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND::default(),
            HMENU::default(),
            instance,
            None,
        ) else {
            tracing::warn!("Could not create the notification-area window");
            return;
        };
        shared.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);

        let icons = Icons::load();
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icons.idle,
            szTip: tip("Voxtype"),
            ..Default::default()
        };
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            tracing::warn!("Could not add the notification-area icon");
            return;
        }
        tracing::info!("Notification-area icon ready");

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

/// The window procedure for the tray's hidden window.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TRAY => {
            match lparam.0 as u32 {
                WM_LBUTTONUP => {
                    // Skip the button-up that follows a double click so the
                    // window opens once, not twice.
                    if !DOUBLE_CLICK.swap(false, Ordering::SeqCst) {
                        open_settings();
                    }
                }
                WM_LBUTTONDBLCLK => {
                    DOUBLE_CLICK.store(true, Ordering::SeqCst);
                }
                WM_RBUTTONUP => show_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY_STATE => {
            refresh(hwnd);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Redraw the icon and the tooltip for the current state.
fn refresh(hwnd: HWND) {
    unsafe {
        let state = *shared().state.lock().unwrap_or_else(|e| e.into_inner());
        let icons = Icons::load();
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_TIP,
            hIcon: icons.for_state(state),
            szTip: tip(&format!("Voxtype - {}", state.tooltip_body())),
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

/// Show the context menu and run whatever the user picked.
fn show_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };

        let settings = wide("Settings...");
        let _ = AppendMenuW(menu, MF_STRING, MENU_SETTINGS as usize, PCWSTR(settings.as_ptr()));

        // Name the action for what it will do, not for what the app is.
        let recording = wide(if recording_now() {
            "Stop dictation"
        } else {
            "Start dictation"
        });
        let _ = AppendMenuW(menu, MF_STRING, MENU_TOGGLE_RECORDING as usize, PCWSTR(recording.as_ptr()));

        let logs = wide("Open logs folder");
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN_LOGS as usize, PCWSTR(logs.as_ptr()));

        let restart = wide("Restart Voxtype");
        let _ = AppendMenuW(menu, MF_STRING, MENU_RESTART as usize, PCWSTR(restart.as_ptr()));

        let fix_mic = wide("Fix microphone (restart audio service)");
        let _ = AppendMenuW(menu, MF_STRING, MENU_FIX_MIC as usize, PCWSTR(fix_mic.as_ptr()));

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        let quit = wide("Quit Voxtype");
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT as usize, PCWSTR(quit.as_ptr()));

        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        // The menu needs its window in the foreground to dismiss properly.
        let _ = SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(
            menu,
            TRACK_POPUP_MENU_FLAGS(TPM_RIGHTBUTTON.0 | TPM_RETURNCMD.0),
            point.x,
            point.y,
            0,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        // Let the menu close before the next command runs.
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));

        // Which item did the user pick? Log it: a menu that returns the
        // wrong id looks exactly like a menu that does nothing.
        let selected = (command.0 as u32) & 0xFFFF;
        tracing::info!("Notification-area menu: command {selected}");

        match selected {
            MENU_SETTINGS => open_settings(),
            MENU_TOGGLE_RECORDING => toggle_recording(),
            MENU_OPEN_LOGS => open_logs(),
            MENU_RESTART => {
                tracing::info!("Restart requested from the notification-area icon");
                shared().restart.store(true, Ordering::SeqCst);
            }
            MENU_FIX_MIC => {
                tracing::info!("Microphone fix requested from the notification-area icon");
                shared().fix_mic.store(true, Ordering::SeqCst);
            }
            MENU_QUIT => {
                tracing::info!("Quit requested from the notification-area icon");
                shared().quit.store(true, Ordering::SeqCst);
            }
            _ => {}
        }
    }
}

/// Open the settings window.
fn open_settings() {
    if let Err(reason) = crate::settings_win::open() {
        tracing::warn!(reason = %reason, "Could not open the settings window");
    }
}

/// Ask the daemon to start or stop a recording.
///
/// The daemon reads the same trigger file the `voxtype record` command
/// writes, so this is the same path a terminal would take.
fn toggle_recording() {
    let runtime_dir = crate::config::Config::runtime_dir();
    let start = runtime_dir.join("start");
    let stop = runtime_dir.join("stop");

    // Mirror the command: whichever trigger matches the daemon's current
    // state is the one to write.
    let recording = recording_now();
    let target = if recording { &stop } else { &start };
    if let Err(e) = std::fs::write(target, "tray\n") {
        tracing::warn!(error = %e, path = %target.display(), "Could not write the record trigger");
    }
}

/// Whether the daemon is recording right now.
///
/// The state file is the daemon's own record of what it is doing, so the
/// menu names the action that matches it.
fn recording_now() -> bool {
    let state_path = shared().state_file.lock().ok().and_then(|slot| slot.clone());
    let state = state_path
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let state = state.trim();
    state.eq_ignore_ascii_case("recording") || state.eq_ignore_ascii_case("streaming")
}

/// Open the log folder in Explorer.
fn open_logs() {
    let dir = crate::config::Config::runtime_dir();
    let _ = std::process::Command::new("explorer.exe")
        .arg(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// The two icons the tray uses.
struct Icons {
    idle: windows::Win32::UI::WindowsAndMessaging::HICON,
    recording: windows::Win32::UI::WindowsAndMessaging::HICON,
}

impl Icons {
    fn for_state(&self, state: TrayState) -> windows::Win32::UI::WindowsAndMessaging::HICON {
        match state {
            TrayState::Recording => self.recording,
            _ => self.idle,
        }
    }

    /// Load the bundled icons.
    ///
    /// Windows wants an `.ico`, and the project ships PNGs. Rather than pull
    /// in an image decoder, the PNG is wrapped in an `.ico` container and
    /// written to the runtime folder -- Windows reads PNG-compressed icons
    /// directly. When that fails the tray falls back to the system icon so
    /// the app still has a presence in the notification area.
    fn load() -> Self {
        let idle = load_icon(include_bytes!("../assets/icon.png"), "voxtype-tray.ico");
        let recording = load_icon(
            include_bytes!("../assets/icon-recording.png"),
            "voxtype-tray-recording.ico",
        );
        Self { idle, recording }
    }
}

/// The application icon, loaded on demand.
///
/// The settings window uses it so the window carries the app's identity
/// instead of the default generic one.
pub fn app_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
    load_icon(include_bytes!("../assets/icon.png"), "voxtype-app.ico")
}

/// Wrap a PNG in an `.ico` container and load it as an icon.
fn load_icon(png: &[u8], name: &str) -> windows::Win32::UI::WindowsAndMessaging::HICON {
    let dir = crate::config::Config::runtime_dir();
    let path = dir.join(name);
    if std::fs::create_dir_all(&dir).is_ok() {
        if let Some(ico) = png_as_ico(png) {
            if std::fs::write(&path, ico).is_ok() {
                if let Some(icon) = load_icon_file(&path) {
                    return icon;
                }
            }
        }
    }
    fallback_icon()
}

/// Load an `.ico` from disk.
fn load_icon_file(path: &Path) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        LoadImageW(
            None,
            PCWSTR(wide.as_ptr()),
            IMAGE_ICON,
            0,
            0,
            IMAGE_FLAGS(LR_LOADFROMFILE.0 | LR_DEFAULTSIZE.0),
        )
    };
    handle
        .ok()
        .map(|handle| windows::Win32::UI::WindowsAndMessaging::HICON(handle.0))
}

/// The system application icon, used when the bundled icons cannot load.
fn fallback_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
    unsafe {
        match LoadImageW(
            None,
            IDI_APPLICATION,
            IMAGE_ICON,
            0,
            0,
            IMAGE_FLAGS(LR_DEFAULTSIZE.0),
        ) {
            Ok(handle) => windows::Win32::UI::WindowsAndMessaging::HICON(handle.0),
            Err(_) => windows::Win32::UI::WindowsAndMessaging::HICON::default(),
        }
    }
}

/// Wrap a PNG in an `.ico` container.
///
/// The `.ico` format is a six-byte header, one sixteen-byte directory entry
/// per image, and then the image data. Windows Vista and later read the PNG
/// bytes inside an icon directly, so the image does not have to be decoded
/// and re-encoded.
fn png_as_ico(png: &[u8]) -> Option<Vec<u8>> {
    // The PNG header is eight bytes of signature, then an IHDR chunk whose
    // payload starts with the width and height.
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    if width == 0 || height == 0 || width > 256 || height > 256 {
        return None;
    }

    // A dimension of 256 is written as zero in the directory entry.
    let dimension = |value: u32| if value == 256 { 0u8 } else { value as u8 };

    let mut ico = Vec::with_capacity(6 + 16 + png.len());
    ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    ico.extend_from_slice(&1u16.to_le_bytes()); // one image
    ico.push(dimension(width));
    ico.push(dimension(height));
    ico.push(0); // palette size
    ico.push(0); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // colour planes
    ico.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes()); // offset of the image data
    ico.extend_from_slice(png);
    Some(ico)
}

/// A null-terminated wide string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A fixed-size wide string for the notification icon's tip.
fn tip(text: &str) -> [u16; 128] {
    let mut buffer = [0u16; 128];
    for (slot, value) in buffer.iter_mut().zip(text.encode_utf16()) {
        *slot = value;
    }
    buffer
}

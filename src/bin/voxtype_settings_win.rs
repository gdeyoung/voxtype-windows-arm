//! Windows ARM64 settings GUI — a native Win32 window generated from the
//! same config schema the TUI and `voxtype config set` use.
//!
//! Why a separate binary rather than a daemon subcommand: the daemon runs
//! as a background scheduled task with no console. The settings window is a
//! user-facing foreground app that must survive the daemon restarting, and
//! it must be launchable from the Start menu without going through the
//! daemon at all.
//!
//! Why generated rather than hand-written: the schema is the single source
//! of truth for which keys exist, what they are called, what values are
//! legal, and which need a daemon restart. A hand-written panel would drift
//! from `voxtype configure` the moment a key is added upstream. Here the
//! panel is built by walking `schema::scalar_keys()`, so it cannot drift.
//!
//! Layout is a three-pane Fluent-style editor: a navigation rail (an
//! owner-drawn listbox) picks the section, a middle owner-drawn list shows
//! every setting in that section with its current value on the right, and a
//! card-based detail pane on the right edits the selected setting with a
//! control matched to its type — a checkbox for a bool, a dropdown for a
//! closed enum, a text field otherwise. A remote-engine key (address or
//! port) edits the address and port together, with Browse and Test
//! connection in an Actions card.
//!
//! The visual language is a dark theme drawn with GDI: Segoe UI Variable
//! Text at four roles (title, strong, body, caption), rounded cards, an
//! accent bar on the selected row, and a DWM dark title bar. The window is
//! per-monitor DPI aware and relaid out on `WM_SIZE`.
//!
//! Value edits are validated with `schema::validate_value` and written with
//! `config_set::set_key`, so the GUI accepts exactly the values
//! `voxtype config set` accepts and produces the same TOML.
//!
//! Windows-only. The unix build keeps the ratatui TUI.

#![cfg(windows)]
// A GUI subsystem binary: launched from the Start menu it must not open a
// console window behind the settings panel. The panic dialog is what
// reports a failure, since there is nowhere for a panic message to go
// without a console.
#![windows_subsystem = "windows"]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    BOOL, COLORREF, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, TRUE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush, DeleteObject,
    DrawTextW, EndPaint, FillRect, FillRgn, FrameRgn, GetTextExtentPoint32W, InvalidateRect,
    LineTo, MoveToEx, SelectObject,
    ScreenToClient, SetBkColor, SetBkMode, SetTextColor, SetViewportOrgEx, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE,
    FW_NORMAL, FW_SEMIBOLD, HBRUSH, HDC, HFONT, HGDIOBJ, OPAQUE, PAINTSTRUCT, PS_SOLID,
    TRANSPARENT,
    DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP,
    DT_VCENTER, DT_WORDBREAK,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, SetWindowTheme, DRAWITEMSTRUCT, EM_SETSEL, INITCOMMONCONTROLSEX,
    ICC_STANDARD_CLASSES, MEASUREITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EnumChildWindows, GetClientRect, GetMessageW, GetWindowRect,
    GetWindowLongPtrW, LoadCursorW, MoveWindow, PostMessageW, PostQuitMessage, RegisterClassW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, SetTimer,
    ShowWindow, TranslateMessage,    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX,
    CB_ADDSTRING, CB_GETCURSEL, CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_SETCURSEL, CBS_DROPDOWN,
CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL, ES_NUMBER,
    GWLP_USERDATA, HMENU, IDC_ARROW, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL,
    MB_ICONERROR, MB_OK, MessageBoxW, MINMAXINFO, MSG, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE,
    WINDOW_STYLE,
    WNDCLASSW, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_PRINT,
    WM_PRINTCLIENT, PRF_CHILDREN,
    WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_DRAWITEM,
    WM_ERASEBKGND, WM_GETMINMAXINFO, WM_GETTEXT, WM_GETTEXTLENGTH, WM_MEASUREITEM,
    WM_NCHITTEST, WM_PAINT, WM_SETFONT, WM_SETICON, WM_SIZE, WM_TIMER, WS_CHILD, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL, HTTRANSPARENT,
    HWND_TOP, SWP_NOMOVE, SWP_NOSIZE, SWP_NOACTIVATE,
};

use voxtype::config::schema::{self, KeySpec, KeyType};
use voxtype::config::Config;
use voxtype::config_set;

// --- Theme (COLORREF values are 0x00BBGGRR) --------------------------------
const C_BG: u32 = 0x1F1F1F;
const C_RAIL: u32 = 0x202020;
const C_CARD: u32 = 0x242424;
const C_CARD_BORDER: u32 = 0x323232;
const C_LIST_SEL: u32 = 0x2D2D2D;
const C_ACCENT: u32 = 0x00D47800; // #0078D4
const C_TEXT: u32 = 0xFFFFFF;
const C_TEXT_2: u32 = 0xC5C5C5;
const C_TEXT_3: u32 = 0x8A8A8A;
const C_FIELD: u32 = 0x1B1B1B;
const C_FIELD_BORDER: u32 = 0x3A3A3A;

// --- Layout, in logical pixels (scaled by DPI / 96) -------------------------
const PAD: i32 = 24;
const GAP: i32 = 12;
const RAIL_W: i32 = 184;
const LIST_W: i32 = 340;
const TOP: i32 = 16;
const BOTTOM_H: i32 = 44;
const FIELD_H: i32 = 32;
const ROW_H: i32 = 40;
const CARD_RADIUS: i32 = 8;

// --- Control identifiers -----------------------------------------------------
const ID_RAIL: usize = 100;
const ID_LIST: usize = 101;
const ID_SEARCH: usize = 102;
const ID_EDITOR: usize = 103;
const ID_EDITOR2: usize = 104;
const ID_BROWSE: usize = 105;
const ID_TEST: usize = 106;
const ID_APPLY: usize = 107;
const ID_REVERT: usize = 108;

/// Timer that polls the daemon's state file to show live status.
const TIMER_STATUS: usize = 1;

/// A worker thread finished a connection test and posted this message.
const WM_TEST_DONE: u32 = 0x8001;

/// Window class name.
const CLASS_NAME: &str = "VoxtypeSettingsWindow";

/// The class of the painted field that covers a drop-down.
const OVERLAY_CLASS: &str = "VoxtypeFieldOverlay";

/// The placeholder shown in the search field when it is empty.
const SEARCH_PLACEHOLDER: &str = "Find a setting";

/// Report a fatal error to the user and exit.
fn fatal(msg: &str) -> ! {
    unsafe {
        let text = Wide::new(msg);
        let title = Wide::new("Voxtype Settings");
        MessageBoxW(
            HWND::default(),
            text.pcwstr(),
            title.pcwstr(),
            MB_OK | MB_ICONERROR,
        );
    }
    std::process::exit(1);
}

/// UTC time for the panic report, without a date-time dependency
/// (civil-from-days, Howard Hinnant's algorithm).
fn panic_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let (h, m, s) = ((secs % 86_400) / 3_600, (secs % 3_600) / 60, secs % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mth = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mth <= 2 { y + 1 } else { y };
    format!("{y:04}-{mth:02}-{d:02} {h:02}:{m:02}:{s:02} UTC")
}

/// Turn any panic into a message box instead of a silent exit, and keep a
/// copy in the runtime directory next to the daemon log: a panic inside the
/// WndProc cannot unwind, so the process aborts as soon as the dialog is
/// dismissed and the dialog is otherwise the only trace it ever existed.
fn install_panic_dialog() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = format!(
            "Voxtype Settings hit a problem and has to close.\n\n{info}"
        );
        let report = format!(
            "[{}]\n{message}\n{}\n\n",
            panic_timestamp(),
            std::backtrace::Backtrace::force_capture()
        );
        let dir = Config::runtime_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("settings-panic.log"))
        {
            use std::io::Write;
            let _ = file.write_all(report.as_bytes());
        }
        unsafe {
            let text = Wide::new(&message);
            let title = Wide::new("Voxtype Settings");
            MessageBoxW(
                HWND::default(),
                text.pcwstr(),
                title.pcwstr(),
                MB_OK | MB_ICONERROR,
            );
        }
        previous(info);
    }));
}

/// Set a control's text from a `&str`.
fn set_text(hwnd: HWND, text: &str) {
    let buf = wide(text);
    let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(buf.as_ptr())) };
}

/// How a key is rendered in the detail pane.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ControlKind {
    /// A checkbox.
    Checkbox,
    /// A single-line text field.
    Text,
    /// A numeric text field.
    Number,
    /// A dropdown of preset choices. `open` means free text is also legal,
    /// which is rendered as an editable combo box.
    Choice { choices: &'static [&'static str], open: bool },
    /// A dropdown whose options are discovered at runtime.
    Dynamic { source: &'static str },
}

/// Decide how a key should be rendered.
fn control_kind(spec: &KeySpec) -> ControlKind {
    match spec.ty {
        KeyType::Bool => ControlKind::Checkbox,
        KeyType::Int { .. } | KeyType::Float { .. } => ControlKind::Number,
        KeyType::String => ControlKind::Text,
        KeyType::Enum { choices, open } => ControlKind::Choice { choices, open },
        KeyType::DynamicEnum { source } => ControlKind::Dynamic { source },
        KeyType::MapString => ControlKind::Text,
    }
}

/// Does this setting point at a file or directory?
fn wants_browse(spec: &KeySpec) -> bool {
    spec.key.ends_with("_path")
        || spec.key.ends_with("_dir")
        || spec.key.ends_with("_file")
        || spec.key.ends_with(".model")
}

/// Does this setting name a remote service that can be probed?
fn wants_connection_test(spec: &KeySpec) -> bool {
    matches!(
        spec.key,
        "whisper.remote_endpoint"
            | "whisper.remote_host"
            | "whisper.remote_port"
            | "meeting.summary.remote_endpoint"
    )
}

/// Is this key one of the remote-engine address/port pair?
fn is_remote_pair_key(key: &str) -> bool {
    key == "whisper.remote_host" || key == "whisper.remote_port"
}

/// Format a resolved config value as the text a list row shows.
fn display_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The text a list row shows for a value: "(not set)" when empty.
fn display_or_unset(value: &str) -> String {
    if value.is_empty() {
        "(not set)".to_string()
    } else {
        value.to_string()
    }
}

/// Parse the text an editor produced back into the string form the config
/// file wants.
fn normalize_input(kind: &ControlKind, raw: &str) -> String {
    match kind {
        ControlKind::Checkbox => {
            if raw.eq_ignore_ascii_case("true") || raw == "1" {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        _ => raw.to_string(),
    }
}

/// The four typographic roles, rebuilt at each DPI.
struct Fonts {
    body: HFONT,
    strong: HFONT,
    cap: HFONT,
    title: HFONT,
}

/// The cached GDI brushes handed back from `WM_CTLCOLOR*`.
struct Brushes {
    field: HBRUSH,
    rail: HBRUSH,
    list: HBRUSH,
    card: HBRUSH,
}

/// The panel's state.
struct App {
    /// The config file being edited.
    config_path: PathBuf,
    /// The parsed config, reloaded when the file changes on disk.
    cfg: Config,
    /// Every spec, in schema order.
    specs: Vec<&'static KeySpec>,
    /// The specs shown in the list, i.e. those in the selected section
    /// matching the search query.
    visible: Vec<&'static KeySpec>,
    /// The spec currently open in the detail pane.
    selected: Option<&'static KeySpec>,
    /// Staged edits that are not on disk yet: config key -> new value.
    pending: BTreeMap<String, String>,
    /// Handle of the navigation rail listbox.
    rail: HWND,
    /// Handle of the key/value listbox.
    list: HWND,
    /// The rail index the list was last built for.
    shown_section: i32,
    /// The search field.
    search: HWND,
    /// True while the search field shows its placeholder text.
    search_placeholder: bool,
    /// The current search query (empty when not filtering).
    query: String,
    /// The value editor for the primary field.
    editor: HWND,
    /// The painted field drawn over the primary editor when it is a
    /// drop-down, so the combo's own light chrome is hidden.
    overlay: HWND,
    /// The value editor for the companion field (remote port).
    editor2: HWND,
    /// The spec the primary editor edits.
    ed_spec: Option<&'static KeySpec>,
    /// The spec the companion editor edits.
    ed_spec2: Option<&'static KeySpec>,
    /// The Browse button.
    browse: HWND,
    /// The Test connection button.
    test: HWND,
    /// The Save button.
    apply: HWND,
    /// The Revert button.
    revert: HWND,
    /// Typography.
    fonts: Fonts,
    /// Cached brushes.
    brushes: Brushes,
    /// The current window DPI.
    dpi: u32,
    /// Handle of the main window.
    hwnd: HWND,
    /// The transient message shown in the bottom bar's left half.
    message: String,
    /// The daemon state shown in the bottom bar's right half.
    daemon_text: String,
    /// The detail description text, including restart/unsaved notes.
    desc_text: String,
    /// Set while a window-proc handler is running, so a notification that
    /// arrives mid-handler does not re-enter and alias the `App` borrow.
    busy: bool,
    /// The outcome of the last connection test, filled by a worker thread.
    test_result: Arc<Mutex<Option<String>>>,
}

impl App {
    /// Reload the config from disk and refresh the displayed values.
    fn reload(&mut self) {
        if let Ok(cfg) = voxtype::config::load_config(Some(&self.config_path)) {
            self.cfg = cfg;
        }
        self.pending.clear();
        self.refresh_list();
        self.refresh_detail();
        self.update_save_state();
    }

    /// Whether a key should be shown for the current config.
    fn spec_is_applicable(&self, s: &KeySpec) -> bool {
        if let Some(engine) = s.engine {
            if self.cfg.engine.name() != engine {
                return false;
            }
        }
        if let Some(feature) = s.requires_feature {
            if !schema::feature_compiled(feature) {
                return false;
            }
        }
        if s.onnx_model_only {
            let model = self.cfg.whisper.model.to_ascii_lowercase();
            if model.ends_with(".gguf") {
                return false;
            }
        }
        true
    }

    /// The index of the rail's selected row.
    fn rail_index(&self) -> i32 {
        unsafe { SendMessageW(self.rail, LB_GETCURSEL, None, None).0 as i32 }
    }

    /// The section currently selected in the rail.
    fn current_section(&self) -> Option<&'static str> {
        let idx = self.rail_index();
        schema::SECTIONS.get(idx as usize).copied()
    }

    /// The current on-disk value of a spec.
    fn current_value(&self, spec: &KeySpec) -> String {
        display_value(&schema::resolve(spec.key, &self.cfg).unwrap_or(serde_json::Value::Null))
    }

    /// The value shown for a spec: the staged one when it differs.
    fn shown_value(&self, spec: &KeySpec) -> String {
        match self.pending.get(spec.key) {
            Some(staged) => staged.clone(),
            None => self.current_value(spec),
        }
    }

    /// Does a spec match the current search query?
    fn matches_query(&self, s: &KeySpec) -> bool {
        if self.query.is_empty() {
            return true;
        }
        let q = self.query.to_ascii_lowercase();
        s.label.to_ascii_lowercase().contains(&q) || s.key.to_ascii_lowercase().contains(&q)
    }

    /// Rebuild the list of settings for the selected section.
    fn refresh_list(&mut self) {
        let section = self.current_section();
        self.shown_section = self.rail_index();
        self.visible = self
            .specs
            .iter()
            .copied()
            .filter(|s| {
                Some(s.section) == section && self.spec_is_applicable(s) && self.matches_query(s)
            })
            .collect();

        unsafe {
            SendMessageW(self.list, LB_RESETCONTENT, None, None);
            for spec in &self.visible {
                let text = wide(spec.label);
                SendMessageW(
                    self.list,
                    LB_ADDSTRING,
                    None,
                    LPARAM(text.as_ptr() as isize),
                );
            }
        }

        // Keep the selection if the key is still visible, else select the
        // first row so the detail pane is never blank.
        let keep = self
            .selected
            .and_then(|s| self.visible.iter().position(|v| v.key == s.key));
        let row = keep.or(if self.visible.is_empty() { None } else { Some(0) });
        self.selected = row.and_then(|r| self.visible.get(r).copied());
        if let Some(r) = row {
            self.select_row(r as i32);
        }
        self.refresh_detail();
    }

    /// The specs of the remote address/port pair, when the selected key is
    /// one of them.
    fn remote_pair(&self, spec: &KeySpec) -> Option<(&'static KeySpec, &'static KeySpec)> {
        if !is_remote_pair_key(spec.key) {
            return None;
        }
        let host = self.specs.iter().find(|s| s.key == "whisper.remote_host")?;
        let port = self.specs.iter().find(|s| s.key == "whisper.remote_port")?;
        Some((host, port))
    }

    /// Rebuild the detail pane for the selected setting.
    fn refresh_detail(&mut self) {
        let Some(spec) = self.selected else {
            self.ed_spec = None;
            self.ed_spec2 = None;
            self.desc_text = "Choose a setting in the middle list to change it.".to_string();
            unsafe {
                let _ = ShowWindow(self.editor, SW_HIDE);
                let _ = ShowWindow(self.editor2, SW_HIDE);
                let _ = ShowWindow(self.browse, SW_HIDE);
                let _ = ShowWindow(self.test, SW_HIDE);
            }
            self.layout();
            return;
        };

        // The remote address/port pair edits two keys together; every other
        // key edits a single field.
        let pair = self.remote_pair(spec);
        let (primary, primary_kind) = match pair {
            Some((host, _port)) => (host, control_kind(host)),
            None => (spec, control_kind(spec)),
        };

        let mut hint = spec.description.to_string();
        if spec.restart_required {
            hint.push_str(
                "\n\nTakes effect after the daemon restarts (notification-area icon > Restart Voxtype).",
            );
        }
        if let Some(v) = self.pending.get(spec.key) {
            hint.push_str(&format!("\n\nNot saved yet: {v}"));
        }
        if wants_connection_test(spec) {
            hint.push_str(
                "\n\nUse Test connection to check that the address answers before you rely on it.",
            );
        }
        self.desc_text = hint;

        self.ed_spec = Some(primary);
        self.build_editor(self.editor, ID_EDITOR, primary, &primary_kind, &self.shown_value(primary));

        if let Some((_host, port)) = pair {
            self.ed_spec2 = Some(port);
            let kind = control_kind(port);
            self.build_editor(self.editor2, ID_EDITOR2, port, &kind, &self.shown_value(port));
            unsafe {
                let _ = ShowWindow(self.editor2, SW_SHOW);
            }
        } else {
            self.ed_spec2 = None;
            unsafe {
                let _ = ShowWindow(self.editor2, SW_HIDE);
            }
        }

        unsafe {
            let _ = ShowWindow(self.browse, if wants_browse(spec) { SW_SHOW } else { SW_HIDE });
            let _ = ShowWindow(
                self.test,
                if wants_connection_test(spec) {
                    SW_SHOW
                } else {
                    SW_HIDE
                },
            );
        }
        self.layout();
    }

    /// Create (or recreate) a single editor control for a spec.
    fn build_editor(&mut self, slot: HWND, id: usize, spec: &KeySpec, kind: &ControlKind, current: &str) {
        unsafe {
            if !slot.is_invalid() {
                let _ = DestroyWindow(slot);
            }

            let (class, style) = match kind {
                // WS_CLIPSIBLINGS keeps the check box from painting over
                // the overlay that draws the box over it.
                ControlKind::Checkbox => (
                    Wide::new("Button"),
                    WINDOW_STYLE(
                        BS_AUTOCHECKBOX as u32
                            | WS_CHILD.0
                            | WS_VISIBLE.0
                            | WS_TABSTOP.0
                            | WS_CLIPSIBLINGS.0,
                    ),
                ),
                // Every enum uses the editable drop-down style. Its
                // creation height sets the height of the dropped list, and
                // the closed field is laid out at the field height
                // afterwards. A closed enum is still checked against its
                // choices when the value is saved.
                // WS_CLIPSIBLINGS keeps the dropdown from painting over
                // the overlay that draws the field over it. Without it a
                // later repaint of the combo wipes the field out.
                ControlKind::Choice { .. } => (
                    Wide::new("ComboBox"),
                    WINDOW_STYLE(
                        WS_CHILD.0
                            | WS_VISIBLE.0
                            | WS_TABSTOP.0
                            | WS_CLIPSIBLINGS.0
                            | CBS_DROPDOWN as u32,
                    ),
                ),
                ControlKind::Dynamic { .. } => (
                    Wide::new("ComboBox"),
                    WINDOW_STYLE(
                        WS_CHILD.0
                            | WS_VISIBLE.0
                            | WS_TABSTOP.0
                            | WS_CLIPSIBLINGS.0
                            | CBS_DROPDOWN as u32,
                    ),
                ),
                ControlKind::Text | ControlKind::Number => (
                    Wide::new("Edit"),
                    WINDOW_STYLE(
                        WS_CHILD.0
                            | WS_VISIBLE.0
                            | WS_TABSTOP.0
                            | if matches!(kind, ControlKind::Number) {
                                ES_NUMBER as u32
                            } else {
                                ES_AUTOHSCROLL as u32
                            },
                    ),
                ),
            };

            let title = match kind {
                ControlKind::Checkbox => Wide::new("Enabled"),
                _ => Wide::new(""),
            };

            // A dropdown's creation height sets its dropped-list height, so
            // it is created tall and laid out at the closed field height.
            let create_h = match kind {
                ControlKind::Choice { .. } | ControlKind::Dynamic { .. } => self.px(220),
                _ => self.px(FIELD_H),
            };

            // Creating a child control can fail on a healthy desktop (a parent
            // being torn down, USER objects exhausted). This runs inside the
            // WndProc, which cannot unwind: a panic here aborts the process
            // once the dialog is dismissed. Report it and carry on with an
            // empty editor instead — every SendMessage to it is a harmless no-op.
            let editor = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.pcwstr(),
                title.pcwstr(),
                style,
                0,
                0,
                200,
                create_h,
                self.hwnd,
                HMENU(id as *mut _),
                None,
                None,
            ) {
                Ok(h) if !h.is_invalid() => h,
                _ => {
                    let err = GetLastError();
                    self.set_message(&format!(
                        "Could not create the editor for {} (error {}). Select the row again.",
                        spec.label,
                        err.0
                    ));
                    HWND::default()
                }
            };

            match kind {
                ControlKind::Checkbox => {
                    set_checkbox(editor, current.eq_ignore_ascii_case("true"));
                }
                ControlKind::Choice { choices, open } => {
                    for choice in *choices {
                        combo_add(editor, choice);
                    }
                    match choices.iter().position(|c| *c == current) {
                        Some(idx) => combo_select(editor, idx as i32),
                        None if *open => {
                            let idx = combo_add(editor, current);
                            combo_select(editor, idx);
                        }
                        None => {}
                    }
                    // Selecting does not fill the edit field of an editable
                    // drop-down, so the current value is written into it.
                    set_text(editor, current);
                }
                ControlKind::Dynamic { source } => {
                    let choices = dynamic_choices(source, &self.cfg);
                    for choice in &choices {
                        combo_add(editor, choice);
                    }
                    if let Some(idx) = choices.iter().position(|c| *c == current) {
                        combo_select(editor, idx as i32);
                    }
                    set_text(editor, current);
                }
                ControlKind::Text | ControlKind::Number => {
                    set_text(editor, current);
                }
            }

            SendMessageW(editor, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));

            // Windows 11 24H2 and later theme the common controls from
            // DWMWA_USE_IMMERSIVE_DARK_MODE alone. Naming a theme class here
            // ("DarkMode_Explorer", "DarkMode_CFD") pins the control to the
            // light variant of that class, because the process-wide
            // SetPreferredAppMode switch no longer exists in uxtheme.
            let _ = SetWindowTheme(editor, Wide::new("").pcwstr(), PCWSTR::null());

            if id == ID_EDITOR {
                self.editor = editor;
            } else {
                self.editor2 = editor;
            }

            // A drop-down is created after the overlay, so the overlay has
            // to be raised again to stay on top of it. Raising a window does
            // not repaint it, so the overlay is invalidated as well --
            // otherwise the drop-down's own paint, which is newer, stays on
            // top of the overlay's.
            if !self.overlay.is_invalid() {
                let _ = SetWindowPos(
                    self.overlay,
                    HWND_TOP,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = InvalidateRect(self.overlay, None, false);
            }

            let _ = spec;
        }
    }

    /// What kind of control the primary editor is.
    fn editor_kind(&self) -> ControlKind {
        match self.ed_spec {
            Some(spec) => control_kind(spec),
            None => ControlKind::Text,
        }
    }

    /// Read the value from an editor, given its spec.
    fn read_editor(&self, editor: HWND, spec: &KeySpec) -> Option<String> {
        let kind = control_kind(spec);
        let raw = match kind {
            ControlKind::Checkbox => {
                if checkbox_checked(editor) {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            }
            ControlKind::Choice { .. } | ControlKind::Dynamic { .. } => combo_text(editor),
            ControlKind::Text | ControlKind::Number => control_text(editor),
        };
        Some(normalize_input(&kind, &raw))
    }

    /// Stage an edit without writing it to disk.
    fn stage(&mut self, spec: &KeySpec, raw: &str) {
        let current = self.current_value(spec);
        let was_empty = self.pending.is_empty();
        if raw == current {
            self.pending.remove(spec.key);
        } else {
            self.pending.insert(spec.key.to_string(), raw.to_string());
        }
        self.refresh_rows();
        self.update_save_state();
        // The bottom bar states the state of the edit, not every keystroke.
        if self.pending.is_empty() {
            self.set_message("No unsaved changes.");
        } else if was_empty {
            self.set_message("Unsaved changes. Press Save to write them.");
        }
    }

    /// Rebuild the list so a staged value shows in its row.
    fn refresh_rows(&mut self) {
        let keep = self
            .selected
            .and_then(|s| self.visible.iter().position(|v| v.key == s.key));
        unsafe {
            SendMessageW(self.list, LB_RESETCONTENT, None, None);
            for spec in &self.visible {
                let text = wide(spec.label);
                SendMessageW(
                    self.list,
                    LB_ADDSTRING,
                    None,
                    LPARAM(text.as_ptr() as isize),
                );
            }
        }
        if let Some(row) = keep {
            unsafe {
                SendMessageW(self.list, LB_SETCURSEL, WPARAM(row), None);
            }
        }
        unsafe {
            let _ = InvalidateRect(self.list, None, false);
        }
    }

    /// The index of the selected row, or -1.
    fn selected_row(&self) -> i32 {
        unsafe { SendMessageW(self.list, LB_GETCURSEL, None, None).0 as i32 }
    }

    /// Select a row.
    fn select_row(&self, idx: i32) {
        unsafe {
            SendMessageW(self.list, LB_SETCURSEL, WPARAM(idx as usize), None);
        }
    }

    /// Enable Save only when there is something to save.
    fn update_save_state(&self) {
        let on = !self.pending.is_empty();
        unsafe {
            // EnableWindow, not SendMessage(WM_ENABLE): a WM_ENABLE sent to
            // a child button does not toggle WS_DISABLED on this host, so
            // the Save button stayed clickable with nothing to save.
            let _ = EnableWindow(self.apply, on);
        }
    }

    /// Write every staged edit to the config file.
    fn apply_pending(&mut self) {
        if self.pending.is_empty() {
            self.set_message("Nothing to save.");
            return;
        }

        let staged: Vec<(String, String)> = self
            .pending
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        let mut saved = 0usize;
        let mut needs_restart = false;
        let mut problems: Vec<String> = Vec::new();
        for (key, raw) in staged {
            match config_set::set_key(self.config_path.clone(), &key, &raw) {
                Ok(outcome) => {
                    saved += 1;
                    needs_restart |= outcome.restart_required;
                    if let Some(w) = &outcome.warning {
                        problems.push(w.clone());
                    }
                }
                Err(e) => problems.push(format!("{key}: {e}")),
            }
        }

        if saved > 0 {
            self.pending.clear();
            self.reload();
        }

        let mut msg = if saved > 0 {
            format!("Saved {saved} setting{}", if saved == 1 { "" } else { "s" })
        } else {
            "Nothing was saved".to_string()
        };
        if needs_restart {
            msg.push_str(". Restart it from the notification-area icon for it to take effect");
        }
        msg.push('.');
        if !problems.is_empty() {
            msg.push(' ');
            msg.push_str(&problems.join(" "));
        }
        self.set_message(&msg);
    }

    /// Put a transient message in the left half of the bottom bar.
    fn set_message(&mut self, text: &str) {
        self.message = text.to_string();
        self.invalidate_bottom_bar();
    }

    /// Put the daemon's live state in the right half of the bottom bar.
    fn set_daemon_state(&mut self, text: &str) {
        self.daemon_text = text.to_string();
        self.invalidate_bottom_bar();
    }

    /// The base URL of the remote service, with staged edits applied.
    fn remote_base_url(&self) -> Option<String> {
        let mut w = self.cfg.whisper.clone();
        if let Some(v) = self.pending.get("whisper.remote_host") {
            w.remote_host = Some(v.clone());
        }
        if let Some(v) = self.pending.get("whisper.remote_port") {
            w.remote_port = v.trim().parse().ok();
        }
        if let Some(v) = self.pending.get("whisper.remote_endpoint") {
            w.remote_endpoint = Some(v.clone());
        }
        w.remote_endpoint_url()
    }

    /// Probe the remote service and report what answered.
    fn test_connection(&mut self) {
        let Some(base) = self.remote_base_url() else {
            self.set_message("Set a remote address and port first.");
            return;
        };
        // The base may already end in /v1 -- an endpoint written as
        // "http://host:8090/v1" is the same server as "http://host:8090".
        // Drop that component before adding the path, the way the
        // transcriber does.
        let trimmed = base.trim_end_matches('/');
        let base = trimmed
            .strip_suffix("/v1")
            .filter(|stem| stem.ends_with('/') || stem.contains("://"))
            .unwrap_or(trimmed)
            .trim_end_matches('/');
        let url = format!("{base}/v1/models");
        let key = self
            .pending
            .get("whisper.remote_api_key")
            .cloned()
            .or_else(|| self.cfg.whisper.remote_api_key.clone())
            .unwrap_or_default();
        let hwnd_raw = self.hwnd.0 as isize;
        let slot = Arc::clone(&self.test_result);
        *slot.lock().unwrap_or_else(|p| p.into_inner()) = None;

        self.set_message(&format!("Testing {url}..."));

        std::thread::spawn(move || {
            let outcome = probe(&url, &key);
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(outcome);
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut core::ffi::c_void),
                    WM_TEST_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    }

    /// The file the Browse button starts from.
    fn browse(&mut self, spec: &KeySpec) {
        unsafe {
            let current = self.shown_value(spec);
            let mut buf = vec![0u16; 32768];
            for (i, c) in current.encode_utf16().enumerate() {
                if i + 1 >= buf.len() {
                    break;
                }
                buf[i] = c;
            }
            let filter = Wide::new("All files\0*.*\0Model files\0*.bin;*.gguf;*.onnx\0");
            let mut ofn = OPENFILENAMEW {
                lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
                hwndOwner: self.hwnd,
                lpstrFilter: filter.pcwstr(),
                nFilterIndex: 1,
                lpstrFile: PWSTR(buf.as_mut_ptr()),
                nMaxFile: buf.len() as u32,
                Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
                ..Default::default()
            };
            if !GetOpenFileNameW(&mut ofn).as_bool() {
                return;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(0);
            let path = String::from_utf16_lossy(&buf[..end]);
            self.stage(spec, &path);
            set_text(self.editor, &path);
            let label = spec.label;
            self.set_message(&format!("{label} staged. Press Save to write it."));
        }
    }

    /// Scale a logical-pixel value to device pixels at the window's DPI.
    fn px(&self, n: i32) -> i32 {
        n * self.dpi as i32 / 96
    }

    /// Does the selected key offer any action buttons?
    fn has_actions(&self) -> bool {
        self.selected
            .map(|s| wants_browse(s) || wants_connection_test(s))
            .unwrap_or(false)
    }

    /// The detail-pane geometry for the current client size.
    fn detail_geometry(&self, cw: i32, ch: i32) -> (i32, i32, i32, i32, i32, i32, i32) {
        let pad = self.px(PAD);
        let gap = self.px(GAP);
        let rail_w = self.px(RAIL_W);
        let list_w = self.px(LIST_W);
        let top = self.px(TOP);
        let bottom_h = self.px(BOTTOM_H);

        let dx = rail_w + list_w;
        let dw = cw - dx;

        let two_field = self
            .selected
            .map(|s| self.remote_pair(s).is_some())
            .unwrap_or(false);
        let value_h = if two_field { self.px(164) } else { self.px(96) };

        let cy = top + self.px(64);
        let cy2 = cy + value_h + gap;
        // The Actions card only exists when the key actually has actions.
        let ch2 = if self.has_actions() { self.px(84) } else { 0 };
        let cy3 = if ch2 > 0 { cy2 + ch2 + gap } else { cy2 };
        let ch3 = ch - bottom_h - cy3 - pad;

        (dx, dw, cy, value_h, cy2, cy3, ch3)
    }

    /// Position every control for the current client size.
    fn layout(&mut self) {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            let cw = rc.right - rc.left;
            let ch = rc.bottom - rc.top;
            if cw <= 0 || ch <= 0 {
                return;
            }

            let pad = self.px(PAD);
            let rail_w = self.px(RAIL_W);
            let list_w = self.px(LIST_W);
            let top = self.px(TOP);
            let bottom_h = self.px(BOTTOM_H);
            let field_h = self.px(FIELD_H);
            let gap = self.px(GAP);

            // The rail spans the full height to the bottom bar.
            let _ = MoveWindow(self.rail, 0, 0, rail_w, ch - bottom_h, false);

            // The search field sits in the middle column's header.
            let _ = MoveWindow(
                self.search,
                rail_w + pad,
                top + self.px(58),
                list_w - 2 * pad,
                field_h,
                false,
            );

            // The key list.
            let lx = rail_w;
            let list_top = top + self.px(112);
            let _ = MoveWindow(
                self.list,
                lx,
                list_top,
                list_w,
                ch - bottom_h - list_top,
                false,
            );

            let (dx, dw, cy, value_h, cy2, cy3, ch3) = self.detail_geometry(cw, ch);

            // Primary editor, inside the Value card.
            let editor_x = dx + pad + self.px(16);
            let editor_w = (dw - 2 * pad - self.px(32)).max(120);
            let primary_is_combo = self
                .ed_spec
                .map(|s| {
                    matches!(
                        control_kind(s),
                        ControlKind::Choice { .. } | ControlKind::Dynamic { .. }
                    )
                })
                .unwrap_or(false);

            let two_field = self.ed_spec2.is_some();
            let (editor1_y, editor2_y) = if two_field {
                // Address label + field, then Port label + field.
                (cy + self.px(58), cy + self.px(116))
            } else {
                (cy + self.px(40), 0)
            };

            let _ = MoveWindow(
                self.editor,
                editor_x,
                editor1_y,
                editor_w,
                if primary_is_combo { self.px(220) } else { field_h },
                false,
            );
            if two_field {
                let _ = MoveWindow(self.editor2, editor_x, editor2_y, editor_w, field_h, false);
            }

            // The painted field covers a drop-down's own light chrome and
            // a check box's own light box. It is shown only for those.
            let primary_is_checkbox = self
                .ed_spec
                .map(|s| control_kind(s) == ControlKind::Checkbox)
                .unwrap_or(false);
            if !self.overlay.is_invalid() {
                if primary_is_combo || primary_is_checkbox {
                    let _ = MoveWindow(
                        self.overlay,
                        editor_x - 1,
                        editor1_y - 1,
                        editor_w + 2,
                        field_h + 2,
                        false,
                    );
                    let _ = SetWindowPos(
                        self.overlay,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    let _ = ShowWindow(self.overlay, SW_SHOW);
                    // The drop-down painted after the overlay did, so the
                    // overlay has to paint again to cover it.
                    let _ = InvalidateRect(self.overlay, None, false);
                } else {
                    let _ = ShowWindow(self.overlay, SW_HIDE);
                }
            }

            // Browse / Test connection, inside the Actions card.
            let mut bx = dx + pad + self.px(16);
            let by = cy2 + self.px(40);
            let show_browse = self.ed_spec.map(wants_browse).unwrap_or(false);
            let show_test = self
                .selected
                .map(wants_connection_test)
                .unwrap_or(false);
            if show_browse {
                let _ = MoveWindow(self.browse, bx, by, self.px(96), field_h, false);
                bx += self.px(96) + gap;
            }
            if show_test {
                let _ = MoveWindow(self.test, bx, by, self.px(140), field_h, false);
            }

            // Bottom bar buttons, right-aligned.
            let btn_w = self.px(88);
            let btn_h = self.px(28);
            let by_btn = ch - bottom_h + (bottom_h - btn_h) / 2;
            let _ = MoveWindow(self.apply, cw - pad - btn_w, by_btn, btn_w, btn_h, false);
            let _ = MoveWindow(
                self.revert,
                cw - pad - btn_w * 2 - gap,
                by_btn,
                btn_w,
                btn_h,
                false,
            );

            let _ = value_h;
            let _ = cy3;
            let _ = ch3;

            // One repaint after all moves, so nothing paints re-entrantly
            // while the `&mut App` borrow is held.
            let _ = InvalidateRect(self.hwnd, None, true);
        }
    }

    /// Repaint just the bottom bar (message / daemon state changed).
    fn invalidate_bottom_bar(&self) {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            let ch = rc.bottom - rc.top;
            let bottom_h = self.px(BOTTOM_H);
            let bar = RECT {
                left: 0,
                top: ch - bottom_h,
                right: rc.right,
                bottom: ch,
            };
            let _ = InvalidateRect(self.hwnd, Some(&bar), false);
        }
    }

    /// Rebuild the fonts at the current DPI.
    fn rebuild_fonts(&mut self, dpi: u32) {
        self.dpi = dpi.max(96);
        unsafe {
            for font in [
                self.fonts.body,
                self.fonts.strong,
                self.fonts.cap,
                self.fonts.title,
            ] {
                if !font.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
            self.fonts.body = make_font(self.dpi, 14, FW_NORMAL.0 as i32);
            self.fonts.strong = make_font(self.dpi, 14, FW_SEMIBOLD.0 as i32);
            self.fonts.cap = make_font(self.dpi, 12, FW_NORMAL.0 as i32);
            self.fonts.title = make_font(self.dpi, 20, FW_SEMIBOLD.0 as i32);

            for hwnd in [
                self.rail,
                self.list,
                self.search,
                self.editor,
                self.editor2,
                self.browse,
                self.test,
                self.apply,
                self.revert,
            ] {
                if !hwnd.is_invalid() {
                    SendMessageW(hwnd, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));
                }
            }
            // Owner-drawn listboxes re-measure rows when the font changes.
            SendMessageW(self.rail, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));
            SendMessageW(self.list, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));
        }
    }
}

/// Paint the whole window: the columns, the cards, and the bottom bar.
unsafe fn paint_app(app: &mut App, hdc: HDC) {
    let mut rc = RECT::default();
    let _ = GetClientRect(app.hwnd, &mut rc);
    let cw = rc.right - rc.left;
    let ch = rc.bottom - rc.top;

    let pad = app.px(PAD);
    let rail_w = app.px(RAIL_W);
    let list_w = app.px(LIST_W);
    let top = app.px(TOP);
    let bottom_h = app.px(BOTTOM_H);

    // Whole client background.
    fill_rect(hdc, 0, 0, cw, ch, C_BG);

    // Rail column (behind the rail listbox).
    fill_rect(hdc, 0, 0, rail_w, ch - bottom_h, C_RAIL);

    // List column.
    let lx = rail_w;
    fill_rect(hdc, lx, 0, list_w, ch - bottom_h, C_BG);

    // Middle header: section title, count, search field ring.
    let section = app.current_section().unwrap_or("Settings");
    draw_text(
        hdc,
        lx + pad,
        top,
        list_w - 2 * pad,
        app.px(28),
        section,
        app.fonts.title,
        C_TEXT,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    let count = format!("{} setting{}", app.visible.len(), if app.visible.len() == 1 { "" } else { "s" });
    draw_text(
        hdc,
        lx + pad,
        top + app.px(30),
        list_w - 2 * pad,
        app.px(20),
        &count,
        app.fonts.cap,
        C_TEXT_3,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    // Search field ring around the search edit.
    let sy = top + app.px(58);
    round_rect(
        hdc,
        lx + pad - 1,
        sy - 1,
        list_w - 2 * pad + 2,
        app.px(FIELD_H) + 2,
        app.px(4),
        Some(C_FIELD),
        Some(C_FIELD_BORDER),
    );

    let (dx, dw, cy, value_h, cy2, cy3, ch3) = app.detail_geometry(cw, ch);

    // Detail column background.
    fill_rect(hdc, dx, 0, dw, ch - bottom_h, C_BG);

    let (title, keyline) = match app.selected {
        Some(spec) => {
            if app.remote_pair(spec).is_some() {
                ("Remote engine".to_string(), "whisper.remote_host + whisper.remote_port".to_string())
            } else {
                (spec.label.to_string(), spec.key.to_string())
            }
        }
        None => ("No setting selected".to_string(), String::new()),
    };
    draw_text(
        hdc,
        dx + pad,
        top,
        dw - 2 * pad,
        app.px(30),
        &title,
        app.fonts.title,
        C_TEXT,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    draw_text(
        hdc,
        dx + pad,
        top + app.px(32),
        dw - 2 * pad,
        app.px(20),
        &keyline,
        app.fonts.cap,
        C_TEXT_3,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    // Value card.
    round_rect(
        hdc,
        dx + pad,
        cy,
        dw - 2 * pad,
        value_h,
        app.px(CARD_RADIUS),
        Some(C_CARD),
        Some(C_CARD_BORDER),
    );
    draw_text(
        hdc,
        dx + pad + app.px(16),
        cy + app.px(12),
        dw - 2 * pad - app.px(32),
        app.px(20),
        "Value",
        app.fonts.strong,
        C_TEXT,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    // Field labels + borders for the remote pair.
    let two_field = app.ed_spec2.is_some();
    if two_field {
        let editor_x = dx + pad + app.px(16);
        let editor_w = dw - 2 * pad - app.px(32);
        // Address
        draw_text(
            hdc,
            editor_x,
            cy + app.px(38),
            editor_w,
            app.px(18),
            "Address",
            app.fonts.cap,
            C_TEXT_3,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let ey = cy + app.px(58);
        round_rect(hdc, editor_x - 1, ey - 1, editor_w + 2, app.px(FIELD_H) + 2, app.px(4), Some(C_FIELD), Some(C_FIELD_BORDER));
        // Port
        draw_text(
            hdc,
            editor_x,
            cy + app.px(96),
            editor_w,
            app.px(18),
            "Port",
            app.fonts.cap,
            C_TEXT_3,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let ey2 = cy + app.px(116);
        round_rect(hdc, editor_x - 1, ey2 - 1, editor_w + 2, app.px(FIELD_H) + 2, app.px(4), Some(C_FIELD), Some(C_FIELD_BORDER));
    } else if app.selected.is_some() {
        let editor_x = dx + pad + app.px(16);
        let editor_w = dw - 2 * pad - app.px(32);
        let ey = cy + app.px(40);
        round_rect(hdc, editor_x - 1, ey - 1, editor_w + 2, app.px(FIELD_H) + 2, app.px(4), Some(C_FIELD), Some(C_FIELD_BORDER));
    }

    // Actions card. It only exists when the key has actions to offer;
    // an empty card reads as a rendering fault.
    if app.has_actions() {
        let ch2 = app.px(84);
        round_rect(
            hdc,
            dx + pad,
            cy2,
            dw - 2 * pad,
            ch2,
            app.px(CARD_RADIUS),
            Some(C_CARD),
            Some(C_CARD_BORDER),
        );
        draw_text(
            hdc,
            dx + pad + app.px(16),
            cy2 + app.px(12),
            dw - 2 * pad - app.px(32),
            app.px(20),
            "Actions",
            app.fonts.strong,
            C_TEXT,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }

    // Description card (fills the rest).
    if ch3 > app.px(40) {
        round_rect(
            hdc,
            dx + pad,
            cy3,
            dw - 2 * pad,
            ch3,
            app.px(CARD_RADIUS),
            Some(C_CARD),
            Some(C_CARD_BORDER),
        );
        draw_text(
            hdc,
            dx + pad + app.px(16),
            cy3 + app.px(12),
            dw - 2 * pad - app.px(32),
            app.px(20),
            "Description",
            app.fonts.strong,
            C_TEXT,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let desc_h = ch3 - app.px(38) - app.px(16);
        draw_text(
            hdc,
            dx + pad + app.px(16),
            cy3 + app.px(38),
            dw - 2 * pad - app.px(32),
            desc_h,
            &app.desc_text,
            app.fonts.body,
            C_TEXT_2,
            DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX,
        );
    }

    // Bottom bar.
    let by = ch - bottom_h;
    fill_rect(hdc, 0, by, cw, bottom_h, C_RAIL);
    fill_rect(hdc, 0, by, cw, 1, C_CARD_BORDER);
    // Message (left), daemon state (right). The daemon text stops short of
    // the two buttons at the far right instead of running underneath them.
    let btn_w = app.px(88);
    let btn_gap = app.px(GAP);
    let buttons_left = cw - pad - btn_w * 2 - btn_gap;
    let right_edge = (buttons_left - app.px(12)).max(pad);
    let right_w = app.px(240).min(right_edge - pad);
    let right_x = right_edge - right_w;
    draw_text(
        hdc,
        pad,
        by,
        (right_x - pad).max(0),
        bottom_h,
        &app.message,
        app.fonts.body,
        C_TEXT_2,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    draw_text(
        hdc,
        right_x,
        by,
        right_w,
        bottom_h,
        &app.daemon_text,
        app.fonts.cap,
        C_TEXT_3,
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
}

/// Draw one owner-drawn listbox row (rail or key list).
unsafe fn draw_list_item(app: &App, dis: &DRAWITEMSTRUCT) {
    let hdc = dis.hDC;
    let sel = dis.itemState.0 & ODS_SELECTED.0 != 0;

    if dis.CtlID as usize == ID_RAIL {
        let idx = dis.itemID as usize;
        let Some(section) = schema::SECTIONS.get(idx) else {
            return;
        };
        let row_h = dis.rcItem.bottom - dis.rcItem.top;
        let pad = app.px(8);
        if sel {
            round_rect(
                hdc,
                dis.rcItem.left + pad,
                dis.rcItem.top,
                dis.rcItem.right - dis.rcItem.left - pad * 2,
                row_h - app.px(4),
                app.px(4),
                Some(C_LIST_SEL),
                None,
            );
            fill_rect(
                hdc,
                dis.rcItem.left + pad,
                dis.rcItem.top + app.px(6),
                app.px(3),
                row_h - app.px(16),
                C_ACCENT,
            );
        }
        draw_text(
            hdc,
            dis.rcItem.left + app.px(20),
            dis.rcItem.top,
            dis.rcItem.right - dis.rcItem.left - app.px(28),
            row_h,
            section,
            app.fonts.body,
            if sel { C_TEXT } else { C_TEXT_2 },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        return;
    }

    // Key/value list.
    let idx = dis.itemID as usize;
    let Some(spec) = app.visible.get(idx) else {
        return;
    };
    let row_h = dis.rcItem.bottom - dis.rcItem.top;
    if sel {
        round_rect(
            hdc,
            dis.rcItem.left + app.px(4),
            dis.rcItem.top + app.px(2),
            dis.rcItem.right - dis.rcItem.left - app.px(8),
            row_h - app.px(4),
            app.px(4),
            Some(C_LIST_SEL),
            None,
        );
        fill_rect(
            hdc,
            dis.rcItem.left + app.px(4),
            dis.rcItem.top + app.px(8),
            app.px(3),
            row_h - app.px(16),
            C_ACCENT,
        );
    }
    let value = display_or_unset(&app.shown_value(spec));
    let vw = text_width(hdc, &value, app.fonts.body) + app.px(16);
    draw_text(
        hdc,
        dis.rcItem.left + app.px(16),
        dis.rcItem.top,
        dis.rcItem.right - dis.rcItem.left - app.px(32) - vw,
        row_h,
        spec.label,
        app.fonts.body,
        if sel { C_TEXT } else { C_TEXT_2 },
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    draw_text(
        hdc,
        dis.rcItem.right - app.px(16) - vw,
        dis.rcItem.top,
        vw,
        row_h,
        &value,
        app.fonts.body,
        C_TEXT_3,
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
}

// --- GDI helpers --------------------------------------------------------------

/// Fill a rectangle with a solid color.
unsafe fn fill_rect(hdc: HDC, x: i32, y: i32, w: i32, h: i32, color: u32) {
    let brush = CreateSolidBrush(COLORREF(color));
    let rc = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    FillRect(hdc, &rc, brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
}

/// Draw a rounded rectangle with an optional fill and border.
unsafe fn round_rect(
    hdc: HDC,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: i32,
    fill: Option<u32>,
    border: Option<u32>,
) {
    let rgn = CreateRoundRectRgn(x, y, x + w, y + h, radius, radius);
    if let Some(c) = fill {
        let brush = CreateSolidBrush(COLORREF(c));
        let _ = FillRgn(hdc, rgn, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
    if let Some(c) = border {
        let brush = CreateSolidBrush(COLORREF(c));
        let _ = FrameRgn(hdc, rgn, brush, 1, 1);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
    let _ = DeleteObject(HGDIOBJ(rgn.0));
}

/// Draw text with a font and color.
unsafe fn draw_text(
    hdc: HDC,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    s: &str,
    font: HFONT,
    color: u32,
    format: DRAW_TEXT_FORMAT,
) {
    if s.is_empty() {
        return;
    }
    let mut buf: Vec<u16> = s.encode_utf16().collect();
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, COLORREF(color));
    let old = SelectObject(hdc, HGDIOBJ(font.0));
    let mut rc = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    DrawTextW(hdc, &mut buf, &mut rc, format);
    SelectObject(hdc, old);
}

/// The width of a string in a given font.
unsafe fn text_width(hdc: HDC, s: &str, font: HFONT) -> i32 {
    let buf: Vec<u16> = s.encode_utf16().collect();
    let old = SelectObject(hdc, HGDIOBJ(font.0));
    let mut sz = SIZE::default();
    let _ = GetTextExtentPoint32W(hdc, &buf, &mut sz);
    SelectObject(hdc, old);
    sz.cx
}

// --- Control helpers -----------------------------------------------------------

/// Win32 wide-string helper.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A null-terminated wide string that owns its buffer.
struct Wide(Vec<u16>);

impl Wide {
    fn new(s: &str) -> Self {
        Wide(s.encode_utf16().chain(std::iter::once(0)).collect())
    }

    fn pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
}

/// Create a font at a given DPI, size (logical px), and weight.
fn make_font(dpi: u32, size: i32, weight: i32) -> HFONT {
    let height = -(size * dpi as i32 / 96);
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            0,
            0,
            CLEARTYPE_QUALITY.0 as u32,
            DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
            Wide::new("Segoe UI Variable Text").pcwstr(),
        )
    }
}

/// Read the text of a control.
fn control_text(hwnd: HWND) -> String {
    unsafe {
        let len = SendMessageW(hwnd, WM_GETTEXTLENGTH, None, None).0 as usize;
        if len == 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len + 1];
        let _ = SendMessageW(
            hwnd,
            WM_GETTEXT,
            WPARAM(buf.len() as usize),
            LPARAM(buf.as_mut_ptr() as isize),
        );
        let end = buf.iter().position(|&c| c == 0).unwrap_or(len);
        String::from_utf16_lossy(&buf[..end])
    }
}

/// The check state of a checkbox is 1 for checked and 0 for unchecked.
const BST_CHECKED: i32 = 1;
const BST_UNCHECKED: i32 = 0;

/// The check state of a checkbox.
fn checkbox_checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, None, None).0 == BST_CHECKED as isize }
}

/// Set the check state of a checkbox.
fn set_checkbox(hwnd: HWND, checked: bool) {
    unsafe {
        SendMessageW(
            hwnd,
            BM_SETCHECK,
            WPARAM(if checked {
                BST_CHECKED as usize
            } else {
                BST_UNCHECKED as usize
            }),
            None,
        );
    }
}

/// The selected index of a combo box, or -1.
fn combo_selected(hwnd: HWND) -> i32 {
    unsafe { SendMessageW(hwnd, CB_GETCURSEL, None, None).0 as i32 }
}

/// Select an item in a combo box by index.
fn combo_select(hwnd: HWND, index: i32) {
    unsafe {
        SendMessageW(hwnd, CB_SETCURSEL, WPARAM(index as usize), None);
    }
}

/// Add a string to a combo box and return its index.
fn combo_add(hwnd: HWND, text: &str) -> i32 {
    unsafe {
        let mut buf = wide(text);
        SendMessageW(
            hwnd,
            CB_ADDSTRING,
            None,
            LPARAM(buf.as_mut_ptr() as isize),
        )
        .0 as i32
    }
}

/// The text of the selected (or typed) combo box entry. An editable
/// drop-down holds the value in its edit field, so that text wins over the
/// list selection; a plain list falls back to the selected item.
fn combo_text(hwnd: HWND) -> String {
    let typed = control_text(hwnd);
    if !typed.trim().is_empty() {
        return typed;
    }
    let idx = combo_selected(hwnd);
    if idx >= 0 {
        unsafe {
            let len = SendMessageW(hwnd, CB_GETLBTEXTLEN, WPARAM(idx as usize), None).0 as usize;
            if len == 0 {
                return typed;
            }
            let mut buf = vec![0u16; len + 1];
            SendMessageW(
                hwnd,
                CB_GETLBTEXT,
                WPARAM(idx as usize),
                LPARAM(buf.as_mut_ptr() as isize),
            );
            let end = buf.iter().position(|&c| c == 0).unwrap_or(len);
            return String::from_utf16_lossy(&buf[..end]);
        }
    }
    typed
}

/// The choices for a runtime-discovered enum.
fn dynamic_choices(source: &str, cfg: &Config) -> Vec<String> {
    match source {
        "models" => {
            let engine = cfg.engine.name();
            let mut out: Vec<String> = voxtype::model_catalog::model_catalog(engine)
                .into_iter()
                .map(|s| s.to_string())
                .collect();
            for m in voxtype::model_catalog::installed_models_for(engine) {
                if !out.contains(&m) {
                    out.push(m);
                }
            }
            out
        }
        other => vec![other.to_string()],
    }
}

/// Probe a remote transcription service and describe what answered.
fn probe(url: &str, api_key: &str) -> String {
    let mut request = ureq::get(url).timeout(Duration::from_secs(6));
    if !api_key.trim().is_empty() {
        request = request.set("Authorization", &format!("Bearer {}", api_key.trim()));
    }
    match request.call() {
        Ok(response) => {
            let status = response.status();
            if (200..300).contains(&status) {
                format!("{url} answered (HTTP {status}). The service is reachable.")
            } else {
                format!("{url} answered (HTTP {status}). The server is up but refused the request.")
            }
        }
        Err(ureq::Error::Status(status, _)) => {
            format!("{url} answered (HTTP {status}). The server is up but refused the request.")
        }
        Err(ureq::Error::Transport(t)) => {
            let detail = t.to_string();
            let hint = if detail.contains("timed out") || detail.contains("timeout") {
                "nothing answered in time - check the address and the port"
            } else if detail.contains("refused") {
                "the connection was refused - check that the server is running on that port"
            } else {
                "the address could not be reached"
            };
            format!("Could not reach {url}: {hint} ({detail}).")
        }
    }
}

/// Paint the field that covers a drop-down control.
///
/// Windows 11 26H1 no longer exports `SetPreferredAppMode`, so a themed
/// combo box keeps its light frame and light drop-down button no matter
/// what theme class it is given. The overlay covers that chrome with a
/// field in the app's own colours. Every click passes through to the combo
/// underneath, so the drop-down still opens and a value can still be typed.
unsafe fn paint_overlay(app: &mut App, hwnd: HWND, hdc: HDC) {
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w <= 0 || h <= 0 {
        return;
    }

    if app.editor_kind() == ControlKind::Checkbox {
        paint_check_box(app, hdc, w, h);
        return;
    }

    // The overlay is opaque. A rounded field leaves its corners uncovered,
    // and the light frame of the control underneath shows through them.
    let card = CreateSolidBrush(COLORREF(C_CARD));
    let _ = FillRect(hdc, &rc, card);
    let _ = DeleteObject(HGDIOBJ(card.0));

    round_rect(
        hdc,
        0,
        0,
        w,
        h,
        app.px(4),
        Some(C_FIELD),
        Some(C_FIELD_BORDER),
    );

    let pad = app.px(10);
    let chevron_w = app.px(22);
    let text = if app.editor.is_invalid() {
        String::new()
    } else {
        combo_text(app.editor)
    };
    draw_text(
        hdc,
        pad,
        0,
        (w - pad - chevron_w).max(0),
        h,
        &text,
        app.fonts.body,
        C_TEXT,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    draw_text(
        hdc,
        w - chevron_w,
        0,
        chevron_w,
        h,
        "\u{25be}",
        app.fonts.body,
        C_TEXT_3,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

/// Draw a check box in the app's own colours over the native one.
unsafe fn paint_check_box(app: &App, hdc: HDC, w: i32, h: i32) {
    // The window paints the same field behind the control.
    round_rect(
        hdc,
        0,
        0,
        w,
        h,
        app.px(4),
        Some(C_FIELD),
        Some(C_FIELD_BORDER),
    );

    let size = app.px(18);
    let top = (h - size) / 2;
    let box_x = app.px(6);
    let checked = !app.editor.is_invalid() && checkbox_checked(app.editor);
    round_rect(
        hdc,
        box_x,
        top,
        size,
        size,
        app.px(3),
        Some(if checked { C_ACCENT } else { C_FIELD }),
        Some(C_FIELD_BORDER),
    );

    if checked {
        let pen = CreatePen(PS_SOLID, app.px(2), COLORREF(C_TEXT));
        let old = SelectObject(hdc, pen);
        let _ = MoveToEx(hdc, box_x + app.px(4), top + size / 2, None);
        let _ = LineTo(hdc, box_x + size / 2, top + size - app.px(5));
        let _ = LineTo(hdc, box_x + size - app.px(3), top + app.px(4));
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }

    let label = if app.editor.is_invalid() {
        String::new()
    } else {
        control_text(app.editor)
    };
    let text_x = box_x + size + app.px(10);
    draw_text(
        hdc,
        text_x,
        0,
        (w - text_x).max(0),
        h,
        &label,
        app.fonts.body,
        C_TEXT,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

/// The window procedure of the painted field.
unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        // Let every click through to the control underneath.
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_CREATE => {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            let app_ptr = cs.lpCreateParams as *mut App;
            if !app_ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
            LRESULT(0)
        }
        WM_PRINT | WM_PRINTCLIENT => {
            // Printing is how a capture of an occluded window is taken.
            let hdc = HDC(wparam.0 as _);
            if let Some(app) = app_from(hwnd) {
                paint_overlay(app, hwnd, hdc);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if let Some(app) = app_from(hwnd) {
                paint_overlay(app, hwnd, hdc);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    install_panic_dialog();

    unsafe {
        // Per-monitor DPI awareness has to be set before the first window
        // exists.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // Load comctl32 and register the standard classes.
        let _ = LoadLibraryW(Wide::new("comctl32.dll").pcwstr());
        let ice = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&ice);
    }

    let config_path = Config::default_path().unwrap_or_else(|| {
        Config::config_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("config.toml")
    });
    let cfg = voxtype::config::load_config(Some(&config_path)).unwrap_or_default();

    let dpi = unsafe { GetDpiForSystem().max(96) };
    let null = HFONT(std::ptr::null_mut());
    let mut app = App {
        config_path,
        cfg,
        specs: schema::scalar_keys().collect(),
        visible: Vec::new(),
        selected: None,
        pending: BTreeMap::new(),
        rail: HWND::default(),
        list: HWND::default(),
        shown_section: -1,
        search: HWND::default(),
        search_placeholder: true,
        query: String::new(),
        editor: HWND::default(),
        overlay: HWND::default(),
        editor2: HWND::default(),
        ed_spec: None,
        ed_spec2: None,
        browse: HWND::default(),
        test: HWND::default(),
        apply: HWND::default(),
        revert: HWND::default(),
        fonts: Fonts {
            body: null,
            strong: null,
            cap: null,
            title: null,
        },
        brushes: Brushes {
            field: HBRUSH(std::ptr::null_mut()),
            rail: HBRUSH(std::ptr::null_mut()),
            list: HBRUSH(std::ptr::null_mut()),
            card: HBRUSH(std::ptr::null_mut()),
        },
        dpi,
        hwnd: HWND::default(),
        message: String::new(),
        daemon_text: String::new(),
        desc_text: String::new(),
        busy: false,
        test_result: Arc::new(Mutex::new(None)),
    };

    let instance = unsafe { HINSTANCE(GetModuleHandleW(None).unwrap().0) };
    let class = Wide::new(CLASS_NAME);

    unsafe {
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        // The painted field that covers a drop-down.
        let overlay_class = Wide::new(OVERLAY_CLASS);
        let overlay_wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(overlay_proc),
            hInstance: instance,
            lpszClassName: overlay_class.pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            ..Default::default()
        };
        RegisterClassW(&overlay_wc);

        let title = wide("Voxtype Settings");
        let width = 1180 * dpi as i32 / 96;
        let height = 760 * dpi as i32 / 96;
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.pcwstr(),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            100,
            100,
            width,
            height,
            HWND::default(),
            HMENU::default(),
            instance,
            Some(&mut app as *mut App as *const core::ffi::c_void),
        ) {
            Ok(h) => h,
            Err(e) => fatal(&format!("could not create the settings window: {e}")),
        };
        app.hwnd = hwnd;
    }

    app.build_ui();

    unsafe {
        // Dark title bar, caption and border.
        let enable: i32 = 1;
        let _ = DwmSetWindowAttribute(
            app.hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &enable as *const i32 as *const core::ffi::c_void,
            4,
        );
        let color = COLORREF(C_RAIL);
        let _ = DwmSetWindowAttribute(
            app.hwnd,
            DWMWA_CAPTION_COLOR,
            &color as *const COLORREF as *const core::ffi::c_void,
            4,
        );
        let _ = DwmSetWindowAttribute(
            app.hwnd,
            DWMWA_BORDER_COLOR,
            &color as *const COLORREF as *const core::ffi::c_void,
            4,
        );

        let icon = voxtype::tray_windows::app_icon();
        let _ = SendMessageW(
            app.hwnd,
            WM_SETICON,
            WPARAM(1),
            LPARAM(icon.0 as isize),
        );

        let _ = ShowWindow(app.hwnd, SW_SHOW);
        let _ = SetForegroundWindow(app.hwnd);
        SetTimer(app.hwnd, TIMER_STATUS, 1000, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

impl App {
    /// Create the child controls.
    fn build_ui(&mut self) {
        unsafe {
            self.rebuild_fonts(self.dpi);
            self.brushes.field = CreateSolidBrush(COLORREF(C_FIELD));
            self.brushes.rail = CreateSolidBrush(COLORREF(C_RAIL));
            self.brushes.list = CreateSolidBrush(COLORREF(C_BG));
            self.brushes.card = CreateSolidBrush(COLORREF(C_CARD));

            // Navigation rail: an owner-drawn listbox of the sections.
            let list_class = Wide::new("LISTBOX");
            let rail_style = WS_CHILD.0
                | WS_VISIBLE.0
                | WS_CLIPSIBLINGS.0
                | WS_VSCROLL.0
                | LBS_OWNERDRAWFIXED
                | LBS_HASSTRINGS
                | LBS_NOTIFY;
            self.rail = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                list_class.pcwstr(),
                PCWSTR::from_raw(std::ptr::null()),
                WINDOW_STYLE(rail_style),
                0,
                0,
                self.px(RAIL_W),
                self.px(760),
                self.hwnd,
                HMENU(ID_RAIL as *mut _),
                None,
                None,
            )
            .expect("failed to create the nav rail");
            for section in schema::SECTIONS {
                let text = wide(section);
                SendMessageW(
                    self.rail,
                    LB_ADDSTRING,
                    None,
                    LPARAM(text.as_ptr() as isize),
                );
            }
            SendMessageW(self.rail, LB_SETCURSEL, WPARAM(0), None);
            SendMessageW(self.rail, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));
            let _ = SetWindowTheme(self.rail, Wide::new("").pcwstr(), PCWSTR::null());

            // The key/value list.
            let list_style = WS_CHILD.0
                | WS_VISIBLE.0
                | WS_CLIPSIBLINGS.0
                | WS_TABSTOP.0
                | WS_VSCROLL.0
                | LBS_OWNERDRAWFIXED
                | LBS_HASSTRINGS
                | LBS_NOTIFY;
            self.list = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                list_class.pcwstr(),
                PCWSTR::from_raw(std::ptr::null()),
                WINDOW_STYLE(list_style),
                0,
                0,
                self.px(LIST_W),
                self.px(400),
                self.hwnd,
                HMENU(ID_LIST as *mut _),
                None,
                None,
            )
            .expect("failed to create the settings list");
            SendMessageW(self.list, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));
            let _ = SetWindowTheme(self.list, Wide::new("").pcwstr(), PCWSTR::null());

            // The search field.
            let edit_class = Wide::new("Edit");
            let search_style = WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32;
            self.search = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                edit_class.pcwstr(),
                PCWSTR::from_raw(std::ptr::null()),
                WINDOW_STYLE(search_style),
                0,
                0,
                self.px(LIST_W),
                self.px(FIELD_H),
                self.hwnd,
                HMENU(ID_SEARCH as *mut _),
                None,
                None,
            )
            .expect("failed to create the search field");
            set_text(self.search, SEARCH_PLACEHOLDER);
            SendMessageW(self.search, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));
            let _ = SetWindowTheme(self.search, Wide::new("").pcwstr(), PCWSTR::null());

            // The value editors (created empty; rebuilt on selection change).
            let edit_style = WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32;
            self.editor = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                edit_class.pcwstr(),
                PCWSTR::from_raw(std::ptr::null()),
                WINDOW_STYLE(edit_style),
                0,
                0,
                200,
                self.px(FIELD_H),
                self.hwnd,
                HMENU(ID_EDITOR as *mut _),
                None,
                None,
            )
            .expect("failed to create the value editor");
            SendMessageW(self.editor, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));
            self.editor2 = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                edit_class.pcwstr(),
                PCWSTR::from_raw(std::ptr::null()),
                WINDOW_STYLE(edit_style),
                0,
                0,
                200,
                self.px(FIELD_H),
                self.hwnd,
                HMENU(ID_EDITOR2 as *mut _),
                None,
                None,
            )
            .expect("failed to create the companion editor");
            SendMessageW(self.editor2, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));

            // The painted field that covers a drop-down control. It is
            // created after the editors and raised again whenever a
            // drop-down is rebuilt, so it always sits on top.
            let overlay_class = Wide::new(OVERLAY_CLASS);
            self.overlay = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                overlay_class.pcwstr(),
                PCWSTR::from_raw(std::ptr::null()),
                WINDOW_STYLE(WS_CHILD.0 | WS_CLIPSIBLINGS.0),
                0,
                0,
                200,
                self.px(FIELD_H),
                self.hwnd,
                HMENU::default(),
                None,
                Some(self as *mut App as *const core::ffi::c_void),
            )
            .expect("failed to create the value field overlay");

            // The buttons.
            let button_class = Wide::new("Button");
            // The themed push button on this host is light and there is no
            // dark-mode switch left in uxtheme, so the buttons are drawn by
            // the app itself.
            let btn_style = WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_OWNERDRAW;
            self.apply = make_button(
                self.hwnd,
                button_class.pcwstr(),
                ID_APPLY,
                "Save",
                btn_style,
            );
            self.revert = make_button(
                self.hwnd,
                button_class.pcwstr(),
                ID_REVERT,
                "Revert",
                btn_style,
            );
            self.browse = make_button(
                self.hwnd,
                button_class.pcwstr(),
                ID_BROWSE,
                "Browse...",
                btn_style,
            );
            self.test = make_button(
                self.hwnd,
                button_class.pcwstr(),
                ID_TEST,
                "Test connection",
                btn_style,
            );
            for hwnd in [self.apply, self.revert, self.browse, self.test] {
                SendMessageW(hwnd, WM_SETFONT, WPARAM(self.fonts.body.0 as usize), LPARAM(0));
                let _ = SetWindowTheme(hwnd, Wide::new("").pcwstr(), PCWSTR::null());
            }

            self.refresh_list();
            self.update_save_state();
            self.layout();
        }
    }

    /// Handle a search query change.
    fn apply_query(&mut self, raw: String) {
        self.query = raw;
        let keep = self
            .selected
            .and_then(|s| self.visible.iter().position(|v| v.key == s.key));
        self.refresh_list();
        // Try to restore the previous selection if it survived filtering.
        let _ = keep;
    }
}

/// Draw one of the app's buttons.
///
/// The control keeps its own behaviour -- click, focus, keyboard -- and
/// only the face and the label are drawn here.
unsafe fn draw_button(app: &App, dis: &DRAWITEMSTRUCT) {
    let hdc = dis.hDC;
    let rc = dis.rcItem;
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w <= 0 || h <= 0 {
        return;
    }
    let state = dis.itemState.0;
    let enabled = state & ODS_DISABLED.0 == 0;
    let pressed = state & ODS_SELECTED.0 != 0;
    let focused = state & ODS_FOCUS.0 != 0;
    let primary = dis.CtlID == ID_APPLY as u32;

    let (fill, border, text_color) = if primary {
        if enabled {
            (
                if pressed { 0x00A05A00 } else { C_ACCENT },
                if pressed { 0x00A05A00 } else { C_ACCENT },
                C_TEXT,
            )
        } else {
            (0x00303030, 0x00343434, C_TEXT_3)
        }
    } else if enabled {
        (
            if pressed { 0x00282828 } else { 0x00303030 },
            if focused { C_ACCENT } else { C_CARD_BORDER },
            C_TEXT,
        )
    } else {
        (0x00282828, 0x00323232, C_TEXT_3)
    };

    round_rect(hdc, 0, 0, w, h, app.px(4), Some(fill), Some(border));

    let label = control_text(dis.hwndItem);
    draw_text(
        hdc,
        0,
        0,
        w,
        h,
        &label,
        app.fonts.body,
        text_color,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

/// Create a themed push button.
unsafe fn make_button(
    parent: HWND,
    class: PCWSTR,
    id: usize,
    text: &str,
    style: u32,
) -> HWND {
    let title = Wide::new(text);
    // Never panic here: this runs inside the WndProc when the detail pane
    // rebuilds, and a panic there aborts the process (see build_editor).
    match CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        title.pcwstr(),
        WINDOW_STYLE(style),
        0,
        0,
        100,
        28,
        parent,
        HMENU(id as *mut _),
        None,
        None,
    ) {
        Ok(h) if !h.is_invalid() => h,
        _ => HWND::default(),
    }
}

// Re-export the LBS_* style bits as u32 for the listbox style mask.
const LBS_OWNERDRAWFIXED: u32 = 0x0010;
const BS_OWNERDRAW: u32 = 0x000B;
const LBS_HASSTRINGS: u32 = 0x0040;
const LBS_NOTIFY: u32 = 0x0001;
/// The only listbox notification the selection handlers act on; focus
/// notifications (4, 5) must not rebuild the detail pane.
const LBN_SELCHANGE: u32 = 0x0001;

/// Window procedure for the settings window.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            let app_ptr = cs.lpCreateParams as *mut App;
            if !app_ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
            let dpi = GetDpiForWindow(hwnd).max(96);
            mmi.ptMinTrackSize.x = 940 * dpi as i32 / 96;
            mmi.ptMinTrackSize.y = 520 * dpi as i32 / 96;
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_invalid() {
                if let Some(app) = app_from(hwnd) {
                    paint_app(app, hdc);
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_PRINTCLIENT => {
            let hdc = HDC(wparam.0 as _);
            if let Some(app) = app_from(hwnd) {
                paint_app(app, hdc);
            }
            LRESULT(0)
        }
        WM_PRINT => {
            // A capture of a window that is behind other windows asks the
            // window to draw itself. The children have to draw themselves
            // too, or the capture shows the parent's paint with the
            // controls missing from it.
            let flags = (lparam.0 as usize) & !(PRF_CHILDREN as usize);
            let hdc = HDC(wparam.0 as _);
            if let Some(app) = app_from(hwnd) {
                paint_app(app, hdc);
            }
            let overlay = app_from(hwnd).map(|app| app.overlay);
            print_children(hwnd, hdc, flags, overlay);
            LRESULT(0)
        }
        WM_MEASUREITEM => {
            let mi = &mut *(lparam.0 as *mut MEASUREITEMSTRUCT);
            let dpi = GetDpiForWindow(hwnd).max(96);
            mi.itemHeight = (ROW_H * dpi as i32 / 96) as u32;
            LRESULT(1)
        }
        WM_DRAWITEM => {
            let dis = &*(lparam.0 as *const DRAWITEMSTRUCT);
            if let Some(app) = app_from(hwnd) {
                let button = dis.hwndItem == app.apply
                    || dis.hwndItem == app.revert
                    || dis.hwndItem == app.browse
                    || dis.hwndItem == app.test;
                if button {
                    draw_button(app, dis);
                } else {
                    draw_list_item(app, dis);
                }
            }
            LRESULT(1)
        }
        WM_CTLCOLORLISTBOX => {
            let ctl = HWND(lparam.0 as *mut core::ffi::c_void);
            if let Some(app) = app_from(hwnd) {
                // The rail and the settings list are owner-drawn, so the
                // text colours only matter for the one list box that is not:
                // the `ComboLBox` a ComboBox spawns when its dropdown opens.
                // Its parent (the ComboBox) forwards this message here with
                // `lparam` = that list box. The text is drawn OPAQUE, so the
                // text background colour must be set to the brush colour:
                // left at its default (COLOR_WINDOW, white) every unselected
                // row renders as white text on a white rectangle. The
                // highlighted row keeps the system highlight colours
                // (COLOR_HIGHLIGHT / COLOR_HIGHLIGHTTEXT), which stay readable.
                let (brush, color) = if ctl == app.rail {
                    (app.brushes.rail, C_RAIL)
                } else {
                    (app.brushes.list, C_BG)
                };
                SetTextColor(HDC(wparam.0 as *mut core::ffi::c_void), COLORREF(C_TEXT));
                SetBkColor(HDC(wparam.0 as *mut core::ffi::c_void), COLORREF(color));
                SetBkMode(HDC(wparam.0 as *mut core::ffi::c_void), OPAQUE);
                return LRESULT(brush.0 as isize);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            if let Some(app) = app_from(hwnd) {
                let ctl = HWND(lparam.0 as *mut core::ffi::c_void);
                let color = if ctl == app.search && app.search_placeholder {
                    C_TEXT_3
                } else {
                    C_TEXT
                };
                SetTextColor(HDC(wparam.0 as *mut core::ffi::c_void), COLORREF(color));
                // The edit paints its own client with the brush from this
                // message, so the brush has to be the colour of the field
                // the window paints around it. A themed edit ignores
                // TRANSPARENT here, and this build of Windows has no
                // SetPreferredAppMode to switch the common controls to
                // their dark theme.
                SetBkMode(HDC(wparam.0 as *mut core::ffi::c_void), TRANSPARENT);
                return LRESULT(app.brushes.field.0 as isize);
            }
            LRESULT(0)
        }
        WM_CTLCOLORBTN | WM_CTLCOLORSTATIC => {
            if let Some(app) = app_from(hwnd) {
                SetTextColor(HDC(wparam.0 as *mut core::ffi::c_void), COLORREF(C_TEXT));
                SetBkMode(HDC(wparam.0 as *mut core::ffi::c_void), TRANSPARENT);
                return LRESULT(app.brushes.card.0 as isize);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if let Some(app) = app_from(hwnd) {
                app.layout();
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(app) = app_from(hwnd) {
                let dpi = GetDpiForWindow(hwnd).max(96);
                app.rebuild_fonts(dpi);
                app.layout();
            }
            let rect = &*(lparam.0 as *const RECT);
            let _ = MoveWindow(
                hwnd,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                true,
            );
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as usize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if app_is_busy(hwnd) {
                return LRESULT(0);
            }
            set_app_busy(hwnd, true);
            match id {
                ID_APPLY => {
                    if let Some(app) = app_from(hwnd) {
                        // Read the editor at the moment of the click, then
                        // validate before writing.
                        if let Some(spec) = app.selected {
                            let raw = app
                                .ed_spec
                                .and_then(|s| app.read_editor(app.editor, s));
                            if let Some(raw) = raw {
                                match schema::validate_value(spec, &raw) {
                                    Ok(_) => {
                                        app.stage(spec, &raw);
                                        app.apply_pending();
                                    }
                                    Err(e) => app.set_message(&format!("{}: {e}", spec.label)),
                                }
                            }
                        }
                    }
                }
                ID_REVERT => {
                    if let Some(app) = app_from(hwnd) {
                        app.reload();
                        app.set_message("Reverted to the values on disk.");
                    }
                }
                ID_BROWSE => {
                    if let Some(app) = app_from(hwnd) {
                        if let Some(spec) = app.selected {
                            app.browse(spec);
                        }
                    }
                }
                ID_TEST => {
                    if let Some(app) = app_from(hwnd) {
                        app.test_connection();
                    }
                }
                ID_RAIL => {
                    // Only LBN_SELCHANGE. The rail also reports LBN_SETFOCUS /
                    // LBN_KILLFOCUS; rebuilding the list on a focus change
                    // would run inside whatever control is taking focus.
                    if code == LBN_SELCHANGE {
                        if let Some(app) = app_from(hwnd) {
                            app.selected = None;
                            app.refresh_list();
                            // No SetFocus here: see the note in ID_LIST.
                        }
                    }
                }
                ID_LIST => {
                    // Only LBN_SELCHANGE. The list also reports LBN_SETFOCUS /
                    // LBN_KILLFOCUS, and a focus change is exactly what happens
                    // when the user opens a dropdown or clicks into the editor:
                    // rebuilding the detail pane on that notification destroys
                    // the control the user is clicking, mid-click, and the
                    // edit is lost (the new editor shows the old value).
                    if code == LBN_SELCHANGE {
                        if let Some(app) = app_from(hwnd) {
                            let row = app.selected_row();
                            app.selected = app.visible.get(row.max(0) as usize).copied();
                            app.refresh_detail();
                            // Deliberately NOT SetFocus(app.editor) here. This
                            // handler runs synchronously inside the listbox's own
                            // WM_LBUTTONDOWN (via LBN_SELCHANGE). The listbox takes
                            // focus on button-down (LBN_SETFOCUS) and cancels the
                            // selection change if it loses focus before the click
                            // completes, so moving focus to the editor here makes
                            // the clicked row snap back to the previous one and the
                            // detail pane never follows the mouse. Keyboard works
                            // because no focus change happens on VK_DOWN. Focus
                            // stays on the list; the user clicks into the editor.
                        }
                    }
                }
                ID_EDITOR | ID_EDITOR2 => {
                    if let Some(app) = app_from(hwnd) {
                        let (editor, spec) = if id == ID_EDITOR {
                            (app.editor, app.ed_spec)
                        } else {
                            (app.editor2, app.ed_spec2)
                        };
                        if let Some(spec) = spec {
                            if let Some(raw) = app.read_editor(editor, spec) {
                                app.stage(spec, &raw);
                            }
                        }
                        // The painted field shows the same value.
                        if !app.overlay.is_invalid() {
                            let _ = InvalidateRect(app.overlay, None, false);
                        }
                    }
                }
                ID_SEARCH => {
                    // EN_CHANGE: the search text changed. Apply the classic
                    // placeholder trick (comctl32 v6 cue banners are not
                    // available on this host).
                    let en_change = code == 0x0300;
                    let en_killfocus = code == 0x0200;
                    let en_setfocus = code == 0x0100;
                    if let Some(app) = app_from(hwnd) {
                        if en_setfocus && app.search_placeholder {
                            // Select all so the next keystroke replaces the
                            // placeholder.
                            SendMessageW(app.search, EM_SETSEL, WPARAM(0), LPARAM(-1));
                        } else if en_killfocus {
                            if app.query.is_empty() {
                                app.search_placeholder = true;
                                set_text(app.search, SEARCH_PLACEHOLDER);
                            }
                        } else if en_change {
                            let text = control_text(app.search);
                            if app.search_placeholder {
                                if text == SEARCH_PLACEHOLDER {
                                    // Still the placeholder; no query.
                                } else if let Some(rest) = text.strip_prefix(SEARCH_PLACEHOLDER) {
                                    app.search_placeholder = false;
                                    app.apply_query(rest.to_string());
                                    set_text(app.search, rest);
                                    SendMessageW(app.search, EM_SETSEL, WPARAM(0), LPARAM(-1));
                                } else {
                                    app.search_placeholder = false;
                                    app.apply_query(text);
                                }
                            } else {
                                app.apply_query(text);
                            }
                            // Redraw the search field with the new text color.
                            let _ = InvalidateRect(app.search, None, true);
                        }
                    }
                }
                _ => {}
            }
            set_app_busy(hwnd, false);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_STATUS {
                if let Some(app) = app_from(hwnd) {
                    // Catch a rail change whose notification never arrived.
                    if app.rail_index() != app.shown_section {
                        app.selected = None;
                        app.refresh_list();
                    }
                    update_daemon_state(app);
                }
            }
            LRESULT(0)
        }
        WM_TEST_DONE => {
            if let Some(app) = app_from(hwnd) {
                // A poisoned mutex must not abort the process from WM_TIMER.
                let result = app.test_result.lock().unwrap_or_else(|p| p.into_inner()).clone();
                if let Some(text) = result {
                    app.set_message(&text);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(app) = app_from(hwnd) {
                for font in [
                    app.fonts.body,
                    app.fonts.strong,
                    app.fonts.cap,
                    app.fonts.title,
                ] {
                    if !font.0.is_null() {
                        let _ = DeleteObject(HGDIOBJ(font.0));
                    }
                }
                for brush in [
                    app.brushes.field,
                    app.brushes.rail,
                    app.brushes.list,
                    app.brushes.card,
                ] {
                    if !brush.0.is_null() {
                        let _ = DeleteObject(HGDIOBJ(brush.0));
                    }
                }
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Borrow the `App` stored on the window.
unsafe fn app_from(hwnd: HWND) -> Option<&'static mut App> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if ptr.is_null() {
        None
    } else {
        Some(&mut *ptr)
    }
}

/// Print every child window into the parent's DC, in z-order.
unsafe fn print_children(parent: HWND, hdc: HDC, flags: usize, overlay: Option<HWND>) {
    // The vector has to live in one place for the whole enumeration: a
    // callback that pushes into a stack vector writes into a buffer that
    // reallocation has already moved, and the later children are lost.
    let kids: *mut Vec<HWND> = Box::into_raw(Box::new(Vec::new()));
    let _ = EnumChildWindows(parent, Some(collect_child), LPARAM(kids as isize));
    let list = &*kids;
    let order: Vec<HWND> = list.clone();
    for kid in order.iter().copied() {
        if Some(kid) == overlay {
            continue;
        }
        print_one(parent, hdc, flags, kid);
    }
    // The overlay sits on top of the control it covers, so it prints last.
    if let Some(o) = overlay {
        print_one(parent, hdc, flags, o);
    }
    drop(Box::from_raw(kids));
}

/// Print one child window into the parent's DC at the child's own origin.
unsafe fn print_one(parent: HWND, hdc: HDC, flags: usize, kid: HWND) {
    let mut rc = RECT::default();
    let _ = GetWindowRect(kid, &mut rc);
    let mut pt = POINT { x: rc.left, y: rc.top };
    let _ = ScreenToClient(parent, &mut pt);
    let _ = SetViewportOrgEx(hdc, pt.x, pt.y, None);
    // WM_PRINT takes the device context in wParam and the flags in lParam.
    let _ = SendMessageW(kid, WM_PRINT, WPARAM(hdc.0 as usize), LPARAM(flags as isize));
}

/// Collect a child window for `print_children`.
unsafe extern "system" fn collect_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let vec = lparam.0 as *mut Vec<HWND>;
    if !vec.is_null() {
        (*vec).push(hwnd);
    }
    TRUE
}

/// Whether a handler is already running for this window.
unsafe fn app_is_busy(hwnd: HWND) -> bool {
    match app_from(hwnd) {
        Some(app) => app.busy,
        None => false,
    }
}

/// Mark a handler as running (or not) for this window.
unsafe fn set_app_busy(hwnd: HWND, busy: bool) {
    if let Some(app) = app_from(hwnd) {
        app.busy = busy;
    }
}

/// Refresh the daemon's live state in the bottom bar.
fn update_daemon_state(app: &mut App) {
    let daemon = match voxtype::daemon_status::running_version() {
        voxtype::daemon_status::DaemonVersion::Running(v) => format!("daemon {v} running"),
        voxtype::daemon_status::DaemonVersion::NotRunning => "daemon not running".to_string(),
        voxtype::daemon_status::DaemonVersion::Unknown => {
            "daemon running (version unknown)".to_string()
        }
    };
    let state = std::fs::read_to_string(Config::runtime_dir().join("state"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    app.set_daemon_state(&format!("{daemon} · state: {state}"));
}

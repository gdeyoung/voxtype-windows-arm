//! Windows ARM64 settings GUI — a native Win32 window generated from the
//! same `CONFIG_KEYS` schema the TUI and `voxtype config set` use.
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
//! Layout is a two-pane master/detail: a tab strip picks the section, the
//! list below shows every setting in that section with its current value,
//! and the right pane edits the selected setting with a control matched to
//! its type — a checkbox for a bool, a dropdown for a closed enum, a text
//! field otherwise.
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

use std::path::PathBuf;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, INITCOMMONCONTROLSEX, ICC_LISTVIEW_CLASSES, ICC_STANDARD_CLASSES,
    ICC_TAB_CLASSES, NMHDR, TCM_GETCURSEL, TCM_INSERTITEMW, TCM_SETCURSEL, TCN_SELCHANGE,
    BST_CHECKED, BST_UNCHECKED, TCIF_TEXT, TCITEMW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowTextW, ShowWindow, TranslateMessage, MSG, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_GETTEXT, WM_GETTEXTLENGTH,
    WM_NOTIFY, WM_TIMER, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_CLIENTEDGE,
    WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX,
    CB_ADDSTRING, CB_GETCURSEL, CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_SETCURSEL, CBS_DROPDOWN,
    CBS_DROPDOWNLIST, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL, ES_NUMBER, GWLP_USERDATA,
    IDC_ARROW, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, HMENU, SetTimer,
    PostQuitMessage, CREATESTRUCTW, MessageBoxW, MB_ICONERROR, MB_OK,
};

use voxtype::config::schema::{self, KeySpec, KeyType};
use voxtype::config::Config;
use voxtype::config_set;

/// Report a fatal error to the user and exit.
///
/// The settings GUI is a windowed app with no console, so a Rust panic
/// kills the process with nothing on screen: the Start-menu entry appears
/// to do nothing. A message box is the only way the user finds out why
/// the window never appeared.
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

/// Turn any panic into a message box instead of a silent exit.
///
/// The GUI has no console. A panic on the main thread would close the
/// process and the user would see nothing but a Start-menu entry that
/// appears to do nothing — no message, no error, no log. One hook covers
/// every panic site, including the ones that cannot be reached by an
/// explicit check.
fn install_panic_dialog() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = format!(
            "Voxtype Settings hit a problem and has to close.\n\n{info}"
        );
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
///
/// `PCWSTR` borrows its buffer, so the buffer has to stay alive across the
/// call. A helper returning a `PCWSTR` would dangle the moment the helper
/// returned, so the buffer is bound inside a block that lives to the end
/// of the statement.
macro_rules! set_text {
    ($hwnd:expr, $text:expr) => {{
        let buf = wide($text);
        let _ = unsafe { SetWindowTextW($hwnd, PCWSTR(buf.as_ptr())) };
    }};
}


/// Control identifiers.
const ID_TAB: usize = 100;
const ID_LIST: usize = 101;
const ID_APPLY: usize = 102;
const ID_REVERT: usize = 103;
const ID_STATUS: usize = 104;
const ID_EDITOR: usize = 105;
const ID_LABEL: usize = 106;
const ID_HINT: usize = 107;

/// Timer that polls the daemon's state file to show live status.
const TIMER_STATUS: usize = 1;

/// Window class name.
const CLASS_NAME: &str = "VoxtypeSettingsWindow";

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
        // Map-valued keys are not edited per-row: the panel shows the
        // scalar keys only, and `text.replacements` is edited as a whole.
        KeyType::MapString => ControlKind::Text,
    }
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

/// Parse the text an editor produced back into the string form the config
/// file wants. Bools are normalized to `true`/`false` because TOML rejects
/// other spellings.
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

/// The panel's state.
struct App {
    /// The config file being edited.
    config_path: PathBuf,
    /// The parsed config, reloaded when the file changes on disk.
    cfg: Config,
    /// Every spec, in schema order.
    specs: Vec<&'static KeySpec>,
    /// The specs shown in the list, i.e. those in the selected section.
    visible: Vec<&'static KeySpec>,
    /// The spec currently open in the detail pane.
    selected: Option<&'static KeySpec>,
    /// The value staged for the selected spec, if the user changed it.
    pending: Option<(String, String)>,
    /// Handle of the tab control.
    tab: HWND,
    /// Handle of the list control.
    list: HWND,
    /// The tab index the list was last built for.
    ///
    /// `TCN_SELCHANGE` is the fast path, but a notification can be missed:
    /// the tab control posts it to the parent, and a parent that is busy
    /// rebuilding its own controls can drop it. The status poll already
    /// runs once a second, so it also compares the tab index against this
    /// and rebuilds the list if they disagree. The GUI then always shows
    /// the section that is actually selected, even if the notification
    /// never arrived.
    shown_tab: i32,
    /// Handle of the status text.
    status: HWND,
    /// Handle of the detail editor.
    editor: HWND,
    /// Handle of the detail label.
    label: HWND,
    /// Handle of the detail hint text.
    hint: HWND,
    /// Handle of the main window.
    hwnd: HWND,
    /// Set while a window-proc handler is running, so a notification that
    /// arrives mid-handler does not re-enter and alias the `App` borrow.
    busy: bool,
}

impl App {
    /// Reload the config from disk and refresh the displayed values.
    fn reload(&mut self) {
        if let Ok(cfg) = voxtype::config::load_config(Some(&self.config_path)) {
            self.cfg = cfg;
        }
        self.pending = None;
        self.refresh_list();
        self.refresh_detail();
    }

    /// Whether a key should be shown for the current config.
    ///
    /// Mirrors the TUI's rules: a key gated on an engine only shows while
    /// that engine is selected, a key needing an uncompiled feature is
    /// hidden, and an ONNX-only key is hidden when a `.gguf` model is in use.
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

    /// The section currently selected in the tab control.
    fn current_section(&self) -> Option<&'static str> {
        let idx = self.tab_index();
        schema::SECTIONS.get(idx as usize).copied()
    }

    fn tab_index(&self) -> i32 {
        let r = unsafe { SendMessageW(self.tab, TCM_GETCURSEL, None, None) };
        r.0 as i32
    }

    /// The current on-disk value of a spec.
    fn current_value(&self, spec: &KeySpec) -> String {
        display_value(&schema::resolve(spec.key, &self.cfg).unwrap_or(serde_json::Value::Null))
    }

    /// Rebuild the list of settings for the selected section.
    fn refresh_list(&mut self) {
        let section = self.current_section();
        self.shown_tab = self.tab_index();
        self.visible = self
            .specs
            .iter()
            .copied()
            .filter(|s| Some(s.section) == section && self.spec_is_applicable(s))
            .collect();

        unsafe {
            SendMessageW(self.list, LB_RESETCONTENT, None, None);
            for spec in &self.visible {
                let value = self.current_value(spec);
                let text = wide(&format!("{}  —  {}", spec.label, value));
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
        unsafe {
            if let Some(r) = row {
                SendMessageW(self.list, LB_SETCURSEL, WPARAM(r), None);
            }
        }
        self.refresh_detail();
    }

    /// Rebuild the detail pane for the selected setting.
    fn refresh_detail(&mut self) {
        let Some(spec) = self.selected else {
            set_text!(self.label, "No setting selected.");
            set_text!(self.hint, "");
            unsafe {
                let _ = ShowWindow(self.editor, SW_HIDE);
            }
            return;
        };

        let kind = control_kind(spec);
        let current = self.current_value(spec);
        let staged = self
            .pending
            .as_ref()
            .filter(|(k, _)| *k == spec.key)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| current.clone());

        let mut hint = spec.description.to_string();
        if spec.restart_required {
            hint.push_str(
                "\n\nTakes effect after the daemon restarts (notification-area icon > Restart Voxtype).",
            );
        }
        if let Some((k, v)) = &self.pending {
            if *k == spec.key {
                hint.push_str(&format!("\n\nUnsaved change: {v}"));
            }
        }

        set_text!(self.label, spec.label);
        set_text!(self.hint, &hint);

        // The editor's type depends on the key, so the control is rebuilt
        // whenever the selection changes type.
        self.build_editor(spec, &kind, &staged);
    }

    /// Create the editor control matching the key's type.
    fn build_editor(&mut self, spec: &KeySpec, kind: &ControlKind, current: &str) {
        unsafe {
            // Destroy the previous editor before making a new one.
            if !self.editor.is_invalid() {
                let _ = DestroyWindow(self.editor);
            }

            let (class, style, ex_style) = match kind {
                ControlKind::Checkbox => (
                    Wide::new("Button"),
                    WINDOW_STYLE((BS_AUTOCHECKBOX as u32) | WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0),
                    WINDOW_EX_STYLE(0),
                ),
                ControlKind::Choice { open, .. } => (
                    Wide::new("ComboBox"),
                    WINDOW_STYLE(
                        WS_CHILD.0
                            | WS_VISIBLE.0
                            | WS_TABSTOP.0
                            | if *open {
                                CBS_DROPDOWN as u32
                            } else {
                                CBS_DROPDOWNLIST as u32
                            },
                    ),
                    WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0),
                ),
                // A dynamic enum is always editable: its choices are
                // discovered at runtime, so the list can never be closed.
                ControlKind::Dynamic { .. } => (
                    Wide::new("ComboBox"),
                    WINDOW_STYLE(
                        WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | CBS_DROPDOWN as u32,
                    ),
                    WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0),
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
                    WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0),
                ),
            };

            // A checkbox carries its label as its window text; every other
            // control leaves the title empty.
            let title = match kind {
                ControlKind::Checkbox => Wide::new(spec.label),
                _ => Wide::new(""),
            };

            self.editor = CreateWindowExW(
                ex_style,
                class.pcwstr(),
                title.pcwstr(),
                style,
                575,
                60,
                405,
                match kind {
                    ControlKind::Checkbox => 24,
                    ControlKind::Choice { .. } | ControlKind::Dynamic { .. } => 405,
                    _ => 24,
                },
                self.hwnd,
                HMENU(ID_EDITOR as *mut _),
                None,
                None,
            )
            .expect("failed to create the value editor");

            match kind {
                ControlKind::Checkbox => {
                    set_checkbox(self.editor, current.eq_ignore_ascii_case("true"));
                }
                ControlKind::Choice { choices, open } => {
                    for choice in *choices {
                        combo_add(self.editor, choice);
                    }
                    match choices.iter().position(|c| *c == current) {
                        Some(idx) => combo_select(self.editor, idx as i32),
                        None if *open => {
                            // An open enum allows values outside the preset
                            // list; show the current one so it stays visible.
                            let idx = combo_add(self.editor, current);
                            combo_select(self.editor, idx);
                        }
                        None => {}
                    }
                }
                ControlKind::Dynamic { source } => {
                    let choices = dynamic_choices(source, &self.cfg);
                    for choice in &choices {
                        combo_add(self.editor, choice);
                    }
                    if let Some(idx) = choices.iter().position(|c| *c == current) {
                        combo_select(self.editor, idx as i32);
                    }
                }
                ControlKind::Text | ControlKind::Number => {
                    let text = wide(current);
                    let _ = SetWindowTextW(self.editor, PCWSTR(text.as_ptr()));
                }
            }
            let _ = SetFocus(self.editor);
        }
    }

    /// Read the editor's current value.
    fn read_editor(&self) -> Option<String> {
        let spec = self.selected?;
        let kind = control_kind(spec);
        let raw = match kind {
            ControlKind::Checkbox => {
                if checkbox_checked(self.editor) {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            }
            ControlKind::Choice { .. } | ControlKind::Dynamic { .. } => combo_text(self.editor),
            ControlKind::Text | ControlKind::Number => control_text(self.editor),
        };
        Some(normalize_input(&kind, &raw))
    }

    /// Write the staged change to the config file.
    fn apply_pending(&mut self) {
        let Some((key, raw)) = self.pending.clone() else {
            self.set_status("Nothing to save.");
            return;
        };

        match config_set::set_key(self.config_path.clone(), &key, &raw) {
            Ok(outcome) => {
                let mut msg = format!("Saved {key}.");
                if outcome.restart_required {
                    msg.push_str(" Restart it from the notification-area icon for it to take effect.");
                }
                if let Some(w) = &outcome.warning {
                    msg.push(' ');
                    msg.push_str(w);
                }
                self.pending = None;
                self.reload();
                self.set_status(&msg);
            }
            Err(e) => {
                self.set_status(&format!("Could not save {key}: {e}"));
            }
        }
    }

    fn set_status(&self, text: &str) {
        set_text!(self.status, text);
    }
}

/// Win32 wide-string helper.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A null-terminated wide string that owns its buffer.
///
/// The Win32 API takes a `PCWSTR`, which borrows the buffer it points at.
/// Building the pointer inline -- `PCWSTR(wide(s).as_ptr())` -- drops the
/// `Vec` at the end of that statement, leaving a dangling pointer that the
/// API then reads as garbage. That is how the first run of this window
/// failed with "Cannot find window class": the class name was freed before
/// `CreateWindowExW` ever looked at it.
///
/// Owning the buffer in a binding that outlives the call removes the whole
/// class of bug.
struct Wide(Vec<u16>);

impl Wide {
    fn new(s: &str) -> Self {
        Wide(s.encode_utf16().chain(std::iter::once(0)).collect())
    }

    /// The pointer to hand to the Win32 API.
    fn pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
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

/// Read the check state of a checkbox.
fn checkbox_checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, None, None).0 == BST_CHECKED.0 as isize }
}

/// Set the check state of a checkbox.
fn set_checkbox(hwnd: HWND, checked: bool) {
    unsafe {
        SendMessageW(
            hwnd,
            BM_SETCHECK,
            WPARAM(if checked {
                BST_CHECKED.0 as usize
            } else {
                BST_UNCHECKED.0 as usize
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

/// The text of the selected (or typed) combo box entry.
fn combo_text(hwnd: HWND) -> String {
    let idx = combo_selected(hwnd);
    if idx >= 0 {
        unsafe {
            let len = SendMessageW(hwnd, CB_GETLBTEXTLEN, WPARAM(idx as usize), None).0 as usize;
            if len == 0 {
                return String::new();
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
    control_text(hwnd)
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
            // The installed models are what the daemon can actually use, so
            // offer those too even if they are not in the catalog.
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

fn main() {
    install_panic_dialog();

    unsafe {
        // The tab and list controls live in comctl32. Load it explicitly
        // so the classes are registered before the window asks for them:
        // a class that is missing surfaces as "Cannot find window class"
        // when the control is created.
        let _ = LoadLibraryW(Wide::new("comctl32.dll").pcwstr());
        let ice = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_TAB_CLASSES | ICC_LISTVIEW_CLASSES,
        };
        // Registering is best-effort. A FALSE return does not mean the
        // classes are missing -- it reports that the registration did
        // not happen, which is not the same thing, and the classes this
        // window needs are demonstrably present: the tab control and the
        // list are created a moment later without trouble. Treating it
        // as fatal kills a window that would have worked.
        let _ = InitCommonControlsEx(&ice);
    }

    let config_path = Config::default_path().unwrap_or_else(|| {
        Config::config_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("config.toml")
    });
    let cfg = voxtype::config::load_config(Some(&config_path)).unwrap_or_default();

    let mut app = App {
        config_path,
        cfg,
        specs: schema::scalar_keys().collect(),
        visible: Vec::new(),
        selected: None,
        pending: None,
        tab: HWND::default(),
        list: HWND::default(),
        shown_tab: -1,
        status: HWND::default(),
        editor: HWND::default(),
        label: HWND::default(),
        hint: HWND::default(),
        hwnd: HWND::default(),
        busy: false,
    };

    // `GetModuleHandleW` hands back an HMODULE; the window APIs want an
    // HINSTANCE, which is the same handle re-typed.
    let instance = unsafe { HINSTANCE(GetModuleHandleW(None).unwrap().0) };
    let class = Wide::new(CLASS_NAME);

    unsafe {
        let wc = windows::Win32::UI::WindowsAndMessaging::WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.pcwstr(),
            hCursor: windows::Win32::UI::WindowsAndMessaging::LoadCursorW(None, IDC_ARROW)
                .unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut core::ffi::c_void),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let title = wide("Voxtype Settings");
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.pcwstr(),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            100,
            100,
            1000,
            660,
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
    /// Create the child controls: the section tabs, the settings list, the
    /// detail pane, and the buttons.
    fn build_ui(&mut self) {
        unsafe {
            let tab_class = Wide::new("SysTabControl32");
            self.tab = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                tab_class.pcwstr(),
                PCWSTR::from_raw(std::ptr::null()),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                10,
                10,
                970,
                26,
                self.hwnd,
                HMENU(ID_TAB as *mut _),
                None,
                None,
            )
            .expect("failed to create the tab control");

            for (i, section) in schema::SECTIONS.iter().enumerate() {
                // `TCM_INSERTITEMW` takes a pointer to a `TCITEMW` struct,
                // not a bare string. Handing it a string pointer makes the
                // control read the string bytes as the struct and then
                // dereference whatever it finds in `pszText`.
                let mut text = wide(section);
                let mut item = TCITEMW {
                    mask: TCIF_TEXT,
                    pszText: PWSTR(text.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    self.tab,
                    TCM_INSERTITEMW,
                    WPARAM(i),
                    LPARAM(&mut item as *mut TCITEMW as isize),
                );
            }
            SendMessageW(self.tab, TCM_SETCURSEL, WPARAM(0), None);

            // The settings list for the selected section.
            let list_class = Wide::new("LISTBOX");
            self.list = CreateWindowExW(
                WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0),
                list_class.pcwstr(),
                PCWSTR::from_raw(std::ptr::null()),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_TABSTOP,
                10,
                44,
                550,
                540,
                self.hwnd,
                HMENU(ID_LIST as *mut _),
                None,
                None,
            )
            .expect("failed to create the settings list");

            // Detail pane: the setting name, the editor, and the hint.
            let static_class = Wide::new("Static");
            let label_text = wide("");
            self.label = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                static_class.pcwstr(),
                PCWSTR(label_text.as_ptr()),
                WS_CHILD | WS_VISIBLE,
                575,
                30,
                405,
                20,
                self.hwnd,
                HMENU(ID_LABEL as *mut _),
                None,
                None,
            )
            .expect("failed to create the detail label");

            let hint_text = wide("");
            self.hint = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                static_class.pcwstr(),
                PCWSTR(hint_text.as_ptr()),
                WS_CHILD | WS_VISIBLE,
                575,
                105,
                405,
                150,
                self.hwnd,
                HMENU(ID_HINT as *mut _),
                None,
                None,
            )
            .expect("failed to create the detail hint");

            let status = wide("");
            let static_class = Wide::new("Static");
            self.status = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                static_class.pcwstr(),
                PCWSTR(status.as_ptr()),
                WS_CHILD | WS_VISIBLE,
                10,
                592,
                970,
                18,
                self.hwnd,
                HMENU(ID_STATUS as *mut _),
                None,
                None,
            )
            .expect("failed to create the status line");

            self.create_buttons();
            self.refresh_list();
        }
    }

    /// The Apply / Revert buttons.
    fn create_buttons(&mut self) {
        unsafe {
            let class = Wide::new("Button");
            let apply = wide("Save");
            let revert = wide("Reload");
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.pcwstr(),
                PCWSTR(apply.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                575,
                275,
                140,
                28,
                self.hwnd,
                HMENU(ID_APPLY as *mut _),
                None,
                None,
            )
            .expect("failed to create the Save button");

            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.pcwstr(),
                PCWSTR(revert.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                725,
                275,
                140,
                28,
                self.hwnd,
                HMENU(ID_REVERT as *mut _),
                None,
                None,
            )
            .expect("failed to create the Reload button");
        }
    }
}

/// Window procedure for the settings window.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            // `lparam` is a CREATESTRUCTW*, not the App. The App pointer
            // rides along in `lpCreateParams`, which is what was handed to
            // `CreateWindowExW` as `lpParam`.
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            let app_ptr = cs.lpCreateParams as *mut App;
            if !app_ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as usize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            // A control notification can arrive while the handler above is
            // still running (the editor's own notification is the common
            // case). Re-entering the handler would create a second live
            // `&mut App` aliasing the first, which is undefined behaviour.
            // The re-entrant notification is dropped; the state it would
            // have changed is already reflected in the controls.
            if app_is_busy(hwnd) {
                return LRESULT(0);
            }
            set_app_busy(hwnd, true);
            match (id, code) {
                (ID_APPLY, _) => {
                    if let Some(app) = app_from(hwnd) {
                        // Read the editor at the moment of the click, then
                        // validate before writing.
                        if let (Some(spec), Some(raw)) = (app.selected, app.read_editor()) {
                            match schema::validate_value(spec, &raw) {
                                Ok(_) => {
                                    app.pending = Some((spec.key.to_string(), raw));
                                    app.apply_pending();
                                }
                                Err(e) => app.set_status(&format!("{}: {}", spec.label, e)),
                            }
                        }
                    }
                }
                (ID_REVERT, _) => {
                    if let Some(app) = app_from(hwnd) {
                        app.reload();
                        app.set_status("Reloaded the values on disk.");
                    }
                }
                (ID_LIST, _) => {
                    if let Some(app) = app_from(hwnd) {
                        let idx = unsafe { SendMessageW(app.list, LB_GETCURSEL, None, None) }.0 as i32;
                        app.selected = app.visible.get(idx as usize).copied();
                        app.pending = None;
                        app.refresh_detail();
                    }
                }
                (ID_EDITOR, _) => {
                    // The editor changed. Stage the new value so the status
                    // line shows it is unsaved.
                    //
                    // The detail pane is NOT rebuilt here: the notification
                    // arrives from the editor control itself, so rebuilding
                    // would destroy the control mid-notification and
                    // re-enter this handler with two live `&mut App`
                    // borrows. Only the status text changes.
                    if let Some(app) = app_from(hwnd) {
                        if let (Some(spec), Some(raw)) = (app.selected, app.read_editor()) {
                            app.pending = Some((spec.key.to_string(), raw));
                            app.set_status(&format!("{key} is unsaved.", key = spec.key));
                        }
                    }
                }
                _ => {}
            }
            set_app_busy(hwnd, false);
            LRESULT(0)
        }
        WM_NOTIFY => {
            let nmhdr = &*(lparam.0 as *const NMHDR);
            if nmhdr.idFrom as usize == ID_TAB && nmhdr.code == TCN_SELCHANGE {
                if let Some(app) = app_from(hwnd) {
                    app.selected = None;
                    app.pending = None;
                    app.refresh_list();
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_STATUS {
                if let Some(app) = app_from(hwnd) {
                    // Catch a tab change whose notification never arrived.
                    // `refresh_list` is a no-op when the tab has not
                    // changed, so this costs one message per second.
                    if app.tab_index() != app.shown_tab {
                        app.selected = None;
                        app.pending = None;
                        app.refresh_list();
                    }
                    update_status_line(app);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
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
///
/// The lifetime is a lie on purpose: the `App` lives on `main`'s stack for
/// as long as the message loop runs. The borrow is only ever taken for the
/// duration of one handler, and `app_is_busy` keeps a second borrow from
/// overlapping with the first.
unsafe fn app_from(hwnd: HWND) -> Option<&'static mut App> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if ptr.is_null() {
        None
    } else {
        Some(&mut *ptr)
    }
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

/// Refresh the status line with the daemon's live state.
fn update_status_line(app: &mut App) {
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
    app.set_status(&format!("{daemon} · state: {state}"));
}



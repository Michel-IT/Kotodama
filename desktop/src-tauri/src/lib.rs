//! Kotodama • Ai Prompt Builder — Tauri v2 desktop shell.
//!
//! Modules:
//! - `browser`  : Feature 1 — in-app AI provider (multi-webview).
//! - `clipboard`: Feature 2 — global clipboard monitor.
//! - `toast`    : notification window in the bottom-right corner.
//! - `settings` : user settings persistence.

mod admin;
mod agent_channel;
#[cfg(target_os = "macos")]
mod services;
mod audio;
mod browser;
mod clipboard;
mod debug;
#[cfg(windows)]
mod display_watch;
mod favicons;
mod gesture;
mod kotodama;
mod mcp;
mod mcp_register;
mod mcp_tools;
mod netread;
mod pending_paste;
mod plaintext;
mod send_rate;
mod settings;
mod terms;
mod toast;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use settings::Settings;
use tauri::menu::{CheckMenuItem, MenuItem};
use tauri::{AppHandle, Emitter, Manager, WindowEvent, Wry};
use tauri_plugin_clipboard::Clipboard;

/// Shared app state.
pub struct AppState {
    /// Last text written by the app itself (monitor ignore-self).
    pub last_self_copy: Mutex<Option<String>>,
    /// Last notified text (dedup).
    pub last_seen: Mutex<Option<String>>,
    /// Current settings.
    pub settings: Mutex<Settings>,
    /// Reference to the "Start on login" menu item (to sync its check).
    pub autostart_item: Mutex<Option<CheckMenuItem<Wry>>>,
    pub restart_item: Mutex<Option<MenuItem<Wry>>>,
    /// Reference to the "Always on top" menu item (to sync its check).
    pub always_on_top_item: Mutex<Option<CheckMenuItem<Wry>>>,
    /// Tray "Open" / "Quit" items, to localize their text at runtime (set_tray_labels).
    pub open_item: Mutex<Option<MenuItem<Wry>>>,
    pub quit_item: Mutex<Option<MenuItem<Wry>>>,
    /// Tray "Copy the last answer": the item (enabled once there is an answer) and the answer it copies.
    pub copy_last_item: Mutex<Option<MenuItem<Wry>>>,
    pub last_answer: Mutex<Option<String>>,
    /// Localized labels for the native provider context menu (set_provider_menu_labels).
    pub menu_labels: Mutex<browser::MenuLabels>,
    /// Inline transform in progress (one at a time).
    pub inline_busy: AtomicBool,
    /// While an inline transform runs, the clipboard monitor must NOT toast the
    /// simulated Ctrl+C copy (it is not a user copy).
    pub inline_suppress_toast: AtomicBool,
    /// Whether the CURRENT in-flight inline transform's recipe has toasts enabled
    /// (`Settings.recipe_notify`, resolved once at dispatch in `inline_transform`) --
    /// `inline_toast`/`inline_finish`/`inline_fail` check this before showing anything.
    pub inline_notify: AtomicBool,
    /// Original (x,y) of the main window when it was parked off-screen for an inline
    /// transform (only set when the window was hidden); restored afterwards.
    pub inline_saved_pos: Mutex<Option<(i32, i32)>>,
    /// Readable name of the window the current inline transform took its text from (Windows):
    /// captured with the window itself at the shortcut, used on the "Paste in <window>" button.
    pub inline_target_name: Mutex<String>,
    /// A finished result that was NOT pasted (the original window is not in front, or is gone):
    /// waits for "Paste in <window>" / "Copy" on the toast. A newer one replaces it.
    pub pending_paste: Mutex<Option<pending_paste::PendingPaste>>,
}

// ============================ COMMANDS ============================

/// Brings the app to the front with the copied text already in the Instructions field.
/// Shared by the hotkey, the toast click and the tray click.
/// Main hotkey / toast "Open" / tray: open the HOME (builder) with the clipboard text
/// in the description field. Nothing auto-opens or auto-sends: the user picks
/// recipe/provider from there. (Per-recipe hotkeys do the inline transform instead.)
#[tauri::command]
fn accept_clipboard(app: AppHandle) -> Result<(), String> {
    let clipboard = app.state::<Clipboard>();
    let text = clipboard.read_text().unwrap_or_default();

    if let Some(main) = app.get_window("main") {
        browser::park_provider(&main);
        bring_to_front(&main);
        let _ = main.emit("app://provider-closed", ());
        if !text.trim().is_empty() {
            let _ = main.emit("app://fill-clipboard", text);
        }
    }
    toast::hide(&app);
    Ok(())
}

/// Closes the app entirely (used by the "Oops" fallback page's Chiudi button, same effect as
/// tray "Esci"). Also registered as an invokable command (OOPS_PAGE_JS tries invoke() AND the
/// title-sentinel poller -- belt and suspenders, since which one actually reaches Rust from a
/// `chrome-error://` document hasn't been confirmed empirically yet).
#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

/// Relaunches the app (used by the "Oops" fallback page's Riavvia button: a page reload can't fix
/// a broken webview environment, but a fresh process launch has been observed to clear it). Same
/// dual-path reasoning as `quit_app`.
#[tauri::command]
fn restart_app(app: AppHandle) {
    relaunch(&app);
}

/// A lone Alt (or a lone F10: same message) makes Windows send WM_SYSCOMMAND/SC_KEYMENU with
/// lParam == 0 and put the thread in "system menu mode": the next keystroke is eaten and the
/// WebView2 child stops answering input until Esc. Kotodama's window has no menu bar, so that
/// mode has nothing to offer. Swallow exactly that message; Alt+Space (SC_KEYMENU with
/// lParam == ' ', the window menu), Alt+F4, Alt+Left and every Ctrl+Alt+... combination are
/// separate paths and are left alone. Subclassing the top-level HWND covers the provider
/// child webviews too, because they are children of it.
#[cfg(windows)]
fn suppress_lone_alt_menu(hwnd_raw: isize) {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{SC_KEYMENU, WM_SYSCOMMAND};

    unsafe extern "system" fn proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        // The low 4 bits of wParam are used internally by the system.
        if msg == WM_SYSCOMMAND && (wparam.0 & 0xFFF0) == SC_KEYMENU as usize && lparam.0 == 0 {
            return LRESULT(0);
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    // Not undone with RemoveWindowSubclass: the three windows are created once by tauri.conf.json and only ever
    // hidden, never destroyed, and the subclass holds no data.
    let ok = unsafe { SetWindowSubclass(HWND(hwnd_raw as *mut core::ffi::c_void), Some(proc), 0x4B4F_414C, 0) };
    if !ok.as_bool() {
        debug::log(format!("lone-Alt guard: SetWindowSubclass failed for hwnd {hwnd_raw:#x}"));
    }
}

/// Argument a relaunched copy receives, carrying the PID of the copy that launched it.
#[cfg(windows)]
const RELAUNCH_ARG: &str = "--relaunch-after=";

/// Restarts Kotodama. On Windows it does not use `app.restart()`: that starts the new copy BEFORE the
/// old one has exited, so the new copy finds the single-instance lock still held, hands over to the
/// dying copy and quits, and no Kotodama is left open. Here the new copy receives the old PID and
/// waits for it to end before taking the lock (`wait_for_relaunching_instance`).
/// `--silent` is dropped: a restart asked for by the user must bring the window back, or it looks as
/// if nothing happened. The child inherits this process's token, so a copy running as administrator
/// restarts as administrator.
fn relaunch(app: &AppHandle) {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else {
            debug::log("relaunch: current_exe failed");
            return;
        };
        let mut args: Vec<std::ffi::OsString> = std::env::args_os()
            .skip(1)
            .filter(|a| {
                let s = a.to_string_lossy();
                s != "--silent" && !s.starts_with(RELAUNCH_ARG)
            })
            .collect();
        args.push(format!("{RELAUNCH_ARG}{}", std::process::id()).into());
        match std::process::Command::new(exe).args(&args).spawn() {
            Ok(_) => app.exit(0),
            // The new copy did not start: keep this one open, a failed restart must not leave nothing.
            Err(e) => debug::log(format!("relaunch: spawn failed: {e}")),
        }
    }
    #[cfg(not(windows))]
    app.restart();
}

/// A copy started by `relaunch` waits for the copy that launched it to end (at most 10 s), so the
/// single-instance lock is free when this copy asks for it.
#[cfg(windows)]
fn wait_for_relaunching_instance() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    let Some(pid) = std::env::args().find_map(|a| a.strip_prefix(RELAUNCH_ARG).and_then(|p| p.parse::<u32>().ok()))
    else {
        return;
    };
    unsafe {
        // Already gone: OpenProcess fails and there is nothing to wait for.
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return };
        let _ = WaitForSingleObject(process, 10_000);
        let _ = CloseHandle(process);
    }
}

/// Hides the toast (✕ button / frontend-side auto-hide).
#[tauri::command]
fn hide_toast(app: AppHandle) {
    // Closing the toast by hand abandons a pending result: no orphan left without its buttons.
    *app.state::<AppState>().pending_paste.lock().unwrap() = None;
    toast::hide(&app);
}

/// Writes text to the clipboard, recording the ignore-self marker.
#[tauri::command]
fn app_write_clipboard(app: AppHandle, text: String) -> Result<(), String> {
    *app.state::<AppState>().last_self_copy.lock().unwrap() = Some(text.clone());
    app.state::<Clipboard>().write_text(text)
}

/// Brings the window to the front on the CURRENT virtual desktop, in the foreground.
/// - Windows: we replicate the exact "close with the X, then reopen" flow the user confirmed lands
///   on the CURRENT desktop. `hide_to_tray` fully hides the window (SW_HIDE + skip taskbar); then,
///   after a short DELAY, we re-show it (SW_SHOW) on the current desktop. A *synchronous* hide->show
///   does NOT relocate: Windows/DWM needs a moment after the hide to unassign the window from its old
///   virtual desktop before the re-show can land it on the one we're summoning from. Version-
///   independent (works on Win10 and every Win11 build), unlike the virtual-desktop COM APIs.
/// - macOS/Linux: `set_visible_on_all_workspaces(true)` is left ON so the window follows the active space.
fn bring_to_front(w: &tauri::Window) {
    let _ = w.set_skip_taskbar(false);
    // An inline transform running right now may have this window PARKED off-screen, with a pending
    // restore that ends in SW_HIDE. That restore assumes the window is still hidden, as it was when
    // the transform started -- so if the user asks for the window in the meantime, the transform
    // finishes and hides the window they just opened. Reported as "the window disappears when I
    // maximize"; the maximize was only where the user happened to be looking. An explicit show wins:
    // take the saved position (so the restore finds nothing to do) and put the window back on it.
    {
        let saved = w
            .app_handle()
            .state::<AppState>()
            .inline_saved_pos
            .lock()
            .unwrap()
            .take();
        #[cfg(windows)]
        if let Some((x, y)) = saved {
            if let Ok(h) = w.hwnd() {
                win_move_to(h.0 as isize, x, y);
            }
        }
        #[cfg(not(windows))]
        let _ = saved;
    }
    #[cfg(not(windows))]
    {
        let _ = w.set_visible_on_all_workspaces(true);
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
    #[cfg(windows)]
    {
        hide_to_tray(w); // exactly the X close-to-tray (set_skip_taskbar(true) + SW_HIDE)
        // Reopen after a real gap so the OS unassigns the old desktop; the delayed SW_SHOW then lands
        // the window on the CURRENT desktop. Same deferred main-thread pattern as browser.rs's fallback.
        let app = w.app_handle().clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            let app2 = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(win) = app2.get_window("main") {
                    let _ = win.set_skip_taskbar(false);
                    if let Ok(h) = win.hwnd() {
                        // Hidden outside every monitor (layout changed while in the tray): bring it back first.
                        display_watch::ensure_reachable(&win);
                        win_show(h.0 as isize, true); // SW_SHOW -> current desktop
                        win_sync_visible(&win, true, "bring_to_front");
                        // set_focus only acts when tao's flag says visible, and Windows may still deny
                        // the foreground to a tray click: verify and retry with the standard sequence.
                        win_ensure_foreground(&win, h.0 as isize);
                    }
                    let _ = win.set_focus();
                }
            });
        });
    }
}

/// Windows only. INVARIANT: tao keeps its own VISIBLE flag for the window and it must mirror the real
/// window: every raw `ShowWindow` show/hide (`win_show`) realigns it through here. tao only syncs
/// MAXIMIZED and MINIMIZED from window messages, never VISIBLE; with a stale `false`, any later
/// `set_maximized` / `toggle_maximize` / `set_always_on_top` runs `apply_diff`, which skips SW_MAXIMIZE
/// and then does SW_HIDE (the window vanishes at "Maximize"), and `set_focus` does nothing.
/// Order matters: call AFTER the raw ShowWindow. `show()` then finds the window already visible (an
/// extra SW_SHOW, harmless, and it re-applies SW_MAXIMIZE if the flag says maximized); `hide()` repeats
/// an SW_HIDE. The off-screen parking of the inline transform (win_park_offscreen / win_unpark_hide /
/// inline_restore_window) deliberately stays raw and does NOT go through here: it must not touch the
/// state the user sees, and a parked window is flagged hidden, which is what it is for the user.
#[cfg(windows)]
fn win_sync_visible(w: &tauri::Window, visible: bool, tag: &str) {
    let _ = if visible { w.show() } else { w.hide() };
    if debug::enabled() {
        // tao exposes no getter for its flag (is_visible() asks IsWindowVisible), so log the real
        // state after the sync: it must equal `visible`, and a later Maximize must not hide it.
        let real = w
            .hwnd()
            .map(|h| unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(windows::Win32::Foundation::HWND(
                    h.0 as *mut core::ffi::c_void,
                ))
                .as_bool()
            })
            .unwrap_or(false);
        debug::log(format!(
            "WIN sync_visible[{tag}]: wanted={visible} IsWindowVisible={real} tauri_is_visible={:?} maximized={:?}",
            w.is_visible(),
            w.is_maximized()
        ));
    }
}

/// Windows only: after a tray click, make sure the main window really got the foreground. If not,
/// retry with the standard sequence: attach our input queue to the thread owning the current
/// foreground window, SetForegroundWindow + BringWindowToTop, and always detach.
#[cfg(windows)]
fn win_ensure_foreground(w: &tauri::Window, hwnd_raw: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    };
    let _ = w.set_focus();
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let fg = GetForegroundWindow();
        if fg == hwnd {
            return;
        }
        let fg_thread = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let ok = SetForegroundWindow(hwnd).as_bool();
        let top = BringWindowToTop(hwnd).is_ok();
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false); // always detach
        }
        if debug::enabled() {
            let now = GetForegroundWindow();
            debug::log(format!(
                "WIN ensure_foreground: previous_fg={:?} (thread {fg_thread}) attached={attached} SetForegroundWindow={ok} BringWindowToTop={top} now_fg_is_us={}",
                fg.0,
                now == hwnd
            ));
        }
    }
}

/// Windows only: hide (SW_HIDE) is what sends the window to the tray so that the next SW_SHOW puts it
/// on the CURRENT virtual desktop. Raw ShowWindow on the top-level HWND (Tauri's `hide()` does not hide
/// a multi-webview window; a minimized window stays tied to its desktop). Best-effort.
#[cfg(windows)]
fn win_show(hwnd_raw: isize, show: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
    };
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        if !show {
            let _ = ShowWindow(hwnd, SW_HIDE);
            return;
        }
        // A MINIMIZED window needs SW_RESTORE, not SW_SHOW: SW_SHOW displays the window in its
        // current state, and for a minimized one that state IS minimized -- so it stays down and
        // the user sees nothing happen. Measured on the whole window matrix: after "minimize",
        // every reopen from the tray came back `minimized=true`, three times out of three,
        // whatever "always on top" was set to (which is why that switch was a red herring: the
        // trigger is the minimize, not the switch).
        // SW_RESTORE only where it is needed: applied to a MAXIMIZED window it would un-maximize
        // it, and reopening a maximized window must give it back maximized.
        let cmd = if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW };
        let _ = ShowWindow(hwnd, cmd);
    }
}

/// Inline transform: WebView2 won't load a webview added to a hidden (SW_HIDE) window.
/// So we show the host window FAR OFF-SCREEN and NOT ACTIVATED (focus stays on the app
/// the user is typing in) just long enough to run the hidden provider call, then hide it
/// back. Returns the original (x,y) so we can restore it (the tray-reopen relies on it).
#[cfg(windows)]
fn win_park_offscreen(hwnd_raw: isize) -> (i32, i32) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        // move to (32000,32000): beyond any monitor, shown without stealing focus
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 32000, 32000, 0, 0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        (r.left, r.top)
    }
}

/// Is the window still where `win_park_offscreen` put it (far beyond any monitor)?
#[cfg(windows)]
fn win_is_parked(hwnd_raw: isize) -> bool {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    unsafe {
        let mut r = RECT::default();
        let ok = GetWindowRect(HWND(hwnd_raw as *mut core::ffi::c_void), &mut r).is_ok();
        // when the position cannot be read the old behaviour (hide) is kept
        !ok || r.left >= 30000
    }
}

/// If the window's restored ("normal") rectangle is still the parked one, moves it to (x,y) keeping its size and its
/// current show state (maximized stays maximized).
#[cfg(windows)]
fn win_fix_normal_pos(hwnd_raw: isize, x: i32, y: i32) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, SetWindowPlacement, WINDOWPLACEMENT};
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if GetWindowPlacement(hwnd, &mut p).is_err() || p.rcNormalPosition.left < 30000 {
            return;
        }
        let (w, h) = (p.rcNormalPosition.right - p.rcNormalPosition.left, p.rcNormalPosition.bottom - p.rcNormalPosition.top);
        p.rcNormalPosition.left = x;
        p.rcNormalPosition.top = y;
        p.rcNormalPosition.right = x + w;
        p.rcNormalPosition.bottom = y + h;
        let _ = SetWindowPlacement(hwnd, &p);
    }
}

/// Move the window back to (x,y) WITHOUT hiding it, changing its size or stealing focus. Used when
/// the user asks for the window while an inline transform has it parked off-screen.
#[cfg(windows)]
fn win_move_to(hwnd_raw: isize, x: i32, y: i32) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    };
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), x, y, 0, 0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
    }
}

/// Hide the off-screen host window again and restore its real position (while hidden), so a
/// later tray-reopen shows it where it was.
#[cfg(windows)]
fn win_unpark_hide(hwnd_raw: isize, x: i32, y: i32) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindow, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    };
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), x, y, 0, 0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
    }
}

/// macOS: move the window FAR off-screen and order it front WITHOUT activating. WKWebView throttles
/// (pauses timers / streaming) when its window is miniaturized or occluded, so the provider answer
/// never appears while the window is hidden. Kept off-screen it stays invisible and never steals
/// focus (the paste still lands in the user's app), but the webview runs at full speed. Main-thread
/// only (AppKit). Returns the old origin.
#[cfg(target_os = "macos")]
unsafe fn mac_park(ns_window: *mut core::ffi::c_void) -> (f64, f64) {
    use objc2_app_kit::NSWindow;
    use objc2_foundation::NSPoint;
    let win: &NSWindow = &*(ns_window as *const NSWindow);
    let f = win.frame();
    let orig = (f.origin.x, f.origin.y);
    if win.isMiniaturized() {
        win.deminiaturize(None);
    }
    win.setFrameOrigin(NSPoint { x: -30000.0, y: -30000.0 });
    win.orderFrontRegardless();
    orig
}

/// macOS: stop a WKWebView from throttling/pausing when its window is occluded or off-screen.
/// The provider webviews are parked off-screen and the host window is often minimized during the
/// inline transform, so WebKit's occlusion detection would freeze their JS timers AND the streaming
/// render of the provider's answer (it never reaches `done`). `_setWindowOcclusionDetectionEnabled:`
/// is a long-standing private WKWebView selector; best-effort (ignored if it ever goes away).
#[cfg(target_os = "macos")]
pub(crate) fn mac_disable_occlusion<R: tauri::Runtime>(webview: &tauri::Webview<R>) {
    let _ = webview.with_webview(|pw| unsafe {
        use objc2::msg_send;
        let wk: *mut objc2::runtime::AnyObject = pw.inner().cast();
        if !wk.is_null() {
            let _: () = msg_send![wk, _setWindowOcclusionDetectionEnabled: false];
        }
    });
}

/// macOS: restore the window origin and hide it again (order out).
#[cfg(target_os = "macos")]
unsafe fn mac_unpark(ns_window: *mut core::ffi::c_void, x: f64, y: f64) {
    use objc2_app_kit::NSWindow;
    use objc2_foundation::NSPoint;
    let win: &NSWindow = &*(ns_window as *const NSWindow);
    win.setFrameOrigin(NSPoint { x, y });
    win.orderOut(None);
}

/// If the main window was hidden, park it off-screen so the inline provider webview loads,
/// remembering the position to restore on `inline_restore_window`.
fn inline_park_window(app: &AppHandle) {
    #[cfg(windows)]
    if let Some(main) = app.get_window("main") {
        let visible = main.is_visible().unwrap_or(true);
        debug::log(format!("inline_park_window: main visible={visible}"));
        if !visible {
            if let Ok(h) = main.hwnd() {
                let pos = win_park_offscreen(h.0 as isize);
                *app.state::<AppState>().inline_saved_pos.lock().unwrap() = Some(pos);
            }
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(main) = app.get_window("main") {
        let visible = main.is_visible().unwrap_or(true);
        let minimized = main.is_minimized().unwrap_or(false);
        debug::log(format!("inline_park_window(mac): visible={visible} minimized={minimized}"));
        if !visible || minimized {
            // AppKit must run on the main thread; block briefly so the webview is un-throttled
            // BEFORE we dispatch the provider request.
            let app2 = app.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = app.run_on_main_thread(move || {
                if let Some(w) = app2.get_window("main") {
                    if let Ok(ptr) = w.ns_window() {
                        let (x, y) = unsafe { mac_park(ptr) };
                        *app2.state::<AppState>().inline_saved_pos.lock().unwrap() =
                            Some((x as i32, y as i32));
                    }
                }
                let _ = tx.send(());
            });
            let _ = rx.recv_timeout(std::time::Duration::from_millis(600));
        }
    }
}

/// Applies the always-on-top flag unless the window is parked off screen for an inline transform
/// (or one is in progress): tao may turn that into SW_HIDE and close the window under the transform.
/// The stored setting is re-applied by `inline_restore_window`.
fn set_always_on_top_safe(app: &AppHandle, want: bool) {
    let Some(main) = app.get_window("main") else { return };
    #[cfg(windows)]
    {
        let transforming = app.state::<AppState>().inline_saved_pos.lock().unwrap().is_some();
        let parked = main.hwnd().map(|h| win_is_parked(h.0 as isize)).unwrap_or(false);
        if transforming || parked {
            debug::log("always-on-top change deferred: main window parked for an inline transform");
            return;
        }
    }
    let _ = main.set_always_on_top(want);
}

/// Undo `inline_park_window` (hide + restore position). No-op if the window was visible.
fn inline_restore_window(app: &AppHandle) {
    #[cfg(windows)]
    {
        let pos = app.state::<AppState>().inline_saved_pos.lock().unwrap().take();
        if let (Some((x, y)), Some(main)) = (pos, app.get_window("main")) {
            if let Ok(h) = main.hwnd() {
                // The parked window is "visible" to Windows, so Alt+Tab or the desktop view can bring it forward
                // while the transform runs; the user then maximizes it. Hiding it now would close, under their
                // hands, a window they are using (and put it back at its old place). Only a window still sitting
                // off-screen is hidden.
                if win_is_parked(h.0 as isize) {
                    win_unpark_hide(h.0 as isize, x, y);
                } else {
                    debug::log("inline_restore_window: the window was brought back by the user, left as it is");
                    // Maximized or minimized while parked, its "normal" rectangle is still the far one: un-maximizing
                    // later would throw it off-screen. Put that rectangle back where the window was.
                    win_fix_normal_pos(h.0 as isize, x, y);
                }
            }
            // A change requested while parked was deferred: apply the stored value now.
            let want = app.state::<AppState>().settings.lock().unwrap().always_on_top;
            set_always_on_top_safe(app, want);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let pos = app.state::<AppState>().inline_saved_pos.lock().unwrap().take();
        if let Some((x, y)) = pos {
            let app2 = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(w) = app2.get_window("main") {
                    if let Ok(ptr) = w.ns_window() {
                        unsafe { mac_unpark(ptr, x as f64, y as f64) };
                    }
                }
            });
        }
    }
}

/// One-line snapshot of what the window ACTUALLY is right now. `is_visible()` alone is not enough:
/// a window can be visible and still invisible to the user because it sits off-screen (the inline
/// transform parks it at 32000,32000) or behind everything. Position and size are what tell those
/// apart, so they are part of the line.
fn win_state_line(w: &tauri::Window) -> String {
    let pos = w.outer_position().ok().map(|p| (p.x, p.y));
    let size = w.outer_size().ok().map(|s| (s.width, s.height));
    format!(
        "visible={:?} minimized={:?} maximized={:?} focused={:?} pos={:?} size={:?}",
        w.is_visible().unwrap_or(false),
        w.is_minimized().unwrap_or(false),
        w.is_maximized().unwrap_or(false),
        w.is_focused().unwrap_or(false),
        pos,
        size
    )
}

/// Hide the window to the tray. Windows: SW_HIDE (so the next SW_SHOW lands on the CURRENT desktop);
/// macOS/Linux: minimize. Both skip the taskbar. (Tauri `hide()` can't hide a multi-webview window.)
fn hide_to_tray(w: &tauri::Window) {
    let _ = w.set_skip_taskbar(true);
    #[cfg(windows)]
    if let Ok(h) = w.hwnd() {
        win_show(h.0 as isize, false); // SW_HIDE (not minimize: keeps it off any desktop)
        win_sync_visible(w, false, "hide_to_tray");
    }
    #[cfg(not(windows))]
    let _ = w.minimize();
}

/// Open from the tray: brings the builder to the front and inserts the copied
/// text into it, WITHOUT opening the provider (unlike toast/shortcut, which
/// process and open immediately). If the clipboard is empty, it only shows the
/// window without clearing any in-progress description.
fn open_from_tray(app: &AppHandle) {
    let text = app.state::<Clipboard>().read_text().unwrap_or_default();
    if let Some(main) = app.get_window("main") {
        browser::park_provider(&main);
        bring_to_front(&main);
        let _ = main.emit("app://provider-closed", ()); // back to the builder
        if !text.trim().is_empty() {
            let _ = main.emit("app://fill-clipboard", text); // fill the description (no auto-open)
        }
    }
}

/// Shows the main window and focuses it.
#[tauri::command]
fn show_main(app: AppHandle) {
    // get_window (not get_webview_window): with the provider child-webview the
    // "main" window has 2 webviews and get_webview_window("main") returns None.
    if let Some(w) = app.get_window("main") {
        bring_to_front(&w);
    }
}

/// Hides the main window to the tray (✕ of the in-app custom titlebar).
/// Hides the provider's child-webview FIRST: with multi-webview `window.hide()`
/// alone does not hide it and the window would stay visible.
#[tauri::command]
fn hide_main(app: AppHandle) {
    // get_window: with the provider child-webview, get_webview_window("main") = None.
    if let Some(w) = app.get_window("main") {
        // Park the provider out of view (set_position, non-blocking) so its
        // "presence" doesn't block the minimize and on reopen it doesn't cover the builder.
        browser::park_provider(&w);
        let _ = w.emit("app://provider-closed", ()); // bring the UI back to the builder
        hide_to_tray(&w);
    }
}

/// Returns the current settings.
#[tauri::command]
fn get_settings(app: AppHandle) -> Settings {
    app.state::<AppState>().settings.lock().unwrap().clone()
}

/// Operating-system language (e.g. "it-IT" → the frontend maps it to the supported code).
/// Reliable OS-language source for the UI (the webview's navigator.language can vary).
#[tauri::command]
fn get_system_locale() -> String {
    sys_locale::get_locale().unwrap_or_else(|| "en".into())
}

/// Open a URL in the system default browser (used by the About links in Settings).
#[tauri::command]
fn open_url(app: AppHandle, url: String) {
    use tauri_plugin_opener::OpenerExt;
    let _ = app.opener().open_url(url, None::<&str>);
}

/// Opens a downloaded file with the OS default app (Download manager: click the name).
#[tauri::command]
fn open_download_path(app: AppHandle, path: String) {
    use tauri_plugin_opener::OpenerExt;
    let _ = app.opener().open_path(path, None::<&str>);
}

/// Reveals a downloaded file in the system file manager (Download manager: folder icon).
/// Falls back to opening the parent directory if reveal is unavailable.
#[tauri::command]
fn reveal_download_path(app: AppHandle, path: String) {
    use tauri_plugin_opener::OpenerExt;
    if app.opener().reveal_item_in_dir(&path).is_err() {
        if let Some(parent) = std::path::Path::new(&path).parent() {
            let _ = app
                .opener()
                .open_path(parent.to_string_lossy().to_string(), None::<&str>);
        }
    }
}

/// Saves and applies new settings (hotkey, autostart, monitor, language…).
#[tauri::command]
fn set_settings(app: AppHandle, settings: Settings) -> Result<Settings, String> {
    apply_autostart(&app, settings.autostart);
    gesture::set_enabled(settings.gesture_menu);
    set_always_on_top_safe(&app, settings.always_on_top);

    // Register the whole shortcut set (main hotkey with fallback + per-recipe ones);
    // the effective state (fallback applied, conflicting entries dropped) is what
    // gets stored and returned, so disk and UI stay faithful.
    let mut final_settings = settings;
    // The form refuses an invalid custom User-Agent already; one that slips through keeps the previous
    // value rather than reaching a webview.
    final_settings.custom_user_agent = final_settings.custom_user_agent.trim().to_string();
    if !settings::custom_user_agent_ok(&final_settings.custom_user_agent) {
        final_settings.custom_user_agent = app.state::<AppState>().settings.lock().unwrap().custom_user_agent.clone();
    }
    register_hotkeys(&app, &mut final_settings);
    // The consent to the Terms is changed only by the terms_* commands: a copy of the settings in the interface
    // that is older than the last consent (or withdrawal) must not undo it.
    {
        let state = app.state::<AppState>();
        let cur = state.settings.lock().unwrap();
        final_settings.terms_version = cur.terms_version.clone();
        final_settings.terms_accepted_at = cur.terms_accepted_at.clone();
        final_settings.terms_hash = cur.terms_hash.clone();
        final_settings.terms_lang = cur.terms_lang.clone();
        final_settings.terms_providers = cur.terms_providers.clone();
        final_settings.terms_updated_at = cur.terms_updated_at.clone();
        final_settings.terms_seen = cur.terms_seen.clone();
        final_settings.terms_bulk = cur.terms_bulk;
        // Same for the Qwen simulated-input answer: it changes only through its dedicated commands.
        final_settings.qwen_trusted_input = cur.qwen_trusted_input;
        final_settings.qwen_trusted_input_decided = cur.qwen_trusted_input_decided;
    }

    // In-memory state = source of truth; a SINGLE save to disk, in the
    // background, so the UI thread doesn't block on I/O.
    *app.state::<AppState>().settings.lock().unwrap() = final_settings.clone();
    save_settings_bg(&app, final_settings.clone());
    // Return the EFFECTIVE one (with any hotkey fallback) so the frontend shows
    // what is actually registered → no discrepancy with the toast.
    Ok(final_settings)
}

/// Saves ONLY the UI state (provider/recipe/length/tone) without re-registering
/// the hotkey or touching autostart: called often (tile click, recipe change…),
/// it must be lightweight. The in-memory state remains the source of truth.
#[tauri::command]
fn save_ui_state(app: AppHandle, provider: String, recipe: String, length: u32, tone: u32, resp_fmt: u32) {
    let snapshot = {
        let state = app.state::<AppState>();
        let mut g = state.settings.lock().unwrap();
        g.default_provider = provider;
        g.recipe = recipe;
        g.length = length;
        g.tone = tone;
        g.resp_fmt = resp_fmt;
        g.clone()
    };
    save_settings_bg(&app, snapshot);
}

/// Adds (`known:true`) or removes (`known:false`) a provider from `known_providers` -- the
/// frontend uses this set to pre-select AND show-by-default only providers with an active login
/// for "chiedi a tutti" (instead of all of them regardless of login state). A no-op (no save, no
/// event) if the value doesn't actually change, so a normal successful chat doesn't hit disk on
/// every turn. On a real change, also emits `app://provider-known-changed` so the frontend can
/// update the chip's visibility immediately instead of waiting for the next app restart.
pub(crate) fn set_provider_known(app: &AppHandle, key: &str, known: bool) {
    let snapshot = {
        let state = app.state::<AppState>();
        let mut g = state.settings.lock().unwrap();
        let changed = if known {
            g.known_providers.insert(key.to_string())
        } else {
            g.known_providers.remove(key)
        };
        if !changed {
            return;
        }
        g.clone()
    };
    save_settings_bg(app, snapshot);
    let _ = app.emit("app://provider-known-changed", serde_json::json!({ "key": key, "known": known }));
}

/// Records the user's answer about Qwen's simulated send (`Settings.qwen_trusted_input`): the answer
/// itself and the fact that it was given, so the question is not asked again. The frontend mirrors the
/// two fields in its own copy, so a later save of the settings form keeps them.
pub(crate) fn set_qwen_trusted_input(app: &AppHandle, on: bool) {
    let snapshot = {
        let state = app.state::<AppState>();
        let mut g = state.settings.lock().unwrap();
        g.qwen_trusted_input = on;
        g.qwen_trusted_input_decided = true;
        g.clone()
    };
    save_settings_bg(app, snapshot);
}

/// Marks a provider as "known" (a Kotodama broadcast to it succeeded at least once, i.e. the user
/// has an active login there). The inverse (a provider found logged-out) is `set_provider_known`
/// called directly with `known:false` from `kotodama.rs` (login-wall signals).
#[tauri::command]
fn mark_provider_known(app: AppHandle, key: String) {
    set_provider_known(&app, &key, true);
}

/// Localizes the tray labels (Open / Copy the last answer / Start-on-login / Always-on-top / Restart / Quit) in the
/// app language.
/// Called by the frontend at startup and on every language change.
#[tauri::command]
fn set_tray_labels(
    app: AppHandle,
    open: String,
    autostart: String,
    always_on_top: String,
    restart: String,
    quit: String,
    copy_last: Option<String>,
) {
    if let (Some(t), Some(i)) = (copy_last, app.state::<AppState>().copy_last_item.lock().unwrap().as_ref()) {
        let _ = i.set_text(t);
    }
    if let Some(i) = app.state::<AppState>().open_item.lock().unwrap().as_ref() {
        let _ = i.set_text(open);
    }
    if let Some(i) = app.state::<AppState>().autostart_item.lock().unwrap().as_ref() {
        let _ = i.set_text(autostart);
    }
    if let Some(i) = app.state::<AppState>().always_on_top_item.lock().unwrap().as_ref() {
        let _ = i.set_text(always_on_top);
    }
    if let Some(i) = app.state::<AppState>().restart_item.lock().unwrap().as_ref() {
        let _ = i.set_text(restart);
    }
    if let Some(i) = app.state::<AppState>().quit_item.lock().unwrap().as_ref() {
        let _ = i.set_text(quit);
    }
}

/// The last answer that arrived (chat or shortcut), for the tray's "Copy the last answer".
#[tauri::command]
fn set_last_answer(app: AppHandle, text: String) {
    let st = app.state::<AppState>();
    *st.last_answer.lock().unwrap() = Some(text);
    let item = st.copy_last_item.lock().unwrap().clone();
    if let Some(i) = item {
        let _ = i.set_enabled(true);
    }
}

/// Returns the custom recipes.
#[tauri::command]
fn get_recipes(app: AppHandle) -> Vec<settings::Recipe> {
    settings::load_recipes(&app)
}

/// Saves the custom recipes.
#[tauri::command]
fn save_recipes(app: AppHandle, recipes: Vec<settings::Recipe>) -> Result<(), String> {
    settings::save_recipes(&app, &recipes)
}

/// Returns the saved Kotodama meta-chat sessions (opaque JSON, owned by the frontend).
#[tauri::command]
fn get_kotodama_sessions(app: AppHandle) -> serde_json::Value {
    settings::load_kt_sessions(&app)
}

/// Saves the Kotodama meta-chat sessions.
#[tauri::command]
fn save_kotodama_sessions(app: AppHandle, sessions: serde_json::Value) -> Result<(), String> {
    let r = settings::save_kt_sessions(&app, &sessions);
    if let Err(e) = &r {
        debug::log(format!("SESSIONS save failed: {e}"));
    }
    r
}

/// Returns every recipe's constraints (built once from the old model on the first start, see settings.rs).
#[tauri::command]
fn get_recipe_constraints(app: AppHandle) -> Result<settings::RecipeConstraints, String> {
    let s = app.state::<AppState>().settings.lock().unwrap().clone();
    settings::load_recipe_constraints(&app, &s)
}

/// Saves every recipe's constraints.
#[tauri::command]
fn save_recipe_constraints(app: AppHandle, store: settings::RecipeConstraints) -> Result<(), String> {
    settings::save_recipe_constraints(&app, &store)
}

// ============================ HELPER ============================

/// Persists the settings off the UI thread; the in-memory state remains the
/// source of truth, so any write error does not block the app.
pub(crate) fn save_settings_bg(app: &AppHandle, settings: Settings) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = settings::save(&app, &settings) {
            eprintln!("[settings] background save failed: {e}");
        }
    });
}

fn apply_autostart(app: &AppHandle, enabled: bool) {
    use tauri_plugin_autostart::ManagerExt;
    let mgr = app.autolaunch();
    let now = mgr.is_enabled().unwrap_or(false);
    // A development build never touches the OS login item: it would register ITS OWN exe (target\debug), which at
    // the next login starts without the dev server and shows "page not reachable" (seen 17/10/2026), and as the
    // app is single-instance it also keeps the real `npm run dev` from starting.
    if enabled != now && !cfg!(debug_assertions) {
        let _ = if enabled { mgr.enable() } else { mgr.disable() };
    } else if enabled != now {
        debug::log("autostart: debug build, the OS login item is left alone");
    }
    if let Some(item) = app.state::<AppState>().autostart_item.lock().unwrap().as_ref() {
        let _ = item.set_checked(enabled);
    }
}

/// Fallback combinations supported on Windows (the `global-hotkey` backend
/// does not map `IntlBackslash` on Windows → "Unknown VKCode"). On Linux X11
/// the requested hotkey (e.g. Ctrl+<) works and these are not used.
const HOTKEY_FALLBACKS: &[&str] = &["Control+Backslash", "Control+Backquote", "Control+Shift+Space"];

/// Simulated Ctrl+C / Ctrl+V for the INLINE transform. Before injecting the combo we
/// RELEASE the physical modifiers still held from the user's hotkey (Alt/Shift/Win),
/// or the target app would see e.g. Ctrl+Alt+C instead of Ctrl+C.
#[cfg(windows)]
fn send_combo(vk_letter: u16) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_SHIFT,
    };
    fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }
    let vk = VIRTUAL_KEY(vk_letter);
    let inputs = [
        // release any held modifiers from the user's shortcut
        key(VK_MENU, true),
        key(VK_SHIFT, true),
        key(VK_LWIN, true),
        // Ctrl+<letter>
        key(VK_CONTROL, false),
        key(vk, false),
        key(vk, true),
        key(VK_CONTROL, true),
    ];
    unsafe {
        let sent = SendInput(&inputs, std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::INPUT>() as i32);
        if sent != inputs.len() as u32 {
            // SendInput returns the number of events it actually queued; less than we asked for
            // means the OS refused/blocked some of them (e.g. UIPI, a secure/locked desktop, or the
            // input desktop not being ours yet right after a resume) — GetLastError says why.
            let err = windows::Win32::Foundation::GetLastError();
            debug::log(format!("send_combo: SendInput only queued {sent}/{} events, GetLastError={:?}", inputs.len(), err));
        }
    }
}
/// macOS: synthesize Cmd+C / Cmd+V via CGEvent. macOS uses the COMMAND modifier (not Control) for
/// copy/paste. Requires the app to hold Accessibility permission (see `ax_is_trusted`), else the
/// posted events are silently dropped by the OS. We also release any stray Control/Option/Shift
/// still held from the user's hotkey so the target app sees a clean Cmd+<letter>.
#[cfg(target_os = "macos")]
fn send_combo(vk_letter: u16) {
    use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation, CGKeyCode};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    // Windows VK -> macOS virtual keycode (kVK_ANSI_C = 8, kVK_ANSI_V = 9, kVK_Command = 0x37).
    let keycode: CGKeyCode = match vk_letter {
        VK_C => 8,
        VK_V => 9,
        _ => return,
    };
    const K_CMD: CGKeyCode = 0x37;
    let src = match CGEventSource::new(CGEventSourceStateID::CombinedSessionState) {
        Ok(s) => s,
        Err(_) => return,
    };
    let post = |kc: CGKeyCode, down: bool, cmd: bool| {
        if let Ok(ev) = CGEvent::new_keyboard_event(src.clone(), kc, down) {
            if cmd {
                ev.set_flags(CGEventFlags::CGEventFlagCommand);
            }
            ev.post(CGEventTapLocation::HID);
        }
    };
    // 1) release the hotkey's own modifiers (control=0x3B, option=0x3A, shift=0x38) still held, so
    //    the app doesn't see e.g. Ctrl+Opt+Cmd+C instead of a clean Cmd+C. Command is deliberately
    //    NOT released: the macOS shortcuts are Ctrl+Cmd based, so a still-held Command is the very
    //    modifier this combo needs, and pressing it again below is harmless.
    post(0x3B, false, false);
    post(0x3A, false, false);
    post(0x38, false, false);
    // 2) an EXPLICIT Command key press around the letter (real modifier events, not just the flag)
    //    — more robust than the flag alone across apps.
    post(K_CMD, true, true);
    post(keycode, true, true);
    post(keycode, false, true);
    post(K_CMD, false, false);
}
#[cfg(all(not(windows), not(target_os = "macos")))]
fn send_combo(_vk_letter: u16) {}

/// macOS Accessibility trust check. With `prompt=true` the system shows the "allow Accessibility"
/// dialog and adds the app to the list the FIRST time; once granted it just returns true. Synthetic
/// key events (send_combo) do nothing until this is granted — that was a hidden cause of the inline
/// transform failing on macOS.
#[cfg(target_os = "macos")]
fn ax_is_trusted(prompt: bool) -> bool {
    use core_foundation::base::TCFType;
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::string::{CFString, CFStringRef};
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
        static kAXTrustedCheckOptionPrompt: CFStringRef;
    }
    unsafe {
        let key = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
        let val = CFBoolean::from(prompt);
        let dict = CFDictionary::from_CFType_pairs(&[(key.as_CFType(), val.as_CFType())]);
        AXIsProcessTrustedWithOptions(dict.as_concrete_TypeRef())
    }
}

const VK_C: u16 = 0x43;
const VK_V: u16 = 0x56;

/// Per-recipe hotkey -> INLINE transform: copy the selection from the focused app,
/// show the "processing" toast, and hand text+recipe to the frontend (hidden webview
/// gateway). The answer comes back via `inline_finish`/`inline_fail`, which paste it
/// where the user was typing. Nothing is brought to the foreground.
/// Debug harness only: the JavaScript that calls one of the `__ktAuto*` hooks as soon as it EXISTS.
///
/// The probes fire on a timer, but a cold dev start can leave the interface still loading well past it, and
/// `window.__ktAutoChat && __ktAutoChat(...)` then does nothing at all and says nothing: the log shows the send
/// going out and not one line follows it. Letting the page wait for its own hook costs nothing and removes a
/// class of runs that look like a product bug and are not one.
fn auto_call(hook: &str, args: &str) -> String {
    format!(
        "(function w(n){{ if (window.{hook}) {{ {hook}({args}); }}          else if (n > 0) {{ setTimeout(function(){{ w(n - 1); }}, 500); }}          else {{ console.error('{hook}: never appeared'); }} }})(120)"
    )
}

/// The inline transform when the text is ALREADY known (macOS Services: the system hands over the selection,
/// there is nothing to copy). Same pipeline from here on: park the window, hand text and recipe to the frontend,
/// and the answer comes back through inline_finish, which pastes it where the user was.
#[cfg(target_os = "macos")]
pub fn inline_transform_text(app: AppHandle, text: String) {
    let state = app.state::<AppState>();
    if state.inline_busy.swap(true, Ordering::SeqCst) {
        return;
    }
    let recipe = state.settings.lock().unwrap().recipe.clone();
    let notify = state.settings.lock().unwrap().recipe_notify.get(&recipe).copied().unwrap_or(true);
    state.inline_notify.store(notify, Ordering::SeqCst);
    state.inline_suppress_toast.store(true, Ordering::SeqCst);
    // The answer is pasted back with a synthetic Cmd+V, which macOS drops silently without Accessibility
    // permission. Checked HERE too (the shortcut path does the same): otherwise the transform runs, the answer
    // reaches the clipboard, and nothing appears where the user was writing, with no explanation.
    if !ax_is_trusted(true) {
        debug::log("services: macOS Accessibility not granted");
        if state.inline_notify.load(Ordering::SeqCst) { toast::show_state(&app, "error", "accessibility"); }
        state.inline_busy.store(false, Ordering::SeqCst);
        state.inline_suppress_toast.store(false, Ordering::SeqCst);
        return;
    }
    debug::log(format!("services: transform recipe={recipe} len={}", text.len()));
    inline_park_window(&app);
    match app.get_window("main") {
        Some(main) => {
            let _ = main.emit("app://inline-transform", serde_json::json!({ "text": text, "recipe": recipe }));
        }
        None => {
            debug::log("services: main window not found, aborting");
            let st = app.state::<AppState>();
            if st.inline_notify.load(Ordering::SeqCst) { toast::show_state(&app, "error", "sendfail"); }
            inline_restore_window(&app);
            st.inline_busy.store(false, Ordering::SeqCst);
            st.inline_suppress_toast.store(false, Ordering::SeqCst);
            return;
        }
    }
    // Same safety net as the hotkey path: if no answer ever comes back, release the flags, or every later
    // transform would no-op on the busy check without saying anything.
    let app2 = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(240));
        let st = app2.state::<AppState>();
        if st.inline_busy.load(Ordering::SeqCst) {
            st.inline_busy.store(false, Ordering::SeqCst);
            st.inline_suppress_toast.store(false, Ordering::SeqCst);
            inline_restore_window(&app2);
            toast::hide(&app2);
        }
    });
}

fn inline_transform(app: AppHandle, recipe: String) {
    let state = app.state::<AppState>();
    if state.inline_busy.swap(true, Ordering::SeqCst) {
        return; // one transform at a time
    }
    state.inline_suppress_toast.store(true, Ordering::SeqCst);
    let notify = state
        .settings
        .lock()
        .unwrap()
        .recipe_notify
        .get(&recipe)
        .copied()
        .unwrap_or(true);
    state.inline_notify.store(notify, Ordering::SeqCst);
    std::thread::spawn(move || {
        // let the user release the hotkey keys before we inject the copy combo (on macOS a still-held
        // Ctrl/Opt would pollute the synthetic Cmd+C), then copy.
        std::thread::sleep(std::time::Duration::from_millis(350));
        // macOS: synthetic key events do nothing without Accessibility permission -> the copy would
        // silently yield an empty clipboard ("Niente da copiare"). Gate on it and give a clear
        // message (prompting the system dialog the first time) instead of the misleading error.
        #[cfg(target_os = "macos")]
        {
            if !ax_is_trusted(true) {
                debug::log("inline_transform: macOS Accessibility not granted");
                let st = app.state::<AppState>();
                if st.inline_notify.load(Ordering::SeqCst) { toast::show_state(&app, "error", "accessibility"); }
                st.inline_busy.store(false, Ordering::SeqCst);
                st.inline_suppress_toast.store(false, Ordering::SeqCst);
                return;
            }
        }
        #[cfg(windows)]
        {
            // Diagnostic: WHICH window is focused right before we synthesize Ctrl+C. If this is
            // NULL, our own app, or an unexpected window, the copy has nothing useful to act on —
            // independent of whether SendInput itself succeeds.
            use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};
            unsafe {
                let hwnd = GetForegroundWindow();
                let mut buf = [0u16; 128];
                let len = GetWindowTextW(hwnd, &mut buf);
                let title = String::from_utf16_lossy(&buf[..len.max(0) as usize]);
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                debug::log(format!("inline_transform: foreground hwnd={:?} pid={pid} title={title:?}", hwnd.0));
                INLINE_TARGET.store(hwnd.0 as isize, Ordering::SeqCst);
                INLINE_TARGET_PID.store(pid, Ordering::SeqCst);
                // A new transform supersedes any result still waiting on the "Result ready" toast.
                // The toast goes with it: with recipe notifications off nothing else would replace it.
                let superseded = app.state::<AppState>().pending_paste.lock().unwrap().take().is_some();
                if superseded {
                    toast::hide(&app);
                }
                *app.state::<AppState>().inline_target_name.lock().unwrap() =
                    pending_paste::window_display_name(&title);
            }
        }
        // A window running as administrator does not accept synthetic input from a normal process (Windows UIPI):
        // the Ctrl+C would be silently dropped and the user told "nothing to copy" about a selection that is there.
        // Measured 15/09/2026 on VS Code started as administrator. Say what is actually wrong, and leave the
        // clipboard untouched.
        #[cfg(windows)]
        if foreground_blocks_input() {
            debug::log("inline_transform: foreground window is elevated, Kotodama is not -> input would be dropped");
            let st = app.state::<AppState>();
            if st.inline_notify.load(Ordering::SeqCst) { toast::show_state(&app, "error", "elevated"); }
            st.inline_busy.store(false, Ordering::SeqCst);
            st.inline_suppress_toast.store(false, Ordering::SeqCst);
            return;
        }
        let before = app.state::<Clipboard>().read_text().unwrap_or_default();
        // Write a SENTINEL before copying, and check the clipboard against IT (not against
        // `before`): comparing "did it change" is wrong when the user copies text that happens to
        // be IDENTICAL to what's already in the clipboard (e.g. copy -> paste -> select-all ->
        // re-copy the very text they just pasted) — the real Ctrl+C fires and the OS clipboard does
        // get overwritten, but with the SAME bytes, so a before/after diff sees "no change" and
        // wrongly reports "nothing to copy". A sentinel only the app itself could have written
        // makes ANY real copy (even of unchanged content) detectable.
        const SENTINEL: &str = "\u{200B}__kotodama_inline_empty__\u{200B}";
        let _ = app.state::<Clipboard>().write_text(SENTINEL.to_string());
        send_combo(VK_C);
        // wait for the OS copy to land (retry: some apps are slow).
        // RE-SEND the combo a few times over a longer window (not just re-check the clipboard):
        // right after a system resume from sleep, the OS can take a couple of seconds to settle
        // where synthetic input actually lands, and a SendInput/CGEvent posted in that window can be
        // silently dropped entirely (not delayed) — polling alone would never see a copy that never
        // happened. A few resends over ~3.6s recovers this without changing the fast, normal case
        // (the loop still returns as soon as a fresh copy is seen).
        let mut text = String::new();
        let mut fresh = false;
        for i in 0..24 {
            std::thread::sleep(std::time::Duration::from_millis(150));
            let now = app.state::<Clipboard>().read_text().unwrap_or_default();
            if !now.trim().is_empty() && now != SENTINEL {
                text = now;
                fresh = true;
                break;
            }
            if i == 7 || i == 15 {
                send_combo(VK_C); // the first synthetic copy may have been dropped -> retry it
            }
        }
        if !fresh {
            // nothing was copied: put back whatever the clipboard had before, don't leave our
            // sentinel behind. Marked as our own write, so the clipboard monitor does not announce it.
            *app.state::<AppState>().last_self_copy.lock().unwrap() = Some(before.clone());
            let _ = app.state::<Clipboard>().write_text(before.clone());
        }
        debug::log(format!(
            "inline copy: before_len={} fresh={} text_len={} text_preview={:?}",
            before.chars().count(), fresh, text.chars().count(),
            text.chars().take(120).collect::<String>()
        ));
        // INLINE must transform the CURRENT selection, never a stale clipboard: if the copy produced
        // nothing new, tell the user to select text (immediate, clear) instead of silently reusing
        // the old clipboard or hanging on a processing spinner.
        if !fresh {
            let st = app.state::<AppState>();
            if st.inline_notify.load(Ordering::SeqCst) { toast::show_state(&app, "error", "empty"); }
            st.inline_busy.store(false, Ordering::SeqCst);
            // The monitor's events for our own sentinel/restore writes arrive late: releasing the suppression at
            // once let one through and the "you copied" toast showed the sentinel text.
            std::thread::sleep(std::time::Duration::from_millis(600));
            st.inline_suppress_toast.store(false, Ordering::SeqCst);
            return;
        }
        debug::log(format!(
            "inline_transform recipe={recipe} len={} preview={:?}",
            text.len(), text.chars().take(120).collect::<String>()
        ));
        // WebView2 won't load a webview on a hidden window: park the host off-screen first.
        inline_park_window(&app);
        // the frontend shows the localized "processing <recipe>" toast and dispatches
        match app.get_window("main") {
            Some(main) => {
                let _ = main.emit(
                    "app://inline-transform",
                    serde_json::json!({ "text": text, "recipe": recipe }),
                );
            }
            None => {
                // Without the emit reaching the frontend, neither inline_finish nor inline_fail
                // will EVER be called from JS: without this, inline_busy would stay stuck (silent,
                // no toast, no log) until the 240s safety net below — every hotkey press in that
                // whole window would then silently no-op on the busy check at the top. Fail fast
                // and visibly instead.
                debug::log("inline_transform: main window not found, aborting");
                let st = app.state::<AppState>();
                if st.inline_notify.load(Ordering::SeqCst) { toast::show_state(&app, "error", "sendfail"); }
                inline_restore_window(&app);
                st.inline_busy.store(false, Ordering::SeqCst);
                st.inline_suppress_toast.store(false, Ordering::SeqCst);
                return;
            }
        }
        // safety: if no answer ever comes back, release the flags after 240s
        let app2 = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(240));
            let st = app2.state::<AppState>();
            if st.inline_busy.load(Ordering::SeqCst) {
                st.inline_busy.store(false, Ordering::SeqCst);
                st.inline_suppress_toast.store(false, Ordering::SeqCst);
                inline_restore_window(&app2);
                toast::hide(&app2);
            }
        });
    });
}

/// The recipes, named in the user's language, as (reference, name) pairs: the built-in ones from the same i18n
/// file the interface uses, then the custom ones. Used by the double right-click menu.
fn recipe_choices(app: &AppHandle) -> Vec<(String, String, Option<String>)> {
    const KEYS: [&str; 8] = ["neutral", "rephrase", "summarise", "reply", "email", "translate", "search", "verbatim"];
    let state = app.state::<AppState>();
    let (lang, hotkeys, in_menu) = {
        let g = state.settings.lock().unwrap();
        (g.language.clone(), g.recipe_hotkeys.clone(), g.recipe_menu.clone())
    };
    let shown = |r: &str| in_menu.get(r).copied().unwrap_or(true);
    let load = |code: &str| -> Option<serde_json::Value> {
        let asset = app.asset_resolver().get(format!("i18n/{code}.json"))?;
        serde_json::from_slice(&asset.bytes).ok()
    };
    let primary = if lang.is_empty() { None } else { load(&lang) };
    let en = load("en").unwrap_or(serde_json::Value::Null);
    let name = |key: &str| -> String {
        let pick = |v: &serde_json::Value| v.get("recipeNames").and_then(|n| n.get(key)).and_then(|n| n.as_str()).map(str::to_string);
        primary.as_ref().and_then(pick).or_else(|| pick(&en)).unwrap_or_else(|| key.to_string())
    };
    // The shortcut, when the recipe has one: the menu draws it dimmed on the right, as menus do.
    let accel = |r: &str| hotkeys.get(r).filter(|h| !h.trim().is_empty()).cloned();
    let mut out: Vec<(String, String, Option<String>)> = KEYS
        .iter()
        .map(|k| format!("key:{k}"))
        .filter(|r| shown(r))
        .map(|r| {
            let a = accel(&r);
            let n = name(r.trim_start_matches("key:"));
            (r, n, a)
        })
        .collect();
    for r in settings::load_recipes(app) {
        let reference = format!("id:{}", r.id);
        if !shown(&reference) {
            continue;
        }
        let a = accel(&reference);
        out.push((reference, r.name, a));
    }
    out
}

/// The window the user was in when the gesture happened. A popup menu belongs to a window and activates it, so
/// the menu cannot hang off the main window: that would throw Kotodama in front of whatever the user was
/// reading. It hangs off a 1x1 transparent window placed under the cursor instead, and the program the user was
/// in is brought back before the recipe runs -- the transform copies from whatever is in front, so this is not
/// cosmetic.
#[cfg(windows)]
static GESTURE_TARGET: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The window the transform took the text FROM, remembered until the answer is pasted back into it. Between
/// those two moments a whole request goes by, and in that time our own window can end up in front (the user
/// clicks it, a provider page finishes loading): the paste would then land in Kotodama instead of where the
/// user was writing, with nothing to show for it but the clipboard. Measured on Windows with the app window
/// open on screen.
#[cfg(windows)]
static INLINE_TARGET: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Process id of `INLINE_TARGET` when it was recorded (guards against a reused HWND).
#[cfg(windows)]
static INLINE_TARGET_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Brings that window back and VERIFIES it is really in front (polling up to ~1 s). Returns `true` when the
/// paste may go ahead. When the window is gone, or Windows refused to give it the focus, nothing is pasted:
/// the result stays in the clipboard and the toast switches to "Result ready" (`pending_paste`), where the
/// user picks "Paste in <window>" or "Copy". Never pastes into a window that was not the source.
/// (macOS: the same safeguard, per application, is still to do; Linux is unchanged.)
#[cfg(windows)]
fn inline_target_in_front(app: &AppHandle, text: &str) -> bool {
    let h = INLINE_TARGET.swap(0, Ordering::SeqCst);
    let pid = INLINE_TARGET_PID.swap(0, Ordering::SeqCst);
    let name = std::mem::take(&mut *app.state::<AppState>().inline_target_name.lock().unwrap());
    if h == 0 {
        return true; // no window was recorded: nothing to verify, behave as before
    }
    let alive = pending_paste::is_window(h, pid);
    let front = alive && pending_paste::bring_front(h, pid);
    debug::log(format!("inline: focus back to hwnd={h} alive={alive} front={front}"));
    if pending_paste::decide_paste(alive, front) == pending_paste::PasteDecision::Paste {
        return true;
    }
    let p = pending_paste::PendingPaste {
        text: text.to_string(),
        target: h,
        name,
        pid,
    };
    debug::log("inline: not pasting, window not in front");
    *app.state::<AppState>().pending_paste.lock().unwrap() = Some(p.clone());
    show_pending_paste(app, &p, "");
    false
}

/// Shows the "Result ready" toast for a pending result, recomputing from the live windows which look
/// applies (original window still there, or closed).
#[cfg(windows)]
fn show_pending_paste(app: &AppHandle, p: &pending_paste::PendingPaste, label: &str) {
    let alive = pending_paste::is_window(p.target, p.pid);
    let view = pending_paste::ready_view(alive);
    // A closed window has nothing to refuse: no "refused" reason, the closed state says it all.
    let label = if alive { label } else { "" };
    toast::show_ready(app, view.mode(), label, &p.text, &p.name);
}

/// Click on "Paste in <window>": bring the original window forward, verify, and only then paste. The clipboard is rewritten first, in case the user copied something else meanwhile.
#[cfg(windows)]
fn paste_pending(app: AppHandle) -> Result<(), String> {
    // Take it under the lock so a double click cannot paste twice; put it back if we stay on the toast.
    let Some(p) = app.state::<AppState>().pending_paste.lock().unwrap().take() else {
        return Err("no pending result".into());
    };
    std::thread::spawn(move || {
        let target = p.target;
        let alive = pending_paste::is_window(target, p.pid);
        let front = alive && pending_paste::bring_front(target, p.pid);
        debug::log(format!("pending paste: hwnd={target} alive={alive} front={front}"));
        match pending_paste::click_outcome(alive, front) {
            pending_paste::ClickOutcome::Paste => {
                *app.state::<AppState>().last_self_copy.lock().unwrap() = Some(p.text.clone());
                let _ = app.state::<Clipboard>().write_text(p.text.clone());
                std::thread::sleep(std::time::Duration::from_millis(150));
                send_combo(VK_V);
                toast::show_state(&app, "done", "");
            }
            pending_paste::ClickOutcome::Stay => {
                *app.state::<AppState>().pending_paste.lock().unwrap() = Some(p.clone());
                show_pending_paste(&app, &p, "refused");
            }
        }
    });
    Ok(())
}

/// Toast button "Paste in <window>": back to the window the text came from, then paste.
#[tauri::command]
fn paste_pending_origin(app: AppHandle) -> Result<(), String> {
    #[cfg(windows)]
    {
        paste_pending(app)
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("not supported on this platform yet".into())
    }
}

/// The toast page reports the measured height (logical px) of its content in the "ready"/"closed"
/// states; the window is resized to fit, anchored as usual.
#[tauri::command]
fn toast_fit(app: AppHandle, height: f64) {
    toast::fit(&app, height);
}

/// Toast button "Copy": puts the pending result back in the clipboard (the copy may have been overwritten
/// meanwhile) and closes the flow with a "copied" outcome. Pastes nowhere and brings no window forward.
#[tauri::command]
fn copy_pending(app: AppHandle) -> Result<(), String> {
    #[cfg(windows)]
    {
        let Some(p) = app.state::<AppState>().pending_paste.lock().unwrap().take() else {
            return Err("no pending result".into());
        };
        *app.state::<AppState>().last_self_copy.lock().unwrap() = Some(p.text.clone());
        let _ = app.state::<Clipboard>().write_text(p.text);
        toast::show_state(&app, "done", "copied");
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("not supported on this platform yet".into())
    }
}

/// Closes the menu the program itself opened on the first right-click, so ours takes its place.
#[cfg(windows)]
fn send_escape() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    const VK_ESCAPE: u16 = 0x1B;
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(VK_ESCAPE),
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(&[key(false), key(true)], std::mem::size_of::<INPUT>() as i32);
    }
}

/// Is the program in the foreground showing a menu right now? The double right-click usually opens the
/// application's own context menu, and Windows stays in menu mode, where our menu cannot appear. Asking first
/// matters: the Escape that closes that menu also CLEARS THE SELECTION in several editors, and sending it when
/// no menu is open costs the user exactly the text they wanted to transform.
#[cfg(windows)]
fn foreground_in_menu_mode() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO, GUI_INMENUMODE,
    };
    unsafe {
        let tid = GetWindowThreadProcessId(GetForegroundWindow(), None);
        if tid == 0 {
            return false;
        }
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(tid, &mut info).is_ok() && (info.flags & GUI_INMENUMODE) == GUI_INMENUMODE
    }
}

#[cfg(windows)]
fn restore_gesture_target() {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    let h = GESTURE_TARGET.swap(0, Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let hwnd = HWND(h as *mut core::ffi::c_void);
            let _ = SetForegroundWindow(hwnd);
            // The change of foreground window is not immediate, and what follows is a synthetic Ctrl+C: sent a
            // moment too early it copies from whatever window is still in front. Wait for it, with a ceiling.
            use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
            for _ in 0..40 {
                if GetForegroundWindow() == hwnd {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

/// Double right-click in any program: Kotodama's recipes at the mouse, and the chosen one runs on the selection,
/// exactly like its keyboard shortcut. Position is the cursor's, in physical pixels.
fn show_recipe_menu(app: &AppHandle, x: i32, y: i32) {
    use tauri::menu::{Menu, MenuItem};
    let choices = recipe_choices(app);
    if choices.is_empty() {
        debug::log("gesture: no recipe is enabled for the menu");
        return;
    }
    let Some(window) = app.get_window("menuhost").or_else(|| app.get_window("main")) else { return };
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        unsafe { GESTURE_TARGET.store(GetForegroundWindow().0 as isize, Ordering::SeqCst) };
        let in_menu = foreground_in_menu_mode();
        debug::log(format!("gesture: foreground in menu mode={in_menu}"));
        if in_menu {
            send_escape();
        }
    }
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
    // Clicks must pass through it: a window sitting under the cursor that swallowed a right-click would answer
    // with WebView2's own "Save as / Print" menu (seen 16/09/2026).
    let _ = window.set_ignore_cursor_events(true);
    let _ = window.show();
    let build = || -> tauri::Result<Menu<tauri::Wry>> {
        let items: Vec<MenuItem<tauri::Wry>> = choices
            .iter()
            .map(|(r, n, a)| MenuItem::with_id(app, format!("recipe::{r}"), n, true, a.as_deref()))
            .collect::<tauri::Result<_>>()?;
        let refs: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = items.iter().map(|i| i as &dyn tauri::menu::IsMenuItem<tauri::Wry>).collect();
        Menu::with_items(app, &refs)
    };
    match build() {
        Ok(menu) => {
            // The position is relative to the owner window, and the owner is the 1x1 window already placed under
            // the cursor: passing the screen coordinates here put the menu in the far corner of the screen.
            // The program's own menu was open a moment ago and Windows is still leaving menu mode: without this
            // pause our menu was built while the system still belonged to the other one, and never appeared.
            let _ = window.set_focus();
            std::thread::sleep(std::time::Duration::from_millis(120));
            if let Err(e) = window.popup_menu_at(&menu, tauri::PhysicalPosition::new(0, 0)) {
                debug::log(format!("gesture: popup_menu_at failed: {e}"));
            }
            // On Windows the call returns when the menu closes: the owner window has done its job.
            let _ = window.hide();
        }
        Err(e) => debug::log(format!("gesture: menu build failed: {e}")),
    }
}

/// Frontend -> show a localized inline-transform toast state (gated by the current recipe's
/// `recipe_notify`, resolved in `inline_transform`).
#[tauri::command]
fn inline_toast(app: AppHandle, mode: String, label: String) {
    if app.state::<AppState>().inline_notify.load(Ordering::SeqCst) {
        toast::show_state(&app, &mode, &label);
    }
}

/// Inline transform answer arrived: put it in the clipboard (self-marked) and paste it
/// into the input the user copied from.
#[tauri::command]
fn inline_finish(app: AppHandle, text: String) -> Result<(), String> {
    // What goes into another program is plain text: asterisks and table bars mean nothing there.
    let text = plaintext::markdown_to_plain(&text);
    *app.state::<AppState>().last_self_copy.lock().unwrap() = Some(text.clone());
    app.state::<Clipboard>()
        .write_text(text.clone())
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        inline_restore_window(&app); // hide the off-screen host again before pasting
        // Windows: back to the window the text came from, VERIFIED, or no paste at all: the paste would land
        // wherever the user (or a provider page) left the foreground. When it cannot go ahead, the toast asks.
        #[cfg(windows)]
        if !inline_target_in_front(&app, &text) {
            let st = app.state::<AppState>();
            st.inline_busy.store(false, Ordering::SeqCst);
            st.inline_suppress_toast.store(false, Ordering::SeqCst);
            return;
        }
        // macOS Services: the text came from another application, and performing the service brought us to the
        // front. Give the foreground back before the paste, or it lands in our own window.
        #[cfg(target_os = "macos")]
        {
            services::refocus_source();
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
        send_combo(VK_V);
        let st = app.state::<AppState>();
        if st.inline_notify.load(Ordering::SeqCst) { toast::show_state(&app, "done", ""); }
        st.inline_busy.store(false, Ordering::SeqCst);
        st.inline_suppress_toast.store(false, Ordering::SeqCst);
    });
    Ok(())
}

/// Inline transform failed: error toast + release the flags.
#[tauri::command]
fn inline_fail(app: AppHandle, reason: String) {
    let st = app.state::<AppState>();
    if st.inline_notify.load(Ordering::SeqCst) { toast::show_state(&app, "error", &reason); }
    inline_restore_window(&app);
    st.inline_busy.store(false, Ordering::SeqCst);
    st.inline_suppress_toast.store(false, Ordering::SeqCst);
}

/// Tries to register a single accelerator. `true` on success.
/// `recipe = None` -> main hotkey (default-recipe flow); `Some(r)` -> forces recipe `r`.
fn try_register_hotkey(app: &AppHandle, accel: &str, recipe: Option<String>) -> bool {
    use std::str::FromStr;
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

    let Ok(shortcut) = Shortcut::from_str(accel) else {
        return false;
    };
    let handle = app.clone();
    let accel_owned = accel.to_string();
    let recipe_for_closure = recipe.clone();
    let ok = app
        .global_shortcut()
        .on_shortcut(shortcut, move |_app, _sc, event| {
            if event.state() == ShortcutState::Pressed {
                debug::log(format!("hotkey PRESSED accel={accel_owned} recipe={recipe_for_closure:?}"));
                match &recipe_for_closure {
                    // per-recipe hotkey: INLINE transform (copy -> process -> paste back)
                    Some(r) => inline_transform(handle.clone(), r.clone()),
                    None => {
                        let _ = accept_clipboard(handle.clone());
                    }
                }
            }
        })
        .is_ok();
    debug::log(format!("hotkey REGISTER accel={accel} recipe={recipe:?} ok={ok}"));
    ok
}

/// Registers the "open the last provider page" shortcut. `true` on success.
fn try_register_provider_hotkey(app: &AppHandle, accel: &str) -> bool {
    use std::str::FromStr;
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

    let Ok(shortcut) = Shortcut::from_str(accel) else {
        return false;
    };
    let handle = app.clone();
    let ok = app
        .global_shortcut()
        .on_shortcut(shortcut, move |_app, _sc, event| {
            if event.state() == ShortcutState::Pressed {
                // The UI knows which provider was opened last: it only needs the window in front and a nudge.
                if let Some(main) = handle.get_window("main") {
                    bring_to_front(&main);
                    let _ = main.emit("app://open-last-provider", ());
                }
            }
        })
        .is_ok();
    debug::log(format!("hotkey REGISTER accel={accel} provider ok={ok}"));
    ok
}

/// Registers the MAIN hotkey with per-platform fallbacks (no unregister here: the caller
/// `register_hotkeys` clears everything first). Returns the accelerator ACTUALLY
/// registered, or `None` if none is registrable (the toast/tray fallback remains).
fn register_hotkey(app: &AppHandle, accel: &str) -> Option<String> {
    let mut candidates: Vec<&str> = vec![accel];
    candidates.extend(HOTKEY_FALLBACKS.iter().copied().filter(|f| *f != accel));

    for cand in candidates {
        if try_register_hotkey(app, cand, None) {
            if cand != accel {
                eprintln!("[hotkey] '{accel}' cannot be registered on this platform; using '{cand}'");
            }
            return Some(cand.to_string());
        }
    }
    eprintln!("[hotkey] no hotkey could be registered: use the toast or the tray");
    None
}

/// (Re)registers ALL global shortcuts: one `unregister_all`, then the main hotkey
/// (fallback chain) and one shortcut per recipe entry. Mutates `s` to the EFFECTIVE
/// state: main hotkey possibly replaced by a fallback, unregistrable/conflicting
/// recipe entries DROPPED (duplicate accelerators fail to register -> discarded).
fn register_hotkeys(app: &AppHandle, s: &mut Settings) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let _ = app.global_shortcut().unregister_all();
    if let Some(active) = register_hotkey(app, &s.hotkey) {
        s.hotkey = active;
    }
    s.recipe_hotkeys.retain(|recipe, accel| {
        let ok = !accel.is_empty() && try_register_hotkey(app, accel, Some(recipe.clone()));
        if !ok {
            eprintln!("[hotkey] recipe shortcut dropped: {recipe} = '{accel}'");
        }
        ok
    });
    // Registered after the recipe ones, so a recipe that already holds the combination keeps it and
    // this one is the entry dropped (same rule as a duplicate between recipes).
    if !s.provider_hotkey.is_empty() && !try_register_provider_hotkey(app, &s.provider_hotkey) {
        eprintln!("[hotkey] provider shortcut dropped: '{}'", s.provider_hotkey);
        s.provider_hotkey.clear();
    }
}

/// Startup registration: applies the whole shortcut set and, if the effective state
/// differs from what was on disk (fallback main hotkey / dropped recipe entries),
/// persists the real one.
fn register_and_persist_hotkeys(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut snapshot = state.settings.lock().unwrap().clone();
    let before = (
        snapshot.hotkey.clone(),
        snapshot.recipe_hotkeys.clone(),
        snapshot.provider_hotkey.clone(),
    );
    register_hotkeys(app, &mut snapshot);
    let changed = before
        != (
            snapshot.hotkey.clone(),
            snapshot.recipe_hotkeys.clone(),
            snapshot.provider_hotkey.clone(),
        );
    *state.settings.lock().unwrap() = snapshot.clone();
    if changed {
        let _ = settings::save(app, &snapshot);
    }
}

fn build_tray(app: &AppHandle, autostart_on: bool) -> tauri::Result<()> {
    use tauri::menu::{Menu, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    // MONOLINGUAL labels in the app's language (it/en hardcoded; en by default). The bilingual ones
    // ("Apri / Open"...) were too long. The frontend then localizes them for ALL languages
    // via set_tray_labels (at startup and on every language change).
    let (it, always_on_top_on) = {
        let st = app.state::<AppState>();
        let g = st.settings.lock().unwrap();
        (g.language == "it", g.always_on_top)
    };
    let (open_lbl, copy_lbl, auto_lbl, aot_lbl, restart_lbl, quit_lbl) = if it {
        ("Apri", "Copia l'ultima risposta", "Apri al login", "Sempre in primo piano", "Riavvia", "Esci")
    } else {
        ("Open", "Copy the last answer", "Start on login", "Always on top", "Restart", "Quit")
    };
    let open_i = MenuItem::with_id(app, "open", open_lbl, true, None::<&str>)?;
    // The last answer, to the clipboard without opening the window (an idea taken from Handy's "copy the last
    // transcription"). Greyed out until an answer has arrived in this run.
    let copy_i = MenuItem::with_id(app, "copylast", copy_lbl, false, None::<&str>)?;
    let login_i = CheckMenuItem::with_id(app, "autostart", auto_lbl, true, autostart_on, None::<&str>)?;
    let aot_i = CheckMenuItem::with_id(app, "alwaysontop", aot_lbl, true, always_on_top_on, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    // Restart: closing and reopening by hand is the only way to apply the settings that WebView2 reads once at
    // startup (resource saving), and the quickest fix after an update.
    let restart_i = MenuItem::with_id(app, "restart", restart_lbl, true, None::<&str>)?;
    let quit_i = MenuItem::with_id(app, "quit", quit_lbl, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open_i, &copy_i, &login_i, &aot_i, &sep, &restart_i, &quit_i])?;

    // Store items: sync check + localize text at runtime.
    {
        let st = app.state::<AppState>();
        st.autostart_item.lock().unwrap().replace(login_i.clone());
        st.always_on_top_item.lock().unwrap().replace(aot_i.clone());
        st.open_item.lock().unwrap().replace(open_i.clone());
        st.quit_item.lock().unwrap().replace(quit_i.clone());
        st.restart_item.lock().unwrap().replace(restart_i.clone());
        st.copy_last_item.lock().unwrap().replace(copy_i.clone());
    }

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .tooltip("Kotodama • Ai Prompt Builder")
        .menu(&menu)
        .show_menu_on_left_click(false);

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => open_from_tray(app),
            "autostart" => {
                use tauri_plugin_autostart::ManagerExt;
                let now = app.autolaunch().is_enabled().unwrap_or(false);
                let want = !now;
                apply_autostart(app, want);
                // persist
                let state = app.state::<AppState>();
                let snapshot = {
                    let mut g = state.settings.lock().unwrap();
                    g.autostart = want;
                    g.clone()
                };
                save_settings_bg(app, snapshot);
                // Keep the frontend in sync: otherwise currentSettings.autostart stays stale and
                // a later set_settings would overwrite it (re-disabling the autostart).
                if let Some(main) = app.get_window("main") {
                    let _ = main.emit("app://autostart-changed", want);
                }
            }
            "alwaysontop" => {
                let state = app.state::<AppState>();
                let want = {
                    let mut g = state.settings.lock().unwrap();
                    g.always_on_top = !g.always_on_top;
                    g.always_on_top
                };
                set_always_on_top_safe(app, want);
                if let Some(item) = state.always_on_top_item.lock().unwrap().as_ref() {
                    let _ = item.set_checked(want);
                }
                let snapshot = state.settings.lock().unwrap().clone();
                save_settings_bg(app, snapshot);
                // Same sync need as autostart: keep the Settings modal's own toggle from going
                // stale (a later Save from there would otherwise silently revert this).
                if let Some(main) = app.get_window("main") {
                    let _ = main.emit("app://always-on-top-changed", want);
                }
            }
            "restart" => relaunch(app),
            "copylast" => {
                let text = app.state::<AppState>().last_answer.lock().unwrap().clone();
                if let Some(text) = text {
                    let text = plaintext::markdown_to_plain(&text); // leaves the app: plain text
                    *app.state::<AppState>().last_self_copy.lock().unwrap() = Some(text.clone());
                    if let Err(e) = app.state::<Clipboard>().write_text(text) {
                        debug::log(format!("tray copy-last failed: {e}"));
                    }
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                // Tray click = always recall the window onto the current desktop
                // (a toggle based on is_visible fails with virtual desktops).
                let app = tray.app_handle();
                if let Some(w) = app.get_window("main") {
                    bring_to_front(&w);
                }
            }
        })
        .build(app)?;

    Ok(())
}

// ============================ AUTO-UPDATE ============================

/// Update info returned to the frontend.
#[derive(serde::Serialize)]
struct UpdateInfo {
    version: String,
    notes: String,
}

/// Checks whether there is an update in the public repo's Releases.
/// Returns `None` if the app is already up to date.
#[tauri::command]
async fn check_for_update(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| e.to_string())?;
    match updater.check().await.map_err(|e| e.to_string())? {
        Some(update) => Ok(Some(UpdateInfo {
            version: update.version.clone(),
            notes: update.body.clone().unwrap_or_default(),
        })),
        None => Ok(None),
    }
}

/// Downloads and installs the update, then restarts the app.
#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(()); // no update: nothing to do
    };
    update
        // Downloaded: the agents' `--mcp` servers would keep the executable locked (Windows) and fail the install.
        .download_and_install(|_chunk, _total| {}, mcp_register::stop_mcp_servers)
        .await
        .map_err(|e| e.to_string())?;
    app.restart() // does not return (restarts the process) → coerce to Result
}

// ============================ ENTRY ============================

/// Reads ONLY `low_power` from settings.json without going through Tauri, because it is needed before
/// an AppHandle exists (see the comment in `run`). The path is the one `app_config_dir()` would
/// resolve on Windows: `%APPDATA%\<identifier>\settings.json`. Any problem (file missing on first
/// launch, malformed JSON, absent field) means `false`: hardware acceleration stays on, which is the
/// historic behaviour and the one that makes nobody worse off.
#[cfg(windows)]
pub(crate) fn read_low_power_pref() -> bool {
    let Some(path) = settings::config_dir_early().map(|d| d.join("settings.json")) else { return false };
    let Ok(raw) = std::fs::read_to_string(path) else { return false };
    serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .and_then(|v| v.get("low_power").and_then(|b| b.as_bool()))
        .unwrap_or(false)
}

/// `<exe> --mcp`: the app as an MCP server on stdio, for agents such as Claude Code and Codex (see `mcp.rs`).
/// Runs BEFORE anything of Tauri: no window, no tray, no single-instance lock (which would hand the argument to
/// the open app and exit), no network port. Returns the exit code.
pub fn run_mcp() -> i32 {
    mcp_tools::run()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    debug::install_panic_hook();
    // Before anything takes the single-instance lock: see `relaunch`.
    #[cfg(windows)]
    wait_for_relaunching_instance();
    // WebView2 (Windows): ALL webviews of the process must create their environment
    // with the SAME additional browser arguments, otherwise the 2nd webview (the
    // provider child) fails to initialize and stays BLANK. We therefore set the
    // arguments once, process-wide, BEFORE any webview is created — instead of
    // per-window (which previously diverged: main/toast without `--accept-lang`,
    // provider with it). `accept-lang` is now pinned to English (was: OS language) so
    // Kotodama's login-wall text matching stays reliable regardless of the user's own
    // language -- see `provider_browser_args`. Harmless on the main/toast windows: they
    // never fetch server-rendered remote content, so Accept-Language is a no-op there.
    // We append to any pre-existing value (e.g. debug flags).
    #[cfg(windows)]
    {
        let mut extra = browser::provider_browser_args();
        // "Resource saving" (settings.low_power): no hardware acceleration -> WebView2 keeps its GPU
        // process much lighter. It must be decided HERE and not in setup: WebView2 reads these
        // arguments when it creates its own environment, i.e. before any window exists and therefore
        // before there is an AppHandle to call settings::load with. Hence the value is read straight
        // from the file, at the same path app_config_dir() resolves (%APPDATA%\<identifier>,
        // identifier in tauri.conf.json). Missing/unreadable file or absent field -> acceleration on,
        // i.e. the historic behaviour.
        if read_low_power_pref() {
            extra.push_str(" --disable-gpu --disable-gpu-compositing");
        }
        let value = match std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") {
            Ok(existing) if !existing.trim().is_empty() => format!("{existing} {extra}"),
            _ => extra,
        };
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", value);
    }

    tauri::Builder::default()
        // MUST be the first plugin: a 2nd launch (e.g. from the Start menu) does
        // not create a new process but recalls the window of the already-running
        // instance → no double tray icon and no duplicate process.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(w) = app.get_window("main") {
                bring_to_front(&w);
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--silent"]),
        ))
        // Register the state ON THE BUILDER: it must be available before any
        // window (e.g. toast) or IPC command accesses it.
        .manage(AppState {
            last_self_copy: Mutex::new(None),
            last_seen: Mutex::new(None),
            settings: Mutex::new(settings::load_early()), // from disk NOW: see settings::load_early
            autostart_item: Mutex::new(None),
            restart_item: Mutex::new(None),
            always_on_top_item: Mutex::new(None),
            open_item: Mutex::new(None),
            quit_item: Mutex::new(None),
            copy_last_item: Mutex::new(None),
            last_answer: Mutex::new(None),
            menu_labels: Mutex::new(browser::MenuLabels::default()),
            inline_busy: AtomicBool::new(false),
            inline_suppress_toast: AtomicBool::new(false),
            inline_notify: AtomicBool::new(true),
            inline_saved_pos: Mutex::new(None),
            inline_target_name: Mutex::new(String::new()),
            pending_paste: Mutex::new(None),
        })
        // App-level menu events: the provider's native EDITING context menu (browser.rs,
        // `show_context_menu`) puts a "Copy URL" item with id "copy_url". Copy/Cut/Paste/
        // Select-all are predefined items and act on the focused webview by themselves (no
        // event here).
        .on_menu_event(|app, event| {
            let id = event.id.as_ref();
            // A recipe picked from the double right-click menu: same path as its keyboard shortcut.
            if let Some(recipe) = id.strip_prefix("recipe::") {
                debug::log(format!("gesture: recipe picked {recipe}"));
                if let Some(w) = app.get_window("menuhost") {
                    let _ = w.hide();
                }
                // The transform reads the selection of the program in front: give it the focus back first.
                #[cfg(windows)]
                restore_gesture_target();
                let app2 = app.clone();
                let r = recipe.to_string();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(180));
                    inline_transform(app2, r);
                });
                return;
            }
            if id == "copy_url" {
                // Right-click "Copy URL": copy the provider webview's current URL to the clipboard
                // (ignore-self marker set so the clipboard monitor doesn't pop a toast for it).
                if let Some(pv) = browser::active_webview(app) {
                    if let Ok(url) = pv.url() {
                        let s = url.to_string();
                        *app.state::<AppState>().last_self_copy.lock().unwrap() = Some(s.clone());
                        let _ = app.state::<Clipboard>().write_text(s);
                    }
                }
            }
        })
        .setup(|app| {
            let handle = app.handle().clone();
            // Checked BEFORE load() (which returns defaults on a missing file too, so it alone
            // can't tell "fresh install" from "existing user, corrupted file"): gates the
            // fresh-install autostart activation below without ever touching an existing user's
            // explicit choice.
            let fresh_install = !settings::exists(&handle);
            // Double right-click anywhere -> the recipe menu (see gesture.rs). The menu is built on the main
            // thread: the hook calls back from its own.
            {
                let h = handle.clone();
                gesture::start(Box::new(move |x, y| {
                    debug::log(format!("gesture: double right-click at {x},{y}"));
                    let h2 = h.clone();
                    let _ = h2.clone().run_on_main_thread(move || show_recipe_menu(&h2, x, y));
                }));
            }
            // macOS: the same thing, through the supported route -> the system Services menu (see services.rs).
            // The registration itself waits for RunEvent::Ready, down in run(); here we only hand over the handle.
            #[cfg(target_os = "macos")]
            services::set_app(&handle);
            let mut loaded = settings::load(&handle);
            debug::log(format!("settings da setup: always_on_top={}", loaded.always_on_top));
            gesture::set_enabled(loaded.gesture_menu);
            // macOS only: an install that still carries the Ctrl+Alt shortcuts inherited from the
            // Windows defaults is moved onto Ctrl+Cmd once, and persisted right away so the move
            // survives even if the user never opens Settings again.
            if settings::migrate_platform_hotkeys(&mut loaded) {
                let _ = settings::save(&handle, &loaded);
            }

            // Update the values loaded from disk into the already-registered state.
            *app.state::<AppState>().settings.lock().unwrap() = loaded.clone();

            // Windows: "keep less memory" on every webview that ALREADY exists (here just the main
            // one). Provider webviews get the same setting at birth, in browser::create_tab: those are
            // the heavy processes, the main one is the garnish.
            #[cfg(windows)]
            for (label, wv) in app.webviews() {
                browser::win_low_memory_mode(&wv, &label);
            }
            // Idle provider suspension: starts ONLY with KOTO_SUSPEND_IDLE=<seconds> or the "resource
            // saving" setting, because it goes through SetIsVisible(false) -- the area that has already
            // frozen this app on Windows in the past (see the comment on PARK_Y).
            #[cfg(windows)]
            browser::start_idle_suspender(&handle);

            // The window that owns the double right-click menu goes away with the menu: the menu closes by
            // itself when it loses focus, and that is the only signal we get that it is over.
            if let Some(host) = app.get_webview_window("menuhost") {
                let h = host.clone();
                host.on_window_event(move |event| {
                    if let WindowEvent::Focused(false) = event {
                        let _ = h.hide();
                        #[cfg(windows)]
                        restore_gesture_target();
                    }
                });
            }

            // A lone Alt must not put a window in system-menu mode (it freezes input until Esc).
            #[cfg(windows)]
            for label in ["main", "toast", "menuhost"] {
                if let Some(w) = app.get_webview_window(label) {
                    if let Ok(h) = w.hwnd() {
                        suppress_lone_alt_menu(h.0 as isize);
                    }
                }
            }

            // Bring the main window back inside the visible desktop after a monitor change / wake from standby.
            #[cfg(windows)]
            if let Some(w) = app.get_webview_window("main") {
                if let Ok(h) = w.hwnd() {
                    display_watch::install(app.handle(), h.0 as isize);
                }
            }

            // Main window lifecycle + show IMMEDIATELY: the first paint arrives
            // before the non-visual init (tray/hotkey/monitor) below.
            if let Some(main) = app.get_webview_window("main") {
                let win = main.clone();
                main.on_window_event(move |event| match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        // Close = hide to the tray (the monitor keeps running; exit via tray "Quit").
                        api.prevent_close();
                        browser::park_provider(&win);
                        let _ = win.emit("app://provider-closed", ());
                        // hide_to_tray wants a Window; `win` is the WebviewWindow -> fetch the Window.
                        if let Some(w) = win.get_window("main") {
                            hide_to_tray(&w);
                        }
                    }
                    WindowEvent::Resized(_) => {
                        // Debug trace: a window that "disappears" is usually a window that MOVED
                        // (the inline transform parks it off-screen at 32000,32000). Logging the
                        // real geometry on every change tells the two apart instead of guessing.
                        if debug::enabled() {
                            let pos = win.outer_position().ok().map(|p| (p.x, p.y));
                            let size = win.outer_size().ok().map(|s| (s.width, s.height));
                            debug::log(format!(
                                "WIN Resized pos={pos:?} size={size:?} visible={:?} maximized={:?} minimized={:?}",
                                win.is_visible(), win.is_maximized(), win.is_minimized()
                            ));
                        }
                        browser::resize_provider(&win)
                    }
                    WindowEvent::Moved(p) => {
                        if debug::enabled() {
                            debug::log(format!(
                                "WIN Moved to ({},{}) visible={:?} maximized={:?}",
                                p.x, p.y, win.is_visible(), win.is_maximized()
                            ));
                        }
                    }
                    _ => {}
                });

                // Start in the tray if launched with --silent (autostart), otherwise show.
                let silent = std::env::args().any(|a| a == "--silent");
                if !silent {
                    let _ = main.show();
                    let _ = main.set_focus();
                }
                // Agent channel (named pipe / Unix socket): requests from the `--mcp` process, each confirmed by the user.
                agent_channel::start(handle.clone());
                // Debug-only, gated on KOTODAMA_TEST_OOPS: forces a real chrome-error on the main
                // window shortly after startup, so the Oops-page watchdog/buttons can be exercised
                // on demand instead of waiting for the real (intermittent, environment-specific)
                // asset-load race this was built to catch.
                // Debug-only reproduction knobs for the window-state reports. Both take a delay in
                // seconds (KOTO_AUTOMAX=90), so a whole sequence can be staged: hide to tray, run an
                // inline transform (which parks the window off-screen), reopen, then maximize --
                // which is the order the user actually performs, and the one a fresh-start test
                // never reaches.
                // KOTO_AUTOMAX: clicks the app's OWN maximize button.
                if debug::enabled() {
                    if let Ok(v) = std::env::var("KOTO_AUTOMAX") {
                        let secs: u64 = v.parse().unwrap_or(10);
                        let m = main.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_secs(secs));
                            debug::log("AUTOMAX: clicking winMax".to_string());
                            let _ = m.eval("document.getElementById('winMax').click()");
                        });
                    }
                    // KOTO_AUTOHIDE: closes to tray (the app's own X), so the next inline transform
                    // takes the hidden-window path that parks the window off-screen.
                    if let Ok(v) = std::env::var("KOTO_AUTOHIDE") {
                        let secs: u64 = v.parse().unwrap_or(8);
                        let h2 = handle.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_secs(secs));
                            debug::log("AUTOHIDE: closing to tray".to_string());
                            let h3 = h2.clone();
                            let _ = h2.run_on_main_thread(move || {
                                if let Some(w) = h3.get_window("main") {
                                    browser::park_provider(&w);
                                    hide_to_tray(&w);
                                }
                            });
                        });
                    }
                }
                // KOTO_WINSEQ=1 (debug only): drives the WHOLE window-state matrix and logs the
                // real state after each step. "The window disappears" covers several different
                // states -- hidden (SW_HIDE), minimized, moved off-screen, or merely behind another
                // window -- and only a measurement tells them apart. Each step reports
                // visible/minimized/maximized/topmost plus position and size, so a regression shows
                // up as a concrete line instead of a report that cannot be reproduced by eye.
                // KOTO_AUTOCHAT=<text> [+ KOTO_AUTOCHAT_KEYS=a,b] (debug only): a real chat send from the
                // input box a few seconds after start, so answers render as real cards (layout, live
                // streaming) instead of being swallowed like the inline auto-test does.
                if debug::enabled() {
                    if let Ok(text) = std::env::var("KOTO_AUTOCHAT") {
                        let keys: Vec<String> = std::env::var("KOTO_AUTOCHAT_KEYS")
                            .unwrap_or_default()
                            .split(',')
                            .map(|k| k.trim().to_string())
                            .filter(|k| !k.is_empty())
                            .collect();
                        let m = main.clone();
                        std::thread::spawn(move || {
                            let env_u64 = |name: &str, def: u64| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(def);
                            std::thread::sleep(std::time::Duration::from_secs(12));
                            let k = serde_json::to_string(&keys).unwrap_or_else(|_| "[]".into());
                            // KOTO_AUTOCHAT_PREWARM=1: load the provider pages first (the real pre-warm path) and send
                            // only after KOTO_AUTOCHAT_WAIT_S, to compare a warm page with a freshly loaded one.
                            if std::env::var("KOTO_AUTOCHAT_PREWARM").is_ok() {
                                let _ = m.eval(auto_call("__ktAutoPrewarm", &k));
                                debug::log("AUTOCHAT: pre-warming");
                            }
                            std::thread::sleep(std::time::Duration::from_secs(env_u64("KOTO_AUTOCHAT_WAIT_S", 0)));
                            // KOTO_AUTOCHAT_RECIPE=key:translate (optional): the recipe used for this send.
                            let r = serde_json::to_string(&std::env::var("KOTO_AUTOCHAT_RECIPE").unwrap_or_default())
                                .unwrap_or_else(|_| "\"\"".into());
                            // KOTO_AUTOCHAT_REPEAT=n + KOTO_AUTOCHAT_EVERY_S=s: n sends in the same session, s seconds
                            // apart, each numbered so the provider does not see the same text twice.
                            let repeat = env_u64("KOTO_AUTOCHAT_REPEAT", 1).max(1);
                            for i in 0..repeat {
                                if i > 0 {
                                    std::thread::sleep(std::time::Duration::from_secs(env_u64("KOTO_AUTOCHAT_EVERY_S", 90)));
                                }
                                let msg = if repeat > 1 { format!("{text} ({})", i + 1) } else { text.clone() };
                                let t = serde_json::to_string(&msg).unwrap_or_else(|_| "\"\"".into());
                                debug::log(format!("AUTOCHAT: sending to {k} #{}", i + 1));
                                if i == 0 {
                                    // KOTO_AUTOCHAT_FILES=path;path (optional): attachments for the first message.
                                    let fl: Vec<String> = std::env::var("KOTO_AUTOCHAT_FILES").unwrap_or_default().split(';').filter(|p| !p.is_empty()).map(str::to_string).collect();
                                    let f = serde_json::to_string(&fl).unwrap_or_else(|_| "[]".into());
                                    let _ = m.eval(auto_call("__ktAutoChat", &format!("{t}, {k}, {r}, {f}")));
                                } else {
                                    let _ = m.eval(auto_call("__ktAutoContinue", &format!("{t}, {k}")));
                                }
                            }
                            // KOTO_AUTOCHAT_CLOSEVIEW_S=<s>: close the verification queue (and the provider page it
                            // opened) that long after the last send, to look at the chat itself.
                            if let Some(secs) = std::env::var("KOTO_AUTOCHAT_CLOSEVIEW_S").ok().and_then(|v| v.parse::<u64>().ok()) {
                                let m2 = m.clone();
                                std::thread::spawn(move || {
                                    std::thread::sleep(std::time::Duration::from_secs(secs));
                                    debug::log("AUTOCHAT: closing the verification queue");
                                    let _ = m2.eval("document.getElementById('ktVerifyClose') && document.getElementById('ktVerifyClose').click()");
                                });
                            }
                            // KOTO_AUTOCHAT_TAB=<links|images> + KOTO_AUTOCHAT_TAB_S=<s>: switch the turns to that tab.
                            if let (Ok(tab), Some(secs)) = (
                                std::env::var("KOTO_AUTOCHAT_TAB"),
                                std::env::var("KOTO_AUTOCHAT_TAB_S").ok().and_then(|v| v.parse::<u64>().ok()),
                            ) {
                                let m3 = m.clone();
                                std::thread::spawn(move || {
                                    std::thread::sleep(std::time::Duration::from_secs(secs));
                                    let t = serde_json::to_string(&tab).unwrap_or_default();
                                    let _ = m3.eval(auto_call("__ktAutoTab", &t));
                                });
                            }
                            // KOTO_AUTOCHAT_REGEN_S=<s>: press every visible regenerate button that long after the send.
                            if let Some(secs) = std::env::var("KOTO_AUTOCHAT_REGEN_S").ok().and_then(|v| v.parse::<u64>().ok()) {
                                let m5 = m.clone();
                                std::thread::spawn(move || {
                                    std::thread::sleep(std::time::Duration::from_secs(secs));
                                    debug::log("AUTOCHAT: pressing regenerate");
                                    let _ = m5.eval(auto_call("__ktAutoRegen", ""));
                                });
                            }
                            // KOTO_AUTOCHAT_NAV=<key>|<url>|<s>: navigate that provider page elsewhere that long after the
                            // send, as a user following a sign-in link would (the page leaves the provider's own site).
                            // Several steps separated by ';'.
                            for spec in std::env::var("KOTO_AUTOCHAT_NAV").unwrap_or_default().split(';').filter(|x| !x.is_empty()) {
                                let parts: Vec<String> = spec.split('|').map(str::to_string).collect();
                                if let [key, url, secs] = parts.as_slice() {
                                    let (key, url, secs) = (key.clone(), url.clone(), secs.parse::<u64>().unwrap_or(5));
                                    let app = m.app_handle().clone();
                                    std::thread::spawn(move || {
                                        std::thread::sleep(std::time::Duration::from_secs(secs));
                                        debug::log(format!("AUTOCHAT: navigating {key} to {url}"));
                                        if let (Some(wv), Ok(u)) = (app.get_webview(&browser::provider_label(&key)), url.parse::<tauri::Url>()) {
                                            let _ = wv.navigate(u);
                                        }
                                    });
                                }
                            }
                            // KOTO_AUTOCHAT_READ_S=<s>: press every visible read-aloud button that long after the send.
                            if let Some(secs) = std::env::var("KOTO_AUTOCHAT_READ_S").ok().and_then(|v| v.parse::<u64>().ok()) {
                                let m4 = m.clone();
                                std::thread::spawn(move || {
                                    std::thread::sleep(std::time::Duration::from_secs(secs));
                                    debug::log("AUTOCHAT: pressing read aloud");
                                    let _ = m4.eval(auto_call("__ktAutoRead", ""));
                                });
                            }
                            // KOTO_AUTOCHAT_STOP_MS=<ms>: press Stop that long after the send, to test it.
                            if let Some(ms) = std::env::var("KOTO_AUTOCHAT_STOP_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
                                std::thread::sleep(std::time::Duration::from_millis(ms));
                                debug::log("AUTOCHAT: pressing Stop");
                                let _ = m.eval(auto_call("__ktAutoStop", ""));
                            }
                        });
                    }
                }
                if debug::enabled() && std::env::var("KOTO_WINSEQ").is_ok() {
                    let h2 = handle.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(12));
                        // (label, action) -- actions go through the app's OWN controls wherever the
                        // user would use them, so the test covers the real handlers, not a shortcut.
                        let steps: Vec<(&str, &str)> = vec![
                            ("maximize", "document.getElementById('winMax').click()"),
                            ("restore-from-maximized", "document.getElementById('winMax').click()"),
                            ("minimize", "document.getElementById('winMin').click()"),
                            ("show-from-tray", ""),
                            ("always-on-top ON", "__winseqTop(true)"),
                            ("maximize (top on)", "document.getElementById('winMax').click()"),
                            ("restore (top on)", "document.getElementById('winMax').click()"),
                            ("minimize (top on)", "document.getElementById('winMin').click()"),
                            ("show-from-tray (top on)", ""),
                            ("always-on-top OFF", "__winseqTop(false)"),
                            ("maximize (top off)", "document.getElementById('winMax').click()"),
                            ("restore (top off)", "document.getElementById('winMax').click()"),
                            ("minimize (top off)", "document.getElementById('winMin').click()"),
                            ("show-from-tray (top off)", ""),
                            ("close-to-tray", "document.getElementById('winClose').click()"),
                            ("show-from-tray (after close)", ""),
                            // The case the minimize fix could have broken: SW_RESTORE on a
                            // MAXIMIZED window would un-maximize it, so a window closed to the tray
                            // while maximized must come back maximized, not shrunk.
                            ("maximize again", "document.getElementById('winMax').click()"),
                            ("close-to-tray while maximized", "document.getElementById('winClose').click()"),
                            ("show-from-tray (was maximized)", ""),
                        ];
                        for (label, js) in steps {
                            let h3 = h2.clone();
                            let js_owned = js.to_string();
                            let _ = h2.run_on_main_thread(move || {
                                if let Some(w) = h3.get_window("main") {
                                    if js_owned.is_empty() {
                                        bring_to_front(&w); // what the tray icon does
                                    } else if let Some(wv) = h3.get_webview_window("main") {
                                        let _ = wv.eval(&js_owned);
                                    }
                                }
                            });
                            std::thread::sleep(std::time::Duration::from_millis(2500));
                            let h4 = h2.clone();
                            let lbl = label.to_string();
                            let _ = h2.run_on_main_thread(move || {
                                if let Some(w) = h4.get_window("main") {
                                    debug::log(format!("WINSEQ [{lbl}] -> {}", win_state_line(&w)));
                                }
                            });
                            std::thread::sleep(std::time::Duration::from_millis(700));
                        }
                        debug::log("WINSEQ: done".to_string());
                    });
                }
                if debug::enabled() && std::env::var("KOTODAMA_TEST_OOPS").is_ok() {
                    let main_test = main.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(2500));
                        debug::log("KOTODAMA_TEST_OOPS: forcing a real navigation failure on main");
                        // Port 1 is Chromium-restricted (ERR_UNSAFE_PORT, blocked before any real
                        // navigation/document even starts -- doesn't reproduce the target failure).
                        // A closed high port gives a genuine ERR_CONNECTION_REFUSED, matching what
                        // this watchdog actually needs to catch.
                        let _ = main_test.eval("location.href = 'http://127.0.0.1:58193/';");
                    });
                }
                // Watchdog for a transient asset-load failure at cold start (WebView2 shows its own
                // `chrome-error://chromewebdata/` page if the very first navigation loses a race with
                // Tauri's own local asset server -- seen intermittently on this machine). One silent
                // reload attempt first; if that still didn't clear it, fall back to the branded page
                // (same OOPS_PAGE_JS the provider tabs use) instead of leaving Chromium's raw error up.
                {
                    let main_watch = main.clone();
                    let app_handle = handle.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(1200));
                        let _ = main_watch
                            .eval("if (location.protocol === 'chrome-error:') { location.reload(); }");
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        let _ = main_watch.eval(&browser::oops_page_js(&app_handle, true));
                        // Poll the window title for the Oops page's button sentinels -- see
                        // OOPS_PAGE_JS's doc comment for why title (not invoke): a chrome-error://
                        // document isn't the app's own origin, so a direct invoke() from it may be
                        // silently denied by the capability ACL, while title get/set has none.
                        // 100ms (not 300ms): a user clicking Riavvia/Segnala/Chiudi in quick
                        // succession can overwrite the title faster than a slower poll would ever
                        // observe an intermediate value (only the LAST click before a poll tick
                        // survives) -- seen for real: three fast clicks and only "close" landed.
                        for i in 0..5400 {
                            std::thread::sleep(std::time::Duration::from_millis(100));
                            // Self-healing: re-inject every ~2s. Both scripts are idempotent no-ops
                            // on a normal page (protocol check) or an already-shown Oops page (id
                            // check) -- this only matters when the page navigated to a NEW failure
                            // after the one-shot injection above already ran (confirmed real: the
                            // Oops page's own "Segnala" fallback once navigated to a fake domain,
                            // landing on a fresh chrome-error the original one-shot never re-saw).
                            if i % 20 == 0 {
                                let _ = main_watch.eval(
                                    "if (location.protocol === 'chrome-error:') { location.reload(); }",
                                );
                                let _ = main_watch.eval(&browser::oops_page_js(&app_handle, true));
                            }
                            let Ok(title) = main_watch.title() else { continue };
                            if title.starts_with("__kt_oops") {
                                debug::log(format!("oops watchdog: title={title:?}"));
                            }
                            match title.strip_prefix("__kt_oops:") {
                                Some("restart") => {
                                    debug::log("oops watchdog: restart");
                                    restart_app(app_handle.clone());
                                }
                                Some("close") => {
                                    debug::log("oops watchdog: close");
                                    quit_app(app_handle.clone());
                                }
                                Some("issue") => {
                                    debug::log("oops watchdog: issue");
                                    use tauri_plugin_opener::OpenerExt;
                                    let _ = app_handle.opener().open_url(
                                        "https://github.com/Michel-IT/Kotodama/issues/new",
                                        None::<&str>,
                                    );
                                    let _ = main_watch
                                        .set_title("Kotodama • Ai Prompt Builder");
                                }
                                _ => {}
                            }
                        }
                    });
                }
                let _ = main.set_always_on_top(loaded.always_on_top);
                // macOS/Linux: join ALL Spaces/virtual desktops from creation (NSWindow
                // canJoinAllSpaces), so summoning always finds the window on the CURRENT one with no
                // relocation and no dragging to another Space. Must be set here (not only in
                // bring_to_front, where the window is already assigned to a Space). Windows can't do
                // this (no-op) -> there the hide/show recall in bring_to_front handles it.
                #[cfg(not(windows))]
                let _ = main.set_visible_on_all_workspaces(true);
            }

            // Non-visual init (after the show): tray + autostart sync.
            let autostart_on = {
                use tauri_plugin_autostart::ManagerExt;
                handle.autolaunch().is_enabled().unwrap_or(false)
            };
            // Fresh install: nothing was ever persisted, so there is no explicit user choice to
            // respect yet -- actually create the OS login item now, so autostart is really ON
            // from the very first launch (Settings::default().autostart is true, but the flag
            // alone does not register anything with the OS; without this an install would sit
            // "wants ON" until the user happened to open Settings and hit Save).
            let autostart_on = if fresh_install && !autostart_on {
                apply_autostart(&handle, true);
                true
            } else {
                autostart_on
            };
            // The login item/registry (managed by the autostart plugin) is the SOURCE OF TRUTH:
            // the tray checkmark and settings.json reflect the REAL state. We NO LONGER force
            // the registry to the value in settings.json: it could be "stale" (e.g. the frontend
            // overwrote it) and at startup it DISABLED the autostart that had just been enabled, removing the checkmark.
            build_tray(&handle, autostart_on)?;
            if loaded.autostart != autostart_on {
                let snapshot = {
                    let st = app.state::<AppState>();
                    let mut g = st.settings.lock().unwrap();
                    g.autostart = autostart_on;
                    g.clone()
                };
                save_settings_bg(&handle, snapshot);
            }

            // Clipboard monitor + hotkeys (main with per-platform fallback + per-recipe set).
            clipboard::start(&handle);
            register_and_persist_hotkeys(&handle);

            // DEBUG-only: auto-open a provider a few seconds after start, via the
            // real JS path (like a double-click), so the debug tool can reproduce
            // issues without manual interaction. Set KOTO_AUTOOPEN=<provider key>
            // (e.g. openai, anthropic). No effect unless the env var is set.
            if let Ok(which) = std::env::var("KOTO_AUTOOPEN") {
                let which = if which.is_empty() { "openai".to_string() } else { which };
                if let Some(main) = handle.get_webview_window("main") {
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(6000));
                        debug::log(format!("auto-open provider: {which}"));
                        let _ = main.eval(format!(
                            "window.openProviderDirect && openProviderDirect('{which}')"
                        ));
                    });
                }
            }

            // DEBUG-only: auto-open each KOTO_AUTOPROBE=<key[,key...]> provider's compose page in
            // turn (spaced out) so on_page_finished can inject the INCOG discovery probe on each.
            if let Ok(list) = std::env::var("KOTO_AUTOPROBE") {
                if let Some(main) = handle.get_webview_window("main") {
                    let keys: Vec<String> = list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                    std::thread::spawn(move || {
                        for (i, k) in keys.iter().enumerate() {
                            std::thread::sleep(std::time::Duration::from_millis(7000 + (i as u64) * 14000));
                            debug::log(format!("auto-probe open: {k}"));
                            let _ = main.eval(format!("window.openProviderDirect && openProviderDirect('{k}')"));
                        }
                    });
                }
            }

            // DEBUG-only: auto-fire an inline transform (the per-recipe hotkey flow: gated on
            // macOS Accessibility, synthetic Cmd+C, process, paste back) without needing a real
            // global-hotkey press -- so Accessibility-permission / synthetic-copy issues can be
            // diagnosed remotely via logs alone. Set KOTO_AUTOINLINE=<recipe key> (e.g.
            // key:rephrase). Fires ~10s after start -- select some text in the frontmost app
            // (e.g. TextEdit) before that window elapses.
            if let Ok(recipe) = std::env::var("KOTO_AUTOINLINE") {
                let h2 = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(10000));
                    debug::log(format!("auto-inline transform: {recipe}"));
                    inline_transform(h2, recipe);
                });
            }

            // DEBUG-only: auto-fire the toast window (no hotkey / clipboard / Accessibility
            // needed -- pure UI positioning check). Set KOTO_AUTOTOAST=copy for the "text
            // copied" preview toast, or =processing|done|error for a state toast. Fires ~5s
            // after start, useful to remotely confirm the per-OS corner (bottom-right on
            // Windows/Linux, top-right on macOS).
            if let Ok(mode) = std::env::var("KOTO_AUTOTOAST") {
                let h3 = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(5000));
                    debug::log(format!("auto-toast: {mode}"));
                    match mode.as_str() {
                        "processing" | "done" | "error" => toast::show_state(&h3, &mode, "Test"),
                        // Visual check of the "result ready" states (no real pending result behind them).
                        "ready" | "closed" => toast::show_ready(
                            &h3,
                            &mode,
                            "",
                            "Sample result text, long enough to need a few lines in the preview of the notification so the clamp can be checked.",
                            "Notepad",
                        ),
                        _ => toast::show(&h3, "Anteprima notifica Kotodama -- test posizionamento in alto a destra su macOS."),
                    }
                });
            }

            // DEBUG-only: auto-fire a Kotodama broadcast to one provider with the incognito path
            // engaged, so the dev loop can validate the temp toggle from logs without UI. Set
            // KOTO_AUTOKOTO=<provider key> (e.g. anthropic). Fires once ~8s after start.
            if let Ok(list) = std::env::var("KOTO_AUTOKOTO") {
                if let Some(main) = handle.get_webview_window("main") {
                    let keys: Vec<String> = if list.is_empty() { vec!["anthropic".to_string()] }
                        else { list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect() };
                    // KOTO_AUTOWARM (with KOTO_AUTOKOTO): after the first send, at a safe distance, a
                    // FOLLOW-UP message in the same tab (warm inject). Needed because on a ?q= provider
                    // the first send is fired by the URL, so it does not exercise sending from the
                    // composer at all -- the only path left when a provider changes its editor. The 50s
                    // are there not to cancel the previous send: a new broadcast on the same key closes
                    // the ones still in flight (verified: two sends 24s apart made the first end in
                    // `status=error`).
                    let warm = std::env::var("KOTO_AUTOWARM").is_ok();
                    std::thread::spawn(move || {
                        for (i, k) in keys.iter().enumerate() {
                            std::thread::sleep(std::time::Duration::from_millis(if i == 0 { 8000 } else { 24000 }));
                            debug::log(format!("auto-kotodama broadcast: {k}"));
                            let arg = std::env::var("KOTO_AUTOTEXT")
                                .ok()
                                .and_then(|t| serde_json::to_string(&t).ok())
                                .unwrap_or_else(|| "undefined".to_string());
                            let _ = main.eval(auto_call("__ktAutoTest", &format!("'{k}', {arg}")));
                            if warm {
                                std::thread::sleep(std::time::Duration::from_millis(50_000));
                                debug::log(format!("auto-kotodama WARM follow-up: {k}"));
                                let _ = main.eval(auto_call("__ktAutoWarm", &format!("'{k}'")));
                            }
                        }
                    });
                }
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            browser::show_provider_tab,
            favicons::provider_icon,
            favicons::provider_icon_offer,
            kotodama::kotodama_broadcast,
            kotodama::kotodama_set_attachments,
            kotodama::kotodama_reuse_attachments,
            kotodama::kotodama_file_info,
            kotodama::kotodama_read_aloud,
            kotodama::kotodama_regenerate,
            kotodama::kotodama_media_load,
            kotodama::kotodama_media_export,
            kotodama::kotodama_media_delete,
            kotodama::kotodama_prewarm,
            kotodama::kotodama_push,
            kotodama::provider_login_probe,
            mark_provider_known,
            kotodama::kotodama_cancel,
            kotodama::kotodama_qwen_decision,
            terms::terms_get,
            terms::terms_accept,
            terms::terms_decline,
            terms::terms_withdraw,
            terms::terms_set_provider,
            terms::terms_set_providers,
            terms::terms_consent_json,
            terms::terms_export_file,
            mcp_register::mcp_status,
            mcp_register::mcp_register,
            mcp_register::mcp_unregister,
            agent_channel::agent_decide,
            agent_channel::agent_limits,
            agent_channel::agent_result,
            agent_channel::agent_log_open,
            agent_channel::agent_pending,
            agent_channel::agent_config,
            get_kotodama_sessions,
            save_kotodama_sessions,
            inline_toast,
            inline_finish,
            inline_fail,
            browser::close_provider_view,
            browser::set_provider_top_extra,
            browser::provider_reload,
            browser::provider_back,
            browser::set_provider_menu_labels,
            browser::provider_suppress,
            browser::provider_dock,
            open_download_path,
            reveal_download_path,
            accept_clipboard,
            hide_toast,
            paste_pending_origin,
            copy_pending,
            toast_fit,
            quit_app,
            restart_app,
            admin_start_state,
            set_admin_start,
            restart_as_admin,
            app_write_clipboard,
            show_main,
            hide_main,
            get_settings,
            get_system_locale,
            open_url,
            set_settings,
            save_ui_state,
            set_tray_labels,
            get_recipes,
            save_recipes,
            get_recipe_constraints,
            save_recipe_constraints,
            set_last_answer,
            check_for_update,
            install_update,
        ])
        .build(tauri::generate_context!())
        .expect("errore nell'avvio dell'applicazione Tauri")
        .run(|_app, event| {
            // macOS: the Services entry is registered only once the application has finished launching. Doing it
            // in setup() is too early: AppKit sets up its own services port while starting, and the provider
            // registered before that never receives anything (verified on macOS 15).
            #[cfg(target_os = "macos")]
            if matches!(event, tauri::RunEvent::Ready) {
                services::register(_app);
            }
            // Diagnostics: tells a clean shutdown (these lines appear) from the process being killed or
            // crashing (the log just stops), which an unexplained exit cannot tell apart otherwise.
            if debug::enabled() {
                match &event {
                    tauri::RunEvent::ExitRequested { code, .. } => {
                        debug::log(format!("EXIT requested code={code:?} unix={}", debug::unix_now()))
                    }
                    tauri::RunEvent::Exit => debug::log(format!("EXIT clean unix={}", debug::unix_now())),
                    _ => {}
                }
            }
        });
}

/// Windows: the window in the foreground belongs to a process running as administrator while Kotodama is not. Its
/// integrity level is higher, so synthetic keystrokes from us never reach it (UIPI). False when unknown.
#[cfg(windows)]
fn foreground_blocks_input() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    if running_elevated() {
        return false;
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        if pid == 0 {
            return false;
        }
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut token = HANDLE::default();
        let mut elevated = false;
        if OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok() {
            let mut info = TOKEN_ELEVATION::default();
            let mut len = 0u32;
            if GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut info as *mut _ as *mut core::ffi::c_void),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
            .is_ok()
            {
                elevated = info.TokenIsElevated != 0;
            }
            let _ = CloseHandle(token);
        }
        let _ = CloseHandle(process);
        elevated
    }
}

/// Settings switch: is the elevated start set up (logon task + compatibility flag)?
#[tauri::command]
fn admin_start_state() -> bool {
    std::env::current_exe().map(|e| admin::enabled(&e)).unwrap_or(false)
}

/// Settings switch: set it up, or take it away. Windows asks the user for permission.
#[tauri::command]
fn set_admin_start(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    admin::set_enabled(&exe, on)?;
    debug::log(format!("admin start -> {on}"));
    Ok(())
}

/// "Restart as administrator", offered when a window turns out to be out of reach.
#[tauri::command]
fn restart_as_admin(app: AppHandle) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    admin::relaunch_elevated(&exe)?;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        app.exit(0);
    });
    Ok(())
}

/// Is Kotodama running with administrator rights? The Windows folder is writable only to administrators, which
/// answers without a system API.
fn running_elevated() -> bool {
    #[cfg(windows)]
    {
        let dir = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        let probe = dir.join(".kotodama_elevation_probe");
        if std::fs::write(&probe, b"x").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return true;
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

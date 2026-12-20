//! Native Win32 modal dialogs (WinRAR-style Archive Creation, Extraction, Password, Info,
//! Comment, Find, Wizard, Confirm Replace, Progress, and File/Folder Pickers).

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use stratum_core::{
    Archive, CreateFormat, CreateOptions, Level, OverwriteMode, Progress,
    ReplaceDecision,
};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, GetStockObject, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE,
    DEFAULT_CHARSET, DEFAULT_GUI_FONT, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, HBRUSH, HFONT,
    OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, CLSCTX_ALL,
};
use windows::Win32::UI::Controls::{
    PBM_SETPOS, PBM_SETRANGE32, PROGRESS_CLASSW,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog,
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, GetWindowTextLengthW, GetWindowTextW, IsDialogMessageW,
    PostMessageW, RegisterClassExW, SendMessageW, SetWindowLongPtrW, SetWindowTextW,
    ShowWindow, TranslateMessage, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_AUTORADIOBUTTON,
    BS_DEFPUSHBUTTON, BS_GROUPBOX, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
    CBS_DROPDOWN, CBS_DROPDOWNLIST, ES_AUTOHSCROLL, ES_MULTILINE, ES_PASSWORD, ES_WANTRETURN,
    GWLP_USERDATA, HMENU, IDOK, IDYES,
    MSG, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_SETFONT, WNDCLASSEXW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_GROUP, WS_HSCROLL, WS_POPUP,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn get_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

pub fn set_text(hwnd: HWND, s: &str) {
    let w = to_wide(s);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

static DPI: AtomicU32 = AtomicU32::new(96);
static FONT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Sets the DPI every dialog is laid out for. Call once the main window exists.
pub fn set_dpi(dpi: u32) {
    let dpi = dpi.max(96);
    if DPI.swap(dpi, Ordering::Relaxed) != dpi || FONT.load(Ordering::Relaxed) == 0 {
        let face = to_wide("Segoe UI");
        let height = -((9 * dpi as i32 + 36) / 72);
        let font = unsafe {
            CreateFontW(
                height, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                PCWSTR(face.as_ptr()),
            )
        };
        FONT.store(font.0 as isize, Ordering::Relaxed);
    }
}

/// Current UI DPI.
pub fn dpi() -> u32 {
    DPI.load(Ordering::Relaxed)
}

/// Scales a length given in 96-DPI pixels to the current DPI.
pub fn sc(v: i32) -> i32 {
    (v * dpi() as i32 + 48) / 96
}

/// A Segoe UI font of `points` at the current DPI.
pub fn font_of_size(points: i32, bold: bool) -> HFONT {
    let face = to_wide("Segoe UI");
    let height = -((points * dpi() as i32 + 36) / 72);
    unsafe {
        CreateFontW(
            height, 0, 0, 0, if bold { 600 } else { FW_NORMAL.0 as i32 }, 0, 0, 0, DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32, PCWSTR(face.as_ptr()),
        )
    }
}

pub fn gui_font() -> HFONT {
    let f = FONT.load(Ordering::Relaxed);
    if f != 0 {
        HFONT(f as *mut c_void)
    } else {
        unsafe { HFONT(GetStockObject(DEFAULT_GUI_FONT).0) }
    }
}

fn set_font(hwnd: HWND, font: HFONT) {
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    }
}

/// Breaks `text` into lines that fit `width` pixels in `font`, only at spaces.
/// Windows' own wrapping in right-to-left windows sometimes splits a Hebrew word in two.
fn wrap_lines(text: &str, font: windows::Win32::Graphics::Gdi::HFONT, width: i32) -> String {
    use windows::Win32::Graphics::Gdi::{GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, HGDIOBJ};
    unsafe {
        let hdc = GetDC(None);
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let measure = |s: &str| {
            let w: Vec<u16> = s.encode_utf16().collect();
            let mut sz = windows::Win32::Foundation::SIZE::default();
            let _ = GetTextExtentPoint32W(hdc, &w, &mut sz);
            sz.cx
        };
        let mut out: Vec<String> = Vec::new();
        for para in text.split('\n') {
            let para = para.trim_end_matches('\r');
            let mut line = String::new();
            for word in para.split(' ') {
                let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
                if !line.is_empty() && measure(&candidate) > width {
                    out.push(std::mem::take(&mut line));
                    line = word.to_string();
                } else {
                    line = candidate;
                }
            }
            out.push(line);
        }
        SelectObject(hdc, old);
        ReleaseDC(None, hdc);
        out.join("\r\n")
    }
}

pub fn ctrl(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    ex_style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: u16,
    font: HFONT,
) -> HWND {
    let wc = to_wide(class);
    let is_label = class.eq_ignore_ascii_case("STATIC") || class.eq_ignore_ascii_case("BUTTON");
    let wt = to_wide(&if is_label { crate::i18n::tr(text) } else { text.to_string() });
    // Multi-line Hebrew text is wrapped here: Windows' own wrapping in mirrored windows
    // sometimes splits a word in two.
    let wt = if crate::i18n::he() && class.eq_ignore_ascii_case("STATIC") && style & 0x1F == 0 && h >= 30 && text.contains(' ') {
        to_wide(&wrap_lines(&crate::i18n::tr(text), font, sc(w) - 4))
    } else {
        wt
    };
    unsafe {
        let hwnd = CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(ex_style),
            PCWSTR(wc.as_ptr()),
            PCWSTR(wt.as_ptr()),
            windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(style | WS_CHILD.0 | WS_VISIBLE.0),
            sc(x),
            sc(y),
            sc(w),
            sc(h),
            Some(parent),
            Some(HMENU(id as usize as *mut c_void)),
            None,
            None,
        )
        .unwrap_or_default();
        set_font(hwnd, font);
        hwnd
    }
}

fn register_dialog_class() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let cls = to_wide("StratumDialogWnd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(dlg_wnd_proc),
            lpszClassName: PCWSTR(cls.as_ptr()),
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut c_void),
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&wc);
        }
    });
}

pub trait ModalHandler {
    fn on_command(&mut self, hwnd: HWND, id: u16, code: u16) -> bool;
    fn done(&self) -> bool;
    /// WM_NOTIFY from a child control (list views in Find, Settings, ...).
    fn on_notify(&mut self, _hwnd: HWND, _nm: &windows::Win32::UI::Controls::NMHDR, _lparam: LPARAM) -> Option<LRESULT> {
        None
    }
}

unsafe extern "system" fn dlg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        return LRESULT(0);
    }
    let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
        as *mut Box<dyn ModalHandler>;
    if !ptr.is_null() {
        let handler = &mut **ptr;
        match msg {
            0x0014 /* WM_ERASEBKGND */ => {
                if let Some(r) = crate::theme::erase(hwnd, wparam) {
                    return r;
                }
            }
            0x0133..=0x0138 => {
                if let Some(r) = crate::theme::ctl_color(msg, wparam) {
                    return r;
                }
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as u16;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u16;
                if handler.on_command(hwnd, id, code) {
                    return LRESULT(0);
                }
            }
            WM_CLOSE => {
                handler.on_command(hwnd, 2, 0); // IDCANCEL = 2
                return LRESULT(0);
            }
            windows::Win32::UI::WindowsAndMessaging::WM_NOTIFY => {
                let nm = &*(lparam.0 as *const windows::Win32::UI::Controls::NMHDR);
                if let Some(r) = handler.on_notify(hwnd, nm, lparam) {
                    return r;
                }
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn run_modal(parent: HWND, title: &str, w: i32, h: i32, build: impl FnOnce(HWND, HFONT) -> Box<dyn ModalHandler>) {
    register_dialog_class();
    let cls = to_wide("StratumDialogWnd");
    let wt = to_wide(&crate::i18n::tr(title));
    let (w, h) = (sc(w), sc(h));
    let mut pr = RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(parent, &mut pr);
    }
    let x = pr.left + ((pr.right - pr.left) - w) / 2;
    let y = pr.top + ((pr.bottom - pr.top) - h) / 2;

    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME | crate::i18n::layout_ex(),
            PCWSTR(cls.as_ptr()),
            PCWSTR(wt.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x.max(20),
            y.max(20),
            w,
            h,
            Some(parent),
            None,
            None,
            None,
        )
        .unwrap();

        let font = gui_font();
        let mut handler: Box<dyn ModalHandler> = build(hwnd, font);
        let ptr: *mut Box<dyn ModalHandler> = &mut handler;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

        // Fit the height to the controls the dialog actually created, so the title bar
        // never pushes the bottom buttons out of view, then centre on the owner or screen.
        {
            use windows::Win32::Foundation::POINT;
            use windows::Win32::Graphics::Gdi::MapWindowPoints;
            use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
            use windows::Win32::UI::WindowsAndMessaging::{AdjustWindowRectEx, GetWindow, GetWindowRect, GW_CHILD, GW_HWNDNEXT, SetWindowPos, SWP_NOZORDER, SWP_NOACTIVATE};
            let mut bottom = 0;
            let mut child = GetWindow(hwnd, GW_CHILD).unwrap_or_default();
            while !child.is_invalid() {
                let mut r = RECT::default();
                let _ = GetWindowRect(child, &mut r);
                let mut pts = [POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom }];
                MapWindowPoints(None, Some(hwnd), &mut pts);
                bottom = bottom.max(pts[1].y);
                child = GetWindow(child, GW_HWNDNEXT).unwrap_or_default();
            }
            let mut client = RECT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);
            let mut want = RECT { left: 0, top: 0, right: client.right, bottom: bottom + sc(14) };
            let _ = AdjustWindowRectEx(&mut want, WS_POPUP | WS_CAPTION | WS_SYSMENU, false, WS_EX_DLGMODALFRAME);
            let (ow, oh) = (want.right - want.left, want.bottom - want.top);
            let area = if parent.is_invalid() || pr.right <= pr.left {
                let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
                RECT { left: 0, top: 0, right: sw, bottom: sh }
            } else {
                pr
            };
            let x = area.left + ((area.right - area.left) - ow) / 2;
            let y = area.top + ((area.bottom - area.top) - oh) / 2;
            let _ = SetWindowPos(hwnd, None, x.max(0), y.max(0), ow, oh, SWP_NOZORDER | SWP_NOACTIVATE);
        }

        crate::theme::window(hwnd);
        crate::theme::apply_children(hwnd);
        let _ = EnableWindow(parent, false);
        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while !handler.done() && GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = EnableWindow(parent, true);
        let _ = DestroyWindow(hwnd);
        let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(parent);
    }
}

/// A message box drawn by Stratum itself, so it follows the interface language,
/// right-to-left layout and dark mode. Returns the id of the button pressed.
pub fn message_box(parent: HWND, title: &str, text: &str, icon: PCWSTR, buttons: &[(&str, u16)]) -> u16 {
    use windows::Win32::Graphics::Gdi::{DrawTextW, GetDC, ReleaseDC, SelectObject, DT_CALCRECT, DT_EXPANDTABS, DT_NOPREFIX, DT_SINGLELINE, DT_WORDBREAK, HGDIOBJ};
    struct State {
        ids: Vec<u16>,
        result: std::rc::Rc<std::cell::Cell<u16>>,
        done: bool,
    }
    impl ModalHandler for State {
        fn on_command(&mut self, _h: HWND, id: u16, _c: u16) -> bool {
            let pick = if self.ids.contains(&id) {
                id
            } else if id == 1 {
                self.ids[0]
            } else if id == 2 {
                *self.ids.last().unwrap()
            } else {
                return false;
            };
            self.result.set(pick);
            self.done = true;
            true
        }
        fn done(&self) -> bool {
            self.done
        }
    }
    let text = crate::i18n::tr(text).replace("\r\n", "\n").replace('\n', "\r\n");
    // Measure the text in 96-DPI units: widest line (capped), then the wrapped height.
    let (tw, th) = unsafe {
        let hdc = GetDC(None);
        let old = SelectObject(hdc, HGDIOBJ(gui_font().0));
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut one = RECT { left: 0, top: 0, right: sc(2000), bottom: 0 };
        let mut widest = 0;
        for line in text.split("\r\n") {
            let mut lw: Vec<u16> = line.encode_utf16().collect();
            if lw.is_empty() {
                continue;
            }
            one.right = sc(2000);
            DrawTextW(hdc, &mut lw, &mut one, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX | DT_EXPANDTABS);
            widest = widest.max(one.right - one.left);
        }
        let w = widest.clamp(sc(220), sc(560));
        let mut r = RECT { left: 0, top: 0, right: w, bottom: 0 };
        DrawTextW(hdc, &mut wide, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX | DT_EXPANDTABS);
        SelectObject(hdc, old);
        ReleaseDC(None, hdc);
        let d = dpi() as i32;
        ((w * 96 + d - 1) / d + 4, ((r.bottom - r.top) * 96 + d - 1) / d + 4)
    };
    let icon_w = if icon.is_null() { 0 } else { 48 };
    let n = buttons.len() as i32;
    let btn_w = 88;
    let width = (14 + icon_w + tw + 14).max(14 + n * (btn_w + 8) + 6).max(260);
    let text_h = th.max(if icon.is_null() { 0 } else { 34 });
    let result = std::rc::Rc::new(std::cell::Cell::new(*buttons.last().map(|b| &b.1).unwrap_or(&1)));
    let r2 = result.clone();
    let ids: Vec<u16> = buttons.iter().map(|b| b.1).collect();
    run_modal(parent, title, width, text_h + 90, |h, f| {
        if !icon.is_null() {
            let st = ctrl(h, "STATIC", "", 0x0003 /* SS_ICON */, 0, 14, 14, 32, 32, 90, f);
            unsafe {
                if let Ok(hi) = windows::Win32::UI::Controls::LoadIconWithScaleDown(None, icon, sc(32), sc(32)) {
                    SendMessageW(st, 0x0170 /* STM_SETICON */, Some(WPARAM(hi.0 as usize)), None);
                }
            }
        }
        let body = ctrl(h, "STATIC", "", 0x80 /* SS_NOPREFIX */, 0, 14 + icon_w, 14 + (text_h - th) / 2, tw, th, 91, f);
        set_text(body, &if crate::i18n::he() { wrap_lines(&text, f, sc(tw) - 4) } else { text.clone() });
        let y = 14 + text_h + 20;
        let mut x = width - 14 - n * btn_w - (n - 1) * 8;
        for (i, (label, id)) in buttons.iter().enumerate() {
            let style = if i == 0 { BS_DEFPUSHBUTTON as u32 } else { BS_PUSHBUTTON as u32 } | WS_TABSTOP.0;
            let b = ctrl(h, "BUTTON", label, style, 0, x, y, btn_w, 26, *id, f);
            if i == 0 {
                unsafe {
                    let _ = SetFocus(Some(b));
                }
            }
            x += btn_w + 8;
        }
        Box::new(State { ids, result: r2, done: false })
    });
    result.get()
}

pub fn msg_info(parent: HWND, title: &str, text: &str) {
    message_box(parent, title, text, windows::Win32::UI::WindowsAndMessaging::IDI_INFORMATION, &[("OK", 1)]);
}

pub fn msg_err(parent: HWND, title: &str, text: &str) {
    message_box(parent, title, text, windows::Win32::UI::WindowsAndMessaging::IDI_ERROR, &[("OK", 1)]);
}

pub fn msg_confirm(parent: HWND, title: &str, text: &str) -> bool {
    message_box(parent, title, text, windows::Win32::UI::WindowsAndMessaging::IDI_WARNING, &[("Yes", IDYES.0 as u16), ("No", 7)]) == IDYES.0 as u16
}

// ============================================================================
// Common File/Folder Pickers (COM IFileDialog)
// ============================================================================

pub fn pick_folder(parent: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let base: IFileDialog = windows::core::Interface::cast(&dlg).ok()?;
        let opts = base.GetOptions().ok()?;
        base.SetOptions(opts | FOS_PICKFOLDERS).ok()?;
        let wt = to_wide(crate::i18n::t(title));
        base.SetTitle(PCWSTR(wt.as_ptr())).ok()?;
        if base.Show(Some(parent)).is_err() {
            return None;
        }
        let item = base.GetResult().ok()?;
        let pw: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const c_void));
        s.map(PathBuf::from)
    }
}

pub fn pick_open_archive(parent: HWND) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let base: IFileDialog = windows::core::Interface::cast(&dlg).ok()?;
        let opts = base.GetOptions().ok()?;
        base.SetOptions(opts | FOS_FILEMUSTEXIST).ok()?;
        let n1 = to_wide(crate::i18n::t("Archives"));
        let s1 = to_wide("*.zip;*.7z;*.rar;*.tar;*.gz;*.tgz;*.bz2;*.tbz2;*.xz;*.txz;*.001;*.jar;*.cbz;*.cbr");
        let n2 = to_wide(crate::i18n::t("All files"));
        let s2 = to_wide("*.*");
        let filters = [
            COMDLG_FILTERSPEC { pszName: PCWSTR(n1.as_ptr()), pszSpec: PCWSTR(s1.as_ptr()) },
            COMDLG_FILTERSPEC { pszName: PCWSTR(n2.as_ptr()), pszSpec: PCWSTR(s2.as_ptr()) },
        ];
        let _ = base.SetFileTypes(&filters);
        if base.Show(Some(parent)).is_err() {
            return None;
        }
        let item = base.GetResult().ok()?;
        let pw: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const c_void));
        s.map(PathBuf::from)
    }
}

pub fn pick_files_multi(parent: HWND, title: &str) -> Vec<PathBuf> {
    unsafe {
        let Ok(dlg) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_ALL) else {
            return Vec::new();
        };
        let Ok(base) = windows::core::Interface::cast::<IFileDialog>(&dlg) else {
            return Vec::new();
        };
        if let Ok(opts) = base.GetOptions() {
            let _ = base.SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST);
        }
        let wt = to_wide(crate::i18n::t(title));
        let _ = base.SetTitle(PCWSTR(wt.as_ptr()));
        if base.Show(Some(parent)).is_err() {
            return Vec::new();
        }
        let Ok(arr) = dlg.GetResults() else {
            return Vec::new();
        };
        let count = arr.GetCount().unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..count {
            if let Ok(item) = arr.GetItemAt(i) {
                if let Ok(pw) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    if let Ok(s) = pw.to_string() {
                        out.push(PathBuf::from(s));
                    }
                    CoTaskMemFree(Some(pw.0 as *const c_void));
                }
            }
        }
        out
    }
}

pub fn pick_save_archive(parent: HWND, default_name: &str) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;
        let base: IFileDialog = windows::core::Interface::cast(&dlg).ok()?;
        let opts = base.GetOptions().ok()?;
        base.SetOptions(opts | FOS_OVERWRITEPROMPT).ok()?;
        let wn = to_wide(default_name);
        let _ = base.SetFileName(PCWSTR(wn.as_ptr()));
        if base.Show(Some(parent)).is_err() {
            return None;
        }
        let item = base.GetResult().ok()?;
        let pw: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const c_void));
        s.map(PathBuf::from)
    }
}

// ============================================================================
// Password Dialog
// ============================================================================

pub fn ask_password(parent: HWND, archive_name: &str, subtitle: Option<&str>) -> Option<String> {
    struct State {
        edit: HWND,
        show_chk: HWND,
        result: Option<String>,
        done: bool,
    }
    impl ModalHandler for State {
        fn on_command(&mut self, _hwnd: HWND, id: u16, _code: u16) -> bool {
            match id {
                1 => {
                    self.result = Some(get_text(self.edit));
                    self.done = true;
                    true
                }
                2 => {
                    self.result = None;
                    self.done = true;
                    true
                }
                102 => {
                    let checked = unsafe { SendMessageW(self.show_chk, BM_GETCHECK, None, None).0 == 1 };
                    let pass_char = if checked { 0usize } else { '*' as usize };
                    unsafe {
                        // EM_SETPASSWORDCHAR = 0x00CC
                        SendMessageW(self.edit, 0x00CC, Some(WPARAM(pass_char)), None);
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.edit), None, true);
                    }
                    true
                }
                _ => false,
            }
        }
        fn done(&self) -> bool {
            self.done
        }
    }

    let result_slot = std::rc::Rc::new(std::cell::RefCell::new(None::<String>));
    let slot_ref = result_slot.clone();

    struct Wrapper {
        inner: State,
        out: std::rc::Rc<std::cell::RefCell<Option<String>>>,
    }
    impl ModalHandler for Wrapper {
        fn on_command(&mut self, hwnd: HWND, id: u16, code: u16) -> bool {
            let r = self.inner.on_command(hwnd, id, code);
            if self.inner.done {
                *self.out.borrow_mut() = self.inner.result.take();
            }
            r
        }
        fn done(&self) -> bool {
            self.inner.done
        }
    }

    let prompt = crate::i18n::tr(subtitle.unwrap_or("Enter password for:"));
    run_modal(parent, "Enter password", 390, 175, |hwnd, font| {
        ctrl(hwnd, "STATIC", &format!("{prompt}\n{archive_name}"), 0, 0, 14, 12, 345, 34, 100, font);
        let edit = ctrl(
            hwnd,
            "EDIT",
            "",
            WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32 | ES_PASSWORD as u32,
            0,
            14,
            52,
            345,
            23,
            101,
            font,
        );
        let show_chk = ctrl(
            hwnd,
            "BUTTON",
            "Show password",
            BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
            0,
            14,
            82,
            140,
            20,
            102,
            font,
        );
        ctrl(
            hwnd,
            "BUTTON",
            "OK",
            BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0,
            0,
            195,
            108,
            78,
            26,
            IDOK.0 as u16,
            font,
        );
        ctrl(
            hwnd,
            "BUTTON",
            "Cancel",
            BS_PUSHBUTTON as u32 | WS_TABSTOP.0,
            0,
            281,
            108,
            78,
            26,
            2,
            font,
        );
        unsafe {
            let _ = SetFocus(Some(edit));
        }
        Box::new(Wrapper {
            inner: State {
                edit,
                show_chk,
                result: None,
                done: false,
            },
            out: slot_ref,
        })
    });

    let res = result_slot.borrow_mut().take();
    res
}

// ============================================================================
// Create Archive Dialog ("Archive name and parameters" - WinRAR style)
// ============================================================================

pub struct CreateRequest {
    pub archive_path: PathBuf,
    pub options: CreateOptions,
    pub delete_after: bool,
    pub test_after: bool,
    pub make_sfx: bool,
}

pub fn ask_create(parent: HWND, suggested_path: &Path, default_format: usize, default_level: usize) -> Option<CreateRequest> {
    struct State {
        hwnd: HWND,
        path_edit: HWND,
        fmt_radios: [HWND; 5],
        level_combo: HWND,
        vol_combo: HWND,
        pw_btn: HWND,
        solid_chk: HWND,
        excl_edit: HWND,
        del_chk: HWND,
        test_chk: HWND,
        sfx_chk: HWND,
        password: Option<String>,
        encrypt_names: bool,
        comment: Option<String>,
        done: bool,
        out: std::rc::Rc<std::cell::RefCell<Option<CreateRequest>>>,
    }

    fn chk(h: HWND) -> bool {
        unsafe { SendMessageW(h, BM_GETCHECK, None, None).0 == 1 }
    }

    impl State {
        fn selected_format(&self) -> CreateFormat {
            for (i, &r) in self.fmt_radios.iter().enumerate() {
                if chk(r) {
                    return CreateFormat::ALL[i];
                }
            }
            CreateFormat::Zip
        }

        fn sync_format(&self) {
            let fmt = self.selected_format();
            let mut cur = get_text(self.path_edit);
            let lower = cur.to_ascii_lowercase();
            for ext in [".tar.gz", ".tar.xz", ".zip", ".7z", ".tar", ".exe"] {
                if lower.ends_with(ext) {
                    let stem = &cur[..cur.len() - ext.len()];
                    cur = format!("{stem}{}", fmt.extension());
                    set_text(self.path_edit, &cur);
                    break;
                }
            }
            unsafe {
                let _ = EnableWindow(self.pw_btn, fmt.supports_password());
                let _ = EnableWindow(self.solid_chk, fmt.supports_solid());
                let _ = EnableWindow(self.level_combo, fmt.supports_level());
                let _ = EnableWindow(self.sfx_chk, fmt == CreateFormat::Zip);
            }
        }
    }

    impl ModalHandler for State {
        fn on_command(&mut self, _hwnd: HWND, id: u16, _code: u16) -> bool {
            match id {
                1 => {
                    let path = PathBuf::from(get_text(self.path_edit).trim());
                    if path.as_os_str().is_empty() {
                        msg_err(self.hwnd, "Stratum", "Please enter an archive name.");
                        return true;
                    }
                    let fmt = self.selected_format();
                    let lvl_idx = unsafe { SendMessageW(self.level_combo, CB_GETCURSEL, None, None).0 } as usize;
                    let level = Level::ALL.get(lvl_idx).copied().unwrap_or(Level::Normal);
                    let volume_size = parse_volume_size(&get_text(self.vol_combo));
                    let password = self.password.clone().filter(|_| fmt.supports_password());
                    let encrypt_names = password.is_some() && fmt.supports_encrypted_names() && self.encrypt_names;
                    let solid = fmt.supports_solid() && chk(self.solid_chk);
                    let exclude = stratum_core::mask::parse_list(&get_text(self.excl_edit));
                    let make_sfx = fmt == CreateFormat::Zip && chk(self.sfx_chk);
                    *self.out.borrow_mut() = Some(CreateRequest {
                        archive_path: path,
                        options: CreateOptions {
                            format: fmt,
                            level,
                            password,
                            encrypt_names,
                            solid,
                            volume_size,
                            exclude,
                            comment: if fmt.supports_comment() { self.comment.clone() } else { None },
                        },
                        delete_after: chk(self.del_chk),
                        test_after: chk(self.test_chk),
                        make_sfx,
                    });
                    self.done = true;
                    true
                }
                2 => {
                    self.done = true;
                    true
                }
                102 => {
                    let cur = get_text(self.path_edit);
                    if let Some(p) = pick_save_archive(self.hwnd, &cur) {
                        set_text(self.path_edit, &p.to_string_lossy());
                        self.sync_format();
                    }
                    true
                }
                110..=114 => {
                    self.sync_format();
                    true
                }
                150 => {
                    if let Some(c) = ask_comment(self.hwnd, self.comment.as_deref()) {
                        self.comment = if c.trim().is_empty() { None } else { Some(c) };
                    }
                    true
                }
                151 => {
                    let fmt = self.selected_format();
                    if let Some((pw, names)) = crate::tooldlg::ask_new_password(self.hwnd, fmt.supports_encrypted_names(), self.encrypt_names) {
                        self.password = if pw.is_empty() { None } else { Some(pw) };
                        self.encrypt_names = names;
                        set_text(self.pw_btn, if self.password.is_some() { "Set &password... (on)" } else { "Set &password..." });
                    }
                    true
                }
                _ => false,
            }
        }
        fn done(&self) -> bool {
            self.done
        }
    }

    let out = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out_ref = out.clone();
    let suggested = suggested_path.to_string_lossy().into_owned();
    const CHK: u32 = BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0;

    run_modal(parent, "Archive name and parameters", 530, 450, |hwnd, font| {
        ctrl(hwnd, "STATIC", "&Archive name", 0, 0, 14, 12, 200, 18, 100, font);
        let path_edit = ctrl(hwnd, "COMBOBOX", &suggested, CBS_DROPDOWN as u32 | WS_TABSTOP.0 | WS_VSCROLL.0 | 0x40 /* CBS_AUTOHSCROLL */, 0, 14, 32, 396, 200, 101, font);
        set_text(path_edit, &suggested);
        ctrl(hwnd, "BUTTON", "B&rowse...", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 418, 31, 90, 26, 102, font);

        ctrl(hwnd, "BUTTON", "Archive format", BS_GROUPBOX as u32, 0, 14, 68, 236, 104, 109, font);
        let mut fmt_radios = [HWND::default(); 5];
        for (i, fmt) in CreateFormat::ALL.iter().enumerate() {
            let group = if i == 0 { WS_GROUP.0 } else { 0 };
            fmt_radios[i] = ctrl(
                hwnd, "BUTTON", fmt.display_name(), BS_AUTORADIOBUTTON as u32 | WS_TABSTOP.0 | group, 0,
                28 + (i as i32 / 3) * 110, 90 + (i as i32 % 3) * 26, 100, 22, 110 + i as u16, font,
            );
        }
        unsafe {
            SendMessageW(fmt_radios[default_format.min(4)], BM_SETCHECK, Some(WPARAM(1)), None);
        }

        ctrl(hwnd, "STATIC", "Compression &method", 0, 0, 14, 184, 236, 18, 121, font);
        let level_combo = ctrl(hwnd, "COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, 0, 14, 204, 236, 200, 122, font);
        for lvl in Level::ALL {
            let wl = to_wide(crate::i18n::t(lvl.display_name()));
            unsafe {
                SendMessageW(level_combo, CB_ADDSTRING, None, Some(LPARAM(wl.as_ptr() as isize)));
            }
        }
        unsafe {
            SendMessageW(level_combo, CB_SETCURSEL, Some(WPARAM(default_level)), None);
        }
        ctrl(hwnd, "STATIC", "Split to &volumes, size", 0, 0, 14, 240, 236, 18, 123, font);
        let vol_combo = ctrl(hwnd, "COMBOBOX", "", CBS_DROPDOWN as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, 0, 14, 260, 236, 200, 124, font);
        for v in ["", "5 MB", "100 MB", "700 MB (CD)", "1000 MB", "4092 MB (FAT32)", "4481 MB (DVD)"] {
            let wv = to_wide(v);
            unsafe {
                SendMessageW(vol_combo, CB_ADDSTRING, None, Some(LPARAM(wv.as_ptr() as isize)));
            }
        }

        ctrl(hwnd, "BUTTON", "Archiving options", BS_GROUPBOX as u32, 0, 262, 68, 246, 220, 140, font);
        let del_chk = ctrl(hwnd, "BUTTON", "&Delete files after archiving", CHK, 0, 276, 92, 226, 22, 141, font);
        let sfx_chk = ctrl(hwnd, "BUTTON", "Create SF&X archive", CHK, 0, 276, 118, 226, 22, 143, font);
        let solid_chk = ctrl(hwnd, "BUTTON", "Create &solid archive", CHK, 0, 276, 144, 226, 22, 134, font);
        let test_chk = ctrl(hwnd, "BUTTON", "&Test archived files", CHK, 0, 276, 170, 226, 22, 142, font);

        ctrl(hwnd, "STATIC", "Files to e&xclude", 0, 0, 14, 300, 300, 18, 135, font);
        let excl_edit = ctrl(hwnd, "EDIT", "", WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32, 0, 14, 320, 494, 24, 136, font);

        let pw_btn = ctrl(hwnd, "BUTTON", "Set &password...", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 14, 360, 150, 28, 151, font);
        ctrl(hwnd, "BUTTON", "Co&mment...", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 172, 360, 100, 28, 150, font);
        ctrl(hwnd, "BUTTON", "OK", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 0, 322, 360, 90, 28, 1, font);
        ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 418, 360, 90, 28, 2, font);

        let st = State {
            hwnd, path_edit, fmt_radios, level_combo, vol_combo, pw_btn, solid_chk, excl_edit, del_chk,
            test_chk, sfx_chk, password: None, encrypt_names: false, comment: None, done: false, out: out_ref,
        };
        st.sync_format();
        Box::new(st)
    });

    let res = out.borrow_mut().take();
    res
}

fn parse_volume_size(s: &str) -> u64 {
    let t = s.split('(').next().unwrap_or("").trim().replace(' ', "").to_ascii_uppercase();
    if t.is_empty() {
        return 0;
    }
    let (num_str, mult) = if let Some(n) = t.strip_suffix("GB") {
        (n, 1024 * 1024 * 1024u64)
    } else if let Some(n) = t.strip_suffix("MB") {
        (n, 1024 * 1024u64)
    } else if let Some(n) = t.strip_suffix("KB") {
        (n, 1024u64)
    } else if let Some(n) = t.strip_suffix('G') {
        (n, 1024 * 1024 * 1024u64)
    } else if let Some(n) = t.strip_suffix('M') {
        (n, 1024 * 1024u64)
    } else if let Some(n) = t.strip_suffix('K') {
        (n, 1024u64)
    } else {
        (t.as_str(), 1u64)
    };
    num_str.trim().parse::<u64>().unwrap_or(0).saturating_mul(mult)
}

// ============================================================================
// Extract Dialog ("Extraction path and options" - WinRAR style)
// ============================================================================

pub struct ExtractRequest {
    pub dest: PathBuf,
    pub overwrite: OverwriteMode,
    pub open_folder: bool,
    pub keep_broken: bool,
}

pub fn ask_extract(parent: HWND, suggested_dest: &Path) -> Option<ExtractRequest> {
    struct State {
        hwnd: HWND,
        dest_edit: HWND,
        radios: [HWND; 4],
        open_chk: HWND,
        broken_chk: HWND,
        done: bool,
        out: std::rc::Rc<std::cell::RefCell<Option<ExtractRequest>>>,
    }
    impl ModalHandler for State {
        fn on_command(&mut self, _hwnd: HWND, id: u16, _code: u16) -> bool {
            match id {
                1 => {
                    let dest = PathBuf::from(get_text(self.dest_edit).trim());
                    if dest.as_os_str().is_empty() {
                        msg_err(self.hwnd, "Stratum", "Please enter a destination folder.");
                        return true;
                    }
                    let modes = [
                        OverwriteMode::Ask,
                        OverwriteMode::Overwrite,
                        OverwriteMode::Skip,
                        OverwriteMode::Rename,
                    ];
                    let mut overwrite = OverwriteMode::Ask;
                    for (i, &r) in self.radios.iter().enumerate() {
                        if unsafe { SendMessageW(r, BM_GETCHECK, None, None).0 == 1 } {
                            overwrite = modes[i];
                            break;
                        }
                    }
                    let open_folder =
                        unsafe { SendMessageW(self.open_chk, BM_GETCHECK, None, None).0 == 1 };
                    let keep_broken =
                        unsafe { SendMessageW(self.broken_chk, BM_GETCHECK, None, None).0 == 1 };
                    *self.out.borrow_mut() = Some(ExtractRequest {
                        dest,
                        overwrite,
                        open_folder,
                        keep_broken,
                    });
                    self.done = true;
                    true
                }
                2 => {
                    self.done = true;
                    true
                }
                102 => {
                    if let Some(p) = pick_folder(self.hwnd, "Select destination folder") {
                        set_text(self.dest_edit, &p.to_string_lossy());
                    }
                    true
                }
                _ => false,
            }
        }
        fn done(&self) -> bool {
            self.done
        }
    }

    let out = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out_ref = out.clone();
    let dest_str = suggested_dest.to_string_lossy().into_owned();

    run_modal(parent, "Extraction path and options", 440, 300, |hwnd, font| {
        ctrl(hwnd, "STATIC", "Destination path:", 0, 0, 14, 12, 150, 18, 100, font);
        let dest_edit = ctrl(
            hwnd,
            "EDIT",
            &dest_str,
            WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
            0,
            14,
            32,
            315,
            23,
            101,
            font,
        );
        ctrl(hwnd, "BUTTON", "Browse...", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 336, 31, 80, 25, 102, font);

        ctrl(hwnd, "BUTTON", "Overwrite mode", BS_GROUPBOX as u32, 0, 14, 66, 402, 118, 109, font);
        let labels = [
            "Ask before overwrite",
            "Overwrite without prompt",
            "Skip existing files",
            "Rename automatically",
        ];
        let mut radios = [HWND::default(); 4];
        for (i, lbl) in labels.iter().enumerate() {
            let group = if i == 0 { WS_GROUP.0 } else { 0 };
            radios[i] = ctrl(
                hwnd,
                "BUTTON",
                lbl,
                BS_AUTORADIOBUTTON as u32 | WS_TABSTOP.0 | group,
                0,
                28,
                88 + i as i32 * 22,
                240,
                20,
                110 + i as u16,
                font,
            );
        }
        unsafe {
            SendMessageW(radios[0], BM_SETCHECK, Some(WPARAM(1)), None);
        }

        let open_chk = ctrl(
            hwnd,
            "BUTTON",
            "Show files in Explorer after extraction",
            BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
            0,
            14,
            192,
            280,
            20,
            120,
            font,
        );

        let broken_chk = ctrl(
            hwnd,
            "BUTTON",
            "Keep broken files",
            BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
            0,
            14,
            214,
            280,
            20,
            121,
            font,
        );

        ctrl(hwnd, "BUTTON", "OK", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 0, 246, 236, 80, 26, 1, font);
        ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 336, 236, 80, 26, 2, font);

        Box::new(State {
            hwnd,
            dest_edit,
            radios,
            open_chk,
            broken_chk,
            done: false,
            out: out_ref,
        })
    });

    let res = out.borrow_mut().take();
    res
}

// ============================================================================
// Archive Info & Comment Dialogs
// ============================================================================

pub fn show_info(parent: HWND, arc: &Archive) {
    struct State {
        done: bool,
    }
    impl ModalHandler for State {
        fn on_command(&mut self, _hwnd: HWND, id: u16, _code: u16) -> bool {
            if id == 1 || id == 2 {
                self.done = true;
                true
            } else {
                false
            }
        }
        fn done(&self) -> bool {
            self.done
        }
    }

    let files = arc.entries().iter().filter(|e| !e.is_dir).count();
    let folders = arc.entries().iter().filter(|e| e.is_dir).count();
    let total_size: u64 = arc.entries().iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    let packed_size: u64 = arc.entries().iter().filter(|e| !e.is_dir).map(|e| e.packed).sum();
    let ratio = if total_size > 0 && packed_size > 0 {
        format!("{:.1}%", (packed_size as f64 / total_size as f64) * 100.0)
    } else {
        "—".into()
    };
    let info = arc.info();
    let text = crate::trf!(
        "Archive: {}\r\nFormat: {}\r\nPhysical size: {} bytes ({} volume(s))\r\nFiles: {}, Folders: {}\r\nTotal size: {} bytes\r\nPacked size: {} bytes (Ratio: {})\r\nSolid: {}\r\nEncrypted headers: {}\r\nComment:\r\n{}",
        arc.path().display(),
        arc.kind().display_name(),
        fmt_num(info.physical_size),
        info.volumes,
        files,
        folders,
        fmt_num(total_size),
        fmt_num(packed_size),
        ratio,
        crate::i18n::t(if info.solid { "Yes" } else { "No" }),
        crate::i18n::t(if info.encrypted_headers { "Yes" } else { "No" }),
        info.comment.as_deref().unwrap_or(crate::i18n::t("(none)"))
    );

    run_modal(parent, "Archive information", 460, 320, |hwnd, font| {
        let edit = ctrl(
            hwnd,
            "EDIT",
            &text,
            WS_BORDER.0 | WS_VSCROLL.0 | ES_MULTILINE as u32 | ES_AUTOHSCROLL as u32,
            0,
            14,
            14,
            416,
            225,
            100,
            font,
        );
        unsafe {
            // EM_SETREADONLY = 0x00CF
            SendMessageW(edit, 0x00CF, Some(WPARAM(1)), None);
        }
        ctrl(hwnd, "BUTTON", "OK", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 0, 350, 248, 80, 26, 1, font);
        Box::new(State { done: false })
    });
}

pub fn ask_comment(parent: HWND, current: Option<&str>) -> Option<String> {
    struct State {
        edit: HWND,
        done: bool,
        out: std::rc::Rc<std::cell::RefCell<Option<String>>>,
    }
    impl ModalHandler for State {
        fn on_command(&mut self, _hwnd: HWND, id: u16, _code: u16) -> bool {
            match id {
                1 => {
                    *self.out.borrow_mut() = Some(get_text(self.edit));
                    self.done = true;
                    true
                }
                2 => {
                    self.done = true;
                    true
                }
                _ => false,
            }
        }
        fn done(&self) -> bool {
            self.done
        }
    }

    let out = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out_ref = out.clone();
    let initial = current.unwrap_or("");

    run_modal(parent, "Archive comment", 420, 280, |hwnd, font| {
        let edit = ctrl(
            hwnd,
            "EDIT",
            initial,
            WS_BORDER.0 | WS_VSCROLL.0 | WS_HSCROLL.0 | WS_TABSTOP.0 | ES_MULTILINE as u32 | ES_WANTRETURN as u32,
            0,
            14,
            14,
            376,
            185,
            100,
            font,
        );
        ctrl(hwnd, "BUTTON", "OK", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 0, 220, 210, 80, 26, 1, font);
        ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 310, 210, 80, 26, 2, font);
        Box::new(State {
            edit,
            done: false,
            out: out_ref,
        })
    });
    let res = out.borrow_mut().take();
    res
}

// ============================================================================
// Confirm File Replace Dialog (WinRAR-style)
// ============================================================================

pub fn ask_replace_dialog(
    parent: HWND,
    existing: &Path,
    new_size: u64,
    new_time: Option<stratum_core::NaiveDateTime>,
) -> ReplaceDecision {
    struct State {
        done: bool,
        decision: ReplaceDecision,
        out: std::rc::Rc<std::cell::RefCell<ReplaceDecision>>,
    }
    impl ModalHandler for State {
        fn on_command(&mut self, _hwnd: HWND, id: u16, _code: u16) -> bool {
            self.decision = match id {
                10 => ReplaceDecision::Yes,
                11 => ReplaceDecision::YesToAll,
                12 => ReplaceDecision::No,
                13 => ReplaceDecision::NoToAll,
                14 => ReplaceDecision::Rename,
                2 => ReplaceDecision::Cancel,
                _ => return false,
            };
            *self.out.borrow_mut() = self.decision;
            self.done = true;
            true
        }
        fn done(&self) -> bool {
            self.done
        }
    }

    let out = std::rc::Rc::new(std::cell::RefCell::new(ReplaceDecision::Cancel));
    let out_ref = out.clone();
    let cur_size = std::fs::metadata(existing).map(|m| m.len()).unwrap_or(0);
    let new_t = new_time
        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| crate::i18n::t("unknown").into());
    let msg = crate::trf!(
        "The following file already exists:\n{}\n\nExisting size: {} bytes\nWith new file: {} bytes (modified: {})",
        existing.display(),
        fmt_num(cur_size),
        fmt_num(new_size),
        new_t
    );

    run_modal(parent, "Confirm file replace", 470, 200, |hwnd, font| {
        ctrl(hwnd, "STATIC", &msg, 0, 0, 14, 14, 426, 95, 100, font);
        ctrl(hwnd, "BUTTON", "Yes", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 0, 14, 120, 68, 26, 10, font);
        ctrl(hwnd, "BUTTON", "Yes to All", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 88, 120, 74, 26, 11, font);
        ctrl(hwnd, "BUTTON", "No", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 168, 120, 64, 26, 12, font);
        ctrl(hwnd, "BUTTON", "No to All", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 238, 120, 74, 26, 13, font);
        ctrl(hwnd, "BUTTON", "Rename", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 318, 120, 64, 26, 14, font);
        ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 388, 120, 64, 26, 2, font);
        Box::new(State {
            done: false,
            decision: ReplaceDecision::Cancel,
            out: out_ref,
        })
    });

    let res = *out.borrow();
    res
}

// ============================================================================
// Progress Window + Worker Progress Adapter
// ============================================================================

pub struct SharedJobControl {
    pub cancel: AtomicBool,
    pub pause: AtomicBool,
    pub replace_req: Mutex<Option<(PathBuf, u64, Option<stratum_core::NaiveDateTime>)>>,
    pub replace_ans: Mutex<Option<ReplaceDecision>>,
    pub replace_cv: Condvar,
}

impl SharedJobControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            cancel: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            replace_req: Mutex::new(None),
            replace_ans: Mutex::new(None),
            replace_cv: Condvar::new(),
        })
    }
}

pub struct UiProgress {
    pub notify_hwnd: HWND,
    pub ctrl: Arc<SharedJobControl>,
    pub total: u64,
    pub done: u64,
    pub last_pct: u32,
}

impl Progress for UiProgress {
    fn set_total(&mut self, bytes: u64) {
        self.total = bytes;
        self.done = 0;
        self.last_pct = 0;
    }

    fn advance(&mut self, bytes: u64) {
        self.done = self.done.saturating_add(bytes);
        let pct = if self.total > 0 {
            ((self.done.min(self.total) * 100) / self.total) as u32
        } else {
            0
        };
        if pct != self.last_pct {
            self.last_pct = pct;
            unsafe {
                let _ = PostMessageW(
                    Some(self.notify_hwnd),
                    crate::ids::WM_APP_JOB_PROGRESS,
                    WPARAM(pct as usize),
                    LPARAM(0),
                );
            }
        }
    }

    fn set_item(&mut self, name: &str) {
        let boxed = Box::into_raw(Box::new(name.to_string()));
        unsafe {
            let _ = PostMessageW(
                Some(self.notify_hwnd),
                crate::ids::WM_APP_JOB_PROGRESS,
                WPARAM(self.last_pct as usize),
                LPARAM(boxed as isize),
            );
        }
    }

    fn cancelled(&mut self) -> bool {
        while self.ctrl.pause.load(Ordering::Relaxed) {
            if self.ctrl.cancel.load(Ordering::Relaxed) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        self.ctrl.cancel.load(Ordering::Relaxed)
    }

    fn ask_replace(
        &mut self,
        existing: &Path,
        new_size: u64,
        new_time: Option<stratum_core::NaiveDateTime>,
    ) -> ReplaceDecision {
        *self.ctrl.replace_req.lock().unwrap() = Some((existing.to_path_buf(), new_size, new_time));
        *self.ctrl.replace_ans.lock().unwrap() = None;
        unsafe {
            let _ = PostMessageW(
                Some(self.notify_hwnd),
                crate::ids::WM_APP_ASK_REPLACE,
                WPARAM(0),
                LPARAM(0),
            );
        }
        let mut guard = self.ctrl.replace_ans.lock().unwrap();
        while guard.is_none() {
            guard = self.ctrl.replace_cv.wait(guard).unwrap();
        }
        guard.take().unwrap_or(ReplaceDecision::Cancel)
    }
}

pub struct ProgressWin {
    pub hwnd: HWND,
    pub label: HWND,
    pub time_label: HWND,
    pub bar: HWND,
    pub title: String,
    pub started: std::time::Instant,
    pub last_pct: usize,
    handler: *mut Box<dyn ModalHandler>,
}

struct ProgressHandler {
    ctrl: Arc<SharedJobControl>,
    pause_btn: HWND,
}

impl ModalHandler for ProgressHandler {
    fn on_command(&mut self, _hwnd: HWND, id: u16, _code: u16) -> bool {
        match id {
            102 => {
                let paused = !self.ctrl.pause.load(Ordering::Relaxed);
                self.ctrl.pause.store(paused, Ordering::Relaxed);
                set_text(self.pause_btn, crate::i18n::t(if paused { "&Resume" } else { "&Pause" }));
                true
            }
            2 => {
                self.ctrl.cancel.store(true, Ordering::Relaxed);
                self.ctrl.pause.store(false, Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }
    fn done(&self) -> bool {
        false
    }
}

impl ProgressWin {
    /// Updates the bar, the title ("42% Extracting files...") and the elapsed / remaining time.
    pub fn update(&mut self, pct: usize, item: Option<&str>) {
        unsafe {
            SendMessageW(self.bar, PBM_SETPOS, Some(WPARAM(pct)), None);
        }
        if let Some(name) = item {
            set_text(self.label, name);
        }
        let secs = self.started.elapsed().as_secs();
        let remaining = if pct > 0 && pct < 100 {
            let total = secs as f64 * 100.0 / pct as f64;
            fmt_secs((total - secs as f64).max(0.0) as u64)
        } else {
            "--:--:--".into()
        };
        set_text(self.time_label, &crate::trf!("Elapsed time  {}      Remaining time  {}", fmt_secs(secs), remaining));
        if pct != self.last_pct {
            self.last_pct = pct;
            set_text(self.hwnd, &format!("{pct}% {}", self.title));
        }
    }

    pub fn destroy(self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            drop(Box::from_raw(self.handler));
        }
    }
}

fn fmt_secs(s: u64) -> String {
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

pub fn create_progress_window(parent: HWND, title: &str, ctrl_arc: Arc<SharedJobControl>) -> ProgressWin {
    register_dialog_class();
    let cls = to_wide("StratumDialogWnd");
    let title = crate::i18n::tr(title);
    let wt = to_wide(&title);
    let mut pr = RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(parent, &mut pr);
    }
    let w = sc(440);
    let h = sc(185);
    let x = pr.left + ((pr.right - pr.left) - w) / 2;
    let y = pr.top + ((pr.bottom - pr.top) - h) / 2;

    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME | crate::i18n::layout_ex(),
            PCWSTR(cls.as_ptr()),
            PCWSTR(wt.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x.max(20),
            y.max(20),
            w,
            h,
            Some(parent),
            None,
            None,
            None,
        )
        .unwrap();
        let font = gui_font();
        let label = ctrl(hwnd, "STATIC", "Working...", 0x0000_C000 /* SS_PATHELLIPSIS */, 0, 14, 14, 396, 20, 100, font);
        let time_label = ctrl(hwnd, "STATIC", "", 0, 0, 14, 38, 396, 20, 103, font);
        let pcls = String::from_utf16_lossy(PROGRESS_CLASSW.as_wide());
        let bar = ctrl(hwnd, &pcls, "", 0, 0, 14, 64, 396, 22, 101, font);
        SendMessageW(bar, PBM_SETRANGE32, Some(WPARAM(0)), Some(LPARAM(100)));
        SendMessageW(bar, PBM_SETPOS, Some(WPARAM(0)), None);

        let pause_btn = ctrl(hwnd, "BUTTON", "&Pause", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 240, 100, 80, 26, 102, font);
        ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 330, 100, 80, 26, 2, font);

        let handler: Box<Box<dyn ModalHandler>> = Box::new(Box::new(ProgressHandler {
            ctrl: ctrl_arc,
            pause_btn,
        }));
        let raw = Box::into_raw(handler);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);

        crate::theme::window(hwnd);
        crate::theme::apply_children(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        ProgressWin {
            hwnd,
            label,
            time_label,
            bar,
            title,
            started: std::time::Instant::now(),
            last_pct: usize::MAX,
            handler: raw,
        }
    }
}

pub fn fmt_num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}


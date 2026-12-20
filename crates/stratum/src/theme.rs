//! Light and dark appearance for the classic Win32 controls.
//!
//! Windows has no switch that turns a Win32 program dark, so this combines:
//! the dark title bar (DWM), the dark control themes Windows itself uses in Explorer
//! ("DarkMode_Explorer", "DarkMode_CFD", "DarkMode_ItemsView"), dark popup menus
//! (uxtheme's preferred app mode), and custom painting where no theme exists:
//! check boxes, radio buttons, group boxes, the status bar, the toolbar and the menu bar.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::{PCSTR, PCWSTR};
use windows::core::BOOL;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, DrawFocusRect, DrawTextW, EndPaint,
    FillRect, FrameRect, GetDC, GetWindowDC, InvalidateRect, LineTo, MapWindowPoints, MoveToEx,
    RedrawWindow, ReleaseDC, SelectObject, SetBkColor, SetBkMode, SetTextColor, DRAW_TEXT_FORMAT,
    DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_HIDEPREFIX, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, DT_WORDBREAK, HBRUSH, HDC, HFONT, HGDIOBJ, PAINTSTRUCT, PS_SOLID,
    RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Controls::{
    CloseThemeData, DrawThemeBackground, GetThemePartSize, OpenThemeData, SetWindowTheme,
    NMCUSTOMDRAW, NMTBCUSTOMDRAW, CDDS_ITEMPREPAINT, CDDS_PREPAINT, CDIS_HOT, CDIS_SELECTED,
    CDRF_DODEFAULT, CDRF_NOTIFYITEMDRAW, TBCDRF_NOBACKGROUND, TBCDRF_NOEDGES, TBCDRF_USECDCOLORS,
    TS_DRAW, DRAWITEMSTRUCT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled};
const WM_MOUSELEAVE: u32 = 0x02A3;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetClientRect, GetMenuBarInfo, GetMenuStringW, GetWindowLongW,
    GetWindowRect, SendMessageW, BM_GETCHECK, BM_GETSTATE, GWL_STYLE, MENUBARINFO,
    MF_BYPOSITION, OBJID_MENU, WM_GETFONT, WM_PAINT, WM_ERASEBKGND, WM_ENABLE, WM_SETFOCUS,
    WM_KILLFOCUS, WM_SETTEXT, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_KEYDOWN, WM_KEYUP,
    WM_UPDATEUISTATE, WM_LBUTTONDBLCLK, WM_CAPTURECHANGED, WM_MOUSEMOVE,
};

use crate::dialogs::{get_text, sc, to_wide};

pub const THEME_SYSTEM: usize = 0;
pub const THEME_LIGHT: usize = 1;
pub const THEME_DARK: usize = 2;

static DARK: AtomicBool = AtomicBool::new(false);
static BG_BRUSH: AtomicIsize = AtomicIsize::new(0);
static FIELD_BRUSH: AtomicIsize = AtomicIsize::new(0);
static HOT_BRUSH: AtomicIsize = AtomicIsize::new(0);
static BORDER_BRUSH: AtomicIsize = AtomicIsize::new(0);

pub const BG: COLORREF = rgb(32, 32, 32);
pub const FIELD: COLORREF = rgb(25, 25, 25);
pub const TEXT: COLORREF = rgb(235, 235, 235);
pub const DIM: COLORREF = rgb(130, 130, 130);
pub const HOT: COLORREF = rgb(62, 62, 62);
pub const BORDER: COLORREF = rgb(78, 78, 78);
const CLR_DEFAULT: u32 = 0xFF00_0000;

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

/// Whether Windows is set to dark mode for apps.
pub fn system_dark() -> bool {
    let key = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let val = to_wide("AppsUseLightTheme");
    let mut data: u32 = 1;
    let mut size = 4u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    ok.is_ok() && data == 0
}

/// Applies the theme setting (`THEME_SYSTEM`, `THEME_LIGHT` or `THEME_DARK`).
pub fn init(setting: usize) {
    let dark = match setting {
        THEME_DARK => true,
        THEME_LIGHT => false,
        _ => system_dark(),
    };
    DARK.store(dark, Ordering::Relaxed);
    unsafe {
        // uxtheme ordinal 135: SetPreferredAppMode (2 = force dark, 3 = force light),
        // ordinal 136: FlushMenuThemes. Together they make popup menus dark or light.
        if let Ok(ux) = LoadLibraryW(windows::core::w!("uxtheme.dll")) {
            if let Some(f) = GetProcAddress(ux, PCSTR(135 as *const u8)) {
                let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                set_mode(if dark { 2 } else { 3 });
            }
            if let Some(f) = GetProcAddress(ux, PCSTR(136 as *const u8)) {
                let flush: extern "system" fn() = std::mem::transmute(f);
                flush();
            }
        }
    }
}

pub fn dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

fn brush(slot: &AtomicIsize, color: COLORREF) -> HBRUSH {
    let v = slot.load(Ordering::Relaxed);
    if v != 0 {
        return HBRUSH(v as *mut c_void);
    }
    let b = unsafe { CreateSolidBrush(color) };
    slot.store(b.0 as isize, Ordering::Relaxed);
    b
}

pub fn bg_brush() -> HBRUSH {
    brush(&BG_BRUSH, BG)
}
pub fn field_brush() -> HBRUSH {
    brush(&FIELD_BRUSH, FIELD)
}
fn hot_brush() -> HBRUSH {
    brush(&HOT_BRUSH, HOT)
}
fn border_brush() -> HBRUSH {
    brush(&BORDER_BRUSH, BORDER)
}

fn set_theme(h: HWND, name: Option<&str>) {
    let w = name.map(to_wide);
    unsafe {
        let _ = SetWindowTheme(h, w.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()), PCWSTR::null());
    }
}

/// Dark or light title bar for a top-level window.
pub fn window(hwnd: HWND) {
    let on = BOOL(dark() as i32);
    unsafe {
        // DWMWA_USE_IMMERSIVE_DARK_MODE = 20
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &on as *const BOOL as *const c_void, 4);
        // uxtheme ordinal 133: AllowDarkModeForWindow
        if let Ok(ux) = LoadLibraryW(windows::core::w!("uxtheme.dll")) {
            if let Some(f) = GetProcAddress(ux, PCSTR(133 as *const u8)) {
                let allow: extern "system" fn(HWND, BOOL) -> BOOL = std::mem::transmute(f);
                let _ = allow(hwnd, on);
            }
        }
    }
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Themes one child control for the current mode.
pub fn control(h: HWND) {
    let d = dark();
    let class = class_of(h).to_ascii_lowercase();
    unsafe {
        match class.as_str() {
            "button" => {
                let kind = GetWindowLongW(h, GWL_STYLE) as u32 & 0xF;
                set_theme(h, d.then_some("DarkMode_Explorer"));
                if matches!(kind, 2 | 3 | 4 | 5 | 6 | 7 | 9) {
                    let _ = SetWindowSubclass(h, Some(button_proc), 1, 0);
                }
            }
            "edit" => {
                // Multi-line edits have scroll bars, which only the Explorer theme darkens.
                let multi = GetWindowLongW(h, GWL_STYLE) as u32 & 0x4 != 0;
                set_theme(h, d.then_some(if multi { "DarkMode_Explorer" } else { "DarkMode_CFD" }));
            }
            "combobox" => set_theme(h, d.then_some("DarkMode_CFD")),
            "listbox" | "scrollbar" => set_theme(h, d.then_some("DarkMode_Explorer")),
            "syslistview32" => {
                let (bk, fg) = if d { (FIELD.0, TEXT.0) } else { (CLR_DEFAULT, CLR_DEFAULT) };
                SendMessageW(h, 0x1001, None, Some(LPARAM(bk as isize))); // LVM_SETBKCOLOR
                SendMessageW(h, 0x1026, None, Some(LPARAM(bk as isize))); // LVM_SETTEXTBKCOLOR
                SendMessageW(h, 0x1024, None, Some(LPARAM(fg as isize))); // LVM_SETTEXTCOLOR
                if !d {
                    SendMessageW(h, 0x1001, None, Some(LPARAM(0x00FF_FFFF & windows::Win32::Graphics::Gdi::GetSysColor(windows::Win32::Graphics::Gdi::COLOR_WINDOW) as isize)));
                    SendMessageW(h, 0x1026, None, Some(LPARAM(0x00FF_FFFF & windows::Win32::Graphics::Gdi::GetSysColor(windows::Win32::Graphics::Gdi::COLOR_WINDOW) as isize)));
                    SendMessageW(h, 0x1024, None, Some(LPARAM(windows::Win32::Graphics::Gdi::GetSysColor(windows::Win32::Graphics::Gdi::COLOR_WINDOWTEXT) as isize)));
                }
                set_theme(h, d.then_some("DarkMode_Explorer"));
                let header = HWND(SendMessageW(h, 0x101F, None, None).0 as *mut c_void); // LVM_GETHEADER
                if !header.is_invalid() {
                    set_theme(header, d.then_some("DarkMode_ItemsView"));
                }
            }
            "systreeview32" => {
                let (bk, fg) = if d { (FIELD.0 as isize, TEXT.0 as isize) } else { (-1, -1) };
                SendMessageW(h, 0x111D, None, Some(LPARAM(bk))); // TVM_SETBKCOLOR
                SendMessageW(h, 0x111E, None, Some(LPARAM(fg))); // TVM_SETTEXTCOLOR
                SendMessageW(h, 0x1128, None, Some(LPARAM(if d { BORDER.0 as isize } else { CLR_DEFAULT as isize }))); // TVM_SETLINECOLOR
                set_theme(h, d.then_some("DarkMode_Explorer"));
            }
            "toolbarwindow32" => {
                // The divider above the toolbar is a light 2-pixel line; drop it in dark mode.
                let style = GetWindowLongW(h, GWL_STYLE) as u32;
                let want = if d { style | 0x40 /* CCS_NODIVIDER */ } else { style & !0x40 };
                if want != style {
                    windows::Win32::UI::WindowsAndMessaging::SetWindowLongW(h, GWL_STYLE, want as i32);
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                        h, None, 0, 0, 0, 0,
                        windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                            | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER | windows::Win32::UI::WindowsAndMessaging::SWP_FRAMECHANGED,
                    );
                }
            }
            "msctls_progress32" => {
                // The themed progress bar has no dark version: draw it classic, in dark colours.
                if d {
                    let empty = to_wide("");
                    let _ = SetWindowTheme(h, PCWSTR(empty.as_ptr()), PCWSTR(empty.as_ptr()));
                    SendMessageW(h, 0x2001 /* PBM_SETBKCOLOR */, None, Some(LPARAM(FIELD.0 as isize)));
                    SendMessageW(h, 0x0409 /* PBM_SETBARCOLOR */, None, Some(LPARAM(rgb(0, 120, 212).0 as isize)));
                } else {
                    set_theme(h, None);
                }
            }
            "msctls_statusbar32" => {
                let _ = SetWindowSubclass(h, Some(status_proc), 2, 0);
            }
            _ => {}
        }
        let _ = InvalidateRect(Some(h), None, true);
    }
}

unsafe extern "system" fn enum_child(h: HWND, _l: LPARAM) -> BOOL {
    control(h);
    BOOL(1)
}

/// Themes every child of `parent` (recursively) and repaints the window.
pub fn apply_children(parent: HWND) {
    unsafe {
        let _ = EnumChildWindows(Some(parent), Some(enum_child), LPARAM(0));
    }
}

/// Re-themes a whole window after the mode changed.
pub fn refresh(hwnd: HWND) {
    window(hwnd);
    apply_children(hwnd);
    unsafe {
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN);
        let _ = windows::Win32::UI::WindowsAndMessaging::DrawMenuBar(hwnd);
    }
}

/// WM_CTLCOLOR* handling for windows that host controls.
pub fn ctl_color(msg: u32, wparam: WPARAM) -> Option<LRESULT> {
    if !dark() {
        return None;
    }
    let hdc = HDC(wparam.0 as *mut c_void);
    unsafe {
        match msg {
            // WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX
            0x0133 | 0x0134 => {
                SetTextColor(hdc, TEXT);
                SetBkColor(hdc, FIELD);
                Some(LRESULT(field_brush().0 as isize))
            }
            // WM_CTLCOLORBTN, WM_CTLCOLORDLG, WM_CTLCOLORSTATIC
            0x0135 | 0x0136 | 0x0138 => {
                SetTextColor(hdc, TEXT);
                SetBkColor(hdc, BG);
                Some(LRESULT(bg_brush().0 as isize))
            }
            _ => None,
        }
    }
}

/// WM_ERASEBKGND for a window background.
pub fn erase(hwnd: HWND, wparam: WPARAM) -> Option<LRESULT> {
    if !dark() {
        return None;
    }
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        FillRect(HDC(wparam.0 as *mut c_void), &rc, bg_brush());
    }
    Some(LRESULT(1))
}

/// Every window is mirrored in Hebrew, and a mirrored DC already reads right to left
/// (DT_RTLREADING there would switch it back), so no extra flag is needed.
fn text_flags() -> DRAW_TEXT_FORMAT {
    DRAW_TEXT_FORMAT(0)
}

// ---------------------------------------------------------------------------
// Check boxes, radio buttons and group boxes
// ---------------------------------------------------------------------------

const HOT_PROP: windows::core::PCWSTR = windows::core::w!("StratumHot");

unsafe extern "system" fn button_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _r: usize) -> LRESULT {
    if !dark() {
        return DefSubclassProc(h, msg, wp, lp);
    }
    match msg {
        WM_PAINT => {
            paint_button(h);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            if windows::Win32::UI::WindowsAndMessaging::GetPropW(h, HOT_PROP).is_invalid() {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetPropW(h, HOT_PROP, Some(windows::Win32::Foundation::HANDLE(1 as *mut c_void)));
                let mut tme = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>() as u32,
                    dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut tme);
                let _ = InvalidateRect(Some(h), None, false);
            }
            DefSubclassProc(h, msg, wp, lp)
        }
        WM_MOUSELEAVE => {
            let _ = windows::Win32::UI::WindowsAndMessaging::RemovePropW(h, HOT_PROP);
            let _ = InvalidateRect(Some(h), None, false);
            DefSubclassProc(h, msg, wp, lp)
        }
        // The button draws itself directly on these; repaint ours over it.
        0x00F1 /* BM_SETCHECK */ | 0x00F3 /* BM_SETSTATE */ | 0x00F4 /* BM_SETSTYLE */ | WM_SETTEXT
        | WM_ENABLE | WM_SETFOCUS | WM_KILLFOCUS | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK
        | WM_KEYDOWN | WM_KEYUP | WM_UPDATEUISTATE | WM_CAPTURECHANGED => {
            let r = DefSubclassProc(h, msg, wp, lp);
            let _ = InvalidateRect(Some(h), None, false);
            r
        }
        _ => DefSubclassProc(h, msg, wp, lp),
    }
}

unsafe fn paint_button(h: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(h, &mut ps);
    let mut rc = RECT::default();
    let _ = GetClientRect(h, &mut rc);
    FillRect(hdc, &rc, bg_brush());
    let font = HFONT(SendMessageW(h, WM_GETFONT, None, None).0 as *mut c_void);
    let old = SelectObject(hdc, HGDIOBJ(font.0));
    SetBkMode(hdc, TRANSPARENT);
    let enabled = IsWindowEnabled(h).as_bool();
    SetTextColor(hdc, if enabled { TEXT } else { DIM });
    let style = GetWindowLongW(h, GWL_STYLE) as u32;
    let kind = style & 0xF;
    let mut text = to_wide(&get_text(h));
    text.pop();
    let ui = SendMessageW(h, 0x0129 /* WM_QUERYUISTATE */, None, None).0 as u32;
    let prefix = if ui & 0x2 != 0 { DT_HIDEPREFIX } else { DRAW_TEXT_FORMAT(0) };

    if kind == 7 {
        // Group box: frame from the middle of the caption down, caption on top of it.
        let mut tr = RECT { left: 0, top: 0, right: rc.right, bottom: rc.bottom };
        DrawTextW(hdc, &mut text, &mut tr, DT_SINGLELINE | DT_CALCRECT | prefix | text_flags());
        let th = tr.bottom - tr.top;
        let frame = RECT { left: 0, top: th / 2, right: rc.right, bottom: rc.bottom };
        FrameRect(hdc, &frame, border_brush());
        let mut cap = RECT { left: sc(6), top: 0, right: sc(6) + (tr.right - tr.left) + sc(4), bottom: th };
        FillRect(hdc, &cap, bg_brush());
        cap.left += sc(2);
        DrawTextW(hdc, &mut text, &mut cap, DT_SINGLELINE | DT_LEFT | prefix | text_flags());
    } else {
        let radio = kind == 4 || kind == 9;
        let part = if radio { 2 } else { 3 }; // BP_RADIOBUTTON / BP_CHECKBOX
        let checked = SendMessageW(h, BM_GETCHECK, None, None).0 == 1;
        let state = SendMessageW(h, BM_GETSTATE, None, None).0 as u32;
        let pressed = state & 0x4 != 0;
        let hot = !windows::Win32::UI::WindowsAndMessaging::GetPropW(h, HOT_PROP).is_invalid();
        let sid = if checked { 5 } else { 1 } + if !enabled { 3 } else if pressed { 2 } else if hot { 1 } else { 0 };
        let theme = OpenThemeData(Some(h), windows::core::w!("Button"));
        let mut sz = SIZE { cx: sc(13), cy: sc(13) };
        if !theme.is_invalid() {
            if let Ok(s) = GetThemePartSize(theme, Some(hdc), part, sid, None, TS_DRAW) {
                sz = s;
            }
        }
        let gy = (rc.bottom - sz.cy) / 2;
        let glyph = RECT { left: 0, top: gy, right: sz.cx, bottom: gy + sz.cy };
        if !theme.is_invalid() {
            let _ = DrawThemeBackground(theme, hdc, part, sid, &glyph, None);
            let _ = CloseThemeData(theme);
        }
        let left = sz.cx + sc(5);
        let multi = style & 0x2000 != 0 || text.contains(&('\n' as u16));
        let mut tr = RECT { left, top: 0, right: rc.right, bottom: rc.bottom };
        if multi {
            let mut calc = tr;
            DrawTextW(hdc, &mut text, &mut calc, DT_WORDBREAK | DT_CALCRECT | prefix | text_flags());
            let hgt = calc.bottom - calc.top;
            tr.top = (rc.bottom - hgt) / 2;
            tr.bottom = tr.top + hgt;
            DrawTextW(hdc, &mut text, &mut tr, DT_WORDBREAK | prefix | text_flags());
        } else {
            DrawTextW(hdc, &mut text, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | prefix | text_flags());
        }
        if GetFocus() == h && ui & 0x1 == 0 {
            let mut fr = RECT { left, top: 0, right: rc.right, bottom: rc.bottom };
            DrawTextW(hdc, &mut text, &mut fr, DT_CALCRECT | if multi { DT_WORDBREAK } else { DT_SINGLELINE } | prefix | text_flags());
            let hgt = fr.bottom - fr.top;
            fr.top = (rc.bottom - hgt) / 2 - 1;
            fr.bottom = fr.top + hgt + 2;
            fr.left -= 1;
            fr.right = (fr.right + 1).min(rc.right);
            let _ = DrawFocusRect(hdc, &fr);
        }
    }
    SelectObject(hdc, old);
    let _ = EndPaint(h, &ps);
}

// ---------------------------------------------------------------------------
// Status bar
// ---------------------------------------------------------------------------

unsafe extern "system" fn status_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _r: usize) -> LRESULT {
    if !dark() {
        return DefSubclassProc(h, msg, wp, lp);
    }
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(h, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(h, &mut rc);
            FillRect(hdc, &rc, bg_brush());
            let pen = CreatePen(PS_SOLID, 1, BORDER);
            let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
            let _ = MoveToEx(hdc, 0, 0, None);
            let _ = LineTo(hdc, rc.right, 0);
            let font = HFONT(SendMessageW(h, WM_GETFONT, None, None).0 as *mut c_void);
            let old_font = SelectObject(hdc, HGDIOBJ(font.0));
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, TEXT);
            let parts = SendMessageW(h, 0x0406 /* SB_GETPARTS */, Some(WPARAM(0)), None).0.max(0) as usize;
            for i in 0..parts {
                let mut pr = RECT::default();
                SendMessageW(h, 0x040A /* SB_GETRECT */, Some(WPARAM(i)), Some(LPARAM(&mut pr as *mut RECT as isize)));
                let mut x = pr.left + sc(4);
                let icon = SendMessageW(h, 0x0414 /* SB_GETICON */, Some(WPARAM(i)), None).0;
                if icon != 0 {
                    let s = sc(16);
                    let _ = windows::Win32::UI::WindowsAndMessaging::DrawIconEx(
                        hdc, x, pr.top + (pr.bottom - pr.top - s) / 2,
                        windows::Win32::UI::WindowsAndMessaging::HICON(icon as *mut c_void), s, s, 0, None,
                        windows::Win32::UI::WindowsAndMessaging::DI_NORMAL,
                    );
                    x += s + sc(4);
                }
                let len = (SendMessageW(h, 0x040C /* SB_GETTEXTLENGTHW */, Some(WPARAM(i)), None).0 & 0xFFFF) as usize;
                if len > 0 {
                    let mut buf = vec![0u16; len + 1];
                    SendMessageW(h, 0x040D /* SB_GETTEXTW */, Some(WPARAM(i)), Some(LPARAM(buf.as_mut_ptr() as isize)));
                    buf.truncate(len);
                    let mut tr = RECT { left: x, top: pr.top, right: pr.right - sc(4), bottom: pr.bottom };
                    DrawTextW(hdc, &mut buf, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | text_flags());
                }
                if i + 1 < parts {
                    let _ = MoveToEx(hdc, pr.right, pr.top + sc(3), None);
                    let _ = LineTo(hdc, pr.right, pr.bottom - sc(3));
                }
            }
            SelectObject(hdc, old_font);
            SelectObject(hdc, old_pen);
            let _ = DeleteObject(HGDIOBJ(pen.0));
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        _ => DefSubclassProc(h, msg, wp, lp),
    }
}

// ---------------------------------------------------------------------------
// Toolbar (NM_CUSTOMDRAW sent to the parent)
// ---------------------------------------------------------------------------

pub unsafe fn toolbar_custom_draw(lparam: LPARAM) -> LRESULT {
    if !dark() {
        return LRESULT(CDRF_DODEFAULT as isize);
    }
    let cd = &mut *(lparam.0 as *mut NMTBCUSTOMDRAW);
    match cd.nmcd.dwDrawStage {
        CDDS_PREPAINT => {
            FillRect(cd.nmcd.hdc, &cd.nmcd.rc, bg_brush());
            LRESULT(CDRF_NOTIFYITEMDRAW as isize)
        }
        CDDS_ITEMPREPAINT => {
            let st = cd.nmcd.uItemState;
            if st.0 & (CDIS_HOT.0 | CDIS_SELECTED.0) != 0 {
                FillRect(cd.nmcd.hdc, &cd.nmcd.rc, hot_brush());
            }
            cd.clrText = TEXT;
            cd.clrTextHighlight = TEXT;
            cd.clrBtnFace = BG;
            cd.clrHighlightHotTrack = HOT;
            cd.nStringBkMode = TRANSPARENT.0 as i32;
            LRESULT((TBCDRF_USECDCOLORS | TBCDRF_NOBACKGROUND | TBCDRF_NOEDGES) as isize)
        }
        _ => LRESULT(CDRF_DODEFAULT as isize),
    }
}

#[allow(dead_code)]
fn _unused(_: &NMCUSTOMDRAW) {}

// ---------------------------------------------------------------------------
// Menu bar (undocumented UAH messages, as used by Notepad++ and others)
// ---------------------------------------------------------------------------

#[repr(C)]
struct UahMenu {
    hmenu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    hdc: HDC,
    flags: u32,
}

#[repr(C)]
struct UahMenuItem {
    position: i32,
    metrics: [u32; 8],
    popup: [u32; 5],
}

#[repr(C)]
struct UahDrawMenuItem {
    dis: DRAWITEMSTRUCT,
    um: UahMenu,
    umi: UahMenuItem,
}

fn menu_bar_rect(hwnd: HWND) -> RECT {
    unsafe {
        let mut mbi = MENUBARINFO { cbSize: std::mem::size_of::<MENUBARINFO>() as u32, ..Default::default() };
        let _ = GetMenuBarInfo(hwnd, OBJID_MENU, 0, &mut mbi);
        let mut wr = RECT::default();
        let _ = GetWindowRect(hwnd, &mut wr);
        let mut r = mbi.rcBar;
        r.top -= wr.top;
        r.bottom -= wr.top;
        r.left = 0;
        r.right = wr.right - wr.left;
        r
    }
}

/// Paints the 1-pixel light line Windows draws under the menu bar.
unsafe fn paint_menu_line(hwnd: HWND) {
    let mut cr = RECT::default();
    let _ = GetClientRect(hwnd, &mut cr);
    let mut pts = [POINT { x: 0, y: 0 }];
    MapWindowPoints(Some(hwnd), None, &mut pts);
    let mut wr = RECT::default();
    let _ = GetWindowRect(hwnd, &mut wr);
    let y = pts[0].y - wr.top;
    let line = RECT { left: 0, top: y - 1, right: wr.right - wr.left, bottom: y };
    let hdc = GetWindowDC(Some(hwnd));
    FillRect(hdc, &line, bg_brush());
    ReleaseDC(Some(hwnd), hdc);
}

/// Handles the menu-bar paint messages of a top-level window in dark mode.
/// Returns `Some` when the message was fully handled.
pub unsafe fn menu_bar_msg(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if !dark() {
        return None;
    }
    match msg {
        0x0091 => {
            // WM_UAHDRAWMENU
            let um = &*(lparam.0 as *const UahMenu);
            let r = menu_bar_rect(hwnd);
            FillRect(um.hdc, &r, bg_brush());
            Some(LRESULT(1))
        }
        0x0092 => {
            // WM_UAHDRAWMENUITEM
            let d = &mut *(lparam.0 as *mut UahDrawMenuItem);
            let mut buf = [0u16; 256];
            let n = GetMenuStringW(d.um.hmenu, d.umi.position as u32, Some(&mut buf), MF_BYPOSITION);
            let mut text: Vec<u16> = buf[..n.max(0) as usize].to_vec();
            let st = d.dis.itemState.0;
            let hot = st & (0x0040 /* ODS_HOTLIGHT */ | 0x0001 /* ODS_SELECTED */) != 0;
            FillRect(d.um.hdc, &d.dis.rcItem, if hot { hot_brush() } else { bg_brush() });
            SetBkMode(d.um.hdc, TRANSPARENT);
            let disabled = st & (0x0004 | 0x0002) != 0;
            SetTextColor(d.um.hdc, if disabled { DIM } else { TEXT });
            let prefix = if st & 0x0100 /* ODS_NOACCEL */ != 0 { DT_HIDEPREFIX } else { DRAW_TEXT_FORMAT(0) };
            let mut rc = d.dis.rcItem;
            DrawTextW(d.um.hdc, &mut text, &mut rc, DT_CENTER | DT_SINGLELINE | DT_VCENTER | prefix | text_flags());
            Some(LRESULT(1))
        }
        0x0085 | 0x0086 => {
            // WM_NCPAINT, WM_NCACTIVATE: let Windows paint, then cover the light line.
            let r = windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam);
            paint_menu_line(hwnd);
            Some(r)
        }
        _ => None,
    }
}

#[allow(dead_code)]
fn _keep(_: HDC) {
    let _ = unsafe { GetDC(None) };
}

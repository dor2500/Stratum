//! Native Win32 modal dialogs (WinRAR-style Archive Creation, Extraction, Password, Info,
//! Comment, Find, Wizard, Confirm Replace, Progress, and File/Folder Pickers).

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use stratum_core::{
    Archive, ArchiveKind, CreateFormat, CreateOptions, Level, OverwriteMode, Progress,
    ReplaceDecision,
};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetStockObject, COLOR_BTNFACE, DEFAULT_GUI_FONT, HBRUSH, HFONT, HGDIOBJ,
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
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetMessageW, GetWindowTextLengthW, GetWindowTextW, IsDialogMessageW, MessageBoxW,
    PostMessageW, RegisterClassExW, SendMessageW, SetWindowLongPtrW, SetWindowTextW,
    ShowWindow, TranslateMessage, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_AUTORADIOBUTTON,
    BS_DEFPUSHBUTTON, BS_GROUPBOX, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
    CBS_DROPDOWN, CBS_DROPDOWNLIST, ES_AUTOHSCROLL, ES_MULTILINE, ES_PASSWORD, ES_WANTRETURN,
    GWLP_USERDATA, HMENU, IDOK, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK,
    MB_YESNO, MSG, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_SETFONT, WNDCLASSEXW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_DLGMODALFRAME, WS_GROUP, WS_HSCROLL, WS_POPUP,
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

pub fn gui_font() -> HFONT {
    unsafe { HFONT(GetStockObject(DEFAULT_GUI_FONT).0) }
}

fn set_font(hwnd: HWND, font: HFONT) {
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    }
}

fn ctrl(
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
    let wt = to_wide(text);
    unsafe {
        let hwnd = CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(ex_style),
            PCWSTR(wc.as_ptr()),
            PCWSTR(wt.as_ptr()),
            windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(style | WS_CHILD.0 | WS_VISIBLE.0),
            x,
            y,
            w,
            h,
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

trait ModalHandler {
    fn on_command(&mut self, hwnd: HWND, id: u16, code: u16) -> bool;
    fn done(&self) -> bool;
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
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn run_modal(parent: HWND, title: &str, w: i32, h: i32, build: impl FnOnce(HWND, HFONT) -> Box<dyn ModalHandler>) {
    register_dialog_class();
    let cls = to_wide("StratumDialogWnd");
    let wt = to_wide(title);
    let mut pr = RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(parent, &mut pr);
    }
    let x = pr.left + ((pr.right - pr.left) - w) / 2;
    let y = pr.top + ((pr.bottom - pr.top) - h) / 2;

    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            PCWSTR(cls.as_ptr()),
            PCWSTR(wt.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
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

pub fn msg_info(parent: HWND, title: &str, text: &str) {
    let t = to_wide(title);
    let m = to_wide(text);
    unsafe {
        MessageBoxW(Some(parent), PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | MB_ICONINFORMATION);
    }
}

pub fn msg_err(parent: HWND, title: &str, text: &str) {
    let t = to_wide(title);
    let m = to_wide(text);
    unsafe {
        MessageBoxW(Some(parent), PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | MB_ICONERROR);
    }
}

pub fn msg_confirm(parent: HWND, title: &str, text: &str) -> bool {
    let t = to_wide(title);
    let m = to_wide(text);
    unsafe {
        MessageBoxW(Some(parent), PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_YESNO | MB_ICONWARNING) == IDYES
    }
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
        let wt = to_wide(title);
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
        let n1 = to_wide("Archives");
        let s1 = to_wide("*.zip;*.7z;*.rar;*.tar;*.gz;*.tgz;*.bz2;*.tbz2;*.xz;*.txz;*.001;*.jar;*.cbz;*.cbr");
        let n2 = to_wide("All files");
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
        let wt = to_wide(title);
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
                        windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.edit), None, true);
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

    let prompt = subtitle.unwrap_or("Enter password for:");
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
}

pub fn ask_create(parent: HWND, suggested_path: &Path) -> Option<CreateRequest> {
    struct State {
        hwnd: HWND,
        path_edit: HWND,
        fmt_radios: [HWND; 5],
        level_combo: HWND,
        vol_combo: HWND,
        pw_edit: HWND,
        enc_names_chk: HWND,
        solid_chk: HWND,
        excl_edit: HWND,
        done: bool,
        out: std::rc::Rc<std::cell::RefCell<Option<CreateRequest>>>,
    }

    impl State {
        fn selected_format(&self) -> CreateFormat {
            for (i, &r) in self.fmt_radios.iter().enumerate() {
                if unsafe { SendMessageW(r, BM_GETCHECK, None, None).0 == 1 } {
                    return CreateFormat::ALL[i];
                }
            }
            CreateFormat::Zip
        }

        fn sync_format(&self) {
            let fmt = self.selected_format();
            let mut cur = get_text(self.path_edit);
            for ext in [".tar.gz", ".tar.xz", ".zip", ".7z", ".tar"] {
                if cur.to_ascii_lowercase().ends_with(ext) {
                    let stem = &cur[..cur.len() - ext.len()];
                    cur = format!("{stem}{}", fmt.extension());
                    set_text(self.path_edit, &cur);
                    break;
                }
            }
            unsafe {
                let _ = EnableWindow(self.pw_edit, fmt.supports_password());
                let _ = EnableWindow(self.enc_names_chk, fmt.supports_encrypted_names());
                let _ = EnableWindow(self.solid_chk, fmt.supports_solid());
                let _ = EnableWindow(self.level_combo, fmt.supports_level());
            }
        }
    }

    impl ModalHandler for State {
        fn on_command(&mut self, _hwnd: HWND, id: u16, _code: u16) -> bool {
            match id {
                1 => {
                    let path = PathBuf::from(get_text(self.path_edit).trim());
                    if path.as_os_str().is_empty() {
                        msg_err(self.hwnd, "Stratum", "Please enter an archive path.");
                        return true;
                    }
                    let fmt = self.selected_format();
                    let lvl_idx = unsafe { SendMessageW(self.level_combo, CB_GETCURSEL, None, None).0 } as usize;
                    let level = Level::ALL.get(lvl_idx).copied().unwrap_or(Level::Normal);

                    let vol_text = get_text(self.vol_combo);
                    let volume_size = parse_volume_size(&vol_text);
                    let pw = get_text(self.pw_edit);
                    let password = if pw.is_empty() || !fmt.supports_password() {
                        None
                    } else {
                        Some(pw)
                    };
                    let encrypt_names = fmt.supports_encrypted_names()
                        && unsafe { SendMessageW(self.enc_names_chk, BM_GETCHECK, None, None).0 == 1 };
                    let solid = fmt.supports_solid()
                        && unsafe { SendMessageW(self.solid_chk, BM_GETCHECK, None, None).0 == 1 };
                    let exclude = stratum_core::mask::parse_list(&get_text(self.excl_edit));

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
                            comment: None,
                        },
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
                    }
                    true
                }
                110..=114 => {
                    self.sync_format();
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

    run_modal(parent, "Archive name and parameters", 490, 360, |hwnd, font| {
        ctrl(hwnd, "STATIC", "Archive name:", 0, 0, 14, 12, 120, 18, 100, font);
        let path_edit = ctrl(
            hwnd,
            "EDIT",
            &suggested,
            WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
            0,
            14,
            32,
            365,
            23,
            101,
            font,
        );
        ctrl(hwnd, "BUTTON", "Browse...", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 386, 31, 80, 25, 102, font);

        // Archive format group
        ctrl(hwnd, "BUTTON", "Archive format", BS_GROUPBOX as u32, 0, 14, 66, 220, 125, 109, font);
        let mut fmt_radios = [HWND::default(); 5];
        for (i, fmt) in CreateFormat::ALL.iter().enumerate() {
            let group = if i == 0 { WS_GROUP.0 } else { 0 };
            let r = ctrl(
                hwnd,
                "BUTTON",
                fmt.display_name(),
                BS_AUTORADIOBUTTON as u32 | WS_TABSTOP.0 | group,
                0,
                28 + (i as i32 / 3) * 100,
                88 + (i as i32 % 3) * 26,
                90,
                22,
                110 + i as u16,
                font,
            );
            fmt_radios[i] = r;
        }
        unsafe {
            SendMessageW(fmt_radios[0], BM_SETCHECK, Some(WPARAM(1)), None);
        }

        // Compression & Split group
        ctrl(hwnd, "BUTTON", "Compression", BS_GROUPBOX as u32, 0, 246, 66, 220, 125, 120, font);
        ctrl(hwnd, "STATIC", "Compression method:", 0, 0, 258, 86, 150, 18, 121, font);
        let level_combo = ctrl(
            hwnd,
            "COMBOBOX",
            "",
            CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0,
            0,
            258,
            105,
            194,
            140,
            122,
            font,
        );
        for lvl in Level::ALL {
            let wl = to_wide(lvl.display_name());
            unsafe {
                SendMessageW(level_combo, CB_ADDSTRING, None, Some(LPARAM(wl.as_ptr() as isize)));
            }
        }
        unsafe {
            SendMessageW(level_combo, CB_SETCURSEL, Some(WPARAM(3)), None); // Normal
        }

        ctrl(hwnd, "STATIC", "Split to volumes, size:", 0, 0, 258, 136, 150, 18, 123, font);
        let vol_combo = ctrl(
            hwnd,
            "COMBOBOX",
            "",
            CBS_DROPDOWN as u32 | WS_TABSTOP.0 | WS_VSCROLL.0,
            0,
            258,
            155,
            194,
            120,
            124,
            font,
        );
        for v in ["", "10 MB", "100 MB", "700 MB", "4096 MB"] {
            let wv = to_wide(v);
            unsafe {
                SendMessageW(vol_combo, CB_ADDSTRING, None, Some(LPARAM(wv.as_ptr() as isize)));
            }
        }

        // Security & options
        ctrl(hwnd, "BUTTON", "Password / Options", BS_GROUPBOX as u32, 0, 14, 200, 452, 82, 130, font);
        ctrl(hwnd, "STATIC", "Password:", 0, 0, 26, 222, 70, 18, 131, font);
        let pw_edit = ctrl(
            hwnd,
            "EDIT",
            "",
            WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32 | ES_PASSWORD as u32,
            0,
            98,
            219,
            160,
            22,
            132,
            font,
        );
        let enc_names_chk = ctrl(
            hwnd,
            "BUTTON",
            "Encrypt file names (7Z)",
            BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
            0,
            272,
            220,
            175,
            20,
            133,
            font,
        );
        let solid_chk = ctrl(
            hwnd,
            "BUTTON",
            "Create solid archive (7Z)",
            BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
            0,
            272,
            246,
            175,
            20,
            134,
            font,
        );
        ctrl(hwnd, "STATIC", "Exclude files:", 0, 0, 26, 250, 70, 18, 135, font);
        let excl_edit = ctrl(
            hwnd,
            "EDIT",
            "",
            WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
            0,
            98,
            247,
            160,
            22,
            136,
            font,
        );

        ctrl(hwnd, "BUTTON", "OK", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 0, 296, 294, 80, 26, 1, font);
        ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 386, 294, 80, 26, 2, font);

        let st = State {
            hwnd,
            path_edit,
            fmt_radios,
            level_combo,
            vol_combo,
            pw_edit,
            enc_names_chk,
            solid_chk,
            excl_edit,
            done: false,
            out: out_ref,
        };
        st.sync_format();
        Box::new(st)
    });

    let res = out.borrow_mut().take();
    res
}

fn parse_volume_size(s: &str) -> u64 {
    let t = s.trim().to_ascii_uppercase();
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
}

pub fn ask_extract(parent: HWND, suggested_dest: &Path) -> Option<ExtractRequest> {
    struct State {
        hwnd: HWND,
        dest_edit: HWND,
        radios: [HWND; 4],
        open_chk: HWND,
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
                    *self.out.borrow_mut() = Some(ExtractRequest {
                        dest,
                        overwrite,
                        open_folder,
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

    run_modal(parent, "Extraction path and options", 440, 275, |hwnd, font| {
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

        ctrl(hwnd, "BUTTON", "OK", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 0, 246, 208, 80, 26, 1, font);
        ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 336, 208, 80, 26, 2, font);

        Box::new(State {
            hwnd,
            dest_edit,
            radios,
            open_chk,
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
    let text = format!(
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
        if info.solid { "Yes" } else { "No" },
        if info.encrypted_headers { "Yes" } else { "No" },
        info.comment.as_deref().unwrap_or("(none)")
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

pub fn ask_rename(parent: HWND, old_name: &str) -> Option<String> {
    struct State {
        edit: HWND,
        done: bool,
        out: std::rc::Rc<std::cell::RefCell<Option<String>>>,
    }
    impl ModalHandler for State {
        fn on_command(&mut self, _hwnd: HWND, id: u16, _code: u16) -> bool {
            match id {
                1 => {
                    let s = get_text(self.edit).trim().to_string();
                    if !s.is_empty() {
                        *self.out.borrow_mut() = Some(s);
                    }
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
    run_modal(parent, "Rename", 360, 140, |hwnd, font| {
        ctrl(hwnd, "STATIC", "New name:", 0, 0, 14, 12, 120, 18, 100, font);
        let edit = ctrl(
            hwnd,
            "EDIT",
            old_name,
            WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
            0,
            14,
            32,
            316,
            23,
            101,
            font,
        );
        ctrl(hwnd, "BUTTON", "OK", BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0, 0, 160, 68, 80, 26, 1, font);
        ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 250, 68, 80, 26, 2, font);
        unsafe {
            let _ = SetFocus(Some(edit));
        }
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
        .unwrap_or_else(|| "unknown".into());
    let msg = format!(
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
    pub bar: HWND,
    pub pause_btn: HWND,
    pub ctrl: Arc<SharedJobControl>,
}

pub fn create_progress_window(parent: HWND, title: &str, ctrl_arc: Arc<SharedJobControl>) -> ProgressWin {
    register_dialog_class();
    let cls = to_wide("StratumDialogWnd");
    let wt = to_wide(title);
    let mut pr = RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(parent, &mut pr);
    }
    let w = 420;
    let h = 155;
    let x = pr.left + ((pr.right - pr.left) - w) / 2;
    let y = pr.top + ((pr.bottom - pr.top) - h) / 2;

    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            PCWSTR(cls.as_ptr()),
            PCWSTR(wt.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_CLIPCHILDREN,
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
        let label = ctrl(hwnd, "STATIC", "Working...", 0, 0, 14, 14, 376, 20, 100, font);
        let pcls = String::from_utf16_lossy(PROGRESS_CLASSW.as_wide());
        let bar = ctrl(hwnd, &pcls, "", 0, 0, 14, 42, 376, 22, 101, font);
        SendMessageW(bar, PBM_SETRANGE32, Some(WPARAM(0)), Some(LPARAM(100)));
        SendMessageW(bar, PBM_SETPOS, Some(WPARAM(0)), None);

        let pause_btn = ctrl(hwnd, "BUTTON", "Pause", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 220, 78, 80, 26, 102, font);
        ctrl(hwnd, "BUTTON", "Cancel", BS_PUSHBUTTON as u32 | WS_TABSTOP.0, 0, 310, 78, 80, 26, 2, font);

        let _ = ShowWindow(hwnd, SW_SHOW);
        ProgressWin {
            hwnd,
            label,
            bar,
            pause_btn,
            ctrl: ctrl_arc,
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

#[allow(dead_code)]
fn _unused(_k: ArchiveKind, _r: RECT, _h: HGDIOBJ, _c: fn(HWND)) {
    let _ = GetClientRect;
}

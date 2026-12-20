//! Dialogs for the Tools, Favorites and Options menus: Find, Wizard, Settings, SFX options,
//! Convert archives, simple text input, list editing and About.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use stratum_core::tools::SfxConfig;
use stratum_core::{CreateFormat, Level};
use windows::core::PWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Controls::{
    LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVIF_PARAM, LVIF_TEXT, LVITEMW, LVM_DELETEALLITEMS,
    LVM_GETNEXTITEM, LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE,
    LVM_SETITEMTEXTW, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT, LVS_REPORT, LVS_SHOWSELALWAYS,
    LVS_SINGLESEL, NMHDR, NM_DBLCLK,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageW, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_AUTORADIOBUTTON, BS_DEFPUSHBUTTON,
    BS_GROUPBOX, BS_PUSHBUTTON, CBS_DROPDOWN, CBS_DROPDOWNLIST, CB_ADDSTRING, CB_GETCURSEL,
    CB_SETCURSEL, ES_AUTOHSCROLL, ES_MULTILINE, ES_PASSWORD, LBS_NOTIFY, LB_ADDSTRING,
    LB_DELETESTRING, LB_GETCOUNT, LB_GETCURSEL, LB_GETTEXT, LB_GETTEXTLEN, STM_SETICON, WS_BORDER,
    WS_EX_CLIENTEDGE, WS_GROUP, WS_TABSTOP, WS_VSCROLL, HICON,
};

use crate::dialogs::{
    ctrl, fmt_num, get_text, msg_err, pick_folder, pick_save_archive, run_modal, sc, set_text,
    to_wide, ModalHandler,
};

fn checked(h: HWND) -> bool {
    unsafe { SendMessageW(h, BM_GETCHECK, None, None).0 == 1 }
}

fn set_checked(h: HWND, on: bool) {
    unsafe {
        SendMessageW(h, BM_SETCHECK, Some(WPARAM(on as usize)), None);
    }
}

fn enable(h: HWND, on: bool) {
    unsafe {
        let _ = EnableWindow(h, on);
    }
}

fn combo_fill(h: HWND, items: &[&str], sel: usize) {
    for it in items {
        let w = to_wide(crate::i18n::t(it));
        unsafe {
            SendMessageW(h, CB_ADDSTRING, None, Some(LPARAM(w.as_ptr() as isize)));
        }
    }
    unsafe {
        SendMessageW(h, CB_SETCURSEL, Some(WPARAM(sel)), None);
    }
}

fn combo_sel(h: HWND) -> usize {
    unsafe { SendMessageW(h, CB_GETCURSEL, None, None).0.max(0) as usize }
}

const EDIT: u32 = WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32;
const BTN: u32 = BS_PUSHBUTTON as u32 | WS_TABSTOP.0;
const DEF: u32 = BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0;
const CHK: u32 = BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0;
const GRP: u32 = BS_GROUPBOX as u32;

pub fn lv_columns(lv: HWND, cols: &[(&str, i32)]) {
    for (i, (title, w)) in cols.iter().enumerate() {
        let mut t = to_wide(crate::i18n::t(title));
        let c = LVCOLUMNW {
            mask: LVCF_TEXT | LVCF_WIDTH,
            cx: sc(*w),
            pszText: PWSTR(t.as_mut_ptr()),
            ..Default::default()
        };
        unsafe {
            SendMessageW(lv, LVM_INSERTCOLUMNW, Some(WPARAM(i)), Some(LPARAM(&c as *const _ as isize)));
        }
    }
}

pub fn lv_row(lv: HWND, idx: usize, cells: &[&str]) {
    unsafe {
        let mut t0 = to_wide(cells[0]);
        let it = LVITEMW {
            mask: LVIF_TEXT | LVIF_PARAM,
            iItem: idx as i32,
            pszText: PWSTR(t0.as_mut_ptr()),
            lParam: LPARAM(idx as isize),
            ..Default::default()
        };
        let row = SendMessageW(lv, LVM_INSERTITEMW, None, Some(LPARAM(&it as *const _ as isize))).0;
        for (sub, cell) in cells.iter().enumerate().skip(1) {
            let mut t = to_wide(cell);
            let it = LVITEMW { iSubItem: sub as i32, pszText: PWSTR(t.as_mut_ptr()), ..Default::default() };
            SendMessageW(lv, LVM_SETITEMTEXTW, Some(WPARAM(row as usize)), Some(LPARAM(&it as *const _ as isize)));
        }
    }
}

fn lv_selected(lv: HWND) -> Option<usize> {
    let i = unsafe { SendMessageW(lv, LVM_GETNEXTITEM, Some(WPARAM(usize::MAX)), Some(LPARAM(2))).0 };
    (i >= 0).then_some(i as usize)
}

fn make_listview(parent: HWND, x: i32, y: i32, w: i32, h: i32, id: u16, single: bool) -> HWND {
    let style = WS_TABSTOP.0 | WS_BORDER.0 | LVS_REPORT | LVS_SHOWSELALWAYS | if single { LVS_SINGLESEL } else { 0 };
    let lv = ctrl(parent, "SysListView32", "", style, WS_EX_CLIENTEDGE.0, x, y, w, h, id, crate::dialogs::gui_font());
    unsafe {
        SendMessageW(lv, LVM_SETEXTENDEDLISTVIEWSTYLE, None, Some(LPARAM((LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize)));
    }
    lv
}

// ============================================================================
// Generic text input
// ============================================================================

/// One-line input box ("Select group", "New folder name", "Add to favorites", ...).
pub fn ask_text(parent: HWND, title: &str, label: &str, initial: &str) -> Option<String> {
    struct S {
        edit: HWND,
        done: bool,
        out: Rc<RefCell<Option<String>>>,
    }
    impl ModalHandler for S {
        fn on_command(&mut self, _h: HWND, id: u16, _c: u16) -> bool {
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
    let out = Rc::new(RefCell::new(None));
    let o = out.clone();
    run_modal(parent, title, 400, 150, |h, f| {
        ctrl(h, "STATIC", label, 0, 0, 14, 12, 360, 18, 100, f);
        let edit = ctrl(h, "EDIT", initial, EDIT, 0, 14, 34, 356, 24, 101, f);
        ctrl(h, "BUTTON", "OK", DEF, 0, 200, 72, 80, 26, 1, f);
        ctrl(h, "BUTTON", "Cancel", BTN, 0, 290, 72, 80, 26, 2, f);
        unsafe {
            let _ = SetFocus(Some(edit));
            SendMessageW(edit, 0x00B1, Some(WPARAM(0)), Some(LPARAM(-1))); // EM_SETSEL all
        }
        Box::new(S { edit, done: false, out: o })
    });
    let r = out.borrow_mut().take();
    r
}

/// WinRAR's "Enter password" dialog used while archiving: password, confirmation,
/// "Show password" and "Encrypt file names". Returns (password, encrypt_names);
/// an empty password means "no password".
pub fn ask_new_password(parent: HWND, names_supported: bool, names_on: bool) -> Option<(String, bool)> {
    struct S {
        hwnd: HWND,
        pw: HWND,
        pw2: HWND,
        show: HWND,
        names: HWND,
        done: bool,
        out: Rc<RefCell<Option<(String, bool)>>>,
    }
    impl ModalHandler for S {
        fn on_command(&mut self, _h: HWND, id: u16, _c: u16) -> bool {
            match id {
                1 => {
                    let a = get_text(self.pw);
                    let b = get_text(self.pw2);
                    if !checked(self.show) && a != b {
                        msg_err(self.hwnd, "Enter password", "The passwords do not match.");
                        return true;
                    }
                    *self.out.borrow_mut() = Some((a, checked(self.names)));
                    self.done = true;
                    true
                }
                2 => {
                    self.done = true;
                    true
                }
                103 => {
                    let show = checked(self.show);
                    unsafe {
                        SendMessageW(self.pw, 0x00CC, Some(WPARAM(if show { 0 } else { '\u{25CF}' as usize })), None); // EM_SETPASSWORDCHAR
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.pw), None, true);
                    }
                    enable(self.pw2, !show);
                    true
                }
                _ => false,
            }
        }
        fn done(&self) -> bool {
            self.done
        }
    }
    let out = Rc::new(RefCell::new(None));
    let o = out.clone();
    run_modal(parent, "Enter password", 400, 240, |h, f| {
        let pwstyle = EDIT | ES_PASSWORD as u32;
        ctrl(h, "STATIC", "&Enter password", 0, 0, 14, 12, 360, 18, 100, f);
        let pw = ctrl(h, "EDIT", "", pwstyle, 0, 14, 32, 356, 24, 101, f);
        ctrl(h, "STATIC", "&Reenter password for verification", 0, 0, 14, 64, 360, 18, 104, f);
        let pw2 = ctrl(h, "EDIT", "", pwstyle, 0, 14, 84, 356, 24, 102, f);
        let show = ctrl(h, "BUTTON", "&Show password", CHK, 0, 14, 118, 300, 22, 103, f);
        let names = ctrl(h, "BUTTON", "Encrypt file &names", CHK, 0, 14, 142, 300, 22, 105, f);
        set_checked(names, names_on && names_supported);
        enable(names, names_supported);
        ctrl(h, "BUTTON", "OK", DEF, 0, 200, 174, 80, 26, 1, f);
        ctrl(h, "BUTTON", "Cancel", BTN, 0, 290, 174, 80, 26, 2, f);
        unsafe {
            let _ = SetFocus(Some(pw));
        }
        Box::new(S { hwnd: h, pw, pw2, show, names, done: false, out: o })
    });
    let r = out.borrow_mut().take();
    r
}

// ============================================================================
// Find files
// ============================================================================

#[derive(Clone)]
pub struct FindHit {
    pub path: String,
    pub size: u64,
    pub modified: String,
}

pub type Searcher = Box<dyn Fn(&str, &str, bool, bool) -> Vec<FindHit>>;

/// "Find files": name masks, optional text to find, results list. Returns the hit the user
/// double-clicked or chose with "Go to file".
pub fn find_files(parent: HWND, where_label: &str, search: Searcher) -> Option<String> {
    struct S {
        masks: HWND,
        text: HWND,
        case: HWND,
        subfolders: HWND,
        list: HWND,
        status: HWND,
        hits: Vec<FindHit>,
        search: Searcher,
        done: bool,
        out: Rc<RefCell<Option<String>>>,
    }
    impl S {
        fn run(&mut self) {
            set_text(self.status, crate::i18n::t("Searching..."));
            unsafe {
                SendMessageW(self.list, LVM_DELETEALLITEMS, None, None);
            }
            self.hits = (self.search)(&get_text(self.masks), &get_text(self.text), checked(self.case), checked(self.subfolders));
            for (i, h) in self.hits.iter().enumerate() {
                let (folder, name) = h.path.rsplit_once(['/', '\\']).unwrap_or(("", h.path.as_str()));
                lv_row(self.list, i, &[name, &fmt_num(h.size), &h.modified, folder]);
            }
            set_text(self.status, &crate::trf!("Found {} file(s)", self.hits.len()));
        }
        fn choose(&mut self) -> bool {
            if let Some(i) = lv_selected(self.list) {
                if let Some(h) = self.hits.get(i) {
                    *self.out.borrow_mut() = Some(h.path.clone());
                    self.done = true;
                    return true;
                }
            }
            false
        }
    }
    impl ModalHandler for S {
        fn on_command(&mut self, _h: HWND, id: u16, _c: u16) -> bool {
            match id {
                1 => {
                    self.run();
                    true
                }
                110 => {
                    self.choose();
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
        fn on_notify(&mut self, _h: HWND, nm: &NMHDR, _l: LPARAM) -> Option<LRESULT> {
            if nm.hwndFrom == self.list && nm.code == NM_DBLCLK {
                self.choose();
                return Some(LRESULT(0));
            }
            None
        }
    }
    let out = Rc::new(RefCell::new(None));
    let o = out.clone();
    let mut search = Some(search);
    run_modal(parent, "Find files", 640, 520, |h, f| {
        ctrl(h, "STATIC", &crate::trf!("Search in: {}", where_label), 0x0000_C000, 0, 14, 12, 600, 18, 99, f);
        ctrl(h, "STATIC", "File names to find", 0, 0, 14, 40, 140, 18, 100, f);
        let masks = ctrl(h, "EDIT", "*", EDIT, 0, 160, 37, 300, 24, 101, f);
        ctrl(h, "STATIC", "String to find", 0, 0, 14, 72, 140, 18, 102, f);
        let text = ctrl(h, "EDIT", "", EDIT, 0, 160, 69, 300, 24, 103, f);
        let case = ctrl(h, "BUTTON", "Match case", CHK, 0, 160, 100, 140, 20, 104, f);
        let subfolders = ctrl(h, "BUTTON", "Search in subfolders", CHK, 0, 310, 100, 170, 20, 105, f);
        set_checked(subfolders, true);
        ctrl(h, "BUTTON", "&Find", DEF, 0, 520, 36, 96, 26, 1, f);
        ctrl(h, "BUTTON", "&Go to file", BTN, 0, 520, 68, 96, 26, 110, f);
        ctrl(h, "BUTTON", "Close", BTN, 0, 520, 100, 96, 26, 2, f);
        let list = make_listview(h, 14, 132, 602, 320, 106, true);
        lv_columns(list, &[("Name", 190), ("Size", 90), ("Modified", 125), ("Folder", 180)]);
        let status = ctrl(h, "STATIC", "", 0, 0, 14, 460, 600, 18, 107, f);
        unsafe {
            let _ = SetFocus(Some(masks));
        }
        Box::new(S { masks, text, case, subfolders, list, status, hits: Vec::new(), search: search.take().unwrap(), done: false, out: o })
    });
    let r = out.borrow_mut().take();
    r
}

// ============================================================================
// Wizard
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WizardChoice {
    Unpack,
    Create,
    AddToExisting,
}

pub fn wizard(parent: HWND) -> Option<WizardChoice> {
    struct S {
        r: [HWND; 3],
        done: bool,
        out: Rc<RefCell<Option<WizardChoice>>>,
    }
    impl ModalHandler for S {
        fn on_command(&mut self, _h: HWND, id: u16, _c: u16) -> bool {
            match id {
                1 => {
                    let c = [WizardChoice::Unpack, WizardChoice::Create, WizardChoice::AddToExisting];
                    *self.out.borrow_mut() = self.r.iter().position(|&h| checked(h)).map(|i| c[i]);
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
    let out = Rc::new(RefCell::new(None));
    let o = out.clone();
    run_modal(parent, "Wizard: select operation", 470, 270, |h, f| {
        ctrl(h, "STATIC", "Welcome to the Stratum wizard. It walks you through the most common\r\narchive tasks. Please select the operation to perform:", 0, 0, 16, 14, 430, 40, 99, f);
        let labels = ["&Unpack an archive", "&Create a new archive", "&Add files to an existing archive"];
        let mut r = [HWND::default(); 3];
        for (i, l) in labels.iter().enumerate() {
            r[i] = ctrl(h, "BUTTON", l, BS_AUTORADIOBUTTON as u32 | WS_TABSTOP.0 | if i == 0 { WS_GROUP.0 } else { 0 }, 0, 34, 70 + i as i32 * 30, 380, 22, 110 + i as u16, f);
        }
        set_checked(r[0], true);
        ctrl(h, "BUTTON", "&Next >", DEF, 0, 266, 186, 80, 26, 1, f);
        ctrl(h, "BUTTON", "Cancel", BTN, 0, 356, 186, 80, 26, 2, f);
        Box::new(S { r, done: false, out: o })
    });
    let r = *out.borrow();
    r
}

// ============================================================================
// Settings
// ============================================================================

pub const ASSOC_EXTS: [&str; 12] = ["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "jar", "001"];

#[derive(Clone)]
pub struct SettingsData {
    pub assoc: Vec<bool>,
    pub shell_menu: bool,
    pub show_tree: bool,
    pub grid_lines: bool,
    pub extract_path: String,
    pub default_format: usize,
    pub default_level: usize,
    pub theme: usize,
    pub language: usize,
    pub auto_update: bool,
}

pub fn settings_dialog(parent: HWND, cur: &SettingsData) -> Option<SettingsData> {
    struct S {
        assoc: Vec<HWND>,
        shell: HWND,
        tree: HWND,
        grid: HWND,
        path: HWND,
        fmt: HWND,
        lvl: HWND,
        theme: HWND,
        lang: HWND,
        upd: HWND,
        done: bool,
        out: Rc<RefCell<Option<SettingsData>>>,
    }
    impl ModalHandler for S {
        fn on_command(&mut self, _h: HWND, id: u16, _c: u16) -> bool {
            match id {
                1 => {
                    *self.out.borrow_mut() = Some(SettingsData {
                        theme: combo_sel(self.theme),
                        language: combo_sel(self.lang),
                        auto_update: checked(self.upd),
                        assoc: self.assoc.iter().map(|&h| checked(h)).collect(),
                        shell_menu: checked(self.shell),
                        show_tree: checked(self.tree),
                        grid_lines: checked(self.grid),
                        extract_path: get_text(self.path).trim().to_string(),
                        default_format: combo_sel(self.fmt),
                        default_level: combo_sel(self.lvl),
                    });
                    self.done = true;
                    true
                }
                2 => {
                    self.done = true;
                    true
                }
                130 => {
                    for &h in &self.assoc {
                        set_checked(h, true);
                    }
                    true
                }
                131 => {
                    for &h in &self.assoc {
                        set_checked(h, false);
                    }
                    true
                }
                140 => {
                    if let Some(p) = pick_folder(_h, "Default extraction folder") {
                        set_text(self.path, &p.to_string_lossy());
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
    let out = Rc::new(RefCell::new(None));
    let o = out.clone();
    let cur = cur.clone();
    run_modal(parent, "Settings", 560, 530, |h, f| {
        ctrl(h, "BUTTON", "Associate Stratum with", GRP, 0, 14, 10, 300, 170, 100, f);
        let mut assoc = Vec::new();
        for (i, ext) in ASSOC_EXTS.iter().enumerate() {
            let c = ctrl(h, "BUTTON", &ext.to_ascii_uppercase(), CHK, 0, 28 + (i as i32 % 3) * 92, 32 + (i as i32 / 3) * 26, 86, 20, 110 + i as u16, f);
            set_checked(c, cur.assoc.get(i).copied().unwrap_or(false));
            assoc.push(c);
        }
        ctrl(h, "BUTTON", "Select all", BTN, 0, 28, 142, 90, 26, 130, f);
        ctrl(h, "BUTTON", "Clear all", BTN, 0, 124, 142, 90, 26, 131, f);

        ctrl(h, "BUTTON", "Shell integration", GRP, 0, 326, 10, 210, 170, 101, f);
        let shell = ctrl(h, "BUTTON", "Context menu items\r\nin Explorer", CHK | 0x2000 /* BS_MULTILINE */, 0, 340, 32, 185, 40, 132, f);
        set_checked(shell, cur.shell_menu);
        ctrl(h, "STATIC", "Adds Open, Extract files, Extract Here, Extract to <folder> and Add to archive to the Explorer right-click menu.", 0, 0, 340, 80, 185, 90, 102, f);

        ctrl(h, "BUTTON", "Interface", GRP, 0, 14, 190, 522, 130, 103, f);
        let tree = ctrl(h, "BUTTON", "Show folder tree", CHK, 0, 28, 214, 180, 22, 133, f);
        set_checked(tree, cur.show_tree);
        let grid = ctrl(h, "BUTTON", "Show grid lines in file list", CHK, 0, 230, 214, 290, 22, 134, f);
        set_checked(grid, cur.grid_lines);
        ctrl(h, "STATIC", "Theme", 0, 0, 28, 252, 76, 18, 109, f);
        let theme = ctrl(h, "COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, 0, 106, 248, 134, 200, 138, f);
        combo_fill(theme, &["System default", "Light", "Dark"], cur.theme);
        ctrl(h, "STATIC", "Language", 0, 0, 262, 252, 60, 18, 111, f);
        let lang = ctrl(h, "COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, 0, 324, 248, 196, 200, 139, f);
        combo_fill(lang, &["Automatic", "English", "עברית"], cur.language);

        let upd = ctrl(h, "BUTTON", "Check for updates automatically", CHK, 0, 28, 284, 400, 22, 141, f);
        set_checked(upd, cur.auto_update);

        ctrl(h, "BUTTON", "Compression defaults", GRP, 0, 14, 330, 522, 64, 104, f);
        ctrl(h, "STATIC", "Format", 0, 0, 28, 358, 76, 18, 105, f);
        let fmt = ctrl(h, "COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, 0, 106, 354, 134, 200, 135, f);
        let names: Vec<&str> = CreateFormat::ALL.iter().map(|c| c.display_name()).collect();
        combo_fill(fmt, &names, cur.default_format);
        ctrl(h, "STATIC", "Method", 0, 0, 262, 358, 60, 18, 106, f);
        let lvl = ctrl(h, "COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, 0, 324, 354, 196, 200, 136, f);
        let lnames: Vec<&str> = Level::ALL.iter().map(|l| l.display_name()).collect();
        combo_fill(lvl, &lnames, cur.default_level);

        ctrl(h, "BUTTON", "Paths", GRP, 0, 14, 404, 522, 64, 107, f);
        ctrl(h, "STATIC", "Extract to", 0, 0, 28, 432, 70, 18, 108, f);
        let path = ctrl(h, "EDIT", &cur.extract_path, EDIT, 0, 100, 428, 330, 24, 137, f);
        ctrl(h, "BUTTON", "Browse...", BTN, 0, 438, 427, 84, 26, 140, f);

        ctrl(h, "BUTTON", "OK", DEF, 0, 366, 480, 80, 26, 1, f);
        ctrl(h, "BUTTON", "Cancel", BTN, 0, 456, 480, 80, 26, 2, f);
        Box::new(S { assoc, shell, tree, grid, path, fmt, lvl, theme, lang, upd, done: false, out: o })
    });
    let r = out.borrow_mut().take();
    r
}

// ============================================================================
// Convert archive to SFX
// ============================================================================

pub struct SfxRequest {
    pub output: PathBuf,
    pub config: SfxConfig,
}

pub fn sfx_dialog(parent: HWND, suggested: &std::path::Path, app_name: &str) -> Option<SfxRequest> {
    struct S {
        hwnd: HWND,
        out_edit: HWND,
        title: HWND,
        text: HWND,
        path: HWND,
        setup: HWND,
        silent: HWND,
        overwrite: HWND,
        done: bool,
        out: Rc<RefCell<Option<SfxRequest>>>,
    }
    impl ModalHandler for S {
        fn on_command(&mut self, _h: HWND, id: u16, _c: u16) -> bool {
            match id {
                1 => {
                    let output = PathBuf::from(get_text(self.out_edit).trim());
                    if output.as_os_str().is_empty() {
                        msg_err(self.hwnd, "Stratum", "Please enter the name of the .exe to create.");
                        return true;
                    }
                    let output = if output.extension().is_none() { output.with_extension("exe") } else { output };
                    *self.out.borrow_mut() = Some(SfxRequest {
                        output,
                        config: SfxConfig {
                            title: get_text(self.title).trim().to_string(),
                            text: get_text(self.text).trim().to_string(),
                            path: get_text(self.path).trim().to_string(),
                            setup: get_text(self.setup).trim().to_string(),
                            silent: checked(self.silent),
                            overwrite: checked(self.overwrite),
                            localized: Vec::new(),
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
                    if let Some(p) = pick_save_archive(self.hwnd, &get_text(self.out_edit)) {
                        set_text(self.out_edit, &p.to_string_lossy());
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
    let out = Rc::new(RefCell::new(None));
    let o = out.clone();
    let sugg = suggested.to_string_lossy().into_owned();
    let app = app_name.to_string();
    run_modal(parent, "Convert archive to SFX", 540, 440, |h, f| {
        ctrl(h, "STATIC", "SFX archive name", 0, 0, 14, 12, 300, 18, 100, f);
        let out_edit = ctrl(h, "EDIT", &sugg, EDIT, 0, 14, 32, 412, 24, 101, f);
        ctrl(h, "BUTTON", "Browse...", BTN, 0, 434, 31, 84, 26, 102, f);
        ctrl(h, "BUTTON", "SFX options", GRP, 0, 14, 66, 504, 280, 103, f);
        ctrl(h, "STATIC", "Title", 0, 0, 28, 92, 120, 18, 104, f);
        let title = ctrl(h, "EDIT", "", EDIT, 0, 150, 88, 352, 24, 105, f);
        ctrl(h, "STATIC", "Text to display", 0, 0, 28, 124, 120, 18, 106, f);
        let text = ctrl(h, "EDIT", "", EDIT | ES_MULTILINE as u32 | WS_VSCROLL.0, 0, 150, 120, 352, 56, 107, f);
        ctrl(h, "STATIC", "Path to extract", 0, 0, 28, 190, 120, 18, 108, f);
        let path = ctrl(h, "COMBOBOX", "", CBS_DROPDOWN as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, 0, 150, 186, 352, 200, 109, f);
        let presets = [
            String::new(),
            format!("%ProgramFiles%\\{app}"),
            format!("%LOCALAPPDATA%\\Programs\\{app}"),
            format!("%USERPROFILE%\\Desktop\\{app}"),
            format!("%TEMP%\\{app}"),
        ];
        let refs: Vec<&str> = presets.iter().map(String::as_str).collect();
        combo_fill(path, &refs, 0);
        ctrl(h, "STATIC", "Empty: next to the .exe. %VARIABLES% are allowed.", 0, 0, 150, 214, 352, 18, 110, f);
        ctrl(h, "STATIC", "Run after extraction", 0, 0, 28, 246, 120, 18, 111, f);
        let setup = ctrl(h, "EDIT", "", EDIT, 0, 150, 242, 352, 24, 112, f);
        let silent = ctrl(h, "BUTTON", "Hide the window (silent mode)", CHK, 0, 150, 278, 300, 22, 113, f);
        let overwrite = ctrl(h, "BUTTON", "Overwrite existing files without asking", CHK, 0, 150, 306, 330, 22, 114, f);
        ctrl(h, "BUTTON", "OK", DEF, 0, 348, 360, 80, 26, 1, f);
        ctrl(h, "BUTTON", "Cancel", BTN, 0, 438, 360, 80, 26, 2, f);
        Box::new(S { hwnd: h, out_edit, title, text, path, setup, silent, overwrite, done: false, out: o })
    });
    let r = out.borrow_mut().take();
    r
}

// ============================================================================
// Convert archives
// ============================================================================

pub struct ConvertRequest {
    pub format: CreateFormat,
    pub level: Level,
    pub password: Option<String>,
    pub dest: Option<PathBuf>,
    pub delete_original: bool,
}

pub fn convert_dialog(parent: HWND, archives: &[PathBuf], default_format: usize) -> Option<ConvertRequest> {
    struct S {
        fmt: HWND,
        lvl: HWND,
        pw: HWND,
        dest: HWND,
        del: HWND,
        done: bool,
        out: Rc<RefCell<Option<ConvertRequest>>>,
    }
    impl ModalHandler for S {
        fn on_command(&mut self, h: HWND, id: u16, code: u16) -> bool {
            match id {
                1 => {
                    let format = CreateFormat::ALL[combo_sel(self.fmt).min(CreateFormat::ALL.len() - 1)];
                    let pw = get_text(self.pw);
                    let d = get_text(self.dest).trim().to_string();
                    *self.out.borrow_mut() = Some(ConvertRequest {
                        format,
                        level: Level::ALL.get(combo_sel(self.lvl)).copied().unwrap_or(Level::Normal),
                        password: (!pw.is_empty() && format.supports_password()).then_some(pw),
                        dest: (!d.is_empty()).then(|| PathBuf::from(d)),
                        delete_original: checked(self.del),
                    });
                    self.done = true;
                    true
                }
                2 => {
                    self.done = true;
                    true
                }
                103 if code == 1 => {
                    let format = CreateFormat::ALL[combo_sel(self.fmt).min(CreateFormat::ALL.len() - 1)];
                    enable(self.pw, format.supports_password());
                    enable(self.lvl, format.supports_level());
                    true
                }
                108 => {
                    if let Some(p) = pick_folder(h, "Folder for converted archives") {
                        set_text(self.dest, &p.to_string_lossy());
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
    let out = Rc::new(RefCell::new(None));
    let o = out.clone();
    let list: String = archives.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\r\n");
    run_modal(parent, "Convert archives", 520, 400, |h, f| {
        ctrl(h, "STATIC", "Archives to convert", 0, 0, 14, 12, 300, 18, 100, f);
        let e = ctrl(h, "EDIT", &list, WS_BORDER.0 | WS_VSCROLL.0 | ES_MULTILINE as u32 | ES_AUTOHSCROLL as u32, 0, 14, 32, 488, 90, 101, f);
        unsafe {
            SendMessageW(e, 0x00CF, Some(WPARAM(1)), None);
        }
        ctrl(h, "STATIC", "Archive format", 0, 0, 14, 138, 120, 18, 102, f);
        let fmt = ctrl(h, "COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, 0, 140, 134, 160, 200, 103, f);
        let names: Vec<&str> = CreateFormat::ALL.iter().map(|c| c.display_name()).collect();
        combo_fill(fmt, &names, default_format);
        ctrl(h, "STATIC", "Compression", 0, 0, 14, 172, 120, 18, 104, f);
        let lvl = ctrl(h, "COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0, 0, 140, 168, 160, 200, 105, f);
        let lnames: Vec<&str> = Level::ALL.iter().map(|l| l.display_name()).collect();
        combo_fill(lvl, &lnames, 3);
        ctrl(h, "STATIC", "Password", 0, 0, 14, 206, 120, 18, 106, f);
        let pw = ctrl(h, "EDIT", "", EDIT | ES_PASSWORD as u32, 0, 140, 202, 200, 24, 107, f);
        ctrl(h, "STATIC", "Folder for converted archives", 0, 0, 14, 240, 300, 18, 110, f);
        let dest = ctrl(h, "EDIT", "", EDIT, 0, 14, 260, 396, 24, 109, f);
        ctrl(h, "BUTTON", "Browse...", BTN, 0, 418, 259, 84, 26, 108, f);
        ctrl(h, "STATIC", "(empty: next to each archive)", 0, 0, 14, 288, 300, 18, 111, f);
        let del = ctrl(h, "BUTTON", "Delete original archives", CHK, 0, 14, 312, 300, 22, 112, f);
        ctrl(h, "BUTTON", "OK", DEF, 0, 332, 324, 80, 26, 1, f);
        ctrl(h, "BUTTON", "Cancel", BTN, 0, 422, 324, 80, 26, 2, f);
        let s = S { fmt, lvl, pw, dest, del, done: false, out: o };
        let fmt0 = CreateFormat::ALL[default_format.min(CreateFormat::ALL.len() - 1)];
        enable(s.pw, fmt0.supports_password());
        Box::new(s)
    });
    let r = out.borrow_mut().take();
    r
}

// ============================================================================
// Organize favorites
// ============================================================================

pub fn organize_list(parent: HWND, title: &str, items: &[String]) -> Option<Vec<String>> {
    struct S {
        list: HWND,
        done: bool,
        out: Rc<RefCell<Option<Vec<String>>>>,
    }
    impl ModalHandler for S {
        fn on_command(&mut self, _h: HWND, id: u16, _c: u16) -> bool {
            match id {
                1 => {
                    let n = unsafe { SendMessageW(self.list, LB_GETCOUNT, None, None).0 };
                    let mut v = Vec::new();
                    for i in 0..n.max(0) {
                        let len = unsafe { SendMessageW(self.list, LB_GETTEXTLEN, Some(WPARAM(i as usize)), None).0 };
                        let mut buf = vec![0u16; len.max(0) as usize + 1];
                        unsafe {
                            SendMessageW(self.list, LB_GETTEXT, Some(WPARAM(i as usize)), Some(LPARAM(buf.as_mut_ptr() as isize)));
                        }
                        v.push(String::from_utf16_lossy(&buf[..len.max(0) as usize]));
                    }
                    *self.out.borrow_mut() = Some(v);
                    self.done = true;
                    true
                }
                2 => {
                    self.done = true;
                    true
                }
                102 => {
                    let i = unsafe { SendMessageW(self.list, LB_GETCURSEL, None, None).0 };
                    if i >= 0 {
                        unsafe {
                            SendMessageW(self.list, LB_DELETESTRING, Some(WPARAM(i as usize)), None);
                        }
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
    let out = Rc::new(RefCell::new(None));
    let o = out.clone();
    let items = items.to_vec();
    run_modal(parent, title, 520, 360, |h, f| {
        let list = ctrl(h, "LISTBOX", "", WS_BORDER.0 | WS_VSCROLL.0 | WS_TABSTOP.0 | LBS_NOTIFY as u32, 0, 14, 14, 386, 290, 101, f);
        for it in &items {
            let w = to_wide(it);
            unsafe {
                SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(w.as_ptr() as isize)));
            }
        }
        ctrl(h, "BUTTON", "&Delete", BTN, 0, 410, 14, 90, 26, 102, f);
        ctrl(h, "BUTTON", "OK", DEF, 0, 410, 246, 90, 26, 1, f);
        ctrl(h, "BUTTON", "Cancel", BTN, 0, 410, 278, 90, 26, 2, f);
        Box::new(S { list, done: false, out: o })
    });
    let r = out.borrow_mut().take();
    r
}

// ============================================================================
// About
// ============================================================================

pub fn about(parent: HWND, icon: HICON) {
    struct S {
        parent: HWND,
        done: bool,
    }
    impl ModalHandler for S {
        fn on_command(&mut self, _h: HWND, id: u16, _c: u16) -> bool {
            if id == 1 || id == 2 {
                self.done = true;
                return true;
            }
            if id == 106 {
                // Checked by the main window once this dialog is closed.
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(self.parent),
                        windows::Win32::UI::WindowsAndMessaging::WM_COMMAND,
                        WPARAM(crate::ids::IDM_CHECK_UPDATES as usize),
                        LPARAM(0),
                    );
                }
                self.done = true;
                return true;
            }
            if id == 105 {
                crate::open_url("https://github.com/dor2500/Stratum");
                return true;
            }
            false
        }
        fn done(&self) -> bool {
            self.done
        }
    }
    run_modal(parent, "About Stratum", 460, 290, |h, f| {
        let ico = ctrl(h, "STATIC", "", 0x0003, 0, 20, 20, 48, 48, 100, f);
        unsafe {
            SendMessageW(ico, STM_SETICON, Some(WPARAM(icon.0 as usize)), None);
        }
        let big = crate::dialogs::font_of_size(16, true);
        let t = ctrl(h, "STATIC", "Stratum", 0, 0, 88, 18, 300, 32, 101, big);
        let _ = t;
        ctrl(h, "STATIC", &crate::trf!("Version {}  (64-bit)", env!("CARGO_PKG_VERSION")), 0, 0, 88, 52, 330, 18, 102, f);
        ctrl(h, "STATIC", "A fast archive manager for Windows, written in Rust.\r\n\r\nCreates ZIP, 7Z, TAR, TAR.GZ and TAR.XZ archives and self-extracting .exe files. Opens and extracts RAR / RAR5, 7Z, ZIP, TAR, GZ, BZ2, XZ and split volumes.\r\n\r\nFree software under the MIT licence.", 0, 0, 88, 80, 350, 128, 103, f);
        ctrl(h, "BUTTON", "&Home page", BTN, 0, 88, 216, 100, 26, 105, f);
        ctrl(h, "BUTTON", "Check for &updates", BTN, 0, 196, 216, 140, 26, 106, f);
        ctrl(h, "BUTTON", "OK", DEF, 0, 350, 216, 86, 26, 1, f);
        Box::new(S { parent, done: false })
    });
}

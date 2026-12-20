#![windows_subsystem = "windows"]

mod dialogs;
#[macro_use]
mod i18n;
mod icons;
mod ids;
mod settings;
mod shell_reg;
mod shellops;
mod theme;
mod tooldlg;
mod update;

use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Local};
use stratum_core::tools::{self, RepairReport};
use stratum_core::{
    create, detect_kind, is_archive_path, mask, Archive, ArchiveTree, CreateFormat, CreateOptions,
    Error, ExtractOptions, Level, Modification, OverwriteMode, Progress, TestReport,
};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetSysColorBrush, COLOR_BTNFACE};
use windows::Win32::Storage::FileSystem::GetLogicalDrives;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, HDITEMW, HDI_FORMAT, HTREEITEM, ICC_BAR_CLASSES, ICC_LISTVIEW_CLASSES,
    ICC_PROGRESS_CLASS, ICC_TREEVIEW_CLASSES, INITCOMMONCONTROLSEX, LIST_VIEW_ITEM_STATE_FLAGS,
    LVCFMT_LEFT, LVCFMT_RIGHT, LVCF_FMT, LVCF_SUBITEM, LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVITEMW,
    LVIF_IMAGE, LVIF_PARAM, LVIF_TEXT, LVM_DELETEALLITEMS, LVM_INSERTCOLUMNW, LVM_INSERTITEMW,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETIMAGELIST, LVM_SETITEMTEXTW, LVN_BEGINDRAG,
    LVN_COLUMNCLICK, LVN_ITEMCHANGED, LVN_KEYDOWN, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT,
    LVS_EX_GRIDLINES, LVS_EX_HEADERDRAGDROP, LVS_REPORT, LVS_SHOWSELALWAYS, LVSIL_NORMAL,
    LVSIL_SMALL, NMHDR, NMLISTVIEW, NMLVKEYDOWN, NMTREEVIEWW, NM_CUSTOMDRAW, NM_DBLCLK, NM_RCLICK, NM_RETURN,
    SB_SETICON, SB_SETPARTS, SB_SETTEXTW, STATUSCLASSNAMEW, TBBUTTON, TBSTATE_ENABLED,
    TBSTYLE_FLAT, TBSTYLE_TOOLTIPS, TB_ADDBUTTONSW, TB_AUTOSIZE, TB_BUTTONSTRUCTSIZE,
    TB_ENABLEBUTTON, TB_SETBUTTONSIZE, TB_SETIMAGELIST, TOOLBARCLASSNAMEW, TVE_EXPAND,
    TVIF_CHILDREN, TVIF_IMAGE, TVIF_PARAM, TVIF_SELECTEDIMAGE, TVIF_TEXT, TVINSERTSTRUCTW,
    TVINSERTSTRUCTW_0, TVITEMEXW, TVITEMEXW_CHILDREN, TVI_LAST, TVI_ROOT, TVM_DELETEITEM,
    TVM_ENSUREVISIBLE, TVM_EXPAND, TVM_GETITEMW, TVM_GETNEXTITEM, TVM_INSERTITEMW,
    TVM_SELECTITEM, TVM_SETIMAGELIST, TVN_ITEMEXPANDINGW, TVN_SELCHANGEDW, TVS_HASBUTTONS,
    TVS_HASLINES, TVS_LINESATROOT, TVS_SHOWSELALWAYS, TVSIL_NORMAL, CCS_TOP,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus, VK_BACK, VK_RETURN};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

use dialogs::{
    ask_comment, ask_create, ask_extract, ask_password, ask_replace_dialog, create_progress_window,
    fmt_num, get_text, gui_font, msg_confirm, msg_err, msg_info, pick_files_multi, pick_folder,
    pick_open_archive, pick_save_archive, sc, set_text, to_wide, ProgressWin, SharedJobControl,
    UiProgress,
};
use icons::{
    load_icons, sys_icon_index, sys_icon_index_real, AppIcons, TB_ADD, TB_COMMENT, TB_DELETE,
    TB_EXTRACT, TB_FIND, TB_INFO, TB_REPAIR, TB_SFX, TB_TEST, TB_VIEW, TB_VIRUS, TB_WIZARD,
};
use ids::*;
use settings::AppSettings;
use tooldlg::{FindHit, WizardChoice};

pub fn open_url(url: &str) {
    shellops::shell_open(url);
}

const HOME_URL: &str = "https://github.com/dor2500/Stratum";
const HELP_URL: &str = "https://github.com/dor2500/Stratum#readme";
const TREE_DUMMY: isize = -1;

#[derive(Clone)]
struct DisplayRow {
    name: String,
    full_path: String,
    is_parent: bool,
    is_dir: bool,
    is_archive: bool,
    size: u64,
    packed: u64,
    type_name: String,
    modified: String,
    crc: String,
    entry_index: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortCol {
    Name,
    Size,
    Packed,
    Type,
    Modified,
    Crc,
}

enum JobOutcome {
    Created { path: PathBuf, test: Option<TestReport>, delete: Vec<PathBuf> },
    Extracted(stratum_core::ExtractReport, PathBuf, bool),
    Tested(TestReport),
    Modified,
    Converted(Vec<(PathBuf, Result<PathBuf, String>)>),
    Repaired(RepairReport),
    Message { title: String, text: String, error: bool },
    Error(Error),
}

enum PostJobAction {
    ReloadArchive,
    RefreshDisk,
    OpenArchive(PathBuf),
    None,
}

struct BatchItem {
    archive: PathBuf,
    dest: PathBuf,
}

struct AppState {
    hwnd: HWND,
    hmenu: HMENU,
    toolbar: HWND,
    up_btn: HWND,
    addr_icon: HWND,
    addr: HWND,
    addr_edit: HWND,
    treeview: HWND,
    listview: HWND,
    statusbar: HWND,
    icons: AppIcons,
    settings: AppSettings,

    archive: Option<Archive>,
    archive_folder: String,
    disk_folder: PathBuf,
    rows: Vec<DisplayRow>,
    sort_col: SortCol,
    sort_asc: bool,
    tree_paths: Vec<String>,
    suppress_tree_sel: bool,

    active_job: Option<(ProgressWin, Arc<SharedJobControl>, PostJobAction)>,
    temp_files: Vec<PathBuf>,
    temp_dirs: Vec<PathBuf>,
    batch: VecDeque<BatchItem>,
    batch_mode: bool,
    dragging: bool,
    update_busy: bool,
}

// ============================================================================
// Startup
// ============================================================================

fn main() {
    unsafe {
        let _ = OleInitialize(None);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES | ICC_BAR_CLASSES | ICC_TREEVIEW_CLASSES | ICC_PROGRESS_CLASS,
        };
        let _ = InitCommonControlsEx(&icc);
    }

    let settings = AppSettings::load();
    i18n::init(settings.language);
    theme::init(settings.theme);
    dialogs::set_dpi(unsafe { GetDpiForSystem() });
    if i18n::he() {
        // Mirror every window of the process: Hebrew reads right to left, like WinRAR's
        // Hebrew edition (menus, toolbar, columns and dialogs all start on the right).
        unsafe {
            let _ = SetProcessDefaultLayout(1); // LAYOUT_RTL
        }
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--register-install") => {
            shellops::register_install();
            let exe = std::env::current_exe().unwrap_or_default();
            let _ = std::process::Command::new(exe).spawn();
            return;
        }
        // Stratum.exe --make-sfx <archive.zip> <output.exe> [Title=...] [Text=...] [Path=...] [Setup=...] [Silent=1] [Overwrite=1]
        Some("--make-sfx") if args.len() >= 3 => {
            let mut comment = format!("{}\n", tools::SFX_MARKER);
            for kv in &args[3..] {
                comment.push_str(kv);
                comment.push('\n');
            }
            let cfg = tools::SfxConfig::from_comment(&comment).unwrap_or_default();
            let res = tools::make_sfx(&sfx_stub(), Path::new(&args[1]), Path::new(&args[2]), &cfg);
            std::process::exit(if res.is_ok() { 0 } else { 1 });
        }
        Some("--uninstall") => {
            let none = HWND::default();
            if msg_confirm(none, "Uninstall Stratum", "Remove Stratum and its Explorer integration from this PC?") {
                shellops::uninstall();
                msg_info(none, "Uninstall Stratum", "Stratum has been removed.");
            }
            return;
        }
        _ => {}
    }

    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };
    let cls_name = to_wide("StratumMainWindow");
    let title = to_wide("Stratum");
    let app_icon = unsafe {
        LoadImageW(Some(hinst), PCWSTR(ID_ICON_APP as usize as *const u16), IMAGE_ICON, 0, 0, LR_SHARED)
            .map(|h| HICON(h.0))
            .unwrap_or_default()
    };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(main_wnd_proc),
        hInstance: hinst,
        hIcon: app_icon,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        hbrBackground: unsafe { GetSysColorBrush(COLOR_BTNFACE) },
        lpszClassName: PCWSTR(cls_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let sys_dpi = unsafe { GetDpiForSystem() }.max(96) as i32;
    let s = |v: i32| v * sys_dpi / 96;
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let (w, h) = (s(settings.win_w).min(sw), s(settings.win_h).min(sh));
    let (x, y) = (s(settings.win_x).clamp(0, (sw - w).max(0)), s(settings.win_y).clamp(0, (sh - h).max(0)));
    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(cls_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap()
    };
    dialogs::set_dpi(unsafe { GetDpiForWindow(hwnd) });

    let batch_mode = matches!(args.first().map(String::as_str), Some("--extract-here" | "--extract-to")) && args.len() >= 2;
    let maximized = settings.maximized;
    let mut state = Box::new(init_ui(hwnd, hinst, settings));
    state.batch_mode = batch_mode;
    theme::window(hwnd);
    theme::apply_children(hwnd);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *state as *mut AppState as isize);
        DragAcceptFiles(hwnd, true);
        if !batch_mode {
            let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOW });
        }
    }

    state.layout();
    handle_startup(&mut state, &args);
    if !batch_mode && state.settings.auto_update {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if now.saturating_sub(state.settings.update_checked) >= 24 * 3600 {
            state.settings.update_checked = now;
            state.update_busy = true;
            update::check(hwnd, update::AUTO);
        }
    }

    let accel = build_accelerators();
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let focus = GetFocus();
            let in_edit = focus == state.addr_edit;
            if (in_edit && !is_alt_or_f_key(&msg)) || TranslateAcceleratorW(hwnd, accel, &msg) == 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
}

/// While typing in the address box only Alt+ and function-key shortcuts are handled.
fn is_alt_or_f_key(msg: &MSG) -> bool {
    if msg.message == WM_SYSKEYDOWN {
        return true;
    }
    msg.message == WM_KEYDOWN && (0x70..=0x7B).contains(&(msg.wParam.0 as u32))
}

fn handle_startup(state: &mut AppState, args: &[String]) {
    if args.is_empty() {
        let start = PathBuf::from(&state.settings.last_folder);
        let dir = if start.is_dir() { start } else { PathBuf::from("C:\\") };
        state.show_disk_folder(dir);
        return;
    }
    match args[0].as_str() {
        "--open" if args.len() >= 2 => state.open_path(Path::new(&args[1])),
        "--extract" if args.len() >= 2 => {
            state.open_path(Path::new(&args[1]));
            if state.archive.is_some() {
                state.cmd_extract();
            }
        }
        "--add" if args.len() >= 2 => {
            let sources: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();
            if let Some(parent) = sources[0].parent() {
                state.show_disk_folder(parent.to_path_buf());
            }
            state.create_archive_from(sources);
        }
        mode @ ("--extract-here" | "--extract-to") if args.len() >= 2 => {
            for p in &args[1..] {
                let archive = PathBuf::from(p);
                let parent = archive.parent().map(Path::to_path_buf).unwrap_or_default();
                let dest = if mode == "--extract-to" { parent.join(archive_stem(&archive)) } else { parent };
                state.batch.push_back(BatchItem { archive, dest });
            }
            state.next_batch();
        }
        _ => state.open_path(Path::new(&args[0])),
    }
}

/// "name" for "name.zip", "name.tar.gz", "name.part1.rar", "name.zip.001".
fn archive_stem(p: &Path) -> String {
    let mut name = p.file_name().and_then(|s| s.to_str()).unwrap_or("Archive").to_string();
    let lower = name.to_ascii_lowercase();
    for suf in [".001"] {
        if lower.ends_with(suf) {
            name.truncate(name.len() - suf.len());
        }
    }
    let lower = name.to_ascii_lowercase();
    for suf in [".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".tbz2", ".txz", ".zip", ".7z", ".rar", ".tar", ".gz", ".bz2", ".xz", ".jar", ".cbz", ".cbr"] {
        if lower.ends_with(suf) {
            name.truncate(name.len() - suf.len());
            break;
        }
    }
    let lower = name.to_ascii_lowercase();
    if let Some(pos) = lower.rfind(".part") {
        if lower[pos + 5..].chars().all(|c| c.is_ascii_digit()) && pos + 5 < lower.len() {
            name.truncate(pos);
        }
    }
    if name.is_empty() {
        "Archive".into()
    } else {
        name
    }
}

fn build_accelerators() -> HACCEL {
    let c = FCONTROL | FVIRTKEY;
    let a = FALT | FVIRTKEY;
    let v = FVIRTKEY;
    let entries = [
        ACCEL { fVirt: c, key: 'O' as u16, cmd: IDM_OPEN },
        ACCEL { fVirt: c, key: 'D' as u16, cmd: IDM_CHANGE_DRIVE },
        ACCEL { fVirt: c, key: 'P' as u16, cmd: IDM_PASSWORD },
        ACCEL { fVirt: c, key: 'C' as u16, cmd: IDM_COPY_FILES },
        ACCEL { fVirt: c, key: 'V' as u16, cmd: IDM_PASTE_FILES },
        ACCEL { fVirt: c, key: 'A' as u16, cmd: IDM_SELECT_ALL },
        ACCEL { fVirt: c, key: 'T' as u16, cmd: IDM_TOGGLE_TREE },
        ACCEL { fVirt: c, key: 'F' as u16, cmd: IDM_FAV_ADD },
        ACCEL { fVirt: c, key: 'S' as u16, cmd: IDM_SETTINGS },
        ACCEL { fVirt: v, key: 0x6B, cmd: IDM_SELECT_GROUP },
        ACCEL { fVirt: v, key: 0x6D, cmd: IDM_DESELECT_GROUP },
        ACCEL { fVirt: v, key: 0x6A, cmd: IDM_INVERT_SEL },
        ACCEL { fVirt: a, key: 'A' as u16, cmd: IDM_ADD },
        ACCEL { fVirt: a, key: 'E' as u16, cmd: IDM_EXTRACT },
        ACCEL { fVirt: a, key: 'W' as u16, cmd: IDM_EXTRACT_HERE },
        ACCEL { fVirt: a, key: 'T' as u16, cmd: IDM_TEST },
        ACCEL { fVirt: a, key: 'V' as u16, cmd: IDM_VIEW },
        ACCEL { fVirt: a, key: 'M' as u16, cmd: IDM_COMMENT },
        ACCEL { fVirt: a, key: 'Z' as u16, cmd: IDM_WIZARD },
        ACCEL { fVirt: a, key: 'D' as u16, cmd: IDM_VIRUS_SCAN },
        ACCEL { fVirt: a, key: 'Q' as u16, cmd: IDM_CONVERT },
        ACCEL { fVirt: a, key: 'R' as u16, cmd: IDM_REPAIR },
        ACCEL { fVirt: a, key: 'X' as u16, cmd: IDM_SFX },
        ACCEL { fVirt: a, key: 'I' as u16, cmd: IDM_INFO },
        ACCEL { fVirt: a, key: 'G' as u16, cmd: IDM_REPORT },
        ACCEL { fVirt: a, key: 'B' as u16, cmd: IDM_BENCHMARK },
        ACCEL { fVirt: v, key: 0x2E, cmd: IDM_DELETE },
        ACCEL { fVirt: v, key: 0x70, cmd: IDM_HELP },
        ACCEL { fVirt: v, key: 0x71, cmd: IDM_RENAME },
        ACCEL { fVirt: v, key: 0x72, cmd: IDM_FIND },
        ACCEL { fVirt: v, key: 0x74, cmd: IDM_REFRESH },
    ];
    unsafe { CreateAcceleratorTableW(&entries).unwrap_or_default() }
}

fn add_menu_item(menu: HMENU, id: u16, text: &str) {
    let w = to_wide(i18n::t(text));
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(w.as_ptr()));
    }
}

fn add_menu_sep(menu: HMENU) {
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    }
}

fn add_popup(bar: HMENU, sub: HMENU, text: &str) {
    let w = to_wide(i18n::t(text));
    unsafe {
        let _ = AppendMenuW(bar, MF_POPUP, sub.0 as usize, PCWSTR(w.as_ptr()));
    }
}

fn popup_flags() -> TRACK_POPUP_MENU_FLAGS {
    if i18n::he() {
        TPM_RIGHTALIGN | TPM_RIGHTBUTTON | TPM_LAYOUTRTL
    } else {
        TPM_LEFTALIGN | TPM_RIGHTBUTTON
    }
}

fn menu_escape(s: &str) -> String {
    s.replace('&', "&&")
}

fn build_menu_bar(settings: &AppSettings) -> HMENU {
    unsafe {
        let bar = CreateMenu().unwrap();

        let file = CreatePopupMenu().unwrap();
        add_menu_item(file, IDM_OPEN, "&Open archive...\tCtrl+O");
        add_menu_item(file, IDM_SAVE_COPY, "Save archive copy &as...");
        add_menu_item(file, IDM_CLOSE_ARCHIVE, "C&lose archive");
        add_menu_item(file, IDM_CHANGE_DRIVE, "Change &drive...\tCtrl+D");
        add_menu_item(file, IDM_CHANGE_FOLDER, "Change &folder...");
        add_menu_sep(file);
        add_menu_item(file, IDM_PASSWORD, "Set default &password...\tCtrl+P");
        add_menu_sep(file);
        add_menu_item(file, IDM_COPY_FILES, "&Copy files to clipboard\tCtrl+C");
        add_menu_item(file, IDM_PASTE_FILES, "Pas&te files from clipboard\tCtrl+V");
        add_menu_item(file, IDM_COPY_NAMES, "Copy full &names to clipboard");
        add_menu_sep(file);
        add_menu_item(file, IDM_SELECT_ALL, "Select a&ll\tCtrl+A");
        add_menu_item(file, IDM_SELECT_GROUP, "Select &group\tGray +");
        add_menu_item(file, IDM_DESELECT_GROUP, "D&eselect group\tGray -");
        add_menu_item(file, IDM_INVERT_SEL, "&Invert selection\tGray *");
        if !settings.recent.is_empty() {
            add_menu_sep(file);
            for (i, r) in settings.recent.iter().enumerate() {
                add_menu_item(file, IDM_RECENT_BASE + i as u16, &format!("&{} {}", i + 1, menu_escape(r)));
            }
        }
        add_menu_sep(file);
        add_menu_item(file, IDM_EXIT, "E&xit\tAlt+F4");
        add_popup(bar, file, "&File");

        let cmds = CreatePopupMenu().unwrap();
        add_menu_item(cmds, IDM_ADD, "&Add files to archive\tAlt+A");
        add_menu_item(cmds, IDM_EXTRACT, "&Extract to the specified folder\tAlt+E");
        add_menu_item(cmds, IDM_TEST, "&Test archived files\tAlt+T");
        add_menu_item(cmds, IDM_VIEW, "&View file\tAlt+V");
        add_menu_item(cmds, IDM_DELETE, "&Delete files\tDel");
        add_menu_item(cmds, IDM_RENAME, "&Rename files\tF2");
        add_menu_sep(cmds);
        add_menu_item(cmds, IDM_EXTRACT_HERE, "Extract &without confirmation\tAlt+W");
        add_menu_item(cmds, IDM_COMMENT, "Add archive co&mment\tAlt+M");
        add_popup(bar, cmds, "&Commands");

        let tools = CreatePopupMenu().unwrap();
        add_menu_item(tools, IDM_WIZARD, "&Wizard\tAlt+Z");
        add_menu_item(tools, IDM_VIRUS_SCAN, "Scan archive for &viruses\tAlt+D");
        add_menu_item(tools, IDM_CONVERT, "&Convert archives\tAlt+Q");
        add_menu_item(tools, IDM_REPAIR, "&Repair archive\tAlt+R");
        add_menu_item(tools, IDM_SFX, "Convert archive to &SFX\tAlt+X");
        add_menu_sep(tools);
        add_menu_item(tools, IDM_FIND, "&Find files\tF3");
        add_menu_item(tools, IDM_INFO, "Show &information\tAlt+I");
        add_menu_item(tools, IDM_REPORT, "&Generate report\tAlt+G");
        add_menu_item(tools, IDM_BENCHMARK, "&Benchmark\tAlt+B");
        add_popup(bar, tools, "&Tools");

        let fav = CreatePopupMenu().unwrap();
        add_menu_item(fav, IDM_FAV_ADD, "&Add to favorites...\tCtrl+F");
        add_menu_item(fav, IDM_FAV_ORGANIZE, "&Organize favorites...");
        if !settings.favorites.is_empty() {
            add_menu_sep(fav);
            for (i, f) in settings.favorites.iter().enumerate().take(64) {
                add_menu_item(fav, IDM_FAV_BASE + i as u16, &menu_escape(f));
            }
        }
        add_popup(bar, fav, "F&avorites");

        let opts = CreatePopupMenu().unwrap();
        add_menu_item(opts, IDM_SETTINGS, "&Settings...\tCtrl+S");
        add_menu_sep(opts);
        add_menu_item(opts, IDM_TOGGLE_TREE, "Folder &tree\tCtrl+T");
        let list = CreatePopupMenu().unwrap();
        add_menu_item(list, IDM_VIEW_LIST, "&List view");
        add_menu_item(list, IDM_VIEW_DETAILS, "&Details");
        add_menu_sep(list);
        add_menu_item(list, IDM_GRID_LINES, "&Grid lines");
        add_popup(opts, list, "&File list");
        let themes = CreatePopupMenu().unwrap();
        add_menu_item(themes, IDM_THEME_SYSTEM, "&System default");
        add_menu_item(themes, IDM_THEME_LIGHT, "&Light");
        add_menu_item(themes, IDM_THEME_DARK, "&Dark");
        add_popup(opts, themes, "&Theme");
        let langs = CreatePopupMenu().unwrap();
        add_menu_item(langs, IDM_LANG_AUTO, "Automatic");
        add_menu_item(langs, IDM_LANG_EN, "English");
        add_menu_item(langs, IDM_LANG_HE, "עברית");
        add_popup(opts, langs, "&Language");
        add_menu_sep(opts);
        add_menu_item(opts, IDM_REFRESH, "&Refresh\tF5");
        add_popup(bar, opts, "&Options");

        let help = CreatePopupMenu().unwrap();
        add_menu_item(help, IDM_HELP, "&Help topics\tF1");
        add_menu_item(help, IDM_HOMEPAGE, "Stratum &home page");
        add_menu_item(help, IDM_CHECK_UPDATES, "Check for &updates...");
        add_menu_sep(help);
        add_menu_item(help, IDM_ABOUT, "&About Stratum...");
        add_popup(bar, help, "&Help");

        bar
    }
}

fn child(hwnd: HWND, hinst: HINSTANCE, ex: WINDOW_EX_STYLE, class: PCWSTR, style: WINDOW_STYLE, id: u16) -> HWND {
    unsafe {
        CreateWindowExW(ex, class, None, WS_CHILD | WS_VISIBLE | style, 0, 0, 10, 10, Some(hwnd), Some(HMENU(id as usize as *mut c_void)), Some(hinst), None)
            .unwrap()
    }
}

fn init_ui(hwnd: HWND, hinst: HINSTANCE, settings: AppSettings) -> AppState {
    let dpi = dialogs::dpi();
    let icons = load_icons(dpi);
    let font = gui_font();

    let hmenu = build_menu_bar(&settings);
    unsafe {
        let _ = SetMenu(hwnd, Some(hmenu));
    }

    let toolbar = child(hwnd, hinst, Default::default(), TOOLBARCLASSNAMEW, WINDOW_STYLE(CCS_TOP as u32 | TBSTYLE_FLAT | TBSTYLE_TOOLTIPS), IDC_TOOLBAR);
    unsafe {
        SendMessageW(toolbar, TB_BUTTONSTRUCTSIZE, Some(WPARAM(std::mem::size_of::<TBBUTTON>())), None);
        SendMessageW(toolbar, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        SendMessageW(toolbar, TB_SETIMAGELIST, Some(WPARAM(0)), Some(LPARAM(icons.toolbar.0 as isize)));
        let (bw, bh) = (sc(60) as usize, sc(56) as usize);
        SendMessageW(toolbar, TB_SETBUTTONSIZE, None, Some(LPARAM(((bh << 16) | bw) as isize)));
        let specs: [(i32, u16, &str); 12] = [
            (TB_ADD, IDM_ADD, "Add"),
            (TB_EXTRACT, IDM_EXTRACT, "Extract To"),
            (TB_TEST, IDM_TEST, "Test"),
            (TB_VIEW, IDM_VIEW, "View"),
            (TB_DELETE, IDM_DELETE, "Delete"),
            (TB_FIND, IDM_FIND, "Find"),
            (TB_WIZARD, IDM_WIZARD, "Wizard"),
            (TB_INFO, IDM_INFO, "Info"),
            (TB_VIRUS, IDM_VIRUS_SCAN, "VirusScan"),
            (TB_COMMENT, IDM_COMMENT, "Comment"),
            (TB_REPAIR, IDM_REPAIR, "Repair"),
            (TB_SFX, IDM_SFX, "SFX"),
        ];
        let labels: Vec<Vec<u16>> = specs.iter().map(|s| to_wide(i18n::t(s.2))).collect();
        let buttons: Vec<TBBUTTON> = specs
            .iter()
            .zip(&labels)
            .map(|(s, l)| TBBUTTON {
                iBitmap: s.0,
                idCommand: s.1 as i32,
                fsState: TBSTATE_ENABLED as u8,
                fsStyle: 0,
                bReserved: [0; 6],
                dwData: 0,
                iString: l.as_ptr() as isize,
            })
            .collect();
        SendMessageW(toolbar, TB_ADDBUTTONSW, Some(WPARAM(buttons.len())), Some(LPARAM(buttons.as_ptr() as isize)));
        SendMessageW(toolbar, TB_AUTOSIZE, None, None);
    }

    let btn_cls = to_wide("BUTTON");
    let up_btn = child(hwnd, hinst, Default::default(), PCWSTR(btn_cls.as_ptr()), WINDOW_STYLE(BS_ICON as u32), IDC_UP_BTN);
    unsafe {
        SendMessageW(up_btn, BM_SETIMAGE, Some(WPARAM(IMAGE_ICON.0 as usize)), Some(LPARAM(icons.up_icon.0 as isize)));
    }
    let st_cls = to_wide("STATIC");
    let addr_icon = child(hwnd, hinst, Default::default(), PCWSTR(st_cls.as_ptr()), WINDOW_STYLE(0x0003 | 0x0200), IDC_ADDR_ICON);
    let cb_cls = to_wide("COMBOBOX");
    let addr = child(
        hwnd,
        hinst,
        Default::default(),
        PCWSTR(cb_cls.as_ptr()),
        WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWN as u32 | CBS_AUTOHSCROLL as u32),
        IDC_ADDR,
    );
    let addr_edit;
    unsafe {
        SendMessageW(addr, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        let ecls = to_wide("Edit");
        addr_edit = FindWindowExW(Some(addr), None, PCWSTR(ecls.as_ptr()), None).unwrap_or_default();
        let prev = SetWindowLongPtrW(addr_edit, GWLP_WNDPROC, addr_edit_proc as *const () as isize);
        SetWindowLongPtrW(addr_edit, GWLP_USERDATA, prev);
    }

    let tv_cls = to_wide("SysTreeView32");
    let treeview = child(
        hwnd,
        hinst,
        WS_EX_CLIENTEDGE,
        PCWSTR(tv_cls.as_ptr()),
        WS_TABSTOP | WINDOW_STYLE(TVS_HASBUTTONS | TVS_HASLINES | TVS_LINESATROOT | TVS_SHOWSELALWAYS),
        IDC_TREEVIEW,
    );
    unsafe {
        SendMessageW(treeview, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        SendMessageW(treeview, TVM_SETIMAGELIST, Some(WPARAM(TVSIL_NORMAL as usize)), Some(LPARAM(icons.sys_small.0 as isize)));
    }

    let lv_cls = to_wide("SysListView32");
    let listview = child(hwnd, hinst, WS_EX_CLIENTEDGE, PCWSTR(lv_cls.as_ptr()), WS_TABSTOP | WINDOW_STYLE(LVS_REPORT | LVS_SHOWSELALWAYS), IDC_LISTVIEW);
    unsafe {
        SendMessageW(listview, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        SendMessageW(listview, LVM_SETIMAGELIST, Some(WPARAM(LVSIL_SMALL as usize)), Some(LPARAM(icons.sys_small.0 as isize)));
        SendMessageW(listview, LVM_SETIMAGELIST, Some(WPARAM(LVSIL_NORMAL as usize)), Some(LPARAM(icons.sys_large.0 as isize)));
        let cols = [
            ("Name", 260, LVCFMT_LEFT),
            ("Size", 100, LVCFMT_RIGHT),
            ("Packed", 100, LVCFMT_RIGHT),
            ("Type", 150, LVCFMT_LEFT),
            ("Modified", 130, LVCFMT_LEFT),
            ("CRC32", 80, LVCFMT_LEFT),
        ];
        for (idx, (title, width, fmt)) in cols.iter().enumerate() {
            let mut wt = to_wide(i18n::t(title));
            let col = LVCOLUMNW {
                mask: LVCF_TEXT | LVCF_WIDTH | LVCF_FMT | LVCF_SUBITEM,
                fmt: *fmt,
                cx: sc(*width),
                pszText: PWSTR(wt.as_mut_ptr()),
                iSubItem: idx as i32,
                ..Default::default()
            };
            SendMessageW(listview, LVM_INSERTCOLUMNW, Some(WPARAM(idx)), Some(LPARAM(&col as *const _ as isize)));
        }
    }

    let statusbar = child(hwnd, hinst, Default::default(), STATUSCLASSNAMEW, WINDOW_STYLE(0), IDC_STATUSBAR);
    unsafe {
        SendMessageW(statusbar, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    }

    let state = AppState {
        hwnd,
        hmenu,
        toolbar,
        up_btn,
        addr_icon,
        addr,
        addr_edit,
        treeview,
        listview,
        statusbar,
        icons,
        settings,
        archive: None,
        archive_folder: String::new(),
        disk_folder: PathBuf::from("C:\\"),
        rows: Vec::new(),
        sort_col: SortCol::Name,
        sort_asc: true,
        tree_paths: Vec::new(),
        suppress_tree_sel: false,
        active_job: None,
        temp_files: Vec::new(),
        temp_dirs: Vec::new(),
        batch: VecDeque::new(),
        batch_mode: false,
        dragging: false,
        update_busy: false,
    };
    state.apply_list_style();
    state.fill_history();
    state
}

unsafe extern "system" fn addr_edit_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let prev = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if msg == WM_KEYDOWN && wparam.0 == VK_RETURN.0 as usize {
        if let Ok(combo) = GetParent(hwnd) {
            if let Ok(main) = GetParent(combo) {
                let _ = PostMessageW(Some(main), WM_APP_ADDR_ENTER, WPARAM(0), LPARAM(0));
            }
        }
        return LRESULT(0);
    }
    if msg == WM_CHAR && (wparam.0 == 13 || wparam.0 == 10) {
        return LRESULT(0);
    }
    let proc_fn: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = std::mem::transmute(prev);
    proc_fn(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn main_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;
    if let Some(r) = theme::menu_bar_msg(hwnd, msg, wparam, lparam) {
        return r;
    }
    match msg {
        WM_ERASEBKGND => {
            if let Some(r) = theme::erase(hwnd, wparam) {
                return r;
            }
        }
        0x0133..=0x0138 => {
            if let Some(r) = theme::ctl_color(msg, wparam) {
                return r;
            }
        }
        WM_SETTINGCHANGE => {
            // Windows switched between light and dark apps.
            if state.settings.theme == theme::THEME_SYSTEM && lparam.0 != 0 {
                let what = PCWSTR(lparam.0 as *const u16).to_string().unwrap_or_default();
                if what == "ImmersiveColorSet" {
                    state.set_theme(theme::THEME_SYSTEM);
                }
            }
        }
        WM_SIZE => {
            state.layout();
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            dialogs::set_dpi((wparam.0 & 0xFFFF) as u32);
            let r = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            state.layout();
            return LRESULT(0);
        }
        WM_SETFOCUS => {
            let _ = SetFocus(Some(state.listview));
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u16;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u16;
            if id == IDC_ADDR {
                if code == CBN_SELENDOK as u16 {
                    let i = SendMessageW(state.addr, CB_GETCURSEL, None, None).0;
                    if i >= 0 {
                        let len = SendMessageW(state.addr, CB_GETLBTEXTLEN, Some(WPARAM(i as usize)), None).0.max(0) as usize;
                        let mut buf = vec![0u16; len + 1];
                        SendMessageW(state.addr, CB_GETLBTEXT, Some(WPARAM(i as usize)), Some(LPARAM(buf.as_mut_ptr() as isize)));
                        let target = String::from_utf16_lossy(&buf[..len]);
                        let _ = PostMessageW(Some(hwnd), WM_APP_ADDR_ENTER, WPARAM(1), LPARAM(Box::into_raw(Box::new(target)) as isize));
                    }
                }
                return LRESULT(0);
            }
            if id == IDC_UP_BTN {
                state.go_up();
                let _ = SetFocus(Some(state.listview));
                return LRESULT(0);
            }
            if state.handle_command(id) {
                return LRESULT(0);
            }
        }
        WM_APP_UPDATE => {
            let outcome = *Box::from_raw(lparam.0 as *mut update::Outcome);
            state.on_update(wparam.0, outcome);
            return LRESULT(0);
        }
        WM_APP_ADDR_ENTER => {
            let target = if wparam.0 == 1 { *Box::from_raw(lparam.0 as *mut String) } else { get_text(state.addr_edit) };
            state.navigate_address(&target);
            let _ = SetFocus(Some(state.listview));
            return LRESULT(0);
        }
        WM_NOTIFY => {
            let nm = &*(lparam.0 as *const NMHDR);
            if nm.hwndFrom == state.toolbar && nm.code == NM_CUSTOMDRAW {
                return theme::toolbar_custom_draw(lparam);
            }
            if nm.hwndFrom == state.listview {
                match nm.code {
                    NM_DBLCLK | NM_RETURN => {
                        state.activate_selected();
                        return LRESULT(0);
                    }
                    NM_RCLICK => {
                        state.show_list_context_menu();
                        return LRESULT(0);
                    }
                    LVN_KEYDOWN => {
                        let kd = &*(lparam.0 as *const NMLVKEYDOWN);
                        if kd.wVKey == VK_BACK.0 {
                            state.go_up();
                        }
                    }
                    LVN_ITEMCHANGED => {
                        state.update_commands();
                        state.update_status();
                    }
                    LVN_BEGINDRAG => {
                        state.begin_drag();
                        return LRESULT(0);
                    }
                    LVN_COLUMNCLICK => {
                        let nmlv = &*(lparam.0 as *const NMLISTVIEW);
                        let col = match nmlv.iSubItem {
                            1 => SortCol::Size,
                            2 => SortCol::Packed,
                            3 => SortCol::Type,
                            4 => SortCol::Modified,
                            5 => SortCol::Crc,
                            _ => SortCol::Name,
                        };
                        if state.sort_col == col {
                            state.sort_asc = !state.sort_asc;
                        } else {
                            state.sort_col = col;
                            state.sort_asc = true;
                        }
                        state.refresh_list();
                        return LRESULT(0);
                    }
                    _ => {}
                }
            } else if nm.hwndFrom == state.treeview {
                if nm.code == TVN_ITEMEXPANDINGW {
                    let nmtv = &*(lparam.0 as *const NMTREEVIEWW);
                    if nmtv.action.0 & TVE_EXPAND.0 != 0 {
                        state.populate_disk_node(nmtv.itemNew.hItem);
                    }
                } else if nm.code == TVN_SELCHANGEDW && !state.suppress_tree_sel {
                    let nmtv = &*(lparam.0 as *const NMTREEVIEWW);
                    if let Some(path_str) = state.tree_item_path(nmtv.itemNew.hItem) {
                        if state.archive.is_some() {
                            state.archive_folder = path_str;
                            state.refresh_list();
                        } else {
                            let p = PathBuf::from(path_str);
                            if p.is_dir() {
                                state.set_disk_folder(p, false);
                            }
                        }
                    }
                }
            }
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut c_void);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let mut dropped = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; (len + 1) as usize];
                    DragQueryFileW(hdrop, i, Some(&mut buf));
                    dropped.push(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])));
                }
            }
            DragFinish(hdrop);
            let from_self = dropped.iter().all(|p| state.temp_dirs.iter().any(|d| p.starts_with(d)));
            if !state.dragging && !from_self {
                state.handle_drop(dropped);
            }
            return LRESULT(0);
        }
        WM_APP_JOB_PROGRESS => {
            let item_ptr = lparam.0 as *mut String;
            let item_name = if !item_ptr.is_null() { Some(*Box::from_raw(item_ptr)) } else { None };
            if let Some((ref mut pw, _, _)) = state.active_job {
                pw.update(wparam.0, item_name.as_deref());
            }
            return LRESULT(0);
        }
        WM_APP_ASK_REPLACE => {
            let req = state.active_job.as_ref().and_then(|(_, c, _)| c.replace_req.lock().unwrap().take());
            if let Some((existing, new_size, new_time)) = req {
                let parent = state.active_job.as_ref().map(|j| j.0.hwnd).unwrap_or(hwnd);
                let decision = ask_replace_dialog(parent, &existing, new_size, new_time);
                if let Some((_, ref ctrl, _)) = state.active_job {
                    *ctrl.replace_ans.lock().unwrap() = Some(decision);
                    ctrl.replace_cv.notify_all();
                }
            }
            return LRESULT(0);
        }
        WM_APP_JOB_DONE => {
            let outcome = *Box::from_raw(lparam.0 as *mut JobOutcome);
            state.finish_job(outcome);
            return LRESULT(0);
        }
        WM_CLOSE => {
            if state.active_job.is_some() {
                if let Some((_, ref c, _)) = state.active_job {
                    c.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                return LRESULT(0);
            }
            if !state.batch_mode {
                let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                if GetWindowPlacement(hwnd, &mut wp).is_ok() {
                    let r = wp.rcNormalPosition;
                    let un = |v: i32| v * 96 / dialogs::dpi() as i32;
                    state.settings.win_x = un(r.left);
                    state.settings.win_y = un(r.top);
                    state.settings.win_w = un(r.right - r.left);
                    state.settings.win_h = un(r.bottom - r.top);
                    state.settings.maximized = wp.showCmd == SW_SHOWMAXIMIZED.0 as u32;
                }
                state.settings.save();
            }
            for p in &state.temp_files {
                let _ = fs::remove_file(p);
            }
            for d in &state.temp_dirs {
                let _ = fs::remove_dir_all(d);
            }
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ============================================================================
// AppState
// ============================================================================

impl AppState {
    fn layout(&self) {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;

            SendMessageW(self.toolbar, TB_AUTOSIZE, None, None);
            let mut tb_rc = RECT::default();
            let _ = GetWindowRect(self.toolbar, &mut tb_rc);
            let tb_h = tb_rc.bottom - tb_rc.top;

            SendMessageW(self.statusbar, WM_SIZE, None, None);
            let mut sb_rc = RECT::default();
            let _ = GetWindowRect(self.statusbar, &mut sb_rc);
            let sb_h = sb_rc.bottom - sb_rc.top;
            let parts = [sc(44), (w - sc(170)).max(sc(200)), -1];
            SendMessageW(self.statusbar, SB_SETPARTS, Some(WPARAM(parts.len())), Some(LPARAM(parts.as_ptr() as isize)));

            let mut cb_rc = RECT::default();
            let _ = GetWindowRect(self.addr, &mut cb_rc);
            let bar_h = (cb_rc.bottom - cb_rc.top).max(sc(22));
            let bar_y = tb_h + sc(3);
            let up_w = bar_h + sc(4);
            let icon_w = sc(22);
            let x_icon = sc(4) + up_w + sc(4);
            let x_addr = x_icon + icon_w + sc(2);
            let _ = MoveWindow(self.up_btn, sc(4), bar_y, up_w, bar_h, true);
            let _ = MoveWindow(self.addr_icon, x_icon, bar_y, icon_w, bar_h, true);
            let _ = MoveWindow(self.addr, x_addr, bar_y, (w - x_addr - sc(4)).max(sc(80)), sc(320), true);

            let body_y = bar_y + bar_h + sc(4);
            let body_h = (h - body_y - sb_h).max(sc(40));
            if self.settings.show_tree {
                let tree_w = sc(230).min(w / 3);
                let _ = ShowWindow(self.treeview, SW_SHOW);
                let _ = MoveWindow(self.treeview, 0, body_y, tree_w, body_h, true);
                let _ = MoveWindow(self.listview, tree_w + sc(3), body_y, (w - tree_w - sc(3)).max(sc(80)), body_h, true);
            } else {
                let _ = ShowWindow(self.treeview, SW_HIDE);
                let _ = MoveWindow(self.listview, 0, body_y, w, body_h, true);
            }
        }
    }

    fn apply_list_style(&self) {
        let mut ex = LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER | LVS_EX_HEADERDRAGDROP;
        if self.settings.grid_lines {
            ex |= LVS_EX_GRIDLINES;
        }
        unsafe {
            let all = LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER | LVS_EX_HEADERDRAGDROP | LVS_EX_GRIDLINES;
            SendMessageW(self.listview, LVM_SETEXTENDEDLISTVIEWSTYLE, Some(WPARAM(all as usize)), Some(LPARAM(ex as isize)));
            // LVM_SETVIEW: 1 = details, 3 = list
            let view = if self.settings.list_mode == 1 { 3 } else { 1 };
            SendMessageW(self.listview, 0x108E, Some(WPARAM(view)), None);
        }
    }

    fn rebuild_menu(&mut self) {
        let new_menu = build_menu_bar(&self.settings);
        unsafe {
            let _ = SetMenu(self.hwnd, Some(new_menu));
            let _ = DestroyMenu(self.hmenu);
        }
        self.hmenu = new_menu;
        self.update_commands();
    }

    fn fill_history(&self) {
        unsafe {
            SendMessageW(self.addr, CB_RESETCONTENT, None, None);
            for h in &self.settings.history {
                let w = to_wide(h);
                SendMessageW(self.addr, CB_ADDSTRING, None, Some(LPARAM(w.as_ptr() as isize)));
            }
        }
    }

    fn remember_location(&mut self, loc: &str) {
        self.settings.push_history(loc);
        self.fill_history();
        set_text(self.addr_edit, loc);
    }

    fn handle_command(&mut self, id: u16) -> bool {
        if self.active_job.is_some() {
            return true;
        }
        match id {
            IDM_OPEN => {
                if let Some(p) = pick_open_archive(self.hwnd) {
                    self.open_path(&p);
                }
            }
            IDM_SAVE_COPY => self.cmd_save_copy(),
            IDM_CLOSE_ARCHIVE => {
                let dir = self.disk_folder.clone();
                self.show_disk_folder(dir);
            }
            IDM_CHANGE_DRIVE => self.cmd_change_drive(),
            IDM_CHANGE_FOLDER => {
                if let Some(p) = pick_folder(self.hwnd, "Select folder") {
                    self.show_disk_folder(p);
                }
            }
            IDM_PASSWORD => self.cmd_password(),
            IDM_COPY_FILES => self.cmd_copy_files(),
            IDM_PASTE_FILES => self.cmd_paste_files(),
            IDM_EXIT => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            IDM_ADD => self.cmd_add(),
            IDM_EXTRACT => self.cmd_extract(),
            IDM_EXTRACT_HERE => self.cmd_extract_here(),
            IDM_TEST => self.cmd_test(),
            IDM_VIEW => self.cmd_view(),
            IDM_DELETE => self.cmd_delete(),
            IDM_RENAME => self.cmd_rename(),
            IDM_COMMENT => self.cmd_comment(),
            IDM_SELECT_ALL => self.select_matching(None, true),
            IDM_SELECT_GROUP | IDM_DESELECT_GROUP => {
                let sel = id == IDM_SELECT_GROUP;
                let title = if sel { "Select group" } else { "Deselect group" };
                if let Some(m) = tooldlg::ask_text(self.hwnd, title, "File masks (for example *.txt;*.doc):", "*") {
                    self.select_matching(Some(&m), sel);
                }
            }
            IDM_INVERT_SEL => self.invert_selection(),
            IDM_COPY_NAMES => self.copy_selected_names(),
            IDM_FIND => self.cmd_find(),
            IDM_WIZARD => self.cmd_wizard(),
            IDM_INFO => self.cmd_info(),
            IDM_VIRUS_SCAN => self.cmd_virus_scan(),
            IDM_CONVERT => self.cmd_convert(),
            IDM_REPAIR => self.cmd_repair(),
            IDM_SFX => self.cmd_sfx(),
            IDM_REPORT => self.cmd_report(),
            IDM_BENCHMARK => self.cmd_benchmark(),
            IDM_SETTINGS => self.cmd_settings(),
            IDM_TOGGLE_TREE => {
                self.settings.show_tree = !self.settings.show_tree;
                self.layout();
                self.rebuild_tree();
                self.update_commands();
            }
            IDM_VIEW_DETAILS | IDM_VIEW_LIST => {
                self.settings.list_mode = if id == IDM_VIEW_LIST { 1 } else { 0 };
                self.apply_list_style();
                self.update_commands();
            }
            IDM_GRID_LINES => {
                self.settings.grid_lines = !self.settings.grid_lines;
                self.apply_list_style();
                self.update_commands();
            }
            IDM_REFRESH => self.refresh_location(),
            IDM_THEME_SYSTEM | IDM_THEME_LIGHT | IDM_THEME_DARK => {
                self.set_theme((id - IDM_THEME_SYSTEM) as usize);
                self.settings.save();
            }
            IDM_LANG_AUTO | IDM_LANG_EN | IDM_LANG_HE => self.set_language((id - IDM_LANG_AUTO) as usize),
            IDM_FAV_ADD => self.cmd_fav_add(),
            IDM_FAV_ORGANIZE => {
                if let Some(list) = tooldlg::organize_list(self.hwnd, "Organize favorites", &self.settings.favorites) {
                    self.settings.favorites = list;
                    self.rebuild_menu();
                }
            }
            IDM_HELP => open_url(HELP_URL),
            IDM_HOMEPAGE => open_url(HOME_URL),
            IDM_CHECK_UPDATES => self.cmd_check_updates(),
            IDM_ABOUT => tooldlg::about(self.hwnd, self.icons.app_large),
            id if (IDM_RECENT_BASE..IDM_RECENT_BASE + 8).contains(&id) => {
                if let Some(p) = self.settings.recent.get((id - IDM_RECENT_BASE) as usize).cloned() {
                    let p = PathBuf::from(p);
                    if p.exists() {
                        self.open_path(&p);
                    } else {
                        msg_err(self.hwnd, "Stratum", &trf!("Cannot find {}", p.display()));
                        self.settings.recent.retain(|r| Path::new(r) != p);
                        self.rebuild_menu();
                    }
                }
            }
            id if (IDM_FAV_BASE..IDM_FAV_BASE + 64).contains(&id) => {
                if let Some(p) = self.settings.favorites.get((id - IDM_FAV_BASE) as usize).cloned() {
                    self.navigate_address(&p);
                }
            }
            id if (IDM_DRIVE_BASE..IDM_DRIVE_BASE + 26).contains(&id) => {
                let letter = (b'A' + (id - IDM_DRIVE_BASE) as u8) as char;
                self.show_disk_folder(PathBuf::from(format!("{letter}:\\")));
            }
            _ => return false,
        }
        true
    }

    // ------------------------------------------------------------------
    // Navigation
    // ------------------------------------------------------------------

    fn open_path(&mut self, path: &Path) {
        if path.is_dir() {
            self.show_disk_folder(path.to_path_buf());
        } else if detect_kind(path).is_some() {
            self.open_archive(path);
        } else if let Some(parent) = path.parent() {
            self.show_disk_folder(parent.to_path_buf());
            self.select_by_name(&path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        }
    }

    /// Opens an archive for listing, asking for a password when the index itself is encrypted.
    fn open_with_password(&self, path: &Path) -> Option<Archive> {
        let mut pw: Option<String> = None;
        loop {
            match Archive::open(path, pw.as_deref()) {
                Ok(arc) => return Some(arc),
                Err(e) if e.is_password() => {
                    let hint = matches!(e, Error::WrongPassword).then_some("The password is incorrect. Enter password for the encrypted file:");
                    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("archive");
                    pw = Some(ask_password(self.hwnd, name, hint)?);
                }
                Err(e) => {
                    msg_err(self.hwnd, "Stratum", &format!("{}\n\n{}", path.display(), i18n::err(&e)));
                    return None;
                }
            }
        }
    }

    fn open_archive(&mut self, path: &Path) {
        let Some(arc) = self.open_with_password(path) else {
            return;
        };
        let pstr = path.to_string_lossy().into_owned();
        self.settings.push_recent(&pstr);
        if let Some(parent) = path.parent() {
            self.disk_folder = parent.to_path_buf();
        }
        self.archive = Some(arc);
        self.archive_folder.clear();
        self.rebuild_menu();
        self.rebuild_tree();
        self.refresh_list();
        self.remember_location(&pstr);
    }

    /// Before extracting, testing or viewing files of an archive that has encrypted entries.
    fn ensure_password(&mut self) -> bool {
        let hwnd = self.hwnd;
        let Some(arc) = self.archive.as_mut() else {
            return false;
        };
        if arc.has_encrypted_entries() && arc.password().is_none() {
            let name = arc.path().file_name().and_then(|s| s.to_str()).unwrap_or("archive").to_string();
            match ask_password(hwnd, &name, Some("Enter password for the encrypted file:")) {
                Some(p) => arc.set_password(Some(p)),
                None => return false,
            }
        }
        true
    }

    fn reload_archive(&mut self) {
        if let Some(ref mut arc) = self.archive {
            if let Err(e) = arc.reload() {
                msg_err(self.hwnd, "Stratum", &i18n::err(&e));
                let dir = self.disk_folder.clone();
                self.show_disk_folder(dir);
                return;
            }
            let tree = ArchiveTree::new(arc.entries());
            if !self.archive_folder.is_empty() && !tree.all_folders().contains(&self.archive_folder) {
                self.archive_folder.clear();
            }
        }
        self.rebuild_tree();
        self.refresh_list();
    }

    fn refresh_location(&mut self) {
        if self.archive.is_some() {
            self.reload_archive();
        } else {
            let dir = self.disk_folder.clone();
            self.set_disk_folder(dir, true);
        }
    }

    fn show_disk_folder(&mut self, folder: PathBuf) {
        self.set_disk_folder(folder, true);
    }

    fn set_disk_folder(&mut self, folder: PathBuf, sync_tree: bool) {
        let was_archive = self.archive.take().is_some();
        self.archive_folder.clear();
        self.disk_folder = folder.clone();
        self.settings.last_folder = folder.to_string_lossy().into_owned();
        if sync_tree || was_archive {
            self.rebuild_tree();
        }
        self.refresh_list();
        let loc = folder.to_string_lossy().into_owned();
        self.remember_location(&loc);
    }

    fn go_up(&mut self) {
        if self.archive.is_some() {
            if self.archive_folder.is_empty() {
                let name = self.archive.as_ref().and_then(|a| a.path().file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let dir = self.disk_folder.clone();
                self.show_disk_folder(dir);
                self.select_by_name(&name);
            } else {
                let child = self.archive_folder.rsplit('/').next().unwrap_or("").to_string();
                self.archive_folder = self.archive_folder.rsplit_once('/').map(|(p, _)| p.to_string()).unwrap_or_default();
                self.refresh_list();
                self.sync_archive_tree_selection();
                self.select_by_name(&child);
            }
        } else if let Some(parent) = self.disk_folder.parent().map(Path::to_path_buf) {
            let child = self.disk_folder.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            self.show_disk_folder(parent);
            self.select_by_name(&child);
        }
    }

    fn navigate_address(&mut self, text: &str) {
        let t = text.trim().trim_matches('"');
        if t.is_empty() {
            return;
        }
        let p = PathBuf::from(t);
        if p.is_dir() {
            self.show_disk_folder(p);
            return;
        }
        if p.is_file() && detect_kind(&p).is_some() {
            self.open_archive(&p);
            return;
        }
        // "archive.zip\folder\inside"
        let mut probe = p.clone();
        while let Some(parent) = probe.parent().map(Path::to_path_buf) {
            if probe.is_file() && detect_kind(&probe).is_some() {
                let inner = p.strip_prefix(&probe).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                let same = self.archive.as_ref().is_some_and(|a| a.path() == probe);
                if !same {
                    self.open_archive(&probe);
                }
                if self.archive.is_some() {
                    self.archive_folder = inner.trim_matches('/').to_string();
                    self.refresh_list();
                    self.sync_archive_tree_selection();
                }
                return;
            }
            probe = parent;
        }
        msg_err(self.hwnd, "Stratum", &trf!("Cannot find \"{}\".", t));
    }

    // ------------------------------------------------------------------
    // Folder tree
    // ------------------------------------------------------------------

    fn insert_tree_node(&mut self, parent: HTREEITEM, text: &str, icon: i32, path: Option<String>, has_children: bool) -> HTREEITEM {
        let param = match path {
            Some(p) => {
                self.tree_paths.push(p);
                (self.tree_paths.len() - 1) as isize
            }
            None => TREE_DUMMY,
        };
        let mut wt = to_wide(text);
        let tvis = TVINSERTSTRUCTW {
            hParent: parent,
            hInsertAfter: TVI_LAST,
            Anonymous: TVINSERTSTRUCTW_0 {
                itemex: TVITEMEXW {
                    mask: TVIF_TEXT | TVIF_IMAGE | TVIF_SELECTEDIMAGE | TVIF_PARAM | TVIF_CHILDREN,
                    pszText: PWSTR(wt.as_mut_ptr()),
                    iImage: icon,
                    iSelectedImage: icon,
                    cChildren: TVITEMEXW_CHILDREN(has_children as i32),
                    lParam: LPARAM(param),
                    ..Default::default()
                },
            },
        };
        unsafe { HTREEITEM(SendMessageW(self.treeview, TVM_INSERTITEMW, None, Some(LPARAM(&tvis as *const _ as isize))).0) }
    }

    fn tree_param(&self, item: HTREEITEM) -> Option<isize> {
        let mut it = TVITEMEXW { mask: TVIF_PARAM, hItem: item, ..Default::default() };
        unsafe {
            (SendMessageW(self.treeview, TVM_GETITEMW, None, Some(LPARAM(&mut it as *mut _ as isize))).0 != 0).then_some(it.lParam.0)
        }
    }

    fn tree_item_path(&self, item: HTREEITEM) -> Option<String> {
        let p = self.tree_param(item)?;
        (p >= 0).then(|| self.tree_paths.get(p as usize).cloned()).flatten()
    }

    fn tree_next(&self, item: HTREEITEM, flag: u32) -> HTREEITEM {
        unsafe { HTREEITEM(SendMessageW(self.treeview, TVM_GETNEXTITEM, Some(WPARAM(flag as usize)), Some(LPARAM(item.0))).0) }
    }

    fn tree_children(&self, item: HTREEITEM) -> Vec<HTREEITEM> {
        let mut out = Vec::new();
        let mut c = self.tree_next(item, 4); // TVGN_CHILD
        while c.0 != 0 {
            out.push(c);
            c = self.tree_next(c, 1); // TVGN_NEXT
        }
        out
    }

    /// Replaces the placeholder child of a disk folder node with its real subfolders.
    fn populate_disk_node(&mut self, item: HTREEITEM) {
        if self.archive.is_some() {
            return;
        }
        let kids = self.tree_children(item);
        if !(kids.len() == 1 && self.tree_param(kids[0]) == Some(TREE_DUMMY)) {
            return;
        }
        unsafe {
            SendMessageW(self.treeview, TVM_DELETEITEM, None, Some(LPARAM(kids[0].0)));
        }
        let Some(path) = self.tree_item_path(item) else {
            return;
        };
        let mut dirs: Vec<(String, PathBuf)> = fs::read_dir(&path)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                    .filter(|e| {
                        use std::os::windows::fs::MetadataExt;
                        e.metadata().map(|m| m.file_attributes() & 0x6 == 0).unwrap_or(true) // not hidden/system
                    })
                    .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort_by_key(|d| d.0.to_lowercase());
        let folder_icon = sys_icon_index("folder", true);
        let suppress = self.suppress_tree_sel;
        self.suppress_tree_sel = true;
        for (name, p) in dirs {
            let has_sub = fs::read_dir(&p).map(|mut rd| rd.any(|e| e.map(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).unwrap_or(false))).unwrap_or(false);
            let node = self.insert_tree_node(item, &name, folder_icon, Some(p.to_string_lossy().into_owned()), has_sub);
            if has_sub {
                self.insert_tree_node(node, "", 0, None, false);
            }
        }
        self.suppress_tree_sel = suppress;
    }

    fn rebuild_tree(&mut self) {
        if !self.settings.show_tree {
            return;
        }
        self.suppress_tree_sel = true;
        unsafe {
            SendMessageW(self.treeview, TVM_DELETEITEM, None, Some(LPARAM(TVI_ROOT.0)));
        }
        self.tree_paths.clear();

        if let Some(ref arc) = self.archive {
            let root_name = arc.path().file_name().and_then(|s| s.to_str()).unwrap_or("Archive").to_string();
            let root_icon = sys_icon_index(&root_name, false);
            let folders = ArchiveTree::new(arc.entries()).all_folders();
            let hroot = self.insert_tree_node(TVI_ROOT, &root_name, root_icon, Some(String::new()), !folders.is_empty());
            let folder_icon = sys_icon_index("folder", true);
            let mut node_map: std::collections::HashMap<String, HTREEITEM> = std::collections::HashMap::new();
            node_map.insert(String::new(), hroot);
            let mut sorted = folders.clone();
            sorted.sort_by_key(|f| f.to_lowercase());
            for f in sorted {
                let parent_path = f.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
                let name = f.rsplit_once('/').map(|(_, n)| n).unwrap_or(&f).to_string();
                let hparent = *node_map.get(parent_path).unwrap_or(&hroot);
                let has_kids = folders.iter().any(|o| o.len() > f.len() && o.starts_with(&f) && o.as_bytes()[f.len()] == b'/');
                let hnode = self.insert_tree_node(hparent, &name, folder_icon, Some(f.clone()), has_kids);
                node_map.insert(f, hnode);
            }
            unsafe {
                SendMessageW(self.treeview, TVM_EXPAND, Some(WPARAM(TVE_EXPAND.0 as usize)), Some(LPARAM(hroot.0)));
            }
            self.suppress_tree_sel = false;
            self.sync_archive_tree_selection();
        } else {
            let mask = unsafe { GetLogicalDrives() };
            for i in 0..26u32 {
                if mask & (1 << i) == 0 {
                    continue;
                }
                let drive = format!("{}:\\", (b'A' + i as u8) as char);
                let label = icons::display_name(&drive);
                let icon = sys_icon_index_real(&drive);
                let node = self.insert_tree_node(TVI_ROOT, &label, icon, Some(drive), true);
                self.insert_tree_node(node, "", 0, None, false);
            }
            self.expand_tree_to_disk_folder();
            self.suppress_tree_sel = false;
        }
    }

    fn expand_tree_to_disk_folder(&mut self) {
        let target = self.disk_folder.to_string_lossy().to_lowercase();
        let roots = self.tree_children(HTREEITEM(TVI_ROOT.0));
        let mut cur = roots.into_iter().find(|&r| self.tree_item_path(r).is_some_and(|p| target.starts_with(&p.to_lowercase())));
        while let Some(node) = cur {
            let node_path = self.tree_item_path(node).unwrap_or_default().to_lowercase();
            if node_path.trim_end_matches('\\') == target.trim_end_matches('\\') {
                unsafe {
                    SendMessageW(self.treeview, TVM_SELECTITEM, Some(WPARAM(9)), Some(LPARAM(node.0)));
                    SendMessageW(self.treeview, TVM_ENSUREVISIBLE, None, Some(LPARAM(node.0)));
                }
                return;
            }
            self.populate_disk_node(node);
            unsafe {
                SendMessageW(self.treeview, TVM_EXPAND, Some(WPARAM(TVE_EXPAND.0 as usize)), Some(LPARAM(node.0)));
            }
            cur = self.tree_children(node).into_iter().find(|&c| {
                self.tree_item_path(c).is_some_and(|p| {
                    let p = p.to_lowercase();
                    target == p || target.starts_with(&format!("{}\\", p.trim_end_matches('\\')))
                })
            });
        }
    }

    fn sync_archive_tree_selection(&mut self) {
        if !self.settings.show_tree || self.archive.is_none() {
            return;
        }
        let target = self.archive_folder.clone();
        let mut stack = self.tree_children(HTREEITEM(TVI_ROOT.0));
        while let Some(n) = stack.pop() {
            if self.tree_item_path(n).as_deref() == Some(target.as_str()) {
                self.suppress_tree_sel = true;
                unsafe {
                    SendMessageW(self.treeview, TVM_SELECTITEM, Some(WPARAM(9)), Some(LPARAM(n.0)));
                    SendMessageW(self.treeview, TVM_ENSUREVISIBLE, None, Some(LPARAM(n.0)));
                }
                self.suppress_tree_sel = false;
                return;
            }
            stack.extend(self.tree_children(n));
        }
    }

    // ------------------------------------------------------------------
    // File list
    // ------------------------------------------------------------------

    fn parent_row() -> DisplayRow {
        DisplayRow {
            name: "..".into(),
            full_path: String::new(),
            is_parent: true,
            is_dir: true,
            is_archive: false,
            size: 0,
            packed: 0,
            type_name: String::new(),
            modified: String::new(),
            crc: String::new(),
            entry_index: None,
        }
    }

    fn refresh_list(&mut self) {
        let mut rows = Vec::new();
        if let Some(ref arc) = self.archive {
            let addr = if self.archive_folder.is_empty() {
                arc.path().to_string_lossy().into_owned()
            } else {
                format!("{}\\{}", arc.path().display(), self.archive_folder.replace('/', "\\"))
            };
            set_text(self.addr_edit, &addr);
            let fname = arc.path().file_name().and_then(|s| s.to_str()).unwrap_or("Stratum").to_string();
            set_text(self.hwnd, &format!("{fname} - Stratum"));
            unsafe {
                SendMessageW(self.addr_icon, STM_SETICON, Some(WPARAM(self.icons.archive_icon.0 as usize)), None);
            }
            rows.push(Self::parent_row());
            let tree = ArchiveTree::new(arc.entries());
            for item in tree.list(&self.archive_folder) {
                let type_name = shellops::type_name(&item.name, item.is_dir);
                let modified = item.modified.map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
                let crc = item.crc.map(|c| format!("{c:08X}")).unwrap_or_default();
                rows.push(DisplayRow {
                    name: if item.encrypted { format!("{}*", item.name) } else { item.name },
                    full_path: item.full_path,
                    is_parent: false,
                    is_dir: item.is_dir,
                    is_archive: false,
                    size: item.size,
                    packed: item.packed,
                    type_name,
                    modified,
                    crc,
                    entry_index: item.entry_index,
                });
            }
        } else {
            set_text(self.addr_edit, &self.disk_folder.to_string_lossy());
            set_text(self.hwnd, &format!("{} - Stratum", self.disk_folder.display()));
            unsafe {
                SendMessageW(self.addr_icon, STM_SETICON, Some(WPARAM(self.icons.folder_icon.0 as usize)), None);
            }
            if self.disk_folder.parent().is_some() {
                rows.push(Self::parent_row());
            }
            if let Ok(rd) = fs::read_dir(&self.disk_folder) {
                for entry in rd.filter_map(|e| e.ok()) {
                    let p = entry.path();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let Ok(meta) = entry.metadata() else { continue };
                    {
                        use std::os::windows::fs::MetadataExt;
                        if meta.file_attributes() & 0x6 == 0x6 {
                            continue; // hidden system files, like Explorer's default
                        }
                    }
                    let is_dir = meta.is_dir();
                    let is_arc = !is_dir && is_archive_path(&p);
                    let size = if is_dir { 0 } else { meta.len() };
                    let modified = meta
                        .modified()
                        .ok()
                        .map(|st| {
                            let dt: DateTime<Local> = st.into();
                            dt.format("%Y-%m-%d %H:%M").to_string()
                        })
                        .unwrap_or_default();
                    rows.push(DisplayRow {
                        type_name: shellops::type_name(&name, is_dir),
                        name,
                        full_path: p.to_string_lossy().into_owned(),
                        is_parent: false,
                        is_dir,
                        is_archive: is_arc,
                        size,
                        packed: 0,
                        modified,
                        crc: String::new(),
                        entry_index: None,
                    });
                }
            }
        }

        let col = self.sort_col;
        let asc = self.sort_asc;
        rows.sort_by(|a, b| {
            if a.is_parent != b.is_parent {
                return b.is_parent.cmp(&a.is_parent);
            }
            if a.is_dir != b.is_dir {
                return b.is_dir.cmp(&a.is_dir);
            }
            let ord = match col {
                SortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortCol::Size => a.size.cmp(&b.size),
                SortCol::Packed => a.packed.cmp(&b.packed),
                SortCol::Type => a.type_name.cmp(&b.type_name),
                SortCol::Modified => a.modified.cmp(&b.modified),
                SortCol::Crc => a.crc.cmp(&b.crc),
            }
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            if asc {
                ord
            } else {
                ord.reverse()
            }
        });

        self.rows = rows;
        self.populate_listview();
        self.set_sort_arrow();
        self.update_commands();
        self.update_status();
    }

    fn set_sort_arrow(&self) {
        let col = match self.sort_col {
            SortCol::Name => 0,
            SortCol::Size => 1,
            SortCol::Packed => 2,
            SortCol::Type => 3,
            SortCol::Modified => 4,
            SortCol::Crc => 5,
        };
        unsafe {
            let header = HWND(SendMessageW(self.listview, 0x101F, None, None).0 as *mut c_void); // LVM_GETHEADER
            for i in 0..6 {
                let mut it = HDITEMW { mask: HDI_FORMAT, ..Default::default() };
                SendMessageW(header, 0x120B, Some(WPARAM(i)), Some(LPARAM(&mut it as *mut _ as isize))); // HDM_GETITEMW
                let mut fmt = it.fmt.0 & !(0x0400 | 0x0200);
                if i == col {
                    fmt |= if self.sort_asc { 0x0400 } else { 0x0200 };
                }
                it.fmt = windows::Win32::UI::Controls::HEADER_CONTROL_FORMAT_FLAGS(fmt);
                SendMessageW(header, 0x120C, Some(WPARAM(i)), Some(LPARAM(&it as *const _ as isize))); // HDM_SETITEMW
            }
        }
    }

    fn populate_listview(&self) {
        unsafe {
            SendMessageW(self.listview, WM_SETREDRAW, Some(WPARAM(0)), None);
            SendMessageW(self.listview, LVM_DELETEALLITEMS, None, None);
            let in_disk = self.archive.is_none();
            for (idx, row) in self.rows.iter().enumerate() {
                let i_image = if row.is_parent || row.is_dir {
                    sys_icon_index("folder", true)
                } else if in_disk && matches!(Path::new(&row.name).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("exe" | "lnk" | "ico" | "url" | "msi")) {
                    sys_icon_index_real(&row.full_path)
                } else {
                    sys_icon_index(row.name.trim_end_matches('*'), false)
                };
                let mut wname = to_wide(&row.name);
                let lvi = LVITEMW {
                    mask: LVIF_TEXT | LVIF_IMAGE | LVIF_PARAM,
                    iItem: idx as i32,
                    pszText: PWSTR(wname.as_mut_ptr()),
                    iImage: i_image,
                    lParam: LPARAM(idx as isize),
                    ..Default::default()
                };
                SendMessageW(self.listview, LVM_INSERTITEMW, None, Some(LPARAM(&lvi as *const _ as isize)));
                if row.is_parent {
                    continue;
                }
                let size_s = if row.is_dir && row.size == 0 { String::new() } else { fmt_num(row.size) };
                let packed_s = if row.is_dir || in_disk { String::new() } else { fmt_num(row.packed) };
                self.set_subitem(idx as i32, 1, &size_s);
                self.set_subitem(idx as i32, 2, &packed_s);
                self.set_subitem(idx as i32, 3, &row.type_name);
                self.set_subitem(idx as i32, 4, &row.modified);
                self.set_subitem(idx as i32, 5, &row.crc);
            }
            SendMessageW(self.listview, WM_SETREDRAW, Some(WPARAM(1)), None);
            if !self.rows.is_empty() {
                self.set_item_state(0, 0x0001, 0x0001); // focus the first row
            }
        }
    }

    unsafe fn set_subitem(&self, item: i32, sub: i32, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut w = to_wide(text);
        let lvi = LVITEMW { iSubItem: sub, pszText: PWSTR(w.as_mut_ptr()), ..Default::default() };
        SendMessageW(self.listview, LVM_SETITEMTEXTW, Some(WPARAM(item as usize)), Some(LPARAM(&lvi as *const _ as isize)));
    }

    fn set_item_state(&self, item: usize, state: u32, mask: u32) {
        let lvi = LVITEMW {
            state: LIST_VIEW_ITEM_STATE_FLAGS(state),
            stateMask: LIST_VIEW_ITEM_STATE_FLAGS(mask),
            ..Default::default()
        };
        unsafe {
            SendMessageW(self.listview, 0x102B, Some(WPARAM(item)), Some(LPARAM(&lvi as *const _ as isize))); // LVM_SETITEMSTATE
        }
    }

    fn select_by_name(&self, name: &str) {
        if name.is_empty() {
            return;
        }
        if let Some(i) = self.rows.iter().position(|r| r.name.trim_end_matches('*').eq_ignore_ascii_case(name)) {
            self.set_item_state(usize::MAX, 0, 0x0003);
            self.set_item_state(i, 0x0003, 0x0003);
            unsafe {
                SendMessageW(self.listview, 0x1013, Some(WPARAM(i)), Some(LPARAM(0))); // LVM_ENSUREVISIBLE
            }
        }
    }

    fn selected_rows(&self) -> Vec<&DisplayRow> {
        let mut out = Vec::new();
        unsafe {
            let mut idx: isize = -1;
            loop {
                idx = SendMessageW(self.listview, 0x100C, Some(WPARAM(idx as usize)), Some(LPARAM(0x0002))).0;
                if idx < 0 {
                    break;
                }
                if let Some(r) = self.rows.get(idx as usize) {
                    if !r.is_parent {
                        out.push(r);
                    }
                }
            }
        }
        out
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected_rows().into_iter().map(|r| PathBuf::from(&r.full_path)).collect()
    }

    fn selected_archives_on_disk(&self) -> Vec<PathBuf> {
        self.selected_rows().into_iter().filter(|r| r.is_archive).map(|r| PathBuf::from(&r.full_path)).collect()
    }

    fn selected_indexes_in_archive(&self) -> Option<Vec<usize>> {
        let arc = self.archive.as_ref()?;
        let sel = self.selected_rows();
        if sel.is_empty() {
            return None;
        }
        let paths: Vec<&str> = sel.iter().map(|r| r.full_path.as_str()).collect();
        Some(ArchiveTree::new(arc.entries()).indexes_under(&paths))
    }

    fn focused_row(&self) -> Option<DisplayRow> {
        let i = unsafe { SendMessageW(self.listview, 0x100C, Some(WPARAM(usize::MAX)), Some(LPARAM(0x0001))).0 }; // LVNI_FOCUSED
        let i = if i < 0 { unsafe { SendMessageW(self.listview, 0x100C, Some(WPARAM(usize::MAX)), Some(LPARAM(0x0002))).0 } } else { i };
        (i >= 0).then(|| self.rows.get(i as usize).cloned()).flatten()
    }

    fn activate_selected(&mut self) {
        let Some(row) = self.focused_row() else {
            return;
        };
        if row.is_parent {
            self.go_up();
            return;
        }
        if self.archive.is_some() {
            if row.is_dir {
                self.archive_folder = row.full_path;
                self.refresh_list();
                self.sync_archive_tree_selection();
            } else {
                self.view_entry(&row);
            }
        } else if row.is_dir {
            self.show_disk_folder(PathBuf::from(row.full_path));
        } else if row.is_archive {
            self.open_archive(Path::new(&row.full_path));
        } else {
            shellops::shell_open(&row.full_path);
        }
    }

    fn handle_drop(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if paths.len() == 1 && self.archive.is_none() && paths[0].is_file() && detect_kind(&paths[0]).is_some() {
            self.open_archive(&paths[0]);
            return;
        }
        if let Some(ref arc) = self.archive {
            if arc.kind().can_modify() {
                let names: Vec<String> = paths.iter().filter_map(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).collect();
                if !msg_confirm(self.hwnd, "Stratum", &trf!("Add {} to {}?", names.join(", "), arc.path().file_name().and_then(|s| s.to_str()).unwrap_or(""))) {
                    return;
                }
                self.add_to_current(paths);
                return;
            }
        }
        self.create_archive_from(paths);
    }

    fn add_to_current(&mut self, paths: Vec<PathBuf>) {
        let mods = Modification {
            add: paths,
            add_to_folder: self.archive_folder.clone(),
            level: Level::ALL.get(self.settings.default_level).copied().unwrap_or(Level::Normal),
            password: self.archive.as_ref().and_then(|a| a.password().map(String::from)),
            ..Default::default()
        };
        self.run_modify(mods, "Adding");
    }

    fn select_matching(&self, masks: Option<&str>, select: bool) {
        let list = masks.map(mask::parse_list);
        for (i, r) in self.rows.iter().enumerate() {
            if r.is_parent {
                continue;
            }
            let hit = match &list {
                None => true,
                Some(m) => mask::matches_any(r.name.trim_end_matches('*'), m),
            };
            if hit {
                self.set_item_state(i, if select { 0x0002 } else { 0 }, 0x0002);
            }
        }
    }

    fn invert_selection(&self) {
        for (i, r) in self.rows.iter().enumerate() {
            if r.is_parent {
                continue;
            }
            let cur = unsafe { SendMessageW(self.listview, 0x102C, Some(WPARAM(i)), Some(LPARAM(0x0002))).0 };
            self.set_item_state(i, if cur != 0 { 0 } else { 0x0002 }, 0x0002);
        }
    }

    fn copy_selected_names(&self) {
        let base = self.archive.as_ref().map(|a| a.path().to_path_buf());
        let names: Vec<String> = self
            .selected_rows()
            .into_iter()
            .map(|r| match &base {
                Some(b) => format!("{}\\{}", b.display(), r.full_path.replace('/', "\\")),
                None => r.full_path.clone(),
            })
            .collect();
        if names.is_empty() {
            return;
        }
        let wide = to_wide(&names.join("\r\n"));
        unsafe {
            if OpenClipboard(Some(self.hwnd)).is_ok() {
                let _ = EmptyClipboard();
                if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
                    let ptr = GlobalLock(hmem);
                    if !ptr.is_null() {
                        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
                        let _ = GlobalUnlock(hmem);
                        let _ = SetClipboardData(13, Some(windows::Win32::Foundation::HANDLE(hmem.0)));
                    }
                }
                let _ = CloseClipboard();
            }
        }
    }

    fn show_list_context_menu(&mut self) {
        unsafe {
            let pop = CreatePopupMenu().unwrap();
            if self.archive.is_some() {
                add_menu_item(pop, IDM_VIEW, "&View file\tAlt+V");
                add_menu_item(pop, IDM_EXTRACT, "&Extract to the specified folder\tAlt+E");
                add_menu_item(pop, IDM_EXTRACT_HERE, "Extract &without confirmation\tAlt+W");
                add_menu_item(pop, IDM_TEST, "&Test archived files\tAlt+T");
                add_menu_sep(pop);
                add_menu_item(pop, IDM_ADD, "&Add files to archive\tAlt+A");
                add_menu_item(pop, IDM_DELETE, "&Delete files\tDel");
                add_menu_item(pop, IDM_RENAME, "&Rename\tF2");
                add_menu_sep(pop);
                add_menu_item(pop, IDM_COPY_FILES, "&Copy files to clipboard\tCtrl+C");
                add_menu_item(pop, IDM_COPY_NAMES, "Copy full &names to clipboard");
                add_menu_item(pop, IDM_SELECT_ALL, "Select a&ll\tCtrl+A");
                add_menu_sep(pop);
                add_menu_item(pop, IDM_INFO, "Show &information\tAlt+I");
            } else {
                add_menu_item(pop, IDM_ADD, "&Add files to archive\tAlt+A");
                if !self.selected_archives_on_disk().is_empty() {
                    add_menu_item(pop, IDM_EXTRACT, "&Extract to the specified folder\tAlt+E");
                    add_menu_item(pop, IDM_TEST, "&Test archived files\tAlt+T");
                    add_menu_item(pop, IDM_CONVERT, "&Convert archives\tAlt+Q");
                    add_menu_item(pop, IDM_REPAIR, "&Repair archive\tAlt+R");
                }
                add_menu_sep(pop);
                add_menu_item(pop, IDM_DELETE, "&Delete files\tDel");
                add_menu_item(pop, IDM_RENAME, "&Rename\tF2");
                add_menu_sep(pop);
                add_menu_item(pop, IDM_COPY_FILES, "&Copy files to clipboard\tCtrl+C");
                add_menu_item(pop, IDM_PASTE_FILES, "Pas&te files from clipboard\tCtrl+V");
                add_menu_item(pop, IDM_COPY_NAMES, "Copy full &names to clipboard");
                add_menu_item(pop, IDM_SELECT_ALL, "Select a&ll\tCtrl+A");
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = TrackPopupMenu(pop, popup_flags(), pt.x, pt.y, Some(0), self.hwnd, None);
            let _ = DestroyMenu(pop);
        }
    }

    fn update_commands(&self) {
        let in_arc = self.archive.is_some();
        let can_mod = self.archive.as_ref().is_some_and(|a| a.kind().can_modify());
        let can_cmt = self.archive.as_ref().is_some_and(|a| a.kind().can_edit_comment());
        let sel = self.selected_rows();
        let has_sel = !sel.is_empty();
        let one_file = sel.len() == 1 && !sel[0].is_dir;
        let disk_archives = !in_arc && sel.iter().any(|r| r.is_archive);
        let one_disk_archive = !in_arc && sel.len() == 1 && sel[0].is_archive;

        let rules: [(u16, bool); 22] = [
            (IDM_ADD, !in_arc || can_mod),
            (IDM_EXTRACT, in_arc || disk_archives),
            (IDM_EXTRACT_HERE, in_arc || disk_archives),
            (IDM_TEST, in_arc || disk_archives),
            (IDM_VIEW, one_file),
            (IDM_DELETE, if in_arc { can_mod && has_sel } else { has_sel }),
            (IDM_RENAME, if in_arc { can_mod && sel.len() == 1 } else { sel.len() == 1 }),
            (IDM_COMMENT, can_cmt),
            (IDM_INFO, in_arc || one_disk_archive),
            (IDM_VIRUS_SCAN, in_arc || one_disk_archive),
            (IDM_CONVERT, in_arc || disk_archives),
            (IDM_REPAIR, in_arc || one_disk_archive),
            (IDM_SFX, in_arc || one_disk_archive),
            (IDM_REPORT, in_arc),
            (IDM_CLOSE_ARCHIVE, in_arc),
            (IDM_SAVE_COPY, in_arc),
            (IDM_PASSWORD, in_arc),
            (IDM_COPY_FILES, has_sel),
            (IDM_PASTE_FILES, !in_arc || can_mod),
            (IDM_COPY_NAMES, has_sel),
            (IDM_FIND, true),
            (IDM_WIZARD, true),
        ];
        unsafe {
            for (id, en) in rules {
                SendMessageW(self.toolbar, TB_ENABLEBUTTON, Some(WPARAM(id as usize)), Some(LPARAM(en as isize)));
                let flag = if en { MF_BYCOMMAND | MF_ENABLED } else { MF_BYCOMMAND | MF_GRAYED };
                let _ = EnableMenuItem(self.hmenu, id as u32, flag);
            }
            let check = |id: u16, on: bool| {
                CheckMenuItem(self.hmenu, id as u32, MF_BYCOMMAND.0 | if on { MF_CHECKED.0 } else { MF_UNCHECKED.0 });
            };
            check(IDM_TOGGLE_TREE, self.settings.show_tree);
            check(IDM_GRID_LINES, self.settings.grid_lines);
            let _ = CheckMenuRadioItem(self.hmenu, IDM_THEME_SYSTEM as u32, IDM_THEME_DARK as u32, (IDM_THEME_SYSTEM as usize + self.settings.theme) as u32, MF_BYCOMMAND.0);
            let _ = CheckMenuRadioItem(self.hmenu, IDM_LANG_AUTO as u32, IDM_LANG_HE as u32, (IDM_LANG_AUTO as usize + self.settings.language) as u32, MF_BYCOMMAND.0);
            let _ = CheckMenuRadioItem(
                self.hmenu,
                IDM_VIEW_DETAILS as u32,
                IDM_VIEW_LIST as u32,
                if self.settings.list_mode == 1 { IDM_VIEW_LIST } else { IDM_VIEW_DETAILS } as u32,
                MF_BYCOMMAND.0,
            );
        }
    }

    fn update_status(&self) {
        fn plural(n: usize, word: &str) -> String {
            i18n::count(n, word, &format!("{word}s"))
        }
        let (mut folders, mut files, mut bytes) = (0usize, 0usize, 0u64);
        for r in self.rows.iter().filter(|r| !r.is_parent) {
            if r.is_dir {
                folders += 1;
            } else {
                files += 1;
                bytes += r.size;
            }
        }
        let sel = self.selected_rows();
        let text = if sel.is_empty() {
            if folders > 0 {
                trf!("Total {} and {} bytes in {}", plural(folders, "folder"), fmt_num(bytes), plural(files, "file"))
            } else {
                trf!("Total {} bytes in {}", fmt_num(bytes), plural(files, "file"))
            }
        } else {
            let sf = sel.iter().filter(|r| r.is_dir).count();
            let sfi = sel.len() - sf;
            let sb: u64 = sel.iter().filter(|r| !r.is_dir).map(|r| r.size).sum();
            let what = match (sf, sfi) {
                (0, n) => plural(n, "file"),
                (d, 0) => plural(d, "folder"),
                (d, n) => trf!("{} and {}", plural(d, "folder"), plural(n, "file")),
            };
            trf!("Selected {}, {} bytes", what, fmt_num(sb))
        };
        let right = match &self.archive {
            Some(arc) => {
                let info = arc.info();
                let packed: u64 = arc.entries().iter().map(|e| e.packed).sum();
                let unpacked: u64 = arc.entries().iter().map(|e| e.size).sum();
                let ratio = if unpacked > 0 { trf!(", ratio {}%", (packed * 100 / unpacked.max(1)).min(999)) } else { String::new() };
                format!("{}{}{}", arc.kind().display_name(), if info.solid { i18n::t(", solid") } else { "" }, ratio)
            }
            None => String::new(),
        };
        let has_pw = self.archive.as_ref().is_some_and(|a| a.password().is_some() || a.has_encrypted_entries());
        unsafe {
            let icon = if has_pw { self.icons.key_icon.0 as isize } else if self.archive.is_some() { self.icons.archive_icon.0 as isize } else { self.icons.folder_icon.0 as isize };
            SendMessageW(self.statusbar, SB_SETICON, Some(WPARAM(0)), Some(LPARAM(icon)));
            let w1 = to_wide(&text);
            let w2 = to_wide(&right);
            SendMessageW(self.statusbar, SB_SETTEXTW, Some(WPARAM(1)), Some(LPARAM(w1.as_ptr() as isize)));
            SendMessageW(self.statusbar, SB_SETTEXTW, Some(WPARAM(2)), Some(LPARAM(w2.as_ptr() as isize)));
        }
    }

    // ------------------------------------------------------------------
    // File menu commands
    // ------------------------------------------------------------------

    fn cmd_save_copy(&mut self) {
        let Some(ref arc) = self.archive else { return };
        let src = arc.path().to_path_buf();
        let name = src.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some(dest) = pick_save_archive(self.hwnd, &name) {
            if dest != src {
                if let Err(e) = fs::copy(&src, &dest) {
                    msg_err(self.hwnd, "Stratum", &e.to_string());
                }
            }
        }
    }

    fn cmd_change_drive(&mut self) {
        unsafe {
            let pop = CreatePopupMenu().unwrap();
            let mask = GetLogicalDrives();
            for i in 0..26u32 {
                if mask & (1 << i) != 0 {
                    let drive = format!("{}:\\", (b'A' + i as u8) as char);
                    add_menu_item(pop, IDM_DRIVE_BASE + i as u16, &menu_escape(&icons::display_name(&drive)));
                }
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(self.up_btn, &mut r);
            let _ = TrackPopupMenu(pop, popup_flags(), r.left, r.bottom, Some(0), self.hwnd, None);
            let _ = DestroyMenu(pop);
        }
    }

    fn cmd_password(&mut self) {
        let hwnd = self.hwnd;
        let Some(ref mut arc) = self.archive else { return };
        let name = arc.path().file_name().and_then(|s| s.to_str()).unwrap_or("archive").to_string();
        if let Some(pw) = ask_password(hwnd, &name, Some("Default password for this archive:")) {
            arc.set_password(if pw.is_empty() { None } else { Some(pw) });
            self.update_status();
        }
    }

    /// Extracts the selected archive items into a fresh temporary folder (for the clipboard
    /// and drag and drop) and returns the extracted top-level items.
    fn extract_selection_to_temp(&mut self) -> Option<Vec<PathBuf>> {
        if !self.ensure_password() {
            return None;
        }
        let names: Vec<String> = self.selected_rows().iter().map(|r| r.full_path.rsplit('/').next().unwrap_or("").to_string()).collect();
        let indexes = self.selected_indexes_in_archive()?;
        let arc = self.archive.as_ref()?;
        let dir = std::env::temp_dir().join(format!("stratum-{}-{}", std::process::id(), self.temp_dirs.len()));
        let _ = fs::remove_dir_all(&dir);
        let opts = ExtractOptions { overwrite: OverwriteMode::Overwrite, base_folder: self.archive_folder.clone(), keep_broken: false };
        let cursor = unsafe { SetCursor(LoadCursorW(None, IDC_WAIT).ok()) };
        let res = arc.extract(Some(&indexes), &dir, &opts, &mut stratum_core::NoProgress);
        unsafe {
            SetCursor(Some(cursor));
        }
        self.temp_dirs.push(dir.clone());
        match res {
            Ok(_) => Some(names.into_iter().map(|n| dir.join(n)).filter(|p| p.exists()).collect()),
            Err(e) => {
                msg_err(self.hwnd, "Stratum", &i18n::err(&e));
                None
            }
        }
    }

    fn cmd_copy_files(&mut self) {
        let files = if self.archive.is_some() { self.extract_selection_to_temp().unwrap_or_default() } else { self.selected_paths() };
        shellops::copy_files_to_clipboard(self.hwnd, &files);
    }

    fn cmd_paste_files(&mut self) {
        let files = shellops::files_from_clipboard(self.hwnd);
        if files.is_empty() {
            return;
        }
        if self.archive.as_ref().is_some_and(|a| a.kind().can_modify()) {
            self.add_to_current(files);
        } else if self.archive.is_none() {
            let dest = self.disk_folder.clone();
            for f in files {
                let Some(name) = f.file_name() else { continue };
                let mut target = dest.join(name);
                if target == f {
                    let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let ext = f.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                    target = dest.join(format!("{stem} - Copy{ext}"));
                }
                if let Err(e) = copy_recursive(&f, &target) {
                    msg_err(self.hwnd, "Stratum", &format!("{}: {e}", f.display()));
                    break;
                }
            }
            self.refresh_location();
        }
    }

    fn begin_drag(&mut self) {
        let files = if self.archive.is_some() { self.extract_selection_to_temp().unwrap_or_default() } else { self.selected_paths() };
        if files.is_empty() {
            return;
        }
        self.dragging = true;
        shellops::drag_files(&files);
        self.dragging = false;
    }

    // ------------------------------------------------------------------
    // Commands menu
    // ------------------------------------------------------------------

    fn cmd_add(&mut self) {
        if let Some(ref arc) = self.archive {
            if !arc.kind().can_modify() {
                msg_info(self.hwnd, "Stratum", &trf!("{} archives are read-only. Stratum can extract them, but the format does not allow changing them.", arc.kind().display_name()));
                return;
            }
            let picked = pick_files_multi(self.hwnd, "Select files to add to the archive");
            if !picked.is_empty() {
                self.add_to_current(picked);
            }
            return;
        }
        let sel = self.selected_paths();
        let sources = if sel.is_empty() { pick_files_multi(self.hwnd, "Select files to archive") } else { sel };
        if !sources.is_empty() {
            self.create_archive_from(sources);
        }
    }

    fn create_archive_from(&mut self, sources: Vec<PathBuf>) {
        let first = &sources[0];
        let parent = first.parent().map(Path::to_path_buf).unwrap_or_else(|| self.disk_folder.clone());
        let stem = if sources.len() == 1 {
            if first.is_dir() {
                first.file_name().and_then(|s| s.to_str()).unwrap_or("Archive").to_string()
            } else {
                first.file_stem().and_then(|s| s.to_str()).unwrap_or("Archive").to_string()
            }
        } else {
            parent.file_name().and_then(|s| s.to_str()).unwrap_or("Archive").to_string()
        };
        let fmt = CreateFormat::ALL.get(self.settings.default_format).copied().unwrap_or(CreateFormat::Zip);
        let suggested = parent.join(format!("{stem}{}", fmt.extension()));
        let Some(req) = ask_create(self.hwnd, &suggested, self.settings.default_format, self.settings.default_level) else {
            return;
        };
        let stub = sfx_stub();
        if req.make_sfx && !stub.is_file() {
            msg_err(self.hwnd, "Stratum", &format!("{}\n{}", i18n::t("The SFX module is missing:"), stub.display()));
            return;
        }
        let archive_path = req.archive_path;
        let opts = req.options;
        let (test_after, make_sfx) = (req.test_after, req.make_sfx);
        let delete = if req.delete_after { sources.clone() } else { Vec::new() };
        let open_target = if make_sfx {
            archive_path.with_extension("exe")
        } else if opts.volume_size > 0 {
            PathBuf::from(format!("{}.001", archive_path.display()))
        } else {
            archive_path.clone()
        };
        self.start_job("Creating archive", PostJobAction::OpenArchive(open_target), move |prog| {
            let created = create(&sources, &archive_path, &opts, prog)?;
            let first = created.into_iter().next().unwrap_or(archive_path.clone());
            let test = if test_after {
                let arc = Archive::open(&first, opts.password.as_deref())?;
                Some(arc.test(prog)?)
            } else {
                None
            };
            let path = if make_sfx {
                let exe = archive_path.with_extension("exe");
                tools::make_sfx(&stub, &first, &exe, &tools::SfxConfig::default())?;
                let _ = fs::remove_file(&first);
                exe
            } else {
                first
            };
            Ok(JobOutcome::Created { path, test, delete })
        });
    }

    fn default_extract_dest(&self, archive: &Path) -> PathBuf {
        let base = if self.settings.extract_path.trim().is_empty() {
            archive.parent().map(Path::to_path_buf).unwrap_or_else(|| self.disk_folder.clone())
        } else {
            PathBuf::from(self.settings.extract_path.trim())
        };
        base.join(archive_stem(archive))
    }

    fn cmd_extract(&mut self) {
        if self.archive.is_none() {
            let archives = self.selected_archives_on_disk();
            if archives.is_empty() {
                return;
            }
            let default = if archives.len() == 1 { self.default_extract_dest(&archives[0]) } else { self.disk_folder.clone() };
            let Some(req) = ask_extract(self.hwnd, &default) else { return };
            self.settings.last_extract_dest = req.dest.to_string_lossy().into_owned();
            for a in archives.iter() {
                let dest = if archives.len() == 1 { req.dest.clone() } else { req.dest.join(archive_stem(a)) };
                self.batch.push_back(BatchItem { archive: a.clone(), dest });
            }
            self.next_batch();
            return;
        }
        if !self.ensure_password() {
            return;
        }
        let Some(ref arc) = self.archive else { return };
        let default_dest = self.default_extract_dest(arc.path());
        let Some(req) = ask_extract(self.hwnd, &default_dest) else { return };
        self.settings.last_extract_dest = req.dest.to_string_lossy().into_owned();
        let indexes = self.selected_indexes_in_archive();
        let opts = ExtractOptions { overwrite: req.overwrite, base_folder: self.archive_folder.clone(), keep_broken: req.keep_broken };
        self.start_extract_job(req.dest, indexes, opts, req.open_folder);
    }

    fn cmd_extract_here(&mut self) {
        if self.archive.is_none() {
            for a in self.selected_archives_on_disk() {
                let dest = a.parent().map(Path::to_path_buf).unwrap_or_default();
                self.batch.push_back(BatchItem { archive: a, dest });
            }
            self.next_batch();
            return;
        }
        if !self.ensure_password() {
            return;
        }
        let Some(ref arc) = self.archive else { return };
        let dest = arc.path().parent().unwrap_or(&self.disk_folder).to_path_buf();
        let indexes = self.selected_indexes_in_archive();
        let opts = ExtractOptions { overwrite: OverwriteMode::Ask, base_folder: self.archive_folder.clone(), keep_broken: false };
        self.start_extract_job(dest, indexes, opts, false);
    }

    /// Runs the next queued "extract archive to folder" job (Explorer commands, multi-select).
    fn next_batch(&mut self) {
        while let Some(item) = self.batch.pop_front() {
            let Some(mut arc) = self.open_with_password(&item.archive) else { continue };
            if arc.has_encrypted_entries() && arc.password().is_none() {
                let name = item.archive.file_name().and_then(|s| s.to_str()).unwrap_or("archive").to_string();
                match ask_password(self.hwnd, &name, Some("Enter password for the encrypted file:")) {
                    Some(p) => arc.set_password(Some(p)),
                    None => continue,
                }
            }
            let pw = arc.password().map(String::from);
            let path = item.archive.clone();
            let dest = item.dest.clone();
            let title = trf!("Extracting from {}", path.file_name().and_then(|s| s.to_str()).unwrap_or(""));
            self.start_job(&title, PostJobAction::RefreshDisk, move |prog| {
                let arc = Archive::open(&path, pw.as_deref())?;
                let opts = ExtractOptions { overwrite: OverwriteMode::Ask, ..Default::default() };
                let rep = arc.extract(None, &dest, &opts, prog)?;
                Ok(JobOutcome::Extracted(rep, dest, false))
            });
            return;
        }
        if self.batch_mode {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn cmd_test(&mut self) {
        let targets: Vec<(PathBuf, Option<String>)> = if self.archive.is_some() {
            if !self.ensure_password() {
                return;
            }
            let arc = self.archive.as_ref().unwrap();
            vec![(arc.path().to_path_buf(), arc.password().map(String::from))]
        } else {
            let mut v = Vec::new();
            for a in self.selected_archives_on_disk() {
                let Some(mut arc) = self.open_with_password(&a) else { continue };
                if arc.has_encrypted_entries() {
                    let name = a.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
                    match ask_password(self.hwnd, &name, Some("Enter password for the encrypted file:")) {
                        Some(p) => arc.set_password(Some(p)),
                        None => continue,
                    }
                }
                v.push((a, arc.password().map(String::from)));
            }
            v
        };
        if targets.is_empty() {
            return;
        }
        self.start_job("Testing archives", PostJobAction::None, move |prog| {
            let mut total = TestReport::default();
            for (path, pw) in &targets {
                let arc = Archive::open(path, pw.as_deref())?;
                prog.set_item(&path.to_string_lossy());
                let rep = arc.test(prog)?;
                total.files += rep.files;
                total.bytes += rep.bytes;
                let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                total.errors.extend(rep.errors.into_iter().map(|e| if targets.len() > 1 { format!("{name}: {e}") } else { e }));
            }
            Ok(JobOutcome::Tested(total))
        });
    }

    fn cmd_view(&mut self) {
        let Some(row) = self.selected_rows().first().map(|r| (*r).clone()) else { return };
        if row.is_dir {
            return;
        }
        if self.archive.is_none() {
            shellops::shell_open(&row.full_path);
            return;
        }
        self.view_entry(&row);
    }

    fn view_entry(&mut self, row: &DisplayRow) {
        let Some(idx) = row.entry_index else { return };
        let encrypted = self.archive.as_ref().and_then(|a| a.entries().get(idx)).is_some_and(|e| e.encrypted);
        if encrypted && !self.ensure_password() {
            return;
        }
        let Some(ref arc) = self.archive else { return };
        let clean_name = row.name.trim_end_matches('*').to_string();
        let tmp_dir = std::env::temp_dir().join(format!("stratum-view-{}", std::process::id()));
        let _ = fs::create_dir_all(&tmp_dir);
        let target = tmp_dir.join(&clean_name);
        let mut f = match fs::File::create(&target) {
            Ok(f) => f,
            Err(e) => {
                msg_err(self.hwnd, "Stratum", &e.to_string());
                return;
            }
        };
        let res = arc.read_entry(idx, &mut f, &mut stratum_core::NoProgress);
        drop(f);
        match res {
            Ok(()) => {
                if !self.temp_dirs.contains(&tmp_dir) {
                    self.temp_dirs.push(tmp_dir);
                }
                shellops::shell_open(&target.to_string_lossy());
            }
            Err(e) => {
                let _ = fs::remove_file(&target);
                if e.is_password() {
                    if let Some(a) = self.archive.as_mut() {
                        a.set_password(None);
                    }
                }
                msg_err(self.hwnd, "Stratum", &format!("{clean_name}\n\n{}", i18n::err(&e)));
            }
        }
    }

    fn cmd_delete(&mut self) {
        if self.archive.is_none() {
            let files = self.selected_paths();
            if !files.is_empty() && shellops::recycle(self.hwnd, &files) {
                self.refresh_location();
            }
            return;
        }
        let Some(ref arc) = self.archive else { return };
        if !arc.kind().can_modify() {
            return;
        }
        let Some(idxs) = self.selected_indexes_in_archive().filter(|v| !v.is_empty()) else { return };
        let sel = self.selected_rows();
        let what = if sel.len() == 1 { format!("\"{}\"", sel[0].name.trim_end_matches('*')) } else { trf!("{} selected items", sel.len()) };
        if !msg_confirm(self.hwnd, "Delete files", &trf!("Do you wish to delete {} from the archive?", what)) {
            return;
        }
        self.run_modify(Modification { delete: idxs, ..Default::default() }, "Deleting");
    }

    fn cmd_rename(&mut self) {
        let Some(row) = self.selected_rows().first().map(|r| (*r).clone()) else { return };
        let old_name = row.name.trim_end_matches('*').to_string();
        let Some(new_name) = tooldlg::ask_text(self.hwnd, "Rename", "New name:", &old_name).map(|s| s.trim().to_string()) else { return };
        if new_name.is_empty() || new_name == old_name || new_name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
            return;
        }
        if self.archive.is_none() {
            let from = PathBuf::from(&row.full_path);
            let to = from.with_file_name(&new_name);
            if let Err(e) = fs::rename(&from, &to) {
                msg_err(self.hwnd, "Stratum", &e.to_string());
            }
            self.refresh_location();
            self.select_by_name(&new_name);
            return;
        }
        if !self.archive.as_ref().is_some_and(|a| a.kind().can_modify()) {
            return;
        }
        let new_full = if self.archive_folder.is_empty() { new_name } else { format!("{}/{new_name}", self.archive_folder) };
        self.run_modify(Modification { rename: vec![(row.full_path.clone(), new_full)], ..Default::default() }, "Renaming");
    }

    fn cmd_comment(&mut self) {
        let Some(ref arc) = self.archive else { return };
        if !arc.kind().can_edit_comment() {
            return;
        }
        if let Some(text) = ask_comment(self.hwnd, arc.info().comment.as_deref()) {
            let mods = Modification { comment: Some(if text.trim().is_empty() { None } else { Some(text) }), ..Default::default() };
            self.run_modify(mods, "Updating archive comment");
        }
    }

    // ------------------------------------------------------------------
    // Tools menu
    // ------------------------------------------------------------------

    /// The archive a tool should work on: the open one, or the one selected on disk.
    fn tool_target(&self) -> Option<(PathBuf, Option<String>)> {
        if let Some(ref arc) = self.archive {
            return Some((arc.path().to_path_buf(), arc.password().map(String::from)));
        }
        let a = self.selected_archives_on_disk();
        (a.len() == 1).then(|| (a[0].clone(), None))
    }

    fn cmd_find(&mut self) {
        let search: tooldlg::Searcher;
        let where_label;
        if let Some(ref arc) = self.archive {
            let entries = arc.entries().to_vec();
            let path = arc.path().to_path_buf();
            let pw = arc.password().map(String::from);
            let base = self.archive_folder.clone();
            where_label = trf!("{} (all folders)", path.display());
            let _ = base;
            search = Box::new(move |masks, text, case, _sub| {
                let masks = mask::parse_list(if masks.trim().is_empty() { "*" } else { masks });
                let arc = if text.is_empty() { None } else { Archive::open(&path, pw.as_deref()).ok() };
                let mut out = Vec::new();
                for e in entries.iter().filter(|e| !e.is_dir) {
                    let name = e.path.rsplit('/').next().unwrap_or(&e.path);
                    if !mask::matches_any(name, &masks) {
                        continue;
                    }
                    if let Some(ref a) = arc {
                        let mut buf = Vec::new();
                        if a.read_entry(e.index, &mut buf, &mut stratum_core::NoProgress).is_err() || !contains(&buf, text, case) {
                            continue;
                        }
                    }
                    out.push(FindHit {
                        path: e.path.clone(),
                        size: e.size,
                        modified: e.modified.map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default(),
                    });
                }
                out
            });
        } else {
            let root = self.disk_folder.clone();
            where_label = root.display().to_string();
            search = Box::new(move |masks, text, case, sub| {
                let masks = mask::parse_list(if masks.trim().is_empty() { "*" } else { masks });
                let mut out = Vec::new();
                let mut stack = vec![root.clone()];
                while let Some(dir) = stack.pop() {
                    let Ok(rd) = fs::read_dir(&dir) else { continue };
                    for e in rd.filter_map(|e| e.ok()) {
                        let Ok(m) = e.metadata() else { continue };
                        if m.is_dir() {
                            if sub {
                                stack.push(e.path());
                            }
                            continue;
                        }
                        let name = e.file_name().to_string_lossy().into_owned();
                        if !mask::matches_any(&name, &masks) {
                            continue;
                        }
                        if !text.is_empty() {
                            if m.len() > 256 << 20 {
                                continue;
                            }
                            match fs::read(e.path()) {
                                Ok(buf) if contains(&buf, text, case) => {}
                                _ => continue,
                            }
                        }
                        let modified = m.modified().ok().map(|st| DateTime::<Local>::from(st).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
                        out.push(FindHit { path: e.path().to_string_lossy().into_owned(), size: m.len(), modified });
                        if out.len() >= 5000 {
                            return out;
                        }
                    }
                }
                out
            });
        }
        let Some(hit) = tooldlg::find_files(self.hwnd, &where_label, search) else { return };
        if self.archive.is_some() {
            let (folder, name) = hit.rsplit_once('/').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((String::new(), hit.clone()));
            self.archive_folder = folder;
            self.refresh_list();
            self.sync_archive_tree_selection();
            self.select_by_name(&name);
        } else {
            let p = PathBuf::from(&hit);
            if let Some(parent) = p.parent() {
                self.show_disk_folder(parent.to_path_buf());
                self.select_by_name(&p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
            }
        }
    }

    fn cmd_wizard(&mut self) {
        match tooldlg::wizard(self.hwnd) {
            Some(WizardChoice::Unpack) => {
                if let Some(p) = pick_open_archive(self.hwnd) {
                    self.open_archive(&p);
                    if self.archive.is_some() {
                        self.cmd_extract();
                    }
                }
            }
            Some(WizardChoice::Create) => {
                let files = pick_files_multi(self.hwnd, "Select files to archive");
                if !files.is_empty() {
                    self.create_archive_from(files);
                }
            }
            Some(WizardChoice::AddToExisting) => {
                if let Some(p) = pick_open_archive(self.hwnd) {
                    self.open_archive(&p);
                    if self.archive.is_some() {
                        self.cmd_add();
                    }
                }
            }
            None => {}
        }
    }

    fn cmd_info(&mut self) {
        if let Some(ref arc) = self.archive {
            dialogs::show_info(self.hwnd, arc);
        } else if let Some((p, _)) = self.tool_target() {
            if let Some(arc) = self.open_with_password(&p) {
                dialogs::show_info(self.hwnd, &arc);
            }
        }
    }

    fn cmd_virus_scan(&mut self) {
        let Some((path, _)) = self.tool_target() else { return };
        self.start_job("Scanning for viruses", PostJobAction::None, move |prog| {
            prog.set_item(&trf!("Microsoft Defender is scanning {}", path.display()));
            prog.set_total(100);
            match shellops::virus_scan(&path) {
                Ok((false, out)) => Ok(JobOutcome::Message { title: "Scan archive for viruses".into(), text: format!("No threats were found in\n{}\n\n{out}", path.display()), error: false }),
                Ok((true, out)) => Ok(JobOutcome::Message { title: "Threats found".into(), text: format!("Microsoft Defender found threats in\n{}\n\n{out}", path.display()), error: true }),
                Err(e) => Ok(JobOutcome::Message { title: "Scan archive for viruses".into(), text: e, error: true }),
            }
        });
    }

    fn cmd_convert(&mut self) {
        let mut list: Vec<(PathBuf, Option<String>)> = match &self.archive {
            Some(a) => vec![(a.path().to_path_buf(), a.password().map(String::from))],
            None => self.selected_archives_on_disk().into_iter().map(|p| (p, None)).collect(),
        };
        if list.is_empty() {
            return;
        }
        for item in list.iter_mut() {
            if item.1.is_none() {
                if let Some(mut arc) = self.open_with_password(&item.0) {
                    if arc.has_encrypted_entries() {
                        let name = item.0.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
                        if let Some(p) = ask_password(self.hwnd, &name, Some("Enter password for the encrypted file:")) {
                            arc.set_password(Some(p));
                        }
                    }
                    item.1 = arc.password().map(String::from);
                }
            }
        }
        let paths: Vec<PathBuf> = list.iter().map(|l| l.0.clone()).collect();
        let Some(req) = tooldlg::convert_dialog(self.hwnd, &paths, self.settings.default_format) else { return };
        let close_current = self.archive.is_some() && req.delete_original;
        if close_current {
            let dir = self.disk_folder.clone();
            self.show_disk_folder(dir);
        }
        self.start_job("Converting archives", PostJobAction::RefreshDisk, move |prog| {
            let mut results = Vec::new();
            for (src, pw) in &list {
                let dir = req.dest.clone().unwrap_or_else(|| src.parent().map(Path::to_path_buf).unwrap_or_default());
                let mut out = dir.join(format!("{}{}", archive_stem(src), req.format.extension()));
                let mut n = 2;
                while out.exists() || out == *src {
                    out = dir.join(format!("{} ({n}){}", archive_stem(src), req.format.extension()));
                    n += 1;
                }
                let opts = CreateOptions { format: req.format, level: req.level, password: req.password.clone(), ..Default::default() };
                prog.set_item(&src.to_string_lossy());
                match tools::convert(src, pw.as_deref(), &out, &opts, prog) {
                    Ok(_) => {
                        if req.delete_original {
                            let _ = fs::remove_file(src);
                        }
                        results.push((src.clone(), Ok(out)));
                    }
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(e) => results.push((src.clone(), Err(i18n::err(&e)))),
                }
            }
            Ok(JobOutcome::Converted(results))
        });
    }

    fn cmd_repair(&mut self) {
        let Some((src, pw)) = self.tool_target() else { return };
        let out = tools::repair_output_path(&src);
        if !msg_confirm(self.hwnd, "Repair archive", &format!("Stratum will rebuild\n{}\n\nand save what it recovers as\n{}\n\nContinue?", src.display(), out.display())) {
            return;
        }
        self.start_job("Repairing archive", PostJobAction::RefreshDisk, move |prog| {
            let rep = tools::repair(&src, &out, pw.as_deref(), prog)?;
            Ok(JobOutcome::Repaired(rep))
        });
    }

    fn cmd_sfx(&mut self) {
        let Some((src, pw)) = self.tool_target() else { return };
        let stub = sfx_stub();
        if !stub.is_file() {
            msg_err(self.hwnd, "Stratum", &format!("{}\n{}", i18n::t("The SFX module is missing:"), stub.display()));
            return;
        }
        let is_zip = detect_kind(&src) == Some(stratum_core::ArchiveKind::Zip) && stratum_core::split::volume_parts(&src).is_none();
        let suggested = src.with_file_name(format!("{}.exe", archive_stem(&src)));
        let Some(req) = tooldlg::sfx_dialog(self.hwnd, &suggested, &archive_stem(&src)) else { return };
        self.start_job("Creating SFX archive", PostJobAction::RefreshDisk, move |prog| {
            let zip_src = if is_zip {
                src.clone()
            } else {
                let tmp = std::env::temp_dir().join(format!("stratum-sfx-{}.zip", std::process::id()));
                let _ = fs::remove_file(&tmp);
                tools::convert(&src, pw.as_deref(), &tmp, &CreateOptions { format: CreateFormat::Zip, level: Level::Best, ..Default::default() }, prog)?;
                tmp
            };
            prog.set_item(&req.output.to_string_lossy());
            let res = tools::make_sfx(&stub, &zip_src, &req.output, &req.config);
            if !is_zip {
                let _ = fs::remove_file(&zip_src);
            }
            res?;
            let size = fs::metadata(&req.output).map(|m| m.len()).unwrap_or(0);
            Ok(JobOutcome::Message {
                title: "Convert archive to SFX".into(),
                text: format!("{}\n{}\n{}", i18n::t("Created the self-extracting archive"), req.output.display(), trf!("({} bytes)", fmt_num(size))),
                error: false,
            })
        });
    }

    fn cmd_report(&mut self) {
        let Some(ref arc) = self.archive else { return };
        let name = format!("{}_report.html", archive_stem(arc.path()));
        let Some(dest) = pick_save_archive(self.hwnd, &name) else { return };
        let html = archive_report_html(arc);
        match fs::write(&dest, html) {
            Ok(()) => shellops::shell_open(&dest.to_string_lossy()),
            Err(e) => msg_err(self.hwnd, "Stratum", &e.to_string()),
        }
    }

    fn cmd_benchmark(&mut self) {
        self.start_job("Benchmark", PostJobAction::None, move |prog| {
            let res = tools::benchmark(32, prog)?;
            let mut text = format!("{}\n\n", i18n::t("Speed of the Stratum engine on 32 MB of generated data, using one thread:"));
            for r in res {
                text.push_str(&format!("{}\n{}\n\n", r.name, trf!("    Compression: {} MB/s    Decompression: {} MB/s    Ratio: {}%", format!("{:.1}", r.pack_mbs), format!("{:.1}", r.unpack_mbs), format!("{:.1}", r.ratio))));
            }
            Ok(JobOutcome::Message { title: "Benchmark".into(), text, error: false })
        });
    }

    // ------------------------------------------------------------------
    // Favorites / Options
    // ------------------------------------------------------------------

    fn current_location(&self) -> String {
        match &self.archive {
            Some(a) if self.archive_folder.is_empty() => a.path().to_string_lossy().into_owned(),
            Some(a) => format!("{}\\{}", a.path().display(), self.archive_folder.replace('/', "\\")),
            None => self.disk_folder.to_string_lossy().into_owned(),
        }
    }

    fn cmd_fav_add(&mut self) {
        let loc = self.current_location();
        if let Some(p) = tooldlg::ask_text(self.hwnd, "Add to favorites", "Folder or archive to add to favorites:", &loc) {
            let p = p.trim().to_string();
            if !p.is_empty() && !self.settings.favorites.iter().any(|f| f.eq_ignore_ascii_case(&p)) {
                self.settings.favorites.push(p);
                self.rebuild_menu();
            }
        }
    }

    fn cmd_check_updates(&mut self) {
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        self.set_status_text(i18n::t("Checking for updates..."));
        update::check(self.hwnd, update::MANUAL);
    }

    fn set_status_text(&self, text: &str) {
        let w = to_wide(text);
        unsafe {
            SendMessageW(self.statusbar, SB_SETTEXTW, Some(WPARAM(1)), Some(LPARAM(w.as_ptr() as isize)));
        }
    }

    fn on_update(&mut self, kind: usize, outcome: update::Outcome) {
        use update::Outcome;
        let title = "Stratum updates";
        match outcome {
            Outcome::Newer { version, setup_url } => {
                self.update_status();
                let current = env!("CARGO_PKG_VERSION");
                if update::is_installed() {
                    let ask = trf!("Stratum {} is available. You have version {}.\n\nDownload and install it now? Stratum will close while the update is installed.", version, current);
                    if msg_confirm(self.hwnd, title, &ask) {
                        self.set_status_text(&trf!("Downloading Stratum {}...", version));
                        update::download(self.hwnd, version, setup_url);
                        return;
                    }
                } else {
                    let ask = trf!("Stratum {} is available. You have version {}.\n\nThis copy of Stratum is portable. Open the download page?", version, current);
                    if msg_confirm(self.hwnd, title, &ask) {
                        open_url(update::RELEASES_URL);
                    }
                }
                self.update_busy = false;
            }
            Outcome::Current => {
                self.update_busy = false;
                self.update_status();
                if kind == update::MANUAL {
                    msg_info(self.hwnd, title, &trf!("You have the latest version of Stratum ({}).", env!("CARGO_PKG_VERSION")));
                }
            }
            Outcome::Downloaded { path, .. } => {
                self.update_busy = false;
                self.update_status();
                if std::process::Command::new(&path).spawn().is_ok() {
                    unsafe {
                        let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                } else {
                    msg_err(self.hwnd, title, &trf!("Could not start the installer:\n{}", path.display()));
                }
            }
            Outcome::Failed(e) => {
                self.update_busy = false;
                self.update_status();
                if kind != update::AUTO {
                    let what = if kind == update::DOWNLOAD { "Could not download the update." } else { "Could not check for updates." };
                    msg_err(self.hwnd, title, &format!("{}\n\n{}", i18n::t(what), i18n::t(&e)));
                }
            }
        }
    }

    fn cmd_settings(&mut self) {
        let cur = tooldlg::SettingsData {
            assoc: tooldlg::ASSOC_EXTS.iter().map(|e| shellops::is_associated(e)).collect(),
            shell_menu: shell_reg::is_registered(),
            show_tree: self.settings.show_tree,
            grid_lines: self.settings.grid_lines,
            extract_path: self.settings.extract_path.clone(),
            default_format: self.settings.default_format,
            default_level: self.settings.default_level,
            theme: self.settings.theme,
            language: self.settings.language,
            auto_update: self.settings.auto_update,
        };
        let Some(new) = tooldlg::settings_dialog(self.hwnd, &cur) else { return };
        let on: Vec<&str> = tooldlg::ASSOC_EXTS.iter().zip(&new.assoc).zip(&cur.assoc).filter(|((_, n), c)| **n && !**c).map(|((e, _), _)| *e).collect();
        let off: Vec<&str> = tooldlg::ASSOC_EXTS.iter().zip(&new.assoc).zip(&cur.assoc).filter(|((_, n), c)| !**n && **c).map(|((e, _), _)| *e).collect();
        if !on.is_empty() || !off.is_empty() {
            shellops::set_associations(&on, &off);
        }
        if new.shell_menu != cur.shell_menu {
            if new.shell_menu {
                shell_reg::register();
            } else {
                shell_reg::unregister();
            }
        }
        self.settings.extract_path = new.extract_path;
        self.settings.default_format = new.default_format;
        self.settings.default_level = new.default_level;
        self.settings.grid_lines = new.grid_lines;
        self.settings.auto_update = new.auto_update;
        if self.settings.show_tree != new.show_tree {
            self.settings.show_tree = new.show_tree;
            self.layout();
            self.rebuild_tree();
        }
        self.apply_list_style();
        if new.theme != self.settings.theme {
            self.set_theme(new.theme);
        }
        self.settings.save();
        self.update_commands();
        if new.language != self.settings.language {
            self.set_language(new.language);
        }
    }

    /// Switches light / dark / follow Windows, repainting everything that is open.
    fn set_theme(&mut self, setting: usize) {
        self.settings.theme = setting;
        theme::init(setting);
        theme::refresh(self.hwnd);
        self.apply_list_style();
        self.update_commands();
    }

    /// The language is fixed when windows are created, so changing it restarts Stratum
    /// at the same place.
    fn set_language(&mut self, setting: usize) {
        if setting == self.settings.language {
            return;
        }
        self.settings.language = setting;
        self.settings.save();
        if msg_confirm(self.hwnd, "Stratum", "Restart Stratum now to switch the language?") {
            let here = self.current_location();
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg(here).spawn();
            }
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        self.update_commands();
    }

    // ------------------------------------------------------------------
    // Jobs
    // ------------------------------------------------------------------

    fn start_extract_job(&mut self, dest: PathBuf, indexes: Option<Vec<usize>>, opts: ExtractOptions, open_folder: bool) {
        let Some(ref arc) = self.archive else { return };
        let arc_path = arc.path().to_path_buf();
        let pw = arc.password().map(ToString::to_string);
        self.start_job("Extracting files", PostJobAction::None, move |prog| {
            let arc = Archive::open(&arc_path, pw.as_deref())?;
            let rep = arc.extract(indexes.as_deref(), &dest, &opts, prog)?;
            Ok(JobOutcome::Extracted(rep, dest, open_folder))
        });
    }

    fn run_modify(&mut self, mods: Modification, title: &str) {
        let Some(ref arc) = self.archive else { return };
        let arc_path = arc.path().to_path_buf();
        let pw = arc.password().map(ToString::to_string);
        self.start_job(title, PostJobAction::ReloadArchive, move |prog| {
            let mut arc = Archive::open(&arc_path, pw.as_deref())?;
            arc.modify(&mods, prog)?;
            Ok(JobOutcome::Modified)
        });
    }

    fn start_job<F>(&mut self, title: &str, post: PostJobAction, work: F)
    where
        F: FnOnce(&mut dyn Progress) -> stratum_core::Result<JobOutcome> + Send + 'static,
    {
        if self.active_job.is_some() {
            return;
        }
        let ctrl = SharedJobControl::new();
        let pw_win = create_progress_window(self.hwnd, title, ctrl.clone());
        unsafe {
            let _ = EnableWindow(self.hwnd, false);
        }
        let notify_raw = self.hwnd.0 as isize;
        let ctrl_worker = ctrl.clone();
        self.active_job = Some((pw_win, ctrl, post));

        std::thread::spawn(move || {
            let notify_hwnd = HWND(notify_raw as *mut c_void);
            let mut progress = UiProgress { notify_hwnd, ctrl: ctrl_worker, total: 0, done: 0, last_pct: 0 };
            let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&mut progress))) {
                Ok(Ok(o)) => o,
                Ok(Err(e)) => JobOutcome::Error(e),
                Err(_) => JobOutcome::Error(Error::Other(i18n::t("Internal error: the operation stopped unexpectedly.").into())),
            };
            let boxed = Box::into_raw(Box::new(outcome));
            unsafe {
                let _ = PostMessageW(Some(notify_hwnd), WM_APP_JOB_DONE, WPARAM(0), LPARAM(boxed as isize));
            }
        });
    }

    fn finish_job(&mut self, outcome: JobOutcome) {
        let Some((pw_win, _, post)) = self.active_job.take() else { return };
        unsafe {
            let _ = EnableWindow(self.hwnd, true);
        }
        pw_win.destroy();
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }

        match outcome {
            JobOutcome::Created { path, test, delete } => {
                if let Some(rep) = test {
                    if !rep.errors.is_empty() {
                        msg_err(self.hwnd, "Test archived files", &rep.errors.join("\n"));
                    }
                }
                if !delete.is_empty() {
                    shellops::recycle(self.hwnd, &delete);
                }
                let target = match &post {
                    PostJobAction::OpenArchive(t) => t.clone(),
                    _ => path,
                };
                if target.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                    if let Some(parent) = target.parent() {
                        self.show_disk_folder(parent.to_path_buf());
                        self.select_by_name(&target.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
                    }
                } else {
                    self.open_archive(&target);
                }
            }
            JobOutcome::Extracted(rep, dest, open_folder) => {
                if !rep.errors.is_empty() {
                    msg_err(self.hwnd, "Diagnostic messages", &rep.errors.join("\n"));
                }
                if open_folder {
                    shellops::shell_open(&dest.to_string_lossy());
                }
                if self.archive.is_none() && !self.batch_mode {
                    self.refresh_location();
                }
            }
            JobOutcome::Tested(rep) => {
                if rep.errors.is_empty() {
                    msg_info(self.hwnd, "Test archived files", &trf!("No errors found.\n\nTested {} file(s), {} bytes.", rep.files, fmt_num(rep.bytes)));
                } else {
                    msg_err(self.hwnd, "Diagnostic messages", &rep.errors.join("\n"));
                }
            }
            JobOutcome::Modified => self.reload_archive(),
            JobOutcome::Converted(results) => {
                let mut text = String::new();
                for (src, r) in &results {
                    match r {
                        Ok(out) => text.push_str(&format!("{}  ->  {}\n", src.display(), out.display())),
                        Err(e) => text.push_str(&format!("{}: {e}\n", src.display())),
                    }
                }
                let failed = results.iter().any(|r| r.1.is_err());
                if failed {
                    msg_err(self.hwnd, "Convert archives", &text);
                } else {
                    msg_info(self.hwnd, "Convert archives", &trf!("Converted {} archive(s):\n\n{}", results.len(), text));
                }
                self.refresh_location();
            }
            JobOutcome::Repaired(rep) => {
                let how = if rep.scanned { "The archive index was damaged, so Stratum scanned the file data." } else { "Every entry was read and checked." };
                let mut text = trf!("{}\n\nRecovered {} item(s) into\n{}", i18n::t(how), rep.recovered, rep.output.display());
                if !rep.failed.is_empty() {
                    text.push_str(&trf!("\n\nCould not recover {}:\n{}", rep.failed.len(), i18n::phrases(&rep.failed.iter().take(20).cloned().collect::<Vec<_>>().join("\n"))));
                }
                if rep.failed.is_empty() {
                    msg_info(self.hwnd, "Repair archive", &text);
                } else {
                    msg_err(self.hwnd, "Repair archive", &text);
                }
                if self.archive.is_none() {
                    self.refresh_location();
                }
            }
            JobOutcome::Message { title, text, error } => {
                if error {
                    msg_err(self.hwnd, &title, &text);
                } else {
                    msg_info(self.hwnd, &title, &text);
                }
                if matches!(post, PostJobAction::RefreshDisk) && self.archive.is_none() {
                    self.refresh_location();
                }
            }
            JobOutcome::Error(Error::Cancelled) => {}
            JobOutcome::Error(e) => {
                if e.is_password() {
                    if let Some(a) = self.archive.as_mut() {
                        a.set_password(None);
                    }
                }
                msg_err(self.hwnd, "Stratum", &i18n::err(&e));
            }
        }
        match post {
            PostJobAction::ReloadArchive | PostJobAction::OpenArchive(_) | PostJobAction::None => {}
            PostJobAction::RefreshDisk => {
                if !self.batch.is_empty() || self.batch_mode {
                    self.next_batch();
                }
            }
        }
    }
}

fn sfx_stub() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("StratumSFX.exe"))).unwrap_or_default()
}

fn contains(hay: &[u8], needle: &str, case: bool) -> bool {
    if needle.is_empty() {
        return true;
    }
    let find = |h: &[u8], n: &[u8]| h.windows(n.len()).any(|w| w == n);
    let utf16: Vec<u8> = needle.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    if case {
        find(hay, needle.as_bytes()) || find(hay, &utf16)
    } else {
        let h = hay.to_ascii_lowercase();
        let n = needle.to_ascii_lowercase();
        let n16: Vec<u8> = n.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        find(&h, n.as_bytes()) || find(&h, &n16)
    }
}

fn copy_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            copy_recursive(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(from, to).map(|_| ())
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn archive_report_html(arc: &Archive) -> String {
    let info = arc.info();
    let files: Vec<_> = arc.entries().iter().filter(|e| !e.is_dir).collect();
    let total: u64 = files.iter().map(|e| e.size).sum();
    let packed: u64 = files.iter().map(|e| e.packed).sum();
    let mut rows = String::new();
    let mut sorted = arc.entries().to_vec();
    sorted.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
    for e in &sorted {
        rows.push_str(&format!(
            "<tr><td>{}{}</td><td class=n>{}</td><td class=n>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
            html_escape(&e.path),
            if e.encrypted { "*" } else { "" },
            if e.is_dir { String::new() } else { fmt_num(e.size) },
            if e.is_dir { String::new() } else { fmt_num(e.packed) },
            e.modified.map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default(),
            e.crc.map(|c| format!("{c:08X}")).unwrap_or_default(),
            html_escape(e.method.as_deref().unwrap_or(if e.is_dir { "Folder" } else { "" })),
        ));
    }
    format!(
        "<!DOCTYPE html><html><head><meta charset=utf-8><title>{name} - Stratum report</title><style>
body{{font:13px 'Segoe UI',sans-serif;margin:24px;color:#222}}h1{{font-size:20px}}table{{border-collapse:collapse;width:100%}}
th,td{{border:1px solid #ccc;padding:3px 8px;text-align:left}}th{{background:#eef2f7}}td.n{{text-align:right}}tr:nth-child(even) td{{background:#fafafa}}
.sum td{{border:none;padding:2px 12px 2px 0}}</style></head><body>
<h1>{name}</h1><table class=sum>
<tr><td>Archive</td><td>{path}</td></tr><tr><td>Format</td><td>{kind}{solid}</td></tr>
<tr><td>Files</td><td>{nfiles}</td></tr><tr><td>Total size</td><td>{total} bytes</td></tr>
<tr><td>Packed size</td><td>{packed} bytes</td></tr><tr><td>Archive size</td><td>{phys} bytes in {vols} volume(s)</td></tr>
<tr><td>Comment</td><td>{comment}</td></tr></table><h2>Contents</h2>
<table><tr><th>Name</th><th>Size</th><th>Packed</th><th>Modified</th><th>CRC32</th><th>Method</th></tr>
{rows}</table><p style='color:#888'>Generated by Stratum {ver} on {now}</p></body></html>",
        name = html_escape(&arc.path().file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
        path = html_escape(&arc.path().to_string_lossy()),
        kind = arc.kind().display_name(),
        solid = if info.solid { ", solid" } else { "" },
        nfiles = files.len(),
        total = fmt_num(total),
        packed = fmt_num(packed),
        phys = fmt_num(info.physical_size),
        vols = info.volumes,
        comment = html_escape(info.comment.as_deref().unwrap_or("")),
        rows = rows,
        ver = env!("CARGO_PKG_VERSION"),
        now = Local::now().format("%Y-%m-%d %H:%M"),
    )
}

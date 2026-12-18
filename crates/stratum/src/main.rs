#![windows_subsystem = "windows"]

mod dialogs;
mod icons;
mod ids;
mod settings;
mod shell_reg;

use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Local};
use stratum_core::{
    create, detect_kind, is_archive_path, mask, Archive, ArchiveTree, CreateOptions, Error,
    ExtractOptions, Modification, OverwriteMode, Progress,
};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetSysColorBrush, InvalidateRect, COLOR_BTNFACE};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, INITCOMMONCONTROLSEX, ICC_BAR_CLASSES, ICC_LISTVIEW_CLASSES,
    ICC_PROGRESS_CLASS, ICC_TREEVIEW_CLASSES, LVCFMT_LEFT, LVCFMT_RIGHT, LVCF_FMT, LVCF_SUBITEM,
    LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVITEMW, LVIF_IMAGE, LVIF_PARAM, LVIF_TEXT,
    LVM_DELETEALLITEMS, LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_SETITEMTEXTW,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETIMAGELIST, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT,
    LVS_REPORT, LVS_SHOWSELALWAYS, LVSIL_SMALL, LVN_COLUMNCLICK, LVN_ITEMCHANGED,
    NMHDR, NMLISTVIEW, NMTREEVIEWW, PBM_SETPOS, SB_SETICON, SB_SETPARTS, SB_SETTEXTW,
    STATUSCLASSNAMEW, TBBUTTON, TBSTATE_ENABLED, TBSTYLE_FLAT, TBSTYLE_TOOLTIPS, TB_ADDBUTTONSW,
    TB_AUTOSIZE, TB_BUTTONSTRUCTSIZE, TB_ENABLEBUTTON, TB_SETBUTTONSIZE, TB_SETIMAGELIST,
    TOOLBARCLASSNAMEW, TVI_FIRST, TVI_ROOT, TVIF_IMAGE, TVIF_PARAM, TVIF_SELECTEDIMAGE, TVIF_TEXT,
    TVINSERTSTRUCTW, TVITEMEXW, TVM_DELETEITEM, TVM_EXPAND, TVM_GETITEMW, TVM_INSERTITEMW,
    TVM_SETIMAGELIST, TVE_EXPAND, TVS_HASBUTTONS, TVS_HASLINES, TVS_LINESATROOT,
    TVS_SHOWSELALWAYS, TVSIL_NORMAL, TVN_SELCHANGEDW, CCS_TOP, NM_DBLCLK, NM_RCLICK,
    LIST_VIEW_ITEM_STATE_FLAGS,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, VK_CONTROL, VK_RETURN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, ShellExecuteW, HDROP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuItem, CreateAcceleratorTableW, CreateMenu, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW, EnableMenuItem,
    GetClientRect, GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect, LoadCursorW,
    LoadImageW, MoveWindow, PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetMenu, SetWindowLongPtrW, ShowWindow, TrackPopupMenu, TranslateAcceleratorW,
    TranslateMessage, ACCEL, BS_ICON, ES_AUTOHSCROLL, FALT, FCONTROL, FVIRTKEY,
    GWLP_USERDATA, HMENU, HICON, IMAGE_ICON, LR_SHARED, MF_BYCOMMAND, MF_CHECKED, MF_DISABLED,
    MF_ENABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
    SW_HIDE, SW_SHOW, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_DROPFILES, WM_KEYDOWN, WM_NOTIFY, WM_SETFONT, WM_SIZE, WNDCLASSEXW,
    WS_CHILD, WS_CLIPCHILDREN, WS_EX_CLIENTEDGE, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
    IDC_ARROW,
};

use dialogs::{
    ask_comment, ask_create, ask_extract, ask_password, ask_rename, ask_replace_dialog,
    create_progress_window, fmt_num, get_text, gui_font, msg_confirm, msg_err, msg_info,
    pick_files_multi, pick_folder, pick_open_archive, set_text, to_wide, ProgressWin,
    SharedJobControl, UiProgress,
};
use icons::{
    load_icons, sys_icon_index, AppIcons, TB_ADD, TB_COMMENT, TB_DELETE, TB_EXTRACT, TB_FIND,
    TB_INFO, TB_TEST, TB_VIEW, TB_WIZARD,
};
use ids::*;
use settings::AppSettings;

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
    method: String,
    crc: String,
    encrypted: bool,
    entry_index: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortCol {
    Name,
    Size,
    Packed,
    Type,
    Modified,
    Method,
    Crc,
}

enum JobOutcome {
    Created(PathBuf),
    Extracted(stratum_core::ExtractReport, PathBuf, bool),
    Tested(stratum_core::TestReport),
    Modified,
    Error(Error),
}

enum PostJobAction {
    ReloadArchive,
    RefreshDisk,
    OpenArchive(PathBuf),
    None,
}

struct AppState {
    hwnd: HWND,
    hmenu: HMENU,
    toolbar: HWND,
    up_btn: HWND,
    addr_edit: HWND,
    filter_edit: HWND,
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
    filter: String,
    tree_paths: Vec<String>,
    suppress_tree_sel: bool,

    active_job: Option<(ProgressWin, Arc<SharedJobControl>, PostJobAction)>,
    temp_view_files: Vec<PathBuf>,
}

fn main() {
    unsafe {
        let _ = OleInitialize(None);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES | ICC_BAR_CLASSES | ICC_TREEVIEW_CLASSES | ICC_PROGRESS_CLASS,
        };
        let _ = InitCommonControlsEx(&icc);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if handle_headless_cli(&args) {
        return;
    }

    let settings = AppSettings::load();
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };
    let cls_name = to_wide("StratumMainWindow");
    let title = to_wide("Stratum");

    let app_icon = unsafe {
        LoadImageW(
            Some(hinst),
            PCWSTR(ID_ICON_APP as usize as *const u16),
            IMAGE_ICON,
            0,
            0,
            LR_SHARED,
        )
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

    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(cls_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            settings.win_x,
            settings.win_y,
            settings.win_w,
            settings.win_h,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap()
    };

    let mut state = Box::new(init_ui(hwnd, hinst, settings));
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *state as *mut AppState as isize);
        DragAcceptFiles(hwnd, true);
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    state.layout();
    handle_gui_startup(&mut state, &args);

    let accel = build_accelerators();
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if TranslateAcceleratorW(hwnd, accel, &msg) == 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
}

fn handle_headless_cli(args: &[String]) -> bool {
    if args.len() < 2 {
        return false;
    }
    match args[0].as_str() {
        "--extract-here" => {
            for p in &args[1..] {
                let path = PathBuf::from(p);
                if let Some(dest) = path.parent() {
                    if let Ok(arc) = Archive::open(&path, None) {
                        let _ = arc.extract(None, dest, &ExtractOptions::default(), &mut stratum_core::NoProgress);
                    }
                }
            }
            true
        }
        "--extract-to" => {
            for p in &args[1..] {
                let path = PathBuf::from(p);
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("extracted");
                if let Some(parent) = path.parent() {
                    let dest = parent.join(stem);
                    if let Ok(arc) = Archive::open(&path, None) {
                        let _ = arc.extract(None, &dest, &ExtractOptions::default(), &mut stratum_core::NoProgress);
                    }
                }
            }
            true
        }
        _ => false,
    }
}

fn handle_gui_startup(state: &mut AppState, args: &[String]) {
    if args.is_empty() {
        let start = PathBuf::from(&state.settings.last_folder);
        let dir = if start.is_dir() {
            start
        } else {
            PathBuf::from("C:\\")
        };
        state.show_disk_folder(dir);
        return;
    }

    match args[0].as_str() {
        "--open" if args.len() >= 2 => {
            let p = PathBuf::from(&args[1]);
            state.open_path(&p);
        }
        "--extract" if args.len() >= 2 => {
            let p = PathBuf::from(&args[1]);
            state.open_path(&p);
            state.cmd_extract();
        }
        "--add" if args.len() >= 2 => {
            let sources: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();
            if let Some(parent) = sources[0].parent() {
                state.show_disk_folder(parent.to_path_buf());
            }
            state.create_archive_from(sources);
        }
        _ => {
            let p = PathBuf::from(&args[0]);
            state.open_path(&p);
        }
    }
}

fn build_accelerators() -> windows::Win32::UI::WindowsAndMessaging::HACCEL {
    let entries = [
        ACCEL { fVirt: FCONTROL | FVIRTKEY, key: 'O' as u16, cmd: IDM_OPEN },
        ACCEL { fVirt: FCONTROL | FVIRTKEY, key: 'P' as u16, cmd: IDM_PASSWORD },
        ACCEL { fVirt: FCONTROL | FVIRTKEY, key: 'A' as u16, cmd: IDM_SELECT_ALL },
        ACCEL { fVirt: FCONTROL | FVIRTKEY, key: 'T' as u16, cmd: IDM_TOGGLE_TREE },
        ACCEL { fVirt: FALT | FVIRTKEY, key: 'A' as u16, cmd: IDM_ADD },
        ACCEL { fVirt: FALT | FVIRTKEY, key: 'E' as u16, cmd: IDM_EXTRACT },
        ACCEL { fVirt: FALT | FVIRTKEY, key: 'W' as u16, cmd: IDM_EXTRACT_HERE },
        ACCEL { fVirt: FALT | FVIRTKEY, key: 'T' as u16, cmd: IDM_TEST },
        ACCEL { fVirt: FALT | FVIRTKEY, key: 'V' as u16, cmd: IDM_VIEW },
        ACCEL { fVirt: FALT | FVIRTKEY, key: 'I' as u16, cmd: IDM_INFO },
        ACCEL { fVirt: FALT | FVIRTKEY, key: 'M' as u16, cmd: IDM_COMMENT },
        ACCEL { fVirt: FVIRTKEY, key: 0x2E, cmd: IDM_DELETE },
        ACCEL { fVirt: FVIRTKEY, key: 0x71, cmd: IDM_RENAME },
        ACCEL { fVirt: FVIRTKEY, key: 0x72, cmd: IDM_FIND },
        ACCEL { fVirt: FVIRTKEY, key: 0x74, cmd: IDM_REFRESH },
    ];
    unsafe { CreateAcceleratorTableW(&entries).unwrap_or_default() }
}

fn add_menu_item(menu: HMENU, id: u16, text: &str) {
    let w = to_wide(text);
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(w.as_ptr()));
    }
}

fn add_menu_sep(menu: HMENU) {
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    }
}

fn build_menu_bar() -> HMENU {
    unsafe {
        let bar = CreateMenu().unwrap();

        let file = CreatePopupMenu().unwrap();
        add_menu_item(file, IDM_OPEN, "&Open archive...\tCtrl+O");
        add_menu_item(file, IDM_CLOSE_ARCHIVE, "&Close archive");
        add_menu_item(file, IDM_CHANGE_FOLDER, "Change &folder...");
        add_menu_sep(file);
        add_menu_item(file, IDM_PASSWORD, "Set default &password...\tCtrl+P");
        add_menu_sep(file);
        add_menu_item(file, IDM_SELECT_ALL, "Select &all\tCtrl+A");
        add_menu_item(file, IDM_INVERT_SEL, "&Invert selection");
        add_menu_item(file, IDM_COPY_NAMES, "Copy full &names to clipboard");
        add_menu_sep(file);
        add_menu_item(file, IDM_EXIT, "E&xit\tAlt+F4");
        let wf = to_wide("&File");
        let _ = AppendMenuW(bar, MF_POPUP, file.0 as usize, PCWSTR(wf.as_ptr()));

        let cmds = CreatePopupMenu().unwrap();
        add_menu_item(cmds, IDM_ADD, "&Add files to archive...\tAlt+A");
        add_menu_item(cmds, IDM_EXTRACT, "&Extract to specified folder...\tAlt+E");
        add_menu_item(cmds, IDM_EXTRACT_HERE, "Extract &without confirmation\tAlt+W");
        add_menu_item(cmds, IDM_TEST, "&Test archived files\tAlt+T");
        add_menu_item(cmds, IDM_VIEW, "&View file\tAlt+V");
        add_menu_item(cmds, IDM_DELETE, "&Delete file\tDel");
        add_menu_item(cmds, IDM_RENAME, "&Rename file\tF2");
        add_menu_sep(cmds);
        add_menu_item(cmds, IDM_COMMENT, "Add archive co&mment...\tAlt+M");
        let wc = to_wide("&Commands");
        let _ = AppendMenuW(bar, MF_POPUP, cmds.0 as usize, PCWSTR(wc.as_ptr()));

        let tools = CreatePopupMenu().unwrap();
        add_menu_item(tools, IDM_WIZARD, "&Wizard...");
        add_menu_item(tools, IDM_FIND, "&Find files...\tF3");
        add_menu_item(tools, IDM_INFO, "Show &information...\tAlt+I");
        let wt = to_wide("&Tools");
        let _ = AppendMenuW(bar, MF_POPUP, tools.0 as usize, PCWSTR(wt.as_ptr()));

        let opts = CreatePopupMenu().unwrap();
        add_menu_item(opts, IDM_TOGGLE_TREE, "Show folder &tree\tCtrl+T");
        add_menu_item(opts, IDM_EXPLORER_MENU, "Show in Explorer right-click &menu");
        add_menu_sep(opts);
        add_menu_item(opts, IDM_REFRESH, "&Refresh\tF5");
        let wo = to_wide("&Options");
        let _ = AppendMenuW(bar, MF_POPUP, opts.0 as usize, PCWSTR(wo.as_ptr()));

        let help = CreatePopupMenu().unwrap();
        add_menu_item(help, IDM_ABOUT, "&About Stratum...");
        let wh = to_wide("&Help");
        let _ = AppendMenuW(bar, MF_POPUP, help.0 as usize, PCWSTR(wh.as_ptr()));

        bar
    }
}

fn init_ui(hwnd: HWND, hinst: HINSTANCE, settings: AppSettings) -> AppState {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let icons = load_icons(dpi);
    let font = gui_font();

    let hmenu = build_menu_bar();
    unsafe {
        let _ = SetMenu(hwnd, Some(hmenu));
    }

    let toolbar = unsafe {
        CreateWindowExW(
            Default::default(),
            TOOLBARCLASSNAMEW,
            None,
            WS_CHILD
                | WS_VISIBLE
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                    CCS_TOP as u32 | TBSTYLE_FLAT | TBSTYLE_TOOLTIPS,
                ),
            0,
            0,
            0,
            0,
            Some(hwnd),
            Some(HMENU(IDC_TOOLBAR as usize as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap()
    };

    unsafe {
        SendMessageW(
            toolbar,
            TB_BUTTONSTRUCTSIZE,
            Some(WPARAM(std::mem::size_of::<TBBUTTON>())),
            None,
        );
        SendMessageW(toolbar, TB_SETIMAGELIST, Some(WPARAM(0)), Some(LPARAM(icons.toolbar.0 as isize)));
        let btn_w = ((58 * dpi) / 96) as usize;
        let btn_h = ((54 * dpi) / 96) as usize;
        SendMessageW(toolbar, TB_SETBUTTONSIZE, None, Some(LPARAM(((btn_h << 16) | btn_w) as isize)));

        let lbl_add = to_wide("Add");
        let lbl_ext = to_wide("Extract To");
        let lbl_tst = to_wide("Test");
        let lbl_vw = to_wide("View");
        let lbl_del = to_wide("Delete");
        let lbl_fnd = to_wide("Find");
        let lbl_wiz = to_wide("Wizard");
        let lbl_inf = to_wide("Info");
        let lbl_cmt = to_wide("Comment");

        let tb_btn = |img: i32, cmd: u16, lbl: &[u16]| TBBUTTON {
            iBitmap: img,
            idCommand: cmd as i32,
            fsState: TBSTATE_ENABLED as u8,
            fsStyle: 0,
            bReserved: [0; 6],
            dwData: 0,
            iString: lbl.as_ptr() as isize,
        };
        let sep = TBBUTTON {
            iBitmap: 8,
            idCommand: 0,
            fsState: 0,
            fsStyle: 1,
            bReserved: [0; 6],
            dwData: 0,
            iString: 0,
        };

        let buttons = [
            tb_btn(TB_ADD, IDM_ADD, &lbl_add),
            tb_btn(TB_EXTRACT, IDM_EXTRACT, &lbl_ext),
            tb_btn(TB_TEST, IDM_TEST, &lbl_tst),
            tb_btn(TB_VIEW, IDM_VIEW, &lbl_vw),
            tb_btn(TB_DELETE, IDM_DELETE, &lbl_del),
            sep,
            tb_btn(TB_FIND, IDM_FIND, &lbl_fnd),
            tb_btn(TB_WIZARD, IDM_WIZARD, &lbl_wiz),
            tb_btn(TB_INFO, IDM_INFO, &lbl_inf),
            tb_btn(TB_COMMENT, IDM_COMMENT, &lbl_cmt),
        ];
        SendMessageW(
            toolbar,
            TB_ADDBUTTONSW,
            Some(WPARAM(buttons.len())),
            Some(LPARAM(buttons.as_ptr() as isize)),
        );
        SendMessageW(toolbar, TB_AUTOSIZE, None, None);
    }

    let up_btn = unsafe {
        let wcls = to_wide("BUTTON");
        let b = CreateWindowExW(
            Default::default(),
            PCWSTR(wcls.as_ptr()),
            None,
            WS_CHILD | WS_VISIBLE | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_ICON as u32),
            0,
            0,
            26,
            24,
            Some(hwnd),
            Some(HMENU(IDC_UP_BTN as usize as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap();
        SendMessageW(b, 0x00F7, Some(WPARAM(1)), Some(LPARAM(icons.up_icon.0 as isize)));
        b
    };

    let addr_edit = unsafe {
        let wcls = to_wide("EDIT");
        let e = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            PCWSTR(wcls.as_ptr()),
            None,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            100,
            24,
            Some(hwnd),
            Some(HMENU(IDC_ADDR_EDIT as usize as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap();
        SendMessageW(e, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        let prev = SetWindowLongPtrW(
            e,
            windows::Win32::UI::WindowsAndMessaging::GWLP_WNDPROC,
            addr_edit_proc as *const () as isize,
        );
        SetWindowLongPtrW(e, GWLP_USERDATA, prev);
        e
    };

    let filter_edit = unsafe {
        let wcls = to_wide("EDIT");
        let e = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            PCWSTR(wcls.as_ptr()),
            None,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            160,
            24,
            Some(hwnd),
            Some(HMENU(IDC_FILTER_EDIT as usize as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap();
        SendMessageW(e, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        let cue = to_wide("Filter in folder...");
        SendMessageW(e, 0x1501, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
        e
    };

    let tv_cls = to_wide("SysTreeView32");
    let treeview = unsafe {
        let tv = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            PCWSTR(tv_cls.as_ptr()),
            None,
            WS_CHILD
                | WS_VISIBLE
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                    TVS_HASBUTTONS | TVS_HASLINES | TVS_LINESATROOT | TVS_SHOWSELALWAYS,
                ),
            0,
            0,
            220,
            300,
            Some(hwnd),
            Some(HMENU(IDC_TREEVIEW as usize as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap();
        SendMessageW(tv, TVM_SETIMAGELIST, Some(WPARAM(TVSIL_NORMAL as usize)), Some(LPARAM(icons.small.0 as isize)));
        tv
    };

    let lv_cls = to_wide("SysListView32");
    let listview = unsafe {
        let lv = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            PCWSTR(lv_cls.as_ptr()),
            None,
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(LVS_REPORT | LVS_SHOWSELALWAYS),
            0,
            0,
            600,
            300,
            Some(hwnd),
            Some(HMENU(IDC_LISTVIEW as usize as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap();
        SendMessageW(
            lv,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            None,
            Some(LPARAM((LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize)),
        );
        SendMessageW(
            lv,
            LVM_SETIMAGELIST,
            Some(WPARAM(LVSIL_SMALL as usize)),
            Some(LPARAM(icons.sys_small.0 as isize)),
        );

        let cols = [
            ("Name", 270, LVCFMT_LEFT),
            ("Size", 95, LVCFMT_RIGHT),
            ("Packed size", 95, LVCFMT_RIGHT),
            ("Type", 125, LVCFMT_LEFT),
            ("Modified", 125, LVCFMT_LEFT),
            ("Method", 75, LVCFMT_LEFT),
            ("CRC32", 80, LVCFMT_LEFT),
        ];
        for (idx, (title, width, fmt)) in cols.iter().enumerate() {
            let mut wt = to_wide(title);
            let col = LVCOLUMNW {
                mask: LVCF_TEXT | LVCF_WIDTH | LVCF_FMT | LVCF_SUBITEM,
                fmt: *fmt,
                cx: ((*width as u32 * dpi) / 96) as i32,
                pszText: windows::core::PWSTR(wt.as_mut_ptr()),
                iSubItem: idx as i32,
                ..Default::default()
            };
            SendMessageW(lv, LVM_INSERTCOLUMNW, Some(WPARAM(idx)), Some(LPARAM(&col as *const _ as isize)));
        }
        lv
    };

    let statusbar = unsafe {
        CreateWindowExW(
            Default::default(),
            STATUSCLASSNAMEW,
            None,
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            0,
            0,
            Some(hwnd),
            Some(HMENU(IDC_STATUSBAR as usize as *mut c_void)),
            Some(hinst),
            None,
        )
        .unwrap()
    };

    AppState {
        hwnd,
        hmenu,
        toolbar,
        up_btn,
        addr_edit,
        filter_edit,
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
        filter: String::new(),
        tree_paths: Vec::new(),
        suppress_tree_sel: false,
        active_job: None,
        temp_view_files: Vec::new(),
    }
}

unsafe extern "system" fn addr_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let prev = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if msg == WM_KEYDOWN && wparam.0 == VK_RETURN.0 as usize {
        if let Ok(parent) = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) {
            let _ = PostMessageW(Some(parent), WM_COMMAND, WPARAM(0x9999), LPARAM(0));
        }
        return LRESULT(0);
    }
    let proc_fn: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
        std::mem::transmute(prev);
    proc_fn(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if !ptr.is_null() {
        let state = &mut *ptr;
        match msg {
            WM_SIZE => {
                state.layout();
                return LRESULT(0);
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as u16;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u16;
                if id == 0x9999 {
                    let target = get_text(state.addr_edit);
                    state.navigate_address(&target);
                    return LRESULT(0);
                }
                if id == IDC_FILTER_EDIT && code == 0x0300 {
                    state.filter = get_text(state.filter_edit);
                    state.refresh_list();
                    return LRESULT(0);
                }
                if id == IDC_UP_BTN {
                    state.go_up();
                    return LRESULT(0);
                }
                if state.handle_command(id) {
                    return LRESULT(0);
                }
            }
            WM_NOTIFY => {
                let nm = &*(lparam.0 as *const NMHDR);
                if nm.hwndFrom == state.listview {
                    match nm.code {
                        NM_DBLCLK => {
                            state.activate_selected();
                            return LRESULT(0);
                        }
                        NM_RCLICK => {
                            state.show_list_context_menu();
                            return LRESULT(0);
                        }
                        LVN_ITEMCHANGED => {
                            state.update_commands();
                            state.update_status();
                        }
                        LVN_COLUMNCLICK => {
                            let nmlv = &*(lparam.0 as *const NMLISTVIEW);
                            let col = match nmlv.iSubItem {
                                1 => SortCol::Size,
                                2 => SortCol::Packed,
                                3 => SortCol::Type,
                                4 => SortCol::Modified,
                                5 => SortCol::Method,
                                6 => SortCol::Crc,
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
                } else if nm.hwndFrom == state.treeview && nm.code == TVN_SELCHANGEDW && !state.suppress_tree_sel {
                    let nmtv = &*(lparam.0 as *const NMTREEVIEWW);
                    let mut item = TVITEMEXW {
                        mask: TVIF_PARAM,
                        hItem: nmtv.itemNew.hItem,
                        ..Default::default()
                    };
                    if SendMessageW(
                        state.treeview,
                        TVM_GETITEMW,
                        None,
                        Some(LPARAM(&mut item as *mut _ as isize)),
                    )
                    .0 != 0
                    {
                        let idx = item.lParam.0 as usize;
                        if let Some(path_str) = state.tree_paths.get(idx).cloned() {
                            if state.archive.is_some() {
                                state.archive_folder = path_str;
                                state.refresh_list();
                            } else {
                                let p = PathBuf::from(path_str);
                                if p.is_dir() {
                                    state.show_disk_folder_no_tree(p);
                                }
                            }
                        }
                    }
                }
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut c_void);
                let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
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
                state.handle_drop(dropped);
                return LRESULT(0);
            }
            WM_APP_JOB_PROGRESS => {
                let pct = wparam.0;
                let item_ptr = lparam.0 as *mut String;
                let item_name = if !item_ptr.is_null() {
                    Some(*Box::from_raw(item_ptr))
                } else {
                    None
                };
                if let Some((ref pw, _, _)) = state.active_job {
                    SendMessageW(pw.bar, PBM_SETPOS, Some(WPARAM(pct)), None);
                    if let Some(name) = item_name {
                        set_text(pw.label, &name);
                    }
                }
                return LRESULT(0);
            }
            WM_APP_ASK_REPLACE => {
                let req = state
                    .active_job
                    .as_ref()
                    .and_then(|(_, c, _)| c.replace_req.lock().unwrap().take());
                if let Some((existing, new_size, new_time)) = req {
                    let decision = ask_replace_dialog(hwnd, &existing, new_size, new_time);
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
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_ok() {
                    state.settings.win_x = r.left;
                    state.settings.win_y = r.top;
                    state.settings.win_w = r.right - r.left;
                    state.settings.win_h = r.bottom - r.top;
                }
                state.settings.save();
                for p in &state.temp_view_files {
                    let _ = fs::remove_file(p);
                }
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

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

            let dpi = GetDpiForWindow(self.hwnd).max(96) as i32;
            let sb_right = (210 * dpi) / 96;
            let parts = [(26 * dpi) / 96, (w - sb_right).max(200), -1];
            SendMessageW(
                self.statusbar,
                SB_SETPARTS,
                Some(WPARAM(parts.len())),
                Some(LPARAM(parts.as_ptr() as isize)),
            );

            let bar_y = tb_h + 3;
            let bar_h = (26 * dpi) / 96;
            let up_w = (28 * dpi) / 96;
            let flt_w = ((190 * dpi) / 96).min((w / 3).max(120));
            let addr_w = (w - up_w - flt_w - 16).max(80);
            let _ = MoveWindow(self.up_btn, 4, bar_y, up_w, bar_h, true);
            let _ = MoveWindow(self.addr_edit, 4 + up_w + 4, bar_y, addr_w, bar_h, true);
            let _ = MoveWindow(self.filter_edit, 4 + up_w + 4 + addr_w + 4, bar_y, flt_w, bar_h, true);

            let body_y = bar_y + bar_h + 4;
            let body_h = (h - body_y - sb_h).max(40);
            if self.settings.show_tree {
                let tree_w = ((215 * dpi) / 96).min(w / 3);
                let _ = ShowWindow(self.treeview, SW_SHOW);
                let _ = MoveWindow(self.treeview, 0, body_y, tree_w, body_h, true);
                let _ = MoveWindow(self.listview, tree_w + 2, body_y, (w - tree_w - 2).max(80), body_h, true);
            } else {
                let _ = ShowWindow(self.treeview, SW_HIDE);
                let _ = MoveWindow(self.listview, 0, body_y, w, body_h, true);
            }
        }
    }

    fn handle_command(&mut self, id: u16) -> bool {
        match id {
            IDM_OPEN => {
                if let Some(p) = pick_open_archive(self.hwnd) {
                    self.open_path(&p);
                }
            }
            IDM_CLOSE_ARCHIVE => {
                self.archive = None;
                self.archive_folder.clear();
                let dir = self.disk_folder.clone();
                self.show_disk_folder(dir);
            }
            IDM_CHANGE_FOLDER => {
                if let Some(p) = pick_folder(self.hwnd, "Select folder") {
                    self.show_disk_folder(p);
                }
            }
            IDM_PASSWORD => self.cmd_password(),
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
            IDM_SELECT_ALL => self.select_all(),
            IDM_INVERT_SEL => self.invert_selection(),
            IDM_COPY_NAMES => self.copy_selected_names(),
            IDM_FIND => self.cmd_find(),
            IDM_WIZARD => self.cmd_wizard(),
            IDM_INFO => {
                if let Some(ref arc) = self.archive {
                    dialogs::show_info(self.hwnd, arc);
                }
            }
            IDM_TOGGLE_TREE => {
                self.settings.show_tree = !self.settings.show_tree;
                self.layout();
                self.rebuild_tree();
                self.update_commands();
            }
            IDM_EXPLORER_MENU => {
                if shell_reg::is_registered() {
                    shell_reg::unregister();
                } else {
                    shell_reg::register();
                }
                self.update_commands();
            }
            IDM_REFRESH => {
                if self.archive.is_some() {
                    self.reload_archive();
                } else {
                    let dir = self.disk_folder.clone();
                    self.show_disk_folder(dir);
                }
            }
            IDM_ABOUT => {
                msg_info(
                    self.hwnd,
                    "About Stratum",
                    "Stratum 1.0 (Rust + Native Win32)\n\nClassic archive manager for Windows.\nSupports ZIP, 7Z, TAR, TAR.GZ, TAR.BZ2, TAR.XZ, and RAR/RAR5 (extract).\n\nhttps://github.com/dor2500/Stratum",
                );
            }
            _ => return false,
        }
        true
    }

    fn open_path(&mut self, path: &Path) {
        if path.is_dir() {
            self.show_disk_folder(path.to_path_buf());
            return;
        }
        if detect_kind(path).is_some() {
            self.open_archive(path);
        } else if let Some(parent) = path.parent() {
            self.show_disk_folder(parent.to_path_buf());
        }
    }

    fn open_archive(&mut self, path: &Path) {
        let mut pw: Option<String> = None;
        loop {
            match Archive::open(path, pw.as_deref()) {
                Ok(arc) => {
                    let pstr = path.to_string_lossy().into_owned();
                    self.settings.push_recent(&pstr);
                    if let Some(parent) = path.parent() {
                        self.disk_folder = parent.to_path_buf();
                    }
                    self.archive = Some(arc);
                    self.archive_folder.clear();
                    self.filter.clear();
                    set_text(self.filter_edit, "");
                    self.rebuild_tree();
                    self.refresh_list();
                    return;
                }
                Err(e) if e.is_password() => {
                    let hint = if matches!(e, Error::WrongPassword) {
                        Some("Incorrect password. Please try again:")
                    } else {
                        None
                    };
                    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("archive");
                    if let Some(entered) = ask_password(self.hwnd, name, hint) {
                        pw = Some(entered);
                    } else {
                        return;
                    }
                }
                Err(e) => {
                    msg_err(self.hwnd, "Cannot open archive", &e.to_string());
                    return;
                }
            }
        }
    }

    fn reload_archive(&mut self) {
        if let Some(ref mut arc) = self.archive {
            if let Err(e) = arc.reload() {
                msg_err(self.hwnd, "Error reloading archive", &e.to_string());
                return;
            }
        }
        self.rebuild_tree();
        self.refresh_list();
    }

    fn show_disk_folder(&mut self, folder: PathBuf) {
        self.archive = None;
        self.archive_folder.clear();
        self.disk_folder = folder.clone();
        self.settings.last_folder = folder.to_string_lossy().into_owned();
        self.filter.clear();
        set_text(self.filter_edit, "");
        self.rebuild_tree();
        self.refresh_list();
    }

    fn show_disk_folder_no_tree(&mut self, folder: PathBuf) {
        self.archive = None;
        self.archive_folder.clear();
        self.disk_folder = folder.clone();
        self.settings.last_folder = folder.to_string_lossy().into_owned();
        self.filter.clear();
        set_text(self.filter_edit, "");
        self.refresh_list();
    }

    fn rebuild_tree(&mut self) {
        if !self.settings.show_tree {
            return;
        }
        self.suppress_tree_sel = true;
        unsafe {
            SendMessageW(self.treeview, TVM_DELETEITEM, None, Some(LPARAM(TVI_ROOT.0 as isize)));
        }
        self.tree_paths.clear();

        if let Some(ref arc) = self.archive {
            let root_name = arc
                .path()
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Archive")
                .to_string();
            let root_idx = self.tree_paths.len();
            self.tree_paths.push(String::new());
            let hroot = self.insert_tree_node(TVI_ROOT, &root_name, 2, root_idx);

            let tree = ArchiveTree::new(arc.entries());
            let folders = tree.all_folders();
            let mut node_map: std::collections::HashMap<String, windows::Win32::UI::Controls::HTREEITEM> =
                std::collections::HashMap::new();
            node_map.insert(String::new(), hroot);
            for f in folders {
                let parent_path = f.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
                let name = f.rsplit_once('/').map(|(_, n)| n).unwrap_or(&f);
                let hparent = *node_map.get(parent_path).unwrap_or(&hroot);
                let idx = self.tree_paths.len();
                self.tree_paths.push(f.clone());
                let hnode = self.insert_tree_node(hparent, name, 1, idx);
                node_map.insert(f, hnode);
            }
            unsafe {
                SendMessageW(
                    self.treeview,
                    TVM_EXPAND,
                    Some(WPARAM(TVE_EXPAND.0 as usize)),
                    Some(LPARAM(hroot.0 as isize)),
                );
            }
        } else {
            let cur = self.disk_folder.clone();
            for letter in b'A'..=b'Z' {
                let drive = format!("{}:\\", letter as char);
                let p = Path::new(&drive);
                if p.exists() {
                    let idx = self.tree_paths.len();
                    self.tree_paths.push(drive.clone());
                    let hdrive = self.insert_tree_node(TVI_ROOT, &drive, 1, idx);
                    if cur.to_string_lossy().to_ascii_uppercase().starts_with(&drive) {
                        if let Ok(rd) = fs::read_dir(p) {
                            let mut dirs: Vec<_> = rd
                                .filter_map(|e| e.ok())
                                .filter(|e| e.path().is_dir())
                                .collect();
                            dirs.sort_by_key(|e| e.file_name());
                            for d in dirs.into_iter().take(60) {
                                let dp = d.path().to_string_lossy().into_owned();
                                let dn = d.file_name().to_string_lossy().into_owned();
                                let cidx = self.tree_paths.len();
                                self.tree_paths.push(dp);
                                self.insert_tree_node(hdrive, &dn, 1, cidx);
                            }
                            unsafe {
                                SendMessageW(
                                    self.treeview,
                                    TVM_EXPAND,
                                    Some(WPARAM(TVE_EXPAND.0 as usize)),
                                    Some(LPARAM(hdrive.0 as isize)),
                                );
                            }
                        }
                    }
                }
            }
        }
        self.suppress_tree_sel = false;
    }

    fn insert_tree_node(
        &self,
        parent: windows::Win32::UI::Controls::HTREEITEM,
        text: &str,
        icon: i32,
        param: usize,
    ) -> windows::Win32::UI::Controls::HTREEITEM {
        let mut wt = to_wide(text);
        let tvis = TVINSERTSTRUCTW {
            hParent: parent,
            hInsertAfter: TVI_FIRST,
            Anonymous: windows::Win32::UI::Controls::TVINSERTSTRUCTW_0 {
                itemex: TVITEMEXW {
                    mask: TVIF_TEXT | TVIF_IMAGE | TVIF_SELECTEDIMAGE | TVIF_PARAM,
                    pszText: windows::core::PWSTR(wt.as_mut_ptr()),
                    iImage: icon,
                    iSelectedImage: icon,
                    lParam: LPARAM(param as isize),
                    ..Default::default()
                },
            },
        };
        unsafe {
            let res = SendMessageW(self.treeview, TVM_INSERTITEMW, None, Some(LPARAM(&tvis as *const _ as isize)));
            windows::Win32::UI::Controls::HTREEITEM(res.0)
        }
    }

    fn refresh_list(&mut self) {
        let mut rows = Vec::new();
        let filter_lower = self.filter.trim().to_ascii_lowercase();

        if let Some(ref arc) = self.archive {
            let addr = if self.archive_folder.is_empty() {
                arc.path().to_string_lossy().into_owned()
            } else {
                format!("{}\\{}", arc.path().display(), self.archive_folder.replace('/', "\\"))
            };
            set_text(self.addr_edit, &addr);
            let title = format!("{} - Stratum", arc.path().file_name().and_then(|s| s.to_str()).unwrap_or("Stratum"));
            set_text(self.hwnd, &title);

            rows.push(DisplayRow {
                name: "..".into(),
                full_path: String::new(),
                is_parent: true,
                is_dir: true,
                is_archive: false,
                size: 0,
                packed: 0,
                type_name: String::new(),
                modified: String::new(),
                method: String::new(),
                crc: String::new(),
                encrypted: false,
                entry_index: None,
            });

            let tree = ArchiveTree::new(arc.entries());
            let items = tree.list(&self.archive_folder);
            for item in items {
                if !filter_lower.is_empty() && !item.name.to_ascii_lowercase().contains(&filter_lower) {
                    continue;
                }
                let type_name = if item.is_dir {
                    "File folder".into()
                } else {
                    file_type_label(&item.name)
                };
                let modified = item
                    .modified
                    .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_default();
                let method = item
                    .entry_index
                    .and_then(|i| arc.entries().get(i))
                    .and_then(|e| e.method.clone())
                    .unwrap_or_default();
                let crc = item.crc.map(|c| format!("{c:08X}")).unwrap_or_default();
                rows.push(DisplayRow {
                    name: if item.encrypted { format!("{} *", item.name) } else { item.name },
                    full_path: item.full_path,
                    is_parent: false,
                    is_dir: item.is_dir,
                    is_archive: false,
                    size: item.size,
                    packed: item.packed,
                    type_name,
                    modified,
                    method,
                    crc,
                    encrypted: item.encrypted,
                    entry_index: item.entry_index,
                });
            }
        } else {
            set_text(self.addr_edit, &self.disk_folder.to_string_lossy());
            set_text(self.hwnd, &format!("{} - Stratum", self.disk_folder.display()));

            if self.disk_folder.parent().is_some() {
                rows.push(DisplayRow {
                    name: "..".into(),
                    full_path: String::new(),
                    is_parent: true,
                    is_dir: true,
                    is_archive: false,
                    size: 0,
                    packed: 0,
                    type_name: String::new(),
                    modified: String::new(),
                    method: String::new(),
                    crc: String::new(),
                    encrypted: false,
                    entry_index: None,
                });
            }

            if let Ok(rd) = fs::read_dir(&self.disk_folder) {
                for entry in rd.filter_map(|e| e.ok()) {
                    let p = entry.path();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !filter_lower.is_empty() && !name.to_ascii_lowercase().contains(&filter_lower) {
                        continue;
                    }
                    let meta = match entry.metadata() {
                        Ok(m) => m,
                        Err(_) => continue,
                    };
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
                    let type_name = if is_dir {
                        "File folder".into()
                    } else if is_arc {
                        "Archive".into()
                    } else {
                        file_type_label(&name)
                    };
                    rows.push(DisplayRow {
                        name,
                        full_path: p.to_string_lossy().into_owned(),
                        is_parent: false,
                        is_dir,
                        is_archive: is_arc,
                        size,
                        packed: size,
                        type_name,
                        modified,
                        method: String::new(),
                        crc: String::new(),
                        encrypted: false,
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
                SortCol::Name => a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()),
                SortCol::Size => a.size.cmp(&b.size),
                SortCol::Packed => a.packed.cmp(&b.packed),
                SortCol::Type => a.type_name.cmp(&b.type_name),
                SortCol::Modified => a.modified.cmp(&b.modified),
                SortCol::Method => a.method.cmp(&b.method),
                SortCol::Crc => a.crc.cmp(&b.crc),
            };
            if asc { ord } else { ord.reverse() }
        });

        self.rows = rows;
        self.populate_listview();
        self.update_commands();
        self.update_status();
    }

    fn populate_listview(&self) {
        unsafe {
            SendMessageW(self.listview, LVM_DELETEALLITEMS, None, None);
            for (idx, row) in self.rows.iter().enumerate() {
                let icon_name = if row.is_parent || row.is_dir {
                    "folder"
                } else {
                    row.name.trim_end_matches(" *")
                };
                let i_image = sys_icon_index(icon_name, row.is_dir || row.is_parent);
                let mut wname = to_wide(&row.name);
                let lvi = LVITEMW {
                    mask: LVIF_TEXT | LVIF_IMAGE | LVIF_PARAM,
                    iItem: idx as i32,
                    iSubItem: 0,
                    pszText: windows::core::PWSTR(wname.as_mut_ptr()),
                    iImage: i_image,
                    lParam: LPARAM(idx as isize),
                    ..Default::default()
                };
                SendMessageW(self.listview, LVM_INSERTITEMW, None, Some(LPARAM(&lvi as *const _ as isize)));

                if !row.is_parent {
                    let size_s = if row.is_dir && row.size == 0 {
                        String::new()
                    } else {
                        fmt_num(row.size)
                    };
                    let packed_s = if row.is_dir || row.packed == 0 {
                        String::new()
                    } else {
                        fmt_num(row.packed)
                    };
                    self.set_subitem(idx as i32, 1, &size_s);
                    self.set_subitem(idx as i32, 2, &packed_s);
                    self.set_subitem(idx as i32, 3, &row.type_name);
                    self.set_subitem(idx as i32, 4, &row.modified);
                    self.set_subitem(idx as i32, 5, &row.method);
                    self.set_subitem(idx as i32, 6, &row.crc);
                }
            }
        }
    }

    unsafe fn set_subitem(&self, item: i32, sub: i32, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut w = to_wide(text);
        let lvi = LVITEMW {
            iSubItem: sub,
            pszText: windows::core::PWSTR(w.as_mut_ptr()),
            ..Default::default()
        };
        SendMessageW(
            self.listview,
            LVM_SETITEMTEXTW,
            Some(WPARAM(item as usize)),
            Some(LPARAM(&lvi as *const _ as isize)),
        );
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

    fn selected_indexes_in_archive(&self) -> Option<Vec<usize>> {
        let arc = self.archive.as_ref()?;
        let sel = self.selected_rows();
        if sel.is_empty() {
            return None;
        }
        let paths: Vec<&str> = sel.iter().map(|r| r.full_path.as_str()).collect();
        let tree = ArchiveTree::new(arc.entries());
        Some(tree.indexes_under(&paths))
    }

    fn activate_selected(&mut self) {
        let sel_idx = unsafe {
            SendMessageW(self.listview, 0x100C, Some(WPARAM(usize::MAX)), Some(LPARAM(0x0002))).0
        };
        if sel_idx < 0 {
            return;
        }
        let Some(row) = self.rows.get(sel_idx as usize).cloned() else {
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
            } else {
                self.cmd_view();
            }
        } else if row.is_dir {
            self.show_disk_folder(PathBuf::from(row.full_path));
        } else if row.is_archive {
            self.open_archive(Path::new(&row.full_path));
        } else {
            let w = to_wide(&row.full_path);
            unsafe {
                ShellExecuteW(Some(self.hwnd), None, PCWSTR(w.as_ptr()), None, None, SW_SHOW);
            }
        }
    }

    fn go_up(&mut self) {
        if self.archive.is_some() {
            if self.archive_folder.is_empty() {
                let dir = self.disk_folder.clone();
                self.show_disk_folder(dir);
            } else {
                self.archive_folder = self
                    .archive_folder
                    .rsplit_once('/')
                    .map(|(p, _)| p.to_string())
                    .unwrap_or_default();
                self.refresh_list();
            }
        } else if let Some(parent) = self.disk_folder.parent().map(Path::to_path_buf) {
            self.show_disk_folder(parent);
        }
    }

    fn navigate_address(&mut self, text: &str) {
        let t = text.trim();
        if t.is_empty() {
            return;
        }
        let p = PathBuf::from(t);
        if p.is_dir() {
            self.show_disk_folder(p);
        } else if p.is_file() && detect_kind(&p).is_some() {
            self.open_archive(&p);
        }
    }

    fn handle_drop(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if paths.len() == 1 && self.archive.is_none() && detect_kind(&paths[0]).is_some() {
            self.open_archive(&paths[0]);
            return;
        }
        if let Some(ref arc) = self.archive {
            if arc.kind().can_modify() {
                let mods = Modification {
                    add: paths,
                    add_to_folder: self.archive_folder.clone(),
                    ..Default::default()
                };
                self.run_modify(mods, "Adding files to archive...");
                return;
            }
        }
        self.create_archive_from(paths);
    }

    fn select_all(&self) {
        unsafe {
            let lvi = LVITEMW {
                state: LIST_VIEW_ITEM_STATE_FLAGS(0x0002),
                stateMask: LIST_VIEW_ITEM_STATE_FLAGS(0x0002),
                ..Default::default()
            };
            SendMessageW(
                self.listview,
                0x102B,
                Some(WPARAM(usize::MAX)),
                Some(LPARAM(&lvi as *const _ as isize)),
            );
        }
    }

    fn invert_selection(&self) {
        unsafe {
            for i in 0..self.rows.len() {
                if self.rows[i].is_parent {
                    continue;
                }
                let cur = SendMessageW(self.listview, 0x102C, Some(WPARAM(i)), Some(LPARAM(0x0002))).0;
                let next = if cur != 0 { 0 } else { 0x0002 };
                let lvi = LVITEMW {
                    state: LIST_VIEW_ITEM_STATE_FLAGS(next),
                    stateMask: LIST_VIEW_ITEM_STATE_FLAGS(0x0002),
                    ..Default::default()
                };
                SendMessageW(self.listview, 0x102B, Some(WPARAM(i)), Some(LPARAM(&lvi as *const _ as isize)));
            }
        }
    }

    fn copy_selected_names(&self) {
        let names: Vec<String> = self
            .selected_rows()
            .into_iter()
            .map(|r| r.full_path.clone())
            .collect();
        if names.is_empty() {
            return;
        }
        let text = names.join("\r\n");
        let wide = to_wide(&text);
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
                add_menu_item(pop, IDM_EXTRACT, "&Extract to specified folder...");
                add_menu_item(pop, IDM_EXTRACT_HERE, "Extract &without confirmation");
                add_menu_sep(pop);
                add_menu_item(pop, IDM_VIEW, "&View file");
                add_menu_item(pop, IDM_RENAME, "&Rename");
                add_menu_item(pop, IDM_DELETE, "&Delete");
                add_menu_sep(pop);
                add_menu_item(pop, IDM_COPY_NAMES, "Copy names");
                add_menu_item(pop, IDM_SELECT_ALL, "Select all");
            } else {
                add_menu_item(pop, IDM_ADD, "&Add to archive...");
                add_menu_item(pop, IDM_EXTRACT, "&Extract to...");
                add_menu_sep(pop);
                add_menu_item(pop, IDM_SELECT_ALL, "Select all");
                add_menu_item(pop, IDM_COPY_NAMES, "Copy full paths");
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = TrackPopupMenu(pop, TPM_LEFTALIGN | TPM_RIGHTBUTTON, pt.x, pt.y, None, self.hwnd, None);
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

        unsafe {
            let tb_en = |id: u16, en: bool| {
                SendMessageW(
                    self.toolbar,
                    TB_ENABLEBUTTON,
                    Some(WPARAM(id as usize)),
                    Some(LPARAM(en as isize)),
                );
            };
            tb_en(IDM_ADD, !in_arc || can_mod);
            tb_en(IDM_EXTRACT, in_arc || (sel.len() == 1 && sel[0].is_archive));
            tb_en(IDM_TEST, in_arc);
            tb_en(IDM_VIEW, in_arc && one_file);
            tb_en(IDM_DELETE, can_mod && has_sel);
            tb_en(IDM_FIND, in_arc);
            tb_en(IDM_INFO, in_arc);
            tb_en(IDM_COMMENT, can_cmt);

            let m_en = |id: u16, en: bool| {
                let flag = if en {
                    MF_BYCOMMAND | MF_ENABLED
                } else {
                    MF_BYCOMMAND | MF_GRAYED | MF_DISABLED
                };
                EnableMenuItem(self.hmenu, id as u32, flag);
            };
            m_en(IDM_CLOSE_ARCHIVE, in_arc);
            m_en(IDM_PASSWORD, in_arc);
            m_en(IDM_ADD, !in_arc || can_mod);
            m_en(IDM_EXTRACT, in_arc || (sel.len() == 1 && sel[0].is_archive));
            m_en(IDM_EXTRACT_HERE, in_arc);
            m_en(IDM_TEST, in_arc);
            m_en(IDM_VIEW, in_arc && one_file);
            m_en(IDM_DELETE, can_mod && has_sel);
            m_en(IDM_RENAME, can_mod && sel.len() == 1);
            m_en(IDM_COMMENT, can_cmt);
            m_en(IDM_FIND, in_arc);
            m_en(IDM_INFO, in_arc);

            CheckMenuItem(
                self.hmenu,
                IDM_TOGGLE_TREE as u32,
                MF_BYCOMMAND.0 | if self.settings.show_tree { MF_CHECKED.0 } else { MF_UNCHECKED.0 },
            );
            CheckMenuItem(
                self.hmenu,
                IDM_EXPLORER_MENU as u32,
                MF_BYCOMMAND.0 | if shell_reg::is_registered() { MF_CHECKED.0 } else { MF_UNCHECKED.0 },
            );
        }
    }

    fn update_status(&self) {
        let mut folders = 0usize;
        let mut files = 0usize;
        let mut total_bytes = 0u64;
        for r in &self.rows {
            if r.is_parent {
                continue;
            }
            if r.is_dir {
                folders += 1;
            } else {
                files += 1;
                total_bytes += r.size;
            }
        }
        let sel = self.selected_rows();
        let sel_bytes: u64 = sel.iter().filter(|r| !r.is_dir).map(|r| r.size).sum();

        let main_text = if sel.is_empty() {
            format!(
                "Total {} folder(s) and {} file(s), {} bytes",
                folders,
                files,
                fmt_num(total_bytes)
            )
        } else {
            format!(
                "Selected {} item(s), {} bytes  |  Total {} folder(s), {} file(s)",
                sel.len(),
                fmt_num(sel_bytes),
                folders,
                files
            )
        };

        let right_text = match &self.archive {
            Some(arc) => {
                let ro = if arc.kind().can_modify() { "" } else { " (read-only)" };
                format!("{}{ro}", arc.kind().display_name())
            }
            None => "Folder".into(),
        };

        let has_pw = self
            .archive
            .as_ref()
            .is_some_and(|a| a.password().is_some() || a.has_encrypted_entries());
        unsafe {
            let icon_lparam = if has_pw { self.icons.key_icon.0 as isize } else { 0 };
            SendMessageW(self.statusbar, SB_SETICON, Some(WPARAM(0)), Some(LPARAM(icon_lparam)));
            let w1 = to_wide(&main_text);
            let w2 = to_wide(&right_text);
            SendMessageW(self.statusbar, SB_SETTEXTW, Some(WPARAM(1)), Some(LPARAM(w1.as_ptr() as isize)));
            SendMessageW(self.statusbar, SB_SETTEXTW, Some(WPARAM(2)), Some(LPARAM(w2.as_ptr() as isize)));
        }
    }

    fn cmd_password(&mut self) {
        let Some(ref mut arc) = self.archive else {
            return;
        };
        let name = arc.path().file_name().and_then(|s| s.to_str()).unwrap_or("archive");
        if let Some(pw) = ask_password(self.hwnd, name, Some("Set password for this archive:")) {
            arc.set_password(if pw.is_empty() { None } else { Some(pw) });
            self.update_status();
        }
    }

    fn cmd_add(&mut self) {
        if let Some(ref arc) = self.archive {
            if !arc.kind().can_modify() {
                msg_info(self.hwnd, "Stratum", "RAR archives are read-only and cannot be modified.");
                return;
            }
            let picked = pick_files_multi(self.hwnd, "Select files to add to archive");
            if picked.is_empty() {
                return;
            }
            let mods = Modification {
                add: picked,
                add_to_folder: self.archive_folder.clone(),
                ..Default::default()
            };
            self.run_modify(mods, "Adding files to archive...");
            return;
        }

        let sel: Vec<PathBuf> = self
            .selected_rows()
            .into_iter()
            .map(|r| PathBuf::from(&r.full_path))
            .collect();
        let sources = if sel.is_empty() {
            pick_files_multi(self.hwnd, "Select files to archive")
        } else {
            sel
        };
        if !sources.is_empty() {
            self.create_archive_from(sources);
        }
    }

    fn create_archive_from(&mut self, sources: Vec<PathBuf>) {
        let first = &sources[0];
        let parent = first.parent().unwrap_or(&self.disk_folder);
        let stem = if sources.len() == 1 {
            first.file_stem().and_then(|s| s.to_str()).unwrap_or("Archive")
        } else {
            parent.file_name().and_then(|s| s.to_str()).unwrap_or("Archive")
        };
        let suggested = parent.join(format!("{stem}.zip"));
        let Some(req) = ask_create(self.hwnd, &suggested) else {
            return;
        };
        self.start_create_job(sources, req.archive_path, req.options);
    }

    fn cmd_extract(&mut self) {
        if self.archive.is_none() {
            let sel = self.selected_rows();
            if sel.len() == 1 && sel[0].is_archive {
                let p = PathBuf::from(&sel[0].full_path);
                self.open_archive(&p);
            } else {
                return;
            }
        }
        let Some(ref arc) = self.archive else {
            return;
        };
        let stem = arc.path().file_stem().and_then(|s| s.to_str()).unwrap_or("Extracted");
        let default_dest = arc
            .path()
            .parent()
            .unwrap_or(&self.disk_folder)
            .join(stem);
        let Some(req) = ask_extract(self.hwnd, &default_dest) else {
            return;
        };
        self.settings.last_extract_dest = req.dest.to_string_lossy().into_owned();
        let indexes = self.selected_indexes_in_archive();
        self.start_extract_job(req.dest, indexes, req.overwrite, req.open_folder);
    }

    fn cmd_extract_here(&mut self) {
        let Some(ref arc) = self.archive else {
            return;
        };
        let dest = arc.path().parent().unwrap_or(&self.disk_folder).to_path_buf();
        let indexes = self.selected_indexes_in_archive();
        self.start_extract_job(dest, indexes, OverwriteMode::Overwrite, false);
    }

    fn cmd_test(&mut self) {
        let Some(ref arc) = self.archive else {
            return;
        };
        let arc_path = arc.path().to_path_buf();
        let pw = arc.password().map(ToString::to_string);
        self.start_job("Testing archive...", PostJobAction::None, move |prog| {
            let arc = Archive::open(&arc_path, pw.as_deref())?;
            let rep = arc.test(prog)?;
            Ok(JobOutcome::Tested(rep))
        });
    }

    fn cmd_view(&mut self) {
        let Some(ref arc) = self.archive else {
            return;
        };
        let sel = self.selected_rows();
        if sel.len() != 1 || sel[0].is_dir {
            return;
        }
        let Some(idx) = sel[0].entry_index else {
            return;
        };
        let clean_name = sel[0].name.trim_end_matches(" *");
        let tmp_dir = std::env::temp_dir().join("stratum-view");
        let _ = fs::create_dir_all(&tmp_dir);
        let target = tmp_dir.join(format!("{}_{}", std::process::id(), clean_name));
        let mut f = match fs::File::create(&target) {
            Ok(f) => f,
            Err(e) => {
                msg_err(self.hwnd, "View failed", &e.to_string());
                return;
            }
        };
        match arc.read_entry(idx, &mut f, &mut stratum_core::NoProgress) {
            Ok(()) => {
                drop(f);
                self.temp_view_files.push(target.clone());
                let w = to_wide(&target.to_string_lossy());
                unsafe {
                    ShellExecuteW(Some(self.hwnd), None, PCWSTR(w.as_ptr()), None, None, SW_SHOW);
                }
            }
            Err(e) if e.is_password() => {
                drop(f);
                let _ = fs::remove_file(&target);
                self.cmd_password();
            }
            Err(e) => {
                drop(f);
                let _ = fs::remove_file(&target);
                msg_err(self.hwnd, "View failed", &e.to_string());
            }
        }
    }

    fn cmd_delete(&mut self) {
        let Some(ref arc) = self.archive else {
            return;
        };
        if !arc.kind().can_modify() {
            return;
        }
        let Some(idxs) = self.selected_indexes_in_archive() else {
            return;
        };
        if idxs.is_empty() {
            return;
        }
        if !msg_confirm(
            self.hwnd,
            "Confirm delete",
            &format!("Delete {} selected item(s) from the archive?", idxs.len()),
        ) {
            return;
        }
        let mods = Modification {
            delete: idxs,
            ..Default::default()
        };
        self.run_modify(mods, "Deleting from archive...");
    }

    fn cmd_rename(&mut self) {
        let Some(ref arc) = self.archive else {
            return;
        };
        if !arc.kind().can_modify() {
            return;
        }
        let sel = self.selected_rows();
        if sel.len() != 1 {
            return;
        }
        let old_full = sel[0].full_path.clone();
        let old_name = sel[0].name.trim_end_matches(" *");
        let Some(new_name) = ask_rename(self.hwnd, old_name) else {
            return;
        };
        let new_full = if self.archive_folder.is_empty() {
            new_name
        } else {
            format!("{}/{new_name}", self.archive_folder)
        };
        let mods = Modification {
            rename: vec![(old_full, new_full)],
            ..Default::default()
        };
        self.run_modify(mods, "Renaming...");
    }

    fn cmd_comment(&mut self) {
        let Some(ref arc) = self.archive else {
            return;
        };
        if !arc.kind().can_edit_comment() {
            return;
        }
        if let Some(text) = ask_comment(self.hwnd, arc.info().comment.as_deref()) {
            let mods = Modification {
                comment: Some(if text.trim().is_empty() { None } else { Some(text) }),
                ..Default::default()
            };
            self.run_modify(mods, "Updating archive comment...");
        }
    }

    fn cmd_find(&mut self) {
        let Some(ref arc) = self.archive else {
            return;
        };
        let Some(query) = ask_rename(self.hwnd, "*") else {
            return;
        };
        let masks = mask::parse_list(&query);
        let mut hits = Vec::new();
        for e in arc.entries() {
            let name = e.path.rsplit_once('/').map(|(_, n)| n).unwrap_or(&e.path);
            if mask::matches_any(name, &masks) {
                hits.push(e.path.clone());
            }
        }
        if hits.is_empty() {
            msg_info(self.hwnd, "Find files", "No matching entries found.");
        } else {
            let preview = hits.iter().take(25).cloned().collect::<Vec<_>>().join("\n");
            msg_info(
                self.hwnd,
                &format!("Find results ({} match(es))", hits.len()),
                &preview,
            );
        }
    }

    fn cmd_wizard(&mut self) {
        if self.archive.is_some() {
            self.cmd_extract();
        } else {
            self.cmd_add();
        }
    }

    fn start_create_job(&mut self, sources: Vec<PathBuf>, archive_path: PathBuf, opts: CreateOptions) {
        let open_target = if opts.volume_size > 0 {
            PathBuf::from(format!("{}.001", archive_path.display()))
        } else {
            archive_path.clone()
        };
        self.start_job("Creating archive...", PostJobAction::OpenArchive(open_target), move |prog| {
            let created = create(&sources, &archive_path, &opts, prog)?;
            Ok(JobOutcome::Created(created.into_iter().next().unwrap_or(archive_path)))
        });
    }

    fn start_extract_job(
        &mut self,
        dest: PathBuf,
        indexes: Option<Vec<usize>>,
        overwrite: OverwriteMode,
        open_folder: bool,
    ) {
        let Some(ref arc) = self.archive else {
            return;
        };
        let arc_path = arc.path().to_path_buf();
        let pw = arc.password().map(ToString::to_string);
        let base_folder = self.archive_folder.clone();
        self.start_job("Extracting files...", PostJobAction::RefreshDisk, move |prog| {
            let arc = Archive::open(&arc_path, pw.as_deref())?;
            let opts = ExtractOptions {
                overwrite,
                base_folder,
                keep_broken: false,
            };
            let rep = arc.extract(indexes.as_deref(), &dest, &opts, prog)?;
            Ok(JobOutcome::Extracted(rep, dest, open_folder))
        });
    }

    fn run_modify(&mut self, mods: Modification, title: &str) {
        let Some(ref arc) = self.archive else {
            return;
        };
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
            let mut progress = UiProgress {
                notify_hwnd,
                ctrl: ctrl_worker,
                total: 0,
                done: 0,
                last_pct: 0,
            };
            let outcome = match work(&mut progress) {
                Ok(o) => o,
                Err(e) => JobOutcome::Error(e),
            };
            let boxed = Box::into_raw(Box::new(outcome));
            unsafe {
                let _ = PostMessageW(Some(notify_hwnd), WM_APP_JOB_DONE, WPARAM(0), LPARAM(boxed as isize));
            }
        });
    }

    fn finish_job(&mut self, outcome: JobOutcome) {
        let Some((pw_win, _, post)) = self.active_job.take() else {
            return;
        };
        unsafe {
            let _ = EnableWindow(self.hwnd, true);
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(pw_win.hwnd);
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(self.hwnd);
        }

        match outcome {
            JobOutcome::Created(p) => {
                if let PostJobAction::OpenArchive(target) = post {
                    self.open_archive(&target);
                } else {
                    self.open_archive(&p);
                }
            }
            JobOutcome::Extracted(rep, dest, open_folder) => {
                if !rep.errors.is_empty() {
                    msg_err(self.hwnd, "Extraction warnings", &rep.errors.join("\n"));
                }
                if open_folder {
                    let w = to_wide(&dest.to_string_lossy());
                    unsafe {
                        ShellExecuteW(Some(self.hwnd), None, PCWSTR(w.as_ptr()), None, None, SW_SHOW);
                    }
                }
            }
            JobOutcome::Tested(rep) => {
                if rep.errors.is_empty() {
                    msg_info(
                        self.hwnd,
                        "Test result",
                        &format!(
                            "No errors found.\nTested {} file(s) ({} bytes).",
                            rep.files,
                            fmt_num(rep.bytes)
                        ),
                    );
                } else {
                    msg_err(self.hwnd, "Test found errors", &rep.errors.join("\n"));
                }
            }
            JobOutcome::Modified => {
                self.reload_archive();
            }
            JobOutcome::Error(Error::Cancelled) => {}
            JobOutcome::Error(e) => {
                msg_err(self.hwnd, "Operation failed", &e.to_string());
            }
        }
    }
}

fn file_type_label(name: &str) -> String {
    match Path::new(name).extension().and_then(|s| s.to_str()) {
        Some(ext) if !ext.is_empty() => format!("{} file", ext.to_ascii_uppercase()),
        _ => "File".into(),
    }
}

#[allow(dead_code)]
fn _unused_helpers() {
    let _ = (InvalidateRect, GetKeyState, VK_CONTROL, VK_SHIFT);
}

//! Win32 command, control, and custom message IDs.

pub const ID_ICON_APP: u16 = 1;

// Menu & Toolbar Commands
pub const IDM_OPEN: u16 = 1001;
pub const IDM_CLOSE_ARCHIVE: u16 = 1002;
pub const IDM_CHANGE_FOLDER: u16 = 1003;
pub const IDM_PASSWORD: u16 = 1004;
pub const IDM_EXIT: u16 = 1005;

pub const IDM_ADD: u16 = 1101;
pub const IDM_EXTRACT: u16 = 1102;
pub const IDM_EXTRACT_HERE: u16 = 1103;
pub const IDM_TEST: u16 = 1104;
pub const IDM_VIEW: u16 = 1105;
pub const IDM_DELETE: u16 = 1106;
pub const IDM_RENAME: u16 = 1107;
pub const IDM_COMMENT: u16 = 1108;

pub const IDM_SELECT_ALL: u16 = 1201;
pub const IDM_INVERT_SEL: u16 = 1202;
pub const IDM_COPY_NAMES: u16 = 1203;

pub const IDM_FIND: u16 = 1301;
pub const IDM_WIZARD: u16 = 1302;
pub const IDM_INFO: u16 = 1303;

pub const IDM_TOGGLE_TREE: u16 = 1401;
pub const IDM_EXPLORER_MENU: u16 = 1402;
pub const IDM_REFRESH: u16 = 1403;

pub const IDM_ABOUT: u16 = 1501;

pub const IDM_UP: u16 = 1601;

// Child Controls
pub const IDC_TOOLBAR: u16 = 2001;
pub const IDC_UP_BTN: u16 = 2002;
pub const IDC_ADDR_EDIT: u16 = 2003;
pub const IDC_FILTER_EDIT: u16 = 2004;
pub const IDC_TREEVIEW: u16 = 2005;
pub const IDC_LISTVIEW: u16 = 2006;
pub const IDC_STATUSBAR: u16 = 2007;

// Custom window messages
pub const WM_APP_JOB_PROGRESS: u32 = 0x8001; // wParam = percent (0..100), lParam = *mut String (current item)
pub const WM_APP_JOB_DONE: u32 = 0x8002; // lParam = *mut JobOutcome
pub const WM_APP_ASK_REPLACE: u32 = 0x8003; // lParam = *mut ReplacePrompt

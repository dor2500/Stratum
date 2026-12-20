//! Win32 command, control, and custom message IDs.

pub const ID_ICON_APP: u16 = 1;

// File
pub const IDM_OPEN: u16 = 1001;
pub const IDM_CLOSE_ARCHIVE: u16 = 1002;
pub const IDM_CHANGE_FOLDER: u16 = 1003;
pub const IDM_PASSWORD: u16 = 1004;
pub const IDM_EXIT: u16 = 1005;
pub const IDM_SAVE_COPY: u16 = 1006;
pub const IDM_CHANGE_DRIVE: u16 = 1007;
pub const IDM_COPY_FILES: u16 = 1008;
pub const IDM_PASTE_FILES: u16 = 1009;
pub const IDM_RECENT_BASE: u16 = 1050; // .. 1057

// Commands
pub const IDM_ADD: u16 = 1101;
pub const IDM_EXTRACT: u16 = 1102;
pub const IDM_EXTRACT_HERE: u16 = 1103;
pub const IDM_TEST: u16 = 1104;
pub const IDM_VIEW: u16 = 1105;
pub const IDM_DELETE: u16 = 1106;
pub const IDM_RENAME: u16 = 1107;
pub const IDM_COMMENT: u16 = 1108;

// Selection
pub const IDM_SELECT_ALL: u16 = 1201;
pub const IDM_INVERT_SEL: u16 = 1202;
pub const IDM_COPY_NAMES: u16 = 1203;
pub const IDM_SELECT_GROUP: u16 = 1204;
pub const IDM_DESELECT_GROUP: u16 = 1205;

// Tools
pub const IDM_FIND: u16 = 1301;
pub const IDM_WIZARD: u16 = 1302;
pub const IDM_INFO: u16 = 1303;
pub const IDM_VIRUS_SCAN: u16 = 1304;
pub const IDM_CONVERT: u16 = 1305;
pub const IDM_REPAIR: u16 = 1306;
pub const IDM_SFX: u16 = 1307;
pub const IDM_REPORT: u16 = 1308;
pub const IDM_BENCHMARK: u16 = 1309;

// Options
pub const IDM_TOGGLE_TREE: u16 = 1401;
pub const IDM_REFRESH: u16 = 1403;
pub const IDM_SETTINGS: u16 = 1404;
pub const IDM_VIEW_DETAILS: u16 = 1405;
pub const IDM_VIEW_LIST: u16 = 1406;
pub const IDM_GRID_LINES: u16 = 1407;
pub const IDM_THEME_SYSTEM: u16 = 1410;
pub const IDM_THEME_LIGHT: u16 = 1411;
pub const IDM_THEME_DARK: u16 = 1412;
pub const IDM_LANG_AUTO: u16 = 1415;
pub const IDM_LANG_EN: u16 = 1416;
pub const IDM_LANG_HE: u16 = 1417;

// Favorites
pub const IDM_FAV_ADD: u16 = 1451;
pub const IDM_FAV_ORGANIZE: u16 = 1452;
pub const IDM_FAV_BASE: u16 = 1460; // .. 1523

// Help
pub const IDM_ABOUT: u16 = 1501;
pub const IDM_HELP: u16 = 1502;
pub const IDM_HOMEPAGE: u16 = 1503;
pub const IDM_CHECK_UPDATES: u16 = 1504;

pub const IDM_DRIVE_BASE: u16 = 1700; // .. 1725

// Child Controls
pub const IDC_TOOLBAR: u16 = 2001;
pub const IDC_UP_BTN: u16 = 2002;
pub const IDC_ADDR: u16 = 2003;
pub const IDC_TREEVIEW: u16 = 2005;
pub const IDC_LISTVIEW: u16 = 2006;
pub const IDC_STATUSBAR: u16 = 2007;
pub const IDC_ADDR_ICON: u16 = 2008;

// Custom window messages
pub const WM_APP_JOB_PROGRESS: u32 = 0x8001; // wParam = percent (0..100), lParam = *mut String (current item)
pub const WM_APP_JOB_DONE: u32 = 0x8002; // lParam = *mut JobOutcome
pub const WM_APP_ASK_REPLACE: u32 = 0x8003; // lParam = *mut ReplacePrompt
pub const WM_APP_ADDR_ENTER: u32 = 0x8004;
pub const WM_APP_UPDATE: u32 = 0x8005; // wParam = 1 if the user asked, lParam = *mut update::Outcome

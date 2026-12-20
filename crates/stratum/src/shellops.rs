//! Windows shell integration: file clipboard, Recycle Bin, drag-out to Explorer, file
//! associations, Start menu install / uninstall, virus scan and shell file-type names.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use windows::core::{implement, BOOL, HRESULT, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, S_OK};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{CoCreateInstance, IDataObject, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, DROPEFFECT, DROPEFFECT_COPY,
};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER,
    REG_DWORD, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{
    DragQueryFileW, ILCreateFromPathW, ILFindLastID, ILFree, IShellLinkW, SHChangeNotify,
    SHCreateDataObject, SHFileOperationW, SHGetFileInfoW, ShellExecuteW, ShellLink, FOF_ALLOWUNDO,
    FO_DELETE, HDROP, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHFILEINFOW, SHFILEOPSTRUCTW,
    SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::dialogs::to_wide;

const CF_HDROP: u32 = 15;

// ============================================================================
// Registry helpers (HKCU)
// ============================================================================

pub fn reg_set(sub: &str, name: Option<&str>, value: &str) {
    let ws = to_wide(sub);
    let wn = name.map(to_wide);
    let wv = to_wide(value);
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(ws.as_ptr()),
            wn.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()),
            REG_SZ.0,
            Some(wv.as_ptr() as *const c_void),
            (wv.len() * 2) as u32,
        );
    }
}

fn reg_set_dword(sub: &str, name: &str, value: u32) {
    let ws = to_wide(sub);
    let wn = to_wide(name);
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(ws.as_ptr()), PCWSTR(wn.as_ptr()), REG_DWORD.0, Some(&value as *const u32 as *const c_void), 4);
    }
}

pub fn reg_get(sub: &str, name: Option<&str>) -> Option<String> {
    let ws = to_wide(sub);
    let wn = name.map(to_wide);
    let pn = wn.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null());
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    unsafe {
        let r = RegGetValueW(HKEY_CURRENT_USER, PCWSTR(ws.as_ptr()), pn, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut c_void), Some(&mut size));
        if r.is_err() {
            return None;
        }
    }
    let len = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn reg_delete_value(sub: &str, name: Option<&str>) {
    let ws = to_wide(sub);
    let wn = name.map(to_wide);
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(ws.as_ptr()), wn.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()));
    }
}

fn reg_delete_tree(sub: &str) {
    let ws = to_wide(sub);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(ws.as_ptr()));
    }
}

fn exe_path() -> String {
    std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

// ============================================================================
// File associations
// ============================================================================

const PROGID: &str = "Stratum.Archive";

pub fn is_associated(ext: &str) -> bool {
    reg_get(&format!(r"Software\Classes\.{ext}"), None).is_some_and(|v| v == PROGID)
}

/// Makes Stratum the handler for each extension in `on` and removes it from those in `off`.
pub fn set_associations(on: &[&str], off: &[&str]) {
    let exe = exe_path();
    reg_set(&format!(r"Software\Classes\{PROGID}"), None, "Stratum archive");
    reg_set(&format!(r"Software\Classes\{PROGID}\DefaultIcon"), None, &format!("\"{exe}\",1"));
    reg_set(&format!(r"Software\Classes\{PROGID}\shell\open\command"), None, &format!("\"{exe}\" \"%1\""));
    reg_set(r"Software\Classes\Applications\Stratum.exe\shell\open\command", None, &format!("\"{exe}\" \"%1\""));
    for ext in on {
        let key = format!(r"Software\Classes\.{ext}");
        let cur = reg_get(&key, None);
        if cur.as_deref() != Some(PROGID) {
            if let Some(prev) = cur.filter(|v| !v.is_empty()) {
                reg_set(&key, Some("Stratum.Backup"), &prev);
            }
            reg_set(&key, None, PROGID);
        }
        reg_set(&format!(r"{key}\OpenWithProgids"), Some(PROGID), "");
    }
    for ext in off {
        let key = format!(r"Software\Classes\.{ext}");
        if reg_get(&key, None).as_deref() == Some(PROGID) {
            match reg_get(&key, Some("Stratum.Backup")) {
                Some(prev) => {
                    reg_set(&key, None, &prev);
                    reg_delete_value(&key, Some("Stratum.Backup"));
                }
                None => reg_delete_value(&key, None),
            }
        }
        reg_delete_value(&format!(r"{key}\OpenWithProgids"), Some(PROGID));
    }
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

// ============================================================================
// Install / uninstall (used by the setup .exe, which is a Stratum SFX)
// ============================================================================

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Stratum";

fn start_menu_link() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Stratum.lnk"))
}

fn create_shortcut(link: &Path, target: &str, desc: &str) -> windows::core::Result<()> {
    unsafe {
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let t = to_wide(target);
        sl.SetPath(PCWSTR(t.as_ptr()))?;
        let d = to_wide(desc);
        sl.SetDescription(PCWSTR(d.as_ptr()))?;
        if let Some(dir) = Path::new(target).parent() {
            let w = to_wide(&dir.to_string_lossy());
            sl.SetWorkingDirectory(PCWSTR(w.as_ptr()))?;
        }
        let pf: IPersistFile = windows::core::Interface::cast(&sl)?;
        let l = to_wide(&link.to_string_lossy());
        pf.Save(PCWSTR(l.as_ptr()), true)
    }
}

/// Registers the running copy as installed: Start menu shortcut, Apps & features entry,
/// Explorer context menu and "Open with" entries.
pub fn register_install() {
    let exe = exe_path();
    let dir = Path::new(&exe).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(link) = start_menu_link() {
        let _ = create_shortcut(&link, &exe, crate::i18n::t("Stratum archive manager"));
    }
    reg_set(UNINSTALL_KEY, Some("DisplayName"), "Stratum");
    reg_set(UNINSTALL_KEY, Some("DisplayVersion"), env!("CARGO_PKG_VERSION"));
    reg_set(UNINSTALL_KEY, Some("Publisher"), "dor2500");
    reg_set(UNINSTALL_KEY, Some("DisplayIcon"), &format!("\"{exe}\",0"));
    reg_set(UNINSTALL_KEY, Some("InstallLocation"), &dir);
    reg_set(UNINSTALL_KEY, Some("URLInfoAbout"), "https://github.com/dor2500/Stratum");
    reg_set(UNINSTALL_KEY, Some("UninstallString"), &format!("\"{exe}\" --uninstall"));
    reg_set_dword(UNINSTALL_KEY, "NoModify", 1);
    reg_set_dword(UNINSTALL_KEY, "NoRepair", 1);
    let size_kb: u64 = std::fs::read_dir(&dir)
        .map(|rd| rd.filter_map(|e| e.ok()).filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum::<u64>() / 1024)
        .unwrap_or(0);
    reg_set_dword(UNINSTALL_KEY, "EstimatedSize", size_kb as u32);
    crate::shell_reg::register();
    let all: Vec<&str> = crate::tooldlg::ASSOC_EXTS.to_vec();
    // Offer Stratum in "Open with" for every format; take over only extensions nobody owns.
    let free: Vec<&str> = all.iter().copied().filter(|e| reg_get(&format!(r"Software\Classes\.{e}"), None).is_none_or(|v| v.is_empty())).collect();
    set_associations(&free, &[]);
    for e in &all {
        reg_set(&format!(r"Software\Classes\.{e}\OpenWithProgids"), Some(PROGID), "");
    }
}

/// Removes everything [`register_install`] added and deletes the program folder.
pub fn uninstall() {
    crate::shell_reg::unregister();
    let all: Vec<&str> = crate::tooldlg::ASSOC_EXTS.to_vec();
    set_associations(&[], &all);
    reg_delete_tree(&format!(r"Software\Classes\{PROGID}"));
    reg_delete_tree(r"Software\Classes\Applications\Stratum.exe");
    reg_delete_tree(UNINSTALL_KEY);
    if let Some(link) = start_menu_link() {
        let _ = std::fs::remove_file(link);
    }
    let exe = exe_path();
    if let Some(dir) = Path::new(&exe).parent() {
        // The folder can only go once this process has exited.
        let cmd = format!("ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display());
        let _ = std::process::Command::new("cmd").args(["/c", &cmd]).current_dir(std::env::temp_dir()).creation_flags(0x0800_0000).spawn();
    }
}

// ============================================================================
// Clipboard (files)
// ============================================================================

/// Puts files on the clipboard as CF_HDROP, so Explorer can paste them.
pub fn copy_files_to_clipboard(hwnd: HWND, files: &[PathBuf]) -> bool {
    if files.is_empty() {
        return false;
    }
    let mut list: Vec<u16> = Vec::new();
    for f in files {
        list.extend(f.as_os_str().to_string_lossy().encode_utf16());
        list.push(0);
    }
    list.push(0);
    let header = 20usize; // DROPFILES
    unsafe {
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, header + list.len() * 2) else {
            return false;
        };
        let p = GlobalLock(hmem) as *mut u8;
        if p.is_null() {
            return false;
        }
        *(p as *mut u32) = header as u32; // pFiles
        *(p.add(16) as *mut u32) = 1; // fWide
        std::ptr::copy_nonoverlapping(list.as_ptr() as *const u8, p.add(header), list.len() * 2);
        let _ = GlobalUnlock(hmem);
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF_HDROP, Some(HANDLE(hmem.0))).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

/// Files Explorer (or Stratum) put on the clipboard.
pub fn files_from_clipboard(hwnd: HWND) -> Vec<PathBuf> {
    let mut out = Vec::new();
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP).is_err() || OpenClipboard(Some(hwnd)).is_err() {
            return out;
        }
        if let Ok(h) = GetClipboardData(CF_HDROP) {
            let hdrop = HDROP(h.0);
            let n = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..n {
                let len = DragQueryFileW(hdrop, i, None);
                let mut buf = vec![0u16; len as usize + 1];
                DragQueryFileW(hdrop, i, Some(&mut buf));
                out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])));
            }
        }
        let _ = CloseClipboard();
    }
    out
}

// ============================================================================
// Recycle Bin
// ============================================================================

/// Sends files and folders to the Recycle Bin (Explorer shows its own confirmation).
pub fn recycle(hwnd: HWND, files: &[PathBuf]) -> bool {
    let mut list: Vec<u16> = Vec::new();
    for f in files {
        list.extend(f.as_os_str().to_string_lossy().encode_utf16());
        list.push(0);
    }
    list.push(0);
    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(list.as_ptr()),
        fFlags: FOF_ALLOWUNDO.0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

// ============================================================================
// Drag files out to Explorer
// ============================================================================

#[implement(IDropSource)]
struct DropSource;

impl IDropSource_Impl for DropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            HRESULT(0x0004_0101) // DRAGDROP_S_CANCEL
        } else if keys.0 & 0x0001 == 0 {
            HRESULT(0x0004_0100) // DRAGDROP_S_DROP (left button released)
        } else {
            S_OK
        }
    }
    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        HRESULT(0x0004_0102) // DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Starts an OLE drag of `files` (all in one folder). Returns true when they were dropped.
pub fn drag_files(files: &[PathBuf]) -> bool {
    let Some(folder) = files.first().and_then(|f| f.parent()) else {
        return false;
    };
    unsafe {
        let wf = to_wide(&folder.to_string_lossy());
        let pfolder = ILCreateFromPathW(PCWSTR(wf.as_ptr()));
        if pfolder.is_null() {
            return false;
        }
        let mut abs = Vec::new();
        for f in files {
            let w = to_wide(&f.to_string_lossy());
            let p = ILCreateFromPathW(PCWSTR(w.as_ptr()));
            if !p.is_null() {
                abs.push(p);
            }
        }
        let children: Vec<*const _> = abs.iter().map(|&p| ILFindLastID(p) as *const _).collect();
        let res = SHCreateDataObject::<_, IDataObject>(Some(pfolder), Some(&children), None);
        let mut dropped = false;
        if let Ok(data) = res {
            let src: IDropSource = DropSource.into();
            let mut effect = DROPEFFECT(0);
            let hr = DoDragDrop(&data, &src, DROPEFFECT_COPY, &mut effect);
            dropped = hr.0 == 0x0004_0100 && effect.0 != 0;
        }
        for p in abs {
            ILFree(Some(p));
        }
        ILFree(Some(pfolder));
        dropped
    }
}

// ============================================================================
// Misc
// ============================================================================

pub fn shell_open(target: &str) {
    let w = to_wide(target);
    unsafe {
        ShellExecuteW(None, None, PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

thread_local! {
    static TYPE_NAMES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// Explorer's type name for a file name ("Text Document", "File folder", ...).
pub fn type_name(name: &str, is_dir: bool) -> String {
    let key = if is_dir {
        "<dir>".to_string()
    } else {
        Path::new(name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
    };
    if let Some(v) = TYPE_NAMES.with(|m| m.borrow().get(&key).cloned()) {
        return v;
    }
    let probe = if is_dir { "folder".to_string() } else if key.is_empty() { "file".to_string() } else { format!("file.{key}") };
    let w = to_wide(&probe);
    let mut info = SHFILEINFOW::default();
    let attrs = if is_dir { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
    let ok = unsafe {
        SHGetFileInfoW(PCWSTR(w.as_ptr()), attrs, Some(&mut info), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES)
    } != 0;
    let mut name = if ok {
        let end = info.szTypeName.iter().position(|&c| c == 0).unwrap_or(info.szTypeName.len());
        String::from_utf16_lossy(&info.szTypeName[..end])
    } else {
        String::new()
    };
    // Windows gives the names in its own language; with Stratum set to English on a
    // Hebrew Windows that would mix languages in one window, so use plain English names.
    if !crate::i18n::he() && crate::i18n::system_is_hebrew() {
        name.clear();
        if key == "txt" {
            name = "Text Document".into();
        }
    }
    if name.is_empty() {
        name = if is_dir { crate::i18n::t("File folder").into() } else if key.is_empty() { crate::i18n::t("File").into() } else { crate::trf!("{} File", key.to_ascii_uppercase()) };
    }
    TYPE_NAMES.with(|m| m.borrow_mut().insert(key, name.clone()));
    name
}

/// Scans a file with Microsoft Defender. Returns (threats found, scanner output).
pub fn virus_scan(file: &Path) -> Result<(bool, String), String> {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let mut candidates = vec![PathBuf::from(&pf).join(r"Windows Defender\MpCmdRun.exe")];
    if let Ok(rd) = std::fs::read_dir(r"C:\ProgramData\Microsoft\Windows Defender\Platform") {
        let mut v: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path().join("MpCmdRun.exe")).filter(|p| p.is_file()).collect();
        v.sort();
        candidates.extend(v.into_iter().rev());
    }
    let Some(scanner) = candidates.into_iter().find(|p| p.is_file()) else {
        return Err(crate::i18n::t("Microsoft Defender (MpCmdRun.exe) was not found on this PC.").into());
    };
    let out = std::process::Command::new(scanner)
        .args(["-Scan", "-ScanType", "3", "-DisableRemediation", "-File"])
        .arg(file)
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    match out.status.code() {
        Some(0) => Ok((false, text)),
        Some(2) => Ok((true, text)),
        _ => Err(if text.is_empty() { String::from_utf8_lossy(&out.stderr).into_owned() } else { text }),
    }
}

//! Stratum SFX module. Stratum writes this executable followed by a ZIP archive to make a
//! self-extracting archive. On start it opens its own file as a ZIP, reads the `;Stratum SFX`
//! script from the archive comment and shows a small extraction window.
#![windows_subsystem = "windows"]

use std::ffi::c_void;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, GetSysColorBrush, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE,
    DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, HFONT, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_PROGRESS_CLASS, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, PBM_SETPOS,
    PBM_SETRANGE32,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::Shell::{FileOpenDialog, IFileDialog, IFileOpenDialog, ShellExecuteW, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
use windows::Win32::UI::WindowsAndMessaging::*;

const ID_DEST: u16 = 101;
const ID_BROWSE: u16 = 102;
const ID_PROGRESS: u16 = 103;
const ID_PASS: u16 = 104;
const ID_STATUS: u16 = 105;
const WM_APP_PROGRESS: u32 = WM_APP + 1;
const WM_APP_DONE: u32 = WM_APP + 2;

#[derive(Default, Clone)]
struct Config {
    title: String,
    text: String,
    path: String,
    setup: String,
    silent: bool,
    overwrite: bool,
}

fn parse_config(comment: &str) -> Config {
    let mut c = Config::default();
    let mut lines = comment.lines();
    if lines.next().map(str::trim) != Some(";Stratum SFX") {
        return c;
    }
    for line in lines {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim().to_string();
        match k.trim().to_ascii_lowercase().as_str() {
            "title" => c.title = v,
            "text" => c.text = v,
            "path" => c.path = v,
            "setup" => c.setup = v,
            "silent" => c.silent = v == "1",
            "overwrite" => c.overwrite = v == "1",
            "title.he" if HEBREW.load(Ordering::Relaxed) => c.title = v,
            "text.he" if HEBREW.load(Ordering::Relaxed) => c.text = v,
            _ => {}
        }
    }
    c
}

// ---------------------------------------------------------------------------
// Language and theme of the PC the archive is opened on
// ---------------------------------------------------------------------------

static HEBREW: AtomicBool = AtomicBool::new(false);
static DARK: AtomicBool = AtomicBool::new(false);
static mut DARK_BRUSH: isize = 0;
const DARK_BG: u32 = 0x00202020;
const DARK_FIELD: u32 = 0x00191919;
const DARK_TEXT: u32 = 0x00EBEBEB;

/// Hebrew text for the fixed strings, when Windows shows Hebrew.
fn t(s: &str) -> &str {
    if !HEBREW.load(Ordering::Relaxed) {
        return s;
    }
    match s {
        "Destination folder" => "תיקיית יעד",
        "B&rowse..." => "&עיון...",
        "Password" => "סיסמה",
        "&Extract" => "&חלץ",
        "&Install" => "&התקן",
        "Cancel" => "ביטול",
        "Please enter a destination folder." => "הזן תיקיית יעד.",
        "Press Extract to unpack the files to the destination folder. Use Browse to choose another folder." =>
            "לחץ על \"חלץ\" כדי לפרוס את הקבצים לתיקיית היעד. לחץ על \"עיון\" כדי לבחור תיקייה אחרת.",
        "This is the Stratum self-extracting module.\n\nStratum adds it in front of a ZIP archive to make an .exe that unpacks itself (Tools > Convert archive to SFX)." =>
            "זהו רכיב החילוץ העצמי של Stratum.\n\nStratum מצרף אותו לפני ארכיון ZIP כדי ליצור קובץ exe שמחלץ את עצמו (כלים > המרת ארכיון ל-SFX).",
        "Stratum SFX" => "Stratum SFX",
        "The password is incorrect." => "הסיסמה שגויה.",
        "The archive is damaged:" => "הארכיון פגום:",
        "Extracting" => "מחלץ",
        "self-extracting archive" => "ארכיון שמחלץ את עצמו",
        "file(s) already exist in the destination folder.\nReplace them?" => "קבצים כבר קיימים בתיקיית היעד.\nלהחליף אותם?",
        _ => s,
    }
}

fn init_locale() {
    let lang = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    HEBREW.store(lang & 0x3FF == 0x0D, Ordering::Relaxed);
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let val = wide("AppsUseLightTheme");
    let mut data: u32 = 1;
    let mut size = 4u32;
    let ok = unsafe {
        windows::Win32::System::Registry::RegGetValueW(
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(val.as_ptr()),
            windows::Win32::System::Registry::RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    DARK.store(ok.is_ok() && data == 0, Ordering::Relaxed);
    if HEBREW.load(Ordering::Relaxed) {
        unsafe {
            let _ = SetProcessDefaultLayout(1); // LAYOUT_RTL
        }
    }
}

fn dark_brush() -> windows::Win32::Graphics::Gdi::HBRUSH {
    unsafe {
        if DARK_BRUSH == 0 {
            DARK_BRUSH = windows::Win32::Graphics::Gdi::CreateSolidBrush(windows::Win32::Foundation::COLORREF(DARK_BG)).0 as isize;
        }
        windows::Win32::Graphics::Gdi::HBRUSH(DARK_BRUSH as *mut c_void)
    }
}

fn theme_control(h: HWND, class: &str) {
    if !DARK.load(Ordering::Relaxed) {
        return;
    }
    let name = match class {
        "EDIT" => "DarkMode_CFD",
        "BUTTON" => "DarkMode_Explorer",
        _ => return,
    };
    let w = wide(name);
    unsafe {
        let _ = windows::Win32::UI::Controls::SetWindowTheme(h, PCWSTR(w.as_ptr()), PCWSTR::null());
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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn expand_env(s: &str) -> String {
    let w = wide(s);
    let mut buf = vec![0u16; 32768];
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() {
        return s.to_string();
    }
    String::from_utf16_lossy(&buf[..n - 1])
}

fn get_text(h: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(h);
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

fn set_text(h: HWND, s: &str) {
    let w = wide(s);
    unsafe {
        let _ = SetWindowTextW(h, PCWSTR(w.as_ptr()));
    }
}

fn message(owner: Option<HWND>, text: &str, title: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let t = wide(text);
    let c = wide(title);
    unsafe { MessageBoxW(owner, PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), style) }
}

struct Job {
    exe: PathBuf,
    dest: PathBuf,
    password: Option<String>,
    cancel: Arc<AtomicBool>,
}

/// Extracts every entry of the ZIP appended to `exe` into `dest`.
fn extract_all(job: &Job, mut on_progress: impl FnMut(u32, &str)) -> Result<(), String> {
    let file = File::open(&job.exe).map_err(|e| e.to_string())?;
    let mut za = zip::ZipArchive::new(file).map_err(|e| format!("{} {e}", t("The archive is damaged:")))?;
    fs::create_dir_all(&job.dest).map_err(|e| format!("{}: {e}", job.dest.display()))?;
    let total: u64 = (0..za.len()).filter_map(|i| za.by_index_raw(i).ok().map(|f| f.size())).sum::<u64>().max(1);
    let mut done = 0u64;
    for i in 0..za.len() {
        if job.cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let mut entry = match &job.password {
            Some(p) => za.by_index_decrypt(i, p.as_bytes()),
            None => za.by_index(i),
        }
        .map_err(|e| match e {
            zip::result::ZipError::InvalidPassword => t("The password is incorrect.").to_string(),
            e => e.to_string(),
        })?;
        let Some(rel) = entry.enclosed_name() else { continue };
        let ename = rel.to_string_lossy().into_owned();
        let target = job.dest.join(rel);
        on_progress(((done * 100) / total) as u32, &ename);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let tmp = target.with_extension("sfx-part");
        let mut out = File::create(&tmp).map_err(|e| format!("{}: {e}", target.display()))?;
        let res = io::copy(&mut entry, &mut out);
        drop(out);
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(format!("{ename}: {e}"));
        }
        replace_file(&tmp, &target).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("{}: {e}", target.display())
        })?;
        done += entry.size();
    }
    on_progress(100, "");
    Ok(())
}

/// Moves `tmp` over `target`. A program or DLL that is running (Stratum itself, or
/// the Explorer extension) cannot be deleted, but it can be renamed: move it aside
/// to `<name>.old` and put the new file in its place.
fn replace_file(tmp: &Path, target: &Path) -> io::Result<()> {
    let _ = fs::remove_file(target);
    if fs::rename(tmp, target).is_ok() {
        return Ok(());
    }
    if target.exists() {
        let mut old = target.with_extension(format!("{}.old", target.extension().and_then(|e| e.to_str()).unwrap_or("")));
        let mut n = 1;
        while old.exists() && fs::remove_file(&old).is_err() {
            n += 1;
            old = target.with_extension(format!("old{n}"));
        }
        fs::rename(target, &old)?;
    }
    fs::rename(tmp, target)
}

/// Deletes `*.old` files left by an earlier update, once nothing uses them.
fn remove_old_files(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        let ext = name.rsplit('.').next().unwrap_or("");
        if ext == "old" || (ext.starts_with("old") && ext[3..].chars().all(|c| c.is_ascii_digit()) && ext.len() > 3) {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// `/S` (or `-s`, `/silent`) on the command line: extract and run setup without a window.
fn silent_switch() -> bool {
    std::env::args().skip(1).any(|a| matches!(a.to_ascii_lowercase().as_str(), "/s" | "-s" | "/silent" | "--silent"))
}

fn run_setup(dest: &Path, setup: &str) {
    if setup.trim().is_empty() {
        return;
    }
    let (prog, args) = match setup.trim().split_once(' ') {
        Some((p, a)) => (p.to_string(), a.to_string()),
        None => (setup.trim().to_string(), String::new()),
    };
    let full = dest.join(prog);
    let wf = wide(&full.to_string_lossy());
    let wa = wide(&args);
    let wd = wide(&dest.to_string_lossy());
    unsafe {
        ShellExecuteW(None, None, PCWSTR(wf.as_ptr()), PCWSTR(wa.as_ptr()), PCWSTR(wd.as_ptr()), SW_SHOWNORMAL);
    }
}

struct Ui {
    hwnd: HWND,
    dest: HWND,
    pass: HWND,
    bar: HWND,
    status: HWND,
    ok: HWND,
    browse: HWND,
    cfg: Config,
    exe: PathBuf,
    cancel: Arc<AtomicBool>,
    running: bool,
}

static mut UI: Option<Ui> = None;

#[allow(static_mut_refs)]
fn ui() -> &'static mut Ui {
    unsafe { UI.as_mut().unwrap() }
}

fn existing_files(exe: &Path, dest: &Path) -> usize {
    let Ok(f) = File::open(exe) else { return 0 };
    let Ok(mut za) = zip::ZipArchive::new(f) else { return 0 };
    (0..za.len())
        .filter_map(|i| za.by_index_raw(i).ok().and_then(|e| e.enclosed_name()))
        .filter(|p| dest.join(p).is_file())
        .count()
}

fn start_extract() {
    let u = ui();
    let dest = PathBuf::from(get_text(u.dest).trim());
    if dest.as_os_str().is_empty() {
        message(Some(u.hwnd), t("Please enter a destination folder."), &u.cfg.title, MB_ICONWARNING);
        return;
    }
    if !u.cfg.overwrite {
        let n = existing_files(&u.exe, &dest);
        if n > 0
            && message(
                Some(u.hwnd),
                &format!("{n} {}", t("file(s) already exist in the destination folder.\nReplace them?")),
                &u.cfg.title,
                MB_YESNO | MB_ICONQUESTION,
            ) != IDYES
        {
            return;
        }
    }
    let pw = get_text(u.pass);
    let job = Job {
        exe: u.exe.clone(),
        dest,
        password: if pw.is_empty() { None } else { Some(pw) },
        cancel: u.cancel.clone(),
    };
    u.running = true;
    unsafe {
        let _ = EnableWindow(u.ok, false);
        let _ = EnableWindow(u.dest, false);
        let _ = EnableWindow(u.browse, false);
    }
    let notify = u.hwnd.0 as isize;
    std::thread::spawn(move || {
        let h = HWND(notify as *mut c_void);
        let res = extract_all(&job, |pct, name| {
            let s = Box::into_raw(Box::new(name.to_string()));
            unsafe {
                let _ = PostMessageW(Some(h), WM_APP_PROGRESS, WPARAM(pct as usize), LPARAM(s as isize));
            }
        });
        let out = Box::into_raw(Box::new((res, job.dest)));
        unsafe {
            let _ = PostMessageW(Some(h), WM_APP_DONE, WPARAM(0), LPARAM(out as isize));
        }
    });
}

fn pick_folder(owner: HWND) -> Option<String> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let base: IFileDialog = windows::core::Interface::cast(&dlg).ok()?;
        base.SetOptions(base.GetOptions().ok()? | FOS_PICKFOLDERS).ok()?;
        base.Show(Some(owner)).ok()?;
        let item = base.GetResult().ok()?;
        let pw: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const c_void));
        s
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    #[allow(static_mut_refs)]
    if UI.is_some() {
        let u = ui();
        match msg {
            WM_COMMAND => {
                match (wp.0 & 0xFFFF) as u16 {
                    1 => start_extract(),
                    2 => {
                        if u.running {
                            u.cancel.store(true, Ordering::Relaxed);
                        } else {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    ID_BROWSE => {
                        if let Some(p) = pick_folder(hwnd) {
                            set_text(u.dest, &p);
                        }
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_APP_PROGRESS => {
                SendMessageW(u.bar, PBM_SETPOS, Some(WPARAM(wp.0)), None);
                let name = *Box::from_raw(lp.0 as *mut String);
                if !name.is_empty() {
                    set_text(u.status, &format!("{} {name}", t("Extracting")));
                }
                return LRESULT(0);
            }
            WM_APP_DONE => {
                let (res, dest) = *Box::from_raw(lp.0 as *mut (Result<(), String>, PathBuf));
                u.running = false;
                match res {
                    Ok(()) => {
                        run_setup(&dest, &u.cfg.setup);
                        let _ = DestroyWindow(hwnd);
                    }
                    Err(e) if e == "Cancelled" => {
                        let _ = DestroyWindow(hwnd);
                    }
                    Err(e) => {
                        message(Some(hwnd), &e, &u.cfg.title, MB_ICONERROR);
                        u.cancel.store(false, Ordering::Relaxed);
                        set_text(u.status, "");
                        SendMessageW(u.bar, PBM_SETPOS, Some(WPARAM(0)), None);
                        let _ = EnableWindow(u.ok, true);
                        let _ = EnableWindow(u.dest, true);
                        let _ = EnableWindow(u.browse, true);
                    }
                }
                return LRESULT(0);
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN if DARK.load(Ordering::Relaxed) => {
                let hdc = windows::Win32::Graphics::Gdi::HDC(wp.0 as *mut c_void);
                windows::Win32::Graphics::Gdi::SetTextColor(hdc, windows::Win32::Foundation::COLORREF(DARK_TEXT));
                let edit = msg == WM_CTLCOLOREDIT;
                windows::Win32::Graphics::Gdi::SetBkColor(hdc, windows::Win32::Foundation::COLORREF(if edit { DARK_FIELD } else { DARK_BG }));
                if edit {
                    static mut FIELD: isize = 0;
                    if FIELD == 0 {
                        FIELD = windows::Win32::Graphics::Gdi::CreateSolidBrush(windows::Win32::Foundation::COLORREF(DARK_FIELD)).0 as isize;
                    }
                    return LRESULT(FIELD);
                }
                return LRESULT(dark_brush().0 as isize);
            }
            WM_CLOSE => {
                if u.running {
                    u.cancel.store(true, Ordering::Relaxed);
                } else {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn main() {
    init_locale();
    let exe = std::env::current_exe().unwrap_or_default();
    let archive = File::open(&exe).ok().and_then(|f| zip::ZipArchive::new(f).ok());
    let Some(mut za) = archive else {
        message(
            None,
            t("This is the Stratum self-extracting module.\n\nStratum adds it in front of a ZIP archive to make an .exe that unpacks itself (Tools > Convert archive to SFX)."),
            "Stratum SFX",
            MB_ICONINFORMATION,
        );
        return;
    };
    let mut cfg = parse_config(&String::from_utf8_lossy(za.comment()));
    let encrypted = (0..za.len()).any(|i| za.by_index_raw(i).map(|e| e.encrypted()).unwrap_or(false));
    drop(za);
    let exe_dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let default_dest = if cfg.path.is_empty() {
        exe_dir.clone()
    } else {
        let p = PathBuf::from(expand_env(&cfg.path));
        if p.is_absolute() { p } else { exe_dir.join(p) }
    };
    let name = exe.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if cfg.title.is_empty() {
        cfg.title = format!("{name} - Stratum {}", t("self-extracting archive"));
    }

    remove_old_files(&default_dest);
    if (cfg.silent || silent_switch()) && !encrypted {
        let job = Job { exe: exe.clone(), dest: default_dest.clone(), password: None, cancel: Arc::new(AtomicBool::new(false)) };
        match extract_all(&job, |_, _| {}) {
            Ok(()) => run_setup(&default_dest, &cfg.setup),
            Err(e) => {
                message(None, &e, &cfg.title, MB_ICONERROR);
            }
        }
        return;
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }
    let dpi = unsafe { GetDpiForSystem() }.max(96) as i32;
    let s = |v: i32| (v * dpi + 48) / 96;
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };
    let cls = wide("StratumSfxWnd");
    let icon = unsafe { LoadImageW(Some(hinst), PCWSTR(1 as *const u16), IMAGE_ICON, s(32), s(32), LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hIcon: icon,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        hbrBackground: if DARK.load(Ordering::Relaxed) { dark_brush() } else { unsafe { GetSysColorBrush(COLOR_BTNFACE) } },
        lpszClassName: PCWSTR(cls.as_ptr()),
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
    let face = wide("Segoe UI");
    let font = unsafe {
        CreateFontW(-((9 * dpi + 36) / 72), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32, PCWSTR(face.as_ptr()))
    };
    let h_extra = if encrypted { 34 } else { 0 };
    let (w, h) = (s(500), s(250 + h_extra));
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let title = wide(&cfg.title);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            (sw - w) / 2,
            (sh - h) / 2,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap()
    };
    unsafe {
        let on = windows::core::BOOL(DARK.load(Ordering::Relaxed) as i32);
        let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(20),
            &on as *const _ as *const c_void,
            4,
        );
    }
    let mk = |class: &str, text: &str, style: u32, ex: u32, x: i32, y: i32, cw: i32, ch: i32, id: u16| -> HWND {
        let c = wide(class);
        let tw = wide(t(text));
        unsafe {
            let hw = CreateWindowExW(
                WINDOW_EX_STYLE(ex),
                PCWSTR(c.as_ptr()),
                PCWSTR(tw.as_ptr()),
                WINDOW_STYLE(style) | WS_CHILD | WS_VISIBLE,
                s(x), s(y), s(cw), s(ch),
                Some(hwnd),
                Some(HMENU(id as usize as *mut c_void)),
                Some(hinst),
                None,
            )
            .unwrap_or_default();
            SendMessageW(hw, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            theme_control(hw, class);
            hw
        }
    };
    let ico = mk("STATIC", "", 0x0003 /* SS_ICON */, 0, 16, 16, 32, 32, 200);
    unsafe {
        SendMessageW(ico, STM_SETICON, Some(WPARAM(icon.0 as usize)), None);
    }
    let text = if cfg.text.is_empty() {
        "Press Extract to unpack the files to the destination folder. Use Browse to choose another folder.".to_string()
    } else {
        cfg.text.clone()
    };
    let body = mk("STATIC", "", 0, 0, 62, 16, 410, 48, 201);
    set_text(body, &wrap_lines(t(&text), font, s(410) - 4));
    mk("STATIC", "Destination folder", 0, 0, 16, 74, 300, 18, 202);
    let dest = mk("EDIT", &default_dest.to_string_lossy(), (WS_BORDER | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE.0, 16, 94, 364, 24, ID_DEST);
    let browse = mk("BUTTON", "B&rowse...", WS_TABSTOP.0 | BS_PUSHBUTTON as u32, 0, 388, 93, 88, 26, ID_BROWSE);
    let mut y = 128;
    let pass = if encrypted {
        mk("STATIC", "Password", 0, 0, 16, y + 4, 70, 18, 203);
        let p = mk("EDIT", "", (WS_BORDER | WS_TABSTOP).0 | ES_PASSWORD as u32 | ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE.0, 90, y, 290, 24, ID_PASS);
        y += 34;
        p
    } else {
        HWND::default()
    };
    let status = mk("STATIC", "", 0x0000_C000, 0, 16, y, 460, 18, ID_STATUS);
    let pcls = "msctls_progress32".to_string();
    let bar = mk(&pcls, "", 0, 0, 16, y + 22, 460, 18, ID_PROGRESS);
    unsafe {
        SendMessageW(bar, PBM_SETRANGE32, Some(WPARAM(0)), Some(LPARAM(100)));
        if DARK.load(Ordering::Relaxed) {
            // The themed progress bar has no dark version: draw it classic, in dark colours.
            let empty = wide("");
            let _ = windows::Win32::UI::Controls::SetWindowTheme(bar, PCWSTR(empty.as_ptr()), PCWSTR(empty.as_ptr()));
            SendMessageW(bar, 0x2001 /* PBM_SETBKCOLOR */, None, Some(LPARAM(DARK_FIELD as isize)));
            SendMessageW(bar, 0x0409 /* PBM_SETBARCOLOR */, None, Some(LPARAM(0x00D47800)));
        }
    }
    let ok_label = if cfg.setup.is_empty() { "&Extract" } else { "&Install" };
    let ok = mk("BUTTON", ok_label, WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32, 0, 296, y + 54, 88, 28, 1);
    mk("BUTTON", "Cancel", WS_TABSTOP.0 | BS_PUSHBUTTON as u32, 0, 388, y + 54, 88, 28, 2);

    unsafe {
        UI = Some(Ui { hwnd, dest, pass, bar, status, ok, browse, cfg, exe, cancel: Arc::new(AtomicBool::new(false)), running: false });
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(ok));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    let _: Option<HFONT> = None;
}

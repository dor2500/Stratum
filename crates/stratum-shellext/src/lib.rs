//! Windows 11 File Explorer context menu (`IExplorerCommand`) for Stratum.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::{implement, BOOL, GUID, HRESULT, Interface, PCWSTR, PWSTR, Ref, Result};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOTIMPL, E_POINTER, HMODULE, S_FALSE,
    S_OK,
};
use windows::Win32::System::Com::{
    CoTaskMemAlloc, IBindCtx, IClassFactory, IClassFactory_Impl,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::UI::Shell::{
    IEnumExplorerCommand, IEnumExplorerCommand_Impl, IExplorerCommand, IExplorerCommand_Impl,
    IShellItemArray, ECF_DEFAULT, ECF_HASSUBCOMMANDS, ECS_ENABLED, ECS_HIDDEN, SIGDN_FILESYSPATH,
};

// 7B3C1E52-4A8F-4D61-9C2E-5F0A8D3B6E14
const CLSID_STRATUM_MENU: GUID = GUID::from_u128(0x7B3C1E52_4A8F_4D61_9C2E_5F0A8D3B6E14);

const ARCHIVE_EXTS: &[&str] = &[
    ".zip", ".7z", ".rar", ".tar", ".gz", ".tgz", ".bz2", ".tbz", ".tbz2", ".xz", ".txz", ".001",
    ".jar", ".cbz", ".cbr",
];

static MODULE_HANDLE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static LOCK_COUNT: AtomicU32 = AtomicU32::new(0);

#[no_mangle]
pub extern "system" fn DllMain(
    hinst: HMODULE,
    reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        MODULE_HANDLE.store(hinst.0 as isize, Ordering::SeqCst);
    }
    BOOL(1)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if LOCK_COUNT.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[no_mangle]
pub extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    let res = std::panic::catch_unwind(|| unsafe {
        *ppv = std::ptr::null_mut();
        if *rclsid != CLSID_STRATUM_MENU {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = StratumFactory.into();
        factory.query(riid, ppv)
    });
    res.unwrap_or(CLASS_E_CLASSNOTAVAILABLE)
}

fn co_dup_str(s: &str) -> Result<PWSTR> {
    let wide: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
    let bytes = wide.len() * 2;
    unsafe {
        let ptr = CoTaskMemAlloc(bytes) as *mut u16;
        if ptr.is_null() {
            return Err(windows::core::Error::from(E_POINTER));
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        Ok(PWSTR(ptr))
    }
}

fn app_exe_path() -> PathBuf {
    let raw = MODULE_HANDLE.load(Ordering::SeqCst);
    let hmod = HMODULE(raw as *mut c_void);
    let mut buf = vec![0u16; 1024];
    let len = unsafe { GetModuleFileNameW(Some(hmod), &mut buf) } as usize;
    let dll_path = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
    dll_path
        .parent()
        .map(|p| p.join("Stratum.exe"))
        .unwrap_or_else(|| PathBuf::from("Stratum.exe"))
}

fn paths_of(items: Ref<IShellItemArray>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(arr) = items.as_ref() else {
        return out;
    };
    let count = unsafe { arr.GetCount().unwrap_or(0) };
    for i in 0..count {
        if let Ok(item) = unsafe { arr.GetItemAt(i) } {
            if let Ok(pw) = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) } {
                if let Ok(s) = unsafe { pw.to_string() } {
                    out.push(PathBuf::from(s));
                }
                unsafe {
                    windows::Win32::System::Com::CoTaskMemFree(Some(pw.0 as *const c_void));
                }
            }
        }
    }
    out
}

fn is_archive(p: &std::path::Path) -> bool {
    if p.is_dir() {
        return false;
    }
    let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    ARCHIVE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn launch_stratum(arg: &str, paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let exe = app_exe_path();
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg(arg);
    let mut total_len = exe.as_os_str().len() + arg.len() + 4;
    for p in paths {
        let len = p.as_os_str().len() + 3;
        if total_len + len > 32000 {
            break;
        }
        cmd.arg(p);
        total_len += len;
    }
    let _ = cmd.spawn();
    Ok(())
}

#[implement(IClassFactory)]
struct StratumFactory;

impl IClassFactory_Impl for StratumFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<windows::core::IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        if !punkouter.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let cmd: IExplorerCommand = StratumRootCommand.into();
        unsafe { cmd.query(riid, ppvobject).ok() }
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            LOCK_COUNT.fetch_add(1, Ordering::SeqCst);
        } else {
            LOCK_COUNT.fetch_sub(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

#[implement(IExplorerCommand)]
struct StratumRootCommand;

impl IExplorerCommand_Impl for StratumRootCommand_Impl {
    fn GetTitle(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        co_dup_str("Stratum")
    }

    fn GetIcon(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        let icon = format!("{},0", app_exe_path().display());
        co_dup_str(&icon)
    }

    fn GetToolTip(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(CLSID_STRATUM_MENU)
    }

    fn GetState(&self, items: Ref<IShellItemArray>, _: BOOL) -> Result<u32> {
        let has_items = !paths_of(items).is_empty();
        Ok(if has_items { ECS_ENABLED.0 as u32 } else { ECS_HIDDEN.0 as u32 })
    }

    fn Invoke(&self, _: Ref<IShellItemArray>, _: Ref<IBindCtx>) -> Result<()> {
        Ok(())
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_HASSUBCOMMANDS.0 as u32)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Ok(SubEnum {
            pos: AtomicU32::new(0),
        }
        .into())
    }
}

#[implement(IExplorerCommand)]
struct SubCommand {
    title: &'static str,
    arg: &'static str,
    archives_only: bool,
    single_item: bool,
}

impl SubCommand {
    fn new(title: &'static str, arg: &'static str, archives_only: bool, single_item: bool) -> Self {
        Self {
            title,
            arg,
            archives_only,
            single_item,
        }
    }
}

impl IExplorerCommand_Impl for SubCommand_Impl {
    fn GetTitle(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        co_dup_str(self.title)
    }

    fn GetIcon(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetToolTip(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(GUID::zeroed())
    }

    fn GetState(&self, items: Ref<IShellItemArray>, _: BOOL) -> Result<u32> {
        let paths = paths_of(items);
        if paths.is_empty() {
            return Ok(ECS_HIDDEN.0 as u32);
        }
        if self.single_item && paths.len() != 1 {
            return Ok(ECS_HIDDEN.0 as u32);
        }
        if self.archives_only && !paths.iter().all(|p| is_archive(p)) {
            return Ok(ECS_HIDDEN.0 as u32);
        }
        Ok(ECS_ENABLED.0 as u32)
    }

    fn Invoke(&self, items: Ref<IShellItemArray>, _: Ref<IBindCtx>) -> Result<()> {
        let paths = paths_of(items);
        launch_stratum(self.arg, &paths)
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

const SUB_SPECS: &[(&str, &str, bool, bool)] = &[
    ("Open with Stratum", "--open", true, true),
    ("Extract files...", "--extract", true, false),
    ("Extract here", "--extract-here", true, false),
    ("Extract to a new folder", "--extract-to", true, false),
    ("Add to archive\u{2026}", "--add", false, false),
];

#[implement(IEnumExplorerCommand)]
struct SubEnum {
    pos: AtomicU32,
}

impl IEnumExplorerCommand_Impl for SubEnum_Impl {
    fn Next(
        &self,
        celt: u32,
        puicommand: *mut Option<IExplorerCommand>,
        pceltfetched: *mut u32,
    ) -> HRESULT {
        if puicommand.is_null() {
            return E_POINTER;
        }
        let mut fetched = 0u32;
        while fetched < celt {
            let idx = self.pos.load(Ordering::SeqCst) as usize;
            if idx >= SUB_SPECS.len() {
                break;
            }
            self.pos.store((idx + 1) as u32, Ordering::SeqCst);
            let (title, arg, archives_only, single_item) = SUB_SPECS[idx];
            let cmd: IExplorerCommand = SubCommand::new(title, arg, archives_only, single_item).into();
            unsafe {
                std::ptr::write(puicommand.add(fetched as usize), Some(cmd));
            }
            fetched += 1;
        }
        if !pceltfetched.is_null() {
            unsafe { *pceltfetched = fetched };
        }
        if fetched == celt { S_OK } else { S_FALSE }
    }

    fn Skip(&self, celt: u32) -> Result<()> {
        let cur = self.pos.load(Ordering::SeqCst);
        let next = (cur + celt).min(SUB_SPECS.len() as u32);
        self.pos.store(next, Ordering::SeqCst);
        if cur + celt <= SUB_SPECS.len() as u32 {
            Ok(())
        } else {
            Err(S_FALSE.into())
        }
    }

    fn Reset(&self) -> Result<()> {
        self.pos.store(0, Ordering::SeqCst);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumExplorerCommand> {
        Ok(SubEnum {
            pos: AtomicU32::new(self.pos.load(Ordering::SeqCst)),
        }
        .into())
    }
}

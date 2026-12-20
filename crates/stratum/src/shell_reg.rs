//! Classic HKCU Explorer right-click context menu registration (no elevation needed).

use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn is_registered() -> bool {
    let sub = to_wide(r"Software\Classes\*\shell\Stratum");
    let mut hkey = HKEY::default();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), Some(0), KEY_READ, &mut hkey).is_ok() {
            let _ = RegCloseKey(hkey);
            true
        } else {
            false
        }
    }
}

fn set_str(hkey: HKEY, name: Option<&str>, value: &str) {
    let wval = to_wide(value);
    let bytes = unsafe {
        std::slice::from_raw_parts(wval.as_ptr() as *const u8, wval.len() * 2)
    };
    let wname = name.map(to_wide);
    let pname = wname
        .as_ref()
        .map(|v| PCWSTR(v.as_ptr()))
        .unwrap_or(PCWSTR::null());
    unsafe {
        let _ = RegSetValueExW(hkey, pname, Some(0), REG_SZ, Some(bytes));
    }
}

fn add_verb(root_sub: &str, exe: &str, id: &str, label: &str, arg: &str) {
    let label = crate::i18n::t(label);
    let key_path = to_wide(&format!(r"{root_sub}\shell\{id}"));
    let mut hkey = HKEY::default();
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_path.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .is_ok()
        {
            set_str(hkey, Some("MUIVerb"), label);
            let _ = RegCloseKey(hkey);
        }
    }
    let cmd_path = to_wide(&format!(r"{root_sub}\shell\{id}\command"));
    let mut ckey = HKEY::default();
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(cmd_path.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut ckey,
            None,
        )
        .is_ok()
        {
            set_str(ckey, None, &format!("\"{exe}\" {arg} \"%1\""));
            let _ = RegCloseKey(ckey);
        }
    }
}

pub fn register() {
    let Ok(exe_path) = std::env::current_exe() else {
        return;
    };
    let exe = exe_path.to_string_lossy().into_owned();
    for root in [
        r"Software\Classes\*\shell\Stratum",
        r"Software\Classes\Directory\shell\Stratum",
    ] {
        let wroot = to_wide(root);
        let mut hkey = HKEY::default();
        unsafe {
            if RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(wroot.as_ptr()),
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut hkey,
                None,
            )
            .is_ok()
            {
                set_str(hkey, Some("MUIVerb"), "Stratum");
                set_str(hkey, Some("SubCommands"), "");
                set_str(hkey, Some("Icon"), &format!("{exe},0"));
                let _ = RegCloseKey(hkey);
            }
        }
        if root.contains('*') {
            add_verb(root, &exe, "01_open", "Open with Stratum", "--open");
            add_verb(root, &exe, "02_extract", "Extract files...", "--extract");
            add_verb(root, &exe, "03_here", "Extract here", "--extract-here");
            add_verb(root, &exe, "04_to", "Extract to folder", "--extract-to");
        }
        add_verb(root, &exe, "05_add", "Add to archive...", "--add");
    }
}

pub fn unregister() {
    for root in [
        r"Software\Classes\*\shell\Stratum",
        r"Software\Classes\Directory\shell\Stratum",
    ] {
        let wroot = to_wide(root);
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wroot.as_ptr()));
        }
    }
}

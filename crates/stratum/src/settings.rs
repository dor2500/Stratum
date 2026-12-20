//! Simple INI settings persisted in %APPDATA%\Stratum\settings.ini.
//! Window position and size are stored in 96-DPI units.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppSettings {
    pub show_tree: bool,
    pub grid_lines: bool,
    /// 0 = details, 1 = list
    pub list_mode: u8,
    pub last_folder: String,
    pub last_extract_dest: String,
    /// Default extraction folder; empty = next to the archive.
    pub extract_path: String,
    pub default_format: usize,
    pub default_level: usize,
    pub recent: Vec<String>,
    pub favorites: Vec<String>,
    pub history: Vec<String>,
    pub win_x: i32,
    pub win_y: i32,
    pub win_w: i32,
    pub win_h: i32,
    pub maximized: bool,
    /// 0 = follow Windows, 1 = light, 2 = dark (see `theme`).
    pub theme: usize,
    /// 0 = Windows display language, 1 = English, 2 = Hebrew (see `i18n`).
    pub language: usize,
    /// Look for a newer release on GitHub at most once a day.
    pub auto_update: bool,
    /// Unix time of the last automatic update check.
    pub update_checked: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        let docs = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into());
        Self {
            show_tree: false,
            grid_lines: false,
            list_mode: 0,
            last_folder: docs.clone(),
            last_extract_dest: docs,
            extract_path: String::new(),
            default_format: 0,
            default_level: 3,
            recent: Vec::new(),
            favorites: Vec::new(),
            history: Vec::new(),
            win_x: 120,
            win_y: 80,
            win_w: 900,
            win_h: 600,
            maximized: false,
            theme: 0,
            language: 0,
            auto_update: true,
            update_checked: 0,
        }
    }
}

fn config_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("Stratum").join("settings.ini"))
}

fn flag(v: &str) -> bool {
    v == "1" || v.eq_ignore_ascii_case("true")
}

impl AppSettings {
    pub fn load() -> Self {
        let mut s = Self::default();
        let Some(text) = config_path().and_then(|p| fs::read_to_string(p).ok()) else {
            return s;
        };
        let mut map = HashMap::new();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        let get = |k: &str| map.get(k).map(String::as_str);
        if let Some(v) = get("version") {
            // Files written before version 2 stored physical window pixels.
            let _ = v;
        } else {
            map.remove("win_w");
            map.remove("win_h");
        }
        let get = |k: &str| map.get(k).map(String::as_str);
        if let Some(v) = get("show_tree") {
            s.show_tree = flag(v);
        }
        if let Some(v) = get("grid_lines") {
            s.grid_lines = flag(v);
        }
        if let Some(v) = get("list_mode").and_then(|v| v.parse().ok()) {
            s.list_mode = v;
        }
        if let Some(v) = get("maximized") {
            s.maximized = flag(v);
        }
        for (key, slot) in [
            ("last_folder", &mut s.last_folder),
            ("last_extract_dest", &mut s.last_extract_dest),
        ] {
            if let Some(v) = get(key).filter(|v| !v.is_empty()) {
                *slot = v.to_string();
            }
        }
        if let Some(v) = get("extract_path") {
            s.extract_path = v.to_string();
        }
        if let Some(v) = get("default_format").and_then(|v| v.parse().ok()) {
            s.default_format = v;
        }
        if let Some(v) = get("default_level").and_then(|v| v.parse().ok()) {
            s.default_level = v;
        }
        if let Some(v) = get("theme").and_then(|v| v.parse::<usize>().ok()) {
            s.theme = v.min(2);
        }
        if let Some(v) = get("language").and_then(|v| v.parse::<usize>().ok()) {
            s.language = v.min(2);
        }
        if let Some(v) = get("auto_update") {
            s.auto_update = flag(v);
        }
        if let Some(v) = get("update_checked").and_then(|v| v.parse().ok()) {
            s.update_checked = v;
        }
        if let Some(v) = get("win_x").and_then(|x| x.parse().ok()) {
            s.win_x = v;
        }
        if let Some(v) = get("win_y").and_then(|x| x.parse().ok()) {
            s.win_y = v;
        }
        if let Some(v) = get("win_w").and_then(|x| x.parse::<i32>().ok()) {
            s.win_w = v.max(540);
        }
        if let Some(v) = get("win_h").and_then(|x| x.parse::<i32>().ok()) {
            s.win_h = v.max(380);
        }
        for (prefix, list, max) in [
            ("recent_", &mut s.recent, 8),
            ("favorite_", &mut s.favorites, 64),
            ("history_", &mut s.history, 16),
        ] {
            for i in 0..max {
                if let Some(v) = map.get(&format!("{prefix}{i}")).filter(|v| !v.is_empty()) {
                    list.push(v.clone());
                }
            }
        }
        s
    }

    pub fn push_recent(&mut self, path: &str) {
        self.recent.retain(|p| !p.eq_ignore_ascii_case(path));
        self.recent.insert(0, path.to_string());
        self.recent.truncate(8);
    }

    pub fn push_history(&mut self, path: &str) {
        self.history.retain(|p| !p.eq_ignore_ascii_case(path));
        self.history.insert(0, path.to_string());
        self.history.truncate(16);
    }

    pub fn save(&self) {
        let Some(p) = config_path() else {
            return;
        };
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let b = |v: bool| if v { 1 } else { 0 };
        let mut out = String::from("version=2\n");
        out.push_str(&format!("show_tree={}\n", b(self.show_tree)));
        out.push_str(&format!("grid_lines={}\n", b(self.grid_lines)));
        out.push_str(&format!("list_mode={}\n", self.list_mode));
        out.push_str(&format!("maximized={}\n", b(self.maximized)));
        out.push_str(&format!("last_folder={}\n", self.last_folder));
        out.push_str(&format!("last_extract_dest={}\n", self.last_extract_dest));
        out.push_str(&format!("extract_path={}\n", self.extract_path));
        out.push_str(&format!("default_format={}\n", self.default_format));
        out.push_str(&format!("default_level={}\n", self.default_level));
        out.push_str(&format!("theme={}\n", self.theme));
        out.push_str(&format!("language={}\n", self.language));
        out.push_str(&format!("auto_update={}\n", b(self.auto_update)));
        out.push_str(&format!("update_checked={}\n", self.update_checked));
        out.push_str(&format!("win_x={}\n", self.win_x));
        out.push_str(&format!("win_y={}\n", self.win_y));
        out.push_str(&format!("win_w={}\n", self.win_w));
        out.push_str(&format!("win_h={}\n", self.win_h));
        for (prefix, list) in [("recent_", &self.recent), ("favorite_", &self.favorites), ("history_", &self.history)] {
            for (i, r) in list.iter().enumerate() {
                out.push_str(&format!("{prefix}{i}={r}\n"));
            }
        }
        let _ = fs::write(p, out);
    }
}

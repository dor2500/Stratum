//! Simple INI settings persisted in %APPDATA%\Stratum\settings.ini.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppSettings {
    pub show_tree: bool,
    pub last_folder: String,
    pub last_extract_dest: String,
    pub recent: Vec<String>,
    pub win_x: i32,
    pub win_y: i32,
    pub win_w: i32,
    pub win_h: i32,
}

impl Default for AppSettings {
    fn default() -> Self {
        let docs = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into());
        Self {
            show_tree: true,
            last_folder: docs.clone(),
            last_extract_dest: docs,
            recent: Vec::new(),
            win_x: 120,
            win_y: 80,
            win_w: 1020,
            win_h: 660,
        }
    }
}

fn config_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("Stratum").join("settings.ini"))
}

impl AppSettings {
    pub fn load() -> Self {
        let mut s = Self::default();
        let Some(p) = config_path() else {
            return s;
        };
        let Ok(text) = fs::read_to_string(&p) else {
            return s;
        };
        let mut map = HashMap::new();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        if let Some(v) = map.get("show_tree") {
            s.show_tree = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = map.get("last_folder") {
            if !v.is_empty() {
                s.last_folder = v.clone();
            }
        }
        if let Some(v) = map.get("last_extract_dest") {
            if !v.is_empty() {
                s.last_extract_dest = v.clone();
            }
        }
        if let Some(v) = map.get("win_x").and_then(|x| x.parse().ok()) {
            s.win_x = v;
        }
        if let Some(v) = map.get("win_y").and_then(|x| x.parse().ok()) {
            s.win_y = v;
        }
        if let Some(v) = map.get("win_w").and_then(|x| x.parse::<i32>().ok()) {
            s.win_w = v.max(540);
        }
        if let Some(v) = map.get("win_h").and_then(|x| x.parse::<i32>().ok()) {
            s.win_h = v.max(380);
        }
        for i in 0..8 {
            if let Some(v) = map.get(&format!("recent_{i}")) {
                if !v.is_empty() {
                    s.recent.push(v.clone());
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

    pub fn save(&self) {
        let Some(p) = config_path() else {
            return;
        };
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut out = String::new();
        out.push_str(&format!("show_tree={}\n", if self.show_tree { 1 } else { 0 }));
        out.push_str(&format!("last_folder={}\n", self.last_folder));
        out.push_str(&format!("last_extract_dest={}\n", self.last_extract_dest));
        out.push_str(&format!("win_x={}\n", self.win_x));
        out.push_str(&format!("win_y={}\n", self.win_y));
        out.push_str(&format!("win_w={}\n", self.win_w));
        out.push_str(&format!("win_h={}\n", self.win_h));
        for (i, r) in self.recent.iter().enumerate() {
            out.push_str(&format!("recent_{i}={r}\n"));
        }
        let _ = fs::write(p, out);
    }
}

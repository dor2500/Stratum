# Stratum

A fast, native Windows archive manager written in **Rust** with a classic **WinRAR-style** Win32 interface.

## What it does

| | |
|---|---|
| **Create** | ZIP, 7Z, TAR, TAR.GZ, TAR.XZ |
| **Open and extract** | ZIP, 7Z, TAR, TAR.GZ / TGZ, TAR.BZ2 / TBZ2, TAR.XZ / TXZ, GZ / BZ2 / XZ, RAR / RAR5 |
| **Encryption** | AES-256 passwords for ZIP and 7Z; 7Z can also encrypt file names |
| **Split archives** | Create `name.zip.001`, `.002`, … at any size; open split and multi-part archives |
| **Edit** | Add, delete, rename, and edit comments (ZIP) inside existing archives |
| **Integrity** | Test archives for damage / CRC errors |
| **Drag and drop** | Drop an archive to open it, or drop files to compress / add them |
| **Explorer** | Right-click menu (classic HKCU or Windows 11 `IExplorerCommand` shell extension) |
| **Look** | Classic WinRAR layout: menu bar, large colourful toolbar, address + filter bar, optional folder tree, detailed file list with `..`, status bar |

RAR archives are extract-only. The RAR format is proprietary and its licence does not allow
third-party tools to create RAR files.

## Build

Requirements: Windows 10/11 (x64), [Rust](https://rustup.rs/) (`stable-msvc`), and Visual Studio 2022 Build Tools (Desktop development with C++ + Windows SDK).

```powershell
.\build.ps1 -Test
```

This runs the workspace tests and writes `Stratum.exe` and `Stratum.ShellExt.dll` to `artifacts\Stratum`.

## Command line

```
Stratum.exe archive.zip                    open
Stratum.exe --extract a.zip                open extraction dialog
Stratum.exe --extract-here a.zip [b.7z …]  extract next to each archive
Stratum.exe --extract-to a.zip [b.7z …]    extract each into a folder named after it
Stratum.exe --add file-or-folder […]       open the Create archive dialog for these items
```

## Layout

```
crates/stratum-core      pure-Rust archive engine (+ unrar for RAR extraction)
crates/stratum           native Win32 UI (ListView, TreeView, Toolbar, StatusBar, dialogs)
crates/stratum-shellext  Windows 11 Explorer context menu (IExplorerCommand cdylib)
assets/icons             original SVG toolbar & app icons (rasterized at runtime via resvg)
packaging/               sparse package manifest and context menu registration scripts
tools/                   icon generation script (Stratum.ico)
```

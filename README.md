<p align="center"><img src="docs/icon.png" width="96" alt=""></p>

<h1 align="center">Stratum</h1>

<p align="center">A fast, native archive manager for Windows, written in <b>Rust</b>, with the classic WinRAR-style interface.</p>

<p align="center"><a href="https://github.com/dor2500/Stratum/releases/latest"><b>Download the latest release</b></a> · <a href="https://dor2500.github.io/Stratum/">Website</a> · English and עברית · light and dark</p>

![Stratum showing the contents of a ZIP archive](docs/screenshot-archive.png)

| ![Stratum in Hebrew, dark mode](docs/screenshot-he-dark.png) | ![Stratum in English, dark mode](docs/screenshot-en-dark.png) |
|---|---|
| Hebrew, right to left, dark | English, dark |

## Download

The quickest way: paste this into PowerShell (no admin rights needed).

```powershell
irm https://dor2500.github.io/Stratum/install.ps1 | iex
```

It downloads the installer of the latest release, checks its SHA-256 against the one GitHub reports, and installs it silently ([install.ps1](docs/install.ps1)). Running it again updates Stratum.

Or get these from the [Releases](https://github.com/dor2500/Stratum/releases/latest) page:

| File | What it is |
|---|---|
| `Stratum-<version>-setup.exe` | Installer. Installs for your user account only (no admin rights), into `%LOCALAPPDATA%\Programs\Stratum`. Adds a Start menu entry, the Explorer right-click menu, and an entry in *Apps > Installed apps* to uninstall it. |
| `Stratum-<version>-portable.zip` | The same program with nothing installed. Unzip it anywhere and run `Stratum.exe`. |

Windows 10 or 11, 64-bit.

## Features

| | |
|---|---|
| **Create** | ZIP, 7Z, TAR, TAR.GZ, TAR.XZ, and self-extracting `.exe` (SFX) archives |
| **Open and extract** | ZIP, 7Z, RAR / RAR5, TAR, TAR.GZ / TGZ, TAR.BZ2 / TBZ2, TAR.XZ / TXZ, GZ, BZ2, XZ, JAR, split `.001` archives |
| **Encryption** | AES-256 passwords for ZIP and 7Z; 7Z can also encrypt file names |
| **Split archives** | Split into volumes of any size (presets for CD, DVD, FAT32); open split and multi-part archives |
| **Edit** | Add, delete and rename files inside ZIP, 7Z and TAR archives; edit ZIP comments |
| **Tools** | Test, Repair (rebuilds damaged ZIPs, even without a central directory), Convert between formats, Convert to SFX, Find files (names and text, inside archives too), Scan for viruses with Microsoft Defender, HTML report, Benchmark, Wizard |
| **File manager** | Browse folders and drives, optional folder tree, address bar with history, Favorites, copy and paste files, drag files in and out, Recycle Bin delete, rename |
| **Explorer** | Right-click *Open with Stratum*, *Extract files…*, *Extract Here*, *Extract to "name\"*, *Add to archive…*; file associations you can turn on per type |
| **Look** | Menu bar, large toolbar, address bar, folder tree, sortable file list with `..`, status bar; sharp at any DPI |
| **Languages** | English and Hebrew. Hebrew mirrors the whole interface right to left. Stratum follows the Windows display language; change it in *Options > Language* |
| **Updates** | *Help > Check for updates*, or automatically once a day (*Options > Settings*). An installed copy downloads the new installer and runs it; a portable copy opens the download page |
| **Dark mode** | Light, dark, or following Windows (*Options > Theme*): menus, toolbar, lists, dialogs, title bars and the SFX window all switch |

RAR archives can be opened and extracted but not created: the RAR format is proprietary and its licence does not allow other tools to create RAR files.

## Screenshots

| | |
|---|---|
| ![Archive name and parameters](docs/screenshot-add.png) | ![Extraction path and options](docs/screenshot-extract.png) |
| **Add**: format, compression, volumes, password, SFX and test options | **Extract To**: destination and overwrite mode |
| ![Browsing a folder](docs/screenshot-folder.png) | ![Self-extracting archive](docs/screenshot-sfx.png) |
| Browsing folders on disk | A self-extracting archive made with Stratum |
| ![Add dialog in Hebrew](docs/screenshot-he-add.png) | ![Settings in Hebrew](docs/screenshot-he-settings.png) |
| The Add dialog in Hebrew | Settings, with Theme and Language |
| ![Self-extracting archive in Hebrew](docs/screenshot-he-sfx.png) | |
| A self-extracting archive opened on a Hebrew, dark Windows | |

## Keyboard

The same shortcuts as WinRAR:

| Keys | Command | Keys | Command |
|---|---|---|---|
| Alt+A | Add files to archive | Alt+Z | Wizard |
| Alt+E | Extract to the specified folder | Alt+D | Scan for viruses |
| Alt+W | Extract without confirmation | Alt+Q | Convert archives |
| Alt+T | Test | Alt+R | Repair |
| Alt+V | View file | Alt+X | Convert to SFX |
| Del | Delete | Alt+I | Show information |
| F2 | Rename | Alt+G | Generate report |
| Alt+M | Archive comment | Alt+B | Benchmark |
| F3 | Find files | Ctrl+T | Folder tree |
| Ctrl+O / Ctrl+D | Open archive / Change drive | Ctrl+F | Add to favorites |
| Ctrl+C / Ctrl+V | Copy / paste files | Ctrl+S | Settings |
| Ctrl+A, Gray +, Gray −, Gray * | Select all, select / deselect group, invert | Backspace | Up one level |

## Command line

```
Stratum.exe archive.zip                    open an archive (or a folder)
Stratum.exe --extract a.zip                open the extraction dialog
Stratum.exe --extract-here a.zip [b.7z …]  extract next to each archive
Stratum.exe --extract-to a.zip [b.7z …]    extract each into a folder named after it
Stratum.exe --add file-or-folder […]       open the Add dialog for these items
Stratum.exe --make-sfx in.zip out.exe [Title=…] [Text=…] [Title.he=…] [Text.he=…] [Path=…] [Setup=…] [Silent=1] [Overwrite=1]
Stratum.exe --uninstall                    remove Stratum's Explorer integration and files
```

`Path=` may use environment variables, for example `Path=%LOCALAPPDATA%\MyApp`. `Setup=` runs a program from the extracted files when extraction finishes. `Title.he=` and `Text.he=` are shown instead of `Title=` and `Text=` on PCs whose Windows language is Hebrew. The SFX window follows that PC's language and light or dark setting. Run any SFX with `/S` to extract it (and run `Setup=`) without showing a window.

## Build

Requirements: Windows 10/11 (x64), [Rust](https://rustup.rs/) (`stable-msvc`), and the Visual Studio 2022 Build Tools (Desktop development with C++ and the Windows SDK).

```powershell
.\build.ps1 -Test
```

This runs the tests and writes the program folder, the portable ZIP and the installer to `artifacts\`.

## Layout

```
crates/stratum-core      pure-Rust archive engine, plus repair, convert, SFX and benchmark tools
crates/stratum           native Win32 interface (ListView, TreeView, toolbar, status bar, dialogs);
                         i18n.rs holds the Hebrew strings, theme.rs the dark mode
crates/stratum-sfx       the self-extracting archive module (StratumSFX.exe)
crates/stratum-shellext  Windows 11 Explorer context menu (IExplorerCommand DLL)
assets/icons             original SVG icons, rasterized at runtime with resvg
packaging/               sparse package manifest and context menu registration scripts
tools/                   icon generation script
```

## Licence

MIT, see [LICENSE](LICENSE). RAR extraction uses the freeware unRAR library through the [`unrar`](https://crates.io/crates/unrar) crate; its licence terms are summarised in the LICENSE file.

Stratum is an independent project. It is not affiliated with or endorsed by RARLAB or WinRAR, and all icons are original artwork.

## תנאי שימוש ופרטיות | Terms and Privacy

[תנאי שימוש | Terms of Use](TERMS.md) · [מדיניות פרטיות | Privacy Policy](PRIVACY.md)

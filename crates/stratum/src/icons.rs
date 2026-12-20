//! SVG rasterization via resvg into Win32 HIMAGELIST / HICON, plus Explorer system icons.

use std::ffi::c_void;
use std::ptr;

use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::UI::Controls::{
    ImageList_Add, ImageList_Create, ImageList_Destroy, ImageList_GetIcon, HIMAGELIST,
    IMAGE_LIST_DRAW_STYLE, ILC_COLOR32, ILC_MASK, ILC_MIRROR,
};
use windows::Win32::UI::Shell::{
    SHGetFileInfoW, SHFILEINFOW, SHGFI_SMALLICON, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

pub const TB_ADD: i32 = 0;
pub const TB_EXTRACT: i32 = 1;
pub const TB_TEST: i32 = 2;
pub const TB_VIEW: i32 = 3;
pub const TB_DELETE: i32 = 4;
pub const TB_FIND: i32 = 5;
pub const TB_WIZARD: i32 = 6;
pub const TB_INFO: i32 = 7;
pub const TB_COMMENT: i32 = 8;
pub const TB_VIRUS: i32 = 9;
pub const TB_REPAIR: i32 = 10;
pub const TB_SFX: i32 = 11;

pub struct AppIcons {
    pub toolbar: HIMAGELIST,
    pub small: HIMAGELIST,
    pub up_icon: HICON,
    pub key_icon: HICON,
    pub archive_icon: HICON,
    pub folder_icon: HICON,
    pub app_large: HICON,
    pub sys_small: HIMAGELIST,
    pub sys_large: HIMAGELIST,
}

impl Drop for AppIcons {
    fn drop(&mut self) {
        unsafe {
            if !self.up_icon.is_invalid() {
                let _ = DestroyIcon(self.up_icon);
            }
            if !self.key_icon.is_invalid() {
                let _ = DestroyIcon(self.key_icon);
            }
            if !self.toolbar.is_invalid() {
                let _ = ImageList_Destroy(Some(self.toolbar));
            }
            if !self.small.is_invalid() {
                let _ = ImageList_Destroy(Some(self.small));
            }
        }
    }
}

fn svg_to_dib(svg_bytes: &[u8], size: i32) -> Option<HBITMAP> {
    let opt = resvg::usvg::Options::default();
    let resolvers = resvg::usvg::Resolvers::default();
    let tree = resvg::usvg::Tree::from_data(svg_bytes, &opt, &resolvers).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size as u32, size as u32)?;
    let sx = size as f32 / tree.size().width();
    let sy = size as f32 / tree.size().height();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let hdc = GetDC(None);
        let mut bits: *mut c_void = ptr::null_mut();
        let hbm = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        ReleaseDC(None, hdc);
        if bits.is_null() {
            let _ = DeleteObject(hbm.into());
            return None;
        }
        let src = pixmap.data();
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        // tiny-skia is premultiplied RGBA; Win32 32bpp DIB expects premultiplied BGRA.
        for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
        }
        Some(hbm)
    }
}

fn add_svg(list: HIMAGELIST, svg: &[u8], size: i32) {
    if let Some(bmp) = svg_to_dib(svg, size) {
        unsafe {
            ImageList_Add(list, bmp, None);
            let _ = DeleteObject(bmp.into());
        }
    }
}

pub fn load_icons(dpi: u32) -> AppIcons {
    let tb_sz = ((32 * dpi) / 96).max(24) as i32;
    let sm_sz = ((16 * dpi) / 96).max(16) as i32;

    unsafe {
        let toolbar = ImageList_Create(tb_sz, tb_sz, ILC_COLOR32 | ILC_MASK | ILC_MIRROR, 10, 2);
        add_svg(toolbar, include_bytes!("../../../assets/icons/add.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/extract.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/test.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/view.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/delete.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/find.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/wizard.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/info.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/comment.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/virusscan.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/repair.svg"), tb_sz);
        add_svg(toolbar, include_bytes!("../../../assets/icons/sfx.svg"), tb_sz);

        let small = ImageList_Create(sm_sz, sm_sz, ILC_COLOR32 | ILC_MASK, 6, 2);
        add_svg(small, include_bytes!("../../../assets/icons/up.svg"), sm_sz);
        add_svg(small, include_bytes!("../../../assets/icons/folder.svg"), sm_sz);
        add_svg(small, include_bytes!("../../../assets/icons/archive.svg"), sm_sz);
        add_svg(small, include_bytes!("../../../assets/icons/key.svg"), sm_sz);

        let up_icon = ImageList_GetIcon(small, 0, IMAGE_LIST_DRAW_STYLE(0));
        let key_icon = ImageList_GetIcon(small, 3, IMAGE_LIST_DRAW_STYLE(0));
        let archive_icon = ImageList_GetIcon(small, 2, IMAGE_LIST_DRAW_STYLE(0));
        let folder_icon = ImageList_GetIcon(small, 1, IMAGE_LIST_DRAW_STYLE(0));
        let lg = ((48 * dpi) / 96) as i32;
        let large = ImageList_Create(lg, lg, ILC_COLOR32 | ILC_MASK, 1, 1);
        add_svg(large, include_bytes!("../../../assets/icons/app.svg"), lg);
        let app_large = ImageList_GetIcon(large, 0, IMAGE_LIST_DRAW_STYLE(0));
        let _ = ImageList_Destroy(Some(large));

        let mut sfi = SHFILEINFOW::default();
        let dummy: Vec<u16> = "C:\\\0".encode_utf16().collect();
        let sys_ptr = SHGetFileInfoW(
            PCWSTR(dummy.as_ptr()),
            FILE_ATTRIBUTE_DIRECTORY,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_SMALLICON,
        );
        let sys_small = HIMAGELIST(sys_ptr as isize);
        let sys_large_ptr = SHGetFileInfoW(
            PCWSTR(dummy.as_ptr()),
            FILE_ATTRIBUTE_DIRECTORY,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        );
        let sys_large = HIMAGELIST(sys_large_ptr as isize);

        AppIcons {
            toolbar,
            small,
            up_icon,
            key_icon,
            archive_icon,
            folder_icon,
            app_large,
            sys_small,
            sys_large,
        }
    }
}

pub fn sys_icon_index(name: &str, is_dir: bool) -> i32 {
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    wide.push(0);
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let mut sfi = SHFILEINFOW::default();
    unsafe {
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attrs,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
        );
        if ok != 0 {
            sfi.iIcon
        } else {
            0
        }
    }
}


/// System image-list index of a real file, folder or drive (reads the item itself).
pub fn sys_icon_index_real(path: &str) -> i32 {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);
    let mut sfi = SHFILEINFOW::default();
    unsafe {
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_SMALLICON,
        );
        if ok != 0 {
            sfi.iIcon
        } else {
            0
        }
    }
}

/// Explorer's display name of a drive or folder ("Local Disk (C:)").
pub fn display_name(path: &str) -> String {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);
    let mut sfi = SHFILEINFOW::default();
    unsafe {
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            windows::Win32::UI::Shell::SHGFI_DISPLAYNAME,
        );
        let end = sfi.szDisplayName.iter().position(|&c| c == 0).unwrap_or(0);
        if ok != 0 && end > 0 {
            String::from_utf16_lossy(&sfi.szDisplayName[..end])
        } else {
            path.to_string()
        }
    }
}

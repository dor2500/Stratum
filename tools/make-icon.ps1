# Generates Stratum.ico (16, 20, 24, 32, 40, 48, 64, 256) and docs/icon.png from assets/icons/app.svg
# using a tiny temporary Rust/resvg helper or resvg CLI if available.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$svg = Join-Path $root 'assets\icons\app.svg'
$icoOut = Join-Path $root 'crates\stratum\res\Stratum.ico'
$pngOut = Join-Path $root 'docs\icon.png'
New-Item -ItemType Directory -Path (Split-Path $icoOut) -Force | Out-Null
New-Item -ItemType Directory -Path (Split-Path $pngOut) -Force | Out-Null

# Use a small inline Rust binary in target/icon-gen if resvg CLI isn't installed
$genDir = Join-Path $root 'target\icon-gen'
if (-not (Test-Path "$genDir\Cargo.toml")) {
    New-Item -ItemType Directory -Path "$genDir\src" -Force | Out-Null
    @"
[package]
name = "icon-gen"
version = "0.1.0"
edition = "2021"
[workspace]
[dependencies]
resvg = { version = "0.51", default-features = false }
"@ | Set-Content "$genDir\Cargo.toml"
    @'
use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

fn render_rgba(tree: &resvg::usvg::Tree, size: u32) -> Vec<u8> {
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).unwrap();
    let sx = size as f32 / tree.size().width();
    let sy = size as f32 / tree.size().height();
    resvg::render(tree, resvg::tiny_skia::Transform::from_scale(sx, sy), &mut pixmap.as_mut());
    pixmap.take()
}

fn write_png_from_rgba(rgba: &[u8], size: u32) -> Vec<u8> {
    let mut pix = resvg::tiny_skia::Pixmap::from_vec(rgba.to_vec(), resvg::tiny_skia::IntSize::from_wh(size, size).unwrap()).unwrap();
    let _ = &mut pix;
    pix.encode_png().unwrap()
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let svg_bytes = fs::read(&args[1]).unwrap();
    let tree = resvg::usvg::Tree::from_data(&svg_bytes, &resvg::usvg::Options::default(), &resvg::usvg::Resolvers::default()).unwrap();
    let sizes: &[u32] = &[16, 20, 24, 32, 40, 48, 64, 256];
    let mut pngs: Vec<(u32, Vec<u8>)> = Vec::new();
    for &s in sizes {
        let rgba = render_rgba(&tree, s);
        let png = write_png_from_rgba(&rgba, s);
        if s == 256 && args.len() > 3 {
            fs::write(&args[3], &png).unwrap();
        }
        pngs.push((s, png));
    }

    // Write ICO with PNG-encoded entries (supported since Windows Vista)
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = ICO
    out.extend_from_slice(&(pngs.len() as u16).to_le_bytes());

    let mut offset = 6 + pngs.len() * 16;
    for (s, png) in &pngs {
        let dim = if *s >= 256 { 0u8 } else { *s as u8 };
        out.push(dim);
        out.push(dim);
        out.push(0); // palette
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }
    for (_, png) in &pngs {
        out.extend_from_slice(png);
    }
    let mut f = File::create(Path::new(&args[2])).unwrap();
    f.write_all(&out).unwrap();
}
'@ | Set-Content "$genDir\src\main.rs"
}

$env:PATH += ";$env:USERPROFILE\.cargo\bin"
Push-Location $genDir
cargo run --quiet -- $svg $icoOut $pngOut
Pop-Location
Write-Host "Generated $icoOut and $pngOut"

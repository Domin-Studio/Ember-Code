//! Renders `<dir>/ember.svg` to `<dir>/png/ember-<size>.png` and packs the
//! Windows sizes into `<dir>/ember.ico` (PNG-compressed entries, which every
//! supported Windows version reads).

use std::path::Path;

/// Sizes Linux desktops, the .ico and the macOS .icns (up to 1024 for 512@2x) use.
const PNG_SIZES: &[u32] = &[16, 24, 32, 48, 64, 128, 256, 512, 1024];
const ICO_SIZES: &[u32] = &[16, 24, 32, 48, 64, 256];

fn render(tree: &resvg::usvg::Tree, size: u32) -> Vec<u8> {
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).expect("size");
    let scale = size as f32 / tree.size().width();
    resvg::render(tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap.encode_png().expect("encode png")
}

/// An .ico file holding `images` (size, PNG bytes).
fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]); // reserved, type 1 = icon
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, png) in images {
        let dim = if *size >= 256 { 0 } else { *size as u8 }; // 0 means 256
        out.extend_from_slice(&[dim, dim, 0, 0]); // width, height, palette, reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in images {
        out.extend_from_slice(png);
    }
    out
}

fn main() {
    let dir = std::env::args().nth(1).expect("usage: ember-icon-tool <icons dir>");
    let dir = Path::new(&dir);
    let svg = std::fs::read(dir.join("ember.svg")).expect("read ember.svg");
    let tree = resvg::usvg::Tree::from_data(&svg, &resvg::usvg::Options::default()).expect("parse svg");
    std::fs::create_dir_all(dir.join("png")).expect("create png dir");
    for &size in PNG_SIZES {
        std::fs::write(dir.join(format!("png/ember-{size}.png")), render(&tree, size)).expect("write png");
    }
    let images: Vec<(u32, Vec<u8>)> = ICO_SIZES.iter().map(|&s| (s, render(&tree, s))).collect();
    std::fs::write(dir.join("ember.ico"), ico(&images)).expect("write ico");
    println!("wrote {} PNGs and ember.ico ({} sizes)", PNG_SIZES.len(), ICO_SIZES.len());
}

//! Pre-rasterizes the 38 22x16 country flags and 7x4 dropdown chevron at build time, plus 2x
//! variants (44x32, 14x8) used on HiDPI outputs so they stay as sharp as iced's svg pipeline was
//! using `resvg` with `default-features = false` (no system font scanning), eliminating
//! `usvg::fontdb::Database::load_system_fonts()` (~5-10 MB idle RAM and startup scan)
//! and runtime SVG parsing/eviction from the production binary.

use std::env;
use std::fs;
use std::path::Path;

const CHEVRON_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 7 4"><path d="M0.7 0.7 L3.5 3.2 L6.3 0.7" fill="none" stroke="#878787" stroke-width="1.15" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const FLAGS: &[(&str, &str)] = &[
    ("USA", "us.svg"),
    ("EUR", "eu.svg"),
    ("JPN", "jp.svg"),
    ("GBP", "gb.svg"),
    ("CHF", "ch.svg"),
    ("CAD", "ca.svg"),
    ("AUD", "au.svg"),
    ("NZD", "nz.svg"),
    ("CNY", "cn.svg"),
    ("KRW", "kr.svg"),
    ("SGD", "sg.svg"),
    ("HKD", "hk.svg"),
    ("TWD", "tw.svg"),
    ("MXN", "mx.svg"),
    ("BRL", "br.svg"),
    ("ZAR", "za.svg"),
    ("SEK", "se.svg"),
    ("NOK", "no.svg"),
    ("DKK", "dk.svg"),
    ("PLN", "pl.svg"),
    ("CZK", "cz.svg"),
    ("HUF", "hu.svg"),
    ("TRY", "tr.svg"),
    ("RUB", "ru.svg"),
    ("THB", "th.svg"),
    ("MYR", "my.svg"),
    ("IDN", "id.svg"),
    ("PHP", "ph.svg"),
    ("INR", "in.svg"),
    ("ILS", "il.svg"),
    ("SAR", "sa.svg"),
    ("AED", "ae.svg"),
    ("ARS", "ar.svg"),
    ("CLP", "cl.svg"),
    ("COP", "co.svg"),
    ("EGP", "eg.svg"),
    ("QAR", "qa.svg"),
    ("RON", "ro.svg"),
];

/// Rasterizes `svg_bytes` into a `box_w`x`box_h` straight-alpha RGBA buffer, reproducing
/// exactly what `iced::widget::svg` (default `ContentFit::Contain`) drew at runtime with the
/// `iced_tiny_skia` 0.13 vector pipeline: the content is fitted and centered inside the box,
/// truncated to whole pixels for both size and position, and rendered with the same scale.
fn rasterize_svg_contain(svg_bytes: &[u8], box_w: u32, box_h: u32) -> Vec<u8> {
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(svg_bytes, &options).expect("valid embedded SVG");

    // `Renderer::measure_svg` -> integer viewport dimensions.
    let content_w = tree.size().width() as u32 as f32;
    let content_h = tree.size().height() as u32 as f32;
    let (bw, bh) = (box_w as f32, box_h as f32);

    // `ContentFit::Contain::fit`.
    let (fit_w, fit_h) = if bw / bh > content_w / content_h {
        (content_w * bh / content_h, bh)
    } else {
        (bw, content_h * bw / content_w)
    };
    // Centered drawing bounds; `vector::Cache::draw` truncates both position and size.
    let off_x = ((bw - fit_w) / 2.0) as u32;
    let off_y = ((bh - fit_h) / 2.0) as u32;
    let (raster_w, raster_h) = (fit_w as u32, fit_h as u32);

    let mut pixmap = resvg::tiny_skia::Pixmap::new(raster_w, raster_h).expect("valid pixmap size");
    let tree_size = tree.size().to_int_size();
    let target_size = if raster_w > raster_h {
        tree_size.scale_to_width(raster_w)
    } else {
        tree_size.scale_to_height(raster_h)
    };
    let transform = match target_size {
        Some(target) => {
            let (ts, target) = (tree_size.to_size(), target.to_size());
            resvg::tiny_skia::Transform::from_scale(
                target.width() / ts.width(),
                target.height() / ts.height(),
            )
        }
        None => resvg::tiny_skia::Transform::default(),
    };
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // Place the premultiplied raster inside the transparent box, then unpremultiply into the
    // straight RGBA expected by `iced::advanced::image::Handle::from_rgba`.
    let mut straight = vec![0u8; (box_w * box_h * 4) as usize];
    let src = pixmap.data();
    for y in 0..raster_h.min(box_h - off_y) {
        for x in 0..raster_w.min(box_w - off_x) {
            let si = ((y * raster_w + x) * 4) as usize;
            let di = (((y + off_y) * box_w + (x + off_x)) * 4) as usize;
            let a = src[si + 3];
            if a == 0 {
                continue;
            }
            let af = u32::from(a);
            let unpremul = |c: u8| -> u8 { ((u32::from(c) * 255 + af / 2) / af).min(255) as u8 };
            straight[di] = unpremul(src[si]);
            straight[di + 1] = unpremul(src[si + 1]);
            straight[di + 2] = unpremul(src[si + 2]);
            straight[di + 3] = a;
        }
    }
    straight
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/flags");

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR");
    let out_path = Path::new(&out_dir);
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let flags_dir = Path::new(&manifest_dir).join("assets/flags");

    let mut code = String::new();
    for (w, h) in [(7, 4), (14, 8)] {
        let name = format!("chevron_{w}x{h}.rgba");
        fs::write(
            out_path.join(&name),
            rasterize_svg_contain(CHEVRON_SVG, w, h),
        )
        .expect("write chevron rgba");
        code.push_str(&format!(
            "pub const CHEVRON_RGBA_{w}X{h}: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{name}\"));\n"
        ));
    }
    code.push('\n');

    let flag_svgs: Vec<(&str, Vec<u8>)> = FLAGS
        .iter()
        .map(|&(country, filename)| {
            (
                country,
                fs::read(flags_dir.join(filename)).expect("read flag svg"),
            )
        })
        .collect();
    for (w, h) in [(22, 16), (44, 32)] {
        code.push_str(&format!(
            "pub fn flag_rgba_{w}x{h}(country: &str) -> Option<&'static [u8]> {{\n    match country {{\n"
        ));
        for (country, svg_bytes) in &flag_svgs {
            let rgba = rasterize_svg_contain(svg_bytes, w, h);
            let bin_name = format!("flag_{}_{w}x{h}.rgba", country.to_ascii_lowercase());
            fs::write(out_path.join(&bin_name), &rgba).expect("write flag rgba");
            code.push_str(&format!(
                "        \"{country}\" => Some(include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{bin_name}\"))),\n"
            ));
        }
        code.push_str("        _ => None,\n    }\n}\n\n");
    }

    fs::write(out_path.join("prerasterized_assets.rs"), code).expect("write generated rust");
}

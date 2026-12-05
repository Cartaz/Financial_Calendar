//! Pre-rasterizes the 39 22x16 country flags and 7x4 dropdown chevron at build time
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

fn rasterize_svg_straight_rgba(svg_bytes: &[u8], width: u32, height: u32) -> Vec<u8> {
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(svg_bytes, &options).expect("valid embedded SVG");
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).expect("valid pixmap size");

    let tree_size = tree.size().to_int_size();
    let target_size = if width > height {
        tree_size.scale_to_width(width)
    } else {
        tree_size.scale_to_height(height)
    };
    let transform = if let Some(target_size) = target_size {
        let ts = tree_size.to_size();
        let target = target_size.to_size();
        resvg::tiny_skia::Transform::from_scale(
            target.width() / ts.width(),
            target.height() / ts.height(),
        )
    } else {
        resvg::tiny_skia::Transform::default()
    };

    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // Unpremultiply tiny-skia's premultiplied RGBA into straight RGBA for `iced::advanced::image::Handle::from_rgba`.
    let premul = pixmap.data();
    let mut straight = vec![0u8; premul.len()];
    for (src, dst) in premul.chunks_exact(4).zip(straight.chunks_exact_mut(4)) {
        let a = src[3];
        if a == 0 {
            dst.copy_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            dst.copy_from_slice(src);
        } else {
            let af = u32::from(a);
            let unpremul = |c: u8| -> u8 { ((u32::from(c) * 255 + af / 2) / af).min(255) as u8 };
            dst[0] = unpremul(src[0]);
            dst[1] = unpremul(src[1]);
            dst[2] = unpremul(src[2]);
            dst[3] = a;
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

    let chevron_rgba = rasterize_svg_straight_rgba(CHEVRON_SVG, 7, 4);
    fs::write(out_path.join("chevron_7x4.rgba"), &chevron_rgba).expect("write chevron rgba");

    let mut code = String::new();
    code.push_str(
        "pub const CHEVRON_RGBA_7X4: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/chevron_7x4.rgba\"));\n\n",
    );
    code.push_str("pub fn flag_rgba_22x16(country: &str) -> Option<&'static [u8]> {\n");
    code.push_str("    match country {\n");

    for &(country, filename) in FLAGS {
        let svg_path = flags_dir.join(filename);
        let svg_bytes = fs::read(&svg_path).expect("read flag svg");
        let rgba = rasterize_svg_straight_rgba(&svg_bytes, 22, 16);
        let bin_name = format!("flag_{}.rgba", country.to_ascii_lowercase());
        fs::write(out_path.join(&bin_name), &rgba).expect("write flag rgba");
        code.push_str(&format!(
            "        \"{country}\" => Some(include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{bin_name}\"))),\n"
        ));
    }

    code.push_str("        _ => None,\n");
    code.push_str("    }\n");
    code.push_str("}\n");

    fs::write(out_path.join("prerasterized_assets.rs"), code).expect("write generated rust");
}

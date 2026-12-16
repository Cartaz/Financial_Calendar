//! Pixel-exact Dark Neumorphism surface widget matching `Theme.qml`,
//! `RaisedSurface.qml`, `InsetSurface.qml`, and `NeuControlSurface.qml`.
//!
//! - `Inset` reproduces the exact 3-layer bevel from `InsetSurface.qml`.
//! - `RaisedStrong` / `RaisedSoft` / `RaisedHover` render calibrated analytical
//!   dual Gaussian SDF shadows matching Qt Quick's `RectangularShadow` (`sigma = 0.45 * blur`)
//!   to within ±1/255 RGB level, cached in a bounded thread-local LRU.
//! - Interactive controls dynamically switch `RaisedSoft` → `RaisedHover` on hover
//!   and → `Inset` while pressed, matching `NeuControlSurface.qml`.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::image as adv_image;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Rectangle, Shadow, Size, Vector,
    mouse,
};
use suite_ui::theme::ThemeTokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NeuKind {
    RaisedStrong,
    RaisedSoft,
    RaisedHover,
    Inset,
}

#[derive(Debug, Clone, Copy)]
struct ShadowParams {
    dark_offset: (f32, f32),
    dark_blur: f32,
    dark_alpha: f32,
    light_offset: (f32, f32),
    light_blur: f32,
    light_alpha: f32,
    pad: u32,
}

impl NeuKind {
    /// Calibrated shadow parameters matching `ui/qml/Theme.qml` + Qt Quick `RectangularShadow`.
    fn shadow_params(self) -> Option<ShadowParams> {
        match self {
            Self::RaisedStrong => Some(ShadowParams {
                dark_offset: (8.0, 8.0),
                dark_blur: 20.0,
                dark_alpha: 0.60,
                light_offset: (-6.0, -6.0),
                light_blur: 15.0,
                light_alpha: 0.092,
                pad: 26,
            }),
            Self::RaisedSoft => Some(ShadowParams {
                dark_offset: (3.5, 3.5),
                dark_blur: 10.0,
                dark_alpha: 0.44,
                light_offset: (-3.0, -3.0),
                light_blur: 8.5,
                light_alpha: 0.068,
                pad: 16,
            }),
            Self::RaisedHover => Some(ShadowParams {
                dark_offset: (4.5, 4.5),
                dark_blur: 12.0,
                dark_alpha: 0.46,
                light_offset: (-3.8, -3.8),
                light_blur: 10.0,
                light_alpha: 0.072,
                pad: 18,
            }),
            Self::Inset => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CornerKey {
    radius_tenths: u16,
    kind: NeuKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct DimEdgeKey {
    len: u32,
    radius_tenths: u16,
    kind: NeuKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FullCacheKey {
    w: u32,
    h: u32,
    radius_tenths: u16,
    kind: NeuKind,
    parity: u8,
    baked_plate: bool,
    crop_top: u16,
    crop_bot: u16,
}

#[derive(Clone)]
struct RingCorners {
    corner_inset: u32,
    pad: u32,
    tl: adv_image::Handle,
    tr: adv_image::Handle,
    bl: adv_image::Handle,
    br: adv_image::Handle,
    top_col: Vec<[u8; 4]>,
    bot_col: Vec<[u8; 4]>,
    left_row: Vec<[u8; 4]>,
    right_row: Vec<[u8; 4]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct WideCapKey {
    h: u32,
    radius_tenths: u16,
    kind: NeuKind,
    baked_plate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct WideCacheKey {
    w: u32,
    h: u32,
    radius_tenths: u16,
    kind: NeuKind,
    baked_plate: bool,
}

struct WideCaps {
    cap_w: u32,
    full_h: u32,
    pad: u32,
    left_cap: Vec<u8>,        // cap_w * full_h * 4
    right_cap: Vec<u8>,       // cap_w * full_h * 4
    center_col: Vec<[u8; 4]>, // full_h pixels
}

#[derive(Clone)]
struct RingEdges {
    top: adv_image::Handle,
    bottom: adv_image::Handle,
    left: adv_image::Handle,
    right: adv_image::Handle,
}

#[derive(Clone)]
struct RingShadow {
    corner_inset: u32,
    pad: u32,
    /// Columns removed from the left of `tl`/`bl` (they start at `x0 - pad + crop_left`).
    crop_left: u32,
    tl: adv_image::Handle,
    tr: adv_image::Handle,
    bl: adv_image::Handle,
    br: adv_image::Handle,
    edges: RingEdges,
}

struct ShadowCache {
    /// Fixed-size small controls (`<= 240px` or height `<= 44px`): never evicted by window resize.
    full_map: HashMap<FullCacheKey, (u64, adv_image::Handle)>,
    /// Width-independent caps + center profile for resizable wide controls (`w > 240`, `44 < h <= 160`),
    /// LRU-bounded so height changes (e.g. the log pane following window height) cannot grow it.
    wide_caps: HashMap<WideCapKey, (u64, WideCaps)>,
    /// 1:1 assembled wide-control shadows, strictly bounded to 3 entries (~510 KB max even under resize).
    wide_map: HashMap<WideCacheKey, (u64, adv_image::Handle)>,
    /// Size-independent corners + 1D edge profiles for large panels (typically 1 entry = ~55 KB).
    ring_corners: HashMap<CornerKey, RingCorners>,
    /// Left-cropped TL/BL corners for panels whose shadow starts left of the window edge
    /// (tiny-skia 0.11 bleeds one extra column when a pixmap is drawn at a negative x).
    ring_cropped: HashMap<(CornerKey, u32), (adv_image::Handle, adv_image::Handle)>,
    /// 1:1 horizontal/vertical edge strips for large panels, keyed independently by width or height
    /// (bounded to 2 entries each, ~0.7 MB max) so vertical-only resizes reuse horizontal strips.
    h_edges: HashMap<DimEdgeKey, (u64, adv_image::Handle, adv_image::Handle)>,
    v_edges: HashMap<DimEdgeKey, (u64, adv_image::Handle, adv_image::Handle)>,
    /// 4-byte transparent placeholder keeping parent-layer image indices invariant across Raised <-> Inset toggles.
    transparent_1x1: adv_image::Handle,
    tick: u64,
    max_full_entries: usize,
    max_wide_entries: usize,
    max_edge_entries: usize,
}

impl ShadowCache {
    fn new(max_full_entries: usize, max_edge_entries: usize) -> Self {
        Self {
            full_map: HashMap::new(),
            wide_caps: HashMap::new(),
            wide_map: HashMap::new(),
            ring_corners: HashMap::new(),
            ring_cropped: HashMap::new(),
            h_edges: HashMap::new(),
            v_edges: HashMap::new(),
            transparent_1x1: adv_image::Handle::from_rgba(1, 1, vec![0, 0, 0, 0]),
            tick: 0,
            max_full_entries,
            max_wide_entries: 4,
            max_edge_entries,
        }
    }

    fn get_or_build_wide(
        &mut self,
        w: u32,
        h: u32,
        radius_tenths: u16,
        kind: NeuKind,
        params: Option<ShadowParams>,
        baked_plate: bool,
    ) -> adv_image::Handle {
        self.tick = self.tick.wrapping_add(1);
        let key = WideCacheKey {
            w,
            h,
            radius_tenths,
            kind,
            baked_plate,
        };
        if let Some((used, handle)) = self.wide_map.get_mut(&key) {
            *used = self.tick;
            return handle.clone();
        }
        if self.wide_map.len() >= self.max_wide_entries
            && let Some(oldest_key) = self
                .wide_map
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
        {
            self.wide_map.remove(&oldest_key);
        }

        let cap_key = WideCapKey {
            h,
            radius_tenths,
            kind,
            baked_plate,
        };
        if !self.wide_caps.contains_key(&cap_key)
            && self.wide_caps.len() >= self.max_wide_entries
            && let Some(oldest_key) = self
                .wide_caps
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
        {
            self.wide_caps.remove(&oldest_key);
        }
        let tick = self.tick;
        let (used, caps) = self.wide_caps.entry(cap_key).or_insert_with(|| {
            (
                tick,
                match params {
                    Some(p) => build_wide_caps(h, radius_tenths as f32 / 10.0, p, baked_plate),
                    None => build_wide_inset_caps(h, radius_tenths as f32 / 10.0),
                },
            )
        });
        *used = tick;
        let full_w = w + caps.pad * 2;
        let full_h = caps.full_h;
        let cap_w = caps.cap_w;
        let mid_w = full_w.saturating_sub(cap_w * 2) as usize;
        let cap_row_bytes = (cap_w as usize) * 4;
        let dst_row_bytes = (full_w as usize) * 4;
        let mut rgba = vec![0u8; dst_row_bytes * (full_h as usize)];

        for y in 0..(full_h as usize) {
            let dst_off = y * dst_row_bytes;
            let cap_off = y * cap_row_bytes;
            rgba[dst_off..dst_off + cap_row_bytes]
                .copy_from_slice(&caps.left_cap[cap_off..cap_off + cap_row_bytes]);
            let px = caps.center_col[y];
            if px[3] != 0 {
                let mid_start = dst_off + cap_row_bytes;
                for chunk in rgba[mid_start..mid_start + mid_w * 4]
                    .as_chunks_mut::<4>()
                    .0
                {
                    chunk.copy_from_slice(&px);
                }
            }
            let right_start = dst_off + cap_row_bytes + mid_w * 4;
            rgba[right_start..right_start + cap_row_bytes]
                .copy_from_slice(&caps.right_cap[cap_off..cap_off + cap_row_bytes]);
        }

        let handle = adv_image::Handle::from_rgba(full_w, full_h, rgba);
        self.wide_map.insert(key, (self.tick, handle.clone()));
        handle
    }

    fn get_or_build_full(
        &mut self,
        key: FullCacheKey,
        params: Option<ShadowParams>,
    ) -> adv_image::Handle {
        self.tick = self.tick.wrapping_add(1);
        if let Some((used, handle)) = self.full_map.get_mut(&key) {
            *used = self.tick;
            return handle.clone();
        }
        if self.full_map.len() >= self.max_full_entries
            && let Some(oldest_key) = self
                .full_map
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
        {
            self.full_map.remove(&oldest_key);
        }
        let r = key.radius_tenths as f32 / 10.0;
        let handle = match params {
            Some(p) => rasterize_dual_shadow(
                key.w,
                key.h,
                r,
                key.parity,
                p,
                key.baked_plate,
                u32::from(key.crop_top),
                u32::from(key.crop_bot),
            ),
            None => rasterize_inset_surface(key.w, key.h, r),
        };
        self.full_map.insert(key, (self.tick, handle.clone()));
        handle
    }

    fn get_or_build_ring(
        &mut self,
        w: u32,
        h: u32,
        radius_tenths: u16,
        kind: NeuKind,
        params: ShadowParams,
        crop_left: u32,
    ) -> RingShadow {
        self.tick = self.tick.wrapping_add(1);
        let ckey = CornerKey {
            radius_tenths,
            kind,
        };
        let corners = self.ring_corners.entry(ckey).or_insert_with(|| {
            let r = radius_tenths as f32 / 10.0;
            let c = corner_inset_for(r, params);
            build_ring_corners(r, c, params)
        });
        let corner_inset = corners.corner_inset;
        let pad = corners.pad;
        let tr = corners.tr.clone();
        let br = corners.br.clone();
        let crop_left = crop_left.min(pad + corner_inset - 1);
        let (tl, bl) = if crop_left == 0 {
            (corners.tl.clone(), corners.bl.clone())
        } else {
            let (tl_src, bl_src) = (corners.tl.clone(), corners.bl.clone());
            if !self.ring_cropped.contains_key(&(ckey, crop_left)) && self.ring_cropped.len() >= 2 {
                self.ring_cropped.clear();
            }
            self.ring_cropped
                .entry((ckey, crop_left))
                .or_insert_with(|| {
                    (
                        crop_rgba_left(&tl_src, crop_left),
                        crop_rgba_left(&bl_src, crop_left),
                    )
                })
                .clone()
        };

        let mid_w = w.saturating_sub(corner_inset * 2).max(1);
        let mid_h = h.saturating_sub(corner_inset * 2).max(1);

        let hkey = DimEdgeKey {
            len: mid_w,
            radius_tenths,
            kind,
        };
        let (top, bottom) = if let Some((used, t, b)) = self.h_edges.get_mut(&hkey) {
            *used = self.tick;
            (t.clone(), b.clone())
        } else {
            if self.h_edges.len() >= self.max_edge_entries
                && let Some(oldest_key) = self
                    .h_edges
                    .iter()
                    .min_by_key(|(_, (t, _, _))| *t)
                    .map(|(k, _)| *k)
            {
                self.h_edges.remove(&oldest_key);
            }
            let corners_ref = self.ring_corners.get(&ckey).unwrap();
            let t = build_h_strip(&corners_ref.top_col, mid_w);
            let b = build_h_strip(&corners_ref.bot_col, mid_w);
            self.h_edges.insert(hkey, (self.tick, t.clone(), b.clone()));
            (t, b)
        };

        let vkey = DimEdgeKey {
            len: mid_h,
            radius_tenths,
            kind,
        };
        let (left, right) = if let Some((used, l, r)) = self.v_edges.get_mut(&vkey) {
            *used = self.tick;
            (l.clone(), r.clone())
        } else {
            if self.v_edges.len() >= self.max_edge_entries
                && let Some(oldest_key) = self
                    .v_edges
                    .iter()
                    .min_by_key(|(_, (t, _, _))| *t)
                    .map(|(k, _)| *k)
            {
                self.v_edges.remove(&oldest_key);
            }
            let corners_ref = self.ring_corners.get(&ckey).unwrap();
            let l = build_v_strip(&corners_ref.left_row, mid_h);
            let r = build_v_strip(&corners_ref.right_row, mid_h);
            self.v_edges.insert(vkey, (self.tick, l.clone(), r.clone()));
            (l, r)
        };

        RingShadow {
            corner_inset,
            pad,
            crop_left,
            tl,
            tr,
            bl,
            br,
            edges: RingEdges {
                top,
                bottom,
                left,
                right,
            },
        }
    }
}

thread_local! {
    static SHADOW_CACHE: RefCell<ShadowCache> = RefCell::new(ShadowCache::new(24, 2));
}

pub(crate) fn small_shadow_for(
    bounds: Rectangle,
    radius: f32,
    kind: NeuKind,
    clip_y_min: f32,
    clip_y_max: f32,
) -> Option<(adv_image::Handle, Rectangle, bool)> {
    let params = kind.shadow_params()?;
    let w_px = bounds.width.round().max(1.0) as u32;
    let h_px = bounds.height.round().max(1.0) as u32;
    let radius_tenths = (radius * 10.0).round() as u16;
    let pad = params.pad;
    let uses_half_scale = w_px + pad * 2 > 500 || h_px + pad * 2 > 500;
    let raw_x = bounds.x.round() as i32 - pad as i32;
    let raw_y = bounds.y.round() as i32 - pad as i32;
    let extra_x = if uses_half_scale {
        raw_x.rem_euclid(2) as u32
    } else {
        0
    };
    let extra_y = if uses_half_scale {
        raw_y.rem_euclid(2) as u32
    } else {
        0
    };
    let parity = (extra_x as u8) | ((extra_y as u8) << 1);
    let full_h = h_px + pad * 2 + extra_y;
    let shadow_top = raw_y - extra_y as i32;
    let shadow_bot = shadow_top + full_h as i32;
    let (crop_top, crop_bot) = if !uses_half_scale {
        let ct = ((clip_y_min.floor() as i32) - shadow_top).max(0) as u32;
        let cb = (shadow_bot - (clip_y_max.ceil() as i32)).max(0) as u32;
        if ct + cb < full_h {
            (
                ct.min(u16::MAX as u32) as u16,
                cb.min(u16::MAX as u32) as u16,
            )
        } else {
            (0, 0)
        }
    } else {
        (0, 0)
    };
    let key = FullCacheKey {
        w: w_px,
        h: h_px,
        radius_tenths,
        kind,
        parity,
        baked_plate: false,
        crop_top,
        crop_bot,
    };
    let handle = SHADOW_CACHE.with(|cache| cache.borrow_mut().get_or_build_full(key, Some(params)));
    let shadow_bounds = Rectangle {
        x: (raw_x - extra_x as i32) as f32,
        y: (shadow_top + i32::from(crop_top)) as f32,
        width: (w_px + pad * 2 + extra_x) as f32,
        height: (full_h - u32::from(crop_top) - u32::from(crop_bot)) as f32,
    };
    Some((handle, shadow_bounds, uses_half_scale))
}

pub(crate) fn transparent_placeholder() -> adv_image::Handle {
    SHADOW_CACHE.with(|cache| cache.borrow().transparent_1x1.clone())
}

#[inline]
fn corner_inset_for(r: f32, p: ShadowParams) -> u32 {
    let max_off = p
        .dark_offset
        .0
        .abs()
        .max(p.dark_offset.1.abs())
        .max(p.light_offset.0.abs())
        .max(p.light_offset.1.abs())
        .ceil() as u32;
    let r_ceil = r.ceil() as u32;
    r_ceil.max(max_off + 2) + max_off + 2
}

#[inline]
fn sd_round_rect(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[inline]
fn erf_approx(x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * ax);
    let poly = (((((1.061_405_4 * t - 1.453_152_1) * t) + 1.421_413_8) * t - 0.284_496_72) * t
        + 0.254_829_6)
        * t;
    sign * (1.0 - poly * (-ax * ax).exp())
}

/// Calibrated Gaussian coverage matching Qt Quick `RectangularShadow` (`sigma = 0.40 * blur`,
/// accounting for half-pixel texel center sampling).
#[inline]
fn shadow_coverage(sd: f32, blur: f32) -> f32 {
    let sigma = (blur * 0.40).max(0.5);
    let x = -sd / (sigma * std::f32::consts::SQRT_2);
    0.5 * (1.0 + erf_approx(x))
}

#[inline]
fn eval_shadow_rgba(px: f32, py: f32, bx: f32, by: f32, r: f32, p: ShadowParams) -> [u8; 4] {
    let plate_sd = sd_round_rect(px, py, bx, by, r);
    if plate_sd < -1.0 {
        return [0, 0, 0, 0];
    }
    let dark_sd = sd_round_rect(px - p.dark_offset.0, py - p.dark_offset.1, bx, by, r);
    let light_sd = sd_round_rect(px - p.light_offset.0, py - p.light_offset.1, bx, by, r);

    let a_dark = (p.dark_alpha * shadow_coverage(dark_sd, p.dark_blur)).clamp(0.0, 1.0);
    let a_light = (p.light_alpha * shadow_coverage(light_sd, p.light_blur)).clamp(0.0, 1.0);

    // Porter-Duff source-over: light (white, a_light) over dark (black, a_dark).
    let out_a = a_light + a_dark * (1.0 - a_light);
    if out_a <= 0.0015 {
        return [0, 0, 0, 0];
    }
    let out_rgb = (a_light / out_a).clamp(0.0, 1.0);
    let c = (out_rgb * 255.0 + 0.5) as u8;
    let a = (out_a * 255.0 + 0.5) as u8;
    [c, c, c, a]
}

/// Analytical dual Gaussian shadow with the opaque `ThemeTokens::SURFACE` plate and crisp 1px
/// `ThemeTokens::DIVIDER` rounded border baked into the already-allocated interior pixels.
/// Lets text-only controls (`neu_btn`, source tabs) draw in the parent layer with zero extra
/// `with_layer` clip-mask clears and zero per-frame rounded-rect fill/stroke tessellation.
#[inline]
fn eval_shadow_with_plate_rgba(
    px: f32,
    py: f32,
    bx: f32,
    by: f32,
    r: f32,
    p: ShadowParams,
) -> [u8; 4] {
    let plate_sd = sd_round_rect(px, py, bx, by, r);
    if plate_sd <= -1.5 {
        return [20, 20, 20, 255]; // ThemeTokens::SURFACE (#141414)
    }
    if plate_sd >= 0.5 {
        return eval_shadow_rgba(px, py, bx, by, r, p);
    }

    const SURF_C: f32 = 20.0 / 255.0; // ThemeTokens::SURFACE (#141414)
    const DIV_C: f32 = 35.0 / 255.0; // ThemeTokens::DIVIDER (#232323)
    let plate_cov = (0.5 - plate_sd).clamp(0.0, 1.0);
    let inner_cov = (0.5 - (plate_sd + 1.0)).clamp(0.0, 1.0);
    let border_cov = (plate_cov - inner_cov).clamp(0.0, 1.0);

    if plate_sd <= -0.5 {
        // Strictly inside the plate: composite 1px DIVIDER over opaque SURFACE.
        let out_c = DIV_C * border_cov + SURF_C * (1.0 - border_cov);
        let c = (out_c * 255.0 + 0.5) as u8;
        return [c, c, c, 255];
    }

    // Outer anti-aliased edge (`-0.5 < plate_sd < 0.5`): composite DIVIDER over shadow.
    let dark_sd = sd_round_rect(px - p.dark_offset.0, py - p.dark_offset.1, bx, by, r);
    let light_sd = sd_round_rect(px - p.light_offset.0, py - p.light_offset.1, bx, by, r);
    let a_dark = (p.dark_alpha * shadow_coverage(dark_sd, p.dark_blur)).clamp(0.0, 1.0);
    let a_light = (p.light_alpha * shadow_coverage(light_sd, p.light_blur)).clamp(0.0, 1.0);
    let sh_a = a_light + a_dark * (1.0 - a_light);
    let sh_c = if sh_a > 0.0015 {
        (a_light / sh_a).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let out_a = plate_cov + sh_a * (1.0 - plate_cov);
    if out_a <= 0.0015 {
        return [0, 0, 0, 0];
    }
    let out_c = ((DIV_C * plate_cov + sh_c * sh_a * (1.0 - plate_cov)) / out_a).clamp(0.0, 1.0);
    let c = (out_c * 255.0 + 0.5) as u8;
    let a = (out_a * 255.0 + 0.5) as u8;
    [c, c, c, a]
}

/// Analytical 3-layer inset bevel matching `InsetSurface.qml` (`INSET_DARK` -> `INSET_LIGHT` -> `SURFACE`).
#[inline]
fn eval_inset_rgba(x: f32, y: f32, w: f32, h: f32, r: f32) -> [u8; 4] {
    const DARK_C: f32 = 9.0 / 255.0; // ThemeTokens::INSET_DARK (#090909)
    const LIGHT_C: f32 = 30.0 / 255.0; // ThemeTokens::INSET_LIGHT (#1E1E1E)
    const SURF_C: f32 = 20.0 / 255.0; // ThemeTokens::SURFACE (#141414)

    let bx0 = w * 0.5;
    let by0 = h * 0.5;
    let r0 = r.min(bx0).min(by0);
    let cov0 = (0.5 - sd_round_rect(x - bx0, y - by0, bx0, by0, r0)).clamp(0.0, 1.0);
    if cov0 <= 0.0015 {
        return [0, 0, 0, 0];
    }

    let mut pm_c = DARK_C * cov0;
    let mut out_a = cov0;

    if w > 4.0 && h > 4.0 {
        let bx1 = (w - 2.0) * 0.5;
        let by1 = (h - 2.0) * 0.5;
        let r1 = (r - 1.0).max(0.0).min(bx1).min(by1);
        let cov1 =
            (0.5 - sd_round_rect(x - (2.0 + bx1), y - (2.0 + by1), bx1, by1, r1)).clamp(0.0, 1.0);
        if cov1 > 0.0 {
            pm_c = LIGHT_C * cov1 + pm_c * (1.0 - cov1);
            out_a = cov1 + out_a * (1.0 - cov1);
        }

        let bx2 = (w - 4.0) * 0.5;
        let by2 = (h - 4.0) * 0.5;
        let r2 = (r - 2.0).max(0.0).min(bx2).min(by2);
        let cov2 =
            (0.5 - sd_round_rect(x - (3.0 + bx2), y - (3.0 + by2), bx2, by2, r2)).clamp(0.0, 1.0);
        if cov2 > 0.0 {
            pm_c = SURF_C * cov2 + pm_c * (1.0 - cov2);
            out_a = cov2 + out_a * (1.0 - cov2);
        }
    }

    let out_c = (pm_c / out_a).clamp(0.0, 1.0);
    let c = (out_c * 255.0 + 0.5) as u8;
    let a = (out_a * 255.0 + 0.5) as u8;
    [c, c, c, a]
}

/// Analytical dual Gaussian shadow with the crisp 1px `ThemeTokens::DIVIDER` rounded
/// border baked into the outer 2px ring (`plate_sd ∈ [-1.5, 0.5]`), leaving the interior
/// completely transparent so `ThemeTokens::SURFACE` shows through with zero overdraw.
#[inline]
fn eval_ring_with_border_rgba(
    px: f32,
    py: f32,
    bx: f32,
    by: f32,
    r: f32,
    p: ShadowParams,
) -> [u8; 4] {
    let plate_sd = sd_round_rect(px, py, bx, by, r);
    if plate_sd <= -1.5 {
        return [0, 0, 0, 0];
    }
    if plate_sd >= 0.5 {
        return eval_shadow_rgba(px, py, bx, by, r, p);
    }

    const DIV_C: f32 = 35.0 / 255.0; // ThemeTokens::DIVIDER (#232323)
    let plate_cov = (0.5 - plate_sd).clamp(0.0, 1.0);
    let inner_cov = (0.5 - (plate_sd + 1.0)).clamp(0.0, 1.0);
    let border_cov = (plate_cov - inner_cov).clamp(0.0, 1.0);

    if plate_sd <= -0.5 {
        // Strictly inside the plate: blend border directly over window's ThemeTokens::SURFACE.
        let a = (border_cov * 255.0 + 0.5) as u8;
        if a == 0 {
            return [0, 0, 0, 0];
        }
        return [35, 35, 35, a];
    }

    // Outer anti-aliased edge (`-0.5 < plate_sd < 0.5`): composite DIVIDER over shadow.
    let dark_sd = sd_round_rect(px - p.dark_offset.0, py - p.dark_offset.1, bx, by, r);
    let light_sd = sd_round_rect(px - p.light_offset.0, py - p.light_offset.1, bx, by, r);
    let a_dark = (p.dark_alpha * shadow_coverage(dark_sd, p.dark_blur)).clamp(0.0, 1.0);
    let a_light = (p.light_alpha * shadow_coverage(light_sd, p.light_blur)).clamp(0.0, 1.0);
    let sh_a = a_light + a_dark * (1.0 - a_light);
    let sh_c = if sh_a > 0.0015 {
        (a_light / sh_a).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let out_a = plate_cov + sh_a * (1.0 - plate_cov);
    if out_a <= 0.0015 {
        return [0, 0, 0, 0];
    }
    let out_c = ((DIV_C * plate_cov + sh_c * sh_a * (1.0 - plate_cov)) / out_a).clamp(0.0, 1.0);
    let c = (out_c * 255.0 + 0.5) as u8;
    let a = (out_a * 255.0 + 0.5) as u8;
    [c, c, c, a]
}

#[allow(clippy::too_many_arguments)]
fn rasterize_ring_region(
    ref_w: u32,
    ref_h: u32,
    r: f32,
    p: ShadowParams,
    x_start: u32,
    y_start: u32,
    reg_w: u32,
    reg_h: u32,
) -> adv_image::Handle {
    let pad = p.pad;
    let bx = ref_w as f32 * 0.5;
    let by = ref_h as f32 * 0.5;
    let cx = pad as f32 + bx;
    let cy = pad as f32 + by;
    let mut rgba = vec![0u8; (reg_w as usize) * (reg_h as usize) * 4];
    for ry in 0..reg_h {
        let py = ((y_start + ry) as f32 + 0.5) - cy;
        let row_off = (ry as usize) * (reg_w as usize) * 4;
        for rx in 0..reg_w {
            let px = ((x_start + rx) as f32 + 0.5) - cx;
            let px_rgba = eval_ring_with_border_rgba(px, py, bx, by, r, p);
            let idx = row_off + (rx as usize) * 4;
            rgba[idx..idx + 4].copy_from_slice(&px_rgba);
        }
    }
    adv_image::Handle::from_rgba(reg_w, reg_h, rgba)
}

fn rgba_pixels(handle: &adv_image::Handle) -> (u32, u32, &[u8]) {
    match handle {
        adv_image::Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } => (*width, *height, pixels.as_ref()),
        _ => unreachable!("shadow tiles are always built from RGBA buffers"),
    }
}

fn crop_rgba_left(handle: &adv_image::Handle, crop: u32) -> adv_image::Handle {
    let (w, h, src) = rgba_pixels(handle);
    let new_w = w - crop;
    let mut rgba = Vec::with_capacity((new_w * h * 4) as usize);
    for row in src.chunks_exact((w * 4) as usize) {
        rgba.extend_from_slice(&row[(crop * 4) as usize..]);
    }
    adv_image::Handle::from_rgba(new_w, h, rgba)
}

fn build_h_strip(col_rgba: &[[u8; 4]], width: u32) -> adv_image::Handle {
    let h = col_rgba.len() as u32;
    let mut rgba = vec![0u8; (width as usize) * (h as usize) * 4];
    for (y, px) in col_rgba.iter().enumerate() {
        let row = &mut rgba[y * (width as usize) * 4..(y + 1) * (width as usize) * 4];
        for chunk in row.as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(px);
        }
    }
    adv_image::Handle::from_rgba(width, h, rgba)
}

fn build_v_strip(row_rgba: &[[u8; 4]], height: u32) -> adv_image::Handle {
    let w = row_rgba.len() as u32;
    let mut single_row = Vec::with_capacity((w as usize) * 4);
    for px in row_rgba {
        single_row.extend_from_slice(px);
    }
    let mut rgba = vec![0u8; (w as usize) * (height as usize) * 4];
    for y in 0..(height as usize) {
        let start = y * single_row.len();
        rgba[start..start + single_row.len()].copy_from_slice(&single_row);
    }
    adv_image::Handle::from_rgba(w, height, rgba)
}

fn build_ring_corners(r: f32, c: u32, p: ShadowParams) -> RingCorners {
    let pad = p.pad;
    let ref_dim = c * 2 + 4;
    let corner_dim = pad + c;
    let full = ref_dim + pad * 2;
    let right_x0 = full - corner_dim;
    let bot_y0 = full - corner_dim;

    let tl = rasterize_ring_region(ref_dim, ref_dim, r, p, 0, 0, corner_dim, corner_dim);
    let tr = rasterize_ring_region(ref_dim, ref_dim, r, p, right_x0, 0, corner_dim, corner_dim);
    let bl = rasterize_ring_region(ref_dim, ref_dim, r, p, 0, bot_y0, corner_dim, corner_dim);
    let br = rasterize_ring_region(
        ref_dim, ref_dim, r, p, right_x0, bot_y0, corner_dim, corner_dim,
    );

    let bx = ref_dim as f32 * 0.5;
    let by = ref_dim as f32 * 0.5;
    let cx = pad as f32 + bx;
    let cy = pad as f32 + by;
    let strip_thick = (pad + 2) as usize;

    let mut top_col = Vec::with_capacity(strip_thick);
    for ry in 0..strip_thick {
        let py = (ry as f32 + 0.5) - cy;
        top_col.push(eval_ring_with_border_rgba(0.0, py, bx, by, r, p));
    }

    let bot_strip_y0 = pad + ref_dim - 2;
    let mut bot_col = Vec::with_capacity(strip_thick);
    for ry in 0..strip_thick {
        let py = ((bot_strip_y0 + ry as u32) as f32 + 0.5) - cy;
        bot_col.push(eval_ring_with_border_rgba(0.0, py, bx, by, r, p));
    }

    let mut left_row = Vec::with_capacity(strip_thick);
    for rx in 0..strip_thick {
        let px = (rx as f32 + 0.5) - cx;
        left_row.push(eval_ring_with_border_rgba(px, 0.0, bx, by, r, p));
    }

    let right_strip_x0 = pad + ref_dim - 2;
    let mut right_row = Vec::with_capacity(strip_thick);
    for rx in 0..strip_thick {
        let px = ((right_strip_x0 + rx as u32) as f32 + 0.5) - cx;
        right_row.push(eval_ring_with_border_rgba(px, 0.0, bx, by, r, p));
    }

    RingCorners {
        corner_inset: c,
        pad,
        tl,
        tr,
        bl,
        br,
        top_col,
        bot_col,
        left_row,
        right_row,
    }
}

fn build_wide_caps(h: u32, r: f32, p: ShadowParams, baked_plate: bool) -> WideCaps {
    let pad = p.pad;
    let c = corner_inset_for(r, p);
    let ref_w = c * 2 + 4;
    let cap_w = pad + c;
    let full_w = ref_w + pad * 2;
    let full_h = h + pad * 2;
    let right_x0 = full_w - cap_w;

    let bx = ref_w as f32 * 0.5;
    let by = h as f32 * 0.5;
    let cx = pad as f32 + bx;
    let cy = pad as f32 + by;

    let mut left_cap = vec![0u8; (cap_w as usize) * (full_h as usize) * 4];
    let mut right_cap = vec![0u8; (cap_w as usize) * (full_h as usize) * 4];
    let mut center_col = Vec::with_capacity(full_h as usize);

    for y in 0..full_h {
        let py = (y as f32 + 0.5) - cy;
        let eval = |px: f32| {
            if baked_plate {
                eval_shadow_with_plate_rgba(px, py, bx, by, r, p)
            } else {
                eval_shadow_rgba(px, py, bx, by, r, p)
            }
        };
        center_col.push(eval(0.0));
        let row_off = (y as usize) * (cap_w as usize) * 4;
        for rx in 0..cap_w {
            let lx = (rx as f32 + 0.5) - cx;
            let l_px = eval(lx);
            let idx = row_off + (rx as usize) * 4;
            left_cap[idx..idx + 4].copy_from_slice(&l_px);

            let rpx = ((right_x0 + rx) as f32 + 0.5) - cx;
            let r_px = eval(rpx);
            right_cap[idx..idx + 4].copy_from_slice(&r_px);
        }
    }

    WideCaps {
        cap_w,
        full_h,
        pad,
        left_cap,
        right_cap,
        center_col,
    }
}

fn build_wide_inset_caps(h: u32, r: f32) -> WideCaps {
    let cap_w = (r.ceil() as u32) + 5;
    let ref_w = cap_w * 2 + 4;
    let wf = ref_w as f32;
    let hf = h as f32;
    let right_x0 = ref_w - cap_w;

    let mut left_cap = vec![0u8; (cap_w as usize) * (h as usize) * 4];
    let mut right_cap = vec![0u8; (cap_w as usize) * (h as usize) * 4];
    let mut center_col = Vec::with_capacity(h as usize);

    for y in 0..h {
        let py = y as f32 + 0.5;
        center_col.push(eval_inset_rgba(wf * 0.5, py, wf, hf, r));
        let row_off = (y as usize) * (cap_w as usize) * 4;
        for rx in 0..cap_w {
            let l_px = eval_inset_rgba(rx as f32 + 0.5, py, wf, hf, r);
            let idx = row_off + (rx as usize) * 4;
            left_cap[idx..idx + 4].copy_from_slice(&l_px);

            let r_px = eval_inset_rgba((right_x0 + rx) as f32 + 0.5, py, wf, hf, r);
            right_cap[idx..idx + 4].copy_from_slice(&r_px);
        }
    }

    WideCaps {
        cap_w,
        full_h: h,
        pad: 0,
        left_cap,
        right_cap,
        center_col,
    }
}

fn rasterize_inset_surface(w: u32, h: u32, radius: f32) -> adv_image::Handle {
    let wf = w as f32;
    let hf = h as f32;
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        let py = y as f32 + 0.5;
        let row_off = (y as usize) * (w as usize) * 4;
        for x in 0..w {
            let px_rgba = eval_inset_rgba(x as f32 + 0.5, py, wf, hf, radius);
            if px_rgba[3] != 0 {
                let idx = row_off + (x as usize) * 4;
                rgba[idx..idx + 4].copy_from_slice(&px_rgba);
            }
        }
    }
    adv_image::Handle::from_rgba(w, h, rgba)
}

/// Rasterize analytical dual Gaussian shadows matching `RaisedSurface.qml` draw order
/// (dark shadow underneath, light highlight shadow on top).
#[allow(clippy::too_many_arguments)]
fn rasterize_dual_shadow(
    w: u32,
    h: u32,
    radius: f32,
    parity: u8,
    p: ShadowParams,
    baked_plate: bool,
    crop_top: u32,
    crop_bot: u32,
) -> adv_image::Handle {
    let pad = p.pad;
    let extra_x = u32::from(parity & 1);
    let extra_y = u32::from((parity >> 1) & 1);
    let full_w = w.saturating_add(pad * 2 + extra_x).max(2);
    let full_h = h.saturating_add(pad * 2 + extra_y).max(2);
    let scale = if !baked_plate && crop_top == 0 && crop_bot == 0 && (full_w > 500 || full_h > 500)
    {
        2u32
    } else {
        1u32
    };
    let img_w = full_w.div_ceil(scale).max(1);
    let (y_start, img_h) = if scale == 1 && crop_top + crop_bot < full_h {
        (crop_top, (full_h - crop_top - crop_bot).max(1))
    } else {
        (0, full_h.div_ceil(scale).max(1))
    };
    let mut rgba = vec![0u8; (img_w as usize) * (img_h as usize) * 4];

    let wf = w as f32;
    let hf = h as f32;
    let bx = wf * 0.5;
    let by = hf * 0.5;
    let r = radius.min(bx).min(by);
    let cx = (pad + extra_x) as f32 + bx;
    let cy = (pad + extra_y) as f32 + by;
    let step = scale as f32;
    let half_step = step * 0.5;

    let inner_skip_x = (bx - r - 2.0).max(0.0);
    let inner_skip_y = (by - r - 2.0).max(0.0);

    for ry in 0..img_h {
        let y = y_start + ry;
        let py = (y as f32 * step + half_step) - cy;
        let row_offset = (ry as usize) * (img_w as usize) * 4;
        let skip_row = py.abs() < inner_skip_y;
        for x in 0..img_w {
            let px = (x as f32 * step + half_step) - cx;
            if skip_row && px.abs() < inner_skip_x {
                if baked_plate {
                    let idx = row_offset + (x as usize) * 4;
                    rgba[idx..idx + 4].copy_from_slice(&[20, 20, 20, 255]);
                }
                continue;
            }
            let px_rgba = if baked_plate {
                eval_shadow_with_plate_rgba(px, py, bx, by, r, p)
            } else {
                eval_shadow_rgba(px, py, bx, by, r, p)
            };
            if px_rgba[3] == 0 {
                continue;
            }
            let idx = row_offset + (x as usize) * 4;
            rgba[idx..idx + 4].copy_from_slice(&px_rgba);
        }
    }

    adv_image::Handle::from_rgba(img_w, img_h, rgba)
}

#[derive(Debug, Default)]
struct NeuState {
    hovered: bool,
    pressed: bool,
}

/// Custom container widget drawing pixel-exact Dark Neumorphism surfaces.
pub struct NeuSurface<'a, Message> {
    content: Element<'a, Message>,
    kind: NeuKind,
    radius: f32,
    padding: Padding,
    width: Length,
    height: Length,
    min_width: f32,
    opacity: f32,
    focused: bool,
    interactive: bool,
    stable_slot: bool,
    baked_plate: bool,
}

impl<'a, Message> NeuSurface<'a, Message> {
    pub fn new(content: impl Into<Element<'a, Message>>, kind: NeuKind) -> Self {
        let radius = match kind {
            NeuKind::RaisedStrong => ThemeTokens::CARD_RADIUS,
            NeuKind::RaisedSoft | NeuKind::RaisedHover | NeuKind::Inset => {
                ThemeTokens::CONTROL_RADIUS
            }
        };
        Self {
            content: content.into(),
            kind,
            radius,
            padding: Padding::ZERO,
            width: Length::Shrink,
            height: Length::Shrink,
            min_width: 0.0,
            opacity: 1.0,
            focused: false,
            interactive: false,
            stable_slot: true,
            baked_plate: false,
        }
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    #[allow(dead_code)]
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn min_width(mut self, min_width: f32) -> Self {
        self.min_width = min_width;
        self
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }

    /// Bake the surface plate/border (or inset bevel) into the cached 1:1 RGBA image so text-only
    /// controls (`neu_btn`, source tabs) draw directly in the parent layer without an extra
    /// `with_layer` clip-mask clear or per-frame rounded-rect fill/stroke tessellation.
    /// Callers pass `!hidpi` so HiDPI screens keep vector borders via the layered path.
    pub fn baked_plate(mut self, baked: bool) -> Self {
        self.baked_plate = baked;
        self
    }
}

pub fn neu_raised_strong<'a, Message>(
    content: impl Into<Element<'a, Message>>,
) -> NeuSurface<'a, Message> {
    NeuSurface::new(content, NeuKind::RaisedStrong)
}

pub fn neu_raised_soft<'a, Message>(
    content: impl Into<Element<'a, Message>>,
) -> NeuSurface<'a, Message> {
    NeuSurface::new(content, NeuKind::RaisedSoft)
}

pub fn neu_inset<'a, Message>(content: impl Into<Element<'a, Message>>) -> NeuSurface<'a, Message> {
    let mut s = NeuSurface::new(content, NeuKind::Inset);
    s.stable_slot = false;
    s
}

fn snap_bounds(bounds: Rectangle) -> Rectangle {
    let x0 = bounds.x.round();
    let y0 = bounds.y.round();
    let x1 = (bounds.x + bounds.width).round();
    let y1 = (bounds.y + bounds.height).round();
    Rectangle {
        x: x0,
        y: y0,
        width: (x1 - x0).max(0.0),
        height: (y1 - y0).max(0.0),
    }
}

impl<'a, Message> Widget<Message, iced::Theme, iced::Renderer> for NeuSurface<'a, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<NeuState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(NeuState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = if self.min_width > 0.0 {
            limits.min_width(self.min_width)
        } else {
            *limits
        };
        layout::padded(&limits, self.width, self.height, self.padding, |inner| {
            self.content
                .as_widget()
                .layout(&mut tree.children[0], renderer, inner)
        })
    }

    fn operate(
        &self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget().operate(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            operation,
        );
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> iced::event::Status {
        if self.interactive && self.opacity > 0.5 {
            let state = tree.state.downcast_mut::<NeuState>();
            let over = cursor.is_over(layout.bounds());
            match &event {
                Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                    state.hovered = over;
                }
                Event::Mouse(mouse::Event::CursorLeft) => {
                    state.hovered = false;
                    state.pressed = false;
                }
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over => {
                    state.pressed = true;
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    state.pressed = false;
                    state.hovered = over;
                }
                _ => {}
            }
        }
        self.content.as_widget_mut().on_event(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        )
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::image::Renderer as ImageRenderer;

        let bounds = snap_bounds(layout.bounds());
        let state = tree.state.downcast_ref::<NeuState>();

        let effective_kind = if self.interactive && self.opacity > 0.5 {
            match self.kind {
                NeuKind::RaisedSoft => {
                    if state.pressed {
                        NeuKind::Inset
                    } else if state.hovered {
                        NeuKind::RaisedHover
                    } else {
                        NeuKind::RaisedSoft
                    }
                }
                other => other,
            }
        } else {
            self.kind
        };

        let use_baked = self.baked_plate && !self.focused;
        if use_baked {
            let w_px = bounds.width.round().max(1.0) as u32;
            let h_px = bounds.height.round().max(1.0) as u32;
            let radius_tenths = (self.radius * 10.0).round() as u16;
            let params = effective_kind.shadow_params();
            let pad = params.map_or(0, |p| p.pad);
            let min_wide_w = params.map_or((self.radius.ceil() as u32 + 5) * 2, |p| {
                corner_inset_for(self.radius, p) * 2
            });

            let handle = if w_px > 240 && h_px > 44 && h_px <= 160 && w_px > min_wide_w {
                SHADOW_CACHE.with(|cache| {
                    cache.borrow_mut().get_or_build_wide(
                        w_px,
                        h_px,
                        radius_tenths,
                        effective_kind,
                        params,
                        true,
                    )
                })
            } else {
                let key = FullCacheKey {
                    w: w_px,
                    h: h_px,
                    radius_tenths,
                    kind: effective_kind,
                    parity: 0,
                    baked_plate: true,
                    crop_top: 0,
                    crop_bot: 0,
                };
                SHADOW_CACHE.with(|cache| cache.borrow_mut().get_or_build_full(key, params))
            };

            let img_bounds = Rectangle {
                x: (bounds.x.round() as i32 - pad as i32) as f32,
                y: (bounds.y.round() as i32 - pad as i32) as f32,
                width: (w_px + pad * 2) as f32,
                height: (h_px + pad * 2) as f32,
            };
            if self.opacity < 0.999 {
                // Disabled: the vector path keeps the plate opaque and fades only border and
                // shadow. An opaque SURFACE quad under the faded image gives the same result in
                // the same layer (quads render before images), so the layer structure, and with
                // it the damage, does not change when a control toggles enabled/disabled.
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: self.radius.into(),
                        },
                        shadow: Shadow::default(),
                    },
                    Background::Color(ThemeTokens::SURFACE),
                );
            }
            renderer.draw_image(
                adv_image::Image {
                    handle,
                    filter_method: adv_image::FilterMethod::Linear,
                    rotation: iced::Radians(0.0),
                    opacity: self.opacity,
                    snap: true,
                },
                img_bounds,
            );
            // iced_tiny_skia draws layer text strictly after layer images, so text-only children
            // render cleanly on top of the baked plate without opening a child layer.
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout.children().next().unwrap(),
                cursor,
                viewport,
            );
            return;
        }

        if let Some(params) = effective_kind.shadow_params() {
            let w_px = bounds.width.round().max(1.0) as u32;
            let h_px = bounds.height.round().max(1.0) as u32;
            let radius_tenths = (self.radius * 10.0).round() as u16;
            let c_inset = corner_inset_for(self.radius, params);

            // Use fixed-count 8-piece border ring (empty interior + baked 1px border!) for large
            // panels like the table card: eliminates both 807KB shadow blits AND 706k-px rounded
            // plate fill_path + stroke_path + extra clip_mask layer on every table damage rect.
            if w_px > 240
                && h_px > 160
                && w_px > c_inset * 2
                && h_px > c_inset * 2
                && !self.focused
                && self.opacity >= 0.999
            {
                let x0 = bounds.x.round();
                let y0 = bounds.y.round();
                // tiny-skia 0.11 draws one extra column when a pixmap starts at a negative x,
                // which would double-blend the corner's last column over the top/bottom strip.
                let crop_left = (params.pad as f32 - x0).max(0.0) as u32;
                let ring = SHADOW_CACHE.with(|cache| {
                    cache.borrow_mut().get_or_build_ring(
                        w_px,
                        h_px,
                        radius_tenths,
                        effective_kind,
                        params,
                        crop_left,
                    )
                });
                let pad = ring.pad as f32;
                let crop = ring.crop_left as f32;
                let cf = ring.corner_inset as f32;
                let corner_dim = (ring.pad + ring.corner_inset) as f32;
                let strip_thick = (ring.pad + 2) as f32;
                let mid_w = (w_px - ring.corner_inset * 2) as f32;
                let mid_h = (h_px - ring.corner_inset * 2) as f32;

                let draw_1x = |renderer: &mut iced::Renderer,
                               handle: adv_image::Handle,
                               x: f32,
                               y: f32,
                               w: f32,
                               h: f32| {
                    renderer.draw_image(
                        adv_image::Image {
                            handle,
                            filter_method: adv_image::FilterMethod::Linear,
                            rotation: iced::Radians(0.0),
                            opacity: self.opacity,
                            snap: true,
                        },
                        Rectangle {
                            x,
                            y,
                            width: w,
                            height: h,
                        },
                    );
                };

                let shadow_outer = Rectangle {
                    x: x0 - pad,
                    y: y0 - pad,
                    width: w_px as f32 + pad * 2.0,
                    height: h_px as f32 + pad * 2.0,
                };
                let shadow_layer_bounds =
                    shadow_outer.intersection(viewport).unwrap_or(Rectangle {
                        x: -10.0,
                        y: -10.0,
                        width: 1.0,
                        height: 1.0,
                    });

                renderer.with_layer(shadow_layer_bounds, |renderer| {
                    draw_1x(
                        renderer,
                        ring.tl,
                        x0 - pad + crop,
                        y0 - pad,
                        corner_dim - crop,
                        corner_dim,
                    );
                    draw_1x(
                        renderer,
                        ring.tr,
                        x0 + w_px as f32 - cf,
                        y0 - pad,
                        corner_dim,
                        corner_dim,
                    );
                    draw_1x(
                        renderer,
                        ring.bl,
                        x0 - pad + crop,
                        y0 + h_px as f32 - cf,
                        corner_dim - crop,
                        corner_dim,
                    );
                    draw_1x(
                        renderer,
                        ring.br,
                        x0 + w_px as f32 - cf,
                        y0 + h_px as f32 - cf,
                        corner_dim,
                        corner_dim,
                    );
                    draw_1x(
                        renderer,
                        ring.edges.top,
                        x0 + cf,
                        y0 - pad,
                        mid_w,
                        strip_thick,
                    );
                    draw_1x(
                        renderer,
                        ring.edges.bottom,
                        x0 + cf,
                        y0 + h_px as f32 - 2.0,
                        mid_w,
                        strip_thick,
                    );
                    draw_1x(
                        renderer,
                        ring.edges.left,
                        x0 - pad,
                        y0 + cf,
                        strip_thick,
                        mid_h,
                    );
                    draw_1x(
                        renderer,
                        ring.edges.right,
                        x0 + w_px as f32 - 2.0,
                        y0 + cf,
                        strip_thick,
                        mid_h,
                    );
                });

                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout.children().next().unwrap(),
                    cursor,
                    viewport,
                );
                return;
            } else if w_px > 240 && h_px > 44 && h_px <= 160 && w_px > c_inset * 2 {
                // Resizable wide controls (e.g. the 3 FillPortion source tabs): assemble 1:1
                // shadow via fast 1D memcpy from cached caps in a bounded 3-entry LRU so window
                // resize never evicts fixed buttons and cuts SDF rasterization from ~1ms to 0.02ms.
                let pad = params.pad;
                let handle = SHADOW_CACHE.with(|cache| {
                    cache.borrow_mut().get_or_build_wide(
                        w_px,
                        h_px,
                        radius_tenths,
                        effective_kind,
                        Some(params),
                        false,
                    )
                });
                let shadow_bounds = Rectangle {
                    x: (bounds.x.round() as i32 - pad as i32) as f32,
                    y: (bounds.y.round() as i32 - pad as i32) as f32,
                    width: (w_px + pad * 2) as f32,
                    height: (h_px + pad * 2) as f32,
                };
                renderer.draw_image(
                    adv_image::Image {
                        handle,
                        filter_method: adv_image::FilterMethod::Linear,
                        rotation: iced::Radians(0.0),
                        opacity: self.opacity,
                        snap: true,
                    },
                    shadow_bounds,
                );
            } else {
                let pad = params.pad;
                let uses_half_scale = w_px + pad * 2 > 500 || h_px + pad * 2 > 500;
                let raw_x = bounds.x.round() as i32 - pad as i32;
                let raw_y = bounds.y.round() as i32 - pad as i32;
                let extra_x = if uses_half_scale {
                    raw_x.rem_euclid(2) as u32
                } else {
                    0
                };
                let extra_y = if uses_half_scale {
                    raw_y.rem_euclid(2) as u32
                } else {
                    0
                };
                let parity = (extra_x as u8) | ((extra_y as u8) << 1);
                let key = FullCacheKey {
                    w: w_px,
                    h: h_px,
                    radius_tenths,
                    kind: effective_kind,
                    parity,
                    baked_plate: false,
                    crop_top: 0,
                    crop_bot: 0,
                };
                let handle = SHADOW_CACHE
                    .with(|cache| cache.borrow_mut().get_or_build_full(key, Some(params)));
                let shadow_bounds = Rectangle {
                    x: (raw_x - extra_x as i32) as f32,
                    y: (raw_y - extra_y as i32) as f32,
                    width: (w_px + pad * 2 + extra_x) as f32,
                    height: (h_px + pad * 2 + extra_y) as f32,
                };
                // Linear is free for 1:1 shadows at integer coordinates: tiny-skia drops to nearest
                // sampling on translate-only transforms, and keeps bilinear upscaling on HiDPI.
                let (filter_method, snap) = if uses_half_scale {
                    (adv_image::FilterMethod::Linear, false)
                } else {
                    (adv_image::FilterMethod::Linear, true)
                };
                renderer.draw_image(
                    adv_image::Image {
                        handle,
                        filter_method,
                        rotation: iced::Radians(0.0),
                        opacity: self.opacity,
                        snap,
                    },
                    shadow_bounds,
                );
            }

            // Render plate + content in a subsequent layer scoped strictly to this surface's
            // bounds so tiny-skia skips `adjust_clip_mask` (1.12MB clear) for every unrelated
            // damage rect while still drawing the plate STRICTLY ON TOP of the shadow image.
            let mut border_color = if self.focused {
                ThemeTokens::ACCENT
            } else {
                ThemeTokens::DIVIDER
            };
            border_color.a *= self.opacity;
            let expanded = Rectangle {
                x: bounds.x - 1.0,
                y: bounds.y - 1.0,
                width: bounds.width + 2.0,
                height: bounds.height + 2.0,
            };
            let layer_bounds = expanded.intersection(viewport).unwrap_or(Rectangle {
                x: -10.0,
                y: -10.0,
                width: 1.0,
                height: 1.0,
            });
            renderer.with_layer(layer_bounds, |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border {
                            color: border_color,
                            width: 1.0,
                            radius: self.radius.into(),
                        },
                        shadow: Shadow::default(),
                    },
                    Background::Color(ThemeTokens::SURFACE),
                );
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout.children().next().unwrap(),
                    cursor,
                    viewport,
                );
            });
        } else {
            let draw_inset = |renderer: &mut iced::Renderer| {
                // Exact 3-layer inset bevel from InsetSurface.qml
                let r = self.radius;
                let mut dark = ThemeTokens::INSET_DARK;
                dark.a *= self.opacity;
                let mut light = ThemeTokens::INSET_LIGHT;
                light.a *= self.opacity;

                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: r.into(),
                        },
                        shadow: Shadow::default(),
                    },
                    Background::Color(dark),
                );
                if bounds.width > 4.0 && bounds.height > 4.0 {
                    let mid = Rectangle {
                        x: bounds.x + 2.0,
                        y: bounds.y + 2.0,
                        width: bounds.width - 2.0,
                        height: bounds.height - 2.0,
                    };
                    renderer.fill_quad(
                        Quad {
                            bounds: mid,
                            border: Border {
                                color: Color::TRANSPARENT,
                                width: 0.0,
                                radius: (r - 1.0).max(0.0).into(),
                            },
                            shadow: Shadow::default(),
                        },
                        Background::Color(light),
                    );
                    let inner = Rectangle {
                        x: bounds.x + 3.0,
                        y: bounds.y + 3.0,
                        width: (bounds.width - 4.0).max(0.0),
                        height: (bounds.height - 4.0).max(0.0),
                    };
                    renderer.fill_quad(
                        Quad {
                            bounds: inner,
                            border: Border {
                                color: Color::TRANSPARENT,
                                width: 0.0,
                                radius: (r - 2.0).max(0.0).into(),
                            },
                            shadow: Shadow::default(),
                        },
                        Background::Color(ThemeTokens::SURFACE),
                    );
                }
                if self.focused {
                    renderer.fill_quad(
                        Quad {
                            bounds,
                            border: Border {
                                color: ThemeTokens::ACCENT,
                                width: 1.0,
                                radius: r.into(),
                            },
                            shadow: Shadow::default(),
                        },
                        Background::Color(Color::TRANSPARENT),
                    );
                }
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout.children().next().unwrap(),
                    cursor,
                    viewport,
                );
            };

            if self.stable_slot {
                // Keep parent-layer image index and subsequent layer indices invariant when
                // toggleable controls switch between RaisedSoft and Inset (e.g. Log, Source tabs).
                let placeholder = SHADOW_CACHE.with(|cache| cache.borrow().transparent_1x1.clone());
                renderer.draw_image(
                    adv_image::Image {
                        handle: placeholder,
                        filter_method: adv_image::FilterMethod::Linear,
                        rotation: iced::Radians(0.0),
                        opacity: 1.0,
                        snap: true,
                    },
                    Rectangle {
                        x: bounds.x.round(),
                        y: bounds.y.round(),
                        width: 1.0,
                        height: 1.0,
                    },
                );
                let expanded = Rectangle {
                    x: bounds.x - 1.0,
                    y: bounds.y - 1.0,
                    width: bounds.width + 2.0,
                    height: bounds.height + 2.0,
                };
                let layer_bounds = expanded.intersection(viewport).unwrap_or(Rectangle {
                    x: -10.0,
                    y: -10.0,
                    width: 1.0,
                    height: 1.0,
                });
                renderer.with_layer(layer_bounds, draw_inset);
            } else {
                draw_inset(renderer);
            }
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<NeuSurface<'a, Message>> for Element<'a, Message> {
    fn from(surface: NeuSurface<'a, Message>) -> Self {
        Self::new(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_rgba(handle: &adv_image::Handle) -> (u32, u32, &[u8]) {
        rgba_pixels(handle)
    }

    fn blit(dst: &mut [u8], dst_w: u32, dst_h: u32, handle: &adv_image::Handle, ox: u32, oy: u32) {
        let (sw, sh, src) = extract_rgba(handle);
        for y in 0..sh {
            assert!(oy + y < dst_h);
            for x in 0..sw {
                assert!(ox + x < dst_w);
                let si = ((y * sw + x) * 4) as usize;
                let di = (((oy + y) * dst_w + (ox + x)) * 4) as usize;
                assert_eq!(
                    &dst[di..di + 4],
                    &[0, 0, 0, 0],
                    "overlap at ({}, {})",
                    ox + x,
                    oy + y
                );
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }

    #[test]
    fn ring_shadow_8piece_is_pixel_exact_with_analytical_sdf() {
        let w = 300u32;
        let h = 200u32;
        let r = ThemeTokens::CARD_RADIUS;
        let p = NeuKind::RaisedStrong.shadow_params().unwrap();
        let pad = p.pad;
        let mut cache = ShadowCache::new(24, 2);
        let ring = cache.get_or_build_ring(w, h, (r * 10.0) as u16, NeuKind::RaisedStrong, p, 0);

        let full_w = w + pad * 2;
        let full_h = h + pad * 2;
        let mut composed = vec![0u8; (full_w * full_h * 4) as usize];
        let corner_dim = pad + ring.corner_inset;

        blit(&mut composed, full_w, full_h, &ring.tl, 0, 0);
        blit(
            &mut composed,
            full_w,
            full_h,
            &ring.tr,
            full_w - corner_dim,
            0,
        );
        blit(
            &mut composed,
            full_w,
            full_h,
            &ring.bl,
            0,
            full_h - corner_dim,
        );
        blit(
            &mut composed,
            full_w,
            full_h,
            &ring.br,
            full_w - corner_dim,
            full_h - corner_dim,
        );
        blit(
            &mut composed,
            full_w,
            full_h,
            &ring.edges.top,
            corner_dim,
            0,
        );
        blit(
            &mut composed,
            full_w,
            full_h,
            &ring.edges.bottom,
            corner_dim,
            pad + h - 2,
        );
        blit(
            &mut composed,
            full_w,
            full_h,
            &ring.edges.left,
            0,
            corner_dim,
        );
        blit(
            &mut composed,
            full_w,
            full_h,
            &ring.edges.right,
            pad + w - 2,
            corner_dim,
        );

        let reference = rasterize_ring_region(w, h, r, p, 0, 0, full_w, full_h);
        let (_, _, ref_px) = extract_rgba(&reference);
        let max_diff = composed
            .iter()
            .zip(ref_px.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 1,
            "8-piece ring shadow differed by {max_diff}/255"
        );
    }

    #[test]
    fn left_cropped_ring_corners_keep_remaining_columns() {
        let r = ThemeTokens::CARD_RADIUS;
        let p = NeuKind::RaisedStrong.shadow_params().unwrap();
        let mut cache = ShadowCache::new(24, 2);
        let rt = (r * 10.0) as u16;
        let full = cache.get_or_build_ring(300, 200, rt, NeuKind::RaisedStrong, p, 0);
        let cropped = cache.get_or_build_ring(300, 200, rt, NeuKind::RaisedStrong, p, 4);
        assert_eq!(cropped.crop_left, 4);
        for (a, b) in [(&full.tl, &cropped.tl), (&full.bl, &cropped.bl)] {
            let (fw, fh, fpx) = extract_rgba(a);
            let (cw, ch, cpx) = extract_rgba(b);
            assert_eq!((cw, ch), (fw - 4, fh));
            for y in 0..fh as usize {
                let frow = &fpx[(y * fw as usize + 4) * 4..(y + 1) * fw as usize * 4];
                let crow = &cpx[y * cw as usize * 4..(y + 1) * cw as usize * 4];
                assert_eq!(frow, crow);
            }
        }
    }

    #[test]
    fn wide_caps_cache_stays_bounded_across_heights() {
        let r = ThemeTokens::CONTROL_RADIUS;
        let p = NeuKind::RaisedSoft.shadow_params().unwrap();
        let mut cache = ShadowCache::new(24, 2);
        for h in 45..=160u32 {
            let _ = cache.get_or_build_wide(
                600,
                h,
                (r * 10.0) as u16,
                NeuKind::RaisedSoft,
                Some(p),
                false,
            );
        }
        assert!(cache.wide_caps.len() <= cache.max_wide_entries);
        assert!(cache.wide_map.len() <= cache.max_wide_entries);
    }

    #[test]
    fn wide_hslice_shadow_is_pixel_exact_with_analytical_sdf() {
        let w = 432u32;
        let h = 62u32;
        let r = ThemeTokens::CONTROL_RADIUS;
        let p = NeuKind::RaisedSoft.shadow_params().unwrap();
        let mut cache = ShadowCache::new(24, 2);
        let wide =
            cache.get_or_build_wide(w, h, (r * 10.0) as u16, NeuKind::RaisedSoft, Some(p), false);
        let reference = rasterize_dual_shadow(w, h, r, 0, p, false, 0, 0);
        let (ww, wh, w_px) = extract_rgba(&wide);
        let (rw, rh, r_px) = extract_rgba(&reference);
        assert_eq!((ww, wh), (rw, rh));
        let max_premul_diff = w_px
            .as_chunks::<4>()
            .0
            .iter()
            .zip(r_px.as_chunks::<4>().0.iter())
            .map(|(a, b)| {
                let da = a[3].abs_diff(b[3]);
                let pr_a = (u16::from(a[0]) * u16::from(a[3]) + 127) / 255;
                let pr_b = (u16::from(b[0]) * u16::from(b[3]) + 127) / 255;
                da.max(pr_a.abs_diff(pr_b) as u8)
            })
            .max()
            .unwrap_or(0);
        assert!(
            max_premul_diff <= 1,
            "wide h-slice shadow premultiplied diff was {max_premul_diff}/255"
        );
    }

    #[test]
    fn wide_hslice_baked_plate_and_inset_match_full_raster() {
        let w = 433u32;
        let h = 62u32;
        let r = ThemeTokens::CONTROL_RADIUS;
        let p = NeuKind::RaisedSoft.shadow_params().unwrap();
        let mut cache = ShadowCache::new(24, 2);

        let wide_plate =
            cache.get_or_build_wide(w, h, (r * 10.0) as u16, NeuKind::RaisedSoft, Some(p), true);
        let ref_plate = rasterize_dual_shadow(w, h, r, 0, p, true, 0, 0);
        let (_, _, wp) = extract_rgba(&wide_plate);
        let (_, _, rp) = extract_rgba(&ref_plate);
        let max_premul_diff = |a_px: &[u8], b_px: &[u8]| -> u8 {
            a_px.as_chunks::<4>()
                .0
                .iter()
                .zip(b_px.as_chunks::<4>().0.iter())
                .map(|(a, b)| {
                    let da = a[3].abs_diff(b[3]);
                    let pr_a = (u16::from(a[0]) * u16::from(a[3]) + 127) / 255;
                    let pr_b = (u16::from(b[0]) * u16::from(b[3]) + 127) / 255;
                    da.max(pr_a.abs_diff(pr_b) as u8)
                })
                .max()
                .unwrap_or(0)
        };
        let max_diff_plate = max_premul_diff(wp, rp);
        assert!(
            max_diff_plate <= 1,
            "wide baked plate premultiplied diff was {max_diff_plate}/255"
        );

        let wide_inset =
            cache.get_or_build_wide(w, h, (r * 10.0) as u16, NeuKind::Inset, None, true);
        let ref_inset = rasterize_inset_surface(w, h, r);
        let (_, _, wi) = extract_rgba(&wide_inset);
        let (_, _, ri) = extract_rgba(&ref_inset);
        let max_diff_inset = max_premul_diff(wi, ri);
        assert!(
            max_diff_inset <= 1,
            "wide baked inset premultiplied diff was {max_diff_inset}/255"
        );
    }
}

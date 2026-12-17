use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GeometryError {
    #[error("invalid dimensions: desktop={desktop_w}x{desktop_h}, logical={logical_w}x{logical_h}")]
    InvalidDimensions {
        desktop_w: u32,
        desktop_h: u32,
        logical_w: u32,
        logical_h: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportLayout {
    pub desktop_w: u32,
    pub desktop_h: u32,
    pub video_w: u32,
    pub video_h: u32,
    pub origin_x: u32,
    pub origin_y: u32,
}

pub fn gcd_u32(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a.max(1)
}

pub fn lcm_u32(a: u32, b: u32) -> u32 {
    let a = a.max(1);
    let b = b.max(1);
    (a / gcd_u32(a, b)).saturating_mul(b)
}

fn round_nearest_aligned(val: u32, align: u32, max_aligned: u32) -> u32 {
    let rounded = ((val.saturating_add(align / 2)) / align) * align;
    rounded.max(align).min(max_aligned)
}

/// Computes the centered, macroblock-aligned (minimum 16px) video surface rectangle
/// inside the client's desktop canvas `(desktop_w, desktop_h)` while preserving the
/// Android display's native aspect ratio `(logical_w : logical_h)`.
pub fn compute_viewport(
    desktop_w: u32,
    desktop_h: u32,
    logical_w: u32,
    logical_h: u32,
    max_long_edge: u32,
    encoder_align_w: u32,
    encoder_align_h: u32,
) -> Result<ViewportLayout, GeometryError> {
    let align_w = lcm_u32(encoder_align_w.max(1), 16);
    let align_h = lcm_u32(encoder_align_h.max(1), 16);

    if desktop_w < align_w || desktop_h < align_h || logical_w == 0 || logical_h == 0 {
        return Err(GeometryError::InvalidDimensions {
            desktop_w,
            desktop_h,
            logical_w,
            logical_h,
        });
    }

    let max_desk_w = (desktop_w / align_w) * align_w;
    let max_desk_h = (desktop_h / align_h) * align_h;
    let box_w = (desktop_w.min(max_long_edge.max(align_w)) / align_w) * align_w;
    let box_h = (desktop_h.min(max_long_edge.max(align_h)) / align_h) * align_h;

    let lhs = (box_w as u64) * (logical_h as u64);
    let rhs = (box_h as u64) * (logical_w as u64);

    // If the bounding box already matches the phone's aspect ratio within one alignment block,
    // snap cleanly to `(box_w, box_h)` so custom phone-proportioned `.rdp` windows have zero margins.
    let diff = lhs.abs_diff(rhs);
    let tolerance = (align_w.max(align_h) as u64) * (logical_w.max(logical_h) as u64);
    let (video_w, video_h) = if diff <= tolerance {
        (
            box_w.max(align_w).min(max_desk_w),
            box_h.max(align_h).min(max_desk_h),
        )
    } else if lhs <= rhs {
        let w = box_w.max(align_w);
        let raw_h = (((w as u64) * (logical_h as u64)) / (logical_w as u64)) as u32;
        let h = round_nearest_aligned(raw_h, align_h, box_h);
        (w.min(max_desk_w), h.min(max_desk_h))
    } else {
        let h = box_h.max(align_h);
        let raw_w = (((h as u64) * (logical_w as u64)) / (logical_h as u64)) as u32;
        let w = round_nearest_aligned(raw_w, align_w, box_w);
        (w.min(max_desk_w), h.min(max_desk_h))
    };

    let origin_x = (desktop_w - video_w) / 2;
    let origin_y = (desktop_h - video_h) / 2;

    Ok(ViewportLayout {
        desktop_w,
        desktop_h,
        video_w,
        video_h,
        origin_x,
        origin_y,
    })
}

/// Computes the exact 1px-precision aspect-fitted projection rectangle that Android's
/// `LogicalDisplay.configureDisplayLocked` / `SurfaceFlinger` uses when mirroring a
/// `(logical_w, logical_h)` display onto a `(surface_w, surface_h)` `VirtualDisplay` surface.
pub fn compute_surfaceflinger_projection(
    surface_w: u32,
    surface_h: u32,
    logical_w: u32,
    logical_h: u32,
) -> ViewportLayout {
    let sw = surface_w.max(1);
    let sh = surface_h.max(1);
    let lw = logical_w.max(1);
    let lh = logical_h.max(1);

    let (proj_w, proj_h) = if (sw as u64) * (lh as u64) < (sh as u64) * (lw as u64) {
        let h = (((sw as u64) * (lh as u64)) / (lw as u64)).max(1) as u32;
        (sw, h.min(sh))
    } else {
        let w = (((sh as u64) * (lw as u64)) / (lh as u64)).max(1) as u32;
        (w.min(sw), sh)
    };

    ViewportLayout {
        desktop_w: sw,
        desktop_h: sh,
        video_w: proj_w,
        video_h: proj_h,
        origin_x: (sw - proj_w) / 2,
        origin_y: (sh - proj_h) / 2,
    }
}

/// Scales a requested desktop canvas `(req_w, req_h)` (preserving its aspect ratio) so that
/// both dimensions are macroblock-aligned (`lcm(align, 16)`), `<= max_edge`, and within the
/// H.264 encoder's macroblock budget `<= max_macroblocks`.
pub fn fit_aligned_canvas(
    req_w: u32,
    req_h: u32,
    max_edge: u32,
    max_macroblocks: u32,
    encoder_align_w: u32,
    encoder_align_h: u32,
) -> (u32, u32) {
    let align_w = lcm_u32(encoder_align_w.max(1), 16);
    let align_h = lcm_u32(encoder_align_h.max(1), 16);
    let max_edge = max_edge.max(256);
    let max_px = (max_macroblocks.max(256) as u64) * 256;

    let mut w = req_w.max(256) as f64;
    let mut h = req_h.max(256) as f64;

    let edge_scale = ((max_edge as f64) / w).min((max_edge as f64) / h).min(1.0);
    w *= edge_scale;
    h *= edge_scale;

    let area = w * h;
    if area > (max_px as f64) {
        let area_scale = ((max_px as f64) / area).sqrt();
        w *= area_scale;
        h *= area_scale;
    }

    let mut aw = (((w as u32) / align_w) * align_w).max(align_w.max(256));
    let mut ah = (((h as u32) / align_h) * align_h).max(align_h.max(256));

    while ((aw / 16) * (ah / 16)) > max_macroblocks && aw > 256 && ah > 256 {
        if aw >= ah {
            aw = (aw - align_w).max(256);
        } else {
            ah = (ah - align_h).max(256);
        }
    }
    (aw, ah)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_oneplus_8_pro_portrait_in_1080p_canvas_with_16px_alignment() {
        let vp = compute_viewport(1920, 1080, 1440, 3168, 1920, 8, 8).unwrap();
        assert_eq!(vp.video_w % 16, 0);
        assert_eq!(vp.video_h % 16, 0);
        assert_eq!(vp.video_h, 1072);
        // 1072 * 1440 / 3168 = 487.27 -> nearest 16-multiple is 480 (diff 7.27 vs 8.73)
        assert_eq!(vp.video_w, 480);
        assert_eq!(vp.origin_x, 720);
        assert_eq!(vp.origin_y, 4);
    }

    #[test]
    fn fits_oneplus_8_pro_landscape_in_1080p_canvas() {
        let vp = compute_viewport(1920, 1080, 3168, 1440, 1920, 16, 16).unwrap();
        assert_eq!(vp.video_w, 1920);
        // 1920 * 1440 / 3168 = 872.7 -> nearest 16-multiple is 880 (or 864 within 16px)
        assert_eq!(vp.video_h, 880);
        assert_eq!(vp.origin_x, 0);
        assert_eq!(vp.origin_y, 100);
    }

    #[test]
    fn zero_margins_when_client_canvas_matches_aligned_video() {
        for width in [864, 880] {
            let vp = compute_viewport(width, 1920, 1440, 3168, 1920, 16, 16).unwrap();
            assert_eq!(vp.video_w, width);
            assert_eq!(vp.video_h, 1920);
            assert_eq!(vp.origin_x, 0);
            assert_eq!(vp.origin_y, 0);
        }
    }
}

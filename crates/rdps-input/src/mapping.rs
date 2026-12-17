use rdps_gfx::ViewportLayout;

/// Maps client desktop pointer coordinates `(mx, my)` into Android display 0 logical coordinates.
///
/// - When `ignore_outside` is true (e.g. mouse button clicks), events outside the centered video
///   rectangle `[origin_x..origin_x+video_w, origin_y..origin_y+video_h)` return `None`.
/// - When `ignore_outside` is false (e.g. hover/drag movement), coordinates are clamped to the
///   nearest edge of the video surface.
pub fn map_client_pointer(
    mx: i32,
    my: i32,
    vp: ViewportLayout,
    logical_w: u32,
    logical_h: u32,
    ignore_outside: bool,
) -> Option<(i32, i32)> {
    if vp.video_w == 0 || vp.video_h == 0 || logical_w == 0 || logical_h == 0 {
        return None;
    }

    let rel_x = mx - (vp.origin_x as i32);
    let rel_y = my - (vp.origin_y as i32);
    let max_vx = (vp.video_w as i32) - 1;
    let max_vy = (vp.video_h as i32) - 1;

    if ignore_outside && (rel_x < 0 || rel_x > max_vx || rel_y < 0 || rel_y > max_vy) {
        return None;
    }

    let clamped_x = rel_x.clamp(0, max_vx) as u64;
    let clamped_y = rel_y.clamp(0, max_vy) as u64;

    let lx =
        ((clamped_x * (logical_w as u64)) / (vp.video_w as u64)).min((logical_w - 1) as u64) as i32;
    let ly =
        ((clamped_y * (logical_h as u64)) / (vp.video_h as u64)).min((logical_h - 1) as u64) as i32;

    Some((lx, ly))
}

/// Converts rotated Android logical coordinates `(lx, ly)` back to the unrotated physical portrait
/// touchscreen axes `(0..phys_w, 0..phys_h)` for `/dev/uinput` `INPUT_PROP_DIRECT` devices.
///
/// Android `Surface.ROTATION_*` values:
/// - `0`: 0 deg (portrait: logical = phys_w x phys_h)
/// - `1`: 90 deg CCW (landscape: logical = phys_h x phys_w)
/// - `2`: 180 deg (inverted portrait: logical = phys_w x phys_h)
/// - `3`: 270 deg CCW (seascape: logical = phys_h x phys_w)
pub fn logical_to_physical_portrait(
    lx: i32,
    ly: i32,
    rotation: i32,
    phys_w: u32,
    phys_h: u32,
) -> (i32, i32) {
    let max_pw = (phys_w.saturating_sub(1)) as i32;
    let max_ph = (phys_h.saturating_sub(1)) as i32;

    let (px, py) = match rotation & 3 {
        0 => (lx, ly),
        1 => (max_pw - ly, lx),
        2 => (max_pw - lx, max_ph - ly),
        _ => (ly, max_ph - lx),
    };

    (px.clamp(0, max_pw), py.clamp(0, max_ph))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rdps_gfx::compute_viewport;

    #[test]
    fn ignores_letterbox_clicks_and_maps_interior_accurately() {
        let vp = compute_viewport(1920, 1080, 1080, 2400, 1920, 16, 16).unwrap();
        // Left black bar click ignored
        assert_eq!(map_client_pointer(10, 500, vp, 1080, 2400, true), None);
        // Hover clamps to left edge x=0
        let (hx, _) = map_client_pointer(10, 500, vp, 1080, 2400, false).unwrap();
        assert_eq!(hx, 0);

        // Top-left of video surface -> (0, 0)
        assert_eq!(
            map_client_pointer(vp.origin_x as i32, vp.origin_y as i32, vp, 1080, 2400, true),
            Some((0, 0))
        );
    }

    #[test]
    fn inverse_rotation_maps_corners_to_physical_panel() {
        // 1080x2400 physical panel rotated 90 deg CCW -> logical is 2400x1080
        // Logical top-left (0, 0) in 90 deg CCW corresponds to physical top-right (1079, 0)
        assert_eq!(logical_to_physical_portrait(0, 0, 1, 1080, 2400), (1079, 0));
        // Logical bottom-right (2399, 1079) -> physical bottom-left (0, 2399)
        assert_eq!(
            logical_to_physical_portrait(2399, 1079, 1, 1080, 2400),
            (0, 2399)
        );
    }
}

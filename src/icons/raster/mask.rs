//! Pure alpha masks and separable blur, dilation, erosion, offset, and mirror helpers.

pub(super) fn fade_alpha(alpha: u8, intensity: u8, opacity: u8) -> u8 {
    let strength = u32::from(intensity) * 2;
    let value = u32::from(alpha) * strength * u32::from(opacity);
    u8::try_from(((value + 5_000) / 10_000).min(255)).unwrap_or(255)
}

pub(super) fn reach(min_dim: u32, spread: u8, intensity: u8) -> u32 {
    if spread == 0 || intensity == 0 {
        return 0;
    }
    let base = (u64::from(min_dim) * u64::from(spread) + 50) / 100;
    let scaled = (base * u64::from(intensity) * 2 + 50) / 100;
    u32::try_from(scaled.max(1).min(u64::from(min_dim))).unwrap_or(0)
}

pub(super) fn offset_int(distance: u32) -> i32 {
    i32::try_from(distance).unwrap_or(i32::MAX)
}

pub(super) fn pixel_count(width: u32, height: u32) -> Option<usize> {
    usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)
}

pub(super) fn index(x: u32, y: u32, width: u32, height: u32) -> Option<usize> {
    if x >= width || y >= height {
        return None;
    }
    usize::try_from(y).ok()?.checked_mul(usize::try_from(width).ok()?)?.checked_add(usize::try_from(x).ok()?)
}

pub(super) fn sample(alpha: &[u8], width: u32, height: u32, x: i32, y: i32) -> u8 {
    let Ok(x) = u32::try_from(x) else { return 0 };
    let Ok(y) = u32::try_from(y) else { return 0 };
    index(x, y, width, height).and_then(|index| alpha.get(index).copied()).unwrap_or(0)
}

pub(super) fn offset_alpha(alpha: &[u8], width: u32, height: u32, dx: i32, dy: i32) -> Vec<u8> {
    let Some(len) = pixel_count(width, height) else { return Vec::new() };
    if dx == 0 && dy == 0 {
        return alpha.to_vec();
    }
    let mut output = vec![0_u8; len];
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let xi = i32::try_from(x).unwrap_or(0) - dx;
            let yi = i32::try_from(y).unwrap_or(0) - dy;
            if let Some(slot) = output.get_mut(index) {
                *slot = sample(alpha, width, height, xi, yi);
            }
        }
    }
    output
}

pub(super) fn blur_alpha(alpha: &[u8], width: u32, height: u32, radius: u32) -> Vec<u8> {
    let Some(len) = pixel_count(width, height) else { return Vec::new() };
    if radius == 0 {
        return alpha.to_vec();
    }
    let radius = radius.min(width.max(height));
    let window = radius.saturating_mul(2).saturating_add(1);
    let mut horizontal = vec![0_u8; len];
    for y in 0..height {
        for x in 0..width {
            let left = x.saturating_sub(radius);
            let right = x.saturating_add(radius).min(width.saturating_sub(1));
            let mut sum = 0_u32;
            for sample_x in left..=right {
                sum = sum.saturating_add(u32::from(sample(alpha, width, height, offset_int(sample_x), offset_int(y))));
            }
            if let Some(index) = index(x, y, width, height)
                && let Some(slot) = horizontal.get_mut(index)
            {
                *slot = u8::try_from((sum + window / 2) / window).unwrap_or(0);
            }
        }
    }
    let mut output = vec![0_u8; len];
    for y in 0..height {
        let top = y.saturating_sub(radius);
        let bottom = y.saturating_add(radius).min(height.saturating_sub(1));
        for x in 0..width {
            let mut sum = 0_u32;
            for sample_y in top..=bottom {
                sum = sum.saturating_add(u32::from(sample(
                    &horizontal,
                    width,
                    height,
                    offset_int(x),
                    offset_int(sample_y),
                )));
            }
            if let Some(index) = index(x, y, width, height)
                && let Some(slot) = output.get_mut(index)
            {
                *slot = u8::try_from((sum + window / 2) / window).unwrap_or(0);
            }
        }
    }
    output
}

pub(super) fn max_filter_alpha(alpha: &[u8], width: u32, height: u32, radius: u32) -> Vec<u8> {
    let Some(len) = pixel_count(width, height) else { return Vec::new() };
    if radius == 0 {
        return alpha.to_vec();
    }
    let radius = radius.min(width.max(height));
    let mut horizontal = vec![0_u8; len];
    for y in 0..height {
        for x in 0..width {
            let left = x.saturating_sub(radius);
            let right = x.saturating_add(radius).min(width.saturating_sub(1));
            let mut best = 0_u8;
            for sample_x in left..=right {
                best = best.max(sample(alpha, width, height, offset_int(sample_x), offset_int(y)));
            }
            if let Some(index) = index(x, y, width, height)
                && let Some(slot) = horizontal.get_mut(index)
            {
                *slot = best;
            }
        }
    }
    let mut output = vec![0_u8; len];
    for y in 0..height {
        let top = y.saturating_sub(radius);
        let bottom = y.saturating_add(radius).min(height.saturating_sub(1));
        for x in 0..width {
            let mut best = 0_u8;
            for sample_y in top..=bottom {
                best = best.max(sample(&horizontal, width, height, offset_int(x), offset_int(sample_y)));
            }
            if let Some(index) = index(x, y, width, height)
                && let Some(slot) = output.get_mut(index)
            {
                *slot = best;
            }
        }
    }
    output
}

pub(super) fn min_filter_alpha(alpha: &[u8], width: u32, height: u32, radius: u32) -> Vec<u8> {
    let Some(len) = pixel_count(width, height) else { return Vec::new() };
    if radius == 0 {
        return alpha.to_vec();
    }
    let radius = radius.min(width.max(height));
    let mut horizontal = vec![0_u8; len];
    for y in 0..height {
        for x in 0..width {
            let left = i32::try_from(x).unwrap_or(0) - offset_int(radius);
            let right = i32::try_from(x).unwrap_or(0) + offset_int(radius);
            let mut best = 255_u8;
            for sample_x in left..=right {
                let value = if sample_x < 0 || u32::try_from(sample_x).is_ok_and(|value| value >= width) {
                    0
                } else {
                    sample(alpha, width, height, sample_x, i32::try_from(y).unwrap_or(0))
                };
                best = best.min(value);
            }
            if let Some(index) = index(x, y, width, height)
                && let Some(slot) = horizontal.get_mut(index)
            {
                *slot = best;
            }
        }
    }
    let mut output = vec![0_u8; len];
    for y in 0..height {
        let top = i32::try_from(y).unwrap_or(0) - offset_int(radius);
        let bottom = i32::try_from(y).unwrap_or(0) + offset_int(radius);
        for x in 0..width {
            let mut best = 255_u8;
            for sample_y in top..=bottom {
                let value = if sample_y < 0 || u32::try_from(sample_y).is_ok_and(|value| value >= height) {
                    0
                } else {
                    sample(&horizontal, width, height, i32::try_from(x).unwrap_or(0), sample_y)
                };
                best = best.min(value);
            }
            if let Some(index) = index(x, y, width, height)
                && let Some(slot) = output.get_mut(index)
            {
                *slot = best;
            }
        }
    }
    output
}

pub(super) fn subtract_alpha(alpha: &[u8], base: &[u8]) -> Vec<u8> {
    alpha.iter().zip(base).map(|(value, base)| value.saturating_sub(*base)).collect()
}

pub(super) fn mirror_alpha(alpha: &[u8], width: u32, height: u32, vertical: bool) -> Vec<u8> {
    let Some(len) = pixel_count(width, height) else { return Vec::new() };
    let mut output = vec![0_u8; len];
    for y in 0..height {
        for x in 0..width {
            let Some(destination) = index(x, y, width, height) else { continue };
            let source_x = if vertical { x } else { width.saturating_sub(1).saturating_sub(x) };
            let source_y = if vertical { height.saturating_sub(1).saturating_sub(y) } else { y };
            if let Some(value) = index(source_x, source_y, width, height).and_then(|source| alpha.get(source).copied())
                && let Some(slot) = output.get_mut(destination)
            {
                *slot = value;
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::{blur_alpha, max_filter_alpha, min_filter_alpha, mirror_alpha, offset_alpha, reach, subtract_alpha};

    #[test]
    fn alpha_helpers_blur_dilate_erode_and_offset_without_panics() {
        let alpha = vec![0, 0, 0, 0, 255, 0, 0, 0, 0];
        assert_eq!(blur_alpha(&alpha, 3, 3, 1).len(), 9);
        let dilated = max_filter_alpha(&alpha, 3, 3, 1);
        assert_eq!(dilated[1], 255);
        let block = vec![255_u8; 25];
        let eroded = min_filter_alpha(&block, 5, 5, 1);
        assert_eq!(eroded[12], 255);
        assert_eq!(eroded[0], 0);
        assert_eq!(subtract_alpha(&dilated, &alpha)[0], 255);
        let offset = offset_alpha(&alpha, 3, 3, 1, 0);
        assert_eq!(offset[5], 255);
        let mirrored = mirror_alpha(&alpha, 3, 3, true);
        assert_eq!(mirrored[4], 255);
        let mut centred = vec![0_u8; 25];
        centred[6] = 255;
        assert_eq!(mirror_alpha(&centred, 5, 5, true)[16], 255);
        assert_eq!(reach(32, 30, 50), 10);
        assert_eq!(reach(32, 0, 50), 0);
        assert_eq!(reach(32, 30, 0), 0);
        assert!(reach(32, 100, 100) <= 32);
        assert_eq!(blur_alpha(&alpha, 0, 3, 2).len(), 0, "zero width is safe");
        assert_eq!(offset_alpha(&alpha, 3, 3, 100, -100).len(), 9);
    }
}

//! Procedural document and extension-badge path geometry.

use super::super::FileCategory;
use super::pixel_float;
use tiny_skia::Rect;

pub(super) fn document_path(width: u32, height: u32) -> Option<tiny_skia::Path> {
    let left = width / 8;
    let right = (width.saturating_mul(3) / 4).max(left.saturating_add(1));
    let top = height / 12;
    let bottom = (height.saturating_mul(11) / 12).max(top.saturating_add(1));
    if right <= left || bottom <= top {
        return None;
    }
    let fold = (right.saturating_sub(left) / 3).min((bottom.saturating_sub(top)) / 4).max(1);
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(pixel_float(left), pixel_float(top));
    builder.line_to(pixel_float(right.saturating_sub(fold)), pixel_float(top));
    builder.line_to(pixel_float(right.saturating_sub(fold)), pixel_float(top.saturating_add(fold)));
    builder.line_to(pixel_float(right), pixel_float(top.saturating_add(fold)));
    builder.line_to(pixel_float(right), pixel_float(bottom));
    builder.line_to(pixel_float(left), pixel_float(bottom));
    builder.close();
    builder.finish()
}

pub(super) fn badge_rect(width: u32, height: u32) -> Option<BadgeRect> {
    if width < 12 || height < 12 {
        return None;
    }
    let left = width / 2;
    let top = height.saturating_mul(3) / 5;
    let right = width.saturating_sub(1);
    let bottom = height.saturating_sub(1);
    if right <= left || bottom <= top {
        return None;
    }
    Some(BadgeRect { left, top, right, bottom })
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BadgeRect {
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) right: u32,
    pub(super) bottom: u32,
}

impl BadgeRect {
    pub(super) fn width(self) -> u32 {
        self.right.saturating_sub(self.left)
    }

    pub(super) fn height(self) -> u32 {
        self.bottom.saturating_sub(self.top)
    }

    pub(super) fn to_rect(self) -> Option<Rect> {
        Rect::from_ltrb(
            pixel_float(self.left),
            pixel_float(self.top),
            pixel_float(self.right),
            pixel_float(self.bottom),
        )
    }
}

pub(super) fn badge_path(category: FileCategory, badge: BadgeRect) -> Option<tiny_skia::Path> {
    match category {
        FileCategory::Image | FileCategory::Video | FileCategory::Audio => {
            let radius = pixel_float(badge.width().min(badge.height())) / 2.0;
            let center_x = pixel_float(badge.left.saturating_add(badge.width() / 2));
            let center_y = pixel_float(badge.top.saturating_add(badge.height() / 2));
            tiny_skia::PathBuilder::from_circle(center_x, center_y, radius)
        }
        FileCategory::Archive | FileCategory::Package => {
            let center_x = pixel_float(badge.left.saturating_add(badge.width() / 2));
            let center_y = pixel_float(badge.top.saturating_add(badge.height() / 2));
            let radius = pixel_float(badge.width().min(badge.height())) / 2.0;
            let points = (0_u16..6)
                .map(|index| {
                    let angle = -std::f32::consts::FRAC_PI_2 + f32::from(index) * std::f32::consts::PI / 3.0;
                    (center_x + radius * angle.cos(), center_y + radius * angle.sin())
                })
                .collect::<Vec<_>>();
            polygon_path(&points)
        }
        FileCategory::Font | FileCategory::Executable => {
            let left = pixel_float(badge.left);
            let top = pixel_float(badge.top);
            let right = pixel_float(badge.right);
            let bottom = pixel_float(badge.bottom);
            let center_x = left.midpoint(right);
            let center_y = top.midpoint(bottom);
            polygon_path(&[(center_x, top), (right, center_y), (center_x, bottom), (left, center_y)])
        }
        FileCategory::Code | FileCategory::Config => badge.to_rect().map(tiny_skia::PathBuilder::from_rect),
        _ => rounded_badge_path(badge),
    }
}

fn rounded_badge_path(badge: BadgeRect) -> Option<tiny_skia::Path> {
    let rect = badge.to_rect()?;
    let radius = pixel_float(badge.width().min(badge.height())) * 0.2;
    let left = rect.left();
    let top = rect.top();
    let right = rect.right();
    let bottom = rect.bottom();
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(left + radius, top);
    builder.line_to(right - radius, top);
    builder.quad_to(right, top, right, top + radius);
    builder.line_to(right, bottom - radius);
    builder.quad_to(right, bottom, right - radius, bottom);
    builder.line_to(left + radius, bottom);
    builder.quad_to(left, bottom, left, bottom - radius);
    builder.line_to(left, top + radius);
    builder.quad_to(left, top, left + radius, top);
    builder.close();
    builder.finish()
}

fn polygon_path(points: &[(f32, f32)]) -> Option<tiny_skia::Path> {
    let (first, remaining) = points.split_first()?;
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(first.0, first.1);
    for (x, y) in remaining {
        builder.line_to(*x, *y);
    }
    builder.close();
    builder.finish()
}

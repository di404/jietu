//! 工具栏等处用的小图标。macOS 上用 SF Symbols，与系统风格一致；其他平台用简单的矢量图形代替。

use egui::{Color32, Painter, Pos2, Rect, TextureHandle, Vec2};

#[derive(Clone)]
struct Cached(Option<(TextureHandle, Vec2)>);

/// 取一个图标的纹理和尺寸（点）。按名称、字号和屏幕缩放缓存在 egui 上下文里。
fn texture(ctx: &egui::Context, name: &str, size: f32) -> Option<(TextureHandle, Vec2)> {
    let scale = ctx.pixels_per_point();
    let id = egui::Id::new(("icon", name, size.to_bits(), scale.to_bits()));
    if let Some(c) = ctx.data(|d| d.get_temp::<Cached>(id)) {
        return c.0;
    }
    let made = crate::platform::symbol_image(name, size as f64, scale as f64).map(|(w, h, rgba)| {
        let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
        let tex = ctx.load_texture(format!("icon-{name}"), img, egui::TextureOptions::LINEAR);
        (tex, Vec2::new(w as f32 / scale, h as f32 / scale))
    });
    ctx.data_mut(|d| d.insert_temp(id, Cached(made.clone())));
    made
}

/// 以 `center` 为中心画一个图标，位置对齐到像素
pub fn draw(painter: &Painter, name: &str, size: f32, center: Pos2, color: Color32) {
    if let Some((tex, s)) = texture(painter.ctx(), name, size) {
        let min = egui::emath::GuiRounding::round_to_pixels(center - s / 2.0, painter.pixels_per_point());
        let rect = Rect::from_min_size(min, s);
        painter.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), color);
    } else {
        fallback(painter, name, size, center, color);
    }
}

/// 没有 SF Symbols 时用线条画个近似的图形
fn fallback(p: &Painter, name: &str, size: f32, c: Pos2, color: Color32) {
    use egui::{Shape, Stroke};
    let s = size * 0.5;
    let st = Stroke::new(1.4, color);
    let r = Rect::from_center_size(c, Vec2::splat(size));
    match name {
        "rectangle" => {
            p.rect_stroke(Rect::from_center_size(c, Vec2::new(size, size * 0.72)), 2.0, st, egui::StrokeKind::Middle);
        }
        "circle" => {
            p.circle_stroke(c, s, st);
        }
        "arrow.up.right" | "arrow.uturn.backward" | "square.and.arrow.down" => {
            p.line_segment([r.left_bottom() + Vec2::new(2.0, -2.0), r.right_top() + Vec2::new(-2.0, 2.0)], st);
            p.line_segment([r.right_top() + Vec2::new(-2.0, 2.0), r.right_top() + Vec2::new(-8.0, 2.0)], st);
            p.line_segment([r.right_top() + Vec2::new(-2.0, 2.0), r.right_top() + Vec2::new(-2.0, 8.0)], st);
        }
        "scribble" => {
            let pts: Vec<Pos2> =
                (0..12).map(|i| Pos2::new(r.left() + i as f32 * size / 11.0, c.y + (i as f32).sin() * s * 0.5)).collect();
            p.add(Shape::line(pts, st));
        }
        "textformat" => {
            p.text(c, egui::Align2::CENTER_CENTER, "T", crate::fonts::semibold(size), color);
        }
        "checkmark" => {
            p.add(Shape::line(vec![c + Vec2::new(-s, 0.0), c + Vec2::new(-s * 0.3, s * 0.6), c + Vec2::new(s, -s * 0.6)], st));
        }
        "xmark" => {
            p.line_segment([c - Vec2::splat(s * 0.7), c + Vec2::splat(s * 0.7)], st);
            p.line_segment([c + Vec2::new(-s * 0.7, s * 0.7), c + Vec2::new(s * 0.7, -s * 0.7)], st);
        }
        "pencil" => {
            // 斜放的笔杆和笔尖
            let (a, b) = (c + Vec2::new(s * 0.75, -s * 0.75), c + Vec2::new(-s * 0.45, s * 0.45));
            p.line_segment([a, b], Stroke::new(s * 0.45, color));
            p.add(Shape::convex_polygon(
                vec![b + Vec2::new(-s * 0.2, -s * 0.2), b + Vec2::new(s * 0.2, s * 0.2), c + Vec2::new(-s * 0.85, s * 0.85)],
                color,
                Stroke::NONE,
            ));
        }
        _ => {
            p.rect_stroke(Rect::from_center_size(c, Vec2::splat(size * 0.8)), 2.0, st, egui::StrokeKind::Middle);
        }
    }
}

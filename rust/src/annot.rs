//! 标注：矩形、椭圆、箭头、画笔、文字、马赛克。屏幕显示和导出用同一套图形。

use egui::epaint::{Mesh, TessellationOptions, Tessellator};
use egui::{Color32, Pos2, Rect, Shape, Stroke, Vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Text,
    Mosaic,
}

impl Tool {
    pub const ALL: [Tool; 6] = [Tool::Rect, Tool::Ellipse, Tool::Arrow, Tool::Pen, Tool::Text, Tool::Mosaic];

    pub fn symbol(self) -> &'static str {
        match self {
            Tool::Rect => "rectangle",
            Tool::Ellipse => "circle",
            Tool::Arrow => "arrow.up.right",
            Tool::Pen => "scribble",
            Tool::Text => "textformat",
            Tool::Mosaic => "checkerboard.rectangle",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Tool::Rect => "矩形（1）",
            Tool::Ellipse => "椭圆（2）",
            Tool::Arrow => "箭头（3）",
            Tool::Pen => "画笔（4）",
            Tool::Text => "文字（5）",
            Tool::Mosaic => "马赛克（6）",
        }
    }
}

const fn srgb(r: f32, g: f32, b: f32) -> Color32 {
    Color32::from_rgb((r * 255.0 + 0.5) as u8, (g * 255.0 + 0.5) as u8, (b * 255.0 + 0.5) as u8)
}

pub const PALETTE: [Color32; 5] = [
    srgb(1.00, 0.23, 0.19),
    srgb(1.00, 0.80, 0.00),
    srgb(0.20, 0.78, 0.35),
    srgb(0.04, 0.52, 1.00),
    Color32::WHITE,
];

pub const ACCENT: Color32 = srgb(0.16, 0.55, 1.0);

pub const TEXT_SIZE: f32 = 20.0;

pub fn text_font() -> egui::FontId {
    crate::fonts::semibold(TEXT_SIZE)
}

#[derive(Clone, Debug)]
pub struct Annotation {
    pub tool: Tool,
    pub color: Color32,
    pub points: Vec<Pos2>,
    pub text: String,
}

/// 马赛克用的像素化纹理：每个纹素是一个色块，按位置采样
#[derive(Clone, Copy)]
pub struct MosaicMap {
    pub texture: egui::TextureId,
    /// 屏幕坐标（点）到纹理坐标的换算：uv = (p + offset) * scale
    pub scale: Vec2,
    pub offset: Vec2,
}

impl Annotation {
    pub fn new(tool: Tool, color: Color32, p: Pos2) -> Annotation {
        Annotation { tool, color, points: vec![p], text: String::new() }
    }

    pub fn line_width(&self) -> f32 {
        if self.tool == Tool::Mosaic { 20.0 } else { 3.0 }
    }

    /// 起止点太近的图形视为误触
    pub fn is_meaningful(&self) -> bool {
        match self.tool {
            Tool::Text => !self.text.is_empty(),
            Tool::Pen | Tool::Mosaic => self.points.len() > 1,
            _ => match (self.points.first(), self.points.last()) {
                (Some(a), Some(b)) => a.distance(*b) > 3.0,
                _ => false,
            },
        }
    }

    /// 生成图形。`fonts` 用来排版文字，`ppp` 是屏幕缩放。
    pub fn shapes(&self, fonts: &mut egui::epaint::text::FontsView<'_>, ppp: f32, mosaic: Option<MosaicMap>, out: &mut Vec<Shape>) {
        let Some(&first) = self.points.first() else { return };
        let last = *self.points.last().unwrap_or(&first);
        let w = self.line_width();
        let stroke = Stroke::new(w, self.color);
        match self.tool {
            Tool::Rect => {
                let r = Rect::from_two_pos(first, last);
                out.push(Shape::rect_stroke(r, 1, stroke, egui::StrokeKind::Middle));
            }
            Tool::Ellipse => {
                let r = Rect::from_two_pos(first, last);
                out.push(Shape::ellipse_stroke(r.center(), r.size() / 2.0, stroke));
            }
            Tool::Arrow => arrow(first, last, w, self.color, out),
            Tool::Pen => {
                out.push(Shape::line(self.points.clone(), stroke));
                round_caps(&self.points, w, self.color, out);
            }
            Tool::Mosaic => {
                let Some(m) = mosaic else { return };
                let mut shapes = vec![Shape::line(self.points.clone(), Stroke::new(w, Color32::WHITE))];
                // 圆头圆角：每个点放一个圆
                for p in &self.points {
                    shapes.push(Shape::circle_filled(*p, w / 2.0, Color32::WHITE));
                }
                let options = TessellationOptions { prerasterized_discs: false, ..Default::default() };
                let mut tess = Tessellator::new(ppp, options, [1, 1], vec![]);
                let mut mesh = Mesh::default();
                for s in shapes {
                    tess.tessellate_shape(s, &mut mesh);
                }
                for v in &mut mesh.vertices {
                    let uv = (v.pos.to_vec2() + m.offset) * m.scale;
                    v.uv = Pos2::new(uv.x, uv.y);
                }
                mesh.texture_id = m.texture;
                out.push(Shape::mesh(mesh));
            }
            Tool::Text => {
                let galley = fonts.layout_no_wrap(self.text.clone(), text_font(), self.color);
                out.push(Shape::galley(first, galley, self.color));
            }
        }
    }
}

fn round_caps(points: &[Pos2], w: f32, color: Color32, out: &mut Vec<Shape>) {
    if let (Some(a), Some(b)) = (points.first(), points.last()) {
        out.push(Shape::circle_filled(*a, w / 2.0, color));
        out.push(Shape::circle_filled(*b, w / 2.0, color));
    }
}

fn arrow(a: Pos2, b: Pos2, w: f32, color: Color32, out: &mut Vec<Shape>) {
    let d = b - a;
    let len = d.length();
    if len <= 0.5 {
        return;
    }
    let angle = d.y.atan2(d.x);
    let head = (14f32.max(w * 5.0)).min(len * 0.6);
    let spread = std::f32::consts::PI / 7.0;
    let dir = |t: f32| Vec2::new(t.cos(), t.sin());
    let base = b - dir(angle) * head * 0.8;
    out.push(Shape::line_segment([a, base], Stroke::new(w, color)));
    out.push(Shape::circle_filled(a, w / 2.0, color));
    let p1 = b - dir(angle - spread) * head;
    let p2 = b - dir(angle + spread) * head;
    out.push(Shape::convex_polygon(vec![b, p1, p2], color, Stroke::NONE));
}

/// 按住 Shift：矩形/椭圆变正方形/正圆，箭头吸附到 45° 方向
pub fn constrained(a: Pos2, p: Pos2, tool: Tool) -> Pos2 {
    let (dx, dy) = (p.x - a.x, p.y - a.y);
    if tool == Tool::Arrow {
        let step = std::f32::consts::FRAC_PI_4;
        let angle = (dy.atan2(dx) / step).round() * step;
        let len = dx.hypot(dy);
        return Pos2::new(a.x + angle.cos() * len, a.y + angle.sin() * len);
    }
    let d = dx.abs().max(dy.abs());
    Pos2::new(a.x + if dx < 0.0 { -d } else { d }, a.y + if dy < 0.0 { -d } else { d })
}

/// 把截图做成马赛克色块：每块取平均色。色块从左下角开始排，和 Swift 版的 CIPixellate 一致。
/// 返回色块图的尺寸、RGBA 像素和纵向偏移（像素）。
pub fn pixelate(shot: &crate::capture::Shot, block: u32) -> (u32, u32, Vec<u8>, u32) {
    let b = block.max(1);
    let cols = shot.width.div_ceil(b);
    let rows = shot.height.div_ceil(b);
    let offset = rows * b - shot.height;
    let bytes = shot.bytes();
    let mut out = vec![0u8; (cols * rows * 4) as usize];
    for r in 0..rows {
        let y0 = (r * b).saturating_sub(offset);
        let y1 = ((r + 1) * b - offset).min(shot.height);
        for c in 0..cols {
            let x0 = c * b;
            let x1 = ((c + 1) * b).min(shot.width);
            let mut sum = [0u64; 3];
            let mut n = 0u64;
            for y in y0..y1 {
                let row = (y * shot.stride) as usize;
                for x in x0..x1 {
                    let i = row + x as usize * 4;
                    sum[0] += bytes[i] as u64;
                    sum[1] += bytes[i + 1] as u64;
                    sum[2] += bytes[i + 2] as u64;
                    n += 1;
                }
            }
            let n = n.max(1);
            let px = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
            let (r8, g8, b8) = if shot.bgra { (px[2], px[1], px[0]) } else { (px[0], px[1], px[2]) };
            let o = ((r * cols + c) * 4) as usize;
            out[o..o + 4].copy_from_slice(&[r8, g8, b8, 255]);
        }
    }
    (cols, rows, out, offset)
}

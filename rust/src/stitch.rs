//! 拼长图。直接拼接时每张图完整地从上往下拼；台词模式下第一张保留从顶部到字幕区底边，之后每张只保留字幕区。

use crate::capture::Image;

/// 字幕区，用占图片高度的比例表示（0 在顶部）
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SubtitleBand {
    pub top: f64,
    pub bottom: f64,
}

const KEY: &str = "subtitleBand";

impl SubtitleBand {
    pub const MIN_HEIGHT: f64 = 0.02;
    pub const FALLBACK: SubtitleBand = SubtitleBand { top: 0.83, bottom: 0.97 };

    pub fn height(&self) -> f64 {
        self.bottom - self.top
    }

    pub fn clamped(self) -> SubtitleBand {
        let top = self.top.clamp(0.0, 1.0 - Self::MIN_HEIGHT);
        let bottom = self.bottom.max(top + Self::MIN_HEIGHT).min(1.0);
        SubtitleBand { top, bottom }
    }

    /// 用户调整过的字幕区；没调过时为 None
    pub fn saved() -> Option<SubtitleBand> {
        let v = crate::prefs::numbers(KEY)?;
        (v.len() == 2).then(|| SubtitleBand { top: v[0], bottom: v[1] }.clamped())
    }

    pub fn save(self) {
        crate::prefs::set_numbers(KEY, Some(&[self.top, self.bottom]));
    }
}

/// 一段在长图里的位置：从原图裁下 src（像素：y 起点和高度），缩放到输出宽度后的高度
pub struct Segment {
    pub index: usize,
    pub src_y: u32,
    pub src_h: u32,
    pub height: u32,
}

/// 第 `index` 张图进入长图的部分（像素：y 起点和高度）。预览和输出都用它，保证所见即所得。
/// `band` 为 None 时是整张图；台词模式下第一张从顶部到字幕区底边，之后每张只有字幕区。
pub fn source_rows(index: usize, height: u32, band: Option<SubtitleBand>) -> (u32, u32) {
    let h = height as f64;
    let Some(b) = band else { return (0, height.max(1)) };
    let top = if index == 0 { 0.0 } else { (b.top * h).round() };
    let bottom = (top + 1.0).max((b.bottom * h).round()).min(h);
    (top as u32, (bottom - top).max(1.0) as u32)
}

pub fn segments(frames: &[Image], band: Option<SubtitleBand>, width: u32) -> Vec<Segment> {
    frames
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let (src_y, src_h) = source_rows(i, f.height, band);
            let height = (src_h as f64 * width as f64 / f.width as f64).round().max(1.0) as u32;
            Segment { index: i, src_y, src_h, height }
        })
        .collect()
}

pub fn compose(frames: &[Image], band: Option<SubtitleBand>) -> Option<Image> {
    let first = frames.first()?;
    let width = first.width;
    let segs = segments(frames, band, width);
    let total: u32 = segs.iter().map(|s| s.height).sum();
    let mut out = Vec::with_capacity((width * total * 4) as usize);
    for s in &segs {
        let f = &frames[s.index];
        if f.width == width && s.height == s.src_h {
            let start = (s.src_y * f.width * 4) as usize;
            out.extend_from_slice(&f.rgba[start..start + (s.src_h * f.width * 4) as usize]);
        } else {
            resample(f, s.src_y, s.src_h, width, s.height, &mut out);
        }
    }
    Some(Image { width, height: total, rgba: out, cs: first.cs.clone() })
}

/// 双线性缩放图片的一段（只在截图宽度不一致时用到）
fn resample(f: &Image, y0: u32, h: u32, w_out: u32, h_out: u32, out: &mut Vec<u8>) {
    let sx = f.width as f64 / w_out as f64;
    let sy = h as f64 / h_out as f64;
    let px = |x: u32, y: u32| -> [f64; 4] {
        let i = ((y * f.width + x) * 4) as usize;
        [f.rgba[i] as f64, f.rgba[i + 1] as f64, f.rgba[i + 2] as f64, f.rgba[i + 3] as f64]
    };
    for oy in 0..h_out {
        let fy = ((oy as f64 + 0.5) * sy - 0.5).clamp(0.0, (h - 1) as f64);
        let (y_a, t) = (fy.floor() as u32, fy.fract());
        let y_b = (y_a + 1).min(h - 1);
        for ox in 0..w_out {
            let fx = ((ox as f64 + 0.5) * sx - 0.5).clamp(0.0, (f.width - 1) as f64);
            let (x_a, u) = (fx.floor() as u32, fx.fract());
            let x_b = (x_a + 1).min(f.width - 1);
            let (a, b, c, d) = (px(x_a, y0 + y_a), px(x_b, y0 + y_a), px(x_a, y0 + y_b), px(x_b, y0 + y_b));
            for k in 0..4 {
                let v = (a[k] * (1.0 - u) + b[k] * u) * (1.0 - t) + (c[k] * (1.0 - u) + d[k] * u) * t;
                out.push(v.round().clamp(0.0, 255.0) as u8);
            }
        }
    }
}

/// 缩小成最宽 640 像素的灰度图，第 0 行是图片顶部
fn gray_thumbnail(f: &Image) -> (usize, usize, Vec<u8>) {
    let w = (f.width as usize).min(640).max(1);
    let h = ((f.height as f64 * w as f64 / f.width as f64).round() as usize).max(1);
    let mut px = vec![0u8; w * h];
    let sx = f.width as f64 / w as f64;
    let sy = f.height as f64 / h as f64;
    for y in 0..h {
        let ya = (y as f64 * sy) as u32;
        let yb = (((y + 1) as f64 * sy) as u32).clamp(ya + 1, f.height);
        for x in 0..w {
            let xa = (x as f64 * sx) as u32;
            let xb = (((x + 1) as f64 * sx) as u32).clamp(xa + 1, f.width);
            let mut sum = 0.0;
            let mut n = 0.0;
            for yy in ya..yb {
                for xx in xa..xb {
                    let i = ((yy * f.width + xx) * 4) as usize;
                    sum += 0.299 * f.rgba[i] as f64 + 0.587 * f.rgba[i + 1] as f64 + 0.114 * f.rgba[i + 2] as f64;
                    n += 1.0;
                }
            }
            px[y * w + x] = (sum / n).round() as u8;
        }
    }
    (w, h, px)
}

/// 找字幕所在的横条：在画面下半部分找“亮且边缘锐利”的像素最集中的几行。
pub fn detect_band(frames: &[Image]) -> Option<SubtitleBand> {
    if frames.is_empty() {
        return None;
    }
    let bins = 200usize;
    let search_from = 0.45;
    let mut score = vec![0.0f64; bins];
    let mut used = 0;
    let step = (frames.len() / 8).max(1);
    for f in frames.iter().step_by(step).take(8) {
        let (w, h, px) = gray_thumbnail(f);
        if w < 5 {
            continue;
        }
        let mut row_score = vec![0.0f64; h];
        for r in ((h as f64 * search_from) as usize)..h {
            let base = r * w;
            let mut hits = 0;
            for c in 2..(w - 2) {
                let v = px[base + c] as i32;
                if v < 175 {
                    continue;
                }
                if v - px[base + c - 2] as i32 > 70 || v - px[base + c + 2] as i32 > 70 {
                    hits += 1;
                }
            }
            row_score[r] = hits as f64 / w as f64;
        }
        for (b, s) in score.iter_mut().enumerate() {
            let r = ((b as f64 / bins as f64 * h as f64) as usize).min(h - 1);
            *s += row_score[r];
        }
        used += 1;
    }
    if used == 0 {
        return None;
    }
    let avg: Vec<f64> = score.iter().map(|s| s / used as f64).collect();
    let smooth: Vec<f64> = (0..bins)
        .map(|i| {
            let lo = i.saturating_sub(2);
            let hi = (i + 2).min(bins - 1);
            avg[lo..=hi].iter().sum::<f64>() / (hi - lo + 1) as f64
        })
        .collect();
    let peak_index = (0..bins).max_by(|a, b| smooth[*a].total_cmp(&smooth[*b]))?;
    let peak = smooth[peak_index];
    if peak < 0.012 {
        return None;
    }
    let floor = peak * 0.3;
    let max_gap = 5;
    let grow = |dir: isize| -> usize {
        let mut edge = peak_index;
        let mut i = peak_index as isize + dir;
        let mut gap = 0;
        while i >= 0 && (i as usize) < bins {
            if smooth[i as usize] >= floor {
                edge = i as usize;
                gap = 0;
            } else {
                gap += 1;
                if gap > max_gap {
                    break;
                }
            }
            i += dir;
        }
        edge
    };
    let top = grow(-1) as f64 / bins as f64;
    let bottom = (grow(1) + 1) as f64 / bins as f64;
    let pad = 0.012f64.max((bottom - top) * 0.3);
    let band = SubtitleBand { top: top - pad, bottom: bottom + pad }.clamped();
    (band.height() <= 0.35).then_some(band)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> Image {
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y);
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        Image { width: w, height: h, rgba, cs: None }
    }

    #[test]
    fn finds_subtitle_rows() {
        // 深色画面，在 85%–90% 高度有一条亮的“文字”（亮暗交替）
        let frames: Vec<Image> = (0..4)
            .map(|_| frame(640, 360, |x, y| if (306..324).contains(&y) && (x / 3) % 2 == 0 && (200..440).contains(&x) { 240 } else { 20 }))
            .collect();
        let band = detect_band(&frames).expect("应该找到字幕");
        assert!(band.top < 0.85 && band.bottom > 0.9, "{band:?}");
    }

    #[test]
    fn no_subtitle_in_flat_image() {
        let frames = vec![frame(320, 180, |_, _| 50)];
        assert!(detect_band(&frames).is_none());
    }

    #[test]
    fn composes_first_full_then_bands() {
        let frames: Vec<Image> = (0..3).map(|i| frame(10, 100, move |_, y| (y as u8).wrapping_add(i * 50))).collect();
        let band = SubtitleBand { top: 0.8, bottom: 0.9 };
        let img = compose(&frames, Some(band)).unwrap();
        assert_eq!(img.height, 90 + 10 + 10);
        // 第二段从原图第 80 行开始
        assert_eq!(img.rgba[(90 * 10 * 4) as usize], 80 + 50);
    }

    #[test]
    fn composes_whole_frames_without_band() {
        let frames: Vec<Image> = (0..3).map(|_| frame(10, 100, |_, y| y as u8)).collect();
        let img = compose(&frames, None).unwrap();
        assert_eq!(img.height, 300);
        assert_eq!(img.rgba[(100 * 10 * 4) as usize], 0);
    }

    #[test]
    fn first_frame_ends_at_band_bottom() {
        let band = Some(SubtitleBand { top: 0.8, bottom: 0.9 });
        assert_eq!(source_rows(0, 100, band), (0, 90));
        assert_eq!(source_rows(1, 100, band), (80, 10));
        assert_eq!(source_rows(0, 100, None), (0, 100));
    }
}

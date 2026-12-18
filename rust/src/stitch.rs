//! 拼长图。直接拼接时每张图去掉和上一张重叠的部分再往下拼，重叠由 `detect_trims` 自动找出，用户可以在分界线上调整；
//! 台词模式下第一张保留从顶部到字幕区底边，之后每张只保留字幕区。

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

/// 直接拼接时一张图上下各裁掉多少行（原图像素）
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Trim {
    pub top: u32,
    pub bottom: u32,
}

/// 一张图至少保留的行数，两条分界线不能把一张图裁没
pub const MIN_KEEP: u32 = 8;

/// 每张图取哪一部分进入长图
#[derive(Clone, Copy)]
pub enum Cut<'a> {
    Whole,
    Band(SubtitleBand),
    Trim(&'a [Trim]),
}

/// 一段在长图里的位置：从原图裁下 src（像素：y 起点和高度），缩放到输出宽度后的高度
pub struct Segment {
    pub index: usize,
    pub src_y: u32,
    pub src_h: u32,
    pub height: u32,
}

/// 第 `index` 张图进入长图的部分（像素：y 起点和高度）。预览和输出都用它，保证所见即所得。
/// 台词模式下第一张从顶部到字幕区底边，之后每张只有字幕区。
pub fn source_rows(index: usize, height: u32, cut: Cut) -> (u32, u32) {
    let height = height.max(1);
    match cut {
        Cut::Whole => (0, height),
        Cut::Band(b) => {
            let h = height as f64;
            let top = if index == 0 { 0.0 } else { (b.top * h).round() };
            let bottom = (top + 1.0).max((b.bottom * h).round()).min(h);
            (top as u32, (bottom - top).max(1.0) as u32)
        }
        Cut::Trim(trims) => {
            let t = trims.get(index).copied().unwrap_or_default();
            let top = t.top.min(height - 1);
            let end = height.saturating_sub(t.bottom).clamp(top + 1, height);
            (top, end - top)
        }
    }
}

pub fn segments(frames: &[Image], cut: Cut, width: u32) -> Vec<Segment> {
    frames
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let (src_y, src_h) = source_rows(i, f.height, cut);
            let height = (src_h as f64 * width as f64 / f.width as f64).round().max(1.0) as u32;
            Segment { index: i, src_y, src_h, height }
        })
        .collect()
}

pub fn compose(frames: &[Image], cut: Cut) -> Option<Image> {
    let first = frames.first()?;
    let width = first.width;
    let segs = segments(frames, cut, width);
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

// ---- 自动去掉重叠 ----

/// 每行压成最多 64 个块的平均亮度。只在横向压缩，纵向保留每一行，这样找到的位移精确到像素。
struct Sig {
    k: usize,
    h: usize,
    rows: Vec<u8>,
}

impl Sig {
    fn new(f: &Image) -> Sig {
        let w = f.width as usize;
        let h = f.height as usize;
        let k = w.clamp(1, 64);
        let mut rows = vec![0u8; h * k];
        for y in 0..h {
            let line = &f.rgba[y * w * 4..(y + 1) * w * 4];
            for b in 0..k {
                let (x0, x1) = (b * w / k, ((b + 1) * w / k).max(b * w / k + 1));
                let sum: u32 = (x0..x1)
                    .map(|x| {
                        let p = &line[x * 4..x * 4 + 3];
                        (p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8
                    })
                    .sum();
                rows[y * k + b] = (sum / (x1 - x0) as u32) as u8;
            }
        }
        Sig { k, h, rows }
    }

    fn row(&self, y: usize) -> &[u8] {
        &self.rows[y * self.k..(y + 1) * self.k]
    }
}

/// 两行差多少：每块的差值截到 64，避免一小块突变（光标、浮动滚动条）主导结果
fn row_cost(a: &[u8], b: &[u8]) -> u32 {
    a.iter().zip(b).map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs().min(64)).sum()
}

/// 两行看作相同：差得明显的块不超过 1/16（容许滚动条、光标这类小块不同）
fn row_eq(a: &[u8], b: &[u8]) -> bool {
    let off = a.iter().zip(b).filter(|(x, y)| (**x as i32 - **y as i32).abs() > 6).count();
    off * 16 <= a.len()
}

/// 一行本身有多少横向变化，空白行为 0
fn row_detail(a: &[u8]) -> u32 {
    a.windows(2).map(|w| (w[0] as i32 - w[1] as i32).unsigned_abs()).sum()
}

/// 找后一张 b 相对前一张 a 往上滚了多少，返回 (a 底部裁掉的行数, b 顶部裁掉的行数)。
/// 两张图顶部和底部位置不变、内容也一样的行是固定的标题栏或底栏，不参与比对：长图里只保留第一张的标题栏和最后一张的底栏。
/// `a_top` 是 a 顶部已经裁掉的行数，`b_end` 是 b 最后保留的行（不含），分界线要给两张图都留下内容。
fn find_overlap(a: &Sig, b: &Sig, a_top: usize, b_end: usize) -> Option<(u32, u32)> {
    if a.k != b.k || a.h != b.h || a.h < 64 {
        return None;
    }
    let h = a.h;
    let k = a.k;
    let same = |y: usize| row_eq(a.row(y), b.row(y));
    // 两张一样（中间没有滚动）时不裁，交给用户删掉
    if (0..h).all(same) {
        return None;
    }
    let cap = h * 2 / 5;
    let head = (0..cap).take_while(|&y| same(y)).count();
    let foot = (0..cap).take_while(|&i| same(h - 1 - i)).count();
    let (lo, hi) = (head, h - foot);
    let len = hi - lo;
    let min_overlap = (len / 20).max(16);
    if len < min_overlap * 2 {
        return None;
    }

    // 粗找：每个位移抽约 240 行比较，算每块的平均差
    let mut best = (f64::MAX, 0usize);
    for d in 1..=(len - min_overlap) {
        let n = len - d;
        let step = (n / 240).max(1);
        let count = n.div_ceil(step);
        let limit = best.0 * (count * k) as f64;
        let mut cost = 0u64;
        let mut over = false;
        for y in (0..n).step_by(step) {
            cost += row_cost(a.row(lo + d + y), b.row(lo + y)) as u64;
            if cost as f64 > limit {
                over = true;
                break;
            }
        }
        if !over {
            let mean = cost as f64 / (count * k) as f64;
            if mean < best.0 {
                best = (mean, d);
            }
        }
    }
    let (mean, d) = best;
    if mean > 3.0 {
        return None;
    }
    // 逐行核对整段重叠
    let n = len - d;
    let matched = (0..n).filter(|&y| row_eq(a.row(lo + d + y), b.row(lo + y))).count();
    if matched * 10 < n * 9 {
        return None;
    }
    // 重叠部分几乎是空白时，任何位移都能对上，不可信
    let textured = (1..n).filter(|&y| row_cost(b.row(lo + y), b.row(lo + y - 1)) > 3 * k as u32).count();
    if textured < 6 {
        return None;
    }

    // 分界线在 a 里的行号 y（a 保留 y 以上，b 从 y - d 开始），落在重叠区里
    let keep = MIN_KEEP as usize;
    let r0 = (lo + d).max(a_top + keep).max(2);
    let r1 = hi.min((b_end + d).saturating_sub(keep));
    if r0 > r1 {
        return None;
    }
    // 在重叠区中间那段挑最平的一行（比如两行文字之间的空隙），对齐差一点也不会切断文字
    let margin = (r1 - r0) / 5;
    let center = (r0 + r1) as f64 / 2.0;
    let score = |y: usize| {
        let flat = row_detail(a.row(y - 1)) + row_detail(a.row(y.min(h - 1))) + row_cost(a.row(y - 1), a.row(y.min(h - 1)));
        (flat, ((y as f64 - center).abs() * 2.0) as u32)
    };
    let y = (r0 + margin..=r1 - margin).min_by_key(|&y| score(y))?;
    Some(((h - y) as u32, (y - d) as u32))
}

/// 自动去掉每对相邻截图之间的重叠，找不到重叠的地方保留整张
pub fn detect_trims(frames: &[Image]) -> Vec<Trim> {
    let sigs: Vec<Sig> = frames.iter().map(Sig::new).collect();
    let mut trims = vec![Trim::default(); frames.len()];
    for i in 1..frames.len() {
        let (a_top, b_end) = (trims[i - 1].top as usize, sigs[i].h);
        if let Some((bottom, top)) = find_overlap(&sigs[i - 1], &sigs[i], a_top, b_end) {
            trims[i - 1].bottom = bottom;
            trims[i].top = top;
        }
    }
    trims
}

/// 两张图刚变成相邻（删掉了中间的图）时，重新找它们之间的分界线。`ta`、`tb` 是两张图现有的裁剪。
pub fn redetect_pair(a: &Image, b: &Image, ta: &mut Trim, tb: &mut Trim) {
    ta.bottom = 0;
    tb.top = 0;
    let b_end = b.height.saturating_sub(tb.bottom) as usize;
    if let Some((bottom, top)) = find_overlap(&Sig::new(a), &Sig::new(b), ta.top as usize, b_end) {
        ta.bottom = bottom;
        tb.top = top;
    }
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
        let img = compose(&frames, Cut::Band(band)).unwrap();
        assert_eq!(img.height, 90 + 10 + 10);
        // 第二段从原图第 80 行开始
        assert_eq!(img.rgba[(90 * 10 * 4) as usize], 80 + 50);
    }

    #[test]
    fn composes_whole_frames_without_band() {
        let frames: Vec<Image> = (0..3).map(|_| frame(10, 100, |_, y| y as u8)).collect();
        let img = compose(&frames, Cut::Whole).unwrap();
        assert_eq!(img.height, 300);
        assert_eq!(img.rgba[(100 * 10 * 4) as usize], 0);
    }

    #[test]
    fn first_frame_ends_at_band_bottom() {
        let band = Cut::Band(SubtitleBand { top: 0.8, bottom: 0.9 });
        assert_eq!(source_rows(0, 100, band), (0, 90));
        assert_eq!(source_rows(1, 100, band), (80, 10));
        assert_eq!(source_rows(0, 100, Cut::Whole), (0, 100));
    }

    /// 每行内容都不同、有纹理的“网页”
    fn page(w: u32, h: u32) -> Image {
        frame(w, h, |x, y| {
            let mut v = (x / 3).wrapping_mul(2654435761) ^ y.wrapping_mul(40503);
            v ^= v >> 13;
            v = v.wrapping_mul(0x5bd1e995);
            (v >> 24) as u8
        })
    }

    fn crop(img: &Image, y: u32, h: u32) -> Image {
        let s = (y * img.width * 4) as usize;
        Image { width: img.width, height: h, rgba: img.rgba[s..s + (h * img.width * 4) as usize].to_vec(), cs: None }
    }

    #[test]
    fn removes_overlap_exactly() {
        let full = page(120, 600);
        let frames: Vec<Image> = [0, 140, 300].iter().map(|y| crop(&full, *y, 200)).collect();
        let trims = detect_trims(&frames);
        let out = compose(&frames, Cut::Trim(&trims)).unwrap();
        assert_eq!(out.height, 500, "{trims:?}");
        assert!(out.rgba == crop(&full, 0, 500).rgba, "{trims:?}");
    }

    #[test]
    fn keeps_fixed_header_and_footer_once() {
        let full = page(120, 600);
        let header = page(120, 20);
        let footer = crop(&page(120, 700), 680, 20);
        // 窗口 200 行：顶部 20 行固定标题栏，底部 20 行固定底栏，中间 160 行随页面滚动
        let shot = |y: u32| {
            let mut rgba = header.rgba.clone();
            rgba.extend_from_slice(&crop(&full, y, 160).rgba);
            rgba.extend_from_slice(&footer.rgba);
            Image { width: 120, height: 200, rgba, cs: None }
        };
        let frames = vec![shot(0), shot(100), shot(230)];
        let trims = detect_trims(&frames);
        let out = compose(&frames, Cut::Trim(&trims)).unwrap();
        let mut want = header.rgba.clone();
        want.extend_from_slice(&crop(&full, 0, 390).rgba);
        want.extend_from_slice(&footer.rgba);
        assert_eq!(out.height, 430, "{trims:?}");
        assert!(out.rgba == want, "{trims:?}");
    }

    #[test]
    fn unrelated_or_identical_frames_are_kept_whole() {
        let a = page(120, 200);
        let b = crop(&page(120, 900), 600, 200);
        assert_eq!(detect_trims(&[a.clone(), b]), vec![Trim::default(); 2]);
        assert_eq!(detect_trims(&[a.clone(), a]), vec![Trim::default(); 2]);
    }

    #[test]
    fn redetects_after_removing_middle_frame() {
        let full = page(120, 600);
        let frames: Vec<Image> = [0, 60, 120].iter().map(|y| crop(&full, *y, 200)).collect();
        let mut trims = detect_trims(&frames);
        // 删掉中间那张后，第一张和第三张仍然有 80 行重叠
        trims.remove(1);
        let kept = [frames[0].clone(), frames[2].clone()];
        let (a, b) = trims.split_at_mut(1);
        redetect_pair(&kept[0], &kept[1], &mut a[0], &mut b[0]);
        let out = compose(&kept, Cut::Trim(&trims)).unwrap();
        assert!(out.rgba == crop(&full, 0, 320).rgba, "{trims:?}");
    }

    #[test]
    fn trims_never_empty_a_frame() {
        let t = [Trim { top: 90, bottom: 50 }];
        assert_eq!(source_rows(0, 100, Cut::Trim(&t)), (90, 1));
    }
}


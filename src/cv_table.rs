use image::{imageops, DynamicImage, GrayImage, Luma, RgbImage};
use std::collections::VecDeque;

/// Horizontal grid line with local y(x) profile (handles slightly curved paper).
#[derive(Debug, Clone)]
pub struct HLine {
    pub x_min: usize,
    pub x_max: usize,
    pub y_avg: f32,
    y_samples: Vec<Option<f32>>, // sampled every SAMPLE_STEP px across image width
}

impl HLine {
    pub fn y_at(&self, x: usize) -> f32 {
        let idx = (x / SAMPLE_STEP).min(self.y_samples.len().saturating_sub(1));
        self.y_samples[idx].unwrap_or(self.y_avg)
    }
}

/// Vertical grid line with local x(y) profile.
#[derive(Debug, Clone)]
pub struct VLine {
    pub y_min: usize,
    pub y_max: usize,
    pub x_avg: f32,
    x_samples: Vec<Option<f32>>, // sampled every SAMPLE_STEP px across image height
}

impl VLine {
    pub fn x_at(&self, y: usize) -> f32 {
        let idx = (y / SAMPLE_STEP).min(self.x_samples.len().saturating_sub(1));
        self.x_samples[idx].unwrap_or(self.x_avg)
    }
}

const SAMPLE_STEP: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellRole {
    ClassHeader,
    LessonNum,
    Subject,
    Room,
}

#[derive(Debug, Clone)]
pub struct ExtractedCellCrop {
    pub block_row: usize,
    pub class_col: usize,
    pub lesson_row: usize,     // 0 for ClassHeader
    pub lesson_row_end: usize, // > lesson_row when merged vertically across rows
    pub role: CellRole,
    pub crop: RgbImage,
}

#[derive(Debug, Clone)]
pub struct CvSubColBounds {
    pub x0: f32,
    pub x1: f32,
    pub role: CellRole,
}

#[derive(Debug, Clone)]
pub struct CvLessonRow {
    pub y_top: f32,
    pub y_bot: f32,
    pub sub_cols: Vec<CvSubColBounds>, // per-block sub-columns inside this class column
}

#[derive(Debug, Clone)]
pub struct CvClassSlot {
    pub block_row: usize,
    pub class_col: usize,
    pub x0: f32,
    pub x1: f32,
    pub hdr_y_top: Option<f32>,
    pub hdr_y_bot: Option<f32>,
    pub hdr_crop: Option<RgbImage>,
    pub rows: Vec<CvLessonRow>,
}

#[derive(Debug, Clone)]
pub struct CvGridLayout {
    pub table_top_y: f32,
    pub num_class_cols: usize,
    pub num_block_rows: usize,
    pub slots: Vec<CvClassSlot>,
}

#[derive(Debug, Clone)]
pub struct SlotRect {
    pub block_row: usize,
    pub class_col: usize,
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
    pub sub_rels: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct CvTableExtraction {
    pub table_top_y: usize,
    pub num_class_cols: usize,
    pub num_block_rows: usize,
    pub header_strips: Vec<RgbImage>,
    pub cells: Vec<ExtractedCellCrop>,
    /// Exact `(block_row, class_col, x0, y0, x1, y1)` rects for CV header slots (for lazy OCR rescue).
    pub header_rects: Vec<(usize, usize, usize, usize, usize, usize)>,
    /// Full column-block bounding rects for adaptive slot rescue on curved/warped corners.
    pub slot_rects: Vec<SlotRect>,
}

pub struct PreprocessedCv {
    pub norm_gray: GrayImage,
    pub h_mask: Vec<u8>,
    pub v_mask: Vec<u8>,
    pub h_lines: Vec<HLine>,
    pub v_lines: Vec<VLine>,
}

/// Fast local white-point illumination balancer + auto-deskew + adaptive line detection.
pub fn prepare_cv(raw_img: &DynamicImage) -> PreprocessedCv {
    let (orig_w, orig_h) = (raw_img.width(), raw_img.height());
    let max_dim = orig_w.max(orig_h);

    // Cap huge camera photos to 1600px (low RAM on weak phones); gently upscale tiny <1050px images
    let gray: GrayImage = if max_dim > 1600 {
        let scale = 1600.0 / max_dim as f32;
        let nw = ((orig_w as f32 * scale).round() as u32).max(1);
        let nh = ((orig_h as f32 * scale).round() as u32).max(1);
        imageops::resize(&raw_img.to_luma8(), nw, nh, imageops::FilterType::Triangle)
    } else if max_dim < 1050 {
        let scale = (1280.0 / max_dim as f32).min(1.6);
        let nw = ((orig_w as f32 * scale).round() as u32).max(1);
        let nh = ((orig_h as f32 * scale).round() as u32).max(1);
        imageops::resize(&raw_img.to_luma8(), nw, nh, imageops::FilterType::CatmullRom)
    } else {
        raw_img.to_luma8()
    };

    let norm_no_rot = balance_illumination(&gray);
    let angle = estimate_skew_deg(&norm_no_rot);
    let norm_gray = if angle.abs() >= 0.45 {
        rotate_gray_bilinear(&norm_no_rot, angle)
    } else {
        norm_no_rot
    };

    let w = norm_gray.width() as usize;
    let h = norm_gray.height() as usize;

    let dark_mask = build_adaptive_dark_mask(&norm_gray);
    let (v_mask, v_lines) = detect_v_lines(&dark_mask, w, h);
    let long_vx: Vec<f32> = v_lines
        .iter()
        .filter(|v| v.y_max.saturating_sub(v.y_min) * 4 >= h)
        .map(|v| v.x_avg)
        .collect();
    let v_x_bounds = if long_vx.len() >= 2 {
        (
            long_vx.iter().copied().fold(f32::INFINITY, f32::min).floor().max(0.0) as usize,
            long_vx.iter().copied().fold(0.0f32, f32::max).ceil().min(w.saturating_sub(1) as f32) as usize,
        )
    } else {
        (0, w.saturating_sub(1))
    };
    let (h_mask, h_lines) = detect_h_lines(&dark_mask, w, h, v_x_bounds);

    PreprocessedCv {
        norm_gray,
        h_mask,
        v_mask,
        h_lines,
        v_lines,
    }
}

fn balance_illumination(gray: &GrayImage) -> GrayImage {
    let w = gray.width() as usize;
    let h = gray.height() as usize;
    let raw = gray.as_raw();

    let tile = 48usize;
    let gw = (w + tile - 1) / tile;
    let gh = (h + tile - 1) / tile;
    let mut grid = vec![255.0f32; gw * gh];

    for gy in 0..gh {
        let y0 = gy * tile;
        let y1 = (y0 + tile).min(h);
        for gx in 0..gw {
            let x0 = gx * tile;
            let x1 = (x0 + tile).min(w);
            let mut max_v = 40u8;
            let mut y = y0;
            while y < y1 {
                let row = y * w;
                let mut x = x0;
                while x < x1 {
                    let v = raw[row + x];
                    if v > max_v {
                        max_v = v;
                    }
                    x += 3;
                }
                y += 3;
            }
            grid[gy * gw + gx] = max_v as f32;
        }
    }

    let mut smooth = grid.clone();
    for gy in 0..gh {
        for gx in 0..gw {
            let mut sum = 0.0f32;
            let mut cnt = 0.0f32;
            let mut local_max = grid[gy * gw + gx];
            for dy in -1isize..=1 {
                let ny = gy as isize + dy;
                if ny < 0 || ny >= gh as isize {
                    continue;
                }
                for dx in -1isize..=1 {
                    let nx = gx as isize + dx;
                    if nx < 0 || nx >= gw as isize {
                        continue;
                    }
                    let val = grid[ny as usize * gw + nx as usize];
                    local_max = local_max.max(val);
                    sum += val;
                    cnt += 1.0;
                }
            }
            smooth[gy * gw + gx] = 0.5 * (sum / cnt) + 0.5 * local_max;
        }
    }

    let mut norm = vec![255u8; w * h];
    for y in 0..h {
        let fy = ((y as f32 + 0.5) / tile as f32 - 0.5).clamp(0.0, (gh.saturating_sub(1)) as f32);
        let gy0 = (fy.floor() as usize).min(gh.saturating_sub(1));
        let gy1 = (gy0 + 1).min(gh.saturating_sub(1));
        let ty = fy - gy0 as f32;

        let row = y * w;
        for x in 0..w {
            let fx = ((x as f32 + 0.5) / tile as f32 - 0.5).clamp(0.0, (gw.saturating_sub(1)) as f32);
            let gx0 = (fx.floor() as usize).min(gw.saturating_sub(1));
            let gx1 = (gx0 + 1).min(gw.saturating_sub(1));
            let tx = fx - gx0 as f32;

            let v00 = smooth[gy0 * gw + gx0];
            let v10 = smooth[gy0 * gw + gx1];
            let v01 = smooth[gy1 * gw + gx0];
            let v11 = smooth[gy1 * gw + gx1];
            let bg = (v00 * (1.0 - tx) + v10 * tx) * (1.0 - ty)
                + (v01 * (1.0 - tx) + v11 * tx) * ty;

            norm[row + x] = ((raw[row + x] as f32 * 255.0) / bg.max(60.0)).clamp(0.0, 255.0) as u8;
        }
    }

    GrayImage::from_raw(w as u32, h as u32, norm).unwrap_or_else(|| gray.clone())
}

pub fn estimate_skew_deg(img: &GrayImage) -> f32 {
    let sw = (img.width() / 4).max(64);
    let sh = (img.height() / 4).max(64);
    let small = imageops::resize(img, sw, sh, imageops::FilterType::Triangle);
    let raw = small.as_raw();
    let sw_i = sw as i32;
    let sh_i = sh as i32;
    let cx = sw as f32 * 0.5;
    let cy = sh as f32 * 0.5;

    let score_angle = |deg: f32| -> f64 {
        let rad = deg.to_radians();
        let cos = rad.cos();
        let sin = rad.sin();
        let mut row_sums = Vec::with_capacity(((sh_i.max(0)) as usize) / 2 + 1);
        for y in (4..sh_i - 4).step_by(2) {
            let dy = y as f32 - cy;
            let mut dark = 0u32;
            for x in (4..sw_i - 4).step_by(2) {
                let dx = x as f32 - cx;
                let sx = (cx + dx * cos + dy * sin).round() as i32;
                let sy = (cy - dx * sin + dy * cos).round() as i32;
                if sx >= 0 && sx < sw_i && sy >= 0 && sy < sh_i {
                    if raw[sy as usize * sw as usize + sx as usize] < 210 {
                        dark += 1;
                    }
                }
            }
            row_sums.push(dark);
        }
        if row_sums.is_empty() {
            return 0.0;
        }
        let n = row_sums.len() as f64;
        let mean = row_sums.iter().map(|&v| v as f64).sum::<f64>() / n;
        row_sums
            .iter()
            .map(|&v| {
                let d = v as f64 - mean;
                d * d
            })
            .sum()
    };

    let mut best_deg = 0.0f32;
    let mut best_score = -1.0f64;
    for step in -14..=14 {
        let deg = step as f32 * 0.5;
        let sc = score_angle(deg);
        if sc > best_score {
            best_score = sc;
            best_deg = deg;
        }
    }
    let center = best_deg;
    for step in -4..=4 {
        let deg = center + step as f32 * 0.12;
        let sc = score_angle(deg);
        if sc > best_score {
            best_score = sc;
            best_deg = deg;
        }
    }
    best_deg
}

fn rotate_gray_bilinear(img: &GrayImage, deg: f32) -> GrayImage {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let rad = deg.to_radians();
    let cos = rad.cos();
    let sin = rad.sin();
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let src = img.as_raw();
    let mut out = GrayImage::from_pixel(img.width(), img.height(), Luma([255u8]));
    let dst = out.as_mut();

    for y in 0..h {
        let dy = y as f32 - cy;
        let row_out = y as usize * w as usize;
        for x in 0..w {
            let dx = x as f32 - cx;
            let sx = cx + dx * cos + dy * sin;
            let sy = cy - dx * sin + dy * cos;
            let x0 = sx.floor() as i32;
            let y0 = sy.floor() as i32;
            if x0 >= 0 && x0 + 1 < w && y0 >= 0 && y0 + 1 < h {
                let fx = sx - x0 as f32;
                let fy = sy - y0 as f32;
                let idx = y0 as usize * w as usize + x0 as usize;
                let p00 = src[idx] as f32;
                let p10 = src[idx + 1] as f32;
                let p01 = src[idx + w as usize] as f32;
                let p11 = src[idx + w as usize + 1] as f32;
                let val = (p00 * (1.0 - fx) + p10 * fx) * (1.0 - fy)
                    + (p01 * (1.0 - fx) + p11 * fx) * fy;
                dst[row_out + x as usize] = val.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Adaptive dark mask via integral image local mean (O(1) per pixel).
fn build_adaptive_dark_mask(gray: &GrayImage) -> Vec<u8> {
    let w = gray.width() as usize;
    let h = gray.height() as usize;
    let raw = gray.as_raw();

    let stride = w + 1;
    let mut sat = vec![0u32; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row_sum = 0u32;
        let r_in = y * w;
        let r_prev = y * stride;
        let r_cur = (y + 1) * stride;
        for x in 0..w {
            row_sum += raw[r_in + x] as u32;
            sat[r_cur + x + 1] = sat[r_prev + x + 1] + row_sum;
        }
    }

    let r = 14isize; // 29x29 window
    let mut mask = vec![0u8; w * h];
    for y in 0..h {
        let y0 = (y as isize - r).max(0) as usize;
        let y1 = (y as isize + r + 1).min(h as isize) as usize;
        for x in 0..w {
            let x0 = (x as isize - r).max(0) as usize;
            let x1 = (x as isize + r + 1).min(w as isize) as usize;
            let area = ((x1 - x0) * (y1 - y0)) as u32;
            let sum = sat[y1 * stride + x1] + sat[y0 * stride + x0]
                - sat[y0 * stride + x1]
                - sat[y1 * stride + x0];
            let local_mean = (sum / area.max(1)) as u8;
            let v = raw[y * w + x];
            if v < 180 || (v < 234 && v + 6 <= local_mean) {
                mask[y * w + x] = 1;
            }
        }
    }
    mask
}

/// Keeps long horizontal runs (bridging up to 3px JPEG gaps) and groups connected line components.
fn detect_h_lines(mask: &[u8], w: usize, h: usize, v_x_bounds: (usize, usize)) -> (Vec<u8>, Vec<HLine>) {
    let min_run = (w / 18).max(40);
    let mut h_mask = vec![0u8; w * h];

    for y in 0..h {
        let row = y * w;
        let mut x = 0usize;
        while x < w {
            if mask[row + x] == 1 {
                let start = x;
                let mut last_dark = x;
                x += 1;
                while x < w {
                    if mask[row + x] == 1 {
                        last_dark = x;
                        x += 1;
                    } else if x - last_dark <= 5 {
                        x += 1;
                    } else {
                        break;
                    }
                }
                if last_dark + 1 - start >= min_run {
                    for rx in start..=last_dark {
                        h_mask[row + rx] = 1;
                    }
                }
            } else {
                x += 1;
            }
        }
    }

    // Connected components on h_mask (allowing +-2px vertical step so curved/thick lines merge)
    let mut visited = vec![0u8; w * h];
    let mut lines = Vec::new();
    let mut queue = VecDeque::new();
    let num_samples = (w + SAMPLE_STEP - 1) / SAMPLE_STEP;
    let min_span = (w / 8).max(90);

    for y0 in 0..h {
        for x0 in 0..w {
            let idx0 = y0 * w + x0;
            if h_mask[idx0] == 0 || visited[idx0] == 1 {
                continue;
            }
            visited[idx0] = 1;
            queue.push_back((x0, y0));
            let mut pts = Vec::new();
            while let Some((cx, cy)) = queue.pop_front() {
                pts.push((cx, cy));
                for dy in -2isize..=2 {
                    let ny = cy as isize + dy;
                    if ny < 0 || ny >= h as isize {
                        continue;
                    }
                    for dx in -4isize..=4 {
                        let nx = cx as isize + dx;
                        if nx < 0 || nx >= w as isize {
                            continue;
                        }
                        let nidx = ny as usize * w + nx as usize;
                        if h_mask[nidx] == 1 && visited[nidx] == 0 {
                            visited[nidx] = 1;
                            queue.push_back((nx as usize, ny as usize));
                        }
                    }
                }
            }

            let mut x_min = usize::MAX;
            let mut x_max = 0usize;
            let mut y_sum = 0.0f64;
            let mut bin_sum = vec![0.0f32; num_samples];
            let mut bin_cnt = vec![0u32; num_samples];

            for &(px, py) in &pts {
                x_min = x_min.min(px);
                x_max = x_max.max(px);
                y_sum += py as f64;
                let s = (px / SAMPLE_STEP).min(num_samples - 1);
                bin_sum[s] += py as f32;
                bin_cnt[s] += 1;
            }

            if x_max.saturating_sub(x_min) < min_span {
                continue;
            }
            let y_avg = (y_sum / pts.len() as f64) as f32;
            // Skip image-edge border lines (scan artifacts at y=0..6 or y=h-6..h)
            if y_avg < 8.0 || y_avg > (h as f32 - 8.0) {
                continue;
            }
            let mut y_samples: Vec<Option<f32>> = (0..num_samples)
                .map(|i| {
                    if bin_cnt[i] > 0 {
                        Some(bin_sum[i] / bin_cnt[i] as f32)
                    } else {
                        None
                    }
                })
                .collect();
            fill_profile_gaps(&mut y_samples, y_avg);

            lines.push(HLine {
                x_min,
                x_max,
                y_avg,
                y_samples,
            });
        }
    }

    lines.sort_by(|a, b| a.x_min.cmp(&b.x_min));
    // Merge lines that overlap horizontally (< 9px vertical diff) OR bridge collinear horizontal gaps (<= 110px)
    let mut merged: Vec<HLine> = Vec::new();
    for ln in lines {
        let mut merged_into = false;
        for existing in merged.iter_mut() {
            let overlap = ln.x_min.max(existing.x_min) < ln.x_max.min(existing.x_max);
            if overlap && (ln.y_avg - existing.y_avg).abs() < 9.0 {
                let w_old = existing.x_max.saturating_sub(existing.x_min).max(1) as f32;
                let w_new = ln.x_max.saturating_sub(ln.x_min).max(1) as f32;
                existing.y_avg = (existing.y_avg * w_old + ln.y_avg * w_new) / (w_old + w_new);
                existing.x_min = existing.x_min.min(ln.x_min);
                existing.x_max = existing.x_max.max(ln.x_max);
                for i in 0..existing.y_samples.len().min(ln.y_samples.len()) {
                    if let (Some(a), Some(b)) = (existing.y_samples[i], ln.y_samples[i]) {
                        existing.y_samples[i] = Some((a * w_old + b * w_new) / (w_old + w_new));
                    } else if ln.y_samples[i].is_some() {
                        existing.y_samples[i] = ln.y_samples[i];
                    }
                }
                merged_into = true;
                break;
            }
            // Bridge collinear continuation across glare gap (e.g. broken top curved border)
            if !overlap {
                let (left_ln, right_ln) = if existing.x_max <= ln.x_min {
                    (&*existing, &ln)
                } else {
                    (&ln, &*existing)
                };
                let gap = right_ln.x_min.saturating_sub(left_ln.x_max);
                let y_end_l = left_ln.y_at(left_ln.x_max);
                let y_start_r = right_ln.y_at(right_ln.x_min);
                if gap <= 120 && (y_end_l - y_start_r).abs() <= 14.0 {
                    let s_l = (left_ln.x_min / SAMPLE_STEP).min(existing.y_samples.len().saturating_sub(1));
                    let s_e = (left_ln.x_max / SAMPLE_STEP).min(existing.y_samples.len().saturating_sub(1));
                    let r_s = (right_ln.x_min / SAMPLE_STEP).min(existing.y_samples.len().saturating_sub(1));
                    let r_e = (right_ln.x_max / SAMPLE_STEP).min(existing.y_samples.len().saturating_sub(1));
                    let mut raw_comb: Vec<Option<f32>> = vec![None; existing.y_samples.len()];
                    for s in s_l..=s_e {
                        raw_comb[s] = Some(left_ln.y_samples[s].unwrap_or(left_ln.y_avg));
                    }
                    for s in r_s..=r_e {
                        raw_comb[s] = Some(right_ln.y_samples[s].unwrap_or(right_ln.y_avg));
                    }
                    let avg_y = (left_ln.y_avg + right_ln.y_avg) * 0.5;
                    fill_profile_gaps(&mut raw_comb, avg_y);
                    let new_x_min = left_ln.x_min.min(right_ln.x_min);
                    let new_x_max = left_ln.x_max.max(right_ln.x_max);
                    existing.x_min = new_x_min;
                    existing.x_max = new_x_max;
                    existing.y_avg = avg_y;
                    existing.y_samples = raw_comb;
                    merged_into = true;
                    break;
                }
            }
        }
        if !merged_into {
            merged.push(ln);
        }
    }
    merged.sort_by(|a, b| a.y_avg.partial_cmp(&b.y_avg).unwrap());
    trace_h_wings_on_dark_mask(mask, &mut h_mask, &mut merged, w, h, v_x_bounds);

    // For partial HLines that end mid-page, transfer curvature ONLY from a nearby wide HLine (<= 140px);
    // otherwise extrapolate smoothly from the line's own local endpoint slope (clamped +-12px).
    let wide_refs: Vec<HLine> = merged
        .iter()
        .filter(|l| (l.x_max - l.x_min) * 4 >= w * 3)
        .cloned()
        .collect();
    for ln in merged.iter_mut() {
        if (ln.x_max - ln.x_min) * 4 >= w * 3 {
            continue;
        }
        let s_min = (ln.x_min / SAMPLE_STEP).min(ln.y_samples.len().saturating_sub(1));
        let s_max = (ln.x_max / SAMPLE_STEP).min(ln.y_samples.len().saturating_sub(1));
        let nearby_ref = wide_refs
            .iter()
            .filter(|a| (a.y_avg - ln.y_avg).abs() <= 140.0)
            .min_by(|a, b| (a.y_avg - ln.y_avg).abs().partial_cmp(&(b.y_avg - ln.y_avg).abs()).unwrap());

        if let Some(ref_ln) = nearby_ref {
            let base_ref_l = ref_ln.y_samples[s_min].unwrap_or(ref_ln.y_avg);
            let base_ln_l = ln.y_samples[s_min].unwrap_or(ln.y_avg);
            for s in 0..s_min {
                let delta = ref_ln.y_samples[s].unwrap_or(ref_ln.y_avg) - base_ref_l;
                ln.y_samples[s] = Some(base_ln_l + delta);
            }
            let base_ref_r = ref_ln.y_samples[s_max].unwrap_or(ref_ln.y_avg);
            let base_ln_r = ln.y_samples[s_max].unwrap_or(ln.y_avg);
            for s in (s_max + 1)..ln.y_samples.len() {
                let delta = ref_ln.y_samples[s].unwrap_or(ref_ln.y_avg) - base_ref_r;
                ln.y_samples[s] = Some(base_ln_r + delta);
            }
        } else {
            let span_s = s_max.saturating_sub(s_min);
            if span_s >= 4 {
                let probe = span_s.min(8);
                let y_l0 = ln.y_samples[s_min].unwrap_or(ln.y_avg);
                let y_l1 = ln.y_samples[s_min + probe].unwrap_or(ln.y_avg);
                let slope_l = (y_l1 - y_l0) / probe as f32;
                for s in 0..s_min {
                    let dist = (s_min - s) as f32;
                    let delta = (-slope_l * dist).clamp(-12.0, 12.0);
                    ln.y_samples[s] = Some(y_l0 + delta);
                }
                let y_r0 = ln.y_samples[s_max].unwrap_or(ln.y_avg);
                let y_r1 = ln.y_samples[s_max - probe].unwrap_or(ln.y_avg);
                let slope_r = (y_r0 - y_r1) / probe as f32;
                for s in (s_max + 1)..ln.y_samples.len() {
                    let dist = (s - s_max) as f32;
                    let delta = (slope_r * dist).clamp(-12.0, 12.0);
                    ln.y_samples[s] = Some(y_r0 + delta);
                }
            }
        }
    }

    (h_mask, merged)
}

/// Extends partial HLines leftward and rightward along continuous curved/tilted lines in `dark_mask`,
/// tracking barrel distortion and perspective corners all the way to table edges without bridging empty merged cells.
fn trace_h_wings_on_dark_mask(
    dark_mask: &[u8],
    h_mask: &mut [u8],
    lines: &mut [HLine],
    w: usize,
    h: usize,
    v_x_bounds: (usize, usize),
) {
    let min_seed = (w / 6).max(120);
    let num_samples = (w + SAMPLE_STEP - 1) / SAMPLE_STEP;
    let clamp_min_x = v_x_bounds.0.saturating_sub(2);
    let clamp_max_x = (v_x_bounds.1 + 2).min(w.saturating_sub(1));

    for ln in lines.iter_mut() {
        if ln.x_max.saturating_sub(ln.x_min) < min_seed {
            continue;
        }

        // Trace leftward from x_min toward clamp_min_x
        if ln.x_min > clamp_min_x + 3 {
            let mut cx = ln.x_min;
            let y0 = ln.y_at(cx);
            let y1 = ln.y_at((cx + 16).min(ln.x_max));
            let mut prev_dy = ((y0 - y1) * 0.5).clamp(-2.5, 2.5);
            let mut cur_y = y0;

            while cx >= clamp_min_x + 4 {
                let nx = cx.saturating_sub(SAMPLE_STEP).max(clamp_min_x);
                let step_w = cx - nx;
                if step_w < 3 {
                    break;
                }
                let mut best_score = -1000.0f32;
                let mut best_hits = 0usize;
                let mut best_dy = prev_dy;

                for k in -7i32..=7 {
                    let dy = k as f32 * 0.4;
                    if (dy - prev_dy).abs() > 1.8 {
                        continue;
                    }
                    let mut hits = 0usize;
                    for x in nx..cx {
                        let t = (cx - x) as f32 / step_w as f32;
                        let py = (cur_y + dy * t).round() as isize;
                        let found = (-1isize..=1).any(|oy| {
                            let yy = py + oy;
                            yy >= 0
                                && yy < h as isize
                                && dark_mask[yy as usize * w + x] == 1
                        });
                        if found {
                            hits += 1;
                        }
                    }
                    let score = hits as f32 - (dy - prev_dy).abs() * 0.35;
                    if score > best_score {
                        best_score = score;
                        best_hits = hits;
                        best_dy = dy;
                    }
                }

                let next_y = cur_y + best_dy;
                if next_y < 4.0 || next_y >= (h as f32 - 4.0) {
                    break;
                }
                let min_req = (step_w * 6 + 7) / 8;
                if best_hits >= min_req {
                    for x in nx..cx {
                        let t = (cx - x) as f32 / step_w as f32;
                        let py = (cur_y + best_dy * t).round() as isize;
                        for oy in -1isize..=1 {
                            let yy = py + oy;
                            if yy >= 0 && yy < h as isize {
                                let idx = yy as usize * w + x;
                                if dark_mask[idx] == 1 {
                                    h_mask[idx] = 1;
                                }
                            }
                        }
                    }
                    let s = (nx / SAMPLE_STEP).min(num_samples - 1);
                    ln.y_samples[s] = Some(next_y);
                    ln.x_min = ln.x_min.min(nx);
                    cur_y = next_y;
                    prev_dy = prev_dy * 0.4 + best_dy * 0.6;
                    cx = nx;
                } else {
                    break;
                }
            }
        }

        // Trace rightward from x_max toward clamp_max_x
        if ln.x_max + 3 < clamp_max_x {
            let mut cx = ln.x_max;
            let y0 = ln.y_at(cx);
            let y1 = ln.y_at(cx.saturating_sub(16).max(ln.x_min));
            let mut prev_dy = ((y0 - y1) * 0.5).clamp(-2.5, 2.5);
            let mut cur_y = y0;

            while cx + 4 <= clamp_max_x {
                let nx = (cx + SAMPLE_STEP).min(clamp_max_x);
                let step_w = nx - cx;
                if step_w < 3 {
                    break;
                }
                let mut best_score = -1000.0f32;
                let mut best_hits = 0usize;
                let mut best_dy = prev_dy;

                for k in -7i32..=7 {
                    let dy = k as f32 * 0.4;
                    if (dy - prev_dy).abs() > 1.8 {
                        continue;
                    }
                    let mut hits = 0usize;
                    for x in cx..=nx {
                        let t = (x - cx) as f32 / step_w as f32;
                        let py = (cur_y + dy * t).round() as isize;
                        let found = (-1isize..=1).any(|oy| {
                            let yy = py + oy;
                            yy >= 0
                                && yy < h as isize
                                && dark_mask[yy as usize * w + x] == 1
                        });
                        if found {
                            hits += 1;
                        }
                    }
                    let score = hits as f32 - (dy - prev_dy).abs() * 0.35;
                    if score > best_score {
                        best_score = score;
                        best_hits = hits;
                        best_dy = dy;
                    }
                }

                let next_y = cur_y + best_dy;
                if next_y < 4.0 || next_y >= (h as f32 - 4.0) {
                    break;
                }
                let min_req = (step_w * 6 + 7) / 8;
                if best_hits >= min_req {
                    for x in cx..=nx {
                        let t = (x - cx) as f32 / step_w as f32;
                        let py = (cur_y + best_dy * t).round() as isize;
                        for oy in -1isize..=1 {
                            let yy = py + oy;
                            if yy >= 0 && yy < h as isize {
                                let idx = yy as usize * w + x;
                                if dark_mask[idx] == 1 {
                                    h_mask[idx] = 1;
                                }
                            }
                        }
                    }
                    let s = (nx / SAMPLE_STEP).min(num_samples - 1);
                    ln.y_samples[s] = Some(next_y);
                    ln.x_max = ln.x_max.max(nx);
                    cur_y = next_y;
                    prev_dy = prev_dy * 0.4 + best_dy * 0.6;
                    cx = nx;
                } else {
                    break;
                }
            }
        }
    }
}

/// Checks if a real horizontal grid line actually crosses span [x0, x1] (for merged multi-row cell detection).
fn hline_crosses_span(cv: &PreprocessedCv, hl: &HLine, x0: usize, x1: usize) -> bool {
    let span = x1.saturating_sub(x0);
    if span <= 16 {
        return true;
    }
    // If this detected HLine itself already spans >= 50% of [x0, x1], it is definitely a real divider
    let overlap = x1.min(hl.x_max).saturating_sub(x0.max(hl.x_min));
    if overlap * 2 >= span {
        return true;
    }
    let w = cv.norm_gray.width() as usize;
    let h = cv.norm_gray.height() as usize;
    let raw = cv.norm_gray.as_raw();
    let xs = (x0 + 5).min(w);
    let xe = x1.saturating_sub(5).min(w);
    if xe <= xs + 8 {
        return true;
    }
    let mut hits = 0usize;
    let mut total = 0usize;
    for x in (xs..xe).step_by(2) {
        total += 1;
        let ym = hl.y_at(x).round() as isize;
        let found = (-4isize..=4).any(|dy| {
            let yy = ym + dy;
            yy >= 0
                && yy < h as isize
                && (cv.h_mask[yy as usize * w + x] == 1 || raw[yy as usize * w + x] < 214)
        });
        if found {
            hits += 1;
        }
    }
    total > 0 && hits * 100 >= total * 32
}

fn detect_v_lines(mask: &[u8], w: usize, h: usize) -> (Vec<u8>, Vec<VLine>) {
    let min_run = (h / 18).max(40);
    let mut v_mask = vec![0u8; w * h];

    for x in 0..w {
        let mut y = 0usize;
        while y < h {
            if mask[y * w + x] == 1 {
                let start = y;
                let mut last_dark = y;
                y += 1;
                while y < h {
                    if mask[y * w + x] == 1 {
                        last_dark = y;
                        y += 1;
                    } else if y - last_dark <= 5 {
                        y += 1;
                    } else {
                        break;
                    }
                }
                if last_dark + 1 - start >= min_run {
                    for ry in start..=last_dark {
                        v_mask[ry * w + x] = 1;
                    }
                }
            } else {
                y += 1;
            }
        }
    }

    let mut visited = vec![0u8; w * h];
    let mut lines = Vec::new();
    let mut queue = VecDeque::new();
    let num_samples = (h + SAMPLE_STEP - 1) / SAMPLE_STEP;
    let min_span = (h / 10).max(70);

    for x0 in 0..w {
        for y0 in 0..h {
            let idx0 = y0 * w + x0;
            if v_mask[idx0] == 0 || visited[idx0] == 1 {
                continue;
            }
            visited[idx0] = 1;
            queue.push_back((x0, y0));
            let mut pts = Vec::new();
            while let Some((cx, cy)) = queue.pop_front() {
                pts.push((cx, cy));
                for dx in -2isize..=2 {
                    let nx = cx as isize + dx;
                    if nx < 0 || nx >= w as isize {
                        continue;
                    }
                    for dy in -4isize..=4 {
                        let ny = cy as isize + dy;
                        if ny < 0 || ny >= h as isize {
                            continue;
                        }
                        let nidx = ny as usize * w + nx as usize;
                        if v_mask[nidx] == 1 && visited[nidx] == 0 {
                            visited[nidx] = 1;
                            queue.push_back((nx as usize, ny as usize));
                        }
                    }
                }
            }

            let mut y_min = usize::MAX;
            let mut y_max = 0usize;
            let mut x_sum = 0.0f64;
            let mut bin_sum = vec![0.0f32; num_samples];
            let mut bin_cnt = vec![0u32; num_samples];

            for &(px, py) in &pts {
                y_min = y_min.min(py);
                y_max = y_max.max(py);
                x_sum += px as f64;
                let s = (py / SAMPLE_STEP).min(num_samples - 1);
                bin_sum[s] += px as f32;
                bin_cnt[s] += 1;
            }

            if y_max.saturating_sub(y_min) < min_span {
                continue;
            }
            let x_avg = (x_sum / pts.len() as f64) as f32;
            if x_avg < 6.0 || x_avg > (w as f32 - 6.0) {
                continue;
            }
            let mut x_samples: Vec<Option<f32>> = (0..num_samples)
                .map(|i| {
                    if bin_cnt[i] > 0 {
                        Some(bin_sum[i] / bin_cnt[i] as f32)
                    } else {
                        None
                    }
                })
                .collect();
            fill_profile_gaps(&mut x_samples, x_avg);

            lines.push(VLine {
                y_min,
                y_max,
                x_avg,
                x_samples,
            });
        }
    }

    lines.sort_by(|a, b| a.x_avg.partial_cmp(&b.x_avg).unwrap());
    let mut merged: Vec<VLine> = Vec::new();
    for ln in lines {
        if let Some(last) = merged.last_mut() {
            let overlap = ln.y_min.max(last.y_min) < ln.y_max.min(last.y_max);
            if (ln.x_avg - last.x_avg).abs() < 8.0 && overlap {
                last.y_min = last.y_min.min(ln.y_min);
                last.y_max = last.y_max.max(ln.y_max);
                last.x_avg = (last.x_avg + ln.x_avg) * 0.5;
                for i in 0..last.x_samples.len().min(ln.x_samples.len()) {
                    if let (Some(a), Some(b)) = (last.x_samples[i], ln.x_samples[i]) {
                        last.x_samples[i] = Some((a + b) * 0.5);
                    }
                }
                continue;
            }
        }
        merged.push(ln);
    }

    (v_mask, merged)
}

fn fill_profile_gaps(samples: &mut [Option<f32>], fallback: f32) {
    let n = samples.len();
    if n == 0 {
        return;
    }
    let first_some = samples.iter().position(|s| s.is_some());
    let Some(mut last_idx) = first_some else {
        for s in samples.iter_mut() {
            *s = Some(fallback);
        }
        return;
    };
    let first_val = samples[last_idx].unwrap();
    for i in 0..last_idx {
        samples[i] = Some(first_val);
    }
    for i in (last_idx + 1)..n {
        if let Some(val) = samples[i] {
            let prev = samples[last_idx].unwrap();
            let span = (i - last_idx) as f32;
            for k in (last_idx + 1)..i {
                let t = (k - last_idx) as f32 / span;
                samples[k] = Some(prev * (1.0 - t) + val * t);
            }
            last_idx = i;
        }
    }
    let tail_val = samples[last_idx].unwrap();
    for i in (last_idx + 1)..n {
        samples[i] = Some(tail_val);
    }
}

fn vline_crosses_band_curved(
    cv: &PreprocessedCv,
    vl: &VLine,
    ht: &HLine,
    hb: &HLine,
) -> bool {
    let xm = vl.x_avg.round().max(0.0) as usize;
    let y_top = ht.y_at(xm);
    let y_bot = hb.y_at(xm);
    let w = cv.norm_gray.width() as usize;
    let h = cv.norm_gray.height() as usize;
    let y0 = (y_top + 5.0).max(0.0) as usize;
    let y1 = ((y_bot - 5.0).max(y0 as f32 + 1.0) as usize).min(h);
    if y1 <= y0 {
        return false;
    }
    let mut hits = 0usize;
    let mut total = 0usize;
    for y in y0..y1 {
        total += 1;
        let x = vl.x_at(y).round() as isize;
        let mut found = false;
        for dx in -3isize..=3 {
            let nx = x + dx;
            if nx >= 0 && nx < w as isize && cv.v_mask[y * w + nx as usize] == 1 {
                found = true;
                break;
            }
        }
        if found {
            hits += 1;
        }
    }
    total > 0 && hits * 100 >= total * 62
}

fn enhance_and_pad_crop(sub: &GrayImage) -> RgbImage {
    let cw = sub.width() as usize;
    let ch = sub.height() as usize;
    if cw == 0 || ch == 0 {
        return DynamicImage::ImageLuma8(sub.clone()).to_rgb8();
    }

    // Build 256-bin histogram to find robust background (p85) & ink (p5 of dark pixels)
    let raw = sub.as_raw();
    let mut hist = [0usize; 256];
    for &p in raw {
        hist[p as usize] += 1;
    }
    let total = raw.len().max(1);
    let p85_target = (total * 85) / 100;
    let mut acc = 0usize;
    let mut bg_val = 240u8;
    for (v, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= p85_target {
            bg_val = (v as u8).max(145);
            break;
        }
    }

    let dark_cutoff = bg_val.saturating_sub(24) as usize;
    let dark_total: usize = hist[..=dark_cutoff].iter().sum();
    let mut ink_val = 30u8;
    if dark_total >= 4 {
        let p8_target = (dark_total * 8) / 100;
        let mut dacc = 0usize;
        for (v, &c) in hist[..=dark_cutoff].iter().enumerate() {
            dacc += c;
            if dacc >= p8_target {
                ink_val = v as u8;
                break;
            }
        }
    }
    let hi_bound = bg_val.saturating_sub(6).max(ink_val.saturating_add(30)) as f32;
    let lo_bound = ink_val as f32;
    let span = (hi_bound - lo_bound).max(20.0);

    let mut lut = [255u8; 256];
    for v in 0..256 {
        let vf = v as f32;
        if vf <= lo_bound {
            lut[v] = 0;
        } else if vf >= hi_bound {
            lut[v] = 255;
        } else {
            let t = ((vf - lo_bound) / span).clamp(0.0, 1.0);
            lut[v] = (t * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    let mut stretched = vec![255u8; raw.len()];
    for (i, &p) in raw.iter().enumerate() {
        stretched[i] = lut[p as usize];
    }

    let contrast_img = GrayImage::from_raw(cw as u32, ch as u32, stretched)
        .unwrap_or_else(|| sub.clone());

    // Scale text directly so height + vertical padding == 48px (1:1 match with PP-OCRv5 SVTR)
    let target_text_h = 36u32;
    let factor = target_text_h as f32 / (ch as f32).max(1.0);
    let scaled = if (factor - 1.0).abs() > 0.06 {
        let nw = ((cw as f32 * factor).round() as u32).max(2);
        imageops::resize(&contrast_img, nw, target_text_h, imageops::FilterType::CatmullRom)
    } else {
        contrast_img
    };

    let pad_x = 8u32;
    let pad_y = (48u32.saturating_sub(scaled.height())) / 2;
    let out_h = (scaled.height() + pad_y * 2).max(48);
    let mut padded = GrayImage::from_pixel(scaled.width() + pad_x * 2, out_h, Luma([255u8]));
    imageops::overlay(&mut padded, &scaled, pad_x as i64, pad_y as i64);
    DynamicImage::ImageLuma8(padded).to_rgb8()
}

#[inline]
fn is_isolated_speck(raw: &[u8], w: usize, h: usize, x: usize, y: usize) -> bool {
    if raw[y * w + x] >= 195 {
        return false;
    }
    let has_nbr = (y > 0 && raw[(y - 1) * w + x] < 215)
        || (y + 1 < h && raw[(y + 1) * w + x] < 215)
        || (x > 0 && raw[y * w + x - 1] < 215)
        || (x + 1 < w && raw[y * w + x + 1] < 215)
        || (y > 0 && x > 0 && raw[(y - 1) * w + x - 1] < 215)
        || (y > 0 && x + 1 < w && raw[(y - 1) * w + x + 1] < 215)
        || (y + 1 < h && x > 0 && raw[(y + 1) * w + x - 1] < 215)
        || (y + 1 < h && x + 1 < w && raw[(y + 1) * w + x + 1] < 215);
    !has_nbr
}

/// Checks if a cell interior has dark text ink (excluding curved border lines).
fn cell_ink_bounds(
    cv: &PreprocessedCv,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) -> Option<(usize, usize, usize, usize)> {
    cell_ink_bounds_curved(cv, x0, y0, x1, y1, None, None, None, None)
}

fn cell_ink_bounds_curved(
    cv: &PreprocessedCv,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    h_top: Option<&HLine>,
    h_bot: Option<&HLine>,
    v_left: Option<&VLine>,
    v_right: Option<&VLine>,
) -> Option<(usize, usize, usize, usize)> {
    let w = cv.norm_gray.width() as usize;
    let h = cv.norm_gray.height() as usize;
    let raw = cv.norm_gray.as_raw();

    let pad_x = if x1.saturating_sub(x0) >= 55 { 4usize } else { 2usize };
    let pad_y = 2usize;
    let ix0 = (x0 + pad_x).min(w);
    let iy0 = (y0 + pad_y).min(h);
    let ix1 = x1.saturating_sub(pad_x).min(w);
    let iy1 = y1.saturating_sub(pad_y).min(h);
    if ix1 <= ix0 + 4 || iy1 <= iy0 + 4 {
        return None;
    }

    let cell_h = iy1 - iy0;
    let cell_w = ix1 - ix0;
    let v_margin = if cell_w >= 55 { 4.2f32 } else { 2.8f32 };

    // Only strip long vertical border lines (v_mask == 1) touching outer edges (keeps narrow rooms & letters intact)
    let edge_scan = if cell_w >= 55 { 6usize } else { 3usize };
    let mut skip_left = 0usize;
    if cell_w >= 26 {
        for dx in 0..edge_scan {
            let x = ix0 + dx;
            let v_rows = (iy0..iy1).filter(|&y| cv.v_mask[y * w + x] == 1).count();
            if v_rows * 10 >= cell_h * 5 {
                skip_left = dx + 1;
            }
        }
    }
    let mut skip_right = 0usize;
    if cell_w >= 26 {
        for dx in 0..edge_scan {
            let x = ix1 - 1 - dx;
            let v_rows = (iy0..iy1).filter(|&y| cv.v_mask[y * w + x] == 1).count();
            if v_rows * 10 >= cell_h * 5 {
                skip_right = dx + 1;
            }
        }
    }

    let sx0 = (ix0 + skip_left).min(ix1);
    let sx1 = ix1.saturating_sub(skip_right).max(sx0);
    if sx1 <= sx0 + 2 {
        return None;
    }

    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut count = 0usize;

    for y in iy0..iy1 {
        let near_h_border = y < iy0 + 4 || y + 4 >= iy1;
        let x_lo_curve = v_left.map_or(sx0 as f32, |vl| vl.x_at(y) + v_margin);
        let x_hi_curve = v_right.map_or(sx1 as f32, |vr| vr.x_at(y) - v_margin);
        for x in sx0..sx1 {
            if (x as f32) < x_lo_curve || (x as f32) > x_hi_curve {
                continue;
            }
            if let (Some(ht), Some(hb)) = (h_top, h_bot) {
                if (y as f32) < ht.y_at(x) + 3.8 || (y as f32) > hb.y_at(x) - 3.8 {
                    continue;
                }
            }
            let idx = y * w + x;
            let near_v_border = x < sx0 + 4 || x + 4 >= sx1;
            if (near_h_border && cv.h_mask[idx] == 1) || (near_v_border && cv.v_mask[idx] == 1) {
                continue;
            }
            if raw[idx] < 204 && !is_isolated_speck(raw, w, h, x, y) {
                count += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    let min_ink = if cell_w < 55 { 7 } else { 9 };
    if count < min_ink || max_x < min_x || max_y < min_y || (max_y + 1 - min_y) < 5 {
        return None;
    }
    // Reject thin horizontal line remnants (e.g. wide & flat <= 4px tall)
    if (max_y + 1 - min_y) <= 4 && (max_x + 1 - min_x) > 12 {
        return None;
    }
    Some((min_x, min_y, max_x + 1, max_y + 1))
}

fn crop_clean_cell(
    cv: &PreprocessedCv,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) -> Vec<RgbImage> {
    crop_clean_cell_curved(cv, x0, x1, y0, y1, None, None, None, None)
}

fn crop_clean_cell_curved(
    cv: &PreprocessedCv,
    x0: usize,
    x1: usize,
    y0_fallback: usize,
    y1_fallback: usize,
    h_top: Option<&HLine>,
    h_bot: Option<&HLine>,
    v_left: Option<&VLine>,
    v_right: Option<&VLine>,
) -> Vec<RgbImage> {
    let w = cv.norm_gray.width() as usize;
    let h = cv.norm_gray.height() as usize;
    let xm = (x0 + x1) / 2;
    let (y0, y1) = match (h_top, h_bot) {
        (Some(ht), Some(hb)) => {
            let yt = ht.y_at(x0).min(ht.y_at(xm)).min(ht.y_at(x1)).floor().max(0.0) as usize;
            let yb = hb.y_at(x0).max(hb.y_at(xm)).max(hb.y_at(x1)).ceil().min(h as f32) as usize;
            (yt, yb)
        }
        _ => (y0_fallback, y1_fallback),
    };

    let Some((bx0, by0, bx1, by1)) =
        cell_ink_bounds_curved(cv, x0, y0, x1, y1, h_top, h_bot, v_left, v_right)
    else {
        return Vec::new();
    };
    let raw = cv.norm_gray.as_raw();
    let v_margin = if x1.saturating_sub(x0) >= 55 { 4.2f32 } else { 2.8f32 };

    let cx0 = bx0.saturating_sub(3).max(x0 + 2);
    let cy0 = by0.saturating_sub(2).max(y0 + 1);
    let cx1 = (bx1 + 3).min(x1.saturating_sub(2)).min(w);
    let cy1 = (by1 + 2).min(y1.saturating_sub(1)).min(h);
    if cx1 <= cx0 + 2 || cy1 <= cy0 + 2 {
        return Vec::new();
    }

    let cell_h = cy1 - cy0;
    let mut line_ranges = vec![(cy0, cy1)];
    if cell_h >= 28 {
        let mut row_dark = Vec::with_capacity(cell_h);
        for y in cy0..cy1 {
            let x_lo_curve = v_left.map_or(cx0 as f32, |vl| vl.x_at(y) + v_margin);
            let x_hi_curve = v_right.map_or(cx1 as f32, |vr| vr.x_at(y) - v_margin);
            let mut d = 0usize;
            for x in cx0..cx1 {
                if (x as f32) < x_lo_curve || (x as f32) > x_hi_curve {
                    continue;
                }
                if let (Some(ht), Some(hb)) = (h_top, h_bot) {
                    if (y as f32) < ht.y_at(x) + 3.8 || (y as f32) > hb.y_at(x) - 3.8 {
                        continue;
                    }
                }
                let idx = y * w + x;
                if cv.h_mask[idx] == 0
                    && cv.v_mask[idx] == 0
                    && raw[idx] < 192
                    && !is_isolated_speck(raw, w, h, x, y)
                {
                    d += 1;
                }
            }
            row_dark.push(d);
        }
        let first_dark = row_dark.iter().position(|&d| d > 0).unwrap_or(0);
        let last_dark = row_dark.iter().rposition(|&d| d > 0).unwrap_or(cell_h.saturating_sub(1));
        let mut splits = Vec::new();
        let mut gap_start = None;
        if last_dark > first_dark + 8 {
            for i in (first_dark + 5)..=(last_dark - 5) {
                if row_dark[i] == 0 {
                    if gap_start.is_none() {
                        gap_start = Some(i);
                    }
                } else if let Some(gs) = gap_start {
                    if i - gs >= 3 {
                        splits.push(cy0 + (gs + i) / 2);
                    }
                    gap_start = None;
                }
            }
        }
        if !splits.is_empty() {
            let mut ranges = Vec::with_capacity(splits.len() + 1);
            let mut prev = cy0;
            for sy in splits {
                if sy > prev + 4 {
                    ranges.push((prev, sy));
                    prev = sy;
                }
            }
            if cy1 > prev + 4 {
                ranges.push((prev, cy1));
            }
            if !ranges.is_empty() {
                line_ranges = ranges;
            }
        }
    }

    let mut out_crops = Vec::with_capacity(line_ranges.len());
    for (ly0, ly1) in line_ranges {
        let mut ly0_eff = ly0;
        let mut ly1_eff = ly1;
        // Trim any lingering horizontal border rows (>= 42% dark across crop width) at top/bottom 6px
        for _ in 0..6 {
            if ly1_eff <= ly0_eff + 6 {
                break;
            }
            let top_dark = (cx0..cx1).filter(|&x| raw[ly0_eff * w + x] < 190).count();
            if top_dark * 100 >= (cx1 - cx0) * 42 {
                ly0_eff += 1;
            } else {
                break;
            }
        }
        for _ in 0..6 {
            if ly1_eff <= ly0_eff + 6 {
                break;
            }
            let bot_dark = (cx0..cx1).filter(|&x| raw[(ly1_eff - 1) * w + x] < 190).count();
            if bot_dark * 100 >= (cx1 - cx0) * 42 {
                ly1_eff -= 1;
            } else {
                break;
            }
        }
        let cw_chk = cx1 - cx0;
        let ch_chk = ly1_eff.saturating_sub(ly0_eff);
        // Skip thin horizontal line remnants (`cYlowb` / `____` / border strips), while keeping short x-height words (`ин.яз`)
        if ch_chk < 6 || (ch_chk < 8 && cw_chk > ch_chk * 8) {
            continue;
        }
        let cw = cw_chk as u32;
        let ch = ch_chk as u32;
        let mut sub = GrayImage::from_pixel(cw, ch, Luma([255u8]));
        for y in ly0_eff..ly1_eff {
            let near_h = y < ly0_eff + 4 || y + 4 >= ly1_eff;
            let x_lo_curve = v_left.map_or(cx0 as f32, |vl| vl.x_at(y) + v_margin);
            let x_hi_curve = v_right.map_or(cx1 as f32, |vr| vr.x_at(y) - v_margin);
            for x in cx0..cx1 {
                if (x as f32) < x_lo_curve || (x as f32) > x_hi_curve {
                    continue;
                }
                if let (Some(ht), Some(hb)) = (h_top, h_bot) {
                    if (y as f32) < ht.y_at(x) + 3.8 || (y as f32) > hb.y_at(x) - 3.8 {
                        continue;
                    }
                }
                let idx = y * w + x;
                let near_v = x < cx0 + 4 || x + 4 >= cx1;
                if (!near_h || cv.h_mask[idx] == 0) && (!near_v || cv.v_mask[idx] == 0) {
                    let px = raw[idx];
                    if px < 192 && is_isolated_speck(raw, w, h, x, y) {
                        continue;
                    }
                    sub.put_pixel((x - cx0) as u32, (y - ly0_eff) as u32, Luma([px]));
                }
            }
        }

        // Trim any vertical border bar remnant touching left/right outer edges of `sub`
        let sub_w = cw as usize;
        let sub_h = ch as usize;
        let sub_raw = sub.as_raw();
        let bar_pct = if x1.saturating_sub(x0) >= 55 { 62 } else { 80 };
        let mut sx_lo = 0usize;
        for _ in 0..6.min(sub_w / 3) {
            let dark = (0..sub_h)
                .filter(|&y| sub_raw[y * sub_w + sx_lo] < 188)
                .count();
            if dark * 100 >= sub_h * bar_pct {
                sx_lo += 1;
            } else {
                break;
            }
        }
        let mut sx_hi = sub_w;
        for _ in 0..6.min(sub_w / 3) {
            if sx_hi <= sx_lo + 4 {
                break;
            }
            let dark = (0..sub_h)
                .filter(|&y| sub_raw[y * sub_w + (sx_hi - 1)] < 188)
                .count();
            if dark * 100 >= sub_h * bar_pct {
                sx_hi -= 1;
            } else {
                break;
            }
        }
        // Trim any excess whitespace left after border removal and check final ink bounds
        let mut tx0 = sx_hi;
        let mut tx1 = sx_lo;
        let mut ty0 = sub_h;
        let mut ty1 = 0usize;
        let mut final_ink = 0usize;
        for y in 0..sub_h {
            for x in sx_lo..sx_hi {
                if sub_raw[y * sub_w + x] < 204 {
                    final_ink += 1;
                    tx0 = tx0.min(x);
                    tx1 = tx1.max(x + 1);
                    ty0 = ty0.min(y);
                    ty1 = ty1.max(y + 1);
                }
            }
        }
        let min_final = if x1.saturating_sub(x0) < 55 { 6 } else { 8 };
        if final_ink < min_final || ty1 <= ty0 + 4 || tx1 <= tx0 + 1 {
            continue;
        }
        let cx_l = tx0.saturating_sub(2).max(sx_lo);
        let cx_r = (tx1 + 2).min(sx_hi);
        let trimmed_sub = imageops::crop_imm(
            &sub,
            cx_l as u32,
            0,
            (cx_r - cx_l) as u32,
            sub_h as u32,
        )
        .to_image();
        out_crops.push(enhance_and_pad_crop(&trimmed_sub));
    }

    out_crops
}

/// Extracts top title / weekday / date crops above the detected table grid.
fn extract_header_strips(cv: &PreprocessedCv, table_top_y: usize) -> Vec<RgbImage> {
    let w = cv.norm_gray.width() as usize;
    let raw = cv.norm_gray.as_raw();
    let max_y = table_top_y.saturating_sub(3);
    if max_y < 14 {
        return Vec::new();
    }

    // Collect runs horizontally with wider tolerance (222) so faint dates like `26.11.2026` stay complete
    let mut row_has_ink = vec![false; max_y];
    for y in 4..max_y {
        let mut dark = 0usize;
        for x in 0..w {
            let idx = y * w + x;
            if cv.h_mask[idx] == 0 && cv.v_mask[idx] == 0 && raw[idx] < 222 {
                dark += 1;
            }
        }
        if dark >= 6 {
            row_has_ink[y] = true;
        }
    }

    let mut strips = Vec::new();
    let mut y = 0usize;
    while y < max_y {
        if row_has_ink[y] {
            let y0 = y;
            while y < max_y && (row_has_ink[y] || (y + 2 < max_y && (row_has_ink[y + 1] || row_has_ink[y + 2]))) {
                y += 1;
            }
            let y1 = y;
            if y1 - y0 >= 8 {
                // Cluster horizontal word runs cleanly (ignoring border artifacts near vertical grid lines)
                let x_lo = (w * 3) / 100;
                let x_hi = w - x_lo;
                let mut col_ink = vec![false; w];
                for x in x_lo..x_hi {
                    let has_dark = (y0..y1).any(|yy| {
                        let idx = yy * w + x;
                        cv.h_mask[idx] == 0 && cv.v_mask[idx] == 0 && raw[idx] < 222
                    });
                    col_ink[x] = has_dark;
                }
                let mut x = x_lo;
                while x < x_hi {
                    if col_ink[x] {
                        let sx0 = x;
                        let mut last_ink = x;
                        while x < x_hi {
                            if col_ink[x] {
                                last_ink = x;
                                x += 1;
                            } else if x - last_ink <= 45 {
                                x += 1;
                            } else {
                                break;
                            }
                        }
                        if last_ink > sx0 + 20 {
                            let cx0 = sx0.saturating_sub(8);
                            let cy0 = y0.saturating_sub(4);
                            let cx1 = (last_ink + 9).min(w);
                            let cy1 = (y1 + 4).min(max_y);
                            let cw = (cx1 - cx0) as u32;
                            let ch = (cy1 - cy0) as u32;
                            let mut sub = GrayImage::from_pixel(cw, ch, Luma([255u8]));
                            for yy in cy0..cy1 {
                                for xx in cx0..cx1 {
                                    let idx = yy * w + xx;
                                    if cv.h_mask[idx] == 0 && cv.v_mask[idx] == 0 {
                                        sub.put_pixel((xx - cx0) as u32, (yy - cy0) as u32, Luma([raw[idx]]));
                                    }
                                }
                            }
                            strips.push(enhance_and_pad_crop(&sub));
                        }
                    } else {
                        x += 1;
                    }
                }
            }
        } else {
            y += 1;
        }
    }
    strips
}

/// Pure CV table grid extractor: works for any number of columns (1..N) and row-blocks.
pub fn extract_table_cells(cv: &PreprocessedCv) -> Option<CvTableExtraction> {
    if cv.h_lines.len() < 4 || cv.v_lines.len() < 3 {
        return None;
    }

    let w = cv.norm_gray.width() as usize;
    let h = cv.norm_gray.height() as usize;

    // 1. Keep HLines that span >= 20% of max HLine span (keeps partial/faint top header lines)
    let max_h_span = cv.h_lines.iter().map(|l| l.x_max - l.x_min).max().unwrap_or(0);
    let mut owned_h: Vec<HLine> = cv
        .h_lines
        .iter()
        .filter(|l| (l.x_max - l.x_min) * 5 >= max_h_span)
        .cloned()
        .collect();
    if owned_h.len() < 3 {
        return None;
    }
    // Synthesize top border line ONLY if VLines actually extend noticeably ABOVE owned_h[0] (washed-out top border)
    let mut pitches: Vec<f32> = owned_h
        .windows(2)
        .map(|w| w[1].y_avg - w[0].y_avg)
        .filter(|&d| d >= 14.0 && d <= 80.0)
        .collect();
    pitches.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median_pitch = pitches.get(pitches.len() / 2).copied().unwrap_or(32.0);
    if owned_h[0].y_avg > median_pitch + 18.0 {
        let cand_y0 = (owned_h[0].y_avg - median_pitch * 1.15).max(4.0) as usize;
        let cand_y1 = (owned_h[0].y_avg - 3.0).max(cand_y0 as f32 + 4.0) as usize;
        let x0_check = owned_h.iter().map(|l| l.x_min).min().unwrap_or(0);
        let x1_check = owned_h.iter().map(|l| l.x_max).max().unwrap_or(w);
        // Require >= 2 INTERIOR vertical lines to extend above owned_h[0] (ignore page-edge lines)
        let v_above_top = cv
            .v_lines
            .iter()
            .filter(|v| {
                v.x_avg > x0_check as f32 + 50.0
                    && v.x_avg < x1_check as f32 - 50.0
                    && (v.y_min as f32) < owned_h[0].y_avg - 15.0
            })
            .count();
        if v_above_top >= 2 && cell_ink_bounds(cv, x0_check, cand_y0, x1_check, cand_y1).is_some() {
            let synth_y = (owned_h[0].y_avg - median_pitch).max(2.0);
            let num_h_samples = (w + SAMPLE_STEP - 1) / SAMPLE_STEP;
            owned_h.insert(
                0,
                HLine {
                    x_min: x0_check,
                    x_max: x1_check,
                    y_avg: synth_y,
                    y_samples: vec![Some(synth_y); num_h_samples],
                },
            );
        }
    }
    let table_h: Vec<&HLine> = owned_h.iter().collect();
    if table_h.len() < 4 {
        return None;
    }

    let table_top_y = table_h.first()?.y_avg.round().max(0.0) as usize;
    let table_x0 = table_h.iter().map(|l| l.x_min).min().unwrap_or(0);
    let table_x1 = table_h.iter().map(|l| l.x_max).max().unwrap_or(w);
    let table_w = table_x1.saturating_sub(table_x0).max(1) as f32;

    // Keep VLines inside table horizontal bounds, and synthesize missing outer left/right borders if clipped
    let mut owned_v: Vec<VLine> = cv
        .v_lines
        .iter()
        .filter(|v| v.x_avg >= table_x0 as f32 - 12.0 && v.x_avg <= table_x1 as f32 + 12.0)
        .cloned()
        .collect();
    if owned_v.len() < 2 {
        return None;
    }
    let y_bot_all = table_h.last()?.y_avg.round().min(h as f32) as usize;
    let num_v_samples = (h + SAMPLE_STEP - 1) / SAMPLE_STEP;
    if owned_v.first().map_or(false, |v| v.x_avg - table_x0 as f32 > 16.0) {
        owned_v.insert(
            0,
            VLine {
                y_min: table_top_y,
                y_max: y_bot_all,
                x_avg: table_x0 as f32,
                x_samples: vec![Some(table_x0 as f32); num_v_samples],
            },
        );
    }
    if owned_v.last().map_or(false, |v| table_x1 as f32 - v.x_avg > 16.0) {
        owned_v.push(VLine {
            y_min: table_top_y,
            y_max: y_bot_all,
            x_avg: table_x1 as f32,
            x_samples: vec![Some(table_x1 as f32); num_v_samples],
        });
    }
    let table_v: Vec<&VLine> = owned_v.iter().collect();
    if table_v.len() < 3 {
        return None;
    }

    // 2. For each horizontal band between consecutive HLines, find active vertical dividers
    #[derive(Debug, Clone)]
    struct BandInfo {
        h_idx: usize,
        y_top: f32,
        y_bot: f32,
        active_v: Vec<usize>, // indices into table_v
        has_ink: bool,
    }

    let mut bands: Vec<BandInfo> = Vec::new();
    for i in 0..table_h.len() - 1 {
        let y_top = table_h[i].y_avg;
        let y_bot = table_h[i + 1].y_avg;
        let bh = y_bot - y_top;
        if bh < 12.0 {
            continue;
        }

        let mut active_v = Vec::new();
        for (vi, vl) in table_v.iter().enumerate() {
            if vline_crosses_band_curved(cv, vl, table_h[i], table_h[i + 1]) {
                active_v.push(vi);
            }
        }
        if active_v.len() < 2 {
            continue;
        }

        // Check if band has any ink
        let mut any_ink = false;
        for s in 0..active_v.len() - 1 {
            let vl = table_v[active_v[s]];
            let vr = table_v[active_v[s + 1]];
            let ym = ((y_top + y_bot) * 0.5) as usize;
            let x0 = vl.x_at(ym).round().max(0.0) as usize;
            let x1 = vr.x_at(ym).round().min(w as f32) as usize;
            let xm = (x0 + x1) / 2;
            let yt = table_h[i].y_at(xm).round().max(0.0) as usize;
            let yb = table_h[i + 1].y_at(xm).round().min(h as f32) as usize;
            if cell_ink_bounds(cv, x0, yt, x1, yb).is_some() {
                any_ink = true;
                break;
            }
        }

        bands.push(BandInfo {
            h_idx: i,
            y_top,
            y_bot,
            active_v,
            has_ink: any_ink,
        });
    }

    if bands.len() < 2 {
        return None;
    }

    // Ensure virtual outer left/right indices are included in active_v if missing at edges
    for b in &mut bands {
        if b.active_v.first().copied() != Some(0) && owned_v[0].x_avg <= table_x0 as f32 + 6.0 {
            b.active_v.insert(0, 0);
        }
        let last_vi = table_v.len() - 1;
        if b.active_v.last().copied() != Some(last_vi)
            && owned_v[last_vi].x_avg >= table_x1 as f32 - 6.0
        {
            b.active_v.push(last_vi);
        }
    }

    // Separate full-width table title rows (only 1 cell spanning >70% of table width) if any
    let mut header_strips = extract_header_strips(cv, table_top_y);
    let mut filtered_bands = Vec::with_capacity(bands.len());
    for b in bands {
        if b.has_ink && b.active_v.len() == 2 {
            let x0 = table_v[b.active_v[0]].x_avg as usize;
            let x1 = table_v[b.active_v[1]].x_avg as usize;
            if (x1.saturating_sub(x0) as f32) > table_w * 0.70 {
                let y0 = b.y_top.round().max(0.0) as usize;
                let y1 = b.y_bot.round().min(h as f32) as usize;
                header_strips.extend(crop_clean_cell(cv, x0, y0, x1, y1));
                continue;
            }
        }
        filtered_bands.push(b);
    }
    let bands = filtered_bands;
    if bands.len() < 2 {
        return None;
    }

    // 3. Identify major class-column boundaries purely by CV:
    //    A merged class-header band has NO narrow sub-column cells (every cell width >= 11% of table_w),
    //    whereas a lesson band has narrow sub-columns (e.g. lesson number < 8% of table_w).
    // Ignore tiny outer scan-edge slivers (< 28px wide) when deciding if a band is a merged header
    let is_wide_only_band = |b: &BandInfo| -> bool {
        if !b.has_ink || b.active_v.len() < 2 {
            return false;
        }
        let mut wide_cnt = 0usize;
        let mut narrow_cnt = 0usize;
        for s in 0..b.active_v.len() - 1 {
            let cw = table_v[b.active_v[s + 1]].x_avg - table_v[b.active_v[s]].x_avg;
            if cw < 28.0 {
                continue;
            }
            if cw >= table_w * 0.11 {
                wide_cnt += 1;
            } else if cw < table_w * 0.08 {
                narrow_cnt += 1;
            }
        }
        wide_cnt >= 2 && wide_cnt > narrow_cnt
    };

    let has_merged_headers = bands
        .iter()
        .any(|b| b.active_v.len() >= 3 && is_wide_only_band(b));

    // Build major class-column boundaries [v_idx_start, v_idx_end]
    let major_v_indices: Vec<usize> = if has_merged_headers {
        // Vertical lines active in wide-only (merged header) bands ARE the class-block dividers!
        // Also verify they span most of the table height (present in >= 50% of bands) so a single stray gap doesn't create a fake column.
        let mut hdr_counts = vec![0usize; table_v.len()];
        let mut merged_count = 0usize;
        for b in &bands {
            if b.active_v.len() >= 3 && is_wide_only_band(b) {
                merged_count += 1;
                for &vi in &b.active_v {
                    hdr_counts[vi] += 1;
                }
            }
        }
        let mut band_counts = vec![0usize; table_v.len()];
        for b in &bands {
            for &vi in &b.active_v {
                band_counts[vi] += 1;
            }
        }
        let mut majors: Vec<usize> = (0..table_v.len())
            .filter(|&vi| {
                (hdr_counts[vi] * 2 >= merged_count.max(1))
                    && (band_counts[vi] * 3 >= bands.len())
            })
            .collect();
        if majors.first().copied() != Some(0) {
            majors.insert(0, 0);
        }
        if majors.last().copied() != Some(table_v.len() - 1) {
            majors.push(table_v.len() - 1);
        }
        // Score-ranked suppression when two candidate dividers are too close (< 12% of table_w),
        // so full-height major dividers ALWAYS beat partial room/lesson sub-dividers!
        let last_v = table_v.len() - 1;
        let min_major_sep = table_w * 0.12;
        let mut interior: Vec<usize> = majors
            .into_iter()
            .filter(|&vi| vi > 0 && vi < last_v)
            .collect();
        interior.sort_by(|&a, &b| {
            let sa = (
                hdr_counts[a],
                band_counts[a],
                table_v[a].y_max.saturating_sub(table_v[a].y_min),
            );
            let sb = (
                hdr_counts[b],
                band_counts[b],
                table_v[b].y_max.saturating_sub(table_v[b].y_min),
            );
            sb.cmp(&sa)
        });
        let mut clean_majors = vec![0usize, last_v];
        for vi in interior {
            let xv = table_v[vi].x_avg;
            let too_close = clean_majors
                .iter()
                .any(|&acc| (table_v[acc].x_avg - xv).abs() < min_major_sep);
            if !too_close {
                clean_majors.push(vi);
            }
        }
        clean_majors.sort_unstable();
        clean_majors
    } else {
        // Non-merged headers: detect repeating (narrow, wide, narrow) sub-columns by width
        let sub_widths: Vec<f32> = (0..table_v.len() - 1)
            .map(|i| table_v[i + 1].x_avg - table_v[i].x_avg)
            .collect();
        let wide_thresh = table_w * 0.10;
        let mut majors = vec![0usize];
        let mut i = 0usize;
        while i < sub_widths.len() {
            if sub_widths[i] >= wide_thresh {
                let end_v = if i + 1 < sub_widths.len() && sub_widths[i + 1] < sub_widths[i] * 0.65 {
                    i + 2
                } else {
                    i + 1
                };
                if *majors.last().unwrap() != end_v {
                    majors.push(end_v);
                }
                i = end_v;
            } else {
                i += 1;
            }
        }
        if *majors.last().unwrap() != table_v.len() - 1 {
            majors.push(table_v.len() - 1);
        }
        majors
    };

    if major_v_indices.len() < 2 {
        return None;
    }

    let num_class_cols = major_v_indices.len() - 1;

    // 4. Segment bands into row-blocks
    let mut blocks: Vec<(Option<usize>, Vec<usize>)> = Vec::new();
    let mut cur_header: Option<usize> = None;
    let mut cur_lessons: Vec<usize> = Vec::new();

    for (bi, b) in bands.iter().enumerate() {
        let is_merged_header = has_merged_headers && b.active_v.len() >= 3 && is_wide_only_band(b);

        if !b.has_ink {
            // Blank separator row closes current block if it had lessons
            if cur_header.is_some() || !cur_lessons.is_empty() {
                blocks.push((cur_header, std::mem::take(&mut cur_lessons)));
                cur_header = None;
            }
            continue;
        }

        if is_merged_header {
            if cur_header.is_some() || !cur_lessons.is_empty() {
                blocks.push((cur_header, std::mem::take(&mut cur_lessons)));
                cur_lessons.clear();
            }
            cur_header = Some(bi);
        } else {
            if !has_merged_headers && cur_header.is_none() && cur_lessons.is_empty() {
                cur_header = Some(bi);
            } else {
                cur_lessons.push(bi);
            }
        }
    }
    if cur_header.is_some() || !cur_lessons.is_empty() {
        blocks.push((cur_header, cur_lessons));
    }

    if blocks.is_empty() {
        return None;
    }

    // Precompute typical internal sub-column relative positions per class_col across all lesson bands
    // so if one block had faint/washed-out internal dividers (e.g. glare at top), it borrows from another block in the same column.
    let mut col_sub_rel: Vec<Vec<f32>> = vec![Vec::new(); num_class_cols];
    for class_col in 0..num_class_cols {
        let v_start = major_v_indices[class_col];
        let v_end = major_v_indices[class_col + 1];
        let col_x0 = table_v[v_start].x_avg;
        let col_w = (table_v[v_end].x_avg - col_x0).max(1.0);
        let mut best_rels: Vec<f32> = Vec::new();
        for (_, lesson_bis) in &blocks {
            for &lbi in lesson_bis {
                let lb = &bands[lbi];
                let internals: Vec<f32> = lb
                    .active_v
                    .iter()
                    .copied()
                    .filter(|&vi| vi > v_start && vi < v_end)
                    .map(|vi| (table_v[vi].x_avg - col_x0) / col_w)
                    .collect();
                if internals.len() > best_rels.len() {
                    best_rels = internals;
                }
            }
        }
        col_sub_rel[class_col] = best_rels;
    }

    // 5. Extract clean ink-trimmed crops for every populated cell in every block
    let mut cells = Vec::new();
    let mut header_rects = Vec::new();
    let mut slot_rects = Vec::new();

    for (block_row, (hdr_bi_opt, lesson_bis)) in blocks.iter().enumerate() {
        for class_col in 0..num_class_cols {
            let v_start = major_v_indices[class_col];
            let v_end = major_v_indices[class_col + 1];

            let sx0 = table_v[v_start].x_avg.round().max(0.0) as usize;
            let sx1 = table_v[v_end].x_avg.round().min(w as f32) as usize;
            let sy0 = hdr_bi_opt
                .map(|hbi| bands[hbi].y_top)
                .or_else(|| lesson_bis.first().map(|&lbi| bands[lbi].y_top))
                .unwrap_or(0.0)
                .round()
                .max(0.0) as usize;
            let sy1 = lesson_bis
                .last()
                .map(|&lbi| bands[lbi].y_bot)
                .or_else(|| hdr_bi_opt.map(|hbi| bands[hbi].y_bot))
                .unwrap_or(h as f32)
                .round()
                .min(h as f32) as usize;
            if sx1 > sx0 + 20 && sy1 > sy0 + 20 {
                slot_rects.push(SlotRect {
                    block_row,
                    class_col,
                    x0: sx0,
                    y0: sy0,
                    x1: sx1,
                    y1: sy1,
                    sub_rels: col_sub_rel[class_col].clone(),
                });
            }

            // Extract ClassHeader cell
            if let Some(hbi) = hdr_bi_opt {
                let hb = &bands[*hbi];
                let ym = ((hb.y_top + hb.y_bot) * 0.5) as usize;
                let x0 = table_v[v_start].x_at(ym).round().max(0.0) as usize;
                let x1 = table_v[v_end].x_at(ym).round().min(w as f32) as usize;
                let xm = (x0 + x1) / 2;
                let y0 = table_h[hb.h_idx].y_at(xm).round().max(0.0) as usize;
                let y1 = table_h[hb.h_idx + 1].y_at(xm).round().min(h as f32) as usize;
                header_rects.push((block_row, class_col, x0, y0, x1, y1));
                let (hdr_x0, hdr_x1) = if x1 > x0 + 220 {
                    let margin = ((x1 - x0) * 20) / 100;
                    (x0 + margin, x1 - margin)
                } else {
                    (x0, x1)
                };
                for crop in crop_clean_cell_curved(
                    cv,
                    hdr_x0,
                    hdr_x1,
                    y0,
                    y1,
                    Some(table_h[hb.h_idx]),
                    Some(table_h[hb.h_idx + 1]),
                    Some(table_v[v_start]),
                    Some(table_v[v_end]),
                ) {
                    cells.push(ExtractedCellCrop {
                        block_row,
                        class_col,
                        lesson_row: 0,
                        lesson_row_end: 0,
                        role: CellRole::ClassHeader,
                        crop,
                    });
                }
            }

            // Build per-row sub-boxes first so vertically merged multi-row cells (e.g. rows 1-3 exams) stay intact
            #[derive(Clone)]
            struct RowSubCell<'a> {
                h_idx: usize,
                x0: usize,
                y0: usize,
                x1: usize,
                y1: usize,
                vl: Option<&'a VLine>,
                vr: Option<&'a VLine>,
            }
            let mut row_nums: Vec<Vec<RowSubCell>> = vec![Vec::new(); lesson_bis.len()];
            let mut row_subjs: Vec<Option<RowSubCell>> = Vec::with_capacity(lesson_bis.len());
            let mut row_rooms: Vec<Option<RowSubCell>> = Vec::with_capacity(lesson_bis.len());

            for (l_idx, &lbi) in lesson_bis.iter().enumerate() {
                let lb = &bands[lbi];
                let ym = ((lb.y_top + lb.y_bot) * 0.5) as usize;
                let x_left = table_v[v_start].x_at(ym).round().max(0.0) as usize;
                let x_right = table_v[v_end].x_at(ym).round().min(w as f32) as usize;
                if x_right <= x_left + 10 {
                    row_subjs.push(None);
                    row_rooms.push(None);
                    continue;
                }

                let col_w_f = (x_right - x_left) as f32;
                let mut x_splits: Vec<(usize, Option<&VLine>)> =
                    vec![(x_left, Some(table_v[v_start]))];
                for &vi in &lb.active_v {
                    if vi > v_start && vi < v_end {
                        let xv = table_v[vi].x_at(ym).round().max(0.0) as usize;
                        let prev = x_splits.last().unwrap().0;
                        let rel = (xv.saturating_sub(x_left)) as f32 / col_w_f;
                        if x_splits.len() >= 2 && rel > 0.65 && xv.saturating_sub(prev) < 60 {
                            continue;
                        }
                        if xv > prev + 8 && xv + 8 < x_right {
                            x_splits.push((xv, Some(table_v[vi])));
                        }
                    }
                }
                if x_splits.len() <= col_sub_rel[class_col].len() && !col_sub_rel[class_col].is_empty() {
                    let cw = (x_right - x_left) as f32;
                    for &rel in &col_sub_rel[class_col] {
                        let xv = x_left + (cw * rel).round() as usize;
                        let near_existing = x_splits.iter().any(|&(ex, _)| ex.abs_diff(xv) < 20);
                        if !near_existing && xv > x_left + 8 && xv + 8 < x_right {
                            x_splits.push((xv, None));
                        }
                    }
                    x_splits.sort_by_key(|&(x, _)| x);
                }
                x_splits.push((x_right, Some(table_v[v_end])));

                let sub_boxes: Vec<(usize, usize, usize, usize, Option<&VLine>, Option<&VLine>)> =
                    x_splits
                        .windows(2)
                        .map(|pair| {
                            let (x0, vl) = pair[0];
                            let (x1, vr) = pair[1];
                            let xm = (x0 + x1) / 2;
                            let y0 = table_h[lb.h_idx].y_at(xm).round().max(0.0) as usize;
                            let y1 = table_h[lb.h_idx + 1].y_at(xm).round().min(h as f32) as usize;
                            (x0, y0, x1, y1, vl, vr)
                        })
                        .collect();

                let subj_si = sub_boxes
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, (x0, _, x1, _, _, _))| x1.saturating_sub(*x0))
                    .map(|(i, _)| i)
                    .unwrap_or(0);

                let mut subj_cell = None;
                let mut room_cell = None;
                for (si, &(x0, y0, x1, y1, vl, vr)) in sub_boxes.iter().enumerate() {
                    let sc = RowSubCell {
                        h_idx: lb.h_idx,
                        x0,
                        y0,
                        x1,
                        y1,
                        vl,
                        vr,
                    };
                    if si == subj_si {
                        subj_cell = Some(sc);
                    } else if si < subj_si {
                        row_nums[l_idx].push(sc);
                    } else if room_cell
                        .as_ref()
                        .map_or(true, |prev: &RowSubCell| (sc.x1 - sc.x0) > (prev.x1 - prev.x0))
                    {
                        room_cell = Some(sc);
                    }
                }
                row_subjs.push(subj_cell);
                row_rooms.push(room_cell);
            }

            // Emit LessonNum crops row by row
            for (l_idx, nums) in row_nums.iter().enumerate() {
                for sc in nums {
                    for crop in crop_clean_cell_curved(
                        cv,
                        sc.x0,
                        sc.x1,
                        sc.y0,
                        sc.y1,
                        Some(table_h[sc.h_idx]),
                        Some(table_h[sc.h_idx + 1]),
                        sc.vl,
                        sc.vr,
                    ) {
                        cells.push(ExtractedCellCrop {
                            block_row,
                            class_col,
                            lesson_row: l_idx + 1,
                            lesson_row_end: l_idx + 1,
                            role: CellRole::LessonNum,
                            crop,
                        });
                    }
                }
            }

            // Emit Subject and Room crops, merging vertically across consecutive rows where horizontal divider is absent
            let mut subj_merged_next = vec![false; lesson_bis.len()];
            {
                let mut r_start = 0usize;
                while r_start < row_subjs.len() {
                    let Some(ref first) = row_subjs[r_start] else {
                        r_start += 1;
                        continue;
                    };
                    let mut r_end = r_start;
                    let mut x0_m = first.x0;
                    let mut x1_m = first.x1;
                    while r_end + 1 < row_subjs.len() {
                        let Some(ref next_sc) = row_subjs[r_end + 1] else {
                            break;
                        };
                        let cur_h = row_subjs[r_end].as_ref().unwrap().h_idx;
                        if next_sc.h_idx != cur_h + 1 {
                            break;
                        }
                        if hline_crosses_span(cv, table_h[next_sc.h_idx], first.x0, first.x1) {
                            break;
                        }
                        subj_merged_next[r_end] = true;
                        r_end += 1;
                        x0_m = x0_m.min(next_sc.x0);
                        x1_m = x1_m.max(next_sc.x1);
                    }
                    let last = row_subjs[r_end].as_ref().unwrap();
                    for crop in crop_clean_cell_curved(
                        cv,
                        x0_m,
                        x1_m,
                        first.y0,
                        last.y1,
                        Some(table_h[first.h_idx]),
                        Some(table_h[last.h_idx + 1]),
                        first.vl,
                        first.vr,
                    ) {
                        cells.push(ExtractedCellCrop {
                            block_row,
                            class_col,
                            lesson_row: r_start + 1,
                            lesson_row_end: r_end + 1,
                            role: CellRole::Subject,
                            crop,
                        });
                    }
                    r_start = r_end + 1;
                }
            }
            {
                let mut r_start = 0usize;
                while r_start < row_rooms.len() {
                    let Some(ref first) = row_rooms[r_start] else {
                        r_start += 1;
                        continue;
                    };
                    let mut r_end = r_start;
                    let mut x0_m = first.x0;
                    let mut x1_m = first.x1;
                    while r_end + 1 < row_rooms.len() {
                        if !subj_merged_next[r_end] {
                            break;
                        }
                        let Some(ref next_sc) = row_rooms[r_end + 1] else {
                            break;
                        };
                        let cur_h = row_rooms[r_end].as_ref().unwrap().h_idx;
                        if next_sc.h_idx != cur_h + 1 {
                            break;
                        }
                        if hline_crosses_span(cv, table_h[next_sc.h_idx], first.x0, first.x1) {
                            break;
                        }
                        r_end += 1;
                        x0_m = x0_m.min(next_sc.x0);
                        x1_m = x1_m.max(next_sc.x1);
                    }
                    let last = row_rooms[r_end].as_ref().unwrap();
                    for crop in crop_clean_cell_curved(
                        cv,
                        x0_m,
                        x1_m,
                        first.y0,
                        last.y1,
                        Some(table_h[first.h_idx]),
                        Some(table_h[last.h_idx + 1]),
                        first.vl,
                        first.vr,
                    ) {
                        cells.push(ExtractedCellCrop {
                            block_row,
                            class_col,
                            lesson_row: r_start + 1,
                            lesson_row_end: r_end + 1,
                            role: CellRole::Room,
                            crop,
                        });
                    }
                    r_start = r_end + 1;
                }
            }
        }
    }

    if cells.is_empty() {
        return None;
    }

    Some(CvTableExtraction {
        table_top_y,
        num_class_cols,
        num_block_rows: blocks.len(),
        header_strips,
        cells,
        header_rects,
        slot_rects,
    })
}

/// Returns a copy of `norm_gray` with detected grid lines softly erased to white (255),
/// preventing table borders from touching or merging with letters during DBNet+SVTR OCR.
pub fn clean_grid_lines_for_ocr(cv: &PreprocessedCv) -> DynamicImage {
    let mut cleaned = cv.norm_gray.clone();
    let pixels = cleaned.as_mut();
    let len = pixels.len().min(cv.h_mask.len()).min(cv.v_mask.len());
    for i in 0..len {
        if cv.h_mask[i] != 0 || cv.v_mask[i] != 0 {
            pixels[i] = 255;
        }
    }
    DynamicImage::ImageLuma8(cleaned)
}

#[derive(Debug, Clone)]
pub struct CvColumnInfo {
    pub x0: f32,
    pub x1: f32,
    /// Relative X boundaries (in 0.0..1.0 within [x0..x1]) of internal sub-column dividers, if detected.
    pub sub_dividers_rel: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct CvStructureHint {
    pub table_top_y: f32,
    pub columns: Vec<CvColumnInfo>,
    /// Y-centers of CV-detected merged header bands (or top rows), if found.
    pub header_band_ys: Vec<(f32, f32)>,
}

/// Extracts layout-agnostic CV column boundaries (1..N columns), sub-column dividers,
/// and header band Y-ranges purely from table grid lines.
pub fn extract_structure_hint(cv: &PreprocessedCv) -> Option<CvStructureHint> {
    let layout = extract_grid_layout(cv)?;
    let mut columns = Vec::with_capacity(layout.num_class_cols);

    for col_idx in 0..layout.num_class_cols {
        let mut x0 = 0.0f32;
        let mut x1 = cv.norm_gray.width() as f32;
        let mut best_sub_rels: Vec<f32> = Vec::new();

        for slot in layout.slots.iter().filter(|s| s.class_col == col_idx) {
            x0 = slot.x0;
            x1 = slot.x1;
            let cw = (x1 - x0).max(1.0);
            for row in &slot.rows {
                if row.sub_cols.len() > 1 {
                    let rels: Vec<f32> = row.sub_cols[..row.sub_cols.len() - 1]
                        .iter()
                        .map(|sc| (sc.x1 - x0) / cw)
                        .collect();
                    if rels.len() > best_sub_rels.len() {
                        best_sub_rels = rels;
                    }
                }
            }
        }
        columns.push(CvColumnInfo {
            x0,
            x1,
            sub_dividers_rel: best_sub_rels,
        });
    }

    let mut header_band_ys: Vec<(f32, f32)> = Vec::new();
    for slot in &layout.slots {
        if let (Some(y0), Some(y1)) = (slot.hdr_y_top, slot.hdr_y_bot) {
            let cy = (y0 + y1) * 0.5;
            if header_band_ys
                .last()
                .map_or(true, |&(ly0, ly1)| ((ly0 + ly1) * 0.5 - cy).abs() > 30.0)
            {
                header_band_ys.push((y0, y1));
            }
        }
    }

    Some(CvStructureHint {
        table_top_y: layout.table_top_y,
        columns,
        header_band_ys,
    })
}

/// Extracts pure CV grid layout geometry (without relying on raw cell crops for all text)
/// so DBNet+SVTR OCR boxes can be mapped accurately into arbitrary N-column tables.
pub fn extract_grid_layout(cv: &PreprocessedCv) -> Option<CvGridLayout> {
    if cv.h_lines.len() < 4 || cv.v_lines.len() < 3 {
        return None;
    }

    let w = cv.norm_gray.width() as usize;
    let h = cv.norm_gray.height() as usize;

    let max_h_span = cv.h_lines.iter().map(|l| l.x_max - l.x_min).max().unwrap_or(0);
    let mut owned_h: Vec<HLine> = cv
        .h_lines
        .iter()
        .filter(|l| (l.x_max - l.x_min) * 5 >= max_h_span)
        .cloned()
        .collect();
    if owned_h.len() < 3 {
        return None;
    }

    let mut pitches: Vec<f32> = owned_h
        .windows(2)
        .map(|w| w[1].y_avg - w[0].y_avg)
        .filter(|&d| d >= 14.0 && d <= 80.0)
        .collect();
    pitches.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median_pitch = pitches.get(pitches.len() / 2).copied().unwrap_or(32.0);
    if owned_h[0].y_avg > median_pitch + 18.0 {
        let cand_y0 = (owned_h[0].y_avg - median_pitch * 1.15).max(4.0) as usize;
        let cand_y1 = (owned_h[0].y_avg - 3.0).max(cand_y0 as f32 + 4.0) as usize;
        let x0_check = owned_h.iter().map(|l| l.x_min).min().unwrap_or(0);
        let x1_check = owned_h.iter().map(|l| l.x_max).max().unwrap_or(w);
        // Require >= 2 INTERIOR vertical lines to extend above owned_h[0] (ignore page-edge lines)
        let v_above_top = cv
            .v_lines
            .iter()
            .filter(|v| {
                v.x_avg > x0_check as f32 + 50.0
                    && v.x_avg < x1_check as f32 - 50.0
                    && (v.y_min as f32) < owned_h[0].y_avg - 15.0
            })
            .count();
        if v_above_top >= 2 && cell_ink_bounds(cv, x0_check, cand_y0, x1_check, cand_y1).is_some() {
            let synth_y = (owned_h[0].y_avg - median_pitch).max(2.0);
            let num_h_samples = (w + SAMPLE_STEP - 1) / SAMPLE_STEP;
            owned_h.insert(
                0,
                HLine {
                    x_min: x0_check,
                    x_max: x1_check,
                    y_avg: synth_y,
                    y_samples: vec![Some(synth_y); num_h_samples],
                },
            );
        }
    }
    let table_h: Vec<&HLine> = owned_h.iter().collect();
    if table_h.len() < 4 {
        return None;
    }

    let table_top_y = table_h.first()?.y_avg;
    let table_x0 = table_h.iter().map(|l| l.x_min).min().unwrap_or(0);
    let table_x1 = table_h.iter().map(|l| l.x_max).max().unwrap_or(w);
    let table_w = table_x1.saturating_sub(table_x0).max(1) as f32;

    let mut owned_v: Vec<VLine> = cv
        .v_lines
        .iter()
        .filter(|v| v.x_avg >= table_x0 as f32 - 12.0 && v.x_avg <= table_x1 as f32 + 12.0)
        .cloned()
        .collect();
    if owned_v.len() < 2 {
        return None;
    }
    let y_bot_all = table_h.last()?.y_avg.round().min(h as f32) as usize;
    let num_v_samples = (h + SAMPLE_STEP - 1) / SAMPLE_STEP;
    if owned_v.first().map_or(false, |v| v.x_avg - table_x0 as f32 > 16.0) {
        owned_v.insert(
            0,
            VLine {
                y_min: table_top_y.round().max(0.0) as usize,
                y_max: y_bot_all,
                x_avg: table_x0 as f32,
                x_samples: vec![Some(table_x0 as f32); num_v_samples],
            },
        );
    }
    if owned_v.last().map_or(false, |v| table_x1 as f32 - v.x_avg > 16.0) {
        owned_v.push(VLine {
            y_min: table_top_y.round().max(0.0) as usize,
            y_max: y_bot_all,
            x_avg: table_x1 as f32,
            x_samples: vec![Some(table_x1 as f32); num_v_samples],
        });
    }
    let table_v: Vec<&VLine> = owned_v.iter().collect();
    if table_v.len() < 3 {
        return None;
    }

    #[derive(Debug, Clone)]
    struct BandInfo {
        h_idx: usize,
        y_top: f32,
        y_bot: f32,
        active_v: Vec<usize>,
        has_ink: bool,
    }

    let mut bands: Vec<BandInfo> = Vec::new();
    for i in 0..table_h.len() - 1 {
        let y_top = table_h[i].y_avg;
        let y_bot = table_h[i + 1].y_avg;
        if y_bot - y_top < 12.0 {
            continue;
        }
        let mut active_v = Vec::new();
        for (vi, vl) in table_v.iter().enumerate() {
            if vline_crosses_band_curved(cv, vl, table_h[i], table_h[i + 1]) {
                active_v.push(vi);
            }
        }
        if active_v.len() < 2 {
            continue;
        }
        if active_v.first().copied() != Some(0) && owned_v[0].x_avg <= table_x0 as f32 + 6.0 {
            active_v.insert(0, 0);
        }
        let last_vi = table_v.len() - 1;
        if active_v.last().copied() != Some(last_vi) && owned_v[last_vi].x_avg >= table_x1 as f32 - 6.0 {
            active_v.push(last_vi);
        }

        let mut any_ink = false;
        for s in 0..active_v.len() - 1 {
            let vl = table_v[active_v[s]];
            let vr = table_v[active_v[s + 1]];
            let ym = ((y_top + y_bot) * 0.5) as usize;
            let x0 = vl.x_at(ym).round().max(0.0) as usize;
            let x1 = vr.x_at(ym).round().min(w as f32) as usize;
            let xm = (x0 + x1) / 2;
            let yt = table_h[i].y_at(xm).round().max(0.0) as usize;
            let yb = table_h[i + 1].y_at(xm).round().min(h as f32) as usize;
            if cell_ink_bounds(cv, x0, yt, x1, yb).is_some() {
                any_ink = true;
                break;
            }
        }
        bands.push(BandInfo {
            h_idx: i,
            y_top,
            y_bot,
            active_v,
            has_ink: any_ink,
        });
    }

    // Filter out full-width table title rows
    let bands: Vec<BandInfo> = bands
        .into_iter()
        .filter(|b| {
            if b.has_ink && b.active_v.len() == 2 {
                let x0 = table_v[b.active_v[0]].x_avg;
                let x1 = table_v[b.active_v[1]].x_avg;
                if (x1 - x0) > table_w * 0.70 {
                    return false;
                }
            }
            true
        })
        .collect();
    if bands.len() < 2 {
        return None;
    }

    // Ignore tiny outer scan-edge slivers (< 28px wide) when deciding if a band is a merged header
    let is_wide_only_band = |b: &BandInfo| -> bool {
        if !b.has_ink || b.active_v.len() < 2 {
            return false;
        }
        let mut wide_cnt = 0usize;
        let mut narrow_cnt = 0usize;
        for s in 0..b.active_v.len() - 1 {
            let cw = table_v[b.active_v[s + 1]].x_avg - table_v[b.active_v[s]].x_avg;
            if cw < 28.0 {
                continue;
            }
            if cw >= table_w * 0.11 {
                wide_cnt += 1;
            } else if cw < table_w * 0.08 {
                narrow_cnt += 1;
            }
        }
        wide_cnt >= 2 && wide_cnt > narrow_cnt
    };

    let has_merged_headers = bands
        .iter()
        .any(|b| b.active_v.len() >= 3 && is_wide_only_band(b));

    let major_v_indices: Vec<usize> = if has_merged_headers {
        let mut hdr_counts = vec![0usize; table_v.len()];
        let mut merged_count = 0usize;
        for b in &bands {
            if b.active_v.len() >= 3 && is_wide_only_band(b) {
                merged_count += 1;
                for &vi in &b.active_v {
                    hdr_counts[vi] += 1;
                }
            }
        }
        let mut band_counts = vec![0usize; table_v.len()];
        for b in &bands {
            for &vi in &b.active_v {
                band_counts[vi] += 1;
            }
        }
        let mut majors: Vec<usize> = (0..table_v.len())
            .filter(|&vi| (hdr_counts[vi] * 2 >= merged_count.max(1)) && (band_counts[vi] * 3 >= bands.len()))
            .collect();
        if majors.first().copied() != Some(0) {
            majors.insert(0, 0);
        }
        if majors.last().copied() != Some(table_v.len() - 1) {
            majors.push(table_v.len() - 1);
        }
        let mut clean_majors = vec![majors[0]];
        for &vi in majors.iter().skip(1) {
            let prev = *clean_majors.last().unwrap();
            if table_v[vi].x_avg - table_v[prev].x_avg < table_w * 0.10 && vi != table_v.len() - 1 {
                continue;
            }
            clean_majors.push(vi);
        }
        clean_majors
    } else {
        let sub_widths: Vec<f32> = (0..table_v.len() - 1)
            .map(|i| table_v[i + 1].x_avg - table_v[i].x_avg)
            .collect();
        let wide_thresh = table_w * 0.10;
        let mut majors = vec![0usize];
        let mut i = 0usize;
        while i < sub_widths.len() {
            if sub_widths[i] >= wide_thresh {
                let end_v = if i + 1 < sub_widths.len() && sub_widths[i + 1] < sub_widths[i] * 0.65 {
                    i + 2
                } else {
                    i + 1
                };
                if *majors.last().unwrap() != end_v {
                    majors.push(end_v);
                }
                i = end_v;
            } else {
                i += 1;
            }
        }
        if *majors.last().unwrap() != table_v.len() - 1 {
            majors.push(table_v.len() - 1);
        }
        majors
    };

    if major_v_indices.len() < 2 {
        return None;
    }
    let num_class_cols = major_v_indices.len() - 1;

    let mut blocks: Vec<(Option<usize>, Vec<usize>)> = Vec::new();
    let mut cur_header: Option<usize> = None;
    let mut cur_lessons: Vec<usize> = Vec::new();

    for (bi, b) in bands.iter().enumerate() {
        let is_merged_header = has_merged_headers && b.active_v.len() >= 3 && is_wide_only_band(b);
        if !b.has_ink {
            if cur_header.is_some() || !cur_lessons.is_empty() {
                blocks.push((cur_header, std::mem::take(&mut cur_lessons)));
                cur_header = None;
            }
            continue;
        }
        if is_merged_header {
            if cur_header.is_some() || !cur_lessons.is_empty() {
                blocks.push((cur_header, std::mem::take(&mut cur_lessons)));
                cur_lessons.clear();
            }
            cur_header = Some(bi);
        } else if !has_merged_headers && cur_header.is_none() && cur_lessons.is_empty() {
            cur_header = Some(bi);
        } else {
            cur_lessons.push(bi);
        }
    }
    if cur_header.is_some() || !cur_lessons.is_empty() {
        blocks.push((cur_header, cur_lessons));
    }
    if blocks.is_empty() {
        return None;
    }

    let mut col_sub_rel: Vec<Vec<f32>> = vec![Vec::new(); num_class_cols];
    for class_col in 0..num_class_cols {
        let v_start = major_v_indices[class_col];
        let v_end = major_v_indices[class_col + 1];
        let col_x0 = table_v[v_start].x_avg;
        let col_w = (table_v[v_end].x_avg - col_x0).max(1.0);
        let mut best_rels: Vec<f32> = Vec::new();
        for (_, lesson_bis) in &blocks {
            for &lbi in lesson_bis {
                let lb = &bands[lbi];
                let internals: Vec<f32> = lb
                    .active_v
                    .iter()
                    .copied()
                    .filter(|&vi| vi > v_start && vi < v_end)
                    .map(|vi| (table_v[vi].x_avg - col_x0) / col_w)
                    .collect();
                if internals.len() > best_rels.len() {
                    best_rels = internals;
                }
            }
        }
        col_sub_rel[class_col] = best_rels;
    }

    let mut slots = Vec::new();
    for (block_row, (hdr_bi_opt, lesson_bis)) in blocks.iter().enumerate() {
        for class_col in 0..num_class_cols {
            let v_start = major_v_indices[class_col];
            let v_end = major_v_indices[class_col + 1];

            let (hdr_y_top, hdr_y_bot, hdr_crop) = if let Some(hbi) = hdr_bi_opt {
                let hb = &bands[*hbi];
                let ym = ((hb.y_top + hb.y_bot) * 0.5) as usize;
                let x0 = table_v[v_start].x_at(ym).round().max(0.0) as usize;
                let x1 = table_v[v_end].x_at(ym).round().min(w as f32) as usize;
                let xm = (x0 + x1) / 2;
                let y0 = table_h[hb.h_idx].y_at(xm).round().max(0.0) as usize;
                let y1 = table_h[hb.h_idx + 1].y_at(xm).round().min(h as f32) as usize;
                let crop = crop_clean_cell(cv, x0, y0, x1, y1).into_iter().next();
                (Some(y0 as f32), Some(y1 as f32), crop)
            } else {
                (None, None, None)
            };

            let mut rows = Vec::new();
            for &lbi in lesson_bis {
                let lb = &bands[lbi];
                let ym = ((lb.y_top + lb.y_bot) * 0.5) as usize;
                let x_left = table_v[v_start].x_at(ym).round().max(0.0) as usize;
                let x_right = table_v[v_end].x_at(ym).round().min(w as f32) as usize;
                if x_right <= x_left + 10 {
                    continue;
                }

                let mut x_splits: Vec<usize> = vec![x_left];
                for &vi in &lb.active_v {
                    if vi > v_start && vi < v_end {
                        let xv = table_v[vi].x_at(ym).round().max(0.0) as usize;
                        if xv > *x_splits.last().unwrap() + 8 && xv + 8 < x_right {
                            x_splits.push(xv);
                        }
                    }
                }
                if x_splits.len() <= col_sub_rel[class_col].len() && !col_sub_rel[class_col].is_empty() {
                    let cw = (x_right - x_left) as f32;
                    for &rel in &col_sub_rel[class_col] {
                        let xv = x_left + (cw * rel).round() as usize;
                        let near_existing = x_splits.iter().any(|&ex| ex.abs_diff(xv) < 20);
                        if !near_existing && xv > x_left + 8 && xv + 8 < x_right {
                            x_splits.push(xv);
                        }
                    }
                    x_splits.sort_unstable();
                }
                x_splits.push(x_right);

                let widths: Vec<usize> = x_splits.windows(2).map(|p| p[1] - p[0]).collect();
                let subj_si = widths
                    .iter()
                    .enumerate()
                    .max_by_key(|&(_, w)| w)
                    .map(|(i, _)| i)
                    .unwrap_or(0);

                let sub_cols = x_splits
                    .windows(2)
                    .enumerate()
                    .map(|(si, pair)| CvSubColBounds {
                        x0: pair[0] as f32,
                        x1: pair[1] as f32,
                        role: if si == subj_si {
                            CellRole::Subject
                        } else if si < subj_si {
                            CellRole::LessonNum
                        } else {
                            CellRole::Room
                        },
                    })
                    .collect();

                rows.push(CvLessonRow {
                    y_top: lb.y_top,
                    y_bot: lb.y_bot,
                    sub_cols,
                });
            }

            slots.push(CvClassSlot {
                block_row,
                class_col,
                x0: table_v[v_start].x_avg,
                x1: table_v[v_end].x_avg,
                hdr_y_top,
                hdr_y_bot,
                hdr_crop,
                rows,
            });
        }
    }

    Some(CvGridLayout {
        table_top_y,
        num_class_cols,
        num_block_rows: blocks.len(),
        slots,
    })
}

pub fn debug_dump(cv: &PreprocessedCv) {
    println!(
        "Image: {}x{} | HLines: {} | VLines: {}",
        cv.norm_gray.width(),
        cv.norm_gray.height(),
        cv.h_lines.len(),
        cv.v_lines.len()
    );
    for (i, hl) in cv.h_lines.iter().enumerate() {
        println!(
            "  H[{:2}]: y={:6.1} x=[{:4}..{:4}]",
            i, hl.y_avg, hl.x_min, hl.x_max
        );
    }
    for (i, vl) in cv.v_lines.iter().enumerate() {
        println!(
            "  V[{:2}]: x={:6.1} y=[{:4}..{:4}]",
            i, vl.x_avg, vl.y_min, vl.y_max
        );
    }
}

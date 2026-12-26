use crate::cv_table::{self, CellRole, CvStructureHint, CvTableExtraction};
use anyhow::{Context, Result};
use chrono::{Datelike, NaiveDate, Weekday};
use image::{imageops, DynamicImage, GrayImage, Luma, RgbImage};
use pure_onnx_ocr::{
    DetLimitType, OcrEngine, OcrEngineBuilder, OcrResult, RecDictionary, RecInferenceSession,
    RecPostProcessor, RecPostProcessorConfig, RecPreProcessor, RecPreProcessorConfig,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone)]
pub struct OcrBox {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub cx: f64,
    pub cy: f64,
    pub slope: Option<f64>,
    pub text: String,
    pub confidence: f32,
}

impl OcrBox {
    pub fn from_result(r: &OcrResult) -> Self {
        let mut x1 = f64::INFINITY;
        let mut y1 = f64::INFINITY;
        let mut x2 = f64::NEG_INFINITY;
        let mut y2 = f64::NEG_INFINITY;
        let pts: Vec<_> = r.bounding_box.exterior().points().collect();
        for pt in &pts {
            let px = pt.x();
            let py = pt.y();
            if px.is_finite() && py.is_finite() {
                x1 = x1.min(px);
                y1 = y1.min(py);
                x2 = x2.max(px);
                y2 = y2.max(py);
            }
        }
        if !x1.is_finite() || !y1.is_finite() || !x2.is_finite() || !y2.is_finite() {
            x1 = 0.0;
            y1 = 0.0;
            x2 = 0.0;
            y2 = 0.0;
        }
        let slope = if pts.len() >= 4 {
            let dx = pts[1].x() - pts[0].x();
            if dx.is_finite() && dx.abs() > 60.0 {
                let s = (pts[1].y() - pts[0].y()) / dx;
                if s.is_finite() { Some(s) } else { None }
            } else {
                None
            }
        } else {
            None
        };
        Self {
            x1,
            y1,
            x2,
            y2,
            cx: (x1 + x2) * 0.5,
            cy: (y1 + y2) * 0.5,
            slope,
            text: r.text.trim().to_string(),
            confidence: r.confidence,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lesson {
    pub number: u8,
    pub subject: String,
    pub room: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassSchedule {
    pub class_name: String,
    pub lessons: Vec<Lesson>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedPage {
    pub weekday: Option<String>,
    pub date: Option<String>,
    pub raw_header: Option<String>,
    pub classes: Vec<ClassSchedule>,
}

struct DirectRec {
    session: RecInferenceSession,
    pre_small: RecPreProcessor, // fixed width = 80  (numbers, rooms, class headers)
    pre_med: RecPreProcessor,   // fixed width = 192 (short & medium subjects)
    pre_wide: RecPreProcessor,  // fixed width = 320 (long subjects, wide banners)
    post: RecPostProcessor,
}

/// CV-First Hybrid Schedule Parser:
/// 1) CV balances illumination, deskews, extracts layout-agnostic N-column grid cells with
///    curved border masking, per-crop local contrast stretch, and CatmullRom height=48 normalization.
/// 2) Lightweight PP-OCRv5 SVTR (`DirectRec`) runs in width-bucketed batches directly on CV crops
///    (0 ms spent on slow DBNet text detection for gridded tables; DBNet is lazy-loaded only as
///    a borderless-table fallback).
/// 3) Universal Russian orthographic + non-overfitting weighted OCR-confusion normalizer cleans glyphs.
pub struct ScheduleParserEngine {
    models_dir: PathBuf,
    weak_mobile: bool,
    direct_rec: DirectRec,
    ocr_fallback: OnceLock<Option<OcrEngine>>,
}

impl ScheduleParserEngine {
    pub fn load(models_dir: &Path, weak_mobile: bool) -> Result<Self> {
        let direct_rec = build_direct_rec(models_dir, weak_mobile)?;
        Ok(Self {
            models_dir: models_dir.to_path_buf(),
            weak_mobile,
            direct_rec,
            ocr_fallback: OnceLock::new(),
        })
    }

    fn get_ocr_fallback(&self) -> Option<&OcrEngine> {
        self.ocr_fallback
            .get_or_init(|| build_ocr_engine_with_opts(&self.models_dir, self.weak_mobile).ok())
            .as_ref()
    }

    fn recognize_crops_batched(&self, crops: &[RgbImage]) -> Result<Vec<String>> {
        if crops.is_empty() {
            return Ok(Vec::new());
        }

        let mut bucket_small: Vec<usize> = Vec::new();
        let mut bucket_med: Vec<usize> = Vec::new();
        let mut bucket_wide: Vec<usize> = Vec::new();

        for (i, c) in crops.iter().enumerate() {
            let est_w = ((c.width() as f32 / c.height().max(1) as f32) * 48.0).ceil() as u32;
            if est_w <= 80 {
                bucket_small.push(i);
            } else if est_w <= 192 {
                bucket_med.push(i);
            } else {
                bucket_wide.push(i);
            }
        }

        let mut out = vec![String::new(); crops.len()];
        let dummy_blank = || RgbImage::from_pixel(48, 48, image::Rgb([255, 255, 255]));

        // Fixed-shape padded execution: tract caches at most 3 compiled shapes ((16, 80), (16, 192), (8, 320))!
        let mut run_fixed_bucket =
            |indices: &[usize], pre: &RecPreProcessor, batch_sz: usize| -> Result<()> {
                for chunk in indices.chunks(batch_sz) {
                    let real_len = chunk.len();
                    let mut batch_imgs: Vec<RgbImage> = Vec::with_capacity(batch_sz);
                    for &idx in chunk {
                        batch_imgs.push(crops[idx].clone());
                    }
                    while batch_imgs.len() < batch_sz {
                        batch_imgs.push(dummy_blank());
                    }
                    let batch = pre
                        .process_images(&batch_imgs)
                        .with_context(|| "Ошибка препроцессинга батча SVTR")?;
                    let logits = self
                        .direct_rec
                        .session
                        .run(&batch)
                        .with_context(|| "Ошибка инференса SVTR")?;
                    let decoded = self
                        .direct_rec
                        .post
                        .process(&logits)
                        .with_context(|| "Ошибка CTC декодирования")?;
                    for i in 0..real_len {
                        if let Some(seq) = decoded.get(i) {
                            out[chunk[i]] = seq.text.trim().to_string();
                        }
                    }
                }
                Ok(())
            };

        run_fixed_bucket(&bucket_small, &self.direct_rec.pre_small, 16)?;
        run_fixed_bucket(&bucket_med, &self.direct_rec.pre_med, 16)?;
        run_fixed_bucket(&bucket_wide, &self.direct_rec.pre_wide, 8)?;

        Ok(out)
    }

    fn recognize_single_crop(&self, crop: &RgbImage) -> Option<String> {
        self.recognize_crops_batched(std::slice::from_ref(crop))
            .ok()
            .and_then(|mut v| v.pop())
    }

    pub fn debug_dump_cells(&self, image_path: &Path) -> Result<()> {
        let raw_img = image::open(image_path)?;
        let cv = cv_table::prepare_cv(&raw_img);
        let Some(ext) = cv_table::extract_table_cells(&cv) else {
            println!("extract_table_cells => None");
            return Ok(());
        };
        let num_hdr = ext.header_strips.len();
        let mut all_crops = Vec::with_capacity(num_hdr + ext.cells.len());
        all_crops.extend(ext.header_strips.iter().cloned());
        all_crops.extend(ext.cells.iter().map(|c| c.crop.clone()));
        let texts = self.recognize_crops_batched(&all_crops)?;
        for (i, t) in texts[..num_hdr].iter().enumerate() {
            println!(
                "HDR_STRIP[{}] ({}x{}): {:?}",
                i, ext.header_strips[i].width(), ext.header_strips[i].height(), t
            );
        }
        for (c, t) in ext.cells.iter().zip(texts[num_hdr..].iter()) {
            println!(
                "b={} c={} r={}..{} {:?} ({}x{}): {:?}",
                c.block_row,
                c.class_col,
                c.lesson_row,
                c.lesson_row_end,
                c.role,
                c.crop.width(),
                c.crop.height(),
                t
            );
        }
        Ok(())
    }

    pub fn parse_image_path(&self, image_path: &Path) -> Result<ParsedPage> {
        let raw_img = image::open(image_path)
            .with_context(|| format!("Не удалось открыть изображение {:?}", image_path))?;
        let cv = cv_table::prepare_cv(&raw_img);
        drop(raw_img);

        // Fast Path: Pure CV table grid + batched DirectRec (no full-page DBNet detection!)
        if let Some(ext) = cv_table::extract_table_cells(&cv) {
            let hint_opt = cv_table::extract_structure_hint(&cv);
            let clean_img = DynamicImage::ImageLuma8(cv.norm_gray);
            if let Ok(parsed) = self.parse_cv_extraction(ext, &clean_img) {
                let total_lessons: usize = parsed.classes.iter().map(|c| c.lessons.len()).sum();
                if !parsed.classes.is_empty() && total_lessons > 0 {
                    return Ok(parsed);
                }
            }
            // Fallback Path (borderless / anomalous table): lazy-loaded DBNet + SVTR guided by CV hint
            let img_w = clean_img.width();
            let img_h = clean_img.height();
            let ocr = self
                .get_ocr_fallback()
                .with_context(|| "Не удалось загрузить fallback-модель детекции OCR")?;
            let results = ocr
                .run_from_image(&clean_img)
                .with_context(|| "Ошибка OCR распознавания")?;
            let mut boxes: Vec<OcrBox> = results
                .iter()
                .map(OcrBox::from_result)
                .filter(|b| !b.text.is_empty())
                .collect();
            boxes.sort_by(|a, b| a.cy.total_cmp(&b.cy).then(a.cx.total_cmp(&b.cx)));
            return Ok(self.parse_with_cv_hint(ocr, &clean_img, img_w, img_h, &boxes, hint_opt.as_ref()));
        }

        // Fallback Path (for borderless schedules): lazy-loaded DBNet + SVTR guided by CV hint
        let hint_opt = cv_table::extract_structure_hint(&cv);
        let clean_img = DynamicImage::ImageLuma8(cv.norm_gray);
        let img_w = clean_img.width();
        let img_h = clean_img.height();

        let ocr = self
            .get_ocr_fallback()
            .with_context(|| "Не удалось загрузить fallback-модель детекции OCR")?;

        let results = ocr
            .run_from_image(&clean_img)
            .with_context(|| "Ошибка OCR распознавания")?;

        let mut boxes: Vec<OcrBox> = results
            .iter()
            .map(OcrBox::from_result)
            .filter(|b| !b.text.is_empty())
            .collect();
        boxes.sort_by(|a, b| a.cy.total_cmp(&b.cy).then(a.cx.total_cmp(&b.cx)));

        Ok(self.parse_with_cv_hint(ocr, &clean_img, img_w, img_h, &boxes, hint_opt.as_ref()))
    }

    fn parse_cv_extraction(&self, ext: CvTableExtraction, clean_img: &DynamicImage) -> Result<ParsedPage> {
        let img_w = clean_img.width();
        let img_h = clean_img.height();
        let table_top_y = ext.table_top_y;
        let slot_rects = ext.slot_rects;
        let num_hdr = ext.header_strips.len();
        let mut all_crops = Vec::with_capacity(num_hdr + ext.cells.len());
        all_crops.extend(ext.header_strips);
        all_crops.extend(ext.cells.iter().map(|c| c.crop.clone()));

        let all_texts = self.recognize_crops_batched(&all_crops)?;
        let header_texts = &all_texts[..num_hdr];
        let cell_texts = &all_texts[num_hdr..];

        let (mut weekday, mut date, mut raw_header) = parse_header_texts(header_texts);

        // If weekday or date was split/partial in top strip, rescue ONLY top banner strip via tiny DBNet crop
        if weekday.is_none() || date.is_none() {
            let strip_h = (table_top_y as u32 + 12).clamp(48, img_h).min((img_h / 4).max(80));
            let top_crop = clean_img.crop_imm(0, 0, img_w, strip_h);
            if let Some(ocr) = self.get_ocr_fallback() {
                if let Ok(res) = ocr.run_from_image(&top_crop) {
                    let extra: Vec<String> = res.iter().map(|r| r.text.trim().to_string()).collect();
                    let (wd2, dt2, rh2) = parse_header_texts(&extra);
                    if weekday.is_none() {
                        weekday = wd2;
                    }
                    let got_new_date = date.is_none() && dt2.is_some();
                    if date.is_none() {
                        date = dt2;
                    }
                    if raw_header.is_none() || got_new_date {
                        if let Some(r) = rh2 {
                            raw_header = Some(r);
                        }
                    }
                }
            }
        }

        // Organize recognized cells by (block_row, class_col)
        type SlotKey = (usize, usize);
        let mut slot_headers: BTreeMap<SlotKey, Vec<String>> = BTreeMap::new();
        let mut slot_rows: BTreeMap<SlotKey, BTreeMap<usize, (Vec<String>, Vec<String>, Vec<String>)>> =
            BTreeMap::new();

        for (cell, txt) in ext.cells.iter().zip(cell_texts.iter()) {
            let trimmed = txt.trim();
            if trimmed.is_empty() {
                continue;
            }
            let key = (cell.block_row, cell.class_col);
            match cell.role {
                CellRole::ClassHeader => {
                    slot_headers.entry(key).or_default().push(trimmed.to_string());
                }
                CellRole::LessonNum => {
                    slot_rows
                        .entry(key)
                        .or_default()
                        .entry(cell.lesson_row)
                        .or_default()
                        .0
                        .push(trimmed.to_string());
                }
                CellRole::Subject => {
                    let r_end = cell.lesson_row_end.max(cell.lesson_row);
                    for r in cell.lesson_row..=r_end {
                        slot_rows
                            .entry(key)
                            .or_default()
                            .entry(r)
                            .or_default()
                            .1
                            .push(trimmed.to_string());
                    }
                }
                CellRole::Room => {
                    let r_end = cell.lesson_row_end.max(cell.lesson_row);
                    for r in cell.lesson_row..=r_end {
                        slot_rows
                            .entry(key)
                            .or_default()
                            .entry(r)
                            .or_default()
                            .2
                            .push(trimmed.to_string());
                    }
                }
            }
        }

        // Also check top-row headers if page title/date wasn't above table
        if weekday.is_none() && date.is_none() {
            let joined_hdrs: Vec<String> = slot_headers.values().flatten().cloned().collect();
            let (wd2, dt2, _) = parse_header_texts(&joined_hdrs);
            if weekday.is_none() {
                weekday = wd2;
            }
            if date.is_none() {
                date = dt2;
            }
        }

        let mut classes = Vec::new();
        for block_row in 0..ext.num_block_rows {
            for class_col in 0..ext.num_class_cols {
                let key = (block_row, class_col);
                let mut class_name_opt = slot_headers.get(&key).and_then(|hdr_parts| {
                    hdr_parts
                        .iter()
                        .find_map(|p| parse_class_header_cell(p))
                        .or_else(|| parse_class_header_cell(&hdr_parts.join("")))
                });

                let mut lessons = Vec::new();
                let mut fallback_num = 0u8;

                if let Some(rows_map) = slot_rows.get(&key) {
                    for (_row_idx, (num_parts, subj_parts, room_parts)) in rows_map {
                        let mut lesson_num = num_parts
                            .iter()
                            .find_map(|p| clean_lesson_num_token(p));
                        let mut room: Option<String> = room_parts
                            .iter()
                            .map(|p| clean_room_text(p))
                            .find(|r| !r.is_empty());

                        let mut clean_subj_parts = Vec::new();
                        for part in subj_parts {
                            let (m_num, m_subj, m_room) = split_merged_lesson_text(part);
                            if lesson_num.is_none() {
                                lesson_num = m_num;
                            }
                            if room.is_none() {
                                room = m_room;
                            }
                            if !m_subj.is_empty() {
                                clean_subj_parts.push(m_subj);
                            }
                        }

                        let subject = clean_subject_text(&clean_subj_parts.join(" "));
                        let room_str = room.unwrap_or_default();

                        if subject.is_empty() && room_str.is_empty() {
                            if let Some(n) = lesson_num {
                                fallback_num = n;
                            }
                            continue;
                        }
                        let is_known_short = matches!(
                            subject.as_str(),
                            "ОБЖ" | "ОБЗР" | "ОРКСЭ" | "ПРМЗ" | "МХК" | "ФК"
                        );
                        if subject.chars().count() <= 2 && room_str.is_empty() && !is_known_short {
                            if let Some(n) = lesson_num {
                                fallback_num = n;
                            }
                            continue;
                        }
                        // Reject short vowelless OCR grid-line consonant noise (e.g. "гдй")
                        if room_str.is_empty()
                            && subject.chars().count() <= 4
                            && !subject
                                .to_lowercase()
                                .chars()
                                .any(|c| "аеёиоуыэюя".contains(c))
                            && !is_known_short
                        {
                            if let Some(n) = lesson_num {
                                fallback_num = n;
                            }
                            continue;
                        }

                        fallback_num = lesson_num.unwrap_or(fallback_num + 1);
                        lessons.push(Lesson {
                            number: fallback_num,
                            subject,
                            room: room_str,
                        });
                    }
                }

                let mut rescue_flag = class_name_opt.is_none() && lessons.len() >= 2;
                let mut lessons_broken = false;
                if !lessons.is_empty() {
                    let empty_subj_with_room = lessons
                        .iter()
                        .filter(|l| l.subject.is_empty() && !l.room.is_empty())
                        .count();
                    let bad_text = lessons.iter().any(|l| {
                        l.subject.contains('…')
                            || l.subject.contains('_')
                            || l.subject.contains('w')
                            || l.room.contains('w')
                            || l.room.contains('_')
                            || (l.subject.chars().count() <= 4
                                && l.subject.contains('-')
                                && !l.subject.chars().any(|c| c == '.'))
                    });
                    if empty_subj_with_room >= 2 || bad_text {
                        lessons_broken = true;
                        rescue_flag = true;
                    }
                }

                // Adaptive Slot Rescue: if this corner/slot suffered heavy paper curve or clipping,
                // run lazy DBNet+SVTR ONLY on this ~400x320px slot crop (~30ms) with clean row clustering.
                if rescue_flag {
                    if let Some(sr) = slot_rects
                        .iter()
                        .find(|s| s.block_row == block_row && s.class_col == class_col)
                    {
                        if let Some((rescued_cls, rescued_lessons)) =
                            self.rescue_single_slot(clean_img, img_w, img_h, sr)
                        {
                            class_name_opt = rescued_cls.or(class_name_opt);
                            if (lessons_broken || lessons.is_empty()) && !rescued_lessons.is_empty() {
                                lessons = rescued_lessons;
                            }
                        }
                    }
                }

                let Some(class_name) = class_name_opt else {
                    continue;
                };

                repair_lesson_sequence(&mut lessons);
                if !lessons.is_empty() {
                    classes.push(ClassSchedule {
                        class_name,
                        lessons,
                    });
                }
            }
        }

        sort_classes_naturally(&mut classes);
        Ok(ParsedPage {
            weekday,
            date,
            raw_header,
            classes,
        })
    }

    fn rescue_single_slot(
        &self,
        clean_img: &DynamicImage,
        img_w: u32,
        img_h: u32,
        sr: &cv_table::SlotRect,
    ) -> Option<(Option<String>, Vec<Lesson>)> {
        let ocr = self.get_ocr_fallback()?;
        let rx0 = (sr.x0 as u32).saturating_sub(14);
        let rx1 = ((sr.x1 as u32) + 14).min(img_w);
        let ry0 = (sr.y0 as u32).saturating_sub(20);
        let ry1 = ((sr.y1 as u32) + 14).min(img_h);
        if rx1 <= rx0 + 30 || ry1 <= ry0 + 30 {
            return None;
        }
        let crop = clean_img.crop_imm(rx0, ry0, rx1 - rx0, ry1 - ry0);
        let results = ocr.run_from_image(&crop).ok()?;
        let cw = (rx1 - rx0) as f64;

        let boxes: Vec<OcrBox> = results
            .iter()
            .map(OcrBox::from_result)
            .filter(|b| !b.text.is_empty())
            .collect();
        if boxes.is_empty() {
            return None;
        }

        // Find class header box centered near top of this slot crop
        let mut hdr_opt: Option<(String, f64)> = None;
        for b in &boxes {
            let rel_cx = b.cx / cw;
            if b.cy < (ry1 - ry0) as f64 * 0.35 && (0.20..=0.80).contains(&rel_cx) {
                if let Some(cls) = parse_class_header_cell(&b.text) {
                    hdr_opt = Some((cls, b.y2));
                    break;
                }
            }
        }
        let (cls_opt, hy_cut, hy_room_cut) = match hdr_opt {
            Some((c, y2)) => (Some(c), y2 - 4.0, (y2 - 14.0).max(4.0)),
            None => (None, 22.0, 12.0),
        };

        let num_end_rel = if sr.sub_rels.len() >= 2 {
            sr.sub_rels[0] as f64
        } else {
            0.14
        };
        let room_start_rel = if sr.sub_rels.len() >= 2 {
            ((*sr.sub_rels.last().unwrap() as f64) - 0.05).clamp(0.60, 0.80)
        } else if sr.sub_rels.len() == 1 && sr.sub_rels[0] > 0.55 {
            ((sr.sub_rels[0] as f64) - 0.05).clamp(0.60, 0.80)
        } else {
            0.70
        };

        let mut left_boxes: Vec<&OcrBox> = Vec::new();
        let mut room_boxes: Vec<&OcrBox> = Vec::new();
        for b in &boxes {
            if parse_class_header_token(&b.text).is_some() && b.cy < hy_cut + 10.0 {
                continue;
            }
            let rel_cx = b.cx / cw;
            if rel_cx > room_start_rel && looks_like_room_or_word_room(&b.text) {
                if b.cy > hy_room_cut {
                    room_boxes.push(b);
                }
            } else if b.cy > hy_cut {
                left_boxes.push(b);
            }
        }

        let mut slopes: Vec<f64> = left_boxes.iter().filter_map(|b| b.slope).collect();
        let block_slope = if slopes.is_empty() {
            0.0
        } else {
            slopes.sort_by(|a, b| a.total_cmp(b));
            slopes[slopes.len() / 2]
        };
        let ref_x = cw * 0.45;
        let norm_y = |b: &OcrBox| b.cy - block_slope * (b.cx - ref_x);
        left_boxes.sort_by(|a, b| norm_y(a).total_cmp(&norm_y(b)));

        let mut rows: Vec<(f64, Vec<&OcrBox>)> = Vec::new();
        for b in left_boxes {
            let ny = norm_y(b);
            if let Some((avg_y, list)) = rows.last_mut() {
                if (ny - *avg_y).abs() <= 14.0 {
                    let n = list.len() as f64;
                    *avg_y = (*avg_y * n + ny) / (n + 1.0);
                    list.push(b);
                    continue;
                }
            }
            rows.push((ny, vec![b]));
        }

        let mut row_rooms: Vec<Option<String>> = vec![None; rows.len()];
        for rb in room_boxes {
            let rny = norm_y(rb);
            if let Some((best_idx, best_dist)) = rows
                .iter()
                .enumerate()
                .map(|(i, (ry, _))| (i, (rny - *ry).abs()))
                .min_by(|a, b| a.1.total_cmp(&b.1))
            {
                if best_dist <= 34.0 && row_rooms[best_idx].is_none() {
                    row_rooms[best_idx] = Some(clean_room_text(&rb.text));
                }
            }
        }

        let mut lessons = Vec::new();
        let mut fallback_num = 0u8;
        for (r_idx, (_, mut row)) in rows.into_iter().enumerate() {
            row.sort_by(|a, b| a.x1.total_cmp(&b.x1));
            let mut lesson_num: Option<u8> = None;
            let mut subject_parts: Vec<String> = Vec::new();
            let mut room: Option<String> = row_rooms[r_idx].clone();

            for b in row {
                let rel_x1 = b.x1 / cw;
                let rel_cx = b.cx / cw;
                if rel_x1 < (num_end_rel + 0.04).max(0.14)
                    && rel_cx < (num_end_rel + 0.08).max(0.18)
                {
                    if let Some(n) = clean_lesson_num_token(&b.text) {
                        lesson_num = Some(n);
                        continue;
                    }
                }
                if rel_cx > 0.62 && room.is_none() && looks_like_room(&b.text) {
                    room = Some(clean_room_text(&b.text));
                    continue;
                }
                let (m_num, m_subj, m_room) = split_merged_lesson_text(&b.text);
                if lesson_num.is_none() {
                    lesson_num = m_num;
                }
                if room.is_none() {
                    room = m_room;
                }
                if !m_subj.is_empty() {
                    subject_parts.push(m_subj);
                }
            }

            let subject = clean_subject_text(&subject_parts.join(" "));
            let room_str = room.unwrap_or_default();
            if subject.is_empty() && room_str.is_empty() {
                continue;
            }
            if subject.chars().count() <= 2 && room_str.is_empty() {
                continue;
            }
            fallback_num = lesson_num.unwrap_or(fallback_num + 1);
            lessons.push(Lesson {
                number: fallback_num,
                subject,
                room: room_str,
            });
        }
        repair_lesson_sequence(&mut lessons);
        Some((cls_opt, lessons))
    }

    fn parse_with_cv_hint(
        &self,
        ocr: &OcrEngine,
        clean_img: &DynamicImage,
        img_w: u32,
        img_h: u32,
        boxes: &[OcrBox],
        hint_opt: Option<&CvStructureHint>,
    ) -> ParsedPage {
        let w = img_w as f64;
        let h = img_h as f64;

        // 1. Extract weekday & date from boxes above table (or top 22% of image)
        let top_limit = hint_opt
            .map(|h_cv| (h_cv.table_top_y as f64 + 8.0).max(h * 0.14))
            .unwrap_or(h * 0.22);

        let top_texts: Vec<String> = boxes
            .iter()
            .filter(|b| b.cy < top_limit)
            .map(|b| b.text.clone())
            .collect();
        let (mut weekday, mut date, mut raw_header) = parse_header_texts(&top_texts);

        // If title/date was missed by DBNet on low-res/faint photo, rescue top strip via 2x crop
        if weekday.is_none() || date.is_none() {
            let crop_h = (top_limit as u32).max(40).min(img_h);
            let crop = clean_img.crop_imm(0, 0, img_w, crop_h);
            let up = crop.resize(crop.width() * 2, crop.height() * 2, imageops::FilterType::CatmullRom);
            if let Ok(res) = ocr.run_from_image(&up) {
                let extra_texts: Vec<String> = res.iter().map(|r| r.text.trim().to_string()).collect();
                let (wd2, dt2, rh2) = parse_header_texts(&extra_texts);
                if weekday.is_none() {
                    weekday = wd2;
                }
                if date.is_none() {
                    date = dt2;
                }
                if raw_header.is_none() {
                    raw_header = rh2;
                }
            }
        }

        let header_y2 = boxes
            .iter()
            .filter(|b| b.cy < top_limit)
            .find(|b| raw_header.as_deref() == Some(b.text.as_str()))
            .map(|b| b.y2)
            .unwrap_or(0.0);

        // 2. Column boundaries: use CV-detected N columns when valid, else dynamic X-gutter valley detection
        let col_bounds: Vec<(f64, f64, Vec<f64>)> = if let Some(hint) = hint_opt {
            if !hint.columns.is_empty() {
                hint.columns
                    .iter()
                    .map(|c| {
                        (
                            c.x0 as f64,
                            c.x1 as f64,
                            c.sub_dividers_rel.iter().map(|&r| r as f64).collect(),
                        )
                    })
                    .collect()
            } else {
                dynamic_col_bounds(boxes, w, header_y2)
            }
        } else {
            dynamic_col_bounds(boxes, w, header_y2)
        };

        let find_col = |cx: f64| -> usize {
            col_bounds
                .iter()
                .enumerate()
                .min_by(|(_, (a0, a1, _)), (_, (b0, b1, _))| {
                    let da = if cx < *a0 { a0 - cx } else if cx > *a1 { cx - a1 } else { 0.0 };
                    let db = if cx < *b0 { b0 - cx } else if cx > *b1 { cx - b1 } else { 0.0 };
                    da.total_cmp(&db)
                })
                .map(|(i, _)| i)
                .unwrap_or(0)
        };

        // 3. Detect class headers inside each CV column
        #[derive(Debug, Clone)]
        struct HeaderBox {
            col: usize,
            name: String,
            cy: f64,
            y2: f64,
        }

        let mut headers: Vec<HeaderBox> = Vec::new();
        for b in boxes.iter().filter(|b| b.y1 > header_y2 + 2.0) {
            let col = find_col(b.cx);
            let (c_lo, c_hi, _) = &col_bounds[col];
            let col_w = (c_hi - c_lo).max(1.0);
            let rel_x1 = (b.x1 - c_lo) / col_w;
            let rel_cx = (b.cx - c_lo) / col_w;
            if rel_x1 < 0.22 || !(0.28..=0.72).contains(&rel_cx) {
                continue;
            }
            if let Some(cls) = parse_class_header_token(&b.text) {
                let same_row_other = boxes.iter().any(|other| {
                    if std::ptr::eq(b, other) || find_col(other.cx) != col {
                        return false;
                    }
                    let other_rel_cx = (other.cx - c_lo) / col_w;
                    let dy = (other.cy - b.cy).abs();
                    if other_rel_cx > 0.72 {
                        dy < 8.0
                    } else {
                        dy < 16.0
                    }
                });
                if !same_row_other {
                    headers.push(HeaderBox {
                        col,
                        name: cls,
                        cy: b.cy,
                        y2: b.y2,
                    });
                }
            }
        }

        headers.sort_by(|a, b| a.cy.total_cmp(&b.cy));
        let mut block_ys: Vec<f64> = Vec::new();
        for hb in &headers {
            if block_ys.last().map_or(true, |&ly| (hb.cy - ly).abs() > 80.0) {
                block_ys.push(hb.cy);
            }
        }

        // Rescue any missing class headers in populated (block, col) slots using direct SVTR
        if !block_ys.is_empty() {
            let mut rescued = Vec::new();
            for (b_idx, &by) in block_ys.iter().enumerate() {
                let y_end = if b_idx + 1 < block_ys.len() {
                    block_ys[b_idx + 1] - 25.0
                } else {
                    h
                };
                for (col, (c_lo, c_hi, _)) in col_bounds.iter().enumerate() {
                    if headers.iter().any(|hb| hb.col == col && (hb.cy - by).abs() < 60.0) {
                        continue;
                    }
                    let has_lessons = boxes.iter().any(|b| {
                        find_col(b.cx) == col && b.cy > by + 20.0 && b.cy < y_end - 20.0
                    });
                    if !has_lessons {
                        continue;
                    }
                    let col_w = c_hi - c_lo;
                    let rx0 = ((c_lo + col_w * 0.22).max(0.0) as u32).min(img_w.saturating_sub(2));
                    let rx1 = ((c_lo + col_w * 0.78) as u32).min(img_w);
                    let ry0 = ((by - 32.0).max(0.0) as u32).min(img_h.saturating_sub(2));
                    let ry1 = ((by + 32.0) as u32).min(img_h);
                    if rx1 <= rx0 + 10 || ry1 <= ry0 + 10 {
                        continue;
                    }
                    let crop = clean_img.crop_imm(rx0, ry0, rx1 - rx0, ry1 - ry0);
                    let up_w = ((crop.width() as f32 * 2.5) as u32).max(1);
                    let up_h = ((crop.height() as f32 * 2.5) as u32).max(1);
                    let up = crop.resize(up_w, up_h, imageops::FilterType::CatmullRom);
                    let mut padded = GrayImage::from_pixel(up_w + 40, up_h + 40, Luma([255u8]));
                    imageops::overlay(&mut padded, &up.to_luma8(), 20, 20);
                    let rgb_padded = DynamicImage::ImageLuma8(padded).to_rgb8();

                    // Try DBNet+SVTR on padded crop first, then DirectRec if DBNet skipped it
                    let mut found_cls = None;
                    if let Ok(res) = ocr.run_from_image(&DynamicImage::ImageRgb8(rgb_padded.clone())) {
                        for r in res {
                            if let Some(cls) = parse_class_header_token(&r.text) {
                                found_cls = Some(cls);
                                break;
                            }
                        }
                    }
                    if found_cls.is_none() {
                        if let Some(txt) = self.recognize_single_crop(&rgb_padded) {
                            if let Some(cls) = parse_class_header_token(&txt) {
                                found_cls = Some(cls);
                            }
                        }
                    }
                    if let Some(cls) = found_cls {
                        rescued.push(HeaderBox {
                            col,
                            name: cls,
                            cy: by,
                            y2: by + 18.0,
                        });
                    }
                }
            }
            headers.extend(rescued);
        }

        // 4. Parse lessons for each class block using CV sub-column dividers + slope-aware row clustering
        let mut classes = Vec::new();
        for hb in &headers {
            let b_idx = block_ys
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| ((*a - hb.cy).abs()).total_cmp(&((*b - hb.cy).abs())))
                .map(|(i, _)| i)
                .unwrap_or(0);

            let y_start_left = hb.y2 - 4.0;
            let y_start_room = hb.cy + 4.0;
            let y_end = if b_idx + 1 < block_ys.len() {
                block_ys[b_idx + 1] - 25.0
            } else {
                h
            };

            let (c_lo, c_hi, sub_rels) = &col_bounds[hb.col];
            let col_w = (c_hi - c_lo).max(1.0);

            let num_end_rel = if sub_rels.len() >= 2 { sub_rels[0] } else { 0.14 };
            let room_start_rel = if sub_rels.len() >= 2 {
                (*sub_rels.last().unwrap() - 0.05).clamp(0.60, 0.80)
            } else if sub_rels.len() == 1 && sub_rels[0] > 0.55 {
                (sub_rels[0] - 0.05).clamp(0.60, 0.80)
            } else {
                0.70
            };

            let mut left_boxes: Vec<&OcrBox> = Vec::new();
            let mut room_boxes: Vec<&OcrBox> = Vec::new();
            for b in boxes
                .iter()
                .filter(|b| find_col(b.cx) == hb.col && b.cy < y_end)
            {
                // Skip exact duplicate header box
                if (b.cy - hb.cy).abs() < 12.0 && parse_class_header_token(&b.text).is_some() {
                    continue;
                }
                let rel_cx = (b.cx - c_lo) / col_w;
                if rel_cx > room_start_rel && looks_like_room_or_word_room(&b.text) {
                    if b.cy > y_start_room {
                        room_boxes.push(b);
                    }
                } else if b.cy > y_start_left {
                    left_boxes.push(b);
                }
            }

            let mut slopes: Vec<f64> = left_boxes.iter().filter_map(|b| b.slope).collect();
            let block_slope = if slopes.is_empty() {
                0.0
            } else {
                slopes.sort_by(|a, b| a.total_cmp(b));
                slopes[slopes.len() / 2]
            };

            let ref_x = c_lo + col_w * 0.45;
            let norm_y = |b: &OcrBox| b.cy - block_slope * (b.cx - ref_x);

            left_boxes.sort_by(|a, b| norm_y(a).total_cmp(&norm_y(b)));

            let mut rows: Vec<(f64, Vec<&OcrBox>)> = Vec::new();
            for b in left_boxes {
                let ny = norm_y(b);
                if let Some((avg_y, list)) = rows.last_mut() {
                    if (ny - *avg_y).abs() <= 14.0 {
                        let n = list.len() as f64;
                        *avg_y = (*avg_y * n + ny) / (n + 1.0);
                        list.push(b);
                        continue;
                    }
                }
                rows.push((ny, vec![b]));
            }

            let mut row_rooms: Vec<Option<String>> = vec![None; rows.len()];
            for rb in room_boxes {
                let rny = norm_y(rb);
                if let Some((best_idx, best_dist)) = rows
                    .iter()
                    .enumerate()
                    .map(|(i, (ry, _))| (i, (rny - *ry).abs()))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                {
                    if best_dist <= 34.0 && row_rooms[best_idx].is_none() {
                        row_rooms[best_idx] = Some(clean_room_text(&rb.text));
                    }
                }
            }

            let mut lessons = Vec::new();
            let mut fallback_num = 0u8;

            for (r_idx, (_, mut row)) in rows.into_iter().enumerate() {
                row.sort_by(|a, b| a.x1.total_cmp(&b.x1));
                let mut lesson_num: Option<u8> = None;
                let mut subject_parts: Vec<String> = Vec::new();
                let mut room: Option<String> = row_rooms[r_idx].clone();

                for b in row {
                    let rel_x1 = (b.x1 - c_lo) / col_w;
                    let rel_cx = (b.cx - c_lo) / col_w;

                    if rel_x1 < (num_end_rel + 0.04).max(0.14)
                        && rel_cx < (num_end_rel + 0.08).max(0.18)
                    {
                        if let Some(n) = clean_lesson_num_token(&b.text) {
                            lesson_num = Some(n);
                            continue;
                        }
                    }

                    // Catch standalone room token near the right edge even if slightly left of divider
                    if rel_cx > 0.62 && room.is_none() && looks_like_room(&b.text) {
                        room = Some(clean_room_text(&b.text));
                        continue;
                    }

                    let (m_num, m_subj, m_room) = split_merged_lesson_text(&b.text);
                    if lesson_num.is_none() {
                        lesson_num = m_num;
                    }
                    if room.is_none() {
                        room = m_room;
                    }
                    if !m_subj.is_empty() {
                        subject_parts.push(m_subj);
                    }
                }

                let subject = clean_subject_text(&subject_parts.join(" "));
                let room_str = room.unwrap_or_default();

                if subject.is_empty() && room_str.is_empty() {
                    continue;
                }

                fallback_num = lesson_num.unwrap_or(fallback_num + 1);
                lessons.push(Lesson {
                    number: fallback_num,
                    subject,
                    room: room_str,
                });
            }

            repair_lesson_sequence(&mut lessons);
            classes.push(ClassSchedule {
                class_name: hb.name.clone(),
                lessons,
            });
        }

        sort_classes_naturally(&mut classes);
        ParsedPage {
            weekday,
            date,
            raw_header,
            classes,
        }
    }
}

fn dynamic_col_bounds(boxes: &[OcrBox], img_w: f64, header_y2: f64) -> Vec<(f64, f64, Vec<f64>)> {
    let splits = find_dynamic_column_splits(boxes, img_w, header_y2);
    let num_cols = splits.len() + 1;
    let mut out = Vec::with_capacity(num_cols);
    for c in 0..num_cols {
        let lo = if c == 0 { 0.0 } else { splits[c - 1] };
        let hi = if c < splits.len() { splits[c] } else { img_w };
        out.push((lo, hi, Vec::new()));
    }
    out
}

pub fn build_ocr_engine(models_dir: &Path) -> Result<OcrEngine> {
    build_ocr_engine_with_opts(models_dir, false)
}

fn build_direct_rec(models_dir: &Path, weak_mobile: bool) -> Result<DirectRec> {
    let rec_dir = models_dir.join("rec");
    let rec_onnx = rec_dir.join("inference.onnx");
    let rec_yml = rec_dir.join("inference.yml");
    let max_threads = if weak_mobile { 2 } else { 4 };
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, max_threads))
        .unwrap_or(2);
    let mut session = RecInferenceSession::load_with_input_height(&rec_onnx, 48)
        .with_context(|| format!("Не удалось загрузить SVTR модель из {:?}", rec_onnx))?;
    session.set_inference_threads(threads);
    session.set_plan_cache_capacity(8);

    let dict = RecDictionary::from_inference_yml(&rec_yml)
        .with_context(|| format!("Не удалось загрузить словарь из {:?}", rec_yml))?
        .with_space_char();
    let blank_id = dict.blank_id();

    let pre_small = RecPreProcessor::new(RecPreProcessorConfig {
        max_width: 80,
        width_alignment: 80,
        max_dynamic_width: 80,
        ..Default::default()
    });
    let pre_med = RecPreProcessor::new(RecPreProcessorConfig {
        max_width: 192,
        width_alignment: 192,
        max_dynamic_width: 192,
        ..Default::default()
    });
    let pre_wide = RecPreProcessor::new(RecPreProcessorConfig {
        max_width: 320,
        width_alignment: 320,
        max_dynamic_width: 320,
        ..Default::default()
    });

    let post = RecPostProcessor::new(
        Arc::new(dict),
        RecPostProcessorConfig {
            blank_id,
            ..Default::default()
        },
    );

    Ok(DirectRec {
        session,
        pre_small,
        pre_med,
        pre_wide,
        post,
    })
}

pub fn build_ocr_engine_with_opts(models_dir: &Path, weak_mobile: bool) -> Result<OcrEngine> {
    let det_dir = models_dir.join("det");
    let rec_dir = models_dir.join("rec");
    let max_threads = if weak_mobile { 2 } else { 4 };
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, max_threads))
        .unwrap_or(2);
    let det_len = if weak_mobile { 960 } else { 1280 };
    let rec_batch = if weak_mobile { 4 } else { 8 };
    let rec_cache = if weak_mobile { 2 } else { 4 };

    let engine = OcrEngineBuilder::new()
        .det_model_dir(&det_dir)
        .rec_model_dir(&rec_dir)
        .det_limit_side_len(det_len)
        .det_limit_type(DetLimitType::Max)
        .det_threshold(0.22)
        .det_box_threshold(0.38)
        .rec_batch_size(rec_batch)
        .plan_cache_capacity(1, rec_cache)
        .inference_threads(threads)
        .build()
        .with_context(|| format!("Не удалось загрузить модели OCR из {:?}", models_dir))?;
    Ok(engine)
}

pub fn run_raw_ocr(engine: &OcrEngine, image_path: &Path) -> Result<(DynamicImage, Vec<OcrBox>)> {
    let raw_img = image::open(image_path)
        .with_context(|| format!("Не удалось открыть изображение {:?}", image_path))?;
    let cv = cv_table::prepare_cv(&raw_img);
    drop(raw_img);
    let clean_img = DynamicImage::ImageLuma8(cv.norm_gray);
    let results = engine
        .run_from_image(&clean_img)
        .with_context(|| "Ошибка OCR распознавания")?;
    let mut boxes: Vec<OcrBox> = results
        .iter()
        .map(OcrBox::from_result)
        .filter(|b| !b.text.is_empty())
        .collect();
    boxes.sort_by(|a, b| a.cy.total_cmp(&b.cy).then(a.cx.total_cmp(&b.cx)));
    Ok((clean_img, boxes))
}

fn weekday_ru(wd: Weekday) -> &'static str {
    match wd {
        Weekday::Mon => "Понедельник",
        Weekday::Tue => "Вторник",
        Weekday::Wed => "Среда",
        Weekday::Thu => "Четверг",
        Weekday::Fri => "Пятница",
        Weekday::Sat => "Суббота",
        Weekday::Sun => "Воскресенье",
    }
}

/// Normalizes user input or OCR class string to canonical form, e.g. "7a" -> "7А", "75" -> "7Б".
pub fn normalize_class_query(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    let no_word = lower
        .replace("класс", "")
        .replace("кл.", "")
        .replace("кл", "");
    let cleaned: String = no_word
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    let upper: String = cleaned.to_uppercase();
    let mapped: String = upper
        .chars()
        .map(|c| match c {
            'A' => 'А',
            // PP-OCRv5 frequently emits Latin 'B' for printed Cyrillic 'Б' (e.g. "7Б", "9Б")
            'B' => 'Б',
            'C' => 'С',
            'E' => 'Е',
            'K' => 'К',
            'M' => 'М',
            'H' => 'Н',
            'O' => 'О',
            'P' => 'Р',
            'T' => 'Т',
            'X' => 'Х',
            'V' => 'В',
            'Γ' => 'Г',
            _ => c,
        })
        .collect();

    if mapped.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(num) = mapped.parse::<u32>() {
            if num >= 12 && mapped.len() == 2 {
                let mut chars = mapped.chars();
                let d1 = chars.next().unwrap();
                let d2 = chars.next().unwrap();
                if matches!(d2, '5' | '6') && ('1'..='9').contains(&d1) {
                    return format!("{}Б", d1);
                }
            }
        }
    }
    mapped
}

fn parse_class_header_cell(raw: &str) -> Option<String> {
    parse_class_header_inner(raw, true)
}

fn parse_class_header_token(raw: &str) -> Option<String> {
    parse_class_header_inner(raw, false)
}

fn parse_class_header_inner(raw: &str, allow_single_digit: bool) -> Option<String> {
    let norm_pre = normalize_class_query(raw);
    if norm_pre.is_empty() || norm_pre.chars().count() > 4 {
        return None;
    }
    let mut fixed = String::new();
    for (idx, ch) in norm_pre.chars().enumerate() {
        if idx == 0 && matches!(ch, 'Ч' | 'ч') {
            fixed.push('4');
        } else {
            fixed.push(ch);
        }
    }
    let norm = normalize_class_query(&fixed);
    static CLASS_RE: OnceLock<Regex> = OnceLock::new();
    let re = CLASS_RE.get_or_init(|| Regex::new(r"^(\d{1,2})([А-ЯЁ])?$").expect("valid class regex"));
    let caps = re.captures(&norm)?;
    let grade: u8 = caps.get(1)?.as_str().parse().ok()?;
    if !(1..=11).contains(&grade) {
        return None;
    }
    if caps.get(2).is_none() && !(grade >= 10 || (allow_single_digit && grade == 1)) {
        return None;
    }
    Some(norm)
}

fn parse_header_texts(texts: &[String]) -> (Option<String>, Option<String>, Option<String>) {
    static DATE_RE: OnceLock<Regex> = OnceLock::new();
    let date_re =
        DATE_RE.get_or_init(|| Regex::new(r"(\d{1,2})[.,/](\d{2})[.,/](20\d{2})").expect("valid date regex"));
    let weekdays = [
        ("ПОНЕДЕЛЬНИК", "Понедельник"),
        ("ВТОРНИК", "Вторник"),
        ("СРЕД", "Среда"),
        ("ЧЕТВЕР", "Четверг"),
        ("4ETBEP", "Четверг"),
        ("ПЯТНИЦ", "Пятница"),
        ("СУББОТ", "Суббота"),
        ("ВОСКРЕС", "Воскресенье"),
    ];

    let mut raw_header = None;
    let mut found_date = None;
    let mut found_weekday = None;

    for text in texts {
        let has_date = date_re.captures(text);
        let upper = normalize_class_query(text);
        let upper_raw = text.to_uppercase();
        let has_wd = weekdays
            .iter()
            .find(|(pat, _)| upper.contains(pat) || upper_raw.contains(pat));

        if has_date.is_some() || has_wd.is_some() {
            raw_header = Some(text.clone());
            if let Some(caps) = has_date {
                let d: u32 = caps[1].parse().unwrap_or(0);
                let m: u32 = caps[2].parse().unwrap_or(0);
                let y: i32 = caps[3].parse().unwrap_or(0);
                if let Some(nd) = NaiveDate::from_ymd_opt(y, m, d) {
                    found_date = Some(format!("{:02}.{:02}.{:04}", nd.day(), nd.month(), nd.year()));
                    found_weekday = Some(weekday_ru(nd.weekday()).to_string());
                } else {
                    found_date = Some(format!("{:02}.{:02}.{:04}", d, m, y));
                }
            }
            if found_weekday.is_none() {
                if let Some((_, wd_ru)) = has_wd {
                    found_weekday = Some((*wd_ru).to_string());
                }
            }
            if found_date.is_some() && found_weekday.is_some() {
                break;
            }
        }
    }

    (found_weekday, found_date, raw_header)
}

fn clean_lesson_num_token(tok: &str) -> Option<u8> {
    let t = tok.trim().trim_end_matches('.');
    if t.chars().count() == 1 {
        let ch = t.chars().next()?;
        let mapped = match ch {
            '1' | 'I' | 'l' | '|' => '1',
            '2' => '2',
            '3' | 'З' | 'з' => '3',
            '4' => '4',
            '5' | 'S' => '5',
            '6' | 'б' => '6',
            '7' => '7',
            '8' => '8',
            '9' => '9',
            _ => return None,
        };
        return mapped.to_digit(10).map(|d| d as u8);
    }
    if let Ok(n) = t.parse::<u8>() {
        if (1..=14).contains(&n) {
            return Some(n);
        }
    }
    None
}

fn normalize_room_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'з' | 'З' => '3',
            'о' | 'О' | 'O' => '0',
            'б' => '6',
            '\\' | '|' | ':' | '(' | ';' => '/',
            _ => c,
        })
        .collect()
}

fn is_gym_room_token(raw: &str) -> bool {
    let lower = raw.trim().to_lowercase();
    matches!(
        lower.as_str(),
        "c.3" | "с.3" | "c.з" | "с.з" | "с.1" | "c.1" | "е.з" | "е.3" | "e.3" | "сз" | "c3"
            | "с/з" | "c/3" | "с." | "c."
    )
}

fn clean_room_text(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_matches(|c| matches!(c, '$' | '№' | '|' | '.' | '-' | ',' | '_' | '—'))
        .trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains('w') || trimmed.contains('W') {
        return String::new();
    }
    if is_gym_room_token(trimmed) {
        return "с.з".to_string();
    }
    let has_digit = trimmed.chars().any(|c| c.is_ascii_digit());
    if !has_digit {
        if trimmed.chars().count() < 2 {
            return String::new();
        }
        // Pure text room like "акт", "спортзал" -> normalize Cyrillic lookalikes unconditionally
        return clean_cyrillic_word(trimmed, false);
    }
    let has_alpha_word = trimmed
        .split_whitespace()
        .any(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 2);
    if has_alpha_word {
        return clean_subject_text(&trimmed.replace('\\', "/"));
    }

    let mut s = normalize_room_digits(trimmed);
    // Treat `.` between two >=2-digit numbers (`20.30`, `30.39`) as `/`, while `3.4` -> `34`
    if let Some((l, r)) = s.split_once('.') {
        if l.chars().all(|c| c.is_ascii_digit()) && r.chars().all(|c| c.is_ascii_digit()) {
            if l.len() >= 2 && r.len() >= 2 {
                s = format!("{}/{}", l, r);
            } else {
                s = format!("{}{}", l, r);
            }
        }
    }
    s = s.replace([' ', '-'], "");
    s = s.trim_matches('/').to_string();
    if let Some((left, right)) = s.split_once('/') {
        if left.len() == 3
            && left.chars().all(|c| c.is_ascii_digit())
            && left.ends_with('1')
            && right.len() == 2
            && right.chars().all(|c| c.is_ascii_digit())
        {
            return format!("{}/{}", &left[..2], right);
        }
    }
    if s.len() == 5 && s.chars().all(|c| c.is_ascii_digit()) && s.as_bytes()[2] == b'1' {
        return format!("{}/{}", &s[0..2], &s[3..5]);
    }
    if s.len() == 4 && s.chars().all(|c| c.is_ascii_digit()) {
        return format!("{}/{}", &s[0..2], &s[2..4]);
    }
    s
}

fn looks_like_room(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.chars().count() > 14 {
        return false;
    }
    if is_gym_room_token(s) {
        return true;
    }
    let norm = normalize_room_digits(s);
    let has_digit = norm.chars().any(|c| c.is_ascii_digit());
    let all_room_chars = norm
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '/' | '.' | ' ' | '-' | '$'));
    has_digit && all_room_chars
}

fn looks_like_room_or_word_room(raw: &str) -> bool {
    if looks_like_room(raw) {
        return true;
    }
    let s = raw.trim();
    !s.is_empty() && s.chars().count() <= 10 && !s.contains('(')
}

fn split_merged_lesson_text(text: &str) -> (Option<u8>, String, Option<String>) {
    let mut rest = text.trim();
    let mut num = None;

    let mut chars = rest.char_indices();
    if let Some((_, first)) = chars.next() {
        let maybe_digit = match first {
            '1'..='9' => first.to_digit(10).map(|d| d as u8),
            'б' => match chars.next() {
                Some((_, second)) if second.is_whitespace() || second == '.' => Some(6),
                _ => None,
            },
            _ => None,
        };
        if let Some(d) = maybe_digit {
            let after = rest[first.len_utf8()..].trim_start();
            if !after.starts_with(|c: char| c.is_ascii_digit()) && !after.is_empty() {
                num = Some(d);
                rest = after;
            }
        }
    }

    let mut room = None;
    if let Some((idx, _)) = rest.rmatch_indices(' ').next() {
        let tail = rest[idx + 1..].trim();
        let norm = normalize_room_digits(tail);
        let has_digit = norm.chars().any(|c| c.is_ascii_digit());
        let all_room = norm
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '/' | '.' | '-'));
        if is_gym_room_token(tail) || (has_digit && all_room) {
            room = Some(clean_room_text(tail));
            rest = rest[..idx].trim();
        }
    }

    (num, rest.to_string(), room)
}

fn clean_cyrillic_word(word: &str, fix_digits_as_cyr: bool) -> String {
    let mostly_upper = word
        .chars()
        .filter(|c| c.is_alphabetic())
        .all(|c| c.is_uppercase());
    word.chars()
        .map(|c| match c {
            'a' => 'а',
            'c' => 'с',
            'e' => 'е',
            'k' => 'к',
            'm' => 'м',
            'n' => 'п',
            'o' => 'о',
            'p' => 'р',
            'r' => 'г',
            's' => 'с',
            'u' => 'у',
            'x' => 'х',
            'y' => 'у',
            'v' => 'в',
            'A' => 'А',
            // PP-OCRv5 frequently emits Latin 'B' for printed Cyrillic 'Б' (e.g. "7Б", "9Б")
            'B' => 'Б',
            'C' => 'С',
            'E' => 'Е',
            'H' => 'Н',
            'K' => 'К',
            'M' => 'М',
            'O' => 'О',
            'P' => 'Р',
            'T' => 'Т',
            'X' => 'Х',
            'Y' => 'У',
            'Γ' => 'Г',
            'φ' => 'ф',
            'і' => 'и',
            'І' => 'И',
            '3' if fix_digits_as_cyr => if mostly_upper { 'З' } else { 'з' },
            '6' if fix_digits_as_cyr => if mostly_upper { 'Б' } else { 'б' },
            '0' if fix_digits_as_cyr => if mostly_upper { 'О' } else { 'о' },
            '4' if fix_digits_as_cyr && !mostly_upper => 'ч',
            _ => c,
        })
        .collect()
}

fn apply_russian_ocr_endings(word: &str) -> String {
    let lower = word.to_lowercase();
    let preserve_all_upper = word.chars().count() >= 3
        && word.chars().filter(|c| c.is_alphabetic()).all(|c| c.is_uppercase());
    let preserve_cap = !preserve_all_upper
        && word.chars().next().map_or(false, |c| c.is_uppercase());

    let mut fixed = if let Some(stem) = lower.strip_suffix("нне") {
        format!("{}ние", stem)
    } else if let Some(stem) = lower.strip_suffix("гня") {
        format!("{}гия", stem)
    } else if let Some(stem) = lower.strip_suffix("мня") {
        format!("{}мия", stem)
    } else if let Some(stem) = lower.strip_suffix("рня") {
        format!("{}рия", stem)
    } else if let Some(stem) = lower.strip_suffix("фня") {
        format!("{}фия", stem)
    } else {
        lower
    };

    if preserve_all_upper {
        fixed = fixed.to_uppercase();
    } else if preserve_cap {
        let mut chs = fixed.chars();
        if let Some(first) = chs.next() {
            fixed = format!("{}{}", first.to_uppercase(), chs.as_str());
        }
    }
    fixed
}

fn ocr_char_cost(a: char, b: char) -> f32 {
    if a == b {
        return 0.0;
    }
    let pair = if a < b { (a, b) } else { (b, a) };
    match pair {
        ('и', 'н') | ('и', 'п') | ('а', 'о') | ('3', 'з') | ('6', 'б') | ('е', 'с') => 0.18,
        ('и', 'л') | ('л', 'н') | ('г', 'р') | ('г', 'т') | ('д', 'л') | ('в', 'б')
        | ('у', 'х') | ('м', 'н') | ('ш', 'щ') | ('и', 'й') | ('е', 'ё') | ('р', 'т')
        | ('к', 'х') | ('а', 'я') | ('и', 'у') | ('и', 'ц') | ('г', 'л') | ('и', 'ш')
        | ('з', 'э') => 0.30,
        (' ', '.') | (' ', '-') | ('.', ',') | (' ', ',') => 0.15,
        _ => 1.0,
    }
}

fn ocr_weighted_distance(src: &str, tgt: &str) -> f32 {
    let a: Vec<char> = src.chars().collect();
    let b: Vec<char> = tgt.chars().collect();
    let n = a.len();
    let m = b.len();
    let mut dp = vec![vec![0.0f32; m + 1]; n + 1];

    for i in 1..=n {
        let del_cost = if a[i - 1] == ' ' || a[i - 1] == '.' { 0.25 } else { 0.85 };
        dp[i][0] = dp[i - 1][0] + del_cost;
    }
    for j in 1..=m {
        // Missing first clipped character on long words (`иология` -> `биология`) is cheap
        let ins_cost = if j == 1 && m >= 6 {
            0.35
        } else if b[j - 1] == ' ' || b[j - 1] == '.' {
            0.25
        } else {
            0.85
        };
        dp[0][j] = dp[0][j - 1] + ins_cost;
    }

    for i in 1..=n {
        for j in 1..=m {
            let del = dp[i - 1][j] + if a[i - 1] == ' ' { 0.25 } else { 0.85 };
            let ins = dp[i][j - 1] + if b[j - 1] == ' ' || b[j - 1] == '.' { 0.25 } else { 0.85 };
            let sub = dp[i - 1][j - 1] + ocr_char_cost(a[i - 1], b[j - 1]);
            dp[i][j] = del.min(ins).min(sub);
        }
    }
    dp[n][m]
}

const KNOWN_SUBJECTS: &[&str] = &[
    "алгебра",
    "английский язык",
    "английский",
    "астрономия",
    "биология",
    "биолог",
    "введ.в нов.ист",
    "вер.и стат",
    "вероятность и статистика",
    "география",
    "геометрия",
    "ИЗО",
    "ин.яз",
    "индивид.проект",
    "индивидуальный проект",
    "информ",
    "информат",
    "информатика",
    "иностранный язык",
    "ист",
    "история",
    "китайский язык",
    "краеведение",
    "лит.чт",
    "литература",
    "логика",
    "мат.грам",
    "матем.грам",
    "математика",
    "музыка",
    "МХК",
    "немецкий язык",
    "ОБЖ",
    "ОБЗР",
    "обществознание",
    "окр.мир",
    "окружающий мир",
    "ОРКСЭ",
    "письмо",
    "право",
    "природоведение",
    "ПРМЗ",
    "Разг.о важном",
    "Разговоры о важном",
    "Разговоры о важн",
    "рисование",
    "ритмика",
    "робототехника",
    "родная речь",
    "родной язык",
    "родная литература",
    "Россия-мои горизонты",
    "Россия-мои гориз",
    "русский язык",
    "технология",
    "труд",
    "физика",
    "физкультура",
    "фин.грам",
    "французский язык",
    "химия",
    "черчение",
    "чтение",
    "шахматы",
    "экология",
    "экономика",
    "этика",
];

fn normalize_single_subject_segment(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_start_matches(['.', ',', '-', '|', '+', '_', ' ', '—', '–', '\'', '‘', '’', '…', '[', ']'])
        .trim_end_matches(['.', ',', '_', '|', ' ', '—', '–', '-', '\'', '…', '[', ']']);
    if trimmed.is_empty() {
        return String::new();
    }

    // Separate spaces cleanly before '(' so `труд(технология)` == `труд (технология)`
    let spaced = trimmed.replace('(', " (").replace("  (", " (");

    // Step 1: Universal Cyrillic lookalike & digit-in-word normalization
    let mut words: Vec<String> = Vec::new();
    for word in spaced.split_whitespace() {
        let has_cyr = word
            .chars()
            .any(|c| ('А'..='я').contains(&c) || c == 'Ё' || c == 'ё');
        let all_ascii = word.chars().all(|c| c.is_ascii_alphabetic());
        let caps_lookalike = word.chars().count() >= 3
            && word.chars().all(|c| {
                matches!(
                    c,
                    'A' | 'B' | 'C' | 'E' | 'H' | 'K' | 'M' | 'O' | 'P' | 'T' | 'X' | 'Y'
                )
            });
        let cyr_mixed = has_cyr || !all_ascii || caps_lookalike || spaced.chars().any(|c| ('А'..='я').contains(&c));

        let w = if cyr_mixed {
            let w0 = clean_cyrillic_word(word, true);
            apply_russian_ocr_endings(&w0)
        } else {
            word.to_string()
        };
        let w = match w.to_lowercase().as_str() {
            "огэ" => "ОГЭ".to_string(),
            "егэ" => "ЕГЭ".to_string(),
            "обзр" => "ОБЗР".to_string(),
            "орксэ" => "ОРКСЭ".to_string(),
            "изо" => "ИЗО".to_string(),
            _ => w,
        };
        words.push(w);
    }

    // Strip border-noise "owb"/"wb" attached to valid qualifiers (e.g. `Уwb` -> `У`),
    // and drop purely bogus border-artifact tokens containing 'w' / ending in `оb`/`ob`
    let mut filtered_words = Vec::with_capacity(words.len());
    for w in words {
        let low = w.to_lowercase();
        if let Some(prefix) = w.strip_suffix("owb").or_else(|| w.strip_suffix("wb")) {
            let clean_p = prefix.trim_end_matches(['о', 'o', 'l']);
            if !clean_p.is_empty() && !clean_p.contains('w') && clean_p.chars().count() <= 2 {
                filtered_words.push(clean_p.to_string());
            }
            continue;
        }
        if low.contains('w') {
            continue;
        }
        filtered_words.push(w);
    }
    words = filtered_words;
    if words.len() >= 2 {
        let first_clean = words[0].to_lowercase();
        if (first_clean.ends_with("ob") || first_clean.ends_with("оb")) && first_clean.chars().count() <= 6 {
            words.remove(0);
        }
    }

    // Drop single-char stray OCR noise prefix before a full subject word (keep valid prepositions)
    while words.len() >= 2 && words[0].chars().count() == 1 {
        let first_ch = words[0].chars().next().unwrap().to_lowercase().next().unwrap();
        let next_long = words[1].chars().count() >= 4;
        if next_long && !matches!(first_ch, 'в' | 'и' | 'о' | 'с' | 'у' | 'к') {
            words.remove(0);
        } else {
            break;
        }
    }

    let mut cleaned = words.join(" ");
    if cleaned.is_empty() {
        return cleaned;
    }
    let low_chk = cleaned.to_lowercase();
    if let Some(stem) = low_chk.strip_suffix("уб") {
        if stem.chars().count() >= 6 && !stem.ends_with(' ') {
            cleaned = format!("{} УБ", stem);
        }
    }

    // Step 2: Separate known trailing qualifier suffixes (`УБ`, `У`, `Б`, `в ЕГЭ`, `(технология) д/м`)
    let mut core = cleaned.as_str();
    let mut suffix = String::new();

    if let Some((pos, _)) = cleaned
        .char_indices()
        .find(|(idx, ch)| *ch == '(' && cleaned[*idx..].to_lowercase().starts_with("(техно"))
    {
        let head = cleaned[..pos].trim();
        let tail_raw = cleaned[pos..].trim();
        let head_fix = if ocr_weighted_distance(&head.to_lowercase(), "труд") <= 1.1 {
            "труд"
        } else {
            head
        };
        let tail_lower = tail_raw.to_lowercase();
        let gender = if tail_lower.ends_with('д') {
            " д"
        } else if tail_lower.ends_with('м') {
            " м"
        } else {
            ""
        };
        return format!("{} (технология){}", head_fix, gender);
    }

    let parts: Vec<&str> = cleaned.split_whitespace().collect();
    if parts.len() >= 2 {
        let last = *parts.last().unwrap();
        let last_norm = normalize_class_query(last);
        if matches!(last_norm.as_str(), "УБ" | "У" | "Б") {
            suffix = format!(" {}", last_norm);
            core = cleaned[..cleaned.len() - last.len()].trim();
        } else if matches!(last_norm.as_str(), "М" | "Д") {
            suffix = format!(" {}", last_norm.to_lowercase());
            core = cleaned[..cleaned.len() - last.len()].trim();
        } else if parts.len() >= 3 && parts[parts.len() - 2].eq_ignore_ascii_case("в") {
            let exam = normalize_class_query(last);
            if matches!(exam.as_str(), "ЕГЭ" | "ОГЭ") {
                suffix = format!(" в {}", exam);
                let without_last = cleaned.strip_suffix(last).unwrap_or(&cleaned).trim_end();
                let prep = parts[parts.len() - 2];
                core = without_last
                    .strip_suffix(prep)
                    .unwrap_or(without_last)
                    .trim_end();
            }
        }
    }

    let core_lower = core.to_lowercase();
    let core_chars = core_lower.chars().count();
    if core_chars >= 3 {
        let mut best_cand: Option<(&str, f32)> = None;
        for &cand in KNOWN_SUBJECTS {
            let cand_lower = cand.to_lowercase();
            let cand_chars = cand_lower.chars().count();
            if core_chars * 10 < cand_chars * 6 || core_chars * 10 > cand_chars * 14 {
                continue;
            }
            let dist = ocr_weighted_distance(&core_lower, &cand_lower);
            let max_dist = if cand_chars >= 13 {
                2.35
            } else if cand_chars >= 10 {
                1.85
            } else {
                1.45
            };
            if dist <= max_dist && dist <= (cand_chars as f32) * 0.28 {
                if best_cand.map_or(true, |(_, bd)| dist < bd) {
                    best_cand = Some((cand, dist));
                }
            }
        }
        if let Some((best, _)) = best_cand {
            let preserve_upper = !best.contains('.')
                && core.chars().filter(|c| c.is_alphabetic()).all(|c| c.is_uppercase())
                && best.chars().filter(|c| c.is_alphabetic()).all(|c| c.is_lowercase());
            let mut result = if preserve_upper && core_chars >= 4 {
                best.to_uppercase()
            } else {
                best.to_string()
            };
            result.push_str(&suffix);
            return result;
        }
    }

    cleaned
}

fn clean_subject_text(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .replace('\\', "/")
        .replace("труд минформ", "труд м/информ")
        .replace("труд динформ", "труд д/информ")
        .replace("трудминформ", "труд м/информ")
        .replace("трудинформ", "труд/информ");
    let trimmed = trimmed.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains('/') {
        let joined: Vec<String> = trimmed
            .split('/')
            .map(normalize_single_subject_segment)
            .filter(|s| !s.is_empty())
            .collect();
        if !joined.is_empty() {
            return joined.join("/");
        }
    }
    normalize_single_subject_segment(trimmed)
}

fn repair_lesson_sequence(lessons: &mut [Lesson]) {
    for i in 1..lessons.len().saturating_sub(1) {
        let prev = lessons[i - 1].number;
        let next = lessons[i + 1].number;
        if next == prev + 2 && lessons[i].number != prev + 1 {
            lessons[i].number = prev + 1;
        }
    }
    for i in 1..lessons.len() {
        if lessons[i].number <= lessons[i - 1].number {
            lessons[i].number = lessons[i - 1].number + 1;
        }
    }
}

fn sort_classes_naturally(classes: &mut [ClassSchedule]) {
    classes.sort_by_key(|c| {
        let digits: String = c.class_name.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        let grade: u8 = digits.parse().unwrap_or(99);
        let rest: String = c.class_name.chars().skip_while(|ch| ch.is_ascii_digit()).collect();
        (grade, rest)
    });
}

fn find_dynamic_column_splits(boxes: &[OcrBox], img_w: f64, header_y2: f64) -> Vec<f64> {
    let body: Vec<&OcrBox> = boxes.iter().filter(|b| b.y1 > header_y2 + 5.0).collect();
    if body.is_empty() {
        return Vec::new();
    }

    let w_int = img_w.ceil() as usize;
    let mut coverage = vec![0usize; w_int + 1];
    for b in &body {
        let x0 = (b.x1.floor().max(0.0) as usize).min(w_int);
        let x1 = (b.x2.ceil().max(0.0) as usize).min(w_int);
        for x in x0..=x1 {
            coverage[x] += 1;
        }
    }

    let min_gutter = (img_w * 0.015).max(12.0) as usize;
    let mut splits = Vec::new();
    let mut x = (img_w * 0.10) as usize;
    let x_end = (img_w * 0.90) as usize;

    while x < x_end {
        if coverage[x] == 0 {
            let start = x;
            while x < x_end && coverage[x] == 0 {
                x += 1;
            }
            if x - start >= min_gutter {
                splits.push(((start + x) as f64) * 0.5);
            }
        } else {
            x += 1;
        }
    }
    splits
}

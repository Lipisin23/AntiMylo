use autoparserasp::canteen::{self, CanteenDayMenu, CanteenSource};
use autoparserasp::parser::{
    normalize_class_query, ClassSchedule, ParsedPage, ScheduleParserEngine,
};
use chrono::NaiveDate;
use eframe::egui;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Instant;

enum WorkerMsg {
    EngineReady {
        request_id: u64,
        weak_mobile: bool,
        result: Result<Arc<ScheduleParserEngine>, String>,
    },
    Parsed {
        image_path: PathBuf,
        elapsed_ms: u128,
        result: Result<ParsedPage, String>,
    },
    CanteenReady {
        request_id: u64,
        result: CanteenDayMenu,
    },
    PreviewReady {
        path: PathBuf,
        thumb: Option<egui::ColorImage>,
        full: Option<egui::ColorImage>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UiLayoutMode {
    PhoneMirror,
    DesktopWide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PhoneTab {
    Schedule,
    Canteen,
    Widget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CanteenDateMode {
    Today,
    NextSchoolDay,
}

pub struct ScheduleApp {
    models_dir: PathBuf,
    engine: Option<Arc<ScheduleParserEngine>>,
    engine_req_id: u64,
    weak_mobile: bool,
    engine_status: String,
    engine_error: Option<String>,

    layout_mode: UiLayoutMode,
    active_tab: PhoneTab,
    show_image_modal: bool,

    selected_image: Option<PathBuf>,
    class_input: String,
    parsed_page: Option<ParsedPage>,
    parsed_for_path: Option<PathBuf>,
    last_elapsed_ms: Option<u128>,
    is_parsing: bool,
    parse_error: Option<String>,
    status_toast: Option<String>,

    preview_texture: Option<egui::TextureHandle>,
    full_texture: Option<egui::TextureHandle>,
    preview_path: Option<PathBuf>,

    canteen_date_mode: CanteenDateMode,
    canteen_menu: Option<CanteenDayMenu>,
    canteen_today_menu: Option<CanteenDayMenu>,
    canteen_loading: bool,
    canteen_req_id: u64,
    last_canteen_day: NaiveDate,

    tx: mpsc::Sender<WorkerMsg>,
    rx: mpsc::Receiver<WorkerMsg>,
}

// ============================================================================
// White & Soft Blue Design System
// ============================================================================
const BG_OLED: egui::Color32 = egui::Color32::from_rgb(244, 247, 252); // #F4F7FC
const SHEET_BG: egui::Color32 = egui::Color32::from_rgb(255, 255, 255); // #FFFFFF
const SHEET_BORDER: egui::Color32 = egui::Color32::from_rgb(227, 234, 245); // #E3EAF5
const TONAL_BG: egui::Color32 = egui::Color32::from_rgb(234, 240, 249); // #EAF0F9
const TONAL_BORDER: egui::Color32 = egui::Color32::from_rgb(214, 224, 240); // #D6E0F0
const HAIRLINE: egui::Color32 = egui::Color32::from_rgb(230, 237, 247); // #E6EDF7
const INPUT_BG: egui::Color32 = egui::Color32::from_rgb(241, 245, 251); // #F1F5FB

const TEXT_PRIMARY: egui::Color32 = egui::Color32::from_rgb(15, 30, 54); // #0F1E36
const TEXT_SECONDARY: egui::Color32 = egui::Color32::from_rgb(82, 102, 130); // #526682
const TEXT_TERTIARY: egui::Color32 = egui::Color32::from_rgb(134, 151, 176); // #8697B0

const CTA_BG: egui::Color32 = egui::Color32::from_rgb(74, 143, 231); // #4A8FE7 (soft blue)
const CTA_BG_DIM: egui::Color32 = egui::Color32::from_rgb(176, 204, 240);
const CTA_TEXT: egui::Color32 = egui::Color32::from_rgb(255, 255, 255);

// Restrained harmonious soft accents
const MINT_TEXT: egui::Color32 = egui::Color32::from_rgb(29, 122, 114); // #1D7A72
const MINT_BG: egui::Color32 = egui::Color32::from_rgb(230, 245, 243); // #E6F5F3
const AMBER_TEXT: egui::Color32 = egui::Color32::from_rgb(46, 110, 196); // #2E6EC4 (soft cobalt for food/stats)
const AMBER_BG: egui::Color32 = egui::Color32::from_rgb(235, 243, 254); // #EBF3FE
const INDIGO_TEXT: egui::Color32 = egui::Color32::from_rgb(90, 96, 194); // #5A60C2
const INDIGO_BG: egui::Color32 = egui::Color32::from_rgb(239, 240, 252); // #EFF0FC
const RED_TEXT: egui::Color32 = egui::Color32::from_rgb(209, 67, 67);

// Translucent frosted white-blue glass for widget (properly premultiplied!)
const WIDGET_GLASS: egui::Color32 = egui::Color32::from_rgba_premultiplied(172, 176, 180, 180);
const WIDGET_STROKE: egui::Color32 = egui::Color32::from_rgba_premultiplied(218, 218, 218, 218);

impl ScheduleApp {
    pub fn new(cc: &eframe::CreationContext<'_>, models_dir: PathBuf) -> Self {
        install_cyrillic_fonts(&cc.egui_ctx);
        configure_style(&cc.egui_ctx);

        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            models_dir,
            engine: None,
            engine_req_id: 0,
            weak_mobile: true,
            engine_status: "Загрузка OCR".to_string(),
            engine_error: None,
            layout_mode: UiLayoutMode::PhoneMirror,
            active_tab: PhoneTab::Schedule,
            show_image_modal: false,
            selected_image: None,
            class_input: "7А".to_string(),
            parsed_page: None,
            parsed_for_path: None,
            last_elapsed_ms: None,
            is_parsing: false,
            parse_error: None,
            status_toast: None,
            preview_texture: None,
            full_texture: None,
            preview_path: None,
            canteen_date_mode: CanteenDateMode::Today,
            canteen_menu: None,
            canteen_today_menu: None,
            canteen_loading: false,
            canteen_req_id: 0,
            last_canteen_day: canteen::today_local(),
            tx,
            rx,
        };
        app.reload_engine(&cc.egui_ctx, true);
        app.request_canteen_fetch(&cc.egui_ctx, false);
        app
    }

    fn reload_engine(&mut self, ctx: &egui::Context, weak_mobile: bool) {
        self.engine_req_id = self.engine_req_id.wrapping_add(1);
        let req_id = self.engine_req_id;
        self.weak_mobile = weak_mobile;
        self.engine = None;
        self.engine_error = None;
        self.engine_status = "Загрузка OCR".to_string();
        let tx_init = self.tx.clone();
        let models_clone = self.models_dir.clone();
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let res = catch_unwind(AssertUnwindSafe(|| {
                ScheduleParserEngine::load(&models_clone, weak_mobile)
                    .map(Arc::new)
                    .map_err(|e| format!("{:#}", e))
            }))
            .unwrap_or_else(|_| Err("Критическая ошибка загрузки OCR (panic)".to_string()));
            let _ = tx_init.send(WorkerMsg::EngineReady {
                request_id: req_id,
                weak_mobile,
                result: res,
            });
            ctx_clone.request_repaint();
        });
    }

    fn active_canteen_date(&self) -> NaiveDate {
        let today = canteen::today_local();
        match self.canteen_date_mode {
            CanteenDateMode::Today => today,
            CanteenDateMode::NextSchoolDay => canteen::next_school_day_after(today),
        }
    }

    fn request_canteen_fetch(&mut self, ctx: &egui::Context, force_refresh: bool) {
        self.canteen_req_id = self.canteen_req_id.wrapping_add(1);
        let req_id = self.canteen_req_id;
        self.last_canteen_day = canteen::today_local();
        let date = self.active_canteen_date();
        let cache_dir = canteen::default_cache_dir();
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();

        let req_date = date;
        self.canteen_loading = true;
        thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| {
                canteen::fetch_canteen_menu(req_date, &cache_dir, force_refresh)
            }))
            .unwrap_or_else(|_| {
                CanteenDayMenu::empty(
                    req_date,
                    CanteenSource::Unavailable {
                        reason: "Ошибка обработки меню".to_string(),
                    },
                )
            });
            let _ = tx.send(WorkerMsg::CanteenReady {
                request_id: req_id,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn start_parse(&mut self, ctx: &egui::Context, force: bool) {
        if self.is_parsing {
            return;
        }
        let Some(img_path) = self.selected_image.clone() else {
            self.parse_error = Some("Сначала выберите или вставьте фото изменений.".to_string());
            return;
        };
        if !force && self.parsed_for_path.as_ref() == Some(&img_path) && self.parsed_page.is_some() {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            self.parse_error = Some(if self.engine_error.is_some() {
                "OCR-движок не загрузился — проверьте папку models или смените режим.".to_string()
            } else {
                "OCR-движок ещё загружается.".to_string()
            });
            return;
        };

        self.is_parsing = true;
        self.parse_error = None;
        self.status_toast = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();

        thread::spawn(move || {
            let t0 = Instant::now();
            let res = catch_unwind(AssertUnwindSafe(|| {
                engine
                    .parse_image_path(&img_path)
                    .map_err(|e| format!("{:#}", e))
            }))
            .unwrap_or_else(|_| Err("Критическая ошибка разбора таблицы (panic)".to_string()));
            let elapsed_ms = t0.elapsed().as_millis();
            let _ = tx.send(WorkerMsg::Parsed {
                image_path: img_path,
                elapsed_ms,
                result: res,
            });
            ctx.request_repaint();
        });
    }

    fn select_and_parse(&mut self, ctx: &egui::Context, path: PathBuf) {
        if self.is_parsing {
            self.status_toast = Some("Дождитесь завершения распознавания".to_string());
            return;
        }
        self.selected_image = Some(path);
        self.parsed_page = None;
        self.parsed_for_path = None;
        self.last_elapsed_ms = None;
        self.parse_error = None;
        self.status_toast = None;
        self.preview_path = None;
        self.active_tab = PhoneTab::Schedule;
        if self.engine.is_some() {
            self.start_parse(ctx, true);
        }
    }

    fn paste_image_from_clipboard(&mut self, ctx: &egui::Context) {
        if self.is_parsing {
            return;
        }
        let Ok(mut cb) = arboard::Clipboard::new() else {
            self.parse_error = Some("Не удалось открыть буфер обмена.".to_string());
            return;
        };

        if let Ok(img_data) = cb.get_image() {
            let w = img_data.width as u32;
            let h = img_data.height as u32;
            if let Some(rgba) = image::RgbaImage::from_raw(w, h, img_data.bytes.into_owned()) {
                let out_path = std::env::temp_dir().join("antimylo_clipboard.png");
                if rgba.save(&out_path).is_ok() {
                    self.select_and_parse(ctx, out_path);
                    return;
                }
            }
        }

        if let Ok(txt) = cb.get_text() {
            let trimmed = txt.trim().trim_matches('"');
            let cand = PathBuf::from(trimmed);
            if cand.is_file() {
                if let Some(ext) = cand.extension().and_then(|e| e.to_str()) {
                    if matches!(
                        ext.to_lowercase().as_str(),
                        "jpg" | "jpeg" | "png" | "webp" | "bmp"
                    ) {
                        self.select_and_parse(ctx, cand);
                        return;
                    }
                }
            }
        }

        self.status_toast = Some("В буфере нет картинки".to_string());
    }

    fn pick_photo_dialog(&mut self, ctx: &egui::Context) {
        if self.is_parsing {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Изображения", &["jpg", "jpeg", "png", "webp", "bmp"])
            .pick_file()
        {
            self.select_and_parse(ctx, path);
        }
    }

    fn ensure_preview(&mut self, ctx: &egui::Context) {
        if self.selected_image == self.preview_path {
            return;
        }
        self.preview_path = self.selected_image.clone();
        self.preview_texture = None;
        self.full_texture = None;

        if let Some(path) = self.selected_image.clone() {
            let tx = self.tx.clone();
            let ctx_clone = ctx.clone();
            thread::spawn(move || {
                let (thumb, full) = match image::open(&path) {
                    Ok(img) => {
                        let t = img.thumbnail(280, 280).to_rgba8();
                        let t_img = egui::ColorImage::from_rgba_unmultiplied(
                            [t.width() as usize, t.height() as usize],
                            t.as_raw(),
                        );
                        let f = img.thumbnail(1600, 1600).to_rgba8();
                        let f_img = egui::ColorImage::from_rgba_unmultiplied(
                            [f.width() as usize, f.height() as usize],
                            f.as_raw(),
                        );
                        (Some(t_img), Some(f_img))
                    }
                    Err(_) => (None, None),
                };
                let _ = tx.send(WorkerMsg::PreviewReady { path, thumb, full });
                ctx_clone.request_repaint();
            });
        }
    }

    fn matched_class(&self) -> Option<&ClassSchedule> {
        let page = self.parsed_page.as_ref()?;
        let query = normalize_class_query(&self.class_input);
        if query.is_empty() {
            return None;
        }
        page.classes.iter().find(|c| c.class_name == query)
    }

    fn canteen_badge_style(source: &CanteenSource) -> (egui::Color32, egui::Color32) {
        match source {
            CanteenSource::ExactDaily => (AMBER_BG, AMBER_TEXT),
            CanteenSource::Predicted { .. } => (INDIGO_BG, INDIGO_TEXT),
            _ => (TONAL_BG, TEXT_SECONDARY),
        }
    }

    fn primary_btn(&self, label: &str, enabled: bool, width: f32, height: f32) -> egui::Button<'static> {
        egui::Button::new(
            egui::RichText::new(label.to_string())
                .size(13.5)
                .strong()
                .color(if enabled { CTA_TEXT } else { TEXT_SECONDARY }),
        )
        .fill(if enabled { CTA_BG } else { CTA_BG_DIM })
        .stroke(egui::Stroke::NONE)
        .corner_radius(height * 0.5)
        .min_size(egui::vec2(width, height))
    }

    fn tonal_btn(&self, label: &str, enabled: bool, width: f32, height: f32) -> egui::Button<'static> {
        egui::Button::new(
            egui::RichText::new(label.to_string())
                .size(13.0)
                .strong()
                .color(if enabled { TEXT_PRIMARY } else { TEXT_TERTIARY }),
        )
        .fill(if enabled { TONAL_BG } else { SHEET_BG })
        .stroke(egui::Stroke::new(
            1.0_f32,
            if enabled { TONAL_BORDER } else { SHEET_BORDER },
        ))
        .corner_radius(height * 0.5)
        .min_size(egui::vec2(width, height))
    }

    fn render_hairline(&self, ui: &mut egui::Ui, indent_left: f32) {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + indent_left, rect.center().y),
                egui::pos2(rect.right(), rect.center().y),
            ],
            egui::Stroke::new(1.0_f32, HAIRLINE),
        );
    }

    fn render_live_dot(&self, ui: &mut egui::Ui, color: egui::Color32, radius: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(radius * 2.4, radius * 2.4), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), radius, color);
    }

    fn render_class_input(&mut self, ui: &mut egui::Ui, busy: bool, width: f32) -> bool {
        let mut enter_pressed = false;
        egui::Frame::NONE
            .fill(INPUT_BG)
            .corner_radius(10.0_f32)
            .stroke(egui::Stroke::new(1.0_f32, TONAL_BORDER))
            .inner_margin(egui::Margin::symmetric(8, 7))
            .show(ui, |ui| {
                let inner_w = (width - 16.0).max(36.0);
                ui.set_width(inner_w);
                let te = egui::TextEdit::singleline(&mut self.class_input)
                    .frame(false)
                    .desired_width(inner_w)
                    .horizontal_align(egui::Align::Center)
                    .text_color(if busy { TEXT_TERTIARY } else { TEXT_PRIMARY })
                    .hint_text("7А")
                    .interactive(!busy);
                let resp = ui.add(te);
                enter_pressed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        enter_pressed
    }

    fn render_lessons_sheet(&self, ui: &mut egui::Ui, cls: &ClassSchedule) {
        egui::Frame::NONE
            .fill(SHEET_BG)
            .corner_radius(20.0_f32)
            .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
            .inner_margin(egui::Margin::symmetric(16, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (i, l) in cls.lessons.iter().enumerate() {
                    if i > 0 {
                        self.render_hairline(ui, 30.0);
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(24.0, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.label(
                                    egui::RichText::new(format!("{:02}", l.number))
                                        .size(11.5)
                                        .monospace()
                                        .color(TEXT_TERTIARY),
                                );
                            },
                        );
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(if l.subject.is_empty() {
                                "—"
                            } else {
                                &l.subject
                            })
                            .size(14.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                        );
                        if !l.room.is_empty() {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    egui::Frame::NONE
                                        .fill(MINT_BG)
                                        .corner_radius(7.0_f32)
                                        .inner_margin(egui::Margin::symmetric(7, 2))
                                        .show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(&l.room)
                                                    .size(11.0)
                                                    .strong()
                                                    .color(MINT_TEXT),
                                            );
                                        });
                                },
                            );
                        }
                    });
                    ui.add_space(10.0);
                }
            });
    }

    fn render_class_chips_strip(&mut self, ui: &mut egui::Ui, page: &ParsedPage, id_salt: &str) {
        if page.classes.is_empty() {
            return;
        }
        let mut clicked_cls: Option<String> = None;
        egui::ScrollArea::horizontal()
            .id_salt(id_salt)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let cur = normalize_class_query(&self.class_input);
                    for c in &page.classes {
                        let active = c.class_name == cur;
                        let btn = egui::Button::new(
                            egui::RichText::new(&c.class_name)
                                .size(12.5)
                                .strong()
                                .color(if active { CTA_TEXT } else { TEXT_SECONDARY }),
                        )
                        .fill(if active { CTA_BG } else { TONAL_BG })
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(16.0_f32)
                        .min_size(egui::vec2(46.0, 32.0));
                        if ui.add_enabled(!self.is_parsing, btn).clicked() {
                            clicked_cls = Some(c.class_name.clone());
                        }
                    }
                });
            });
        if let Some(c) = clicked_cls {
            self.class_input = c;
        }
    }

    fn render_canteen_segmented(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut switch_to: Option<CanteenDateMode> = None;
        egui::Frame::NONE
            .fill(TONAL_BG)
            .corner_radius(12.0_f32)
            .inner_margin(egui::Margin::same(3))
            .show(ui, |ui| {
                let gap = 3.0_f32;
                let half_w = ((ui.available_width() - gap) * 0.5).max(80.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (mode, label) in [
                        (CanteenDateMode::Today, "Сегодня"),
                        (CanteenDateMode::NextSchoolDay, "След. учебн."),
                    ] {
                        let active = self.canteen_date_mode == mode;
                        let btn = egui::Button::new(
                            egui::RichText::new(label)
                                .size(12.5)
                                .strong()
                                .color(if active { CTA_TEXT } else { TEXT_SECONDARY }),
                        )
                        .fill(if active {
                            CTA_BG
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(9.0_f32)
                        .min_size(egui::vec2(half_w, 30.0));
                        if ui.add(btn).clicked() && !active {
                            switch_to = Some(mode);
                        }
                    }
                });
            });
        if let Some(mode) = switch_to {
            self.canteen_date_mode = mode;
            self.request_canteen_fetch(ctx, false);
        }
    }

    fn render_canteen_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut switch_next = false;
        let mut refresh_clicked = false;

        // Top eyebrow + title + refresh
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let eyebrow = self
                    .canteen_menu
                    .as_ref()
                    .map(|m| m.weekday_ru.to_uppercase())
                    .unwrap_or_else(|| "СТОЛОВКА".to_string());
                ui.label(
                    egui::RichText::new(eyebrow)
                        .size(10.5)
                        .strong()
                        .color(TEXT_TERTIARY),
                );
                let big_date = self
                    .canteen_menu
                    .as_ref()
                    .map(|m| m.formatted_date())
                    .unwrap_or_else(|| canteen::today_local().format("%d.%m.%Y").to_string());
                ui.label(
                    egui::RichText::new(big_date)
                        .size(23.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.canteen_loading {
                    ui.spinner();
                } else {
                    let btn = egui::Button::new(
                        egui::RichText::new("Обновить")
                            .size(11.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    )
                    .fill(TONAL_BG)
                    .stroke(egui::Stroke::new(1.0_f32, TONAL_BORDER))
                    .corner_radius(14.0_f32)
                    .min_size(egui::vec2(0.0, 28.0));
                    if ui.add(btn).clicked() {
                        refresh_clicked = true;
                    }
                }
                if let Some(ref menu) = self.canteen_menu {
                    let (bg, fg) = Self::canteen_badge_style(&menu.source);
                    egui::Frame::NONE
                        .fill(bg)
                        .corner_radius(12.0_f32)
                        .inner_margin(egui::Margin::symmetric(9, 4))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(menu.source_badge())
                                    .size(10.5)
                                    .strong()
                                    .color(fg),
                            );
                        });
                }
            });
        });

        ui.add_space(12.0);
        self.render_canteen_segmented(ui, ctx);
        ui.add_space(12.0);

        if let Some(ref menu) = self.canteen_menu {
            if menu.dishes.is_empty() {
                egui::Frame::NONE
                    .fill(SHEET_BG)
                    .corner_radius(20.0_f32)
                    .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                    .inner_margin(egui::Margin::symmetric(20, 24))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new(menu.source_badge())
                                    .size(17.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(menu.source_detail())
                                    .size(12.5)
                                    .color(TEXT_SECONDARY),
                            );
                            if matches!(menu.source, CanteenSource::Weekend) {
                                ui.add_space(14.0);
                                if ui.add(self.primary_btn("Посмотреть Пн", true, 160.0, 38.0)).clicked() {
                                    switch_next = true;
                                }
                            }
                        });
                    });
            } else {
                // 3-stat macro trio (Apple Health vibe)
                egui::Frame::NONE
                    .fill(SHEET_BG)
                    .corner_radius(20.0_f32)
                    .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                    .inner_margin(egui::Margin::symmetric(12, 14))
                    .show(ui, |ui| {
                        let col_w = ui.available_width() / 3.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let stats = [
                                (format!("{:.0}", menu.total_kcal), "ККАЛ", AMBER_TEXT),
                                (format!("{} г", menu.total_weight_g), "ВЫХОД", TEXT_PRIMARY),
                                (format!("{:.0} ₽", menu.total_price_rub), "ЦЕНА", TEXT_PRIMARY),
                            ];
                            for (idx, (val, cap, color)) in stats.into_iter().enumerate() {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(col_w, 42.0),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| {
                                        if idx > 0 {
                                            let r = ui.max_rect();
                                            ui.painter().line_segment(
                                                [
                                                    egui::pos2(r.left(), r.top() + 6.0),
                                                    egui::pos2(r.left(), r.bottom() - 6.0),
                                                ],
                                                egui::Stroke::new(1.0_f32, HAIRLINE),
                                            );
                                        }
                                        ui.label(
                                            egui::RichText::new(val)
                                                .size(20.0)
                                                .strong()
                                                .color(color),
                                        );
                                        ui.label(
                                            egui::RichText::new(cap)
                                                .size(9.5)
                                                .strong()
                                                .color(TEXT_TERTIARY),
                                        );
                                    },
                                );
                            }
                        });
                    });

                ui.add_space(10.0);

                // Clean hairline dish list
                egui::Frame::NONE
                    .fill(SHEET_BG)
                    .corner_radius(20.0_f32)
                    .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                    .inner_margin(egui::Margin::symmetric(16, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (i, d) in menu.dishes.iter().enumerate() {
                            if i > 0 {
                                self.render_hairline(ui, 0.0);
                            }
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_max_width((ui.available_width() - 68.0).max(120.0));
                                    ui.label(
                                        egui::RichText::new(&d.name)
                                            .size(13.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    let mut sub = Vec::new();
                                    if !d.section.is_empty() {
                                        sub.push(d.section.clone());
                                    }
                                    if let Some(w) = d.weight_g {
                                        sub.push(format!("{} г", w));
                                    }
                                    if !sub.is_empty() {
                                        ui.label(
                                            egui::RichText::new(sub.join(" • "))
                                                .size(11.0)
                                                .color(TEXT_TERTIARY),
                                        );
                                    }
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.vertical(|ui| {
                                            ui.with_layout(
                                                egui::Layout::top_down(egui::Align::Max),
                                                |ui| {
                                                    if let Some(p) = d.price_rub {
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{:.0} ₽",
                                                                p
                                                            ))
                                                            .size(13.5)
                                                            .strong()
                                                            .color(TEXT_PRIMARY),
                                                        );
                                                    }
                                                    if let Some(k) = d.kcal {
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{:.0} ккал",
                                                                k
                                                            ))
                                                            .size(10.5)
                                                            .color(AMBER_TEXT),
                                                        );
                                                    }
                                                },
                                            );
                                        });
                                    },
                                );
                            });
                            ui.add_space(10.0);
                        }
                    });
            }

            ui.add_space(10.0);
            ui.label(
                egui::RichText::new(format!(
                    "{} • {}",
                    menu.source_detail(),
                    menu.school_hours
                ))
                .size(10.5)
                .color(TEXT_TERTIARY),
            );
        } else if self.canteen_loading {
            egui::Frame::NONE
                .fill(SHEET_BG)
                .corner_radius(20.0_f32)
                .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                .inner_margin(20.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            egui::RichText::new("Загружаем меню с s2dov.edusite.ru…")
                                .size(12.5)
                                .color(TEXT_SECONDARY),
                        );
                    });
                });
        }

        if switch_next {
            self.canteen_date_mode = CanteenDateMode::NextSchoolDay;
            self.request_canteen_fetch(ctx, false);
        } else if refresh_clicked {
            self.request_canteen_fetch(ctx, true);
        }
    }

    fn render_android_widget_preview(&self, ui: &mut egui::Ui) {
        let selected_raw = normalize_class_query(&self.class_input);
        let badge_text = if selected_raw.is_empty() {
            "7А".to_string()
        } else {
            selected_raw
        };

        egui::Frame::NONE
            .fill(WIDGET_GLASS)
            .corner_radius(22.0_f32)
            .inner_margin(egui::Margin::symmetric(14, 13))
            .stroke(egui::Stroke::new(1.0_f32, WIDGET_STROKE))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    // Header: monochrome white class pill + date + tiny mint dot
                    ui.horizontal(|ui| {
                        egui::Frame::NONE
                            .fill(CTA_BG)
                            .corner_radius(10.0_f32)
                            .inner_margin(egui::Margin::symmetric(9, 3))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&badge_text)
                                        .size(12.0)
                                        .strong()
                                        .color(CTA_TEXT),
                                );
                            });
                        ui.add_space(6.0);
                        let title = match &self.parsed_page {
                            None => "Расписание".to_string(),
                            Some(p) => {
                                let wd = p.weekday.as_deref().unwrap_or("День");
                                match p.date.as_deref() {
                                    Some(dt) => format!("{} • {}", wd, dt),
                                    None => wd.to_string(),
                                }
                            }
                        };
                        ui.label(
                            egui::RichText::new(title)
                                .size(12.5)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            self.render_live_dot(ui, MINT_TEXT, 3.0);
                        });
                    });

                    ui.add_space(9.0);

                    match &self.parsed_page {
                        None => {
                            ui.label(
                                egui::RichText::new("Загрузите фото изменений расписания")
                                    .size(12.0)
                                    .color(TEXT_TERTIARY),
                            );
                        }
                        Some(page) => {
                            let matched = page.classes.iter().find(|c| c.class_name == badge_text);
                            if let Some(cls) = matched.filter(|c| !c.lessons.is_empty()) {
                                for l in cls.lessons.iter().take(9) {
                                    ui.horizontal(|ui| {
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(18.0, 16.0),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    egui::RichText::new(format!("{}", l.number))
                                                        .size(11.5)
                                                        .monospace()
                                                        .color(TEXT_TERTIARY),
                                                );
                                            },
                                        );
                                        ui.label(
                                            egui::RichText::new(if l.subject.is_empty() {
                                                "—"
                                            } else {
                                                &l.subject
                                            })
                                            .size(12.5)
                                            .color(TEXT_PRIMARY),
                                        );
                                        if !l.room.is_empty() {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        egui::RichText::new(&l.room)
                                                            .size(11.0)
                                                            .strong()
                                                            .color(MINT_TEXT),
                                                    );
                                                },
                                            );
                                        }
                                    });
                                    ui.add_space(2.0);
                                }
                                if cls.lessons.len() > 9 {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "+ ещё {} ур.",
                                            cls.lessons.len() - 9
                                        ))
                                        .size(10.0)
                                        .color(TEXT_SECONDARY),
                                    );
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Класс {} не найден на листе",
                                        badge_text
                                    ))
                                    .size(12.0)
                                    .color(TEXT_TERTIARY),
                                );
                            }
                        }
                    }

                    // Hairline separator + clean Canteen section (no cache/source pill badge!)
                    ui.add_space(7.0);
                    let w = ui.available_width();
                    let (hr, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
                    ui.painter().line_segment(
                        [hr.left_center(), hr.right_center()],
                        egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgba_premultiplied(2, 4, 7, 30),
                        ),
                    );
                    ui.add_space(7.0);

                    let today = canteen::today_local();
                    let widget_menu = self.canteen_today_menu.as_ref().filter(|m| m.date == today);

                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("СТОЛОВКА")
                                .size(9.5)
                                .strong()
                                .color(CTA_BG),
                        );
                        if let Some(menu) = widget_menu {
                            if menu.total_kcal > 0.0 {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{:.0} ккал",
                                                menu.total_kcal
                                            ))
                                            .size(10.0)
                                            .color(TEXT_SECONDARY),
                                        );
                                    },
                                );
                            }
                        }
                    });
                    ui.add_space(4.0);

                    if let Some(menu) = widget_menu {
                        if menu.dishes.is_empty() {
                            ui.label(
                                egui::RichText::new(menu.source_detail())
                                    .size(11.0)
                                    .color(TEXT_TERTIARY),
                            );
                        } else {
                            for d in menu.dishes.iter().take(4) {
                                ui.label(
                                    egui::RichText::new(&d.name)
                                        .size(11.5)
                                        .color(TEXT_SECONDARY),
                                );
                            }
                            if menu.dishes.len() > 4 {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "+ ещё {}",
                                        menu.dishes.len() - 4
                                    ))
                                    .size(10.0)
                                    .color(TEXT_TERTIARY),
                                );
                            }
                        }
                    } else {
                        ui.label(
                            egui::RichText::new("Загрузка меню…")
                                .size(11.0)
                                .color(TEXT_TERTIARY),
                        );
                    }
                });
            });
    }

    fn render_wallpaper_widget_stage(&self, ui: &mut egui::Ui) {
        let stage_w = ui.available_width();
        egui::Frame::NONE
            .fill(egui::Color32::from_rgb(108, 156, 224))
            .corner_radius(28.0_f32)
            .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
            .inner_margin(egui::Margin::symmetric(14, 18))
            .show(ui, |ui| {
                ui.set_width((stage_w - 28.0).max(200.0));
                let glow1_idx = ui.painter().add(egui::Shape::Noop);
                let glow2_idx = ui.painter().add(egui::Shape::Noop);

                // Minimal home-screen clock caption
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new(chrono::Local::now().format("%H:%M").to_string())
                            .size(13.0)
                            .strong()
                            .color(egui::Color32::from_rgba_premultiplied(235, 235, 235, 235)),
                    );
                });
                ui.add_space(10.0);

                self.render_android_widget_preview(ui);

                ui.add_space(14.0);
                // Minimal frosted home-screen app icons
                ui.horizontal(|ui| {
                    let count = 4;
                    let slot_w = ui.available_width() / count as f32;
                    for _ in 0..count {
                        let (ir, _) =
                            ui.allocate_exact_size(egui::vec2(slot_w, 28.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            egui::Rect::from_center_size(ir.center(), egui::vec2(26.0, 26.0)),
                            8.0_f32,
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 95),
                        );
                    }
                });

                let inner = ui.min_rect();
                ui.painter().set(
                    glow1_idx,
                    egui::Shape::circle_filled(
                        egui::pos2(inner.left() + inner.width() * 0.26, inner.top() + 72.0),
                        64.0,
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 72),
                    ),
                );
                ui.painter().set(
                    glow2_idx,
                    egui::Shape::circle_filled(
                        egui::pos2(inner.right() - inner.width() * 0.22, inner.bottom() - 68.0),
                        70.0,
                        egui::Color32::from_rgba_unmultiplied(191, 219, 254, 88),
                    ),
                );
            });
    }

    fn render_bottom_nav(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .fill(egui::Color32::from_rgba_premultiplied(245, 245, 245, 245))
            .corner_radius(24.0_f32)
            .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                let item_w = (ui.available_width() / 3.0).max(60.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (tab, label) in [
                        (PhoneTab::Schedule, "Уроки"),
                        (PhoneTab::Canteen, "Столовка"),
                        (PhoneTab::Widget, "Виджет"),
                    ] {
                        let active = self.active_tab == tab;
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(item_w, 42.0),
                            egui::Sense::click(),
                        );
                        if resp.clicked() {
                            self.active_tab = tab;
                        }
                        if active {
                            ui.painter().rect_filled(
                                rect.shrink2(egui::vec2(3.0, 1.0)),
                                18.0_f32,
                                AMBER_BG,
                            );
                        }
                        let col = if active { CTA_BG } else { TEXT_TERTIARY };
                        let ic_center = egui::pos2(rect.center().x, rect.top() + 14.0);
                        draw_nav_icon(ui.painter(), tab, ic_center, col);
                        ui.painter().text(
                            egui::pos2(rect.center().x, rect.bottom() - 10.0),
                            egui::Align2::CENTER_CENTER,
                            label,
                            egui::FontId::proportional(10.5),
                            col,
                        );
                    }
                });
            });
    }

    fn render_phone_schedule_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Editorial Hero Date Strip
        let eyebrow = self
            .parsed_page
            .as_ref()
            .and_then(|p| p.weekday.as_deref())
            .map(|w| w.to_uppercase())
            .unwrap_or_else(|| "РАСПИСАНИЕ".to_string());
        let big_title = self
            .parsed_page
            .as_ref()
            .and_then(|p| p.date.as_deref())
            .map(|d| d.to_string())
            .unwrap_or_else(|| "Сегодня".to_string());

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new(eyebrow)
                        .size(10.5)
                        .strong()
                        .color(TEXT_TERTIARY),
                );
                ui.label(
                    egui::RichText::new(big_title)
                        .size(25.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(cls) = self.matched_class() {
                    egui::Frame::NONE
                        .fill(TONAL_BG)
                        .corner_radius(14.0_f32)
                        .inner_margin(egui::Margin::symmetric(11, 5))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(format!("{} • {} ур.", cls.class_name, cls.lessons.len()))
                                    .size(12.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                        });
                }
            });
        });

        ui.add_space(12.0);

        if self.is_parsing {
            egui::Frame::NONE
                .fill(SHEET_BG)
                .corner_radius(20.0_f32)
                .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                .inner_margin(24.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new("Разбираем таблицу…")
                                .size(14.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.label(
                            egui::RichText::new("Обычно 2–4 секунды")
                                .size(11.5)
                                .color(TEXT_TERTIARY),
                        );
                    });
                });
        } else if let Some(page) = self.parsed_page.clone() {
            self.render_class_chips_strip(ui, &page, "phone_chips");
            ui.add_space(10.0);

            if let Some(cls) = self.matched_class().cloned() {
                self.render_lessons_sheet(ui, &cls);
            } else {
                egui::Frame::NONE
                    .fill(SHEET_BG)
                    .corner_radius(20.0_f32)
                    .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                    .inner_margin(18.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            egui::RichText::new(format!(
                                "Класс «{}» не найден на листе",
                                normalize_class_query(&self.class_input)
                            ))
                            .size(13.0)
                            .color(TEXT_SECONDARY),
                        );
                    });
            }

            ui.add_space(10.0);

            // Compact single-row photo bar tucked neatly UNDER schedule
            egui::Frame::NONE
                .fill(SHEET_BG)
                .corner_radius(16.0_f32)
                .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(ref tex) = self.preview_texture {
                            let resp = ui.add(
                                egui::Image::new(egui::load::SizedTexture::new(
                                    tex.id(),
                                    egui::vec2(34.0, 34.0),
                                ))
                                .corner_radius(8.0_f32)
                                .sense(egui::Sense::click()),
                            );
                            if resp.clicked() {
                                self.show_image_modal = true;
                            }
                        }
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            let fname = self
                                .selected_image
                                .as_ref()
                                .and_then(|p| p.file_name())
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| "Фото".to_string());
                            ui.label(
                                egui::RichText::new(fname)
                                    .size(12.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            let timing = self
                                .last_elapsed_ms
                                .map(|ms| format!("{:.2} с • классов: {}", ms as f64 / 1000.0, page.classes.len()))
                                .unwrap_or_else(|| "Готово".to_string());
                            ui.label(egui::RichText::new(timing).size(10.5).color(TEXT_TERTIARY));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(self.tonal_btn("Новое", !self.is_parsing, 0.0, 28.0)).clicked() {
                                self.pick_photo_dialog(ctx);
                            }
                            if self.full_texture.is_some()
                                && ui
                                    .add(self.tonal_btn("Фото", true, 0.0, 28.0))
                                    .clicked()
                            {
                                self.show_image_modal = true;
                            }
                        });
                    });
                });
        } else {
            // Calm Hero Empty State
            egui::Frame::NONE
                .fill(SHEET_BG)
                .corner_radius(22.0_f32)
                .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                .inner_margin(egui::Margin::symmetric(20, 28))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        let (icon_r, _) =
                            ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::hover());
                        ui.painter().circle_filled(icon_r.center(), 24.0, TONAL_BG);
                        draw_nav_icon(ui.painter(), PhoneTab::Schedule, icon_r.center(), TEXT_PRIMARY);

                        ui.add_space(12.0);
                        ui.label(
                            egui::RichText::new("Нет изменений на листе")
                                .size(16.5)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(
                                "Выбери или вставь фото таблицы (Ctrl+V)\nили просто перетащи файл в окно",
                            )
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                        );
                        ui.add_space(18.0);
                        let gap = 8.0_f32;
                        let half_w = ((ui.available_width() - gap) * 0.5).max(90.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            if ui
                                .add_enabled(
                                    !self.is_parsing,
                                    self.primary_btn("Выбрать фото", !self.is_parsing, half_w, 40.0),
                                )
                                .clicked()
                            {
                                self.pick_photo_dialog(ctx);
                            }
                            if ui
                                .add_enabled(
                                    !self.is_parsing,
                                    self.tonal_btn("Вставить", !self.is_parsing, half_w, 40.0),
                                )
                                .clicked()
                            {
                                self.paste_image_from_clipboard(ctx);
                            }
                        });
                    });
                });
        }

        if let Some(ref toast) = self.status_toast {
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(toast).size(11.5).color(AMBER_TEXT));
            });
        }

        // Teaser strip jumping straight to Canteen tab (strictly today's menu)
        ui.add_space(10.0);
        let today = canteen::today_local();
        let teaser_menu = self.canteen_today_menu.as_ref().filter(|m| m.date == today);
        let teaser_resp = egui::Frame::NONE
            .fill(SHEET_BG)
            .corner_radius(16.0_f32)
            .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
            .inner_margin(egui::Margin::symmetric(14, 11))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    self.render_live_dot(ui, AMBER_TEXT, 3.5);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("Сегодня в столовке")
                                .size(13.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        let desc = if let Some(m) = teaser_menu {
                            if m.dishes.is_empty() {
                                m.source_badge()
                            } else {
                                format!(
                                    "{} • {:.0} ккал • {:.0} ₽",
                                    m.dishes[0].name, m.total_kcal, m.total_price_rub
                                )
                            }
                        } else {
                            "Загружаем меню…".to_string()
                        };
                        ui.label(egui::RichText::new(desc).size(11.0).color(TEXT_SECONDARY));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new("›").size(18.0).color(TEXT_TERTIARY));
                    });
                });
            })
            .response
            .interact(egui::Sense::click());
        if teaser_resp.clicked() {
            self.active_tab = PhoneTab::Canteen;
        }
    }

    fn render_phone_widget_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(
            egui::RichText::new("РАБОЧИЙ СТОЛ")
                .size(10.5)
                .strong()
                .color(TEXT_TERTIARY),
        );
        ui.label(
            egui::RichText::new("Виджет 1:1")
                .size(23.0)
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(10.0);

        self.render_wallpaper_widget_stage(ui);
        ui.add_space(14.0);

        // Clean grouped Settings sheet
        ui.label(
            egui::RichText::new("НАСТРОЙКИ")
                .size(10.5)
                .strong()
                .color(TEXT_TERTIARY),
        );
        ui.add_space(6.0);

        let busy = self.is_parsing;
        let can_reparse = self.engine.is_some() && !busy && self.selected_image.is_some();
        let mut enter_pressed = false;
        let mut reparse_clicked = false;
        let mut weak_toggle = self.weak_mobile;
        let mut weak_changed = false;

        egui::Frame::NONE
            .fill(SHEET_BG)
            .corner_radius(20.0_f32)
            .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
            .inner_margin(egui::Margin::symmetric(16, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                // Row 1: Class + Re-parse
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Класс").size(13.5).color(TEXT_PRIMARY));
                    ui.add_space(8.0);
                    enter_pressed = self.render_class_input(ui, busy, 68.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn = self.tonal_btn(
                            if busy { "Обработка…" } else { "Пересчитать" },
                            can_reparse,
                            0.0,
                            32.0,
                        );
                        if ui.add_enabled(can_reparse, btn).clicked() {
                            reparse_clicked = true;
                        }
                    });
                });
                ui.add_space(10.0);
                self.render_hairline(ui, 0.0);

                // Row 2: Weak-mobile switch
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("Экономия ОЗУ")
                                .size(13.5)
                                .color(TEXT_PRIMARY),
                        );
                        ui.label(
                            egui::RichText::new("Меньше памяти на слабом телефоне")
                                .size(11.0)
                                .color(TEXT_TERTIARY),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        weak_changed = ui
                            .add_enabled(!busy, egui::Checkbox::new(&mut weak_toggle, ""))
                            .changed();
                    });
                });
                ui.add_space(10.0);
                self.render_hairline(ui, 0.0);

                // Row 3: Photo source actions
                ui.add_space(10.0);
                let gap = 8.0_f32;
                let half_w = ((ui.available_width() - gap) * 0.5).max(80.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    if ui
                        .add_enabled(!busy, self.primary_btn("Выбрать фото", !busy, half_w, 36.0))
                        .clicked()
                    {
                        self.pick_photo_dialog(ctx);
                    }
                    if ui
                        .add_enabled(!busy, self.tonal_btn("Вставить", !busy, half_w, 36.0))
                        .clicked()
                    {
                        self.paste_image_from_clipboard(ctx);
                    }
                });
                ui.add_space(10.0);
            });

        if weak_changed {
            self.reload_engine(ctx, weak_toggle);
        }
        if enter_pressed {
            self.class_input = normalize_class_query(&self.class_input);
            if self.parsed_page.is_none() && can_reparse {
                self.start_parse(ctx, false);
            }
        }
        if reparse_clicked && can_reparse {
            self.start_parse(ctx, true);
        }
    }

    fn render_phone_mirror(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let phone_w = ui.available_width().clamp(300.0, 396.0);
        let pad_x = ((ui.available_width() - phone_w) * 0.5).max(0.0);

        ui.horizontal_top(|ui| {
            if pad_x > 0.0 {
                ui.add_space(pad_x);
            }
            ui.vertical(|ui| {
                ui.set_width(phone_w);

                // Ultra-clean top bar
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("АнтиМыло")
                            .size(18.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.add_space(6.0);
                    let dot_color = if self.engine.is_some() {
                        MINT_TEXT
                    } else if self.engine_error.is_some() {
                        RED_TEXT
                    } else {
                        AMBER_TEXT
                    };
                    self.render_live_dot(ui, dot_color, 3.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let status = if self.is_parsing {
                            "OCR…".to_string()
                        } else if let Some(ms) = self.last_elapsed_ms {
                            format!("{:.1} с", ms as f64 / 1000.0)
                        } else {
                            self.engine_status.clone()
                        };
                        ui.label(egui::RichText::new(status).size(11.0).color(TEXT_TERTIARY));
                    });
                });

                ui.add_space(10.0);

                let nav_reserve = 70.0;
                let scroll_h = (ui.available_height() - nav_reserve).max(200.0);

                ui.allocate_ui(egui::vec2(phone_w, scroll_h), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("phone_main_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(phone_w);
                                match self.active_tab {
                                    PhoneTab::Schedule => self.render_phone_schedule_tab(ui, ctx),
                                    PhoneTab::Canteen => self.render_canteen_content(ui, ctx),
                                    PhoneTab::Widget => self.render_phone_widget_tab(ui, ctx),
                                }
                                ui.add_space(14.0);
                            });
                        });
                });

                ui.add_space(8.0);
                self.render_bottom_nav(ui);
            });
        });
    }

    fn render_desktop_wide(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let busy = self.is_parsing;

        // Clean flat command strip
        egui::Frame::NONE
            .fill(SHEET_BG)
            .corner_radius(16.0_f32)
            .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!busy, self.primary_btn("Выбрать фото", !busy, 0.0, 34.0))
                        .clicked()
                    {
                        self.pick_photo_dialog(ctx);
                    }
                    if ui
                        .add_enabled(!busy, self.tonal_btn("Вставить (Ctrl+V)", !busy, 0.0, 34.0))
                        .clicked()
                    {
                        self.paste_image_from_clipboard(ctx);
                    }
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Класс").size(12.5).color(TEXT_SECONDARY));
                    let enter_pressed = self.render_class_input(ui, busy, 66.0);
                    let can_reparse =
                        self.engine.is_some() && !busy && self.selected_image.is_some();
                    let reparse = ui
                        .add_enabled(
                            can_reparse,
                            self.tonal_btn(
                                if busy { "OCR…" } else { "Пересчитать" },
                                can_reparse,
                                0.0,
                                34.0,
                            ),
                        )
                        .clicked();
                    if enter_pressed {
                        self.class_input = normalize_class_query(&self.class_input);
                        if self.parsed_page.is_none() && can_reparse {
                            self.start_parse(ctx, false);
                        }
                    }
                    if reparse && can_reparse {
                        self.start_parse(ctx, true);
                    }
                    if busy {
                        ui.spinner();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let fname = self
                            .selected_image
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "Перетащите фото изменений или Ctrl+V".to_string());
                        ui.label(egui::RichText::new(fname).size(11.5).color(TEXT_TERTIARY));
                    });
                });
            });

        ui.add_space(12.0);

        ui.columns(2, |cols| {
            // Left: Schedule + Canteen
            cols[0].vertical(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt("desk_left_scroll")
                    .show(ui, |ui| {
                        if let Some(page) = self.parsed_page.clone() {
                            let wd = page.weekday.as_deref().unwrap_or("РАСПИСАНИЕ");
                            let dt = page.date.as_deref().unwrap_or("—");
                            ui.label(
                                egui::RichText::new(wd.to_uppercase())
                                    .size(10.5)
                                    .strong()
                                    .color(TEXT_TERTIARY),
                            );
                            ui.label(
                                egui::RichText::new(dt)
                                    .size(24.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.add_space(10.0);
                            self.render_class_chips_strip(ui, &page, "desk_chips");
                            ui.add_space(10.0);

                            if let Some(cls) = self.matched_class().cloned() {
                                self.render_lessons_sheet(ui, &cls);
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(self.tonal_btn("Копировать текст", true, 0.0, 30.0))
                                        .clicked()
                                    {
                                        let mut txt =
                                            format!("{} ({}) — {} класс\n", wd, dt, cls.class_name);
                                        for l in &cls.lessons {
                                            if l.room.is_empty() {
                                                txt.push_str(&format!("{}. {}\n", l.number, l.subject));
                                            } else {
                                                txt.push_str(&format!(
                                                    "{}. {} [{}]\n",
                                                    l.number, l.subject, l.room
                                                ));
                                            }
                                        }
                                        if let Some(ref m) = self.canteen_today_menu {
                                            txt.push_str(&format!(
                                                "\nСтоловка ({} • {}):\n",
                                                m.formatted_date(),
                                                m.source_badge()
                                            ));
                                            for d in &m.dishes {
                                                txt.push_str(&format!("• {}\n", d.name));
                                            }
                                        }
                                        ctx.copy_text(txt);
                                        self.status_toast = Some("Скопировано".to_string());
                                    }
                                    if ui
                                        .add(self.tonal_btn("JSON", true, 0.0, 30.0))
                                        .clicked()
                                    {
                                        let payload = serde_json::json!({
                                            "weekday": page.weekday,
                                            "date": page.date,
                                            "class": cls.class_name,
                                            "lessons": cls.lessons,
                                            "canteen": self.canteen_today_menu,
                                        });
                                        if let Ok(s) = serde_json::to_string_pretty(&payload) {
                                            ctx.copy_text(s);
                                            self.status_toast = Some("JSON скопирован".to_string());
                                        }
                                    }
                                    if let Some(ref toast) = self.status_toast {
                                        ui.label(
                                            egui::RichText::new(toast)
                                                .size(11.5)
                                                .color(MINT_TEXT),
                                        );
                                    }
                                });
                            } else {
                                egui::Frame::NONE
                                    .fill(SHEET_BG)
                                    .corner_radius(20.0_f32)
                                    .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                                    .inner_margin(18.0)
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Класс «{}» не найден на листе",
                                                normalize_class_query(&self.class_input)
                                            ))
                                            .size(13.0)
                                            .color(TEXT_SECONDARY),
                                        );
                                    });
                            }
                        } else {
                            egui::Frame::NONE
                                .fill(SHEET_BG)
                                .corner_radius(20.0_f32)
                                .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                                .inner_margin(24.0)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        egui::RichText::new("Фото изменений расписания")
                                            .size(15.0)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        egui::RichText::new("Выберите файл, вставьте (Ctrl+V) или перетащите картинку.")
                                            .size(12.5)
                                            .color(TEXT_SECONDARY),
                                    );
                                });
                        }

                        ui.add_space(18.0);
                        self.render_canteen_content(ui, ctx);
                        ui.add_space(12.0);
                    });
            });

            // Right: Widget Stage + Sheet Preview
            cols[1].vertical(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt("desk_right_scroll")
                    .show(ui, |ui| {
                        self.render_wallpaper_widget_stage(ui);
                        ui.add_space(12.0);

                        egui::Frame::NONE
                            .fill(SHEET_BG)
                            .corner_radius(20.0_f32)
                            .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER))
                            .inner_margin(14.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("ЛИСТ РАСПИСАНИЯ")
                                            .size(10.5)
                                            .strong()
                                            .color(TEXT_TERTIARY),
                                    );
                                    if self.full_texture.is_some() {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(self.tonal_btn("На весь экран", true, 0.0, 26.0))
                                                    .clicked()
                                                {
                                                    self.show_image_modal = true;
                                                }
                                            },
                                        );
                                    }
                                });
                                ui.add_space(8.0);
                                if let Some(ref tex) = self.full_texture {
                                    let avail_w = ui.available_width();
                                    let ts = tex.size_vec2();
                                    let scale = (avail_w / ts.x).min(260.0 / ts.y).min(1.0);
                                    let resp = ui.add(
                                        egui::Image::new(egui::load::SizedTexture::new(
                                            tex.id(),
                                            ts * scale,
                                        ))
                                        .corner_radius(10.0_f32)
                                        .sense(egui::Sense::click()),
                                    );
                                    if resp.clicked() {
                                        self.show_image_modal = true;
                                    }
                                } else {
                                    ui.label(
                                        egui::RichText::new("Здесь появится превью загруженного фото.")
                                            .size(12.0)
                                            .color(TEXT_TERTIARY),
                                    );
                                }
                            });
                    });
            });
        });
    }

    fn render_image_modal(&mut self, ctx: &egui::Context) {
        if !self.show_image_modal {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show_image_modal = false;
            return;
        }
        let Some((tex_id, ts)) = self.full_texture.as_ref().map(|t| (t.id(), t.size_vec2())) else {
            self.show_image_modal = false;
            return;
        };
        let screen_rect = ctx.screen_rect();
        egui::Area::new(egui::Id::new("image_viewer_modal"))
            .fixed_pos(screen_rect.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.painter().rect_filled(
                    screen_rect,
                    0.0_f32,
                    egui::Color32::from_rgba_premultiplied(5, 5, 7, 245),
                );
                egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| {
                    ui.set_min_size(screen_rect.size() - egui::vec2(32.0, 32.0));
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            let title = self
                                .selected_image
                                .as_ref()
                                .and_then(|p| p.file_name())
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| "Просмотр фото".to_string());
                            ui.label(
                                egui::RichText::new(title)
                                    .size(15.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(245, 247, 250)),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add(self.primary_btn("Закрыть", true, 0.0, 32.0)).clicked() {
                                    self.show_image_modal = false;
                                }
                            });
                        });
                        ui.add_space(12.0);
                        let avail = ui.available_size();
                        let scale = (avail.x / ts.x).min(avail.y / ts.y).min(2.0);
                        ui.centered_and_justified(|ui| {
                            if ui
                                .add(
                                    egui::Image::new(egui::load::SizedTexture::new(
                                        tex_id,
                                        ts * scale,
                                    ))
                                    .sense(egui::Sense::click()),
                                )
                                .clicked()
                            {
                                self.show_image_modal = false;
                            }
                        });
                    });
                });
            });
    }
}

impl eframe::App for ScheduleApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                WorkerMsg::EngineReady {
                    request_id,
                    weak_mobile,
                    result,
                } => {
                    if request_id != self.engine_req_id {
                        continue;
                    }
                    match result {
                        Ok(eng) => {
                            self.engine = Some(eng);
                            self.engine_status = if weak_mobile {
                                "Эконом ОЗУ".to_string()
                            } else {
                                "Полный режим".to_string()
                            };
                            self.engine_error = None;
                            if self.selected_image.is_some()
                                && self.parsed_page.is_none()
                                && !self.is_parsing
                            {
                                self.start_parse(ctx, false);
                            }
                        }
                        Err(err) => {
                            self.engine_status = "Ошибка OCR".to_string();
                            self.engine_error = Some(err);
                        }
                    }
                }
                WorkerMsg::Parsed {
                    image_path,
                    elapsed_ms,
                    result,
                } => {
                    self.is_parsing = false;
                    if self.selected_image.as_ref() != Some(&image_path) {
                        continue;
                    }
                    match result {
                        Ok(page) => {
                            self.parsed_for_path = Some(image_path);
                            self.parsed_page = Some(page);
                            self.last_elapsed_ms = Some(elapsed_ms);
                            self.parse_error = None;
                        }
                        Err(err) => {
                            self.parse_error = Some(err);
                        }
                    }
                }
                WorkerMsg::CanteenReady { request_id, result } => {
                    if request_id == self.canteen_req_id {
                        self.canteen_loading = false;
                        if result.date == canteen::today_local() {
                            self.canteen_today_menu = Some(result.clone());
                        }
                        self.canteen_menu = Some(result);
                    }
                }
                WorkerMsg::PreviewReady { path, thumb, full } => {
                    if self.selected_image.as_ref() == Some(&path) {
                        self.preview_texture = thumb.map(|img| {
                            ctx.load_texture("schedule_preview", img, egui::TextureOptions::LINEAR)
                        });
                        self.full_texture = full.map(|img| {
                            ctx.load_texture(
                                "schedule_full_preview",
                                img,
                                egui::TextureOptions::LINEAR,
                            )
                        });
                    }
                }
            }
        }

        // Daily automatic canteen refresh
        if canteen::today_local() != self.last_canteen_day && !self.canteen_loading {
            self.canteen_today_menu = None;
            self.canteen_date_mode = CanteenDateMode::Today;
            self.request_canteen_fetch(ctx, false);
        }

        if !ctx.wants_keyboard_input()
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V))
        {
            self.paste_image_from_clipboard(ctx);
        }

        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if let Some(first) = dropped.into_iter().next() {
            self.select_and_parse(ctx, first);
        }

        self.ensure_preview(ctx);

        // Minimal mode switcher bar (debug PC vs Phone 1:1)
        egui::TopBottomPanel::top("mode_bar")
            .frame(
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(12, 7))
                    .fill(BG_OLED)
                    .stroke(egui::Stroke::new(1.0_f32, SHEET_BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    egui::Frame::NONE
                        .fill(TONAL_BG)
                        .corner_radius(10.0_f32)
                        .inner_margin(egui::Margin::same(2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                let phone_active = self.layout_mode == UiLayoutMode::PhoneMirror;
                                for (is_phone, label, title, size) in [
                                    (true, "Телефон 1:1", "АнтиМыло — Телефон 1:1", egui::vec2(420.0, 780.0)),
                                    (false, "ПК-режим", "АнтиМыло — ПК-режим", egui::vec2(1040.0, 720.0)),
                                ] {
                                    let active = phone_active == is_phone;
                                    let btn = egui::Button::new(
                                        egui::RichText::new(label)
                                            .size(11.0)
                                            .strong()
                                            .color(if active { CTA_TEXT } else { TEXT_SECONDARY }),
                                    )
                                    .fill(if active { CTA_BG } else { egui::Color32::TRANSPARENT })
                                    .stroke(egui::Stroke::NONE)
                                    .corner_radius(8.0_f32)
                                    .min_size(egui::vec2(0.0, 24.0));
                                    if ui.add(btn).clicked() && !active {
                                        self.layout_mode = if is_phone {
                                            UiLayoutMode::PhoneMirror
                                        } else {
                                            UiLayoutMode::DesktopWide
                                        };
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                                            title.to_string(),
                                        ));
                                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                                    }
                                }
                            });
                        });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new("s2dov.edusite.ru")
                                .size(10.5)
                                .color(TEXT_TERTIARY),
                        );
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.inner_margin(12.0).fill(BG_OLED))
            .show(ctx, |ui| {
                if let Some(ref err) = self.engine_error {
                    ui.colored_label(RED_TEXT, err);
                    ui.add_space(6.0);
                }
                if let Some(ref err) = self.parse_error {
                    ui.colored_label(RED_TEXT, err);
                    ui.add_space(6.0);
                }

                match self.layout_mode {
                    UiLayoutMode::PhoneMirror => self.render_phone_mirror(ui, ctx),
                    UiLayoutMode::DesktopWide => self.render_desktop_wide(ui, ctx),
                }
            });

        self.render_image_modal(ctx);
    }
}

fn draw_nav_icon(painter: &egui::Painter, tab: PhoneTab, c: egui::Pos2, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.6_f32, color);
    match tab {
        PhoneTab::Schedule => {
            // 3 minimalist horizontal bars (schedule lines)
            painter.line_segment([egui::pos2(c.x - 7.0, c.y - 4.5), egui::pos2(c.x + 7.0, c.y - 4.5)], stroke);
            painter.line_segment([egui::pos2(c.x - 7.0, c.y), egui::pos2(c.x + 4.0, c.y)], stroke);
            painter.line_segment([egui::pos2(c.x - 7.0, c.y + 4.5), egui::pos2(c.x + 7.0, c.y + 4.5)], stroke);
        }
        PhoneTab::Canteen => {
            // Minimalist cloche/bowl dome + plate line
            painter.line_segment([egui::pos2(c.x - 8.0, c.y + 4.0), egui::pos2(c.x + 8.0, c.y + 4.0)], stroke);
            let mut pts = Vec::new();
            for i in 0..=12 {
                let t = std::f32::consts::PI * (i as f32 / 12.0);
                pts.push(egui::pos2(c.x - 6.0 * t.cos(), c.y + 3.5 - 6.0 * t.sin()));
            }
            painter.add(egui::Shape::line(pts, stroke));
            painter.circle_filled(egui::pos2(c.x, c.y - 4.5), 1.4, color);
        }
        PhoneTab::Widget => {
            // Minimalist 2x2 rounded grid
            for dx in [-4.0_f32, 4.0] {
                for dy in [-4.0_f32, 4.0] {
                    painter.rect_stroke(
                        egui::Rect::from_center_size(
                            egui::pos2(c.x + dx, c.y + dy),
                            egui::vec2(5.5, 5.5),
                        ),
                        1.5_f32,
                        stroke,
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }
    }
}

pub fn resolve_models_dir() -> PathBuf {
    let mut candidates = vec![PathBuf::from("models")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("models"));
            if let Some(p1) = dir.parent() {
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("models"));
                }
            }
        }
    }
    candidates
        .into_iter()
        .find(|p| p.join("rec").join("inference.onnx").exists())
        .unwrap_or_else(|| PathBuf::from("models"))
}

fn install_cyrillic_fonts(ctx: &egui::Context) {
    let font_candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\tahoma.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ];
    for path in font_candidates {
        if Path::new(path).exists() {
            if let Ok(bytes) = std::fs::read(path) {
                let mut fonts = egui::FontDefinitions::default();
                fonts.font_data.insert(
                    "cyrillic_ui".to_owned(),
                    Arc::new(egui::FontData::from_owned(bytes)),
                );
                fonts
                    .families
                    .entry(egui::FontFamily::Proportional)
                    .or_default()
                    .insert(0, "cyrillic_ui".to_owned());
                fonts
                    .families
                    .entry(egui::FontFamily::Monospace)
                    .or_default()
                    .push("cyrillic_ui".to_owned());
                ctx.set_fonts(fonts);
                break;
            }
        }
    }
}

fn configure_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.panel_fill = BG_OLED;
    style.visuals.window_fill = SHEET_BG;
    style.visuals.extreme_bg_color = INPUT_BG;
    style.visuals.override_text_color = Some(TEXT_PRIMARY);
    style.visuals.widgets.noninteractive.bg_fill = INPUT_BG;
    style.visuals.widgets.noninteractive.weak_bg_fill = INPUT_BG;
    style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, TONAL_BORDER);
    style.visuals.selection.bg_fill = egui::Color32::from_rgb(191, 219, 254);
    style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, CTA_BG);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(10);
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(10);
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(10);
    ctx.set_style(style);
}

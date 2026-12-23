use autoparserasp::parser::{
    normalize_class_query, ClassSchedule, ParsedPage, ScheduleParserEngine,
};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Instant;

enum WorkerMsg {
    EngineReady {
        weak_mobile: bool,
        result: Result<Arc<ScheduleParserEngine>, String>,
    },
    Parsed {
        image_path: PathBuf,
        elapsed_ms: u128,
        result: Result<ParsedPage, String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UiLayoutMode {
    PhoneMirror,
    DesktopWide,
}

pub struct ScheduleApp {
    models_dir: PathBuf,
    engine: Option<Arc<ScheduleParserEngine>>,
    weak_mobile: bool,
    engine_status: String,
    engine_error: Option<String>,

    layout_mode: UiLayoutMode,
    show_widget_panel: bool,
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

    tx: mpsc::Sender<WorkerMsg>,
    rx: mpsc::Receiver<WorkerMsg>,
}

const BG_DARK: egui::Color32 = egui::Color32::from_rgb(13, 17, 23);
const SURFACE: egui::Color32 = egui::Color32::from_rgb(22, 27, 34);
const SURFACE_ALT: egui::Color32 = egui::Color32::from_rgb(27, 33, 43);
const INPUT_BG: egui::Color32 = egui::Color32::from_rgb(17, 22, 30);
const INPUT_BORDER: egui::Color32 = egui::Color32::from_rgb(48, 57, 73);
const BORDER_SUBTLE: egui::Color32 = egui::Color32::from_rgb(38, 45, 56);
const ACCENT_BLUE: egui::Color32 = egui::Color32::from_rgb(59, 130, 246);
const ACCENT_BLUE_DIM: egui::Color32 = egui::Color32::from_rgb(30, 58, 95);
const CHIP_ACTIVE: egui::Color32 = egui::Color32::from_rgb(37, 99, 235);
const CHIP_INACTIVE: egui::Color32 = egui::Color32::from_rgb(27, 34, 44);
const BADGE_NUM_BG: egui::Color32 = egui::Color32::from_rgb(30, 41, 59);
const TEXT_PRIMARY: egui::Color32 = egui::Color32::from_rgb(243, 244, 246);
const TEXT_BLUE: egui::Color32 = egui::Color32::from_rgb(96, 165, 250);
const TEXT_BLUE_LIGHT: egui::Color32 = egui::Color32::from_rgb(147, 197, 253);
const TEXT_MUTED: egui::Color32 = egui::Color32::from_rgb(139, 148, 158);
const EMERALD_BG: egui::Color32 = egui::Color32::from_rgb(18, 43, 35);
const EMERALD_BORDER: egui::Color32 = egui::Color32::from_rgb(30, 77, 61);
const EMERALD_TEXT: egui::Color32 = egui::Color32::from_rgb(52, 211, 153);
const WIDGET_BG: egui::Color32 = egui::Color32::from_rgba_premultiplied(15, 20, 28, 245);
const WIDGET_BORDER: egui::Color32 = egui::Color32::from_rgb(44, 55, 72);

impl ScheduleApp {
    pub fn new(cc: &eframe::CreationContext<'_>, models_dir: PathBuf) -> Self {
        install_cyrillic_fonts(&cc.egui_ctx);
        configure_style(&cc.egui_ctx);

        let (tx, rx) = mpsc::channel();

        let mut app = Self {
            models_dir,
            engine: None,
            weak_mobile: true,
            engine_status: "Загрузка...".to_string(),
            engine_error: None,
            layout_mode: UiLayoutMode::PhoneMirror,
            show_widget_panel: true,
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
            tx,
            rx,
        };
        app.reload_engine(&cc.egui_ctx, true);
        app
    }

    fn reload_engine(&mut self, ctx: &egui::Context, weak_mobile: bool) {
        self.weak_mobile = weak_mobile;
        self.engine = None;
        self.engine_status = "Загрузка моделей...".to_string();
        let tx_init = self.tx.clone();
        let models_clone = self.models_dir.clone();
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let res = ScheduleParserEngine::load(&models_clone, weak_mobile)
                .map(Arc::new)
                .map_err(|e| format!("{:#}", e));
            let _ = tx_init.send(WorkerMsg::EngineReady {
                weak_mobile,
                result: res,
            });
            ctx_clone.request_repaint();
        });
    }

    fn start_parse(&mut self, ctx: &egui::Context, force: bool) {
        if self.is_parsing {
            return;
        }
        let Some(img_path) = self.selected_image.clone() else {
            self.parse_error = Some("Сначала выберите или вставьте изображение расписания.".to_string());
            return;
        };
        if !force && self.parsed_for_path.as_ref() == Some(&img_path) && self.parsed_page.is_some() {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            self.parse_error = Some("OCR-движок ещё загружается, подождите.".to_string());
            return;
        };

        self.is_parsing = true;
        self.parse_error = None;
        self.status_toast = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();

        thread::spawn(move || {
            let t0 = Instant::now();
            let res = engine
                .parse_image_path(&img_path)
                .map_err(|e| format!("{:#}", e));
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
        self.selected_image = Some(path);
        self.parsed_page = None;
        self.parsed_for_path = None;
        self.last_elapsed_ms = None;
        self.parse_error = None;
        self.status_toast = None;
        self.preview_path = None;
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
            if let Some(rgba) =
                image::RgbaImage::from_raw(w, h, img_data.bytes.into_owned())
            {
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
                    let ext_l = ext.to_lowercase();
                    if matches!(ext_l.as_str(), "jpg" | "jpeg" | "png" | "webp" | "bmp") {
                        self.select_and_parse(ctx, cand);
                        return;
                    }
                }
            }
        }

        self.status_toast = Some("В буфере обмена нет картинки (Ctrl+V).".to_string());
    }

    fn ensure_preview(&mut self, ctx: &egui::Context) {
        if self.selected_image == self.preview_path {
            return;
        }
        self.preview_path = self.selected_image.clone();
        self.preview_texture = None;
        self.full_texture = None;

        if let Some(ref path) = self.selected_image {
            if let Ok(img) = image::open(path) {
                let thumb = img.thumbnail(320, 320).to_rgba8();
                let t_size = [thumb.width() as usize, thumb.height() as usize];
                let t_color = egui::ColorImage::from_rgba_unmultiplied(t_size, thumb.as_raw());
                self.preview_texture = Some(ctx.load_texture(
                    "schedule_preview",
                    t_color,
                    egui::TextureOptions::LINEAR,
                ));

                let full = img.thumbnail(1600, 1600).to_rgba8();
                let f_size = [full.width() as usize, full.height() as usize];
                let f_color = egui::ColorImage::from_rgba_unmultiplied(f_size, full.as_raw());
                self.full_texture = Some(ctx.load_texture(
                    "schedule_full_preview",
                    f_color,
                    egui::TextureOptions::LINEAR,
                ));
            }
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

    fn render_dark_class_input(&mut self, ui: &mut egui::Ui, busy: bool, width: f32) -> bool {
        let mut enter_pressed = false;
        egui::Frame::NONE
            .fill(INPUT_BG)
            .corner_radius(10.0_f32)
            .stroke(egui::Stroke::new(1.0_f32, INPUT_BORDER))
            .inner_margin(egui::Margin::symmetric(8, 7))
            .show(ui, |ui| {
                ui.set_width((width - 16.0).max(40.0));
                let te = egui::TextEdit::singleline(&mut self.class_input)
                    .frame(false)
                    .desired_width((width - 16.0).max(40.0))
                    .horizontal_align(egui::Align::Center)
                    .text_color(if busy { TEXT_MUTED } else { TEXT_PRIMARY })
                    .hint_text("7А")
                    .interactive(!busy);
                let resp = ui.add(te);
                enter_pressed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        enter_pressed
    }

    fn render_image_modal(&mut self, ctx: &egui::Context) {
        if !self.show_image_modal {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show_image_modal = false;
            return;
        }

        let Some(ref tex) = self.full_texture else {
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
                    egui::Color32::from_rgba_premultiplied(9, 12, 17, 240),
                );

                egui::Frame::NONE
                    .inner_margin(14.0)
                    .show(ui, |ui| {
                        ui.set_min_size(screen_rect.size() - egui::vec2(28.0, 28.0));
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
                                        .color(TEXT_PRIMARY),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    egui::RichText::new("Закрыть")
                                                        .size(12.5)
                                                        .strong()
                                                        .color(TEXT_PRIMARY),
                                                )
                                                .fill(SURFACE_ALT)
                                                .stroke(egui::Stroke::new(1.0_f32, INPUT_BORDER))
                                                .corner_radius(10.0_f32),
                                            )
                                            .clicked()
                                        {
                                            self.show_image_modal = false;
                                        }
                                    },
                                );
                            });

                            ui.add_space(10.0);

                            let avail = ui.available_size();
                            let tex_size = tex.size_vec2();
                            let scale = (avail.x / tex_size.x).min(avail.y / tex_size.y).min(2.0);
                            let draw_size = tex_size * scale;
                            ui.centered_and_justified(|ui| {
                                let resp = ui.add(
                                    egui::Image::new(egui::load::SizedTexture::new(
                                        tex.id(),
                                        draw_size,
                                    ))
                                    .sense(egui::Sense::click()),
                                );
                                if resp.clicked() {
                                    self.show_image_modal = false;
                                }
                            });
                        });
                    });
            });
    }

    fn render_android_widget_preview(&self, ui: &mut egui::Ui) {
        let selected_raw = normalize_class_query(&self.class_input);
        let badge_text = if selected_raw.is_empty() {
            "7А".to_string()
        } else {
            selected_raw
        };

        egui::Frame::NONE
            .fill(WIDGET_BG)
            .corner_radius(18.0_f32)
            .inner_margin(egui::Margin::symmetric(12, 10))
            .stroke(egui::Stroke::new(1.0_f32, WIDGET_BORDER))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        egui::Frame::NONE
                            .fill(CHIP_ACTIVE)
                            .corner_radius(9.0_f32)
                            .inner_margin(egui::Margin::symmetric(9, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&badge_text)
                                        .size(12.5)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                );
                            });
                        ui.add_space(6.0);
                        let title = match &self.parsed_page {
                            None => "Нет данных".to_string(),
                            Some(p) => {
                                let wd = p.weekday.as_deref().unwrap_or("День не определён");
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
                    });

                    ui.add_space(8.0);

                    match &self.parsed_page {
                        None => {
                            ui.label(
                                egui::RichText::new("Выберите или вставьте фото расписания")
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                        Some(page) => {
                            let matched = page.classes.iter().find(|c| c.class_name == badge_text);
                            if let Some(cls) = matched.filter(|c| !c.lessons.is_empty()) {
                                for l in cls.lessons.iter().take(9) {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!("{}.", l.number))
                                                .size(12.0)
                                                .strong()
                                                .color(TEXT_BLUE),
                                        );
                                        ui.label(
                                            egui::RichText::new(if l.subject.is_empty() {
                                                "—"
                                            } else {
                                                &l.subject
                                            })
                                            .size(12.0)
                                            .color(TEXT_PRIMARY),
                                        );
                                        if !l.room.is_empty() {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    egui::Frame::NONE
                                                        .fill(EMERALD_BG)
                                                        .corner_radius(6.0_f32)
                                                        .stroke(egui::Stroke::new(
                                                            1.0_f32,
                                                            EMERALD_BORDER,
                                                        ))
                                                        .inner_margin(egui::Margin::symmetric(6, 1))
                                                        .show(ui, |ui| {
                                                            ui.label(
                                                                egui::RichText::new(&l.room)
                                                                    .size(11.0)
                                                                    .strong()
                                                                    .color(EMERALD_TEXT),
                                                            );
                                                        });
                                                },
                                            );
                                        }
                                    });
                                    ui.add_space(2.0);
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Класс {} не найден на листе",
                                        badge_text
                                    ))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                                );
                            }
                        }
                    }
                });
            });
    }

    fn render_phone_mirror(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let phone_w = ui.available_width().clamp(300.0, 410.0);
        let pad_x = ((ui.available_width() - phone_w) * 0.5).max(0.0);

        ui.horizontal_top(|ui| {
            if pad_x > 0.0 {
                ui.add_space(pad_x);
            }
            ui.vertical(|ui| {
                ui.set_width(phone_w);

                // Top App Header
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("АнтиМыло")
                                .size(19.0)
                                .strong()
                                .color(egui::Color32::WHITE),
                        );
                        ui.label(
                            egui::RichText::new("Фото расписания → виджет")
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn_txt = if self.show_widget_panel {
                            "Скрыть виджет"
                        } else {
                            "+ Виджет"
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(btn_txt)
                                        .size(11.5)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                )
                                .fill(if self.show_widget_panel {
                                    BADGE_NUM_BG
                                } else {
                                    SURFACE_ALT
                                })
                                .stroke(egui::Stroke::new(1.0_f32, INPUT_BORDER))
                                .corner_radius(10.0_f32)
                                .min_size(egui::vec2(0.0, 34.0)),
                            )
                            .clicked()
                        {
                            self.show_widget_panel = !self.show_widget_panel;
                        }
                    });
                });

                ui.add_space(10.0);

                egui::ScrollArea::vertical()
                    .id_salt("phone_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            // 1) Source & Controls Card
                            egui::Frame::NONE
                                .fill(SURFACE)
                                .corner_radius(16.0_f32)
                                .inner_margin(14.0)
                                .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        // Preview + Meta + "Открыть" pill row
                                        ui.horizontal(|ui| {
                                            if let Some(ref tex) = self.preview_texture {
                                                let resp = ui.add(
                                                    egui::Image::new(
                                                        egui::load::SizedTexture::new(
                                                            tex.id(),
                                                            egui::vec2(50.0, 50.0),
                                                        ),
                                                    )
                                                    .corner_radius(8.0_f32)
                                                    .sense(egui::Sense::click()),
                                                );
                                                if resp.clicked() {
                                                    self.show_image_modal = true;
                                                }
                                                ui.add_space(10.0);
                                            }
                                            ui.vertical(|ui| {
                                                let file_name = self
                                                    .selected_image
                                                    .as_ref()
                                                    .and_then(|p| p.file_name())
                                                    .map(|n| n.to_string_lossy().to_string())
                                                    .unwrap_or_else(|| "Фото не выбрано".to_string());
                                                ui.label(
                                                    egui::RichText::new(file_name)
                                                        .size(14.0)
                                                        .strong()
                                                        .color(TEXT_PRIMARY),
                                                );
                                                let meta_str = if self.is_parsing {
                                                    "Обрабатываем таблицу...".to_string()
                                                } else if let (Some(ms), Some(pg)) =
                                                    (self.last_elapsed_ms, self.parsed_page.as_ref())
                                                {
                                                    format!(
                                                        "Готово за {:.2} с • классов: {}",
                                                        ms as f64 / 1000.0,
                                                        pg.classes.len()
                                                    )
                                                } else {
                                                    "Выберите файл или вставьте (Ctrl+V)".to_string()
                                                };
                                                ui.label(
                                                    egui::RichText::new(meta_str)
                                                        .size(11.5)
                                                        .color(TEXT_MUTED),
                                                );
                                            });
                                            if self.full_texture.is_some() {
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    egui::RichText::new("Открыть")
                                                                        .size(11.5)
                                                                        .strong()
                                                                        .color(TEXT_PRIMARY),
                                                                )
                                                                .fill(SURFACE_ALT)
                                                                .stroke(egui::Stroke::new(
                                                                    1.0_f32,
                                                                    INPUT_BORDER,
                                                                ))
                                                                .corner_radius(9.0_f32)
                                                                .min_size(egui::vec2(0.0, 30.0)),
                                                            )
                                                            .clicked()
                                                        {
                                                            self.show_image_modal = true;
                                                        }
                                                    },
                                                );
                                            }
                                        });

                                        ui.add_space(12.0);

                                        // Equal 50/50 split: [Выбрать фото] [Вставить]
                                        let busy = self.is_parsing;
                                        let gap = 8.0_f32;
                                        let half_w = ((ui.available_width() - gap) * 0.5).max(80.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            let pick_btn = egui::Button::new(
                                                egui::RichText::new("Выбрать фото")
                                                    .size(13.0)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                            )
                                            .fill(if busy { ACCENT_BLUE_DIM } else { ACCENT_BLUE })
                                            .corner_radius(12.0_f32)
                                            .min_size(egui::vec2(half_w, 40.0));
                                            if ui.add_enabled(!busy, pick_btn).clicked() {
                                                if let Some(path) = rfd::FileDialog::new()
                                                    .add_filter(
                                                        "Изображения",
                                                        &["jpg", "jpeg", "png", "webp", "bmp"],
                                                    )
                                                    .pick_file()
                                                {
                                                    self.select_and_parse(ctx, path);
                                                }
                                            }

                                            let paste_btn = egui::Button::new(
                                                egui::RichText::new("Вставить")
                                                    .size(13.0)
                                                    .strong()
                                                    .color(if busy { TEXT_MUTED } else { TEXT_PRIMARY }),
                                            )
                                            .fill(SURFACE_ALT)
                                            .stroke(egui::Stroke::new(1.0_f32, INPUT_BORDER))
                                            .corner_radius(12.0_f32)
                                            .min_size(egui::vec2(half_w, 40.0));
                                            if ui.add_enabled(!busy, paste_btn).clicked() {
                                                self.paste_image_from_clipboard(ctx);
                                            }
                                        });

                                        ui.add_space(10.0);

                                        // Balanced Class + Re-parse row
                                        let mut enter_pressed = false;
                                        let mut clicked = false;
                                        let btn_enabled = self.engine.is_some()
                                            && !busy
                                            && self.selected_image.is_some();
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("Класс")
                                                    .size(13.0)
                                                    .color(TEXT_MUTED),
                                            );
                                            enter_pressed =
                                                self.render_dark_class_input(ui, busy, 72.0);
                                            let rem_w = ui.available_width().max(90.0);
                                            let re_btn = egui::Button::new(
                                                egui::RichText::new(if busy {
                                                    "Обработка..."
                                                } else {
                                                    "Распознать заново"
                                                })
                                                .size(12.5)
                                                .strong()
                                                .color(if btn_enabled {
                                                    TEXT_PRIMARY
                                                } else {
                                                    TEXT_MUTED
                                                }),
                                            )
                                            .fill(if btn_enabled { SURFACE_ALT } else { INPUT_BG })
                                            .stroke(egui::Stroke::new(
                                                1.0_f32,
                                                if btn_enabled { INPUT_BORDER } else { BORDER_SUBTLE },
                                            ))
                                            .corner_radius(11.0_f32)
                                            .min_size(egui::vec2(rem_w, 36.0))
                                            .sense(if btn_enabled {
                                                egui::Sense::click()
                                            } else {
                                                egui::Sense::hover()
                                            });
                                            clicked = ui.add(re_btn).clicked() && btn_enabled;
                                        });
                                        if clicked || (enter_pressed && btn_enabled) {
                                            self.start_parse(ctx, true);
                                        }

                                        ui.add_space(10.0);

                                        // Weak-mobile switch
                                        let mut weak_toggle = self.weak_mobile;
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("Экономия ОЗУ (слабый телефон)")
                                                    .size(12.0)
                                                    .color(TEXT_MUTED),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add_enabled(
                                                            !busy,
                                                            egui::Checkbox::new(&mut weak_toggle, ""),
                                                        )
                                                        .changed()
                                                    {
                                                        self.reload_engine(ctx, weak_toggle);
                                                    }
                                                },
                                            );
                                        });

                                        if busy {
                                            ui.add_space(10.0);
                                            egui::Frame::NONE
                                                .fill(INPUT_BG)
                                                .corner_radius(10.0_f32)
                                                .inner_margin(8.0)
                                                .stroke(egui::Stroke::new(1.0_f32, INPUT_BORDER))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.spinner();
                                                        ui.label(
                                                            egui::RichText::new(
                                                                "Распознаём таблицу...",
                                                            )
                                                            .size(12.0)
                                                            .color(TEXT_BLUE_LIGHT),
                                                        );
                                                    });
                                                });
                                        } else if let Some(ref toast) = self.status_toast {
                                            ui.add_space(8.0);
                                            ui.label(
                                                egui::RichText::new(toast)
                                                    .size(11.5)
                                                    .color(TEXT_BLUE_LIGHT),
                                            );
                                        }
                                    });
                                });

                            ui.add_space(10.0);

                            // 2) Day & Date Card
                            egui::Frame::NONE
                                .fill(SURFACE)
                                .corner_radius(14.0_f32)
                                .inner_margin(egui::Margin::symmetric(14, 11))
                                .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let wd = self
                                            .parsed_page
                                            .as_ref()
                                            .and_then(|p| p.weekday.as_deref())
                                            .unwrap_or("Нет расписания");
                                        ui.label(
                                            egui::RichText::new(wd)
                                                .size(14.5)
                                                .strong()
                                                .color(TEXT_PRIMARY),
                                        );
                                        if let Some(dt) =
                                            self.parsed_page.as_ref().and_then(|p| p.date.as_deref())
                                        {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    egui::Frame::NONE
                                                        .fill(BADGE_NUM_BG)
                                                        .corner_radius(8.0_f32)
                                                        .inner_margin(egui::Margin::symmetric(9, 3))
                                                        .show(ui, |ui| {
                                                            ui.label(
                                                                egui::RichText::new(dt)
                                                                    .size(12.0)
                                                                    .strong()
                                                                    .color(TEXT_BLUE_LIGHT),
                                                            );
                                                        });
                                                },
                                            );
                                        }
                                    });
                                });

                            // 3) Horizontal Class Chips
                            if let Some(ref page) = self.parsed_page {
                                if !page.classes.is_empty() {
                                    ui.add_space(10.0);
                                    let mut clicked_cls: Option<String> = None;
                                    egui::ScrollArea::horizontal()
                                        .id_salt("phone_chips_scroll")
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let cur = normalize_class_query(&self.class_input);
                                                for c in &page.classes {
                                                    let active = c.class_name == cur;
                                                    let btn = egui::Button::new(
                                                        egui::RichText::new(&c.class_name)
                                                            .size(12.5)
                                                            .strong()
                                                            .color(if active {
                                                                egui::Color32::WHITE
                                                            } else {
                                                                TEXT_PRIMARY
                                                            }),
                                                    )
                                                    .corner_radius(18.0_f32)
                                                    .fill(if active {
                                                        CHIP_ACTIVE
                                                    } else {
                                                        CHIP_INACTIVE
                                                    })
                                                    .stroke(if active {
                                                        egui::Stroke::NONE
                                                    } else {
                                                        egui::Stroke::new(1.0_f32, INPUT_BORDER)
                                                    })
                                                    .min_size(egui::vec2(46.0, 32.0));
                                                    if ui.add_enabled(!self.is_parsing, btn).clicked()
                                                    {
                                                        clicked_cls = Some(c.class_name.clone());
                                                    }
                                                }
                                            });
                                        });
                                    if let Some(c) = clicked_cls {
                                        self.class_input = c;
                                    }
                                }
                            }

                            ui.add_space(10.0);

                            // 4) Lessons Card
                            egui::Frame::NONE
                                .fill(SURFACE)
                                .corner_radius(16.0_f32)
                                .inner_margin(14.0)
                                .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width(ui.available_width());
                                        if let Some(cls) = self.matched_class().cloned() {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{} класс • {} ур.",
                                                        cls.class_name,
                                                        cls.lessons.len()
                                                    ))
                                                    .size(14.0)
                                                    .strong()
                                                    .color(TEXT_PRIMARY),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            egui::RichText::new(
                                                                "Виджет синхронизирован",
                                                            )
                                                            .size(10.5)
                                                            .color(EMERALD_TEXT),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.add_space(8.0);
                                            for l in &cls.lessons {
                                                egui::Frame::NONE
                                                    .fill(SURFACE_ALT)
                                                    .corner_radius(10.0_f32)
                                                    .inner_margin(egui::Margin::symmetric(8, 7))
                                                    .show(ui, |ui| {
                                                        ui.horizontal(|ui| {
                                                            egui::Frame::NONE
                                                                .fill(BADGE_NUM_BG)
                                                                .corner_radius(7.0_f32)
                                                                .inner_margin(
                                                                    egui::Margin::symmetric(7, 2),
                                                                )
                                                                .show(ui, |ui| {
                                                                    ui.label(
                                                                        egui::RichText::new(
                                                                            format!("{}", l.number),
                                                                        )
                                                                        .size(12.0)
                                                                        .strong()
                                                                        .color(TEXT_BLUE),
                                                                    );
                                                                });
                                                            ui.add_space(5.0);
                                                            ui.label(
                                                                egui::RichText::new(&l.subject)
                                                                    .size(13.0)
                                                                    .strong()
                                                                    .color(TEXT_PRIMARY),
                                                            );
                                                            if !l.room.is_empty() {
                                                                ui.with_layout(
                                                                    egui::Layout::right_to_left(
                                                                        egui::Align::Center,
                                                                    ),
                                                                    |ui| {
                                                                        egui::Frame::NONE
                                                                            .fill(EMERALD_BG)
                                                                            .corner_radius(7.0_f32)
                                                                            .stroke(
                                                                                egui::Stroke::new(
                                                                                    1.0_f32,
                                                                                    EMERALD_BORDER,
                                                                                ),
                                                                            )
                                                                            .inner_margin(
                                                                                egui::Margin::symmetric(7, 2),
                                                                            )
                                                                            .show(ui, |ui| {
                                                                                ui.label(
                                                                                    egui::RichText::new(
                                                                                        &l.room,
                                                                                    )
                                                                                    .size(11.0)
                                                                                    .strong()
                                                                                    .color(EMERALD_TEXT),
                                                                                );
                                                                            });
                                                                    },
                                                                );
                                                            }
                                                        });
                                                    });
                                                ui.add_space(4.0);
                                            }
                                        } else {
                                            let q = normalize_class_query(&self.class_input);
                                            let msg = if self.parsed_page.is_some() {
                                                format!("Класс «{}» не найден на листе.", q)
                                            } else {
                                                "Выберите файл, вставьте картинку из буфера (Ctrl+V) или перетащите её в окно.".to_string()
                                            };
                                            ui.label(
                                                egui::RichText::new(msg).size(12.5).color(TEXT_MUTED),
                                            );
                                        }
                                    });
                                });

                            // 5) Live Android Widget 1:1 preview inside phone view
                            if self.show_widget_panel {
                                ui.add_space(12.0);
                                ui.label(
                                    egui::RichText::new("Виджет рабочего стола (Android 1:1)")
                                        .size(12.0)
                                        .strong()
                                        .color(TEXT_MUTED),
                                );
                                ui.add_space(6.0);
                                self.render_android_widget_preview(ui);
                            }

                            ui.add_space(12.0);
                        });
                    });
            });
        });
    }

    fn render_desktop_wide(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Frame::NONE
            .fill(SURFACE)
            .corner_radius(14.0)
            .inner_margin(14.0)
            .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let busy = self.is_parsing;
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(
                                egui::RichText::new("Выбрать фото")
                                    .color(egui::Color32::WHITE)
                                    .strong(),
                            )
                            .fill(ACCENT_BLUE)
                            .corner_radius(10.0),
                        )
                        .clicked()
                    {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Изображения", &["jpg", "jpeg", "png", "webp", "bmp"])
                            .pick_file()
                        {
                            self.select_and_parse(ctx, path);
                        }
                    }

                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new("Вставить (Ctrl+V)")
                                .fill(SURFACE_ALT)
                                .stroke(egui::Stroke::new(1.0_f32, INPUT_BORDER))
                                .corner_radius(10.0),
                        )
                        .clicked()
                    {
                        self.paste_image_from_clipboard(ctx);
                    }

                    ui.separator();
                    ui.label(egui::RichText::new("Класс:").color(TEXT_MUTED));
                    let enter_pressed = self.render_dark_class_input(ui, busy, 72.0);

                    let btn_enabled =
                        self.engine.is_some() && !self.is_parsing && self.selected_image.is_some();
                    let recalc_btn = egui::Button::new(
                        egui::RichText::new(if self.is_parsing {
                            "Распознаём..."
                        } else {
                            "Пересчитать"
                        })
                        .color(if btn_enabled {
                            TEXT_PRIMARY
                        } else {
                            TEXT_MUTED
                        }),
                    )
                    .fill(if btn_enabled { SURFACE_ALT } else { INPUT_BG })
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        if btn_enabled { INPUT_BORDER } else { BORDER_SUBTLE },
                    ))
                    .corner_radius(10.0)
                    .sense(if btn_enabled {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    });
                    let parse_clicked = ui.add(recalc_btn).clicked() && btn_enabled;

                    if parse_clicked || (enter_pressed && btn_enabled) {
                        self.start_parse(ctx, parse_clicked);
                    }
                    if self.is_parsing {
                        ui.spinner();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let file_label = self
                            .selected_image
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "Перетащите фото или нажмите Ctrl+V".to_string());
                        ui.label(egui::RichText::new(file_label).color(TEXT_MUTED).small());
                    });
                });
            });

        ui.add_space(12.0);

        ui.columns(2, |cols| {
            cols[0].vertical(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt("left_scroll")
                    .show(ui, |ui| {
                        if let Some(ref page) = self.parsed_page {
                            let wd = page.weekday.as_deref().unwrap_or("День не определён");
                            let dt = page.date.as_deref().unwrap_or("—");

                            egui::Frame::NONE
                                .fill(SURFACE)
                                .corner_radius(12.0)
                                .inner_margin(12.0)
                                .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(wd)
                                                .size(16.0)
                                                .strong()
                                                .color(TEXT_PRIMARY),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                egui::Frame::NONE
                                                    .fill(SURFACE_ALT)
                                                    .corner_radius(8.0)
                                                    .inner_margin(egui::Margin::symmetric(10, 4))
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            egui::RichText::new(dt)
                                                                .size(12.5)
                                                                .strong()
                                                                .color(TEXT_BLUE_LIGHT),
                                                        );
                                                    });
                                            },
                                        );
                                    });
                                });

                            ui.add_space(8.0);

                            let mut clicked_class: Option<String> = None;
                            ui.horizontal_wrapped(|ui| {
                                let cur = normalize_class_query(&self.class_input);
                                for c in &page.classes {
                                    let active = c.class_name == cur;
                                    let btn = egui::Button::new(
                                        egui::RichText::new(&c.class_name).strong().color(
                                            if active {
                                                egui::Color32::WHITE
                                            } else {
                                                TEXT_PRIMARY
                                            },
                                        ),
                                    )
                                    .corner_radius(16.0)
                                    .fill(if active { ACCENT_BLUE } else { SURFACE_ALT });
                                    if ui.add(btn).clicked() {
                                        clicked_class = Some(c.class_name.clone());
                                    }
                                }
                            });
                            if let Some(c) = clicked_class {
                                self.class_input = c;
                            }

                            ui.add_space(10.0);

                            if let Some(cls) = self.matched_class().cloned() {
                                egui::Frame::NONE
                                    .fill(SURFACE)
                                    .corner_radius(16.0)
                                    .inner_margin(16.0)
                                    .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
                                    .show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{} класс • {} ур.",
                                                    cls.class_name,
                                                    cls.lessons.len()
                                                ))
                                                .size(16.5)
                                                .strong()
                                                .color(TEXT_PRIMARY),
                                            );
                                            ui.add_space(10.0);

                                            for l in &cls.lessons {
                                                egui::Frame::NONE
                                                    .fill(SURFACE_ALT)
                                                    .corner_radius(10.0)
                                                    .inner_margin(egui::Margin::symmetric(10, 8))
                                                    .show(ui, |ui| {
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                egui::RichText::new(format!(
                                                                    "{}",
                                                                    l.number
                                                                ))
                                                                .strong()
                                                                .color(TEXT_BLUE),
                                                            );
                                                            ui.add_space(8.0);
                                                            ui.label(
                                                                egui::RichText::new(&l.subject)
                                                                    .size(14.5)
                                                                    .strong()
                                                                    .color(TEXT_PRIMARY),
                                                            );
                                                            if !l.room.is_empty() {
                                                                ui.with_layout(
                                                                    egui::Layout::right_to_left(
                                                                        egui::Align::Center,
                                                                    ),
                                                                    |ui| {
                                                                        egui::Frame::NONE
                                                                            .fill(EMERALD_BG)
                                                                            .stroke(
                                                                                egui::Stroke::new(
                                                                                    1.0_f32,
                                                                                    EMERALD_BORDER,
                                                                                ),
                                                                            )
                                                                            .corner_radius(7.0)
                                                                            .inner_margin(
                                                                                egui::Margin::symmetric(8, 3),
                                                                            )
                                                                            .show(ui, |ui| {
                                                                                ui.label(
                                                                                    egui::RichText::new(&l.room)
                                                                                        .size(12.0)
                                                                                        .strong()
                                                                                        .color(EMERALD_TEXT),
                                                                                );
                                                                            });
                                                                    },
                                                                );
                                                            }
                                                        });
                                                    });
                                                ui.add_space(5.0);
                                            }

                                            ui.add_space(8.0);
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new("Копировать текст")
                                                            .fill(SURFACE_ALT)
                                                            .corner_radius(8.0),
                                                    )
                                                    .clicked()
                                                {
                                                    let mut txt = format!(
                                                        "{} ({}) — {} класс\n",
                                                        wd, dt, cls.class_name
                                                    );
                                                    for l in &cls.lessons {
                                                        txt.push_str(&format!(
                                                            "{}. {} [{}]\n",
                                                            l.number, l.subject, l.room
                                                        ));
                                                    }
                                                    ctx.copy_text(txt);
                                                    self.status_toast =
                                                        Some("Текст скопирован".to_string());
                                                }
                                                if ui
                                                    .add(
                                                        egui::Button::new("Копировать JSON")
                                                            .fill(SURFACE_ALT)
                                                            .corner_radius(8.0),
                                                    )
                                                    .clicked()
                                                {
                                                    let payload = serde_json::json!({
                                                        "weekday": page.weekday,
                                                        "date": page.date,
                                                        "class": cls.class_name,
                                                        "lessons": cls.lessons,
                                                    });
                                                    if let Ok(json_str) =
                                                        serde_json::to_string_pretty(&payload)
                                                    {
                                                        ctx.copy_text(json_str);
                                                        self.status_toast =
                                                            Some("JSON скопирован".to_string());
                                                    }
                                                }
                                                if let Some(ref toast) = self.status_toast {
                                                    ui.label(
                                                        egui::RichText::new(toast)
                                                            .small()
                                                            .color(EMERALD_TEXT),
                                                    );
                                                }
                                            });
                                        });
                                    });
                            }
                        } else {
                            egui::Frame::NONE
                                .fill(SURFACE)
                                .corner_radius(14.0)
                                .inner_margin(20.0)
                                .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(
                                            "Выберите фото, вставьте из буфера (Ctrl+V) или перетащите картинку в окно.",
                                        )
                                        .color(TEXT_MUTED),
                                    );
                                });
                        }
                    });
            });

            cols[1].vertical(|ui| {
                egui::Frame::NONE
                    .fill(SURFACE)
                    .corner_radius(14.0)
                    .inner_margin(12.0)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("Предпросмотр листа")
                                        .strong()
                                        .color(TEXT_MUTED),
                                );
                                if self.full_texture.is_some() {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new("На весь экран")
                                                        .fill(SURFACE_ALT)
                                                        .corner_radius(8.0),
                                                )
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
                                let avail = ui.available_size();
                                let tex_size = tex.size_vec2();
                                let scale = (avail.x / tex_size.x)
                                    .min(avail.y / tex_size.y)
                                    .min(1.0);
                                let resp = ui.add(
                                    egui::Image::new(egui::load::SizedTexture::new(
                                        tex.id(),
                                        tex_size * scale,
                                    ))
                                    .sense(egui::Sense::click()),
                                );
                                if resp.clicked() {
                                    self.show_image_modal = true;
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new(
                                        "Перетащите фото сюда, выберите файл или нажмите Ctrl+V.",
                                    )
                                    .color(TEXT_MUTED),
                                );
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
                    weak_mobile,
                    result,
                } => match result {
                    Ok(eng) => {
                        self.engine = Some(eng);
                        self.engine_status = if weak_mobile {
                            "Телефон • Эконом ОЗУ".to_string()
                        } else {
                            "ПК режим".to_string()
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
                        self.engine_status = format!("Ошибка: {}", self.models_dir.display());
                        self.engine_error = Some(err);
                    }
                },
                WorkerMsg::Parsed {
                    image_path,
                    elapsed_ms,
                    result,
                } => {
                    self.is_parsing = false;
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
            }
        }

        // Ctrl+V paste shortcut (image from clipboard)
        let ctrl_v = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V));
        if ctrl_v {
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

        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .fill(SURFACE)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_SUBTLE)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let phone_active = self.layout_mode == UiLayoutMode::PhoneMirror;
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Телефон 1:1")
                                    .size(12.0)
                                    .strong()
                                    .color(if phone_active {
                                        egui::Color32::WHITE
                                    } else {
                                        TEXT_PRIMARY
                                    }),
                            )
                            .fill(if phone_active {
                                ACCENT_BLUE
                            } else {
                                SURFACE_ALT
                            })
                            .corner_radius(8.0_f32),
                        )
                        .clicked()
                    {
                        self.layout_mode = UiLayoutMode::PhoneMirror;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                            "АнтиМыло — Телефон 1:1".to_string(),
                        ));
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                            420.0, 760.0,
                        )));
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("ПК-режим")
                                    .size(12.0)
                                    .strong()
                                    .color(if !phone_active {
                                        egui::Color32::WHITE
                                    } else {
                                        TEXT_PRIMARY
                                    }),
                            )
                            .fill(if !phone_active {
                                ACCENT_BLUE
                            } else {
                                SURFACE_ALT
                            })
                            .corner_radius(8.0_f32),
                        )
                        .clicked()
                    {
                        self.layout_mode = UiLayoutMode::DesktopWide;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                            "АнтиМыло — ПК-режим".to_string(),
                        ));
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                            1020.0, 700.0,
                        )));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let color = if self.engine.is_some() {
                            EMERALD_TEXT
                        } else if self.engine_error.is_some() {
                            egui::Color32::from_rgb(248, 113, 113)
                        } else {
                            TEXT_BLUE_LIGHT
                        };
                        let status_text = if let Some(ms) = self.last_elapsed_ms {
                            format!("{} мс", ms)
                        } else {
                            self.engine_status.clone()
                        };
                        ui.label(egui::RichText::new(status_text).color(color).size(11.5));
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.inner_margin(10.0).fill(BG_DARK))
            .show(ctx, |ui| {
                if let Some(ref err) = self.engine_error {
                    ui.colored_label(egui::Color32::from_rgb(248, 113, 113), err);
                    ui.add_space(6.0);
                }
                if let Some(ref err) = self.parse_error {
                    ui.colored_label(egui::Color32::from_rgb(248, 113, 113), err);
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
    ];
    for path in font_candidates {
        if Path::new(path).exists() {
            if let Ok(bytes) = std::fs::read(path) {
                let mut fonts = egui::FontDefinitions::default();
                fonts
                    .font_data
                    .insert("cyrillic_ui".to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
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
    style.visuals = egui::Visuals::dark();
    style.visuals.extreme_bg_color = INPUT_BG;
    style.visuals.override_text_color = Some(TEXT_PRIMARY);
    style.visuals.widgets.noninteractive.bg_fill = INPUT_BG;
    style.visuals.widgets.noninteractive.weak_bg_fill = INPUT_BG;
    style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, INPUT_BORDER);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(8);
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(8);
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(8);
    ctx.set_style(style);
}

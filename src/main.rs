#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

use autoparserasp::parser;
use std::env;
use std::path::Path;

#[cfg(all(windows, not(debug_assertions)))]
fn attach_parent_console_if_cli() {
    unsafe extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn attach_parent_console_if_cli() {}

fn require_arg<'a>(args: &'a [String], idx: usize, usage: &str) -> &'a str {
    match args.get(idx) {
        Some(v) => v.as_str(),
        None => {
            eprintln!("Ошибка: {}\nИспользование: {}", "не хватает аргумента", usage);
            std::process::exit(1);
        }
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str());
    if matches!(
        cmd,
        Some("--dump-cells" | "--dump-cv" | "--dump-ocr" | "--canteen" | "--parse")
    ) {
        attach_parent_console_if_cli();
    }

    let models_dir = app::resolve_models_dir();

    if cmd == Some("--dump-cells") {
        let img_path = Path::new(require_arg(&args, 2, "antimylo --dump-cells <путь_к_фото>"));
        match parser::ScheduleParserEngine::load(&models_dir, false)
            .and_then(|engine| engine.debug_dump_cells(img_path))
        {
            Ok(()) => return Ok(()),
            Err(e) => {
                eprintln!("Ошибка: {:#}", e);
                std::process::exit(1);
            }
        }
    }

    if cmd == Some("--dump-cv") {
        let img_path = Path::new(require_arg(&args, 2, "antimylo --dump-cv <путь_к_фото>"));
        let raw_img = match image::open(img_path) {
            Ok(img) => img,
            Err(e) => {
                eprintln!("Не удалось открыть изображение: {}", e);
                std::process::exit(1);
            }
        };
        let cv = autoparserasp::cv_table::prepare_cv(&raw_img);
        autoparserasp::cv_table::debug_dump(&cv);
        if let Some(ext) = autoparserasp::cv_table::extract_table_cells(&cv) {
            println!(
                "Extracted: cols={} blocks={} header_strips={} cells={}",
                ext.num_class_cols,
                ext.num_block_rows,
                ext.header_strips.len(),
                ext.cells.len()
            );
        } else {
            println!("Extracted: None (borderless fallback)");
        }
        return Ok(());
    }

    if cmd == Some("--dump-ocr") {
        let img_path = Path::new(require_arg(&args, 2, "antimylo --dump-ocr <путь_к_фото>"));
        let engine = match parser::build_ocr_engine(&models_dir) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("Ошибка загрузки OCR: {:#}", e);
                std::process::exit(1);
            }
        };
        let (_, boxes) = match parser::run_raw_ocr(&engine, img_path) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("Ошибка OCR: {:#}", e);
                std::process::exit(1);
            }
        };
        println!("=== {} ({} boxes) ===", img_path.display(), boxes.len());
        for b in boxes {
            println!(
                "[{:4.0},{:4.0} -> {:4.0},{:4.0}] ({:.2}) {}",
                b.x1, b.y1, b.x2, b.y2, b.confidence, b.text
            );
        }
        return Ok(());
    }

    if cmd == Some("--canteen") {
        let date = args
            .get(2)
            .and_then(|s| autoparserasp::canteen::parse_date_flexible(s))
            .unwrap_or_else(autoparserasp::canteen::today_local);
        let cache_dir = autoparserasp::canteen::default_cache_dir();
        let menu = autoparserasp::canteen::fetch_canteen_menu(date, &cache_dir, false);
        println!(
            "Столовка: {} ({}) | {} | {}",
            menu.weekday_ru,
            menu.formatted_date(),
            menu.source_badge(),
            menu.school_hours
        );
        println!("Источник: {}", menu.source_detail());
        if menu.dishes.is_empty() {
            println!("  (блюд нет)");
        } else {
            for d in &menu.dishes {
                let w = d
                    .weight_g
                    .map(|v| format!("{} г", v))
                    .unwrap_or_else(|| "—".to_string());
                let k = d
                    .kcal
                    .map(|v| format!("{:.0} ккал", v))
                    .unwrap_or_else(|| "—".to_string());
                let p = d
                    .price_rub
                    .map(|v| format!("{:.0} ₽", v))
                    .unwrap_or_else(|| "—".to_string());
                println!("  • {} [{} | {} | {}]", d.name, w, k, p);
            }
            println!(
                "Итого: {} г | {:.0} ккал | {:.0} ₽",
                menu.total_weight_g, menu.total_kcal, menu.total_price_rub
            );
        }
        return Ok(());
    }

    if cmd == Some("--parse") {
        let img_path = Path::new(require_arg(
            &args,
            2,
            "antimylo --parse <путь_к_фото> [класс]",
        ));
        let filter_class = args.get(3).map(|s| parser::normalize_class_query(s));
        let engine = match parser::ScheduleParserEngine::load(&models_dir, false) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("Ошибка загрузки движка: {:#}", e);
                std::process::exit(1);
            }
        };
        let parsed = match engine.parse_image_path(img_path) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Ошибка разбора: {:#}", e);
                std::process::exit(1);
            }
        };
        println!(
            "День недели: {:?} | Дата: {:?} | Заголовок: {:?}",
            parsed.weekday, parsed.date, parsed.raw_header
        );
        for cls in &parsed.classes {
            if let Some(ref f) = filter_class {
                if &cls.class_name != f {
                    continue;
                }
            }
            println!("\n--- Класс {} ---", cls.class_name);
            for l in &cls.lessons {
                println!("  {}. {} [{}]", l.number, l.subject, l.room);
            }
        }
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("АнтиМыло — Телефон 1:1")
            .with_inner_size([420.0, 780.0])
            .with_min_inner_size([360.0, 640.0]),
        ..Default::default()
    };

    eframe::run_native(
        "АнтиМыло",
        options,
        Box::new(move |cc| Ok(Box::new(app::ScheduleApp::new(cc, models_dir)))),
    )
}

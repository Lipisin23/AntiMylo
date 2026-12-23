#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

use autoparserasp::parser;
use std::env;
use std::path::Path;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = env::args().collect();
    let models_dir = app::resolve_models_dir();

    if args.get(1).map(|s| s.as_str()) == Some("--dump-cells") {
        let img_path = Path::new(args.get(2).expect("missing image path"));
        let engine = parser::ScheduleParserEngine::load(&models_dir, false).expect("parser engine");
        engine.debug_dump_cells(img_path).expect("dump cells");
        return Ok(());
    }

    if args.get(1).map(|s| s.as_str()) == Some("--dump-cv") {
        let img_path = Path::new(args.get(2).expect("missing image path"));
        let raw_img = image::open(img_path).expect("open image");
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

    if args.get(1).map(|s| s.as_str()) == Some("--dump-ocr") {
        let img_path = Path::new(args.get(2).expect("missing image path"));
        let engine = parser::build_ocr_engine(&models_dir).expect("ocr engine");
        let (_, boxes) = parser::run_raw_ocr(&engine, img_path).expect("ocr run");
        println!("=== {} ({} boxes) ===", img_path.display(), boxes.len());
        for b in boxes {
            println!(
                "[{:4.0},{:4.0} -> {:4.0},{:4.0}] ({:.2}) {}",
                b.x1, b.y1, b.x2, b.y2, b.confidence, b.text
            );
        }
        return Ok(());
    }

    if args.get(1).map(|s| s.as_str()) == Some("--parse") {
        let img_path = Path::new(args.get(2).expect("missing image path"));
        let filter_class = args.get(3).map(|s| parser::normalize_class_query(s));
        let engine = parser::ScheduleParserEngine::load(&models_dir, false).expect("parser engine");
        let parsed = engine.parse_image_path(img_path).expect("parse schedule");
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
            .with_inner_size([420.0, 760.0])
            .with_min_inner_size([360.0, 620.0]),
        ..Default::default()
    };

    eframe::run_native(
        "АнтиМыло",
        options,
        Box::new(move |cc| Ok(Box::new(app::ScheduleApp::new(cc, models_dir)))),
    )
}

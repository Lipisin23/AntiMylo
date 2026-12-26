use anyhow::{bail, Context, Result};
use chrono::{Datelike, Local, NaiveDate, Weekday};
use flate2::read::DeflateDecoder;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const SITE_BASE_URL: &str = "https://s2dov.edusite.ru";
pub const CANTEEN_HOURS: &str = "Пн–Пт 9:00–14:00";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanteenDish {
    pub meal: String,
    pub section: String,
    pub name: String,
    pub weight_g: Option<u32>,
    pub price_rub: Option<f32>,
    pub kcal: Option<f32>,
    pub protein: Option<f32>,
    pub fat: Option<f32>,
    pub carbs: Option<f32>,
}

const DAILY_CACHE_TTL_SECS: u64 = 6 * 3600;
const MAX_DOWNLOAD_BYTES: u64 = 5 * 1024 * 1024;
const MAX_XML_UNCOMPRESSED_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CanteenSource {
    /// Точное ежедневное меню YYYY-MM-DD-sm.xlsx с сайта.
    ExactDaily,
    /// Прогноз по календарю kpYYYY.xlsx и 10-дневному циклу tmYYYY-sm.xlsx.
    Predicted {
        cycle_day: u8,
        extrapolated: bool,
        #[serde(default)]
        calendar_year: Option<i32>,
    },
    /// Суббота или воскресенье.
    Weekend,
    /// Будний день без записи в календаре питания (каникулы / праздник).
    Holiday,
    /// Не удалось загрузить ни меню, ни файлы прогноза.
    Unavailable { reason: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanteenDayMenu {
    #[serde(with = "naive_date_serde")]
    pub date: NaiveDate,
    pub weekday_ru: String,
    pub source: CanteenSource,
    pub dishes: Vec<CanteenDish>,
    pub total_weight_g: u32,
    pub total_kcal: f32,
    pub total_price_rub: f32,
    pub from_cache: bool,
    pub school_hours: String,
}

mod naive_date_serde {
    use chrono::NaiveDate;
    use serde::{self, Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(date: &NaiveDate, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&date.format("%Y-%m-%d").to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<NaiveDate, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        NaiveDate::parse_from_str(&s, "%Y-%m-%d").map_err(serde::de::Error::custom)
    }
}

impl CanteenDayMenu {
    pub fn formatted_date(&self) -> String {
        self.date.format("%d.%m.%Y").to_string()
    }

    pub fn source_badge(&self) -> String {
        match &self.source {
            CanteenSource::ExactDaily => "С сайта".to_string(),
            CanteenSource::Predicted {
                cycle_day,
                extrapolated: false,
                ..
            } => format!("Прогноз • Д{}/10", cycle_day),
            CanteenSource::Predicted {
                cycle_day,
                extrapolated: true,
                ..
            } => format!("Прогноз* • Д{}/10", cycle_day),
            CanteenSource::Weekend => "Выходной".to_string(),
            CanteenSource::Holiday => "Каникулы".to_string(),
            CanteenSource::Unavailable { .. } => "Нет сети".to_string(),
        }
    }

    pub fn source_detail(&self) -> String {
        match &self.source {
            CanteenSource::ExactDaily => "Официальное меню дня с s2dov.edusite.ru".to_string(),
            CanteenSource::Predicted {
                cycle_day,
                extrapolated: false,
                calendar_year,
            } => format!(
                "По календарю kp{} и типовому меню (день {} из 10)",
                calendar_year.unwrap_or(2026),
                cycle_day
            ),
            CanteenSource::Predicted {
                cycle_day,
                extrapolated: true,
                ..
            } => format!(
                "Экстраполяция 10-дневного цикла по будням (день {} из 10)",
                cycle_day
            ),
            CanteenSource::Weekend => "В выходные школьная столовая не работает".to_string(),
            CanteenSource::Holiday => {
                "В календаре питания нет дня — вероятно, каникулы или праздник".to_string()
            }
            CanteenSource::Unavailable { reason } => reason.clone(),
        }
    }

    pub fn empty(date: NaiveDate, source: CanteenSource) -> Self {
        Self {
            date,
            weekday_ru: weekday_ru_name(date.weekday()).to_string(),
            source,
            dishes: Vec::new(),
            total_weight_g: 0,
            total_kcal: 0.0,
            total_price_rub: 0.0,
            from_cache: false,
            school_hours: CANTEEN_HOURS.to_string(),
        }
    }
}

pub fn weekday_ru_name(wd: Weekday) -> &'static str {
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

pub fn is_weekend(date: NaiveDate) -> bool {
    matches!(date.weekday(), Weekday::Sat | Weekday::Sun)
}

pub fn next_school_day(mut date: NaiveDate) -> NaiveDate {
    loop {
        if !is_weekend(date) {
            return date;
        }
        date = date.succ_opt().unwrap_or(date);
    }
}

pub fn next_school_day_after(date: NaiveDate) -> NaiveDate {
    next_school_day(date.succ_opt().unwrap_or(date))
}

pub fn today_local() -> NaiveDate {
    Local::now().date_naive()
}

pub fn parse_date_flexible(raw: &str) -> Option<NaiveDate> {
    let s = raw.trim();
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(d);
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%d.%m.%Y") {
        return Some(d);
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%d/%m/%Y") {
        return Some(d);
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%d.%m.%y") {
        return Some(d);
    }
    None
}

pub fn default_cache_dir() -> PathBuf {
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local_app_data)
            .join("AntiMylo")
            .join("canteen_cache");
    }
    std::env::temp_dir().join("antimylo_canteen_cache")
}

/// Загружает меню на указанную дату с s2dov.edusite.ru:
/// 1) если выходной — сразу возвращает `Weekend`;
/// 2) пробует точный файл `YYYY-MM-DD-sm.xlsx` (с локальным кэшем);
/// 3) иначе прогнозирует по `kpYYYY.xlsx` + `tmYYYY-sm.xlsx` (с откатом на 2026).
pub fn fetch_canteen_menu(
    date: NaiveDate,
    cache_dir: &Path,
    force_refresh: bool,
) -> CanteenDayMenu {
    if is_weekend(date) {
        return CanteenDayMenu::empty(date, CanteenSource::Weekend);
    }

    let _ = std::fs::create_dir_all(cache_dir);

    let daily_name = format!("{}-sm.xlsx", date.format("%Y-%m-%d"));
    let daily_url = format!("{}/food/{}", SITE_BASE_URL, daily_name);
    let daily_cache = cache_dir.join(&daily_name);

    // 1) Try fresh cached daily file first if not forcing refresh
    let daily_cache_fresh = !force_refresh
        && daily_cache
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mt| mt.elapsed().ok())
            .map(|age| age.as_secs() < DAILY_CACHE_TTL_SECS)
            .unwrap_or(false);

    if daily_cache_fresh {
        if let Ok(bytes) = std::fs::read(&daily_cache) {
            if let Ok(mut menu) = parse_daily_menu_xlsx(&bytes, date) {
                if !menu.dishes.is_empty() {
                    menu.from_cache = true;
                    return menu;
                }
            }
        }
    }

    // 2) Try downloading exact daily menu from site (atomic cache write)
    if let Ok(bytes) = download_url_bytes(&daily_url) {
        if let Ok(menu) = parse_daily_menu_xlsx(&bytes, date) {
            if !menu.dishes.is_empty() {
                let _ = write_file_atomic(&daily_cache, &bytes);
                return menu;
            }
        }
    } else if daily_cache.exists() {
        if let Ok(bytes) = std::fs::read(&daily_cache) {
            if let Ok(mut menu) = parse_daily_menu_xlsx(&bytes, date) {
                if !menu.dishes.is_empty() {
                    menu.from_cache = true;
                    return menu;
                }
            }
        }
    }

    // 3) Predictor fallback using kpYYYY.xlsx and tmYYYY-sm.xlsx
    let year = date.year();
    let candidate_years: Vec<i32> = if year > 2026 {
        vec![year, 2026]
    } else {
        vec![year]
    };

    let mut last_err = String::from("Меню на эту дату не найдено");

    for y in candidate_years {
        let kp_name = format!("kp{}.xlsx", y);
        let tm_name = format!("tm{}-sm.xlsx", y);
        let kp_res = fetch_cached_file(
            &format!("{}/food/{}", SITE_BASE_URL, kp_name),
            &cache_dir.join(&kp_name),
            7 * 24 * 3600,
            force_refresh,
        );
        let tm_res = fetch_cached_file(
            &format!("{}/food/{}", SITE_BASE_URL, tm_name),
            &cache_dir.join(&tm_name),
            7 * 24 * 3600,
            force_refresh,
        );

        match (kp_res, tm_res) {
            (Ok((kp_bytes, kp_cached)), Ok((tm_bytes, tm_cached))) => {
                match predict_from_bytes(date, &kp_bytes, &tm_bytes) {
                    Ok(mut menu) => {
                        menu.from_cache = kp_cached || tm_cached;
                        return menu;
                    }
                    Err(e) => {
                        last_err = format!("Ошибка прогноза ({}): {}", y, e);
                    }
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                last_err = format!("Нет доступа к s2dov.edusite.ru ({})", e);
            }
        }
    }

    CanteenDayMenu::empty(date, CanteenSource::Unavailable { reason: last_err })
}

pub fn predict_from_bytes(
    date: NaiveDate,
    kp_bytes: &[u8],
    tm_bytes: &[u8],
) -> Result<CanteenDayMenu> {
    if is_weekend(date) {
        return Ok(CanteenDayMenu::empty(date, CanteenSource::Weekend));
    }
    let (cal_year, calendar) = parse_kp_calendar_xlsx(kp_bytes)?;
    match predict_cycle_day(date, &calendar) {
        CyclePrediction::Holiday => Ok(CanteenDayMenu::empty(date, CanteenSource::Holiday)),
        CyclePrediction::Cycle {
            cycle_day,
            extrapolated,
        } => {
            let typical = parse_typical_menu_xlsx(tm_bytes)?;
            let dishes = typical
                .get(&cycle_day)
                .cloned()
                .with_context(|| format!("День цикла {} отсутствует в tm-файле", cycle_day))?;
            Ok(build_menu(
                date,
                CanteenSource::Predicted {
                    cycle_day,
                    extrapolated,
                    calendar_year: Some(cal_year),
                },
                dishes,
            ))
        }
        CyclePrediction::Unavailable => {
            bail!("Не удалось определить день 10-дневного цикла для {}", date)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CyclePrediction {
    Cycle { cycle_day: u8, extrapolated: bool },
    Holiday,
    Unavailable,
}

pub fn predict_cycle_day(date: NaiveDate, calendar: &BTreeMap<NaiveDate, u8>) -> CyclePrediction {
    if is_weekend(date) {
        return CyclePrediction::Unavailable;
    }
    if let Some(&day) = calendar.get(&date) {
        return CyclePrediction::Cycle {
            cycle_day: day,
            extrapolated: false,
        };
    }
    let Some((&first_date, _)) = calendar.first_key_value() else {
        return CyclePrediction::Unavailable;
    };
    let Some((&last_date, &last_cycle)) = calendar.last_key_value() else {
        return CyclePrediction::Unavailable;
    };

    // Inside calendar span on a weekday with no cycle number -> likely holiday/vacation
    if date > first_date && date < last_date {
        return CyclePrediction::Holiday;
    }

    // Beyond the end of the published calendar: continue Mon-Fri 1..=10 cycle
    if date > last_date {
        let diff = count_weekdays_between(last_date, date);
        let idx = ((last_cycle.saturating_sub(1) as i64) + diff).rem_euclid(10);
        return CyclePrediction::Cycle {
            cycle_day: (idx + 1) as u8,
            extrapolated: true,
        };
    }

    // Before first_date: walk backwards on weekdays
    let diff = count_weekdays_between(date, first_date);
    let first_cycle = *calendar.get(&first_date).unwrap_or(&1);
    let idx = ((first_cycle.saturating_sub(1) as i64) - diff).rem_euclid(10);
    CyclePrediction::Cycle {
        cycle_day: (idx + 1) as u8,
        extrapolated: true,
    }
}

/// Counts weekdays strictly after `from` up to and including `to`.
fn count_weekdays_between(from: NaiveDate, to: NaiveDate) -> i64 {
    if to <= from {
        return 0;
    }
    let mut cur = from;
    let mut count = 0i64;
    while cur < to {
        let Some(next) = cur.succ_opt() else { break };
        cur = next;
        if !is_weekend(cur) {
            count += 1;
        }
    }
    count
}

fn build_menu(date: NaiveDate, source: CanteenSource, dishes: Vec<CanteenDish>) -> CanteenDayMenu {
    let total_weight_g: u32 = dishes.iter().filter_map(|d| d.weight_g).sum();
    let total_kcal: f32 = dishes.iter().filter_map(|d| d.kcal).sum();
    let total_price_rub: f32 = dishes.iter().filter_map(|d| d.price_rub).sum();
    CanteenDayMenu {
        date,
        weekday_ru: weekday_ru_name(date.weekday()).to_string(),
        source,
        dishes,
        total_weight_g,
        total_kcal,
        total_price_rub,
        from_cache: false,
        school_hours: CANTEEN_HOURS.to_string(),
    }
}

fn normalize_dish_name(raw: &str) -> String {
    let s = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("нарезкке", "нарезке");
    s.trim().to_string()
}

fn parse_num(raw: &str) -> Option<f32> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{00A0}' && *c != '\u{202F}')
        .collect::<String>()
        .replace(',', ".");
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn parse_u32_num(raw: &str) -> Option<u32> {
    parse_num(raw).map(|v| v.round().max(0.0) as u32)
}

/// Parses daily menu XLSX (`YYYY-MM-DD-sm.xlsx`).
/// Expected columns (row 3 headers):
/// A=Прием пищи, B=Раздел, C=№ рец., D=Блюдо, E=Выход г, F=Цена, G=Калорийность, H=Белки, I=Жиры, J=Углеводы
pub fn parse_daily_menu_xlsx(bytes: &[u8], date: NaiveDate) -> Result<CanteenDayMenu> {
    let rows = read_xlsx_sheet1(bytes)?;
    let mut dishes = Vec::new();
    let mut current_meal = String::from("Завтрак");
    let mut current_section = String::new();

    for (row_num, cells) in rows {
        if row_num <= 3 {
            continue;
        }
        let col_a = get_col(&cells, "A");
        let col_b = get_col(&cells, "B");
        let col_d = get_col(&cells, "D");

        if !col_a.is_empty() {
            let low = col_a.to_lowercase();
            if low.contains("итого") || low.contains("среднее") {
                continue;
            }
            current_meal = col_a.trim().to_string();
        }
        if !col_b.is_empty() {
            let low = col_b.to_lowercase();
            if low == "итого" {
                continue;
            }
            current_section = col_b.trim().to_string();
        }

        let name = normalize_dish_name(&col_d);
        let name_low = name.to_lowercase();
        if name.is_empty() || name_low == "блюдо" || name_low.contains("итого") {
            continue;
        }

        dishes.push(CanteenDish {
            meal: current_meal.clone(),
            section: current_section.clone(),
            name,
            weight_g: parse_u32_num(&get_col(&cells, "E")),
            price_rub: parse_num(&get_col(&cells, "F")),
            kcal: parse_num(&get_col(&cells, "G")),
            protein: parse_num(&get_col(&cells, "H")),
            fat: parse_num(&get_col(&cells, "I")),
            carbs: parse_num(&get_col(&cells, "J")),
        });
    }

    Ok(build_menu(date, CanteenSource::ExactDaily, dishes))
}

/// Parses meal cycle calendar XLSX (`kp2026.xlsx`).
/// AD1 = year, row 3 = day numbers (1..31 in cols B..AF), rows 4..15 = month (1..12) in col A.
pub fn parse_kp_calendar_xlsx(bytes: &[u8]) -> Result<(i32, BTreeMap<NaiveDate, u8>)> {
    let rows = read_xlsx_sheet1(bytes)?;
    let mut year: i32 = 2026;
    let mut col_to_day: BTreeMap<String, u32> = BTreeMap::new();
    let mut map: BTreeMap<NaiveDate, u8> = BTreeMap::new();

    for (row_num, cells) in &rows {
        if *row_num == 1 {
            if let Some(y) = parse_u32_num(&get_col(cells, "AD")) {
                if (2020..=2100).contains(&y) {
                    year = y as i32;
                }
            }
        } else if *row_num == 3 {
            for (col, val) in cells {
                if col == "A" {
                    continue;
                }
                if let Some(d) = parse_u32_num(val) {
                    if (1..=31).contains(&d) {
                        col_to_day.insert(col.clone(), d);
                    }
                }
            }
        }
    }

    for (row_num, cells) in &rows {
        if *row_num < 4 || *row_num > 15 {
            continue;
        }
        let Some(month) = parse_u32_num(&get_col(cells, "A")) else {
            continue;
        };
        if !(1..=12).contains(&month) {
            continue;
        }
        for (col, val) in cells {
            if col == "A" {
                continue;
            }
            let Some(&day) = col_to_day.get(col) else {
                continue;
            };
            let Some(cycle) = parse_u32_num(val) else {
                continue;
            };
            if (1..=10).contains(&cycle) {
                if let Some(date) = NaiveDate::from_ymd_opt(year, month, day) {
                    map.insert(date, cycle as u8);
                }
            }
        }
    }

    if map.is_empty() {
        bail!("Календарь питания пуст или имеет неожиданный формат");
    }
    Ok((year, map))
}

/// Parses 10-day typical menu XLSX (`tm2026-sm.xlsx`).
/// Row 5 headers:
/// A=Неделя (1|2), B=День недели (1..5), C=Прием пищи, D=Раздел меню, E=Блюда,
/// F=Вес г, G=Белки, H=Жиры, I=Углеводы, J=Калорийность, K=№ рец., L=Цена.
pub fn parse_typical_menu_xlsx(bytes: &[u8]) -> Result<BTreeMap<u8, Vec<CanteenDish>>> {
    let rows = read_xlsx_sheet1(bytes)?;
    let mut by_day: BTreeMap<u8, Vec<CanteenDish>> = BTreeMap::new();
    let mut cur_week: u8 = 0;
    let mut cur_dow: u8 = 0;
    let mut cur_meal = String::from("Завтрак");
    let mut cur_section = String::new();

    for (row_num, cells) in rows {
        if row_num <= 5 {
            continue;
        }
        let col_a = get_col(&cells, "A");
        let col_b = get_col(&cells, "B");
        let col_c = get_col(&cells, "C");
        let col_d = get_col(&cells, "D");
        let col_e = get_col(&cells, "E");

        if let Some(w) = parse_u32_num(&col_a) {
            if (1..=2).contains(&w) {
                cur_week = w as u8;
            }
        }
        if let Some(d) = parse_u32_num(&col_b) {
            if (1..=5).contains(&d) {
                cur_dow = d as u8;
            }
        }
        if !col_c.is_empty() {
            let low = col_c.to_lowercase();
            if low.contains("итого") || low.contains("среднее") {
                continue;
            }
            cur_meal = col_c.trim().to_string();
        }
        if !col_d.is_empty() {
            let low = col_d.to_lowercase();
            if low.contains("итого") {
                continue;
            }
            cur_section = col_d.trim().to_string();
        }

        if cur_week == 0 || cur_dow == 0 {
            continue;
        }
        let name = normalize_dish_name(&col_e);
        if name.is_empty() || name.to_lowercase() == "итого" {
            continue;
        }

        let cycle_day = (cur_week - 1) * 5 + cur_dow;
        by_day.entry(cycle_day).or_default().push(CanteenDish {
            meal: cur_meal.clone(),
            section: cur_section.clone(),
            name,
            weight_g: parse_u32_num(&get_col(&cells, "F")),
            protein: parse_num(&get_col(&cells, "G")),
            fat: parse_num(&get_col(&cells, "H")),
            carbs: parse_num(&get_col(&cells, "I")),
            kcal: parse_num(&get_col(&cells, "J")),
            price_rub: parse_num(&get_col(&cells, "L")),
        });
    }

    if by_day.is_empty() {
        bail!("Типовое меню пусто или имеет неожиданный формат");
    }
    Ok(by_day)
}

fn get_col(cells: &[(String, String)], target: &str) -> String {
    cells
        .iter()
        .find(|(c, _)| c == target)
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(path);
        if let Err(e2) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(if e2.kind() != std::io::ErrorKind::Other { e2 } else { e });
        }
    }
    Ok(())
}

fn fetch_cached_file(
    url: &str,
    cache_path: &Path,
    max_age_secs: u64,
    force_refresh: bool,
) -> Result<(Vec<u8>, bool)> {
    let cache_fresh = !force_refresh
        && cache_path
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mt| mt.elapsed().ok())
            .map(|age| age.as_secs() < max_age_secs)
            .unwrap_or(false);

    if cache_fresh {
        if let Ok(bytes) = std::fs::read(cache_path) {
            if bytes.len() > 200 {
                return Ok((bytes, true));
            }
        }
    }

    match download_url_bytes(url) {
        Ok(bytes) if bytes.len() > 200 => {
            let _ = write_file_atomic(cache_path, &bytes);
            Ok((bytes, false))
        }
        Ok(_) => bail!("Слишком короткий ответ от {}", url),
        Err(e) => {
            if let Ok(bytes) = std::fs::read(cache_path) {
                if bytes.len() > 200 {
                    return Ok((bytes, true));
                }
            }
            Err(e)
        }
    }
}

#[cfg(not(target_os = "android"))]
fn download_url_bytes(url: &str) -> Result<Vec<u8>> {
    use std::process::Command;
    let mut cmd = if cfg!(windows) {
        Command::new("curl.exe")
    } else {
        Command::new("curl")
    };
    let max_sz = MAX_DOWNLOAD_BYTES.to_string();
    cmd.args([
        "-sSL",
        "--fail",
        "--max-time",
        "8",
        "--max-filesize",
        &max_sz,
        url,
    ]);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let out = cmd.output().with_context(|| "Не удалось запустить curl")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("curl вернул {}: {}", out.status, stderr.trim());
    }
    if out.stdout.len() as u64 > MAX_DOWNLOAD_BYTES {
        bail!("Ответ превышает лимит размера");
    }
    Ok(out.stdout)
}

#[cfg(target_os = "android")]
fn download_url_bytes(_url: &str) -> Result<Vec<u8>> {
    bail!("HTTP на Android выполняется через CanteenFetcher.kt")
}

// ============================================================================
// Pure-Rust minimal XLSX reader (ZIP Central Directory + flate2 + XML parser)
// ============================================================================

fn read_xlsx_sheet1(bytes: &[u8]) -> Result<Vec<(u32, Vec<(String, String)>)>> {
    let entries = read_zip_entries(bytes)?;
    let shared_xml = entries
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("xl/sharedStrings.xml"))
        .map(|(_, data)| String::from_utf8_lossy(data).into_owned());
    let shared = shared_xml
        .as_deref()
        .map(extract_shared_strings)
        .unwrap_or_default();

    let sheet_data = entries
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("xl/worksheets/sheet1.xml"))
        .or_else(|| {
            entries.iter().find(|(name, _)| {
                let low = name.to_ascii_lowercase();
                low.starts_with("xl/worksheets/sheet") && low.ends_with(".xml")
            })
        })
        .map(|(_, data)| data.as_slice())
        .context("В XLSX не найден лист sheet1.xml")?;

    let sheet_xml = String::from_utf8_lossy(sheet_data);
    Ok(extract_sheet_rows(&sheet_xml, &shared))
}

fn read_zip_entries(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    if bytes.len() < 22 {
        bail!("ZIP-файл слишком мал");
    }
    // Find End of Central Directory (PK\x05\x06)
    let search_start = bytes.len().saturating_sub(65557);
    let mut eocd_pos = None;
    for i in (search_start..=bytes.len() - 22).rev() {
        if bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd_pos = Some(i);
            break;
        }
    }
    let eocd = eocd_pos.context("Не найдена сигнатура ZIP EOCD")?;
    let total_entries = read_u16(bytes, eocd + 10) as usize;
    let cd_offset = read_u32(bytes, eocd + 16) as usize;

    let mut pos = cd_offset;
    let mut out = Vec::with_capacity(total_entries);

    for _ in 0..total_entries {
        if pos + 46 > bytes.len() || bytes[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let method = read_u16(bytes, pos + 10);
        let comp_size = read_u32(bytes, pos + 20) as usize;
        let name_len = read_u16(bytes, pos + 28) as usize;
        let extra_len = read_u16(bytes, pos + 30) as usize;
        let comment_len = read_u16(bytes, pos + 32) as usize;
        let local_offset = read_u32(bytes, pos + 42) as usize;

        if pos + 46 + name_len > bytes.len() {
            break;
        }
        let name = String::from_utf8_lossy(&bytes[pos + 46..pos + 46 + name_len]).into_owned();
        pos += 46 + name_len + extra_len + comment_len;

        let low = name.to_ascii_lowercase();
        let wanted = low == "xl/sharedstrings.xml"
            || (low.starts_with("xl/worksheets/sheet") && low.ends_with(".xml"));
        if !wanted {
            continue;
        }

        if local_offset + 30 > bytes.len()
            || bytes[local_offset..local_offset + 4] != [0x50, 0x4b, 0x03, 0x04]
        {
            continue;
        }
        let l_name_len = read_u16(bytes, local_offset + 26) as usize;
        let l_extra_len = read_u16(bytes, local_offset + 28) as usize;
        let data_start = local_offset + 30 + l_name_len + l_extra_len;
        let data_end = data_start.saturating_add(comp_size);
        if data_end > bytes.len() {
            continue;
        }
        let raw = &bytes[data_start..data_end];
        let decompressed = match method {
            0 => {
                if raw.len() > MAX_XML_UNCOMPRESSED_BYTES {
                    bail!("Файл {} превышает допустимый размер", name);
                }
                raw.to_vec()
            }
            8 => {
                let mut decoder = DeflateDecoder::new(raw).take((MAX_XML_UNCOMPRESSED_BYTES + 1) as u64);
                let mut buf = Vec::new();
                decoder
                    .read_to_end(&mut buf)
                    .with_context(|| format!("Ошибка распаковки {}", name))?;
                if buf.len() > MAX_XML_UNCOMPRESSED_BYTES {
                    bail!("Распакованный файл {} превышает лимит (защита от zip-bomb)", name);
                }
                buf
            }
            other => bail!("Неподдерживаемый метод сжатия ZIP: {}", other),
        };
        out.push((name, decompressed));
    }

    Ok(out)
}

fn read_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn read_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn strip_xml_comments(xml: &str) -> String {
    if !xml.contains("<!--") {
        return xml.to_string();
    }
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn strip_tag_blocks(xml: &str, tag: &str) -> String {
    let open = format!("<{}", tag);
    let close = format!("</{}>", tag);
    if !xml.contains(&open) {
        return xml.to_string();
    }
    let mut out = String::with_capacity(xml.len());
    let mut pos = 0;
    while let Some(start) = find_open_tag(xml, pos, tag) {
        out.push_str(&xml[pos..start]);
        let Some((tag_end, self_closing)) = find_tag_end(xml, start) else {
            return out;
        };
        if self_closing {
            pos = tag_end;
        } else if let Some(rel_end) = xml[tag_end..].find(&close) {
            pos = tag_end + rel_end + close.len();
        } else {
            return out;
        }
    }
    out.push_str(&xml[pos..]);
    out
}

fn decode_xml_text_or_cdata(raw: &str) -> String {
    if !raw.contains("<![CDATA[") {
        return decode_xml_entities(raw);
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<![CDATA[") {
        out.push_str(&decode_xml_entities(&rest[..start]));
        let after = &rest[start + 9..];
        if let Some(end) = after.find("]]>") {
            out.push_str(&after[..end]);
            rest = &after[end + 3..];
        } else {
            out.push_str(after);
            return out;
        }
    }
    out.push_str(&decode_xml_entities(rest));
    out
}

fn extract_shared_strings(xml: &str) -> Vec<String> {
    let clean = strip_xml_comments(xml);
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(si_start) = find_open_tag(&clean, pos, "si") {
        let Some((attrs_end, self_closing)) = find_tag_end(&clean, si_start) else {
            break;
        };
        if self_closing {
            out.push(String::new());
            pos = attrs_end;
            continue;
        }
        let Some(si_end) = clean[attrs_end..].find("</si>").map(|i| attrs_end + i) else {
            break;
        };
        let inner = &clean[attrs_end..si_end];
        out.push(collect_t_text(inner));
        pos = si_end + 5;
    }
    out
}

fn extract_sheet_rows(xml: &str, shared: &[String]) -> Vec<(u32, Vec<(String, String)>)> {
    let clean = strip_xml_comments(xml);
    let mut rows = Vec::new();
    let mut pos = 0;
    while let Some(r_start) = find_open_tag(&clean, pos, "row") {
        let Some((r_tag_end, r_self_closing)) = find_tag_end(&clean, r_start) else {
            break;
        };
        let r_attrs = &clean[r_start..r_tag_end];
        let row_num = extract_attr(r_attrs, "r")
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        if r_self_closing {
            pos = r_tag_end;
            continue;
        }
        let Some(r_end) = clean[r_tag_end..].find("</row>").map(|i| r_tag_end + i) else {
            break;
        };
        let r_inner = &clean[r_tag_end..r_end];
        let mut cells = Vec::new();
        let mut c_pos = 0;
        while let Some(c_start) = find_open_tag(r_inner, c_pos, "c") {
            let Some((c_tag_end, c_self_closing)) = find_tag_end(r_inner, c_start) else {
                break;
            };
            let c_attrs = &r_inner[c_start..c_tag_end];
            if c_self_closing {
                c_pos = c_tag_end;
                continue;
            }
            let Some(c_end) = r_inner[c_tag_end..].find("</c>").map(|i| c_tag_end + i) else {
                break;
            };
            let c_inner = &r_inner[c_tag_end..c_end];
            let cell_ref = extract_attr(c_attrs, "r").unwrap_or("");
            let col_letters: String = cell_ref
                .chars()
                .take_while(|ch| ch.is_ascii_alphabetic())
                .collect();
            let cell_type = extract_attr(c_attrs, "t").unwrap_or("");

            let val = match cell_type {
                "s" => extract_tag_text(c_inner, "v")
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .and_then(|idx| shared.get(idx))
                    .cloned()
                    .unwrap_or_default(),
                "inlineStr" => collect_t_text(c_inner),
                _ => extract_tag_text(c_inner, "v")
                    .map(|v| decode_xml_text_or_cdata(&v))
                    .unwrap_or_default(),
            };

            if !col_letters.is_empty() && !val.trim().is_empty() {
                cells.push((col_letters, val.trim().to_string()));
            }
            c_pos = c_end + 4;
        }

        if row_num > 0 && !cells.is_empty() {
            rows.push((row_num, cells));
        }
        pos = r_end + 6;
    }
    rows
}

fn find_open_tag(xml: &str, from: usize, tag: &str) -> Option<usize> {
    let needle = format!("<{}", tag);
    let mut pos = from;
    while let Some(rel) = xml[pos..].find(&needle) {
        let idx = pos + rel;
        let after = idx + needle.len();
        if let Some(ch) = xml[after..].chars().next() {
            if ch == ' ' || ch == '>' || ch == '/' || ch == '\t' || ch == '\n' || ch == '\r' {
                return Some(idx);
            }
        }
        pos = after;
    }
    None
}

fn find_tag_end(xml: &str, tag_start: usize) -> Option<(usize, bool)> {
    let mut in_quote = false;
    let mut quote_ch = '"';
    for (rel, ch) in xml[tag_start..].char_indices() {
        if in_quote {
            if ch == quote_ch {
                in_quote = false;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = true;
            quote_ch = ch;
        } else if ch == '>' {
            let abs = tag_start + rel;
            let self_closing = abs > tag_start && xml.as_bytes()[abs - 1] == b'/';
            return Some((abs + 1, self_closing));
        }
    }
    None
}

fn extract_attr<'a>(tag_slice: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag_slice.as_bytes();
    let mut i = 0;
    // Skip tag name '<tag'
    while i < bytes.len() && bytes[i] != b' ' && bytes[i] != b'\t' && bytes[i] != b'\n' && bytes[i] != b'\r' && bytes[i] != b'>' {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' || bytes[i] == b'/' {
            break;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/') {
            i += 1;
        }
        let key = &tag_slice[key_start..i];
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        let Some(&q) = bytes.get(i) else { break };
        if q != b'"' && q != b'\'' {
            continue;
        }
        let val_start = i + 1;
        let Some(rel_end) = tag_slice[val_start..].find(q as char) else {
            break;
        };
        let val_end = val_start + rel_end;
        if key == name {
            return Some(&tag_slice[val_start..val_end]);
        }
        i = val_end + 1;
    }
    None
}

fn extract_tag_text(inner: &str, tag: &str) -> Option<String> {
    let start = find_open_tag(inner, 0, tag)?;
    let (content_start, self_closing) = find_tag_end(inner, start)?;
    if self_closing {
        return Some(String::new());
    }
    let close = format!("</{}>", tag);
    let content_end = inner[content_start..].find(&close)? + content_start;
    Some(inner[content_start..content_end].to_string())
}

fn collect_t_text(inner: &str) -> String {
    let no_rph = strip_tag_blocks(inner, "rPh");
    let mut out = String::new();
    let mut pos = 0;
    while let Some(t_start) = find_open_tag(&no_rph, pos, "t") {
        let Some((c_start, self_closing)) = find_tag_end(&no_rph, t_start) else {
            break;
        };
        if self_closing {
            pos = c_start;
            continue;
        }
        let Some(c_end) = no_rph[c_start..].find("</t>").map(|i| c_start + i) else {
            break;
        };
        out.push_str(&decode_xml_text_or_cdata(&no_rph[c_start..c_end]));
        pos = c_end + 4;
    }
    out
}

fn decode_xml_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[1..semi];
            let decoded = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_weekday_extrapolation() {
        let mut cal = BTreeMap::new();
        // Dec 25 (Fri) = 5, Dec 28 (Mon) = 6, Dec 29 (Tue) = 7, Dec 30 (Wed) = 8
        cal.insert(NaiveDate::from_ymd_opt(2026, 12, 25).unwrap(), 5);
        cal.insert(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap(), 6);
        cal.insert(NaiveDate::from_ymd_opt(2026, 12, 30).unwrap(), 8);

        assert_eq!(
            predict_cycle_day(NaiveDate::from_ymd_opt(2026, 12, 25).unwrap(), &cal),
            CyclePrediction::Cycle {
                cycle_day: 5,
                extrapolated: false
            }
        );
        // Dec 31 (Thu) -> 9
        assert_eq!(
            predict_cycle_day(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(), &cal),
            CyclePrediction::Cycle {
                cycle_day: 9,
                extrapolated: true
            }
        );
        // Jan 1 (Fri) -> 10
        assert_eq!(
            predict_cycle_day(NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(), &cal),
            CyclePrediction::Cycle {
                cycle_day: 10,
                extrapolated: true
            }
        );
        // Jan 4 (Mon) -> wraps to 1 (skips Sat/Sun!)
        assert_eq!(
            predict_cycle_day(NaiveDate::from_ymd_opt(2027, 1, 4).unwrap(), &cal),
            CyclePrediction::Cycle {
                cycle_day: 1,
                extrapolated: true
            }
        );
    }

    #[test]
    fn test_parse_num_and_xml_hardening() {
        assert_eq!(parse_num("1\u{00A0}234,5"), Some(1234.5));
        assert_eq!(parse_num("200\u{202F}0"), Some(2000.0));
        assert_eq!(parse_num("NaN"), None);
        assert_eq!(parse_num("inf"), None);
        assert_eq!(parse_num("-inf"), None);

        let xml = r#"<sst><si><!-- comment --><t>Суп</t><rPh><t>IGNORED</t></rPh></si><si><t><![CDATA[Каша & Ко]]></t></si></sst>"#;
        let ss = extract_shared_strings(xml);
        assert_eq!(ss, vec!["Суп".to_string(), "Каша & Ко".to_string()]);
        assert_eq!(
            extract_attr(r#"<c x="t='s'" r="D4" t="s">"#, "t"),
            Some("s")
        );
    }

    #[test]
    #[ignore = "requires local scratch XLSX files downloaded from s2dov.edusite.ru"]
    fn test_parse_real_scratch_xlsx_exact_match() {
        let scratch = Path::new(
            r"C:\Users\admin\.gemini\antigravity\brain\b1e063f7-35c6-4f63-9581-04b0f22c139a\scratch",
        );
        let date = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        let daily = parse_daily_menu_xlsx(&std::fs::read(scratch.join("2026-12-25-sm.xlsx")).unwrap(), date).unwrap();
        let pred = predict_from_bytes(
            date,
            &std::fs::read(scratch.join("kp2026.xlsx")).unwrap(),
            &std::fs::read(scratch.join("tm2026-sm.xlsx")).unwrap(),
        )
        .unwrap();

        assert_eq!(daily.dishes.len(), 4);
        assert_eq!(pred.dishes.len(), 4);
        assert_eq!(
            pred.source,
            CanteenSource::Predicted {
                cycle_day: 5,
                extrapolated: false,
                calendar_year: Some(2026),
            }
        );

        let mut d_names: Vec<_> = daily.dishes.iter().map(|d| d.name.as_str()).collect();
        let mut p_names: Vec<_> = pred.dishes.iter().map(|d| d.name.as_str()).collect();
        d_names.sort();
        p_names.sort();
        assert_eq!(d_names, p_names);
    }
}

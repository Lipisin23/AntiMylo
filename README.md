# АнтиМыло

Парсер школьных расписаний с фотографий (в том числе кривых, засвеченных и пережатых «в шакалы» из мессенджеров) и виджет уроков на рабочий стол Android.

Основная логика написана на Rust — работает локально, без интернета и серверов, быстро переваривает таблицы даже на слабых телефонах. Для отладки парсера и вёрстки есть ПК-приложение с режимом окна «Телефон 1:1».

## Как это работает внутри

1. **CV-предобработка (`src/cv_table.rs`)** — выравнивает освещение, убирает небольшой перекос кадра, находит сетку таблицы (включая изогнутые края и объединённые по вертикали ячейки вроде экзаменов на 2–3 урока), вырезает ячейки, чистит рамки и одиночный мусор со сканера.
2. **Облегчённое распознавание (`src/parser.rs`)** — нарезанные ячейки прогоняются батчами напрямую через `RecInferenceSession` (PP-OCRv5 SVTR из `pure-onnx-ocr` на `tract-onnx`, модели в `models/`). Тяжёлый детектор текста `DBNet` вообще не загружается на обычных таблицах и включается лениво только на сбойных углах или таблицах без рамок.
3. **Постобработка (`src/parser.rs`)** — приводит классы к единому виду (`7а` → `7А`, поддерживает `1` без буквы), склеивает разорванные названия и чинит частые ошибки OCR в предметах и номерах кабинетов.

## Структура проекта

- `src/` — парсер, CV-сетка, GUI для ПК (`egui`/`eframe`) и JNI-мост для Android (`jni_bridge.rs`).
- `models/` — ONNX-модели `det` и `rec` со словарями (`~12.7 МБ`).
- `samples/` — несколько фото расписаний для локальной проверки.
- `android/` — Android-приложение на чистом Kotlin + SDK (`minSdk 26`, виджет рабочего стола).
- `run.bat` — быстрая сборка и запуск на Windows.

## Воспроизведение на ПК (Windows)

### Что понадобится

- Rust toolchain (`stable-x86_64-pc-windows-msvc`, указан в `rust-toolchain.toml`).
- Инструменты сборки MSVC C++ (Visual Studio 2022/2026 Build Tools).

### Быстрый запуск

```bat
run.bat
```

Скрипт соберёт release-бинарник `AntiMylo.exe` и запустит окно приложения.

### Сборка и CLI вручную

```bat
:: Если запускаете из обычной консоли, предварительно инициализируйте MSVC x64:
call "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat"

cargo build --release --bin antimylo
```

Готовый файл появится в `target\release\antimylo.exe`.

**Горячие клавиши и фишки GUI:**
- в шапке можно переключать **Телефон 1:1** (`420×760`, повторяет мобильный интерфейс с превью Android-виджета) и **ПК-режим** (`1020×700`);
- картинку можно выбрать через проводник, перетащить в окно или вставить из буфера обмена (`Ctrl+V` / кнопка **Вставить**);
- клик по миниатюре или кнопка **Открыть** разворачивает фото на весь экран.

**Консольные команды для проверки и отладки парсера:**

```bat
:: Распознать весь лист
target\release\antimylo.exe --parse samples\monday_23_11_2026.jpg

:: Вывести расписание конкретного класса
target\release\antimylo.exe --parse samples\monday_23_11_2026.jpg "7А"

:: Отладка CV-сетки и нарезанных ячеек
target\release\antimylo.exe --dump-cv samples\monday_23_11_2026.jpg
target\release\antimylo.exe --dump-cells samples\monday_23_11_2026.jpg
target\release\antimylo.exe --dump-ocr samples\monday_23_11_2026.jpg
```

## Сборка под Android (`arm64-v8a`)

В репозитории нет предсобранных `.so` и дублей моделей внутри `android/`, чтобы не раздувать git. Собрать APK с нуля можно так:

1. Установите Android SDK (API 35), Android NDK (проверено на `27.3.13750724`), JDK 17 и таргет Rust:
   ```bash
   rustup target add aarch64-linux-android
   cargo install cargo-ndk
   ```
2. Соберите нативную библиотеку из корня проекта:
   ```bash
   cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build --release --lib
   ```
   *(Если собираете через `cargo build --target aarch64-linux-android` без `cargo-ndk`, укажите пути к `aarch64-linux-android26-clang` и `llvm-ar` в локальном `.cargo/config.toml`.)*
3. Скопируйте папку `models/` в ресурсы Android-проекта:
   - источник: `models/` (`det/` и `rec/`)
   - назначение: `android/app/src/main/assets/models/`
4. Откройте папку `android/` в Android Studio (AGP `8.4.2`, Gradle `8.7`) или соберите через установленный Gradle:
   ```bash
   cd android
   gradle assembleRelease
   ```

В `android/app/build.gradle.kts` уже включён `useLegacyPackaging = true` и отключено сжатие `.onnx`/`.yml`, чтобы не тащить лишний вес и не грузить модели целиком в память при старте.

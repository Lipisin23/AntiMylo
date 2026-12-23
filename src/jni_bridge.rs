use crate::parser::{normalize_class_query, ScheduleParserEngine};
use jni::objects::{JClass, JString};
use jni::sys::jboolean;
use jni::EnvUnowned;
use serde_json::json;
use std::path::Path;

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_autoparserasp_NativeParser_parseScheduleJson<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    models_dir: JString<'caller>,
    image_path: JString<'caller>,
    weak_mobile: jboolean,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'_>, jni::errors::Error> {
        let models_chars = models_dir.mutf8_chars(env)?;
        let models_str = models_chars.to_str().into_owned();
        let image_chars = image_path.mutf8_chars(env)?;
        let image_str = image_chars.to_str().into_owned();
        let is_weak = weak_mobile;

        let res_json = match run_parse(&models_str, &image_str, is_weak) {
            Ok(page) => json!({
                "ok": true,
                "page": page
            })
            .to_string(),
            Err(err) => json!({
                "ok": false,
                "error": format!("{:#}", err)
            })
            .to_string(),
        };

        JString::from_str(env, res_json)
    });

    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_autoparserasp_NativeParser_normalizeClassName<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    raw_class: JString<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'_>, jni::errors::Error> {
        let raw_chars = raw_class.mutf8_chars(env)?;
        let raw = raw_chars.to_str().into_owned();
        let norm = normalize_class_query(&raw);
        JString::from_str(env, norm)
    });

    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

fn run_parse(
    models_dir: &str,
    image_path: &str,
    weak_mobile: bool,
) -> anyhow::Result<crate::parser::ParsedPage> {
    let engine = ScheduleParserEngine::load(Path::new(models_dir), weak_mobile)?;
    let page = engine.parse_image_path(Path::new(image_path))?;
    // engine drops here immediately after parsing to free model memory on low-RAM phones
    Ok(page)
}

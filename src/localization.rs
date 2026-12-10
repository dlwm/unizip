use serde::Deserialize;
use std::{collections::HashMap, env, fs, path::Path, sync::OnceLock};

#[derive(Deserialize)]
struct Catalog {
    languages: HashMap<String, String>,
    strings: HashMap<String, HashMap<String, String>>,
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let asset = include_str!("../ui/locales/catalog.js").trim();
        let json = asset
            .strip_prefix("const UNIZIP_CATALOG = ")
            .and_then(|text| text.strip_suffix(';'))
            .expect("locale catalog envelope");
        serde_json::from_str(json).expect("locale catalog JSON")
    })
}

pub fn valid_preference(language: &str) -> bool {
    language == "system" || catalog().languages.contains_key(language)
}

fn normalize(tag: &str) -> Option<&'static str> {
    let tag = tag.split(['.', '@']).next()?.to_ascii_lowercase();
    let mut parts = tag.split(['-', '_']);
    let language = parts.next()?;
    if language == "zh" {
        let mut traditional_region = false;
        for part in parts {
            match part {
                "hans" => return Some("zh-CN"),
                "hant" => return Some("zh-TW"),
                "tw" | "hk" | "mo" => traditional_region = true,
                _ => {}
            }
        }
        return Some(if traditional_region { "zh-TW" } else { "zh-CN" });
    }
    catalog()
        .languages
        .get_key_value(language)
        .map(|(code, _)| code.as_str())
}

#[cfg(target_os = "macos")]
fn os_languages() -> Vec<String> {
    std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLanguages"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .skip(1)
                .map(|line| {
                    line.trim()
                        .trim_end_matches(',')
                        .trim_matches('"')
                        .to_owned()
                })
                .filter(|tag| tag != ")" && !tag.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(windows)]
fn os_languages() -> Vec<String> {
    use windows::{
        Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME},
        core::PWSTR,
    };
    let mut count = 0;
    let mut length = 0;
    let found =
        unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut length) };
    if found.is_err() || length == 0 || length > 8192 {
        return Vec::new();
    }
    let mut buffer = vec![0u16; length as usize];
    let found = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
        )
    };
    if found.is_err() {
        return Vec::new();
    }
    buffer
        .split(|unit| *unit == 0)
        .take_while(|item| !item.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

#[cfg(not(any(target_os = "macos", windows)))]
fn os_languages() -> Vec<String> {
    Vec::new()
}

pub fn system_language() -> &'static str {
    static LANGUAGE: OnceLock<&'static str> = OnceLock::new();
    LANGUAGE.get_or_init(|| {
        let messages = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|key| env::var(key).ok().filter(|value| !value.is_empty()));
        let languages = env::var("LANGUAGE").unwrap_or_default();
        os_languages()
            .iter()
            .map(String::as_str)
            .chain(
                languages
                    .split(':')
                    .filter(|_| !matches!(messages.as_deref(), Some("C" | "POSIX"))),
            )
            .chain(messages.as_deref())
            .find_map(normalize)
            .unwrap_or("en")
    })
}

#[cfg(any(windows, all(feature = "desktop", target_os = "macos")))]
fn shell_config() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    #[cfg(target_os = "macos")]
    let root = PathBuf::from(env::var_os("HOME")?).join("Library/Application Support");
    #[cfg(windows)]
    let root = PathBuf::from(env::var_os("APPDATA")?);
    Some(root.join("app.unizip.desktop"))
}

pub fn preference(config: Option<&Path>) -> String {
    config
        .and_then(|dir| fs::read_to_string(dir.join("interface-language")).ok())
        .map(|language| language.trim().to_owned())
        .filter(|language| valid_preference(language))
        .unwrap_or_else(|| "system".into())
}

#[cfg(any(feature = "desktop", test))]
pub fn save_preference(config: &Path, language: &str) -> std::io::Result<()> {
    use std::io::{self, Write};
    if !valid_preference(language) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported interface language",
        ));
    }
    fs::create_dir_all(config)?;
    let mut file = tempfile::NamedTempFile::new_in(config)?;
    writeln!(file, "{language}")?;
    file.persist(config.join("interface-language"))?;
    Ok(())
}

#[cfg(feature = "desktop")]
pub fn window_script(config: Option<&Path>) -> String {
    let language = serde_json::to_string(&preference(config)).expect("locale JSON");
    let system = serde_json::to_string(system_language()).expect("locale JSON");
    format!(
        "window.__UNIZIP_INTERFACE_LANGUAGE__ = {language}; window.__UNIZIP_SYSTEM_LANGUAGE__ = {system};"
    )
}

#[cfg(target_os = "macos")]
pub fn supported_languages() -> impl Iterator<Item = &'static str> {
    catalog().languages.keys().map(String::as_str)
}

pub fn text_for<'a>(language: &str, source: &'a str) -> &'a str {
    let language = normalize(language).unwrap_or_else(system_language);
    if language == "zh-CN" {
        return source;
    }
    catalog()
        .strings
        .get(language)
        .and_then(|strings| strings.get(source))
        .or_else(|| catalog().strings.get("en")?.get(source))
        .map_or(source, String::as_str)
}

#[cfg(any(windows, all(feature = "desktop", target_os = "macos")))]
pub fn shell_language() -> &'static str {
    static LANGUAGE: OnceLock<&'static str> = OnceLock::new();
    LANGUAGE.get_or_init(|| {
        normalize(&preference(shell_config().as_deref())).unwrap_or_else(system_language)
    })
}

#[cfg(any(windows, all(feature = "desktop", target_os = "macos")))]
pub fn text(source: &str) -> &str {
    text_for(shell_language(), source)
}

#[cfg(any(windows, all(feature = "desktop", target_os = "macos")))]
pub fn format(source: &str, values: &[(&str, &str)]) -> String {
    let mut output = String::new();
    let mut rest = text(source);
    while let Some((prefix, tail)) = rest.split_once('{') {
        let Some((name, remaining)) = tail.split_once('}') else {
            break;
        };
        output.push_str(prefix);
        if let Some((_, value)) = values.iter().find(|(key, _)| *key == name) {
            output.push_str(value);
        } else {
            output.push('{');
            output.push_str(name);
            output.push('}');
        }
        rest = remaining;
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_valid_language_and_falls_back_for_unknown_preferences() {
        let config = tempfile::tempdir().unwrap();
        assert_eq!(preference(Some(config.path())), "system");
        save_preference(config.path(), "ja").unwrap();
        save_preference(config.path(), "ar").unwrap();
        assert_eq!(preference(Some(config.path())), "ar");
        assert!(save_preference(config.path(), "../de").is_err());
        assert_eq!(preference(Some(config.path())), "ar");
        fs::write(config.path().join("interface-language"), "unsupported").unwrap();
        assert_eq!(preference(Some(config.path())), "system");
    }

    #[test]
    fn normalizes_regional_and_script_variants() {
        assert_eq!(normalize("zh_HK.UTF-8"), Some("zh-TW"));
        assert_eq!(normalize("zh-Hans-TW"), Some("zh-CN"));
        assert_eq!(normalize("pt-BR"), Some("pt"));
        assert_eq!(normalize("sv-SE"), None);
        assert_eq!(text_for("de", "解压到当前文件夹"), "Hier entpacken");
    }
}

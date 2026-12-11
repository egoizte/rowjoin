//! Appearance themes from TOML files.
//!
//! Built-in themes (`assets/themes/*.toml`) are compiled into the program. Custom themes go in the `themes` folder
//! next to the settings (on Windows `%APPDATA%\RowJoin\themes`) and appear in the "Theme" window.
//! The format is described in the README, "Themes" section.

use super::theme::{Palette, ThemeColors};
use egui::Color32;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Default theme. Its colors fill in whatever is missing from any other theme.
pub const STANDARD: &str = "Standard";

/// Built-in themes in list order, the first is the standard one.
const BUILTIN: [&str; 7] = [
    include_str!("../../assets/themes/standard.toml"),
    include_str!("../../assets/themes/atom-one.toml"),
    include_str!("../../assets/themes/catppuccin.toml"),
    include_str!("../../assets/themes/gruvbox.toml"),
    include_str!("../../assets/themes/nord.toml"),
    include_str!("../../assets/themes/rose-pine.toml"),
    include_str!("../../assets/themes/tokyo-night.toml"),
];

/// User themes folder.
pub fn user_dir() -> Option<PathBuf> {
    crate::config::config_path().and_then(|p| p.parent().map(|d| d.join("themes")))
}

/// Light or dark variant from a theme file: only the colors defined in it.
#[derive(Clone, Default)]
struct Variant {
    label: Option<String>,
    colors: Vec<(&'static str, Color32)>,
    arrays: Vec<(&'static str, [Color32; 7])>,
}

impl Variant {
    fn apply_to(&self, p: &mut Palette) {
        for &(key, c) in &self.colors {
            if let Some(slot) = p.color_mut(key) {
                *slot = c;
            }
        }
        for &(key, a) in &self.arrays {
            if let Some(slot) = p.colors_mut(key) {
                *slot = a;
            }
        }
    }

    /// Keys missing from this variant.
    #[cfg(test)]
    fn missing(&self) -> Vec<&'static str> {
        let set = |k: &str| self.colors.iter().any(|(c, _)| *c == k) || self.arrays.iter().any(|(a, _)| *a == k);
        Palette::COLOR_KEYS.iter().chain(Palette::ARRAY_KEYS.iter()).copied().filter(|k| !set(k)).collect()
    }
}

struct ThemeFile {
    name: String,
    label: Option<String>,
    extends: Option<String>,
    light: Variant,
    dark: Variant,
}

/// Parses a theme file. An error means the file is unusable; warnings are keys that were skipped.
fn parse(text: &str) -> Result<(ThemeFile, Vec<String>), String> {
    let table: toml::Table = toml::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string().trim().to_string())?;
    let mut warnings = Vec::new();
    let mut file = ThemeFile { name: String::new(), label: None, extends: None, light: Variant::default(), dark: Variant::default() };
    for (key, value) in &table {
        let key = key.as_str();
        let res = match key {
            "name" | "label" | "extends" => text_value(value).map(|s| match key {
                "name" => file.name = s.unwrap_or_default(),
                "label" => file.label = s,
                _ => file.extends = s,
            }),
            "light" | "dark" => match value.as_table() {
                Some(t) => {
                    let v = parse_variant(key, t, &mut warnings);
                    if key == "light" {
                        file.light = v
                    } else {
                        file.dark = v
                    }
                    Ok(())
                }
                None => Err(t!("theme-file-need-section", key = key)),
            },
            _ => Err(t!("theme-file-unknown-key")),
        };
        if let Err(msg) = res {
            warnings.push(format!("{key}: {msg}"));
        }
    }
    if file.name.is_empty() {
        return Err(t!("theme-file-no-name"));
    }
    Ok((file, warnings))
}

/// String without surrounding whitespace; empty means `None`.
fn text_value(value: &toml::Value) -> Result<Option<String>, String> {
    let s = value.as_str().ok_or_else(|| t!("theme-file-need-string"))?.trim();
    Ok((!s.is_empty()).then(|| s.to_string()))
}

fn parse_variant(section: &str, t: &toml::Table, warnings: &mut Vec<String>) -> Variant {
    let mut v = Variant::default();
    for (key, value) in t {
        let key = key.as_str();
        let res = if key == "label" {
            text_value(value).map(|s| v.label = s)
        } else if let Some(k) = Palette::COLOR_KEYS.iter().copied().find(|k| *k == key) {
            value.as_str().and_then(parse_color).map(|c| v.colors.push((k, c))).ok_or_else(|| t!("theme-file-need-color", value = value.to_string()))
        } else if let Some(k) = Palette::ARRAY_KEYS.iter().copied().find(|k| *k == key) {
            let list = value.as_array().and_then(|a| a.iter().map(|c| c.as_str().and_then(parse_color)).collect::<Option<Vec<_>>>());
            list.and_then(|l| <[Color32; 7]>::try_from(l).ok()).map(|a| v.arrays.push((k, a))).ok_or_else(|| t!("theme-file-need-colors"))
        } else {
            Err(t!("theme-file-unknown-key"))
        };
        if let Err(msg) = res {
            warnings.push(format!("[{section}] {key}: {msg}"));
        }
    }
    v
}

/// `#rrggbb` or `#rrggbbaa` (alpha is not premultiplied, as in CSS).
fn parse_color(s: &str) -> Option<Color32> {
    let hex = s.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    match hex.len() {
        6 => Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color32::from_rgba_unmultiplied(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
        _ => None,
    }
}

fn format_color(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
}

fn builtin_file(text: &str) -> ThemeFile {
    parse(text).expect("built-in theme must parse").0
}

/// Complete standard theme: the colors of other themes are layered onto it.
pub fn standard() -> &'static ThemeColors {
    static COLORS: OnceLock<ThemeColors> = OnceLock::new();
    COLORS.get_or_init(|| {
        let f = builtin_file(BUILTIN[0]);
        let palette = |v: &Variant, dark| {
            let mut p = Palette { dark, ..Default::default() };
            v.apply_to(&mut p);
            p
        };
        ThemeColors { light: palette(&f.light, false), dark: palette(&f.dark, true) }
    })
}

/// Theme colors: the standard ones, then the colors of the `extends` chain, and last its own.
fn resolve(file: &ThemeFile, by_name: &HashMap<&str, &ThemeFile>) -> ThemeColors {
    let mut chain = vec![file];
    let mut seen = HashSet::from([file.name.as_str()]);
    let mut next = file.extends.as_deref().unwrap_or(STANDARD);
    while seen.insert(next)
        && let Some(&f) = by_name.get(next)
    {
        chain.push(f);
        next = f.extends.as_deref().unwrap_or(STANDARD);
    }
    let mut colors = *standard();
    for f in chain.iter().rev() {
        f.light.apply_to(&mut colors.light);
        f.dark.apply_to(&mut colors.dark);
    }
    colors
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `*.toml` files of a folder in alphabetical order; no folder means no files.
fn theme_paths(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml")))
        .collect();
    paths.sort();
    paths
}

/// Theme for the list in the "Theme" window and for `theme::apply`.
#[derive(Clone, Debug)]
pub struct ThemeInfo {
    /// The theme is stored in settings under this name
    pub name: String,
    /// Name from the file (`label`, otherwise `name`); for display see [`ThemeInfo::title`]
    pub label: String,
    /// The light and dark variants' own names (for Catppuccin, Latte and Frappé)
    pub light_label: Option<String>,
    pub dark_label: Option<String>,
    pub colors: ThemeColors,
    /// Theme file; `None` for built-in ones
    pub path: Option<PathBuf>,
}

impl ThemeInfo {
    /// Name in the theme list. The built-in standard theme is labeled in the interface language,
    /// other names are proper nouns (Catppuccin, Nord) or set by the theme's author.
    pub fn title(&self) -> String {
        if self.path.is_none() && self.name == STANDARD { t!("theme-standard") } else { self.label.clone() }
    }
}

/// All available themes: built-in first, then custom ones alphabetically.
pub struct Themes {
    list: Vec<ThemeInfo>,
    /// What is wrong with the theme files — shown in the "Theme" window
    pub problems: Vec<String>,
}

impl Themes {
    /// Built-in themes only, without reading the disk.
    pub fn builtin() -> Self {
        Self::load_from(None)
    }

    /// Built-in themes and themes from the user folder.
    pub fn load() -> Self {
        Self::load_from(user_dir().as_deref())
    }

    pub fn load_from(dir: Option<&Path>) -> Self {
        let mut problems = Vec::new();
        let mut files: Vec<(ThemeFile, Option<PathBuf>)> = BUILTIN.iter().map(|text| (builtin_file(text), None)).collect();
        let builtin_count = files.len();
        for path in dir.map(theme_paths).unwrap_or_default() {
            let fname = file_name(&path);
            let parsed = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| parse(&text));
            let (file, warnings) = match parsed {
                Ok(r) => r,
                Err(e) => {
                    problems.push(format!("{fname}: {e}"));
                    continue;
                }
            };
            problems.extend(warnings.into_iter().map(|w| format!("{fname}: {w}")));
            match files.iter().position(|(f, _)| f.name == file.name) {
                // a custom theme with a built-in theme's name replaces it
                Some(i) if files[i].1.is_none() => files[i] = (file, Some(path)),
                Some(i) => {
                    let first = files[i].1.as_deref().map(file_name).unwrap_or_default();
                    problems.push(t!("theme-file-duplicate", file = fname.as_str(), name = file.name.as_str(), first = first));
                }
                None => files.push((file, Some(path))),
            }
        }
        let by_name: HashMap<&str, &ThemeFile> = files.iter().map(|(f, _)| (f.name.as_str(), f)).collect();
        for (f, path) in &files {
            if let (Some(base), Some(path)) = (&f.extends, path)
                && !by_name.contains_key(base.as_str())
            {
                problems.push(t!("theme-file-no-base", file = file_name(path), base = base.as_str()));
            }
        }
        let mut list: Vec<ThemeInfo> = files
            .iter()
            .map(|(f, path)| ThemeInfo {
                name: f.name.clone(),
                label: f.label.clone().unwrap_or_else(|| f.name.clone()),
                light_label: f.light.label.clone(),
                dark_label: f.dark.label.clone(),
                colors: resolve(f, &by_name),
                path: path.clone(),
            })
            .collect();
        list[builtin_count..].sort_by_key(|t| t.label.to_lowercase());
        Self { list, problems }
    }

    pub fn list(&self) -> &[ThemeInfo] {
        &self.list
    }

    pub fn find(&self, name: &str) -> Option<&ThemeInfo> {
        self.list.iter().find(|t| t.name == name)
    }

    /// Theme by name from settings; an unknown name (deleted file, theme from a newer version) means the standard one.
    pub fn get(&self, name: &str) -> &ThemeInfo {
        self.find(name).or_else(|| self.find(STANDARD)).unwrap_or(&self.list[0])
    }

    /// Writes a theme with all keys to a new file in `dir` — a starting point for a custom theme.
    /// The copy's name matches no theme and the file never overwrites an existing one.
    /// Returns the new theme's name and the file path.
    pub fn write_copy(&self, theme: &ThemeInfo, dir: &Path) -> Result<(String, PathBuf), String> {
        let (name, path) = (1..)
            .map(|n| {
                let name = if n == 1 { t!("theme-copy-name", label = theme.title()) } else { t!("theme-copy-name-n", label = theme.title(), n = n) };
                let path = dir.join(format!("{}.toml", crate::export::file_stem(&name)));
                (name, path)
            })
            .find(|(name, path)| self.find(name).is_none() && !path.exists())
            .expect("the series of names is infinite");
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        std::fs::write(&path, to_toml(&name, theme)).map_err(|e| e.to_string())?;
        Ok((name, path))
    }
}

/// Theme file with all keys.
fn to_toml(name: &str, t: &ThemeInfo) -> String {
    let quote = |s: &str| toml::Value::String(s.to_string()).to_string();
    let mut out = String::new();
    let _ = writeln!(out, "{}", t!("theme-file-header"));
    let _ = writeln!(out, "{}", t!("theme-file-header-hint"));
    let _ = writeln!(out, "\nname = {}", quote(name));
    for (section, label, p) in [("light", &t.light_label, &t.colors.light), ("dark", &t.dark_label, &t.colors.dark)] {
        let _ = writeln!(out, "\n[{section}]");
        if let Some(l) = label {
            let _ = writeln!(out, "label = {}", quote(l));
        }
        for key in Palette::COLOR_KEYS {
            let _ = writeln!(out, "{key} = \"{}\"", format_color(p.color(key).unwrap_or_default()));
        }
        for key in Palette::ARRAY_KEYS {
            let list = p.colors(key).unwrap_or_default().map(|c| format!("\"{}\"", format_color(c)));
            let _ = writeln!(out, "{key} = [{}]", list.join(", "));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Folder with theme files for a test; removed at the end.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("rowjoin-themes-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            for (f, text) in files {
                std::fs::write(dir.join(f), text).unwrap();
            }
            Dir(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn names(t: &Themes) -> Vec<&str> {
        t.list().iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn builtin_themes_are_complete_and_clean() {
        for text in BUILTIN {
            let (f, warnings) = parse(text).unwrap();
            assert!(warnings.is_empty(), "{}: {warnings:?}", f.name);
            assert!(f.light.missing().is_empty(), "{} [light]: missing {:?}", f.name, f.light.missing());
            assert!(f.dark.missing().is_empty(), "{} [dark]: missing {:?}", f.name, f.dark.missing());
        }
        let t = Themes::builtin();
        assert_eq!(names(&t), [STANDARD, "AtomOne", "Catppuccin", "Gruvbox", "Nord", "RosePine", "TokyoNight"]);
        assert!(t.problems.is_empty());
        let titles: Vec<String> = t.list().iter().map(ThemeInfo::title).collect();
        assert_eq!(titles, ["Стандартная", "Atom One", "Catppuccin", "Gruvbox", "Nord", "Rosé Pine", "Tokyo Night"]);
        let variants: Vec<_> = t.list().iter().map(|t| (t.light_label.as_deref(), t.dark_label.as_deref())).collect();
        assert_eq!(
            variants,
            [
                (None, None),
                (Some("One Light"), Some("One Dark")),
                (Some("Latte"), Some("Frappé")),
                (None, None),
                (None, None),
                (Some("Dawn"), None),
                (Some("Day"), Some("Night"))
            ]
        );
        for t in t.list() {
            assert!(!t.colors.light.dark && t.colors.dark.dark, "{}", t.name);
        }
        // built-in themes don't share a variant with each other
        let editors: HashSet<_> = t.list().iter().flat_map(|t| [t.colors.light.editor, t.colors.dark.editor]).collect();
        assert_eq!(editors.len(), 2 * BUILTIN.len());
    }

    #[test]
    fn colors_parse_and_print() {
        assert_eq!(parse_color("#3574f0"), Some(Color32::from_rgb(0x35, 0x74, 0xf0)));
        assert_eq!(parse_color(" #3574F0 "), Some(Color32::from_rgb(0x35, 0x74, 0xf0)));
        assert_eq!(parse_color("#00000000"), Some(Color32::TRANSPARENT));
        for bad in ["3574f0", "#3574f", "#3574f0f", "#зеленый", "#ggggggg", ""] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
        assert_eq!(format_color(Color32::from_rgb(0x35, 0x74, 0xf0)), "#3574f0");
        assert_eq!(format_color(Color32::TRANSPARENT), "#00000000");
    }

    #[test]
    fn missing_colors_come_from_standard_or_from_extends() {
        let dir = Dir::new(
            "inherit",
            &[
                ("night.toml", "name = \"Night\"\nlabel = \"Ночь\"\n[dark]\nlabel = \"Полночь\"\neditor = \"#000000\"\n"),
                ("mocha.toml", "name = \"Mocha\"\nextends = \"Catppuccin\"\n[dark]\neditor = \"#1e1e2e\"\n"),
            ],
        );
        let t = Themes::load_from(Some(&dir.0));
        assert!(t.problems.is_empty(), "{:?}", t.problems);
        // custom themes after the built-in ones, alphabetically by name
        assert_eq!(names(&t)[BUILTIN.len()..], ["Mocha", "Night"]);
        let (base, cat) = (t.get(STANDARD).colors, t.get("Catppuccin").colors);

        let night = t.get("Night");
        assert_eq!((night.label.as_str(), night.light_label.as_deref(), night.dark_label.as_deref()), ("Ночь", None, Some("Полночь")));
        assert_eq!(night.colors.dark.editor, Color32::BLACK);
        assert_eq!(night.colors.dark.kw, base.dark.kw);
        assert_eq!(night.colors.light, base.light, "the file has no light variant, so it is the standard one");

        let mocha = t.get("Mocha").colors;
        assert_eq!(mocha.dark.editor, Color32::from_rgb(0x1e, 0x1e, 0x2e));
        assert_eq!(mocha.dark.kw, cat.dark.kw);
        assert_eq!(mocha.light, cat.light);
        assert_eq!(t.get("Mocha").dark_label, None, "variant names are not inherited");
    }

    #[test]
    fn user_theme_replaces_builtin_with_the_same_name() {
        let dir = Dir::new("override", &[("my-standard.toml", "name = \"Standard\"\n[light]\naccent = \"#ff0000\"\n")]);
        let t = Themes::load_from(Some(&dir.0));
        assert!(t.problems.is_empty(), "{:?}", t.problems);
        assert_eq!(names(&t), names(&Themes::builtin()));
        let s = t.get(STANDARD);
        assert_eq!(s.colors.light.accent, Color32::RED);
        assert_eq!(s.colors.light.editor, standard().light.editor, "the rest comes from the built-in one");
        assert_eq!(s.label, STANDARD, "the name comes from the file");
        assert!(s.path.is_some());
    }

    #[test]
    fn broken_files_are_reported_and_do_not_hide_others() {
        let dir = Dir::new(
            "broken",
            &[
                ("a-syntax.toml", "name = \"A\"\n[light\n"),
                ("b-noname.toml", "[light]\neditor = \"#000000\"\n"),
                ("c-values.toml", "name = \"C\"\npanell = \"#000000\"\n[light]\neditor = \"black\"\nkw = \"#123456\"\nconn_tint = [\"#000000\"]\n"),
                ("d-dup.toml", "name = \"C\"\n"),
                ("e-extends.toml", "name = \"E\"\nextends = \"Solarized\"\n"),
                ("notes.txt", "не тема"),
            ],
        );
        let t = Themes::load_from(Some(&dir.0));
        assert_eq!(names(&t)[BUILTIN.len()..], ["C", "E"]);
        let has = |file: &str, text: &str| t.problems.iter().any(|p| p.starts_with(file) && p.contains(text));
        assert!(has("a-syntax.toml", "line 2"), "{:?}", t.problems);
        assert!(has("b-noname.toml", "name"), "{:?}", t.problems);
        assert!(has("c-values.toml", "panell: неизвестный ключ"), "{:?}", t.problems);
        assert!(has("c-values.toml", "[light] editor: нужен цвет"), "{:?}", t.problems);
        assert!(has("c-values.toml", "[light] conn_tint: нужен список из 7"), "{:?}", t.problems);
        assert!(has("d-dup.toml", "уже есть в c-values.toml"), "{:?}", t.problems);
        assert!(has("e-extends.toml", "«Solarized» нет"), "{:?}", t.problems);
        assert_eq!(t.problems.len(), 7, "{:?}", t.problems);
        // bad values are skipped, good ones applied
        let c = t.get("C").colors.light;
        assert_eq!(c.editor, standard().light.editor);
        assert_eq!(c.kw, Color32::from_rgb(0x12, 0x34, 0x56));
        assert_eq!(c.conn_tint, standard().light.conn_tint);
    }

    #[test]
    fn unknown_name_and_extends_cycle_fall_back_to_standard() {
        let dir = Dir::new(
            "cycle",
            &[
                ("x.toml", "name = \"X\"\nextends = \"Y\"\n[light]\nkw = \"#000001\"\n"),
                ("y.toml", "name = \"Y\"\nextends = \"X\"\n[light]\nkw = \"#000002\"\neditor = \"#000003\"\n"),
            ],
        );
        let t = Themes::load_from(Some(&dir.0));
        assert!(t.problems.is_empty(), "{:?}", t.problems);
        let x = t.get("X").colors.light;
        assert_eq!((x.kw, x.editor), (Color32::from_rgb(0, 0, 1), Color32::from_rgb(0, 0, 3)));
        assert_eq!(t.get("Solarized").name, STANDARD);
        assert_eq!(t.get("").name, STANDARD);
    }

    #[test]
    fn copy_of_a_theme_is_a_complete_file_with_a_new_name() {
        let dir = Dir::new("copy", &[]);
        let t = Themes::builtin();
        let cat = t.get("Catppuccin");
        let (name, path) = t.write_copy(cat, &dir.0).unwrap();
        assert_eq!(name, "Catppuccin (копия)");
        assert_eq!(file_name(&path), "Catppuccin (копия).toml");
        let (f, warnings) = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(f.light.missing().is_empty() && f.dark.missing().is_empty());

        let t = Themes::load_from(Some(&dir.0));
        let copy = t.get("Catppuccin (копия)");
        assert_eq!(copy.colors, cat.colors);
        assert_eq!(copy.dark_label.as_deref(), Some("Frappé"));
        let (_, second) = t.write_copy(t.get("Catppuccin"), &dir.0).unwrap();
        assert_eq!(file_name(&second), "Catppuccin (копия 2).toml");
    }
}

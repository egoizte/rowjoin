//! Interface translations in Fluent (<https://projectfluent.org>).
//!
//! Built-in languages are `assets/locales/<code>.ftl`, embedded in the program. Custom translations go in the `locales`
//! folder next to the settings (on Windows, `%APPDATA%\RowJoin\locales\<code>.ftl`) and appear in the settings.
//! Whatever is missing in the selected language is taken from English. In code, a string is obtained with the [`t!`](crate::t) macro.

use fluent_bundle::FluentResource;
use fluent_bundle::concurrent::FluentBundle;
pub use fluent_bundle::{FluentArgs, FluentValue};
use fluent_syntax::ast;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, RwLock};
use unic_langid::LanguageIdentifier;

/// A UI string in the current language.
///
/// `t!("key")` is a plain string, `t!("key", n = rows, table = name)` takes parameters. Parameters are
/// strings or numbers (numbers select the plural form). Tests check keys and parameters against
/// the `assets/locales/*.ftl` files.
#[macro_export]
macro_rules! t {
    ($id:literal $(,)?) => {
        $crate::i18n::tr($id, None)
    };
    ($id:literal, $($name:ident = $val:expr),+ $(,)?) => {{
        let mut args = $crate::i18n::FluentArgs::new();
        $(args.set(stringify!($name), $crate::i18n::FluentValue::from($val));)+
        $crate::i18n::tr($id, Some(&args))
    }};
}

/// A parameterless string as `&'static str`, for places that need exactly that (for example, `Editing::ReadOnly`).
/// Each language/key pair is allocated once and lives until the end of the program.
#[macro_export]
macro_rules! t_static {
    ($id:literal $(,)?) => {
        $crate::i18n::tr_static($id)
    };
}

/// The language strings missing in the selected one are taken from. It is complete; tests verify that.
pub const FALLBACK: &str = "en";

/// The language used until `activate` is called (in tests), so their results do not depend on the system language.
const DEFAULT: &str = "ru";

/// Built-in translations: language code and file.
const BUILTIN: [(&str, &str); 2] = [("en", include_str!("../assets/locales/en.ftl")), ("ru", include_str!("../assets/locales/ru.ftl"))];

/// The folder with user translations.
pub fn user_dir() -> Option<PathBuf> {
    crate::config::config_path().and_then(|p| p.parent().map(|d| d.join("locales")))
}

/// The system language, for example `ru-RU`.
pub fn system_language() -> Option<String> {
    sys_locale::get_locale()
}

/// A language for the list in the settings.
#[derive(Clone)]
pub struct Language {
    /// Language code, the translation file name: `en`, `ru`, `pt-BR`
    pub code: String,
    /// The native name from the translation (`language-name`)
    pub name: String,
    /// The share of English translation strings present in this one (0…1)
    pub coverage: f32,
    /// A file from the user folder; for a built-in language, if present, it replaces individual strings
    pub path: Option<PathBuf>,
    resources: Vec<Arc<FluentResource>>,
}

/// All available languages: built-in ones first, then custom ones by name.
pub struct Languages {
    list: Vec<Language>,
    /// What is wrong with the translation files; shown in the settings
    pub problems: Vec<String>,
}

impl Languages {
    /// Built-in languages only, without reading the disk.
    pub fn builtin() -> Self {
        Self::load_from(None)
    }

    /// Built-in languages and translations from the user folder.
    pub fn load() -> Self {
        Self::load_from(user_dir().as_deref())
    }

    pub fn load_from(dir: Option<&Path>) -> Self {
        let mut problems = Vec::new();
        let mut list: Vec<Language> = BUILTIN
            .iter()
            .map(|(code, text)| {
                let res = FluentResource::try_new(text.to_string()).unwrap_or_else(|(_, e)| panic!("{code}.ftl: {e:?}"));
                Language {
                    code: code.to_string(),
                    name: message_text(&res, "language-name").unwrap_or_else(|| code.to_string()),
                    coverage: 1.0,
                    path: None,
                    resources: vec![Arc::new(res)],
                }
            })
            .collect();
        let builtin_count = list.len();
        for path in ftl_paths(dir) {
            let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let Ok(id) = stem.parse::<LanguageIdentifier>() else {
                problems.push(crate::t!("lang-problem-file-name", file = file.as_str()));
                continue;
            };
            let code = id.to_string();
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t.trim_start_matches('\u{feff}').to_string(),
                Err(e) => {
                    problems.push(crate::t!("lang-problem-read", file = file.as_str(), error = e.to_string()));
                    continue;
                }
            };
            let res = match FluentResource::try_new(text.clone()) {
                Ok(r) => r,
                Err((r, errors)) => {
                    for e in &errors {
                        let line = text[..e.pos.start.min(text.len())].matches('\n').count() + 1;
                        problems.push(crate::t!("lang-problem-syntax", file = file.as_str(), line = line, error = e.kind.to_string()));
                    }
                    r
                }
            };
            let name = message_text(&res, "language-name");
            match list.iter_mut().find(|l| l.code.eq_ignore_ascii_case(&code)) {
                Some(l) if l.path.is_some() => {
                    let first = l.path.as_deref().and_then(Path::file_name).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                    problems.push(crate::t!("lang-problem-duplicate", file = file.as_str(), first = first));
                }
                // a custom file for a built-in language replaces individual strings in it
                Some(l) => {
                    l.resources.push(Arc::new(res));
                    l.path = Some(path);
                    if let Some(name) = name {
                        l.name = name;
                    }
                }
                None => {
                    if name.is_none() {
                        problems.push(crate::t!("lang-problem-no-name", file = file.as_str()));
                    }
                    let name = name.unwrap_or_else(|| code.clone());
                    list.push(Language { code, name, coverage: 0.0, path: Some(path), resources: vec![Arc::new(res)] });
                }
            }
        }
        let reference = message_ids(&list[0].resources);
        for l in &mut list[builtin_count..] {
            let have = message_ids(&l.resources);
            l.coverage = reference.intersection(&have).count() as f32 / reference.len().max(1) as f32;
        }
        list[builtin_count..].sort_by_key(|l| l.name.to_lowercase());
        Self { list, problems }
    }

    pub fn list(&self) -> &[Language] {
        &self.list
    }

    pub fn find(&self, code: &str) -> Option<&Language> {
        self.list.iter().find(|l| l.code.eq_ignore_ascii_case(code))
    }

    /// The language from the setting; `None` means the system language. If no suitable translation exists, English.
    pub fn pick(&self, setting: Option<&str>) -> &Language {
        setting
            .and_then(|s| self.best_match(s))
            .or_else(|| system_language().and_then(|s| self.best_match(&s)))
            .or_else(|| self.find(FALLBACK))
            .unwrap_or(&self.list[0])
    }

    /// An exact code match, otherwise the same primary language (`ru-RU` → `ru`, `pt` → `pt-BR`).
    fn best_match(&self, want: &str) -> Option<&Language> {
        let want_id: LanguageIdentifier = want.parse().ok()?;
        self.find(&want_id.to_string())
            .or_else(|| self.list.iter().find(|l| l.code.parse::<LanguageIdentifier>().is_ok_and(|id| id.language == want_id.language)))
    }

    /// Make the language current: from now on `t!` takes strings from it, and missing ones from English.
    pub fn activate(&self, lang: &Language) {
        let fallback = self.find(FALLBACK).unwrap_or(&self.list[0]);
        let t = Arc::new(Translator::new(lang, fallback));
        if let Ok(mut cur) = CURRENT.write() {
            *cur = Some(t);
        }
    }
}

/// The translation strings are currently taken from: the selected language, then the fallback.
struct Translator {
    code: String,
    bundles: Vec<FluentBundle<Arc<FluentResource>>>,
}

impl Translator {
    fn new(lang: &Language, fallback: &Language) -> Self {
        let mut bundles = vec![bundle(lang)];
        if lang.code != fallback.code {
            bundles.push(bundle(fallback));
        }
        Self { code: lang.code.clone(), bundles }
    }

    fn format(&self, id: &str, args: Option<&FluentArgs>) -> Option<String> {
        self.bundles.iter().find_map(|b| {
            let pattern = b.get_message(id)?.value()?;
            let mut errors = Vec::new();
            let text = b.format_pattern(pattern, args, &mut errors).into_owned();
            #[cfg(debug_assertions)]
            if !errors.is_empty() {
                eprintln!("i18n: {id}: {errors:?}");
            }
            Some(text)
        })
    }
}

fn bundle(lang: &Language) -> FluentBundle<Arc<FluentResource>> {
    let id: LanguageIdentifier = lang.code.parse().unwrap_or_default();
    let mut b = FluentBundle::new_concurrent(vec![id]);
    // no invisible isolating characters around parameters: UI fonts do not render them
    b.set_use_isolating(false);
    for r in &lang.resources {
        b.add_resource_overriding(r.clone());
    }
    b
}

static CURRENT: RwLock<Option<Arc<Translator>>> = RwLock::new(None);

static DEFAULT_TRANSLATOR: LazyLock<Arc<Translator>> = LazyLock::new(|| {
    let all = Languages::builtin();
    let lang = all.find(DEFAULT).expect("built-in default language");
    Arc::new(Translator::new(lang, all.find(FALLBACK).expect("built-in fallback language")))
});

fn current() -> Arc<Translator> {
    CURRENT.read().ok().and_then(|c| c.clone()).unwrap_or_else(|| DEFAULT_TRANSLATOR.clone())
}

/// The code of the current language.
pub fn current_code() -> String {
    current().code.clone()
}

/// A string by key in the current language (usually called via `t!`). An unknown key is returned as is.
pub fn tr(id: &str, args: Option<&FluentArgs>) -> String {
    current().format(id, args).unwrap_or_else(|| id.to_string())
}

/// A string by key in the current language with program lifetime (usually via `t_static!`).
pub fn tr_static(id: &'static str) -> &'static str {
    static CACHE: LazyLock<std::sync::Mutex<std::collections::HashMap<(String, &'static str), &'static str>>> = LazyLock::new(Default::default);
    let code = current_code();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.entry((code, id)).or_insert_with(|| Box::leak(tr(id, None).into_boxed_str()))
}

/// The text of a plain message directly from a resource (without parameters), for example `language-name`.
fn message_text(res: &FluentResource, id: &str) -> Option<String> {
    res.entries().find_map(|e| match e {
        ast::Entry::Message(m) if m.id.name == id => {
            let text: String = m
                .value
                .as_ref()?
                .elements
                .iter()
                .map(|el| match el {
                    ast::PatternElement::TextElement { value } => *value,
                    ast::PatternElement::Placeable { .. } => "",
                })
                .collect();
            Some(text.trim().to_string()).filter(|t| !t.is_empty())
        }
        _ => None,
    })
}

fn message_ids(resources: &[Arc<FluentResource>]) -> HashSet<String> {
    resources
        .iter()
        .flat_map(|r| {
            r.entries().filter_map(|e| match e {
                ast::Entry::Message(m) if m.value.is_some() => Some(m.id.name.to_string()),
                _ => None,
            })
        })
        .collect()
}

/// Parameter names (`$name`) in a message, including plural selection.
#[cfg(test)]
fn message_variables(res: &FluentResource, id: &str) -> Option<std::collections::BTreeSet<String>> {
    use std::collections::BTreeSet;
    fn pattern(p: &ast::Pattern<&str>, out: &mut BTreeSet<String>) {
        for el in &p.elements {
            if let ast::PatternElement::Placeable { expression } = el {
                expr(expression, out);
            }
        }
    }
    fn expr(e: &ast::Expression<&str>, out: &mut BTreeSet<String>) {
        match e {
            ast::Expression::Inline(i) => inline(i, out),
            ast::Expression::Select { selector, variants } => {
                inline(selector, out);
                for v in variants {
                    pattern(&v.value, out);
                }
            }
        }
    }
    fn inline(i: &ast::InlineExpression<&str>, out: &mut BTreeSet<String>) {
        match i {
            ast::InlineExpression::VariableReference { id } => {
                out.insert(id.name.to_string());
            }
            ast::InlineExpression::Placeable { expression } => expr(expression, out),
            ast::InlineExpression::FunctionReference { arguments, .. } => {
                for a in &arguments.positional {
                    inline(a, out);
                }
                for a in &arguments.named {
                    inline(&a.value, out);
                }
            }
            _ => {}
        }
    }
    res.entries().find_map(|e| match e {
        ast::Entry::Message(m) if m.id.name == id => {
            let mut out = BTreeSet::new();
            pattern(m.value.as_ref()?, &mut out);
            Some(out)
        }
        _ => None,
    })
}

/// The `*.ftl` files in a folder, alphabetically; no folder means no files.
fn ftl_paths(dir: Option<&Path>) -> Vec<PathBuf> {
    let Some(dir) = dir else { return Vec::new() };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ftl")))
        .collect();
    paths.sort();
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn builtin(code: &str) -> FluentResource {
        let text = BUILTIN.iter().find(|(c, _)| *c == code).unwrap().1;
        FluentResource::try_new(text.to_string()).unwrap_or_else(|(_, e)| panic!("{code}.ftl: {e:?}"))
    }

    /// A `t!` call in the sources: where, the key, parameter names.
    struct Call {
        place: String,
        key: String,
        args: BTreeSet<String>,
    }

    /// All `t!("…", …)` calls in `src/`, except comments.
    fn calls_in_sources() -> Vec<Call> {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        walk(&root.join("src"), &mut files);
        let mut calls = Vec::new();
        for f in files {
            let text: String = std::fs::read_to_string(&f)
                .unwrap()
                .lines()
                .map(|l| if l.trim_start().starts_with("//") { "" } else { l })
                .collect::<Vec<_>>()
                .join("\n");
            let b = text.as_bytes();
            let mut from = 0;
            while let Some(pos) = text[from..].find("!(") {
                let bang = from + pos;
                from = bang + 2;
                // the macro name before `!(`: only t and t_static are wanted, not assert and the like
                let start = text[..bang].rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(0, |i| i + 1);
                if !matches!(&text[start..bang], "t" | "t_static") || (start > 0 && b[start - 1] == b'"') {
                    continue;
                }
                let place = format!("{}:{}", f.strip_prefix(root).unwrap().display(), text[..start].matches('\n').count() + 1);
                // top-level arguments up to the closing parenthesis
                let (mut depth, mut i, mut in_str, mut parts, mut cur) = (0i32, bang + 2, false, Vec::new(), String::new());
                while i < b.len() {
                    let c = b[i] as char;
                    if in_str {
                        if c == '\\' {
                            cur.push(c);
                            i += 1;
                            cur.push(b[i] as char);
                        } else {
                            if c == '"' {
                                in_str = false;
                            }
                            cur.push(c);
                        }
                    } else if c == '"' {
                        in_str = true;
                        cur.push(c);
                    } else if "([{".contains(c) {
                        depth += 1;
                        cur.push(c);
                    } else if ")]}".contains(c) {
                        if depth == 0 {
                            parts.push(std::mem::take(&mut cur));
                            break;
                        }
                        depth -= 1;
                        cur.push(c);
                    } else if c == ',' && depth == 0 {
                        parts.push(std::mem::take(&mut cur));
                    } else {
                        cur.push(c);
                    }
                    i += 1;
                }
                let key = parts.first().map(|k| k.trim().trim_matches('"').to_string()).unwrap_or_default();
                let args = parts
                    .iter()
                    .skip(1)
                    .filter_map(|a| {
                        let (name, rest) = a.split_once('=')?;
                        (!rest.starts_with('=')).then(|| name.trim().to_string())
                    })
                    .filter(|n| !n.is_empty())
                    .collect();
                calls.push(Call { place, key, args });
            }
        }
        calls
    }

    #[test]
    fn russian_and_english_have_the_same_messages_and_parameters() {
        let (ru, en) = (builtin("ru"), builtin("en"));
        let ids = |r: &FluentResource| message_ids(&[Arc::new(FluentResource::try_new(r.source().to_string()).unwrap())]);
        let (ru_ids, en_ids) = (ids(&ru), ids(&en));
        let only_ru: Vec<_> = ru_ids.difference(&en_ids).collect();
        let only_en: Vec<_> = en_ids.difference(&ru_ids).collect();
        assert!(only_ru.is_empty() && only_en.is_empty(), "only in ru: {only_ru:?}; only in en: {only_en:?}");
        for id in &en_ids {
            assert_eq!(message_variables(&ru, id), message_variables(&en, id), "parameters {id} in ru and en");
        }
    }

    #[test]
    fn every_key_used_in_code_exists_with_the_same_parameters_and_none_is_unused() {
        let en = builtin("en");
        let calls = calls_in_sources();
        assert!(calls.len() > 10, "the scanner found no t! calls");
        let mut used = BTreeSet::new();
        let mut bad = Vec::new();
        for c in &calls {
            used.insert(c.key.clone());
            match message_variables(&en, &c.key) {
                None => bad.push(format!("{}: no key {}", c.place, c.key)),
                Some(vars) if vars != c.args => bad.push(format!("{}: {} - in code {:?}, in translation {:?}", c.place, c.key, c.args, vars)),
                _ => {}
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        let unused: Vec<_> = message_ids(&[Arc::new(en)]).into_iter().filter(|id| id != "language-name" && !used.contains(id)).collect();
        assert!(unused.is_empty(), "keys not used in code: {unused:?}");
    }

    fn translator(langs: &Languages, code: &str) -> Translator {
        Translator::new(langs.find(code).unwrap(), langs.find(FALLBACK).unwrap())
    }

    fn fmt(t: &Translator, id: &str, args: &[(&str, FluentValue)]) -> String {
        let mut a = FluentArgs::new();
        for (k, v) in args {
            a.set(*k, v.clone());
        }
        t.format(id, Some(&a)).unwrap()
    }

    #[test]
    fn plural_forms_follow_the_language() {
        let langs = Languages::builtin();
        let (ru, en) = (translator(&langs, "ru"), translator(&langs, "en"));
        let mut got = BTreeMap::new();
        for n in [1, 2, 5, 11, 21, 22, 25, 111] {
            got.insert(n, fmt(&ru, "theme-problems-note", &[("n", FluentValue::from(n))]));
        }
        assert!(got[&1].contains("1 замечание —") && got[&21].contains("21 замечание —"), "{got:?}");
        assert!(got[&2].contains("2 замечания") && got[&22].contains("22 замечания"), "{got:?}");
        for n in [5, 11, 25, 111] {
            assert!(got[&n].contains(&format!("{n} замечаний")), "{got:?}");
        }
        assert!(fmt(&en, "theme-problems-note", &[("n", FluentValue::from(1))]).contains("1 issue,"));
        assert!(fmt(&en, "theme-problems-note", &[("n", FluentValue::from(2))]).contains("2 issues"));
        // parameters are substituted without invisible isolating characters
        let s = fmt(&en, "settings-language-auto", &[("language", FluentValue::from("X"))]);
        assert_eq!(s, "System default: X");
    }

    /// A folder with translation files for a test; deleted at the end.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("rowjoin-locales-{name}-{}", std::process::id()));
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

    #[test]
    fn user_translations_add_languages_and_fill_gaps_from_english() {
        let dir = Dir::new(
            "user",
            &[
                ("de.ftl", "language-name = Deutsch\nsettings-language = Sprache\n"),
                ("ru.ftl", "settings-translations = Переводы!\n"),
                ("fr.ftl", "language-name = Français\nune ligne cassée\nsettings-language = Langue\n"),
                ("русский.ftl", "language-name = ?\n"),
                ("notes.txt", "не перевод"),
            ],
        );
        let langs = Languages::load_from(Some(&dir.0));
        let codes: Vec<_> = langs.list().iter().map(|l| l.code.as_str()).collect();
        assert_eq!(codes, ["en", "ru", "de", "fr"], "built-in first, then custom ones by name");
        let has = |file: &str, text: &str| langs.problems.iter().any(|p| p.starts_with(file) && p.contains(text));
        assert!(has("fr.ftl", "строка 2"), "{:?}", langs.problems);
        assert!(has("русский.ftl", "кодом языка"), "{:?}", langs.problems);
        assert_eq!(langs.problems.len(), 2, "{:?}", langs.problems);

        let de = langs.find("de").unwrap();
        assert_eq!(de.name, "Deutsch");
        assert!(de.coverage > 0.0 && de.coverage < 0.5, "{}", de.coverage);
        let de = translator(&langs, "de");
        assert_eq!(de.format("settings-language", None).unwrap(), "Sprache");
        assert_eq!(de.format("settings-translations", None).unwrap(), "Translations", "not in de - from English");
        assert_eq!(translator(&langs, "fr").format("settings-language", None).unwrap(), "Langue", "parsing continues after an error");

        let ru = translator(&langs, "ru");
        assert_eq!(ru.format("settings-translations", None).unwrap(), "Переводы!", "the custom file replaces a built-in string");
        assert_eq!(ru.format("settings-section-language", None).unwrap(), "Язык и переводы", "the rest is built-in");
        assert_eq!(langs.find("ru").unwrap().name, "Русский");
    }

    #[test]
    fn language_is_matched_by_code_and_then_by_primary_subtag() {
        let dir = Dir::new("match", &[("pt-BR.ftl", "language-name = Português\n")]);
        let langs = Languages::load_from(Some(&dir.0));
        assert_eq!(langs.best_match("ru-RU").unwrap().code, "ru");
        assert_eq!(langs.best_match("EN").unwrap().code, "en");
        assert_eq!(langs.best_match("pt").unwrap().code, "pt-BR");
        assert_eq!(langs.best_match("pt-br").unwrap().code, "pt-BR");
        assert!(langs.best_match("ja").is_none());
        assert_eq!(langs.pick(Some("ru")).code, "ru");
        assert!(langs.find(&langs.pick(Some("ja")).code).is_some(), "no translation - the system language or English");
    }
}

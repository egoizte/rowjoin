//! Modern-IDE styling: themes (each with a light and a dark palette), fonts, widget style.

use super::theme_file;
use crate::config::Appearance;
use crate::config::ConnColor;
use egui::epaint::text::{FontTweak, HintingTarget, SmoothHinting};
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke, TextStyle, Visuals};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

/// Base font size from which all sizes in the interface are derived.
pub const BASE_SIZE: f32 = 13.0;
static UI_SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0
static CODE_SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);
// Density for snapping Droid Sans Mono cells to pixels. Zero disables snapping.
static MONO_GRID_DENSITY: AtomicU32 = AtomicU32::new(0);
/// The window is currently on a low-DPI monitor (scale ~100%).
static LOW_DPI: AtomicBool = AtomicBool::new(false);

/// Monitors at about 100% scale: a letter gets few pixels.
fn is_low_dpi(ctx: &egui::Context) -> bool {
    ctx.native_pixels_per_point().unwrap_or(1.0) < 1.15
}

/// Tests that change the global font scale or depend on it run one at a time.
#[cfg(test)]
pub static TEST_SCALE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// How many times larger the interface font is than the base size.
pub fn ui_scale() -> f32 {
    f32::from_bits(UI_SCALE.load(Ordering::Relaxed))
}

/// How many times larger the editor and table font is than the base size.
pub fn code_scale() -> f32 {
    f32::from_bits(CODE_SCALE.load(Ordering::Relaxed))
}

/// Interface size with the font scale applied.
pub fn us(v: f32) -> f32 {
    v * ui_scale()
}

/// Editor/table size with the font scale applied.
pub fn cs(v: f32) -> f32 {
    v * code_scale()
}

/// Font size steps (docs/ui-guidelines.md, "Fonts" section). The scale is applied by `ui_font` and `mono`.
pub mod text_size {
    /// Captions, badges, hints under fields
    pub const CAPTION: f32 = 11.0;
    /// Result tabs, toggles, panel text buttons; secondary data
    pub const COMPACT: f32 = 12.5;
    /// Body text, table and editor data
    pub const BODY: f32 = 13.0;
    /// Dialog title
    pub const TITLE: f32 = 15.0;
    /// Window heading
    pub const HEADING: f32 = 17.0;
}

/// Fill under the mouse (`step` = 1) and when pressed (`step` = 2): slightly darker than the base.
/// Computed from the theme color so themes don't have to define extra colors.
pub fn shade(c: Color32, step: u8) -> Color32 {
    c.lerp_to_gamma(Color32::BLACK, 0.1 * f32::from(step))
}

/// Focus ring of the input field — `accent`, like other focused elements.
/// egui draws it with `selection.stroke`, which for us is the selected-text color.
struct FocusRing;

impl egui::theme::StyleProvider<egui::widget_style::TextEditStyle> for FocusRing {
    fn style(&mut self, args: &egui::widget_style::StyleArgs<'_>) -> egui::widget_style::TextEditStyle {
        use egui::class::HasClasses as _;
        let mut s = egui::theme::StyleProvider::<egui::widget_style::TextEditStyle>::style(&mut egui::theme::DefaultStyle, args);
        if args.state == egui::widget_style::WidgetState::Active && !args.classes.has_class(&egui::TextEdit::CLASS_READ_ONLY) {
            s.atom_layout.frame.stroke = args.style.visuals.widgets.active.bg_stroke;
        }
        s
    }
}

/// Declares `Palette` together with the table of its colors by name.
/// A field name is a key in the theme file (`assets/themes/*.toml`): a new field immediately becomes a key.
macro_rules! palette {
    ($($(#[$doc:meta])* $name:ident,)*) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq)]
        pub struct Palette {
            pub dark: bool,
            $($(#[$doc])* pub $name: Color32,)*
            /// Connection color swatches, in `ConnColor::ALL` order
            pub conn_swatch: [Color32; 7],
            /// Row and tab background of a colored connection, in `ConnColor::ALL` order (unused for "no color")
            pub conn_tint: [Color32; 7],
        }

        impl Palette {
            /// Keys of single colors in the theme file.
            pub const COLOR_KEYS: &[&str] = &[$(stringify!($name)),*];

            pub fn color_mut(&mut self, key: &str) -> Option<&mut Color32> {
                match key {
                    $(stringify!($name) => Some(&mut self.$name),)*
                    _ => None,
                }
            }

            pub fn color(&self, key: &str) -> Option<Color32> {
                match key {
                    $(stringify!($name) => Some(self.$name),)*
                    _ => None,
                }
            }
        }
    };
}

palette! {
    /// Toolbar and side-panel background
    panel,
    /// Editor and table background
    editor,
    border,
    input_border,
    text,
    weak,
    disabled,
    gutter,
    hover,
    selection,
    accent,
    caret_line,
    stmt_box,
    grid_line,
    row_sel,
    cell_sel,
    /// Table header and row-number background
    grid_header,
    /// Background of a changed, not yet saved cell
    cell_changed,
    /// Background of a row marked for deletion (not yet deleted from the DB)
    cell_deleted,
    /// Found-text background: search in the editor and in the table
    find_match,
    green,
    red,
    orange,
    blue,
    violet,
    // SQL highlighting
    kw,
    string,
    number,
    comment,
    func,
    ident,
    qident,
    /// Scrollbars, slider track, checkboxes: normal, hovered, pressed
    widget,
    widget_hover,
    widget_active,
    /// Icons without a color of their own
    icon,
    /// Text on top of an `accent` fill
    on_accent,
}

impl Palette {
    /// Keys of the seven-color lists (one per `ConnColor`) in the theme file.
    pub const ARRAY_KEYS: [&str; 2] = ["conn_swatch", "conn_tint"];

    pub fn colors_mut(&mut self, key: &str) -> Option<&mut [Color32; 7]> {
        match key {
            "conn_swatch" => Some(&mut self.conn_swatch),
            "conn_tint" => Some(&mut self.conn_tint),
            _ => None,
        }
    }

    pub fn colors(&self, key: &str) -> Option<[Color32; 7]> {
        match key {
            "conn_swatch" => Some(self.conn_swatch),
            "conn_tint" => Some(self.conn_tint),
            _ => None,
        }
    }

    /// Background tint for a colored connection.
    pub fn tint(&self, c: ConnColor) -> Option<Color32> {
        (c != ConnColor::None).then(|| self.conn_tint[c as usize])
    }

    /// Saturated marker color (the circle in the color picker dialog).
    pub fn swatch(&self, c: ConnColor) -> Color32 {
        self.conn_swatch[c as usize]
    }
}

/// Light and dark palettes of a single theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeColors {
    pub light: Palette,
    pub dark: Palette,
}

impl ThemeColors {
    pub fn get(&self, dark: bool) -> Palette {
        if dark { self.dark } else { self.light }
    }
}

/// `apply` stores the palettes of the selected theme in egui context memory under this key.
fn theme_id() -> egui::Id {
    egui::Id::unique("rowjoin-theme")
}

/// Current palette: the theme from the last `apply`, variant chosen by egui's light/dark mode.
pub fn pal(ctx: &egui::Context) -> Palette {
    let colors = ctx.data(|d| d.get_temp::<ThemeColors>(theme_id())).unwrap_or_else(|| *theme_file::standard());
    colors.get(ctx.global_style().visuals.dark_mode)
}

pub fn mono(size: f32) -> FontId {
    let size = cs(size);
    let density = f32::from_bits(MONO_GRID_DENSITY.load(Ordering::Relaxed));
    // Built-in Droid Sans Mono has every cell 1229 wide at 2048 units per em.
    // A whole physical cell gives identical stems at every position in a line.
    let size = if density > 0.0 {
        let cell_width_per_point = density * (1229.0 / 2048.0);
        (size * cell_width_per_point).round().max(1.0) / cell_width_per_point
    } else {
        size
    };
    FontId::new(size, FontFamily::Monospace)
}

/// Extra SQL line spacing at 100%, where Droid Sans Mono lines are especially tight.
pub fn sql_line_height() -> Option<f32> {
    (MONO_GRID_DENSITY.load(Ordering::Relaxed) != 0).then_some(cs(text_size::BODY) * 1.5)
}

pub fn ui_font(size: f32) -> FontId {
    FontId::new(us(size), FontFamily::Proportional)
}

type FontList = &'static [(&'static str, &'static [&'static str])];

/// Interface fonts we look for in the system.
pub const UI_FONTS: FontList = &[
    ("Inter", &["Inter-Regular.ttf", "Inter-Variable.ttf", "InterVariable.ttf"]),
    ("Segoe UI", &["segoeui.ttf"]),
    ("Arial", &["arial.ttf"]),
    ("Verdana", &["verdana.ttf"]),
    ("Tahoma", &["tahoma.ttf"]),
    ("Calibri", &["calibri.ttf"]),
];

/// Monospace fonts for the editor and tables.
pub const CODE_FONTS: FontList = &[
    ("JetBrains Mono", &["JetBrainsMono-Regular.ttf", "JetBrainsMonoNL-Regular.ttf"]),
    (DROID_MONO_NAME, &[]),
    ("Cascadia Mono", &["CascadiaMono.ttf"]),
    ("Cascadia Code", &["CascadiaCode.ttf"]),
    ("Consolas", &["consola.ttf"]),
    ("Courier New", &["cour.ttf"]),
    ("Lucida Console", &["lucon.ttf"]),
];

/// egui's font bundled into the program (always present).
pub const BUILTIN_FONT: &str = "Встроенный";

/// JetBrains Mono (the variant without ligatures) is bundled into the program. SIL OFL 1.1 license — see assets/fonts.
const JETBRAINS_MONO: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMonoNL-Regular.ttf");
const JETBRAINS_MONO_NAME: &str = "JetBrains Mono";
const DROID_MONO_NAME: &str = "Droid Sans Mono";

fn bundled_font(name: &str) -> Option<&'static [u8]> {
    match name {
        JETBRAINS_MONO_NAME => Some(JETBRAINS_MONO),
        DROID_MONO_NAME => Some(include_bytes!("../../assets/fonts/DroidSansMono.ttf")),
        _ => None,
    }
}

fn available(list: FontList) -> Vec<&'static str> {
    let dirs = font_dirs();
    list.iter()
        .filter(|(n, files)| bundled_font(n).is_some() || files.iter().any(|f| dirs.iter().any(|d| d.join(f).exists())))
        .map(|(n, _)| *n)
        .collect()
}

/// Interface fonts found in the system.
pub fn available_ui_fonts() -> &'static [&'static str] {
    static CACHE: OnceLock<Vec<&'static str>> = OnceLock::new();
    CACHE.get_or_init(|| available(UI_FONTS))
}

/// Monospace fonts found in the system.
pub fn available_code_fonts() -> &'static [&'static str] {
    static CACHE: OnceLock<Vec<&'static str>> = OnceLock::new();
    CACHE.get_or_init(|| available(CODE_FONTS))
}

fn font_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        v.push(PathBuf::from(r"C:\Windows\Fonts"));
        if let Some(l) = dirs::data_local_dir() {
            v.push(l.join(r"Microsoft\Windows\Fonts"));
        }
    } else {
        if let Some(h) = dirs::home_dir() {
            v.push(h.join(".local/share/fonts"));
            v.push(h.join("Library/Fonts"));
        }
        v.push(PathBuf::from("/usr/share/fonts/truetype"));
        v.push(PathBuf::from("/Library/Fonts"));
    }
    v
}

fn read_font(name: &str, files: &[&str]) -> Option<FontData> {
    if let Some(bytes) = bundled_font(name) {
        return Some(FontData::from_static(bytes));
    }
    let dirs = font_dirs();
    files.iter().find_map(|f| dirs.iter().find_map(|d| std::fs::read(d.join(f)).ok())).map(FontData::from_owned)
}

/// Loads a font by name from the list; an empty name means the first available.
/// Returns the loaded font's name and data (`None` means egui's bundled font).
fn pick_font(list: FontList, wanted: &str) -> (String, Option<FontData>) {
    if wanted == BUILTIN_FONT {
        return (BUILTIN_FONT.into(), None);
    }
    if let Some((name, files)) = list.iter().find(|(n, _)| *n == wanted)
        && let Some(d) = read_font(name, files)
    {
        return (name.to_string(), Some(d));
    }
    for (name, files) in list {
        if let Some(d) = read_font(name, files) {
            return (name.to_string(), Some(d));
        }
    }
    (BUILTIN_FONT.into(), None)
}

/// The code font is proportional (Inter, Segoe UI…), not monospaced.
pub fn is_proportional(name: &str) -> bool {
    UI_FONTS.iter().any(|(n, _)| *n == name)
}

/// Font for the editor and tables: a monospaced one from the list, or any interface font.
fn pick_code_font(wanted: &str, low_dpi: bool) -> (String, Option<FontData>) {
    if wanted.is_empty() && low_dpi {
        return pick_font(CODE_FONTS, DROID_MONO_NAME);
    }
    if let Some((name, files)) = UI_FONTS.iter().find(|(n, _)| *n == wanted)
        && let Some(d) = read_font(name, files)
    {
        return (name.to_string(), Some(d));
    }
    // the chosen proportional font is not installed — fall back to the default monospaced one
    pick_font(CODE_FONTS, if is_proportional(wanted) { "" } else { wanted })
}

/// How to rasterize text.
#[derive(Clone, Copy, Debug)]
struct TextRender {
    crisp: bool,
    /// "Coverage → opacity" curve for the light theme (None means as in egui)
    gamma: Option<f32>,
}

fn text_render(a: &Appearance, low_dpi: bool) -> TextRender {
    let crisp = a.crisp_text.unwrap_or(low_dpi);
    // In auto mode we keep the outline's original coverage. Manual "Crisp" mode
    // keeps the earlier boosted density for those who chose it.
    let gamma = if a.crisp_text.is_none() {
        1.0
    } else if low_dpi {
        0.65
    } else {
        0.8
    };
    #[allow(unused_mut)]
    let mut r = TextRender { crisp, gamma: crisp.then_some(gamma) };
    // debug: ROWJOIN_TEXT=default|crisp|g100|g90|g80|g70 — compare smoothing variants
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("ROWJOIN_TEXT") {
        r = match v.as_str() {
            "default" => TextRender { crisp: false, gamma: None },
            "crisp" => TextRender { crisp: true, gamma: None },
            g if g.starts_with('g') => TextRender { crisp: true, gamma: g[1..].parse::<f32>().ok().map(|x| x / 100.0) },
            _ => r,
        };
    }
    r
}

/// Crisp mode: letters land on whole pixels, stems snap to the grid horizontally too.
/// Horizontally, stems are only snapped by the auto-hinter (see `without_font_instructions`).
fn crisp_tweak() -> FontTweak {
    FontTweak {
        hinting: Some(true),
        hinting_target: HintingTarget::Smooth(SmoothHinting { light: false, symmetric_rendering: false, preserve_linear_metrics: false }),
        subpixel_binning: Some(false),
        ..FontTweak::default()
    }
}

/// Installs fonts. By default: Inter / Segoe UI for the interface,
/// Droid Sans Mono for code at 100%, JetBrains Mono at higher scale.
/// Returns the names of the fonts actually loaded (interface, code).
pub fn install_fonts(ctx: &egui::Context, a: &Appearance) -> (String, String) {
    let mut fonts = FontDefinitions::default();
    let (ui_name, ui) = pick_font(UI_FONTS, &a.ui_font);
    let low_dpi = is_low_dpi(ctx);
    let (code_name, code) = pick_code_font(&a.code_font, low_dpi);
    if let Some(d) = ui {
        fonts.font_data.insert("ui".into(), Arc::new(d));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "ui".into());
    }
    if let Some(d) = code {
        fonts.font_data.insert("mono".into(), Arc::new(d));
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "mono".into());
    }
    if text_render(a, low_dpi).crisp {
        // Auto-hinting only for monospaced fonts (code and bundled Hack): their cell is fixed.
        // For proportional fonts it shifts letters within their width, while egui lays out letters
        // by the original width — gaps become uneven ("dem o.db").
        let monospaced = |key: &str| key == "Hack" || (key == "mono" && !is_proportional(&code_name));
        for (key, data) in fonts.font_data.iter_mut() {
            let mut d = (**data).clone();
            if monospaced(key)
                && let Some(bytes) = without_font_instructions(d.bytes())
            {
                d = FontData::from_owned(bytes).tweak(d.tweak.clone());
            }
            let keep = (d.tweak.scale, d.tweak.y_offset, d.tweak.y_offset_factor);
            d.tweak = FontTweak { scale: keep.0, y_offset: keep.1, y_offset_factor: keep.2, ..crisp_tweak() };
            *data = Arc::new(d);
        }
    }
    ctx.set_fonts(fonts);
    (ui_name, code_name)
}

/// A copy of a TrueType font without its own hinting instructions, so egui uses the auto-hinter.
///
/// In smoothed mode skrifa executes a font's own instructions (Droid Sans Mono, JetBrains Mono, Consolas)
/// only vertically, like FreeType: vertical stems stay between pixels
/// and at 100% smear across two gray columns. The auto-hinter snaps stems
/// on both axes for any font. It turns on when the font has no `fpgm` or `prep` tables
/// and no glyph instructions (`maxp.maxSizeOfInstructions` = 0). The table lengths are zeroed
/// in the directory, but the entries themselves stay in place: the tag order for binary search is unchanged.
///
/// `None` means the font is not a single TrueType font (TTC collection, CFF) or is damaged: leave it as is.
fn without_font_instructions(font: &[u8]) -> Option<Vec<u8>> {
    let be16 = |at: usize| font.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let be32 = |at: usize| font.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    if !matches!(font.get(..4)?, [0, 1, 0, 0] | b"true") {
        return None;
    }
    let mut out = font.to_vec();
    let mut has_glyf = false;
    for i in 0..be16(4)? {
        let rec = 12 + i * 16;
        match &font.get(rec..rec + 16)?[..4] {
            b"glyf" => has_glyf = true,
            b"fpgm" | b"prep" => out[rec + 12..rec + 16].fill(0),
            b"maxp" => {
                let at = be32(rec + 8)?;
                // maxSizeOfInstructions only exists in maxp 1.0 (TrueType fonts)
                if be32(at)? == 0x0001_0000 && be16(at + 26).is_some() {
                    out[at + 26..at + 28].fill(0);
                }
            }
            _ => {}
        }
    }
    has_glyf.then_some(out)
}

fn visuals(p: &Palette, tr: TextRender) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.text_options.subpixel_binning = !tr.crisp;
    if !p.dark
        && let Some(g) = tr.gamma
    {
        v.text_options.color_transfer_function = egui::epaint::FontColorTransferFunction::Gamma(g);
    }
    let r4 = CornerRadius::same(4);
    v.panel_fill = p.panel;
    v.window_fill = p.editor;
    v.extreme_bg_color = p.editor;
    v.text_edit_bg_color = Some(p.editor);
    v.faint_bg_color = p.panel;
    v.code_bg_color = p.panel;
    v.hyperlink_color = p.accent;
    v.error_fg_color = p.red;
    v.warn_fg_color = p.orange;
    v.window_stroke = Stroke::new(1.0, p.input_border);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.window_shadow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 40 }) };
    v.popup_shadow = Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(if p.dark { 80 } else { 32 }) };
    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(1.0, p.text);
    // hints in fields and `RichText::weak` use the theme's `weak` color, not transparent text
    v.weak_text_color = Some(p.weak);
    v.text_cursor.stroke = Stroke::new(2.0, p.text);
    v.striped = false;
    v.indent_has_left_vline = false;
    v.collapsing_header_frame = false;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.panel;
    w.noninteractive.weak_bg_fill = p.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = r4;

    // bg_fill is scrollbars, slider track, checkboxes
    w.inactive.bg_fill = p.widget;
    w.inactive.weak_bg_fill = p.editor;
    w.inactive.bg_stroke = Stroke::new(1.0, p.input_border);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = r4;

    w.hovered.bg_fill = p.widget_hover;
    w.hovered.weak_bg_fill = p.hover;
    w.hovered.bg_stroke = Stroke::new(1.0, p.input_border);
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = r4;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.widget_active;
    w.active.weak_bg_fill = p.selection;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.corner_radius = r4;
    w.active.expansion = 0.0;

    w.open.bg_fill = p.hover;
    w.open.weak_bg_fill = p.hover;
    w.open.bg_stroke = Stroke::new(1.0, p.input_border);
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = r4;
    v
}

/// The window moved to a monitor with a different pixel density — refresh text rendering.
pub fn refresh_for_dpi(ctx: &egui::Context, colors: &ThemeColors, dark: bool, a: &Appearance) -> Option<(String, String)> {
    if is_low_dpi(ctx) != LOW_DPI.load(Ordering::Relaxed) {
        let names = install_fonts(ctx, a);
        apply(ctx, colors, dark, a);
        return Some(names);
    }
    let density = MONO_GRID_DENSITY.load(Ordering::Relaxed);
    if density != 0 && density != ctx.pixels_per_point().to_bits() {
        apply(ctx, colors, dark, a);
    }
    None
}

pub fn apply(ctx: &egui::Context, colors: &ThemeColors, dark: bool, a: &Appearance) {
    let low_dpi = is_low_dpi(ctx);
    let render = text_render(a, low_dpi);
    LOW_DPI.store(low_dpi, Ordering::Relaxed);
    let snap_cells = low_dpi && (a.code_font.is_empty() || a.code_font == DROID_MONO_NAME) && render.crisp;
    MONO_GRID_DENSITY.store(if snap_cells { ctx.pixels_per_point().to_bits() } else { 0 }, Ordering::Relaxed);
    UI_SCALE.store((a.ui_size / BASE_SIZE).to_bits(), Ordering::Relaxed);
    CODE_SCALE.store((a.code_size / BASE_SIZE).to_bits(), Ordering::Relaxed);
    let p = colors.get(dark);
    ctx.data_mut(|d| d.insert_temp(theme_id(), *colors));
    ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
    ctx.set_visuals(visuals(&p, render));
    ctx.replace_widget_theme::<egui::widget_style::TextEditStyle>(FocusRing);
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, ui_font(text_size::CAPTION)),
            (TextStyle::Body, ui_font(text_size::BODY)),
            (TextStyle::Button, ui_font(text_size::BODY)),
            (TextStyle::Heading, ui_font(text_size::HEADING)),
            (TextStyle::Monospace, mono(text_size::BODY)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(6.0, 4.0);
        s.spacing.button_padding = egui::vec2(8.0, 3.0);
        s.spacing.interact_size.y = us(24.0).max(24.0);
        // scrollbars are gray (the widget background color), not the text color
        s.spacing.scroll.foreground_color = false;
        s.spacing.menu_margin = egui::Margin::same(6);
        s.spacing.window_margin = egui::Margin::same(14);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_between_monitors_restores_font_metrics_and_hinting() {
        let _scale = TEST_SCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = egui::Context::default();
        let appearance = Appearance { code_size: 14.0, ..Default::default() };
        let mut names = None;
        for (density, expected) in [(1.0, DROID_MONO_NAME), (1.25, JETBRAINS_MONO_NAME), (1.0, DROID_MONO_NAME)] {
            let mut input = egui::RawInput::default();
            input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(density);
            let mut output = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx();
                if names.is_none() {
                    names = Some(install_fonts(ctx, &appearance));
                    apply(ctx, theme_file::standard(), false, &appearance);
                } else if let Some(new_names) = refresh_for_dpi(ctx, theme_file::standard(), false, &appearance) {
                    names = Some(new_names);
                }
                assert_eq!(names.as_ref().unwrap().1, expected);
                assert_eq!(ctx.global_style().visuals.text_options.subpixel_binning, density > 1.0);
                if density == 1.0 {
                    let row = ctx.fonts_mut(|f| f.layout_no_wrap("0123456789".into(), mono(13.0), Color32::BLACK));
                    assert!((row.size().x - 80.0).abs() < 0.2);
                    assert!((sql_line_height().unwrap() - 21.0).abs() < 0.01);
                } else {
                    assert!((mono(13.0).size - 14.0).abs() < 0.01);
                    assert_eq!(sql_line_height(), None);
                }
            });
            output.textures_delta.clear();
        }
    }

    /// Densest column of the vertical stem of "l" in crisp mode at 100%:
    /// 1.0 means the stem landed exactly on a pixel, around 0.5 means it is spread over two columns.
    fn stem_coverage(font: FontData, size: f32) -> f32 {
        use egui::epaint::text::{Fonts, TextOptions};
        let mut defs = FontDefinitions::default();
        defs.font_data.insert("f".into(), Arc::new(font.tweak(crisp_tweak())));
        defs.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "f".into());
        // original coverage
        let options =
            TextOptions { subpixel_binning: false, color_transfer_function: egui::epaint::FontColorTransferFunction::Off, ..Default::default() };
        let mut fonts = Fonts::new(options, defs);
        let galley = fonts.with_pixels_per_point(1.0).layout_no_wrap("l".into(), FontId::monospace(size), Color32::WHITE);
        let atlas = fonts.image();
        let uv = galley.rows[0].row.glyphs[0].uv_rect;
        let (w, h) = ((uv.max[0] - uv.min[0]) as usize, (uv.max[1] - uv.min[1]) as usize);
        let at = |x: usize, y: usize| atlas.pixels[(uv.min[1] as usize + y) * atlas.size[0] + uv.min[0] as usize + x].a() as f32 / 255.0;
        // mid-height: only the vertical stem of "l" is there
        (0..w).map(|x| (h / 4..h * 3 / 4).map(|y| at(x, y)).fold(1.0, f32::min)).fold(0.0, f32::max)
    }

    #[test]
    fn crisp_mode_puts_code_font_stems_on_whole_pixels() {
        let droid = bundled_font(DROID_MONO_NAME).unwrap();
        let droid_size = 8.0 / (1229.0 / 2048.0); // cell exactly 8 px, like mono() at 100%
        // Droid Sans Mono's own instructions move stems only vertically — the stem falls between pixels
        assert!(stem_coverage(FontData::from_static(droid), droid_size) < 0.8);
        for (bytes, size) in [(droid, droid_size), (JETBRAINS_MONO, 14.0)] {
            let font = FontData::from_owned(without_font_instructions(bytes).unwrap());
            assert!(stem_coverage(font, size) > 0.95);
        }
        assert_eq!(without_font_instructions(b"ttcf\0\x02\0\0"), None);
        assert_eq!(without_font_instructions(&[0, 1, 0, 0, 0, 9]), None);
        // directory entry truncated after the tag — no panic
        assert_eq!(without_font_instructions(b"\0\x01\0\0\0\x01\0\0\0\0\0\0fpgm\0\0"), None);
    }

    #[test]
    fn chosen_theme_drives_palette_and_egui_visuals() {
        let _scale = TEST_SCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = egui::Context::default();
        let a = Appearance::default();
        let themes = theme_file::Themes::builtin();
        for (name, dark) in [("Catppuccin", true), ("Standard", false), ("Catppuccin", false), ("Standard", true)] {
            let colors = themes.get(name).colors;
            let want = colors.get(dark);
            apply(&ctx, &colors, dark, &a);
            let p = pal(&ctx);
            assert_eq!(p.dark, dark);
            assert_eq!(p, want);
            let v = &ctx.global_style().visuals;
            assert_eq!(v.dark_mode, dark);
            assert_eq!(v.panel_fill, want.panel);
            assert_eq!(v.widgets.inactive.bg_fill, want.widget);
        }
        assert_ne!(themes.get("Catppuccin").colors.dark.editor, themes.get("Standard").colors.dark.editor);
    }

    /// Text on the background, the label on the accent chip and SQL highlighting must be readable in all built-in palettes.
    /// Thresholds for secondary text and highlighting are looser: the original palettes (Catppuccin Latte, Rosé Pine Dawn)
    /// give some highlighting colors around 2:1, and changing them would mean departing from the original.
    #[test]
    fn palettes_keep_text_readable() {
        fn lum(c: Color32) -> f32 {
            let ch = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
        }
        fn contrast(a: Color32, b: Color32) -> f32 {
            let (x, y) = (lum(a), lum(b));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        }
        let themes = theme_file::Themes::builtin();
        for (t, p) in themes.list().iter().flat_map(|t| [(t, t.colors.light), (t, t.colors.dark)]) {
            let name = format!("{} ({})", t.name, if p.dark { "dark" } else { "light" });
            assert!(contrast(p.text, p.editor) >= 4.5, "{name}: text on the editor background");
            assert!(contrast(p.text, p.panel) >= 4.5, "{name}: text on the panel");
            assert!(contrast(p.on_accent, p.accent) >= 3.0, "{name}: label on the accent chip");
            assert!(contrast(p.weak, p.panel) >= 3.0, "{name}: secondary text on the panel");
            assert!(contrast(p.text, p.find_match) >= 4.5, "{name}: text on the found-text highlight");
            for key in ["kw", "string", "number", "comment", "func", "ident", "qident"] {
                let c = p.color(key).unwrap();
                assert!(contrast(c, p.editor) >= 2.0, "{name}: {key} highlighting on the editor background");
            }
            assert_eq!(p.tint(ConnColor::None), None);
            assert!(p.tint(ConnColor::Red).is_some());
        }
    }
}

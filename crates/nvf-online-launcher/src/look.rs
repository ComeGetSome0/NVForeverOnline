//! The window's look (§26.192): the colours of the NVForever Online logo (its dark olive
//! ground, its amber, its cream letters), the system's interface font, and the patch
//! notes' few marks.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, RichText, Stroke, TextStyle};
use std::path::PathBuf;
use std::sync::Arc;

/// The logo's ground: the header and the page behind everything.
pub const BG: Color32 = Color32::from_rgb(26, 27, 21);
/// Cards on the page.
pub const CARD: Color32 = Color32::from_rgb(36, 37, 29);
/// Text boxes and the log, sunk into a card.
pub const SUNK: Color32 = Color32::from_rgb(18, 20, 15);
pub const BUTTON: Color32 = Color32::from_rgb(50, 50, 39);
pub const BUTTON_HOVER: Color32 = Color32::from_rgb(64, 63, 48);
pub const BUTTON_ACTIVE: Color32 = Color32::from_rgb(78, 76, 57);
pub const LINE: Color32 = Color32::from_rgb(66, 66, 52);
/// The logo's amber.
pub const AMBER: Color32 = Color32::from_rgb(255, 154, 46);
pub const AMBER_HOVER: Color32 = Color32::from_rgb(255, 178, 92);
/// The amber dimmed, for edges.
pub const AMBER_DIM: Color32 = Color32::from_rgb(168, 104, 34);
/// Words on an amber button.
pub const ON_AMBER: Color32 = Color32::from_rgb(26, 20, 10);
/// The logo's cream letters.
pub const TEXT: Color32 = Color32::from_rgb(236, 227, 184);
pub const WEAK: Color32 = Color32::from_rgb(160, 155, 128);
pub const BAD: Color32 = Color32::from_rgb(240, 110, 90);
pub const GOOD: Color32 = Color32::from_rgb(150, 200, 110);

const TITLE: &str = "title";

/// A title font of `size` points (a semibold face when the system has one).
pub fn title(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(TITLE.into()))
}

/// The system's own interface font when it has one (Windows: Segoe UI; Linux: Noto Sans or
/// DejaVu Sans), read from the system's font folder, else egui's built-in ones. Nothing is
/// shipped: the font files stay the system's. The patch notes are the owner's words in
/// any language, which these fonts cover more of than the built-in one.
fn fonts(ctx: &egui::Context) {
    let mut candidates: Vec<(PathBuf, PathBuf)> = Vec::new();
    if cfg!(windows) {
        let dir = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("Fonts");
        candidates.push((dir.join("segoeui.ttf"), dir.join("seguisb.ttf")));
    } else {
        for dir in ["/usr/share/fonts/truetype/noto", "/usr/share/fonts/noto", "/usr/share/fonts/google-noto"] {
            candidates.push((PathBuf::from(dir).join("NotoSans-Regular.ttf"), PathBuf::from(dir).join("NotoSans-SemiBold.ttf")));
        }
        for dir in ["/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/dejavu", "/usr/share/fonts/TTF"] {
            candidates.push((PathBuf::from(dir).join("DejaVuSans.ttf"), PathBuf::from(dir).join("DejaVuSans-Bold.ttf")));
        }
    }
    let mut fonts = FontDefinitions::default();
    let found = candidates.into_iter().find_map(|(regular, title)| Some((std::fs::read(regular).ok()?, std::fs::read(title).ok())));
    let mut title_family = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if let Some((regular, title)) = found {
        fonts.font_data.insert("system".into(), Arc::new(FontData::from_owned(regular)));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "system".into());
        title_family.insert(0, "system".into());
        if let Some(t) = title {
            fonts.font_data.insert("system-title".into(), Arc::new(FontData::from_owned(t)));
            title_family.insert(0, "system-title".into());
        }
    }
    fonts.families.insert(FontFamily::Name(TITLE.into()), title_family);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    fonts(ctx);
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Heading, title(22.0)),
        (TextStyle::Body, FontId::proportional(15.0)),
        (TextStyle::Button, FontId::proportional(15.0)),
        (TextStyle::Small, FontId::proportional(13.0)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(14.0, 7.0);
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = BG;
    v.extreme_bg_color = SUNK;
    v.faint_bg_color = CARD;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = AMBER;
    v.selection.bg_fill = AMBER_DIM;
    v.selection.stroke = Stroke::new(1.0, TEXT);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
        w.corner_radius = CornerRadius::same(4);
    }
    v.widgets.inactive.weak_bg_fill = BUTTON;
    v.widgets.inactive.bg_fill = BUTTON;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
    v.widgets.hovered.weak_bg_fill = BUTTON_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, AMBER_DIM);
    v.widgets.active.weak_bg_fill = BUTTON_ACTIVE;
    v.widgets.active.bg_stroke = Stroke::new(1.0, AMBER);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    ctx.set_global_style(style);
}

/// One line of the patch notes as it is drawn.
#[derive(Debug, PartialEq, Eq)]
pub enum Mark<'a> {
    /// `# words`: a build's or a day's title.
    Title(&'a str),
    /// `## words`: a heading under it.
    Heading(&'a str),
    /// `- words` or `* words`.
    Bullet(&'a str),
    Words(&'a str),
    Gap,
}

/// The patch notes' marks, a line each: plain text with `#`, `##` and `-` as a text
/// editor's user would write them. Nothing else is read into it (no links, no pictures).
pub fn marks(notes: &str) -> Vec<Mark<'_>> {
    let mut out = Vec::new();
    for l in notes.lines() {
        let l = l.trim();
        let mark = if l.is_empty() {
            Mark::Gap
        } else if let Some(t) = l.strip_prefix("## ") {
            Mark::Heading(t.trim())
        } else if let Some(t) = l.strip_prefix("# ") {
            Mark::Title(t.trim())
        } else if let Some(t) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
            Mark::Bullet(t.trim())
        } else {
            Mark::Words(l)
        };
        // One gap between paragraphs, none at the top.
        if mark == Mark::Gap && matches!(out.last(), None | Some(Mark::Gap)) {
            continue;
        }
        out.push(mark);
    }
    out
}

/// Draw the patch notes.
pub fn notes(ui: &mut egui::Ui, notes: &str) {
    ui.spacing_mut().item_spacing.y = 5.0;
    for (i, m) in marks(notes).into_iter().enumerate() {
        match m {
            Mark::Title(t) => {
                if i > 0 {
                    ui.add_space(8.0);
                }
                ui.label(RichText::new(t).font(title(19.0)).color(AMBER));
            }
            Mark::Heading(t) => {
                ui.add_space(2.0);
                ui.label(RichText::new(t).font(title(15.5)).color(TEXT));
            }
            Mark::Bullet(t) => {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new("  •").color(AMBER));
                    ui.add(egui::Label::new(t).wrap());
                });
            }
            Mark::Words(t) => {
                ui.add(egui::Label::new(t).wrap());
            }
            Mark::Gap => ui.add_space(4.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notes_marks_are_read() {
        let m = marks("\n\n# Build 12\r\n\n\n## Fixes\n- one\n* two\nplain words\n#notitle\n");
        assert_eq!(m, [Mark::Title("Build 12"), Mark::Gap, Mark::Heading("Fixes"), Mark::Bullet("one"), Mark::Bullet("two"), Mark::Words("plain words"), Mark::Words("#notitle")]);
    }
}

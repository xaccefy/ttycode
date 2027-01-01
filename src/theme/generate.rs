//! The theme `ttycode` starts with, made from the terminal's own colors.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::color::{Rgb, contrast, hex, is_dark, legible, mix, shade, to_oklch, with_alpha};

pub const THEME_NAME: &str = "Terminal Colors";

/// The colors a terminal answers with.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Palette {
    pub background: Rgb,
    pub foreground: Rgb,
    /// The sixteen ansi slots, in order.
    pub ansi: [Rgb; 16],
}

impl Default for Palette {
    fn default() -> Palette {
        Palette {
            background: [13, 15, 19],
            foreground: [230, 233, 239],
            ansi: [
                [26, 27, 30],
                [229, 72, 77],
                [48, 164, 108],
                [245, 165, 36],
                [93, 156, 255],
                [186, 148, 255],
                [94, 201, 227],
                [200, 205, 215],
                [90, 96, 106],
                [255, 108, 112],
                [76, 194, 138],
                [255, 196, 84],
                [124, 178, 255],
                [206, 176, 255],
                [126, 220, 240],
                [235, 238, 245],
            ],
        }
    }
}

/// Which ansi slot best represents a hue, judged by angle rather than by index, because plenty of
/// terminal themes do not put red in slot one.
fn nearest_hue(palette: &[Rgb], degrees: f64, background: Rgb) -> Rgb {
    let target = degrees * std::f64::consts::PI / 180.0;
    let mut best = palette[0];
    let mut best_score = f64::INFINITY;
    for &color in palette {
        let found = to_oklch(color);
        if found.c < 0.02 {
            continue;
        }
        let delta = (found.h - target).sin().atan2((found.h - target).cos()).abs();
        let score = delta - contrast(color, background).min(8.0) * 0.02;
        if score < best_score {
            best_score = score;
            best = color;
        }
    }
    best
}

pub struct Semantic {
    pub red: Rgb,
    pub green: Rgb,
    pub yellow: Rgb,
    pub blue: Rgb,
    pub magenta: Rgb,
    pub cyan: Rgb,
}

/// The bright half of the palette reads better on an editor surface than the dim half, so accents
/// are chosen from slots eight to fifteen where they exist.
pub fn semantic_colors(palette: &Palette) -> Semantic {
    let bright = &palette.ansi[9..15];
    let pool = if bright.iter().any(|&c| to_oklch(c).c > 0.02) { bright } else { &palette.ansi[1..7] };
    let hue = |degrees| nearest_hue(pool, degrees, palette.background);
    Semantic { red: hue(29.0), green: hue(142.0), yellow: hue(90.0), blue: hue(264.0), magenta: hue(328.0), cyan: hue(195.0) }
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

pub fn palette_fingerprint(palette: &Palette) -> String {
    let mut parts = hex(palette.background) + &hex(palette.foreground);
    palette.ansi.iter().for_each(|&c| parts.push_str(&hex(c)));
    digest(&parts)
}

pub fn theme_fingerprint(theme: &Value) -> String {
    digest(&theme.to_string())
}

/// Builds a VS Code theme document from the terminal's palette.
pub fn generate_theme(palette: &Palette, transparent: bool) -> Value {
    let (bg, fg) = (palette.background, palette.foreground);
    let accent = semantic_colors(palette);
    let clear = transparent;
    let raised = shade(bg, 6);
    let sunken = shade(bg, -10);
    let overlay = shade(bg, 20);
    let border = mix(bg, fg, 0.14);
    let hover = mix(bg, fg, 0.08);
    let active = mix(bg, fg, 0.16);

    let surface = |color: Rgb| if clear { "#00000000".to_string() } else { hex(color) };
    let tint = |color: Rgb, alpha: f64| if clear { with_alpha(fg, alpha) } else { hex(color) };
    let on = |color: Rgb, target: f64| hex(legible(color, bg, target));
    let ink = |color: Rgb| hex(if is_dark(color) { [255; 3] } else { [0; 3] });
    let muted = hex(mix(fg, bg, 0.4));
    let faint = hex(mix(fg, bg, 0.62));
    let primary = legible(accent.blue, bg, 3.0);

    let mut colors = Map::new();
    let mut put = |name: &str, value: String| {
        colors.insert(name.to_string(), Value::String(value));
    };
    put("focusBorder", with_alpha(primary, 0.6));
    put("foreground", hex(fg));
    put("descriptionForeground", muted.clone());
    put("errorForeground", on(accent.red, 4.5));
    put("widget.border", hex(border));
    put("widget.shadow", with_alpha(shade(bg, -24), 0.4));
    put("selection.background", with_alpha(primary, 0.35));
    put("icon.foreground", muted.clone());
    put("sash.hoverBorder", with_alpha(primary, 0.7));

    put("editor.background", surface(bg));
    put("editor.foreground", hex(fg));
    put("editorLineNumber.foreground", hex(mix(fg, bg, 0.68)));
    put("editorLineNumber.activeForeground", hex(fg));
    put("editorCursor.foreground", hex(primary));
    put("editor.selectionBackground", with_alpha(primary, 0.3));
    put("editor.inactiveSelectionBackground", with_alpha(primary, 0.16));
    put("editor.selectionHighlightBackground", with_alpha(primary, 0.16));
    put("editor.wordHighlightBackground", with_alpha(primary, 0.14));
    put("editor.wordHighlightStrongBackground", with_alpha(accent.green, 0.16));
    put("editor.findMatchBackground", with_alpha(accent.yellow, 0.4));
    put("editor.findMatchHighlightBackground", with_alpha(accent.yellow, 0.22));
    put("editor.lineHighlightBackground", tint(raised, 0.06));
    put("editor.rangeHighlightBackground", with_alpha(primary, 0.1));
    put("editorWhitespace.foreground", with_alpha(fg, 0.15));
    put("editorIndentGuide.background1", with_alpha(fg, 0.1));
    put("editorIndentGuide.activeBackground1", with_alpha(fg, 0.26));
    put("editorRuler.foreground", hex(border));
    put("editorBracketMatch.background", with_alpha(primary, 0.2));
    put("editorBracketMatch.border", with_alpha(primary, 0.5));
    put("editorError.foreground", on(accent.red, 4.5));
    put("editorWarning.foreground", on(accent.yellow, 4.5));
    put("editorInfo.foreground", on(accent.blue, 4.5));
    put("editorGutter.addedBackground", on(accent.green, 3.0));
    put("editorGutter.modifiedBackground", on(accent.blue, 3.0));
    put("editorGutter.deletedBackground", on(accent.red, 3.0));
    put("editorOverviewRuler.border", "#00000000".into());
    put("editorLink.activeForeground", hex(primary));

    put("editorWidget.background", hex(overlay));
    put("editorWidget.border", hex(border));
    put("editorSuggestWidget.background", hex(overlay));
    put("editorSuggestWidget.border", hex(border));
    put("editorSuggestWidget.selectedBackground", hex(active));
    put("editorSuggestWidget.highlightForeground", hex(primary));
    put("editorHoverWidget.background", hex(overlay));
    put("editorHoverWidget.border", hex(border));

    put("quickInput.background", hex(overlay));
    put("quickInput.foreground", hex(fg));
    put("quickInputList.focusBackground", hex(active));
    put("quickInputTitle.background", hex(overlay));
    put("pickerGroup.foreground", muted.clone());
    put("pickerGroup.border", hex(border));

    put("sideBar.background", surface(sunken));
    put("sideBar.foreground", hex(mix(fg, bg, 0.12)));
    put("sideBar.border", hex(border));
    put("sideBarTitle.foreground", muted.clone());
    put("sideBarSectionHeader.background", surface(sunken));
    put("sideBarSectionHeader.foreground", muted.clone());
    put("sideBarSectionHeader.border", hex(border));

    put("activityBar.background", surface(sunken));
    put("activityBar.foreground", hex(fg));
    put("activityBar.inactiveForeground", faint.clone());
    put("activityBar.border", hex(border));
    put("activityBarBadge.background", hex(primary));
    put("activityBarBadge.foreground", ink(primary));

    put("statusBar.background", surface(sunken));
    put("statusBar.foreground", muted.clone());
    put("statusBar.border", hex(border));
    put("statusBar.noFolderBackground", surface(sunken));
    put("statusBar.debuggingBackground", hex(accent.yellow));
    put("statusBar.debuggingForeground", ink(accent.yellow));
    put("statusBarItem.remoteBackground", surface(sunken));
    put("statusBarItem.remoteForeground", muted.clone());
    put("statusBarItem.hoverBackground", tint(hover, 0.1));

    put("titleBar.activeBackground", surface(sunken));
    put("titleBar.activeForeground", muted.clone());
    put("titleBar.inactiveBackground", surface(sunken));
    put("titleBar.inactiveForeground", faint.clone());
    put("titleBar.border", hex(border));

    put("panel.background", surface(bg));
    put("panel.border", hex(border));
    put("panelTitle.activeForeground", hex(fg));
    put("panelTitle.inactiveForeground", faint.clone());
    put("panelTitle.activeBorder", hex(primary));

    put("editorGroupHeader.tabsBackground", surface(sunken));
    put("editorGroupHeader.tabsBorder", hex(border));
    put("editorGroupHeader.noTabsBackground", surface(sunken));
    put("editorGroup.border", hex(border));
    put("tab.activeBackground", tint(bg, 0.1));
    put("tab.activeForeground", hex(fg));
    put("tab.inactiveBackground", surface(sunken));
    put("tab.inactiveForeground", faint.clone());
    put("tab.border", hex(border));
    put("tab.activeBorderTop", hex(primary));
    put("tab.hoverBackground", tint(hover, 0.06));
    put("tab.unfocusedActiveBackground", tint(sunken, 0.05));

    put("list.activeSelectionBackground", tint(active, 0.16));
    put("list.activeSelectionForeground", hex(fg));
    put("list.inactiveSelectionBackground", tint(hover, 0.1));
    put("list.hoverBackground", tint(hover, 0.08));
    put("list.focusBackground", tint(active, 0.16));
    put("list.highlightForeground", hex(primary));
    put("list.errorForeground", on(accent.red, 4.5));
    put("list.warningForeground", on(accent.yellow, 4.5));
    put("tree.indentGuidesStroke", with_alpha(fg, 0.16));

    put("input.background", hex(raised));
    put("input.foreground", hex(fg));
    put("input.border", hex(border));
    put("input.placeholderForeground", faint.clone());
    put("inputOption.activeBorder", hex(primary));
    put("inputValidation.errorBackground", hex(mix(bg, accent.red, 0.3)));
    put("inputValidation.errorBorder", on(accent.red, 3.0));
    put("dropdown.background", hex(overlay));
    put("dropdown.foreground", hex(fg));
    put("dropdown.border", hex(border));

    put("button.background", hex(primary));
    put("button.foreground", ink(primary));
    put("button.hoverBackground", hex(shade(primary, 12)));
    put("button.secondaryBackground", hex(active));
    put("button.secondaryForeground", hex(fg));
    put("badge.background", hex(active));
    put("badge.foreground", hex(fg));
    put("progressBar.background", hex(primary));

    put("scrollbar.shadow", "#00000000".into());
    put("scrollbarSlider.background", with_alpha(fg, 0.14));
    put("scrollbarSlider.hoverBackground", with_alpha(fg, 0.22));
    put("scrollbarSlider.activeBackground", with_alpha(fg, 0.3));
    put("minimap.background", surface(bg));

    put("menu.background", hex(overlay));
    put("menu.foreground", hex(fg));
    put("menu.border", hex(border));
    put("menu.selectionBackground", hex(active));
    put("menubar.selectionBackground", hex(hover));

    put("notificationCenterHeader.background", hex(overlay));
    put("notifications.background", hex(overlay));
    put("notifications.border", hex(border));

    put("gitDecoration.modifiedResourceForeground", on(accent.yellow, 3.0));
    put("gitDecoration.deletedResourceForeground", on(accent.red, 3.0));
    put("gitDecoration.untrackedResourceForeground", on(accent.green, 3.0));
    put("gitDecoration.ignoredResourceForeground", faint.clone());
    put("gitDecoration.conflictingResourceForeground", on(accent.magenta, 3.0));

    put("peekView.border", hex(primary));
    put("peekViewEditor.background", hex(raised));
    put("peekViewResult.background", hex(sunken));
    put("peekViewTitle.background", hex(sunken));

    put("breadcrumb.foreground", faint.clone());
    put("breadcrumb.focusForeground", hex(fg));
    put("breadcrumb.background", surface(bg));

    put("terminal.background", surface(bg));
    put("terminal.foreground", hex(fg));
    put("terminalCursor.foreground", hex(primary));
    put("terminal.selectionBackground", with_alpha(primary, 0.3));
    put("terminal.border", hex(border));
    // Headers that stay in place while text scrolls beneath them are never see-through.
    let pinned = |solid: Rgb| if clear { with_alpha(bg, 0.85) } else { hex(solid) };
    put("editorStickyScroll.background", pinned(bg));
    put("editorStickyScrollHover.background", if clear { with_alpha(fg, 0.1) } else { hex(hover) });
    put("sideBarStickyScroll.background", pinned(sunken));
    put("panelStickyScroll.background", pinned(bg));

    for (name, &color) in ANSI_NAMES.iter().zip(&palette.ansi) {
        put(&format!("terminal.ansi{name}"), hex(color));
    }

    let token = |scopes: &[&str], color: Rgb| json!({"scope": scopes, "settings": {"foreground": on(color, 4.5)}});
    let comment = hex(legible(mix(fg, bg, 0.5), bg, 3.0));
    let token_colors = json!([
        {"scope": ["comment", "punctuation.definition.comment"], "settings": {"foreground": comment, "fontStyle": "italic"}},
        token(&["keyword", "storage", "storage.type", "keyword.control"], accent.red),
        token(&["string", "string.quoted", "punctuation.definition.string"], accent.green),
        token(&["constant.numeric", "constant.language", "constant.character"], accent.magenta),
        token(&["entity.name.function", "support.function", "meta.function-call"], accent.blue),
        token(&["entity.name.type", "entity.name.class", "support.class", "support.type"], accent.yellow),
        token(&["variable", "meta.definition.variable.name", "variable.other.readwrite"], fg),
        token(&["variable.parameter"], mix(fg, accent.cyan, 0.5)),
        token(&["entity.name.tag"], accent.red),
        token(&["entity.other.attribute-name"], accent.yellow),
        token(&["support.type.property-name", "meta.object-literal.key"], accent.cyan),
        token(&["punctuation", "meta.brace"], mix(fg, bg, 0.3)),
        token(&["invalid"], accent.red),
        {"scope": ["markup.heading"], "settings": {"foreground": on(accent.blue, 4.5), "fontStyle": "bold"}},
        {"scope": ["markup.italic"], "settings": {"fontStyle": "italic"}},
        {"scope": ["markup.bold"], "settings": {"fontStyle": "bold"}},
    ]);

    json!({
        "name": THEME_NAME,
        "type": if is_dark(bg) { "dark" } else { "light" },
        "semanticHighlighting": true,
        "colors": colors,
        "tokenColors": token_colors,
    })
}

pub const ANSI_NAMES: [&str; 16] = [
    "Black",
    "Red",
    "Green",
    "Yellow",
    "Blue",
    "Magenta",
    "Cyan",
    "White",
    "BrightBlack",
    "BrightRed",
    "BrightGreen",
    "BrightYellow",
    "BrightBlue",
    "BrightMagenta",
    "BrightCyan",
    "BrightWhite",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(text: &str) -> Vec<Rgb> {
        text.as_bytes()
            .chunks(6)
            .map(|c| std::array::from_fn(|i| u8::from_str_radix(std::str::from_utf8(&c[i * 2..i * 2 + 2]).unwrap(), 16).unwrap()))
            .collect()
    }

    /// `tests/golden/themes.txt` holds what the original generates: palette, its fingerprint, and
    /// a digest of the opaque and the transparent theme. Only the name is another one here.
    #[test]
    fn the_same_palette_gives_the_same_theme_as_the_original() {
        let digest = |theme: &Value| -> String {
            let mut theme = theme.clone();
            theme["name"] = json!("Terminal Code");
            Sha256::digest(theme.to_string().as_bytes()).iter().take(12).map(|b| format!("{b:02x}")).collect()
        };
        let golden = include_str!("../../tests/golden/themes.txt");
        let mut checked = 0;
        for line in golden.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let colors = unhex(fields[0]);
            let palette = Palette { background: colors[0], foreground: colors[1], ansi: colors[2..18].try_into().unwrap() };
            assert_eq!(palette_fingerprint(&palette), fields[1]);
            assert_eq!(digest(&generate_theme(&palette, false)), fields[2], "palette {}", fields[0]);
            assert_eq!(digest(&generate_theme(&palette, true)), fields[3], "transparent, palette {}", fields[0]);
            checked += 1;
        }
        assert_eq!(checked, 40);
    }
}

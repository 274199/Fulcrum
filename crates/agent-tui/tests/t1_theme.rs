use agent_tui::theme::{
    ColorCapability, InteractionState, ThemeError, ThemeFile, ThemeMode, ThemeRenderer,
    ThemeVariant, parse_colorfgbg,
};
use ratatui::style::Color;

fn rgb(hex: u32) -> Color {
    Color::Rgb(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    )
}

#[test]
fn builtin_opencode_theme_matches_spec_tokens() {
    let file = ThemeFile::builtin_opencode().expect("builtin theme parses");
    let dark = file.resolve(ThemeVariant::Dark).expect("dark resolves");
    let light = file.resolve(ThemeVariant::Light).expect("light resolves");

    assert_eq!(dark.variant(), ThemeVariant::Dark);
    assert_eq!(light.variant(), ThemeVariant::Light);

    let cases = [
        ("text.base", rgb(0xffffff), rgb(0x101010)),
        ("text.muted", rgb(0x808080), rgb(0x808080)),
        ("text.faint", rgb(0x808080), rgb(0x808080)),
        ("text.selection", rgb(0x7699fe), rgb(0x6c8ffe)),
        ("background.selection", rgb(0x7699fe), rgb(0x6c8ffe)),
        ("text.feedback.error", rgb(0xef6c6c), rgb(0xec6262)),
        ("text.feedback.warning", rgb(0xf5a742), rgb(0xd68c27)),
        ("text.feedback.success", rgb(0x9ee77a), rgb(0x62ec62)),
        ("text.feedback.info", rgb(0x7699fe), rgb(0x6c8ffe)),
        ("background.base", rgb(0x080808), rgb(0xffffff)),
        ("background.raised.base", rgb(0x141414), rgb(0xf2f2f2)),
        ("background.raised.high", rgb(0x202020), rgb(0xeeeeee)),
        ("background.raised.max", rgb(0x303030), rgb(0xe6e6e6)),
        (
            "background.action.destructive",
            rgb(0xef6c6c),
            rgb(0xec6262),
        ),
        ("text.action.destructive", rgb(0x080808), rgb(0x101010)),
        ("border.base", rgb(0x484848), rgb(0xb8b8b8)),
        ("scrollbar.base", rgb(0x606060), rgb(0xa0a0a0)),
        ("diff.text.added", rgb(0x4fd6be), rgb(0x1e725c)),
        ("diff.text.removed", rgb(0xc53b53), rgb(0xc53b53)),
        ("diff.background.added", rgb(0x20303b), rgb(0xd5e5d5)),
        ("diff.background.removed", rgb(0x37222c), rgb(0xf7d8db)),
        ("diff.background.context", rgb(0x141414), rgb(0xf2f2f2)),
        ("diff.highlight.added", rgb(0xb8db87), rgb(0x4db380)),
        ("diff.highlight.removed", rgb(0xe26a75), rgb(0xf52a65)),
        ("diff.lineNumber.text", rgb(0x8f8f8f), rgb(0x595959)),
        ("syntax.comment", rgb(0x808080), rgb(0x8a8a8a)),
        ("syntax.keyword", rgb(0x9d7cd8), rgb(0xd68c27)),
        ("syntax.function", rgb(0xfab283), rgb(0x3b7dd8)),
        ("syntax.variable", rgb(0xe06c75), rgb(0xd1383d)),
        ("syntax.string", rgb(0x7fd88f), rgb(0x3d9a57)),
        ("syntax.number", rgb(0xf5a742), rgb(0xd68c27)),
        ("syntax.type", rgb(0xe5c07b), rgb(0xb0851f)),
        ("syntax.operator", rgb(0x56b6c2), rgb(0x318795)),
        ("syntax.punctuation", rgb(0xeeeeee), rgb(0x1a1a1a)),
        ("markdown.text", rgb(0xeeeeee), rgb(0x101010)),
        ("markdown.heading", rgb(0x9d7cd8), rgb(0x9d7cd8)),
        ("@dialog.background.base", rgb(0x141414), rgb(0xf2f2f2)),
    ];
    for (token, dark_expected, light_expected) in cases {
        assert_eq!(dark.color(token, None), Some(dark_expected), "dark {token}");
        assert_eq!(
            light.color(token, None),
            Some(light_expected),
            "light {token}"
        );
    }

    assert_eq!(
        dark.color("text.action.primary", Some(InteractionState::Selected)),
        Some(rgb(0x7699fe))
    );
    assert_eq!(
        light.color("text.action.primary", Some(InteractionState::Selected)),
        Some(rgb(0x6c8ffe))
    );
    assert_eq!(
        dark.color("text.action.secondary", Some(InteractionState::Focused)),
        Some(rgb(0x93a2b7))
    );
    assert_eq!(
        light.color("text.action.secondary", Some(InteractionState::Focused)),
        Some(rgb(0x6e7380))
    );
    assert_eq!(
        dark.color("background.action.primary", Some(InteractionState::Focused)),
        Some(rgb(0x23344b))
    );
    assert_eq!(
        light.color("background.action.primary", Some(InteractionState::Focused)),
        Some(rgb(0xd3ddf8))
    );
    assert_eq!(dark.hue("gray", "300"), Some(rgb(0x808080)));
    assert_eq!(dark.hue("blue", "400"), Some(rgb(0x7699fe)));
    assert_eq!(dark.hue("accent", "400"), Some(rgb(0x7699fe)));
    assert_eq!(dark.hue("interactive", "400"), Some(rgb(0x7699fe)));
    assert_eq!(dark.hue("neutral", "200"), Some(rgb(0xb0b0b0)));
    assert_eq!(dark.color("@dialog.text.muted", None), Some(rgb(0xb0b0b0)));
}

#[test]
fn hex_formats_references_and_transparent_resolve() {
    let json = r##"{
      "base": {
        "text": {
          "base": "#abc",
          "muted": "$hue.blue.400",
          "faint": "$text.muted",
          "selection": "#12345678",
          "transparent": "transparent"
        }
      },
      "dark": { "hue": { "blue": { "400": "#7699fe" } } },
      "light": { "hue": { "blue": { "400": "#6c8ffe" } } }
    }"##;
    let file = ThemeFile::parse(json).expect("custom theme");
    let dark = file.resolve(ThemeVariant::Dark).expect("dark");
    let light = file.resolve(ThemeVariant::Light).expect("light");
    assert_eq!(dark.color("text.base", None), Some(rgb(0xaabbcc)));
    assert_eq!(dark.color("text.muted", None), Some(rgb(0x7699fe)));
    assert_eq!(dark.color("text.faint", None), Some(rgb(0x7699fe)));
    assert_eq!(dark.color("text.selection", None), Some(rgb(0x123456)));
    assert_eq!(dark.color("text.transparent", None), Some(Color::Reset));
    assert_eq!(light.color("text.muted", None), Some(rgb(0x6c8ffe)));
}

#[test]
fn invalid_themes_report_useful_errors() {
    let missing = ThemeFile::parse(r##"{ "base": {}, "dark": {}, "light": {} }"##);
    let resolved = missing
        .expect("empty sections parse")
        .resolve(ThemeVariant::Dark)
        .expect("empty theme resolves");
    assert_eq!(resolved.color("text.base", None), None);

    let invalid = ThemeFile::parse(
        r##"{ "base": { "text": { "base": "#zzzzzz" } }, "dark": {}, "light": {} }"##,
    )
    .expect("syntax ok")
    .resolve(ThemeVariant::Dark)
    .expect_err("bad color must fail");
    assert!(matches!(invalid, ThemeError::InvalidColor(_)));

    let missing_ref = ThemeFile::parse(
        r##"{ "base": { "text": { "base": "$text.nope" } }, "dark": {}, "light": {} }"##,
    )
    .expect("syntax ok")
    .resolve(ThemeVariant::Dark)
    .expect_err("missing reference must fail");
    assert!(matches!(missing_ref, ThemeError::MissingToken(_)));

    let cycle =
        ThemeFile::parse(r##"{ "base": { "a": "$b", "b": "$a" }, "dark": {}, "light": {} }"##)
            .expect("syntax ok")
            .resolve(ThemeVariant::Dark)
            .expect_err("cycle must fail");
    assert!(matches!(cycle, ThemeError::Cycle(_)));

    let missing_hue =
        ThemeFile::parse(r##"{ "base": { "a": "$hue.nope.400" }, "dark": {}, "light": {} }"##)
            .expect("syntax ok")
            .resolve(ThemeVariant::Dark)
            .expect_err("missing hue must fail");
    assert!(matches!(missing_hue, ThemeError::MissingHue(_)));

    assert!(matches!(
        ThemeFile::parse("not json"),
        Err(ThemeError::InvalidJson(_))
    ));
    assert!(matches!(
        ThemeFile::parse(r##"{ "base": {} }"##),
        Err(ThemeError::MissingSection(_))
    ));
}

#[test]
fn color_capabilities_degrade_and_no_color_is_monochrome() {
    assert_eq!(
        ColorCapability::detect(true, Some("truecolor"), Some("xterm-256color")),
        ColorCapability::NoColor
    );
    assert_eq!(
        ColorCapability::detect(false, Some("truecolor"), Some("xterm-256color")),
        ColorCapability::TrueColor
    );
    assert_eq!(
        ColorCapability::detect(false, Some("24bit"), None),
        ColorCapability::TrueColor
    );
    assert_eq!(
        ColorCapability::detect(false, None, Some("xterm-256color")),
        ColorCapability::Ansi256
    );
    assert_eq!(
        ColorCapability::detect(false, None, Some("xterm")),
        ColorCapability::Ansi16
    );

    let foreground = Color::Rgb(0x76, 0x99, 0xfe);
    assert_eq!(ColorCapability::TrueColor.quantize(foreground), foreground);
    assert_eq!(ColorCapability::NoColor.quantize(foreground), Color::Reset);
    assert!(matches!(
        ColorCapability::Ansi256.quantize(foreground),
        Color::Indexed(_)
    ));
    assert_eq!(
        ColorCapability::Ansi16.quantize(Color::Rgb(0xff, 0xff, 0xff)),
        Color::White
    );
    assert_eq!(
        ColorCapability::Ansi16.quantize(Color::Rgb(0, 0, 0)),
        Color::Black
    );
    assert_eq!(
        ColorCapability::Ansi16.quantize(Color::Rgb(0xff, 0, 0)),
        Color::LightRed
    );

    let file = ThemeFile::builtin_opencode().expect("builtin theme");
    let dark = file.resolve(ThemeVariant::Dark).expect("dark");
    let renderer = ThemeRenderer::new(dark, ColorCapability::NoColor);
    assert_eq!(renderer.color("text.base", None), Color::Reset);
    assert_eq!(renderer.color("background.base", None), Color::Reset);
}

#[test]
fn theme_mode_resolution_and_system_probe_fallback() {
    assert_eq!(
        ThemeMode::System.resolve(Some(ThemeVariant::Light)),
        ThemeVariant::Light
    );
    assert_eq!(ThemeMode::System.resolve(None), ThemeVariant::Dark);
    assert_eq!(
        ThemeMode::Dark.resolve(Some(ThemeVariant::Light)),
        ThemeVariant::Dark
    );
    assert_eq!(
        ThemeMode::Light.resolve(Some(ThemeVariant::Dark)),
        ThemeVariant::Light
    );
    assert_eq!(parse_colorfgbg("0;15"), Some(ThemeVariant::Light));
    assert_eq!(parse_colorfgbg("15;0"), Some(ThemeVariant::Dark));
    assert_eq!(parse_colorfgbg("not-a-value"), None);
}

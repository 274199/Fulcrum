//! Theme JSON loading, reference resolution and color capability degradation.

use ratatui::style::Color;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ThemeError {
    #[error("invalid theme JSON: {0}")]
    InvalidJson(String),
    #[error("theme node must be an object or string at {0}")]
    InvalidNode(String),
    #[error("theme is missing section: {0}")]
    MissingSection(String),
    #[error("invalid color value: {0}")]
    InvalidColor(String),
    #[error("missing theme token: {0}")]
    MissingToken(String),
    #[error("missing theme hue: {0}")]
    MissingHue(String),
    #[error("cyclic theme reference: {0}")]
    Cycle(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemeVariant {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn resolve(self, system: Option<ThemeVariant>) -> ThemeVariant {
        match self {
            Self::System => system.unwrap_or(ThemeVariant::Dark),
            Self::Dark => ThemeVariant::Dark,
            Self::Light => ThemeVariant::Light,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InteractionState {
    Hovered,
    Focused,
    Pressed,
    Selected,
    Disabled,
}

impl InteractionState {
    pub fn key(self) -> &'static str {
        match self {
            Self::Hovered => "$hovered",
            Self::Focused => "$focused",
            Self::Pressed => "$pressed",
            Self::Selected => "$selected",
            Self::Disabled => "$disabled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorCapability {
    TrueColor,
    Ansi256,
    Ansi16,
    NoColor,
}

impl ColorCapability {
    pub fn detect(no_color: bool, colorterm: Option<&str>, term: Option<&str>) -> Self {
        if no_color {
            return Self::NoColor;
        }
        let colorterm = colorterm.unwrap_or_default().to_ascii_lowercase();
        let term = term.unwrap_or_default().to_ascii_lowercase();
        if colorterm.contains("truecolor") || colorterm.contains("24bit") {
            Self::TrueColor
        } else if colorterm.contains("256") || term.contains("256color") {
            Self::Ansi256
        } else {
            Self::Ansi16
        }
    }

    pub fn from_env() -> Self {
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
        let colorterm = std::env::var("COLORTERM").ok();
        let term = std::env::var("TERM").ok();
        Self::detect(no_color, colorterm.as_deref(), term.as_deref())
    }

    pub fn quantize(self, color: Color) -> Color {
        match self {
            Self::TrueColor => color,
            Self::NoColor => Color::Reset,
            Self::Ansi256 => match color {
                Color::Rgb(r, g, b) => Color::Indexed(nearest_xterm256((r, g, b))),
                other => other,
            },
            Self::Ansi16 => match color {
                Color::Rgb(r, g, b) => nearest_ansi16((r, g, b)).1,
                other => other,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct ThemeFile {
    base_tokens: BTreeMap<String, String>,
    dark_hues: BTreeMap<String, String>,
    light_hues: BTreeMap<String, String>,
    dark_overrides: BTreeMap<String, String>,
    light_overrides: BTreeMap<String, String>,
}

impl ThemeFile {
    pub fn parse(json: &str) -> Result<Self, ThemeError> {
        let value: Value = serde_json::from_str(json)
            .map_err(|error| ThemeError::InvalidJson(error.to_string()))?;
        let root = value
            .as_object()
            .ok_or_else(|| ThemeError::InvalidJson("root must be an object".to_owned()))?;
        let mut base_tokens = BTreeMap::new();
        let base = root
            .get("base")
            .ok_or_else(|| ThemeError::MissingSection("base".to_owned()))?;
        flatten_node(base, "", &mut base_tokens)?;

        let dark = root
            .get("dark")
            .ok_or_else(|| ThemeError::MissingSection("dark".to_owned()))?;
        let light = root
            .get("light")
            .ok_or_else(|| ThemeError::MissingSection("light".to_owned()))?;
        let dark_map = flatten_map(dark)?;
        let light_map = flatten_map(light)?;
        let (dark_hues, dark_overrides) = split_hues(dark_map);
        let (light_hues, light_overrides) = split_hues(light_map);

        Ok(Self {
            base_tokens,
            dark_hues,
            light_hues,
            dark_overrides,
            light_overrides,
        })
    }

    pub fn builtin_opencode() -> Result<Self, ThemeError> {
        Self::parse(include_str!("../assets/theme/opencode.json"))
    }

    pub fn resolve(&self, variant: ThemeVariant) -> Result<ResolvedTheme, ThemeError> {
        let mut token_raw = self.base_tokens.clone();
        let (hue_raw, overrides) = match variant {
            ThemeVariant::Dark => (&self.dark_hues, &self.dark_overrides),
            ThemeVariant::Light => (&self.light_hues, &self.light_overrides),
        };
        token_raw.extend(overrides.iter().map(|(k, v)| (k.clone(), v.clone())));

        let mut resolver = Resolver {
            token_raw,
            hue_raw: hue_raw.clone(),
            tokens: BTreeMap::new(),
            hues: BTreeMap::new(),
        };
        let token_keys: Vec<String> = resolver.token_raw.keys().cloned().collect();
        for key in &token_keys {
            resolver.resolve_token(key)?;
        }
        let hue_keys: Vec<String> = resolver.hue_raw.keys().cloned().collect();
        for key in &hue_keys {
            let (name, step) = key
                .rsplit_once('.')
                .ok_or_else(|| ThemeError::InvalidColor(format!("hue key {key}")))?;
            let mut stack = Vec::new();
            resolver.resolve_hue(name, step, &mut stack)?;
        }

        Ok(ResolvedTheme {
            variant,
            tokens: resolver.tokens,
            hues: resolver.hues,
        })
    }
}

fn flatten_map(value: &Value) -> Result<BTreeMap<String, String>, ThemeError> {
    match value {
        Value::Object(_) => {
            let mut out = BTreeMap::new();
            flatten_node(value, "", &mut out)?;
            Ok(out)
        }
        _ => Err(ThemeError::InvalidNode("mode".to_owned())),
    }
}

fn flatten_node(
    value: &Value,
    prefix: &str,
    out: &mut BTreeMap<String, String>,
) -> Result<(), ThemeError> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten_node(child, &path, out)?;
            }
            Ok(())
        }
        Value::String(text) => {
            out.insert(prefix.to_owned(), text.clone());
            Ok(())
        }
        Value::Null => Ok(()),
        _ => Err(ThemeError::InvalidNode(prefix.to_owned())),
    }
}

fn split_hues(
    map: BTreeMap<String, String>,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut hues = BTreeMap::new();
    let mut tokens = BTreeMap::new();
    for (key, value) in map {
        if let Some(hue) = key.strip_prefix("hue.") {
            hues.insert(hue.to_owned(), value);
        } else {
            tokens.insert(key, value);
        }
    }
    (hues, tokens)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTheme {
    variant: ThemeVariant,
    tokens: BTreeMap<String, Color>,
    hues: BTreeMap<String, Color>,
}

impl ResolvedTheme {
    pub fn variant(&self) -> ThemeVariant {
        self.variant
    }

    pub fn color(&self, path: &str, state: Option<InteractionState>) -> Option<Color> {
        if let Some(state) = state {
            let key = format!("{path}.{}", state.key());
            if let Some(color) = self.tokens.get(&key) {
                return Some(*color);
            }
        }
        self.tokens.get(path).copied()
    }

    pub fn hue(&self, name: &str, step: &str) -> Option<Color> {
        let canonical = match name {
            "accent" | "interactive" => "blue",
            "neutral" => "gray",
            other => other,
        };
        self.hues.get(&format!("{canonical}.{step}")).copied()
    }

    pub fn token_names(&self) -> impl Iterator<Item = &str> {
        self.tokens.keys().map(String::as_str)
    }
}

struct Resolver {
    token_raw: BTreeMap<String, String>,
    hue_raw: BTreeMap<String, String>,
    tokens: BTreeMap<String, Color>,
    hues: BTreeMap<String, Color>,
}

impl Resolver {
    fn resolve_token(&mut self, path: &str) -> Result<Color, ThemeError> {
        if let Some(color) = self.tokens.get(path) {
            return Ok(*color);
        }
        let mut stack = Vec::new();
        self.resolve_token_inner(path, &mut stack)
    }

    fn resolve_token_inner(
        &mut self,
        path: &str,
        stack: &mut Vec<String>,
    ) -> Result<Color, ThemeError> {
        if let Some(color) = self.tokens.get(path) {
            return Ok(*color);
        }
        let marker = format!("token:{path}");
        if stack.contains(&marker) {
            return Err(ThemeError::Cycle(path.to_owned()));
        }
        let raw = self
            .token_raw
            .get(path)
            .cloned()
            .ok_or_else(|| ThemeError::MissingToken(path.to_owned()))?;
        stack.push(marker);
        let color = self.resolve_value(&raw, stack);
        stack.pop();
        let color = color?;
        self.tokens.insert(path.to_owned(), color);
        Ok(color)
    }

    fn resolve_hue(
        &mut self,
        name: &str,
        step: &str,
        stack: &mut Vec<String>,
    ) -> Result<Color, ThemeError> {
        let canonical = match name {
            "accent" | "interactive" => "blue",
            "neutral" => "gray",
            other => other,
        };
        let key = format!("{canonical}.{step}");
        if let Some(color) = self.hues.get(&key) {
            return Ok(*color);
        }
        let marker = format!("hue:{key}");
        if stack.contains(&marker) {
            return Err(ThemeError::Cycle(key));
        }
        let raw = self
            .hue_raw
            .get(&key)
            .cloned()
            .ok_or_else(|| ThemeError::MissingHue(key.clone()))?;
        stack.push(marker);
        let color = self.resolve_value(&raw, stack);
        stack.pop();
        let color = color?;
        self.hues.insert(key, color);
        Ok(color)
    }

    fn resolve_value(&mut self, raw: &str, stack: &mut Vec<String>) -> Result<Color, ThemeError> {
        if let Some(hex) = raw.strip_prefix('#') {
            return parse_hex(hex);
        }
        if raw == "transparent" {
            return Ok(Color::Reset);
        }
        if let Some(hue_ref) = raw.strip_prefix("$hue.") {
            let (name, step) = hue_ref
                .rsplit_once('.')
                .ok_or_else(|| ThemeError::InvalidColor(raw.to_owned()))?;
            return self.resolve_hue(name, step, stack);
        }
        if let Some(token_ref) = raw.strip_prefix('$') {
            return self.resolve_token_inner(token_ref, stack);
        }
        Err(ThemeError::InvalidColor(raw.to_owned()))
    }
}

fn parse_hex(hex: &str) -> Result<Color, ThemeError> {
    let digits = hex.as_bytes();
    if !digits.iter().all(u8::is_ascii_hexdigit) {
        return Err(ThemeError::InvalidColor(format!("#{hex}")));
    }
    let expanded = match digits.len() {
        3 => format!(
            "{}{}{}{}{}{}",
            digits[0] as char,
            digits[0] as char,
            digits[1] as char,
            digits[1] as char,
            digits[2] as char,
            digits[2] as char
        ),
        4 => format!(
            "{}{}{}{}{}{}",
            digits[0] as char,
            digits[0] as char,
            digits[1] as char,
            digits[1] as char,
            digits[2] as char,
            digits[2] as char
        ),
        6 | 8 => hex[..6].to_owned(),
        _ => return Err(ThemeError::InvalidColor(format!("#{hex}"))),
    };
    let r = u8::from_str_radix(&expanded[0..2], 16)
        .map_err(|_| ThemeError::InvalidColor(format!("#{hex}")))?;
    let g = u8::from_str_radix(&expanded[2..4], 16)
        .map_err(|_| ThemeError::InvalidColor(format!("#{hex}")))?;
    let b = u8::from_str_radix(&expanded[4..6], 16)
        .map_err(|_| ThemeError::InvalidColor(format!("#{hex}")))?;
    Ok(Color::Rgb(r, g, b))
}

#[derive(Debug)]
pub struct ThemeRenderer {
    theme: ResolvedTheme,
    capability: ColorCapability,
    cache: RefCell<HashMap<(String, Option<InteractionState>), Color>>,
}

impl ThemeRenderer {
    pub fn new(theme: ResolvedTheme, capability: ColorCapability) -> Self {
        Self {
            theme,
            capability,
            cache: RefCell::new(HashMap::new()),
        }
    }

    pub fn theme(&self) -> &ResolvedTheme {
        &self.theme
    }

    pub fn capability(&self) -> ColorCapability {
        self.capability
    }

    pub fn color(&self, path: &str, state: Option<InteractionState>) -> Color {
        let key = (path.to_owned(), state);
        if let Some(color) = self.cache.borrow().get(&key) {
            return *color;
        }
        let resolved = self.theme.color(path, state);
        let quantized = self.capability.quantize(resolved.unwrap_or(Color::Reset));
        self.cache.borrow_mut().insert(key, quantized);
        quantized
    }
}

pub fn detect_system_variant() -> Option<ThemeVariant> {
    std::env::var("COLORFGBG")
        .ok()
        .as_deref()
        .and_then(parse_colorfgbg)
}

pub fn parse_colorfgbg(value: &str) -> Option<ThemeVariant> {
    let background = value.rsplit(';').next()?.trim().parse::<u8>().ok()?;
    Some(if background >= 7 {
        ThemeVariant::Light
    } else {
        ThemeVariant::Dark
    })
}

fn ansi16_rgb(index: u8) -> (u8, u8, u8) {
    const PALETTE: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (128, 0, 0),
        (0, 128, 0),
        (128, 128, 0),
        (0, 0, 128),
        (128, 0, 128),
        (0, 128, 128),
        (192, 192, 192),
        (128, 128, 128),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (0, 0, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    PALETTE[usize::from(index)]
}

fn ansi16_color(index: u8) -> Color {
    const COLORS: [Color; 16] = [
        Color::Black,
        Color::Red,
        Color::Green,
        Color::Yellow,
        Color::Blue,
        Color::Magenta,
        Color::Cyan,
        Color::Gray,
        Color::DarkGray,
        Color::LightRed,
        Color::LightGreen,
        Color::LightYellow,
        Color::LightBlue,
        Color::LightMagenta,
        Color::LightCyan,
        Color::White,
    ];
    COLORS[usize::from(index)]
}

fn nearest_ansi16(rgb: (u8, u8, u8)) -> (u8, Color) {
    let (mut best_index, mut best_distance) = (0u8, u32::MAX);
    for index in 0u8..=15 {
        let candidate = ansi16_rgb(index);
        let distance = rgb_distance(rgb, candidate);
        if distance < best_distance {
            best_index = index;
            best_distance = distance;
        }
    }
    (best_index, ansi16_color(best_index))
}

fn nearest_xterm256(rgb: (u8, u8, u8)) -> u8 {
    let mut best_index = 0u8;
    let mut best_distance = u32::MAX;
    for index in 0u8..=255 {
        let candidate = xterm256_rgb(index);
        let distance = rgb_distance(rgb, candidate);
        if distance < best_distance {
            best_index = index;
            best_distance = distance;
        }
    }
    best_index
}

fn xterm256_rgb(index: u8) -> (u8, u8, u8) {
    if index < 16 {
        return ansi16_rgb(index);
    }
    if index < 232 {
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        let index = usize::from(index - 16);
        return (
            LEVELS[index / 36],
            LEVELS[(index % 36) / 6],
            LEVELS[index % 6],
        );
    }
    let value = 8 + (index - 232) * 10;
    (value, value, value)
}

fn rgb_distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let dr = i32::from(a.0) - i32::from(b.0);
    let dg = i32::from(a.1) - i32::from(b.1);
    let db = i32::from(a.2) - i32::from(b.2);
    (dr * dr + dg * dg + db * db) as u32
}

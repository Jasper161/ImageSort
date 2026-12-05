use eframe::egui::{self, Color32, Stroke};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Theme {
    #[default]
    Classic,
    Gray,
    BlackOrange,
    Light,
}

impl Theme {
    pub const ALL: [Self; 4] = [Self::Classic, Self::Gray, Self::BlackOrange, Self::Light];

    pub fn code(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Gray => "codex", // Preserve the saved value for the renamed gray theme.
            Self::BlackOrange => "black_orange",
            Self::Light => "light",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|theme| theme.code() == code)
    }

    pub fn current(ctx: &egui::Context) -> Self {
        ctx.data(|data| data.get_temp(egui::Id::new("ui-theme")).unwrap_or_default())
    }

    pub fn apply(self, ctx: &egui::Context) {
        let mode = match self {
            Self::Classic | Self::Gray | Self::BlackOrange => egui::Theme::Dark,
            Self::Light => egui::Theme::Light,
        };
        ctx.set_theme(mode);
        ctx.set_visuals_of(mode, visuals(self, mode));
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("ui-theme"), self));
        ctx.request_repaint();
    }

    pub fn palette(self) -> &'static Palette {
        match self {
            Self::Classic => &CLASSIC,
            Self::Gray => &GRAY,
            Self::BlackOrange => &BLACK_ORANGE,
            Self::Light => &LIGHT,
        }
    }
}

pub struct Palette {
    pub viewer: Color32,
    pub panel: Color32,
    pub toolbar: Color32,
    pub inset: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub selected: Color32,
    pub button: Color32,
    pub button_hover: Color32,
    pub button_hover_border: Color32,
    pub button_active: Color32,
    pub histogram: Color32,
}

const CLASSIC: Palette = Palette {
    viewer: Color32::from_rgb(22, 23, 25),
    panel: Color32::from_rgb(31, 36, 43),
    toolbar: Color32::from_rgb(42, 48, 58),
    inset: Color32::from_rgb(23, 29, 37),
    border: Color32::from_rgb(59, 69, 84),
    text: Color32::from_rgb(236, 241, 247),
    muted: Color32::from_rgb(172, 183, 199),
    accent: Color32::from_rgb(159, 195, 247),
    success: Color32::from_rgb(138, 207, 165),
    warning: Color32::from_rgb(230, 183, 124),
    error: Color32::from_rgb(246, 154, 151),
    selected: Color32::from_rgb(45, 63, 87),
    button: Color32::from_rgb(47, 55, 67),
    button_hover: Color32::from_rgb(58, 69, 84),
    button_hover_border: Color32::from_rgb(100, 122, 150),
    button_active: Color32::from_rgb(43, 61, 84),
    histogram: Color32::from_rgb(31, 33, 36),
};

const GRAY: Palette = Palette {
    viewer: Color32::from_gray(23),
    panel: Color32::from_gray(30),
    toolbar: Color32::from_gray(35),
    inset: Color32::from_gray(27),
    border: Color32::from_gray(57),
    text: Color32::from_gray(237),
    muted: Color32::from_gray(166),
    accent: Color32::from_gray(220),
    selected: Color32::from_gray(57),
    button: Color32::from_gray(47),
    button_hover: Color32::from_gray(58),
    button_hover_border: Color32::from_gray(91),
    button_active: Color32::from_gray(67),
    histogram: Color32::from_gray(30),
    ..CLASSIC
};

const BLACK_ORANGE: Palette = Palette {
    viewer: Color32::from_rgb(0x0b, 0x0b, 0x0f),
    panel: Color32::from_rgb(0x14, 0x14, 0x19),
    toolbar: Color32::from_rgb(0x1a, 0x19, 0x1f),
    inset: Color32::from_rgb(0x10, 0x10, 0x14),
    border: Color32::from_rgb(0x34, 0x30, 0x37),
    text: Color32::from_gray(0xe6),
    muted: Color32::from_rgb(0xab, 0xa6, 0xa8),
    accent: Color32::from_rgb(0xf9, 0xb9, 0x8c),
    selected: Color32::from_rgb(0x3c, 0x2b, 0x25),
    button: Color32::from_rgb(0x24, 0x22, 0x28),
    button_hover: Color32::from_rgb(0x31, 0x2b, 0x30),
    button_hover_border: Color32::from_rgb(0x77, 0x57, 0x47),
    button_active: Color32::from_rgb(0x44, 0x30, 0x27),
    histogram: Color32::from_rgb(0x16, 0x15, 0x1a),
    ..CLASSIC
};

const LIGHT: Palette = Palette {
    viewer: Color32::from_gray(242),
    panel: Color32::from_gray(250),
    toolbar: Color32::WHITE,
    inset: Color32::from_gray(245),
    border: Color32::from_gray(199),
    text: Color32::from_gray(32),
    muted: Color32::from_gray(87),
    accent: Color32::from_rgb(31, 83, 147),
    success: Color32::from_rgb(27, 105, 61),
    warning: Color32::from_rgb(125, 75, 17),
    error: Color32::from_rgb(167, 42, 42),
    selected: Color32::from_rgb(224, 236, 251),
    button: Color32::from_gray(245),
    button_hover: Color32::from_gray(233),
    button_hover_border: Color32::from_gray(163),
    button_active: Color32::from_rgb(213, 228, 248),
    histogram: Color32::from_gray(250),
};

fn visuals(theme: Theme, mode: egui::Theme) -> egui::Visuals {
    let colors = theme.palette();
    let mut visuals = match mode {
        egui::Theme::Dark => egui::Visuals::dark(),
        egui::Theme::Light => egui::Visuals::light(),
    };
    visuals.override_text_color = Some(colors.text);
    visuals.weak_text_color = Some(colors.muted);
    visuals.faint_bg_color = colors.inset;
    visuals.extreme_bg_color = colors.inset;
    if theme == Theme::Classic {
        visuals.text_edit_bg_color = Some(colors.viewer);
    }
    visuals.panel_fill = colors.panel;
    visuals.window_fill = colors.toolbar;
    visuals.window_stroke = Stroke::new(1.0_f32, colors.border);
    visuals.error_fg_color = colors.error;
    visuals.warn_fg_color = colors.warning;
    visuals.selection.bg_fill = colors.selected;
    visuals.selection.stroke = Stroke::new(1.0_f32, colors.accent);

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, colors.border);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, colors.muted);
    widgets.inactive = widget(colors.button, colors.border, colors.text);
    widgets.hovered = widget(colors.button_hover, colors.button_hover_border, colors.text);
    widgets.active = widget(colors.button_active, colors.accent, colors.text);
    widgets.open = widgets.active;
    visuals
}

pub(crate) fn widget(fill: Color32, outline: Color32, text: Color32) -> egui::style::WidgetVisuals {
    egui::style::WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: Stroke::new(1.0_f32, outline),
        corner_radius: 6.into(),
        fg_stroke: Stroke::new(1.0_f32, text),
        expansion: 0.0,
    }
}

use std::path::Path;

use eframe::egui;

use crate::import::FolderKind;
use crate::language::Language;
use crate::ui as chrome;

use super::settings;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Startup {
    Restoring,
    Welcome,
    Workspace,
    Home,
}

impl Startup {
    pub fn restored(&mut self, has_previous_setup: bool, start_on_home: bool) {
        if *self == Self::Restoring {
            *self = match (has_previous_setup, start_on_home) {
                (true, true) => Self::Home,
                (true, false) => Self::Workspace,
                (false, _) => Self::Welcome,
            };
        }
    }

    pub fn folders_ready(&mut self, has_source: bool, has_destination: bool) {
        if *self == Self::Welcome && has_source && has_destination {
            *self = Self::Workspace;
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum Action {
    Choose(FolderKind),
    Settings,
    Review,
    Workspace,
}

pub(super) fn button(ui: &mut egui::Ui, language: Language, enabled: bool) -> bool {
    let hint = language.text("Back to Home", "Zurück zum Startbildschirm");
    let response = chrome::button(ui, enabled, chrome::ButtonKind::Quiet, "", 36.0, hint);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, hint));
    let colors = chrome::palette(ui.ctx());
    let color = if response.hovered() || response.has_focus() {
        colors.accent
    } else {
        colors.muted
    };
    let center = response.rect.center();
    let stroke = egui::Stroke::new(1.5_f32, color);
    for outline in [
        &[(-8.0, 0.0), (0.0, -7.0), (8.0, 0.0)][..],
        &[
            (-6.0, -1.0),
            (-6.0, 7.0),
            (-2.0, 7.0),
            (-2.0, 2.0),
            (2.0, 2.0),
            (2.0, 7.0),
            (6.0, 7.0),
            (6.0, -1.0),
        ][..],
    ] {
        let points = outline
            .iter()
            .map(|&(x, y)| center + egui::vec2(x, y))
            .collect();
        ui.painter().add(egui::Shape::line(points, stroke));
    }
    if response.clicked_by(egui::PointerButton::Primary) {
        response.surrender_focus();
    }
    response.clicked()
}

pub(super) struct Screen<'a> {
    pub language: Language,
    pub source: Option<&'a Path>,
    pub destination: Option<&'a Path>,
    pub destination_enabled: bool,
    pub controls: bool,
    pub validating: bool,
    pub returning: bool,
    pub error: Option<&'a str>,
}

impl Screen<'_> {
    pub fn show(&self, ctx: &egui::Context) -> Option<Action> {
        let colors = chrome::palette(ctx);
        let language = self.language;
        let mut action = None;
        let margin = if ctx.screen_rect().width() < 700.0 {
            20
        } else {
            32
        };
        egui::CentralPanel::default()
            .frame(chrome::panel(colors.viewer, margin, 12))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.returning {
                        let label = language.text("Back to workspace", "Zurück zur Arbeitsansicht");
                        if chrome::button(ui, self.controls, chrome::ButtonKind::Secondary, label, 148.0, "").clicked() {
                            action = Some(Action::Workspace);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if settings::button(ui, language, self.controls, false, 116.0) {
                            action = Some(Action::Settings);
                        }
                    });
                });
                let available_height = ui.available_height();
                let compact = available_height < 360.0;
                let content_height = if compact { 236.0 } else { 352.0 };
                let status_space = if self.validating { 42.0 } else { 0.0 };
                let cards_top_space = ((available_height - content_height - status_space) * 0.46).max(4.0);
                let intro_space = if compact { 32.0 } else { 70.0 };
                let title_size = if compact { 24.0 } else { 34.0 };
                let card_gap = if compact { 12.0 } else { 26.0 };
                let subtitle = language.text(
                    "Choose a source for your photos and a separate destination for the ones you keep.",
                    "Wähle eine Quelle für deine Fotos und ein separates Ziel für die Bilder, die du behältst.",
                );
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        let spacing = ui.spacing().item_spacing.y;
                        let title_height = ui.fonts(|fonts| fonts.row_height(&egui::FontId::proportional(title_size)));
                        let subtitle_height = ui.painter().layout(
                            subtitle.to_owned(), egui::FontId::proportional(14.0), colors.muted, ui.available_width(),
                        ).size().y;
                        let cards_offset = cards_top_space + intro_space + title_height
                            + subtitle_height + 3.0 * spacing + card_gap;
                        let cards_top = ui.next_widget_position().y + cards_offset;
                        let width = ui.available_width().min(840.0);
                        self.show_intro(ui, cards_top, width, subtitle, compact);
                        ui.add_space(cards_offset);
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 0.0),
                            egui::Layout::left_to_right(egui::Align::Min),
                            |ui| {
                                let gap = if width < 600.0 { 12.0 } else { 20.0 };
                                ui.spacing_mut().item_spacing.x = gap;
                                let button_size = egui::vec2((width - gap) / 2.0, if compact { 72.0 } else { 110.0 });
                                for (kind, path, enabled, title, caption) in [
                                    (
                                        FolderKind::Source, self.source, self.controls,
                                        language.text("Choose source", "Quelle wählen"),
                                        language.text("Camera card or folder", "Speicherkarte oder Ordner"),
                                    ),
                                    (
                                        FolderKind::Destination, self.destination,
                                        self.controls && self.destination_enabled,
                                        language.text("Choose destination", "Ziel wählen"),
                                        language.text("Import folder", "Ordner für den Import"),
                                    ),
                                ] {
                                    if folder_button(ui, button_size, path, enabled, title, caption) {
                                        action = Some(Action::Choose(kind));
                                    }
                                }
                            },
                        );
                        ui.add_space(if compact { 6.0 } else { 14.0 });
                        let hint = if self.source.is_some() {
                            language.text("Continue to review", "Weiter zur Sichtung")
                        } else {
                            language.text("Choose a source first", "Wähle zuerst eine Quelle")
                        };
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, chrome::CONTROL_HEIGHT),
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if chrome::button(
                                    ui,
                                    self.controls && self.source.is_some(),
                                    chrome::ButtonKind::Keep,
                                    language.text("Continue", "Weiter"),
                                    180.0,
                                    hint,
                                ).clicked() {
                                    action = Some(Action::Review);
                                }
                            },
                        );
                        if self.validating {
                            ui.add_space(6.0);
                            ui.spinner().on_hover_text(language.text(
                                "Checking folder…", "Ordner wird geprüft…",
                            ));
                        }
                        if let Some(error) = self.error {
                            ui.colored_label(colors.error, error);
                        }
                    });
                });
            });
        action
    }

    fn show_intro(&self, ui: &egui::Ui, cards_top: f32, width: f32, subtitle: &str, compact: bool) {
        let colors = chrome::palette(ui.ctx());
        let title = self
            .language
            .text("Review and import photos", "Fotos sichten und importieren");
        let painter = ui.painter();
        let title = painter.layout(
            title.to_owned(),
            egui::FontId::proportional(if compact { 25.0 } else { 32.0 }),
            colors.text,
            width,
        );
        let subtitle = painter.layout(
            subtitle.to_owned(),
            egui::FontId::proportional(if compact { 13.0 } else { 15.0 }),
            colors.muted,
            width,
        );
        let line_gap = if compact { 4.0 } else { 8.0 };
        let text_height = title.size().y + line_gap + subtitle.size().y;
        let card_gap = if compact { 20.0 } else { 32.0 };
        let top = (cards_top - text_height - card_gap).max(ui.next_widget_position().y);
        let left = ui.max_rect().center().x - width / 2.0;
        let title_pos = egui::pos2(left, top);
        let subtitle_pos = title_pos + egui::vec2(0.0, title.size().y + line_gap);
        painter.galley(title_pos, title, colors.text);
        painter.galley(subtitle_pos, subtitle, colors.muted);
    }
}

fn folder_button(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    path: Option<&Path>,
    enabled: bool,
    title: &str,
    caption: &str,
) -> bool {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new("")
            .min_size(size)
            .corner_radius(12)
            .selected(path.is_some()),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));

    let colors = chrome::palette(ui.ctx());
    let rect = response.rect;
    let inset = if size.x < 280.0 { 14.0 } else { 24.0 };
    let painter = ui.painter_at(rect);
    let text_color = if enabled { colors.text } else { colors.muted };
    let text_left = rect.left() + inset;
    painter.text(
        egui::pos2(text_left, rect.center().y - 10.0),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(if size.x < 280.0 { 17.0 } else { 20.0 }),
        text_color,
    );
    let label = path
        .map(|path| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
        })
        .unwrap_or_else(|| caption.into());
    let mut caption = egui::text::LayoutJob::simple_singleline(
        label.into_owned(),
        egui::FontId::proportional(13.0),
        colors.muted,
    );
    caption.wrap.max_width = size.x - 2.0 * inset - 24.0;
    caption.wrap.max_rows = 1;
    caption.wrap.break_anywhere = true;
    let caption = painter.layout_job(caption);
    painter.galley(
        egui::pos2(text_left, rect.center().y + 13.0 - caption.size().y / 2.0),
        caption,
        colors.muted,
    );
    painter.text(
        egui::pos2(rect.right() - inset, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        "→",
        egui::FontId::proportional(18.0),
        if response.hovered() {
            colors.accent
        } else {
            colors.muted
        },
    );
    if response.has_focus() {
        painter.rect_stroke(
            rect.shrink(1.0),
            11,
            egui::Stroke::new(1.0_f32, colors.accent),
            egui::StrokeKind::Inside,
        );
    }

    let clicked = response.clicked();
    if let Some(path) = path {
        response.on_hover_text(path.display().to_string());
    }
    clicked
}

#[test]
fn onboarding_waits_for_restore_and_leaves_once_folders_are_ready() {
    let mut startup = Startup::Restoring;
    startup.folders_ready(true, true);
    assert!(startup == Startup::Restoring);
    startup.restored(false, false);
    assert!(startup == Startup::Welcome);
    startup.folders_ready(true, false);
    assert!(startup == Startup::Welcome);
    startup.folders_ready(true, true);
    assert!(startup == Startup::Workspace);
    startup.folders_ready(false, false);
    assert!(startup == Startup::Workspace);
    startup = Startup::Home;
    startup.folders_ready(true, true);
    assert!(startup == Startup::Home);

    let mut restored = Startup::Restoring;
    restored.restored(true, false);
    assert!(restored == Startup::Workspace);
    let mut restored_to_home = Startup::Restoring;
    restored_to_home.restored(true, true);
    restored_to_home.folders_ready(true, true);
    assert!(restored_to_home == Startup::Home);
}

#[test]
fn welcome_controls_fit_and_trigger_the_expected_actions() {
    use crate::theme::Theme;

    let minimum = egui::Vec2::from(crate::MIN_WINDOW_SIZE);
    for theme in Theme::ALL {
        for language in [Language::German, Language::English] {
            let ctx = egui::Context::default();
            chrome::install(&ctx);
            theme.apply(&ctx);
            let logo = ctx.load_texture(
                "title bar logo",
                egui::ColorImage::filled([1, 1], egui::Color32::WHITE),
                egui::TextureOptions::LINEAR,
            );
            for (has_source, returning, size) in [
                (false, false, minimum),
                (true, false, minimum),
                (true, true, minimum),
                (true, false, egui::vec2(1280.0, 800.0)),
            ] {
                let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                let screen = Screen {
                    language,
                    source: has_source.then(|| Path::new("source")),
                    destination: returning.then(|| Path::new("destination")),
                    destination_enabled: true,
                    controls: true,
                    validating: false,
                    returning,
                    error: None,
                };
                let frame = |events| {
                    let mut action = None;
                    let output = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(bounds),
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            super::title_bar::show(ctx, &logo);
                            action = screen.show(ctx);
                        },
                    );
                    (output, action)
                };
                frame(vec![]);
                let (output, _) = frame(vec![]);
                let heading =
                    language.text("Review and import photos", "Fotos sichten und importieren");
                let intro_bottom = output
                    .shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.job.text == heading => {
                            let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                            assert!(
                                clipped.clip_rect.contains_rect(rect),
                                "{heading} is clipped"
                            );
                            Some(rect.bottom())
                        }
                        _ => None,
                    })
                    .expect("welcome heading");
                let button_rect = |pos| {
                    output
                        .shapes
                        .iter()
                        .filter_map(|clipped| match &clipped.shape {
                            egui::Shape::Rect(shape) if shape.rect.contains(pos) => {
                                Some(shape.rect)
                            }
                            _ => None,
                        })
                        .min_by(|a, b| a.area().total_cmp(&b.area()))
                        .expect("button background")
                };
                let mut cards = egui::Rect::NOTHING;
                for (label, expected) in [
                    (
                        language.text("Choose source", "Quelle wählen"),
                        Action::Choose(FolderKind::Source),
                    ),
                    (
                        language.text("Choose destination", "Ziel wählen"),
                        Action::Choose(FolderKind::Destination),
                    ),
                    (language.text("Settings", "Einstellungen"), Action::Settings),
                    (language.text("Continue", "Weiter"), Action::Review),
                ]
                .into_iter()
                .chain(returning.then_some((
                    language.text("Back to workspace", "Zurück zur Arbeitsansicht"),
                    Action::Workspace,
                ))) {
                    let pos = output
                        .shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Text(text) if text.galley.job.text == label => {
                                let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                                assert!(
                                    bounds.contains_rect(rect)
                                        && clipped.clip_rect.contains_rect(rect),
                                    "{label} is clipped"
                                );
                                Some(rect.center())
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("missing {label}"));
                    if expected == Action::Workspace {
                        assert!(pos.x < bounds.center().x && pos.y < intro_bottom);
                    }
                    if matches!(expected, Action::Choose(_)) {
                        assert!(intro_bottom < pos.y);
                        cards = cards.union(button_rect(pos));
                    }
                    if expected == Action::Review {
                        let button = button_rect(pos);
                        assert!(button.top() > cards.bottom());
                        assert!((button.right() - cards.right()).abs() < 2.0);
                        assert!(bounds.contains_rect(button));
                    }
                    frame(vec![egui::Event::PointerMoved(pos)]);
                    let pointer = |pressed| egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    };
                    assert!(frame(vec![pointer(true)]).1.is_none());
                    let enabled = expected != Action::Review || has_source;
                    assert!(
                        frame(vec![pointer(false)]).1 == enabled.then_some(expected),
                        "{label} triggered an unexpected action"
                    );
                }
            }
        }
    }
}

use eframe::egui;

use crate::language::Language;
use crate::shortcuts::{Action, Shortcuts};
use crate::ui as chrome;

use super::Session;

fn search_id() -> egui::Id {
    egui::Id::new("source-photo-search")
}

impl Session {
    fn search_matches(&self, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let number = query
            .parse::<usize>()
            .ok()
            .and_then(|number| number.checked_sub(1))
            .filter(|&position| position < self.visible_count())
            .map(|position| self.visible_index(position));
        number
            .into_iter()
            .chain(
                (0..self.visible_count())
                    .map(|position| self.filmstrip_index(position))
                    .filter(|&index| {
                        Some(index) != number
                            && self.records[index].files().any(|file| {
                                file.name()
                                    .to_string_lossy()
                                    .to_lowercase()
                                    .contains(&query)
                            })
                    }),
            )
            .take(50)
            .collect()
    }

    pub(in crate::app) fn search_active(&self, ctx: &egui::Context) -> bool {
        self.search_open || ctx.memory(|memory| memory.has_focus(search_id()))
    }

    pub(in crate::app) fn search_has_keyboard_priority(&self, ctx: &egui::Context) -> bool {
        self.search_active(ctx) || ctx.memory(|memory| memory.had_focus_last_frame(search_id()))
    }

    pub(in crate::app) fn close_photo_search(&mut self, ctx: &egui::Context) {
        self.search_open = false;
        self.search_query.clear();
        ctx.memory_mut(|memory| memory.surrender_focus(search_id()));
    }

    pub(in crate::app) fn show_photo_search(&mut self, ui: &mut egui::Ui, controls: bool) {
        let ctx = ui.ctx().clone();
        let language = Language::current(&ctx);
        let shortcuts = Shortcuts::current(&ctx);
        let enabled = controls && !self.is_saving() && self.visible_count() > 0;
        let focus = enabled
            && !egui::Popup::is_any_open(&ctx)
            && ui.input_mut(|input| shortcuts.consume(input, Action::FocusSearch, false));
        let width = ui.available_width().clamp(0.0, 310.0);
        let input = ui
            .add_enabled(
                enabled,
                egui::TextEdit::singleline(&mut self.search_query)
                    .id(search_id())
                    .return_key(None)
                    .desired_width(width)
                    .min_size(egui::vec2(width, chrome::CONTROL_HEIGHT))
                    .vertical_align(egui::Align::Center)
                    .hint_text(language.text("Search photos…", "Fotos suchen…")),
            )
            .on_hover_text(shortcuts.hint(
                Action::FocusSearch,
                language,
                language.text(
                    "Search the current view by filename or photo number",
                    "Aktuelle Ansicht nach Dateiname oder Bildnummer durchsuchen",
                ),
            ));
        if !enabled {
            self.search_open = false;
            return;
        }
        if focus {
            input.request_focus();
        }
        if focus || input.gained_focus() || input.clicked() || input.changed() {
            self.search_open = !self.search_query.trim().is_empty();
        }
        if self.search_has_keyboard_priority(&ctx)
            && ui.input_mut(|input| shortcuts.consume(input, Action::CloseSearch, false))
        {
            self.close_photo_search(&ctx);
            return;
        }
        if !self.search_open {
            return;
        }

        let matches = self.search_matches(&self.search_query);
        let enter = (input.has_focus() || input.lost_focus())
            && ui.input_mut(|input| shortcuts.consume(input, Action::OpenSearchResult, false));
        let frame = egui::Frame::popup(ui.style());
        let results_width = (input.rect.width() - frame.inner_margin.sum().x).max(0.0);
        let mut selected = enter.then(|| matches.first().copied()).flatten();
        let popup = egui::Popup::from_response(&input)
            .id(search_id().with("results"))
            .open(true)
            .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
            .frame(frame)
            .width(input.rect.width())
            .show(|ui| {
                ui.set_width(results_width);
                if matches.is_empty() {
                    ui.weak(
                        language.text("No matches in this view", "Keine Treffer in dieser Ansicht"),
                    );
                    return;
                }
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for &index in &matches {
                            let file = self
                                .preview_file_at(crate::catalog::PhotoId(index))
                                .or_else(|| self.records[index].files().next())
                                .expect("photo with a member");
                            let position = self.visible_position(index).unwrap() + 1;
                            let label = format!("{position} · {}", file.name().to_string_lossy());
                            if ui
                                .add(egui::Button::new(label).truncate())
                                .on_hover_text(file.relative.display().to_string())
                                .clicked()
                            {
                                selected = Some(index);
                            }
                        }
                    });
            });
        if let Some(index) = selected {
            self.go_to(index);
            self.center_grid = true;
            self.close_photo_search(&ctx);
            ctx.request_repaint();
        } else if let Some(popup) = popup
            && input.clicked_elsewhere()
            && popup.response.clicked_elsewhere()
        {
            self.search_open = false;
        }
    }
}

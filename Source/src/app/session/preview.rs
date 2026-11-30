use eframe::egui::{self, Vec2};

use crate::browse::{Key, MAX_LOOKAHEAD, Pixels};
use crate::catalog::{Kind, PhotoId, SourceFile};
use crate::memory;
use crate::preview::{DetailRequest, Histogram, Preview, Representation};

use super::{DisplayedPreview, PrefetchInputs, Session, TEXTURE_CACHE_BYTES};

impl Session {
    pub(super) fn poll_preview(&mut self, ctx: &egui::Context) {
        if let Ok(result) = self.workers.browser.results.try_recv()
            && result.generation == self.generation
            && result.snapshot != self.connected()
        {
            if result.snapshot {
                self.fit_pending = false;
                if let Ok(preview) = result.pixels {
                    self.preview = Some(Self::upload_texture(
                        ctx,
                        &preview,
                        Some(preview.fit_histogram()),
                    ));
                    self.snapshot = true;
                }
            } else if result.key.file.kind == Kind::Raw
                && result.key.representation == Representation::Detail
                && let Ok(preview) = &result.pixels
            {
                let previous = self
                    .preview
                    .as_ref()
                    .map_or(preview.oriented, |previous| previous.oriented);
                self.viewer.replace_resolution(previous, preview.oriented);
                self.preview = Some(Self::upload_texture(
                    ctx,
                    preview,
                    Some(preview.fit_histogram()),
                ));
                self.raw_detail_ready = true;
            } else if result.key.representation.is_detail() {
                self.viewer.detail_ready(result.pixels);
            } else {
                self.display_fit(ctx, result.key, result.pixels);
            }
            ctx.request_repaint();
        }
    }

    pub(super) fn texture(
        &mut self,
        ctx: &egui::Context,
        key: Key,
        preview: &Preview,
    ) -> DisplayedPreview {
        let histogram = if matches!(key.representation, Representation::Fit(_)) {
            self.warm_textures_from_frame = ctx.cumulative_frame_nr() + 1;
            Some(preview.fit_histogram())
        } else {
            None
        };
        let bytes = preview.byte_size() + usize::from(histogram.is_some()) * size_of::<Histogram>();
        let display = Self::upload_texture(ctx, preview, histogram);
        self.textures.insert(key, display.clone(), bytes);
        display
    }

    fn upload_texture(
        ctx: &egui::Context,
        preview: &Preview,
        histogram: Option<std::sync::Arc<crate::preview::FitHistogram>>,
    ) -> DisplayedPreview {
        DisplayedPreview {
            texture: ctx.load_texture(
                "Photo preview",
                preview.image.clone(),
                egui::TextureOptions::LINEAR,
            ),
            original: preview.original,
            oriented: preview.oriented,
            metadata: preview.metadata.clone(),
            histogram,
        }
    }

    pub(super) fn display_fit(&mut self, ctx: &egui::Context, key: Key, pixels: Pixels) {
        self.fit_pending = false;
        match pixels {
            Ok(preview) => {
                if self.connected() {
                    self.workers.browser.remember_fit(&key, &preview);
                }
                self.preview = Some(self.texture(ctx, key, &preview));
                self.snapshot = false;
                self.preview_error = None;
            }
            Err(error) => self.preview_error = Some(error),
        }
    }

    pub(super) fn invalidate_preview(&mut self, keep_prefetch: bool) {
        self.workers.browser.request_histogram(None);
        self.preview = None;
        self.raw_detail_ready = false;
        self.snapshot = false;
        self.preview_error = None;
        self.requested_viewport = None;
        self.fit_pending = false;
        self.generation += 1;
        if keep_prefetch {
            self.workers.browser.invalidate_visible(self.generation);
        } else {
            self.workers.browser.invalidate(self.generation);
            self.clear_prefetch();
        }
        self.workers.browser.release_raw_detail();
        self.viewer.fit();
    }

    pub(in crate::app) fn set_transfer_pressure(&mut self, copying: bool) {
        if copying && !self.transfer_pressure {
            self.workers.browser.cancel_prefetch();
            self.clear_prefetch();
        }
        self.transfer_pressure = copying;
    }

    pub(in crate::app) fn set_ram_saving(&mut self, enabled: bool) {
        if self.ram_saving == enabled {
            return;
        }
        self.ram_saving = enabled;
        self.workers.browser.set_ram_saving(enabled);
        self.textures.set_budget(if enabled {
            memory::SAVING_TEXTURE_CACHE_BYTES
        } else {
            TEXTURE_CACHE_BYTES
        });
        self.checked_local = None;
        self.viewer.release_detail();
        self.clear_prefetch();
        if self.connected() {
            self.generation += 1;
            self.workers.browser.invalidate(self.generation);
            self.requested_viewport = None;
            self.fit_pending = false;
            self.preview_error = None;
        }
    }

    pub(super) fn request_preview(&mut self, ctx: &egui::Context, size: Vec2, repeating: bool) {
        let bucket = |points: f32| {
            ((points * ctx.pixels_per_point()).ceil() as usize)
                .max(1)
                .div_ceil(128)
                * 128
        };
        let mut viewport = [bucket(size.x), bucket(size.y)];
        if self.ram_saving {
            viewport = viewport.map(|axis| axis.min(memory::SAVING_PREVIEW_EDGE));
        }
        if !self.connected() {
            if self.requested_viewport.is_none() {
                self.requested_viewport = Some(viewport);
                if self.preview.is_none()
                    && let Some(file) = self.preview_file().cloned()
                {
                    let texture = self
                        .textures
                        .entries()
                        .find(|(key, _)| {
                            key.file == file && matches!(key.representation, Representation::Fit(_))
                        })
                        .map(|(_, preview)| preview.clone());
                    if let Some(texture) = texture {
                        self.preview = Some(texture);
                    } else if let Some((key, preview)) = self.workers.browser.fit_for(&file) {
                        self.display_fit(ctx, key, Ok(preview));
                    } else {
                        self.generation += 1;
                        self.fit_pending = self.workers.browser.request_snapshot(
                            self.generation,
                            Key {
                                file,
                                representation: Representation::Fit(viewport),
                            },
                        );
                    }
                }
            }
            return;
        }
        if self.viewer.pending
            && self
                .preview_file()
                .is_some_and(|file| file.kind == Kind::Raw)
        {
            // A layout change can wait while the RAW worker develops the sensor image.
            return;
        }
        if self.raw_detail_ready {
            // The sensor rendering also supplies the fit texture after upgrading the RAW view.
            self.requested_viewport = Some(viewport);
        }
        if self.requested_viewport != Some(viewport)
            && let Some(file) = self.preview_file().cloned()
            && !self.display_or_request_fit(ctx, viewport, file, repeating)
        {
            return;
        }
        if (repeating && self.preview.is_none()) || self.fit_pending || self.viewer.pending {
            return;
        }
        self.update_prefetch(ctx, viewport);
    }

    fn display_or_request_fit(
        &mut self,
        ctx: &egui::Context,
        viewport: [usize; 2],
        file: SourceFile,
        repeating: bool,
    ) -> bool {
        if self
            .prefetch_inputs
            .as_ref()
            .is_some_and(|plan| plan.viewport != viewport)
        {
            self.workers.browser.cancel_prefetch();
            self.clear_prefetch();
        }
        let key = Key {
            file,
            representation: Representation::Fit(viewport),
        };
        let texture = self.textures.get(&key).cloned();
        let pixels = if texture.is_none() {
            self.workers.browser.cached(&key)
        } else {
            None
        };
        if repeating && texture.is_none() && !pixels.as_ref().is_some_and(Result::is_ok) {
            return false;
        }
        self.requested_viewport = Some(viewport);
        self.generation += 1;
        self.workers.browser.invalidate_visible(self.generation);
        self.viewer.pending = false;
        if let Some(cached) = texture {
            self.workers.browser.remember_cached_fit(&key);
            self.preview = Some(cached);
            self.snapshot = false;
            self.preview_error = None;
            self.fit_pending = false;
            self.warm_textures_from_frame = ctx.cumulative_frame_nr() + 1;
            ctx.request_repaint();
        } else if let Some(cached) = pixels {
            self.display_fit(ctx, key, cached);
            ctx.request_repaint();
        } else {
            self.fit_pending = true;
            self.clear_prefetch();
            self.workers.browser.request(self.generation, key);
        }
        true
    }

    fn update_prefetch(&mut self, ctx: &egui::Context, viewport: [usize; 2]) {
        let inputs = PrefetchInputs {
            current: self.current,
            record_count: self.visible_count(),
            preview_revision: self.preview_revision,
            direction: self.direction,
            reverse_order: self.reverse_order,
            transfer_pressure: self.transfer_pressure,
            viewport,
            strip_rows: self.strip_rows.clone(),
        };
        if self.prefetch_inputs.as_ref() != Some(&inputs) {
            self.rebuild_prefetch(viewport);
            self.prefetch_inputs = Some(inputs);
        }
        if !self.transfer_pressure && !self.ram_saving {
            self.warm_textures(ctx);
        }
    }

    pub(super) fn clear_prefetch(&mut self) {
        self.prefetch.clear();
        self.prefetch_inputs = None;
    }

    fn rebuild_prefetch(&mut self, viewport: [usize; 2]) {
        let margin = if self.transfer_pressure { 0 } else { 2 };
        let strip_rows = if self.filmstrip_open {
            self.strip_rows.start.saturating_sub(margin)
                ..(self.strip_rows.end + margin).min(self.visible_count())
        } else {
            0..0
        };
        let direction = self.direction;
        let ahead = if self.transfer_pressure {
            0
        } else if self.ram_saving {
            memory::SAVING_LOOKAHEAD
        } else {
            MAX_LOOKAHEAD as isize
        };
        let fit = Representation::Fit(viewport);
        let selected_position = self.current.and_then(|id| self.visible_position(id.0));
        let fit_file = |offset| {
            let position = selected_position?
                .checked_add_signed(offset)
                .filter(|&position| position < self.visible_count())?;
            self.preview_file_at(PhotoId(self.visible_index(position)))
        };
        let fit_key = |offset| {
            fit_file(offset).map(|file| Key {
                file: file.clone(),
                representation: fit,
            })
        };
        let nearby = if ahead > 0 {
            [
                fit_key(direction),
                fit_key(2 * direction),
                fit_key(-direction),
            ]
        } else {
            [None, None, None]
        };
        // Fill the visible strip before spending time on more distant previews.
        let selected = self.preview_file();
        fn parts(key: &Key) -> (&SourceFile, Representation) {
            (&key.file, key.representation)
        }
        let keys = nearby
            .iter()
            .flatten()
            .map(parts)
            .chain(
                strip_rows
                    .filter_map(|row| self.preview_file_at(PhotoId(self.filmstrip_index(row))))
                    .filter(|file| selected != Some(*file))
                    .map(|file| (file, Representation::Thumbnail)),
            )
            .chain(
                (3..=ahead)
                    .filter_map(|offset| fit_file(offset * direction))
                    .filter(|file| file.kind == crate::catalog::Kind::Jpeg)
                    .map(|file| (file, fit)),
            );
        let selection = selected.map(|file| (file, fit));
        let previous = self.prefetch_selection.as_ref().map(parts);
        if selection != previous || !keys.clone().eq(self.prefetch.iter().map(parts)) {
            let keys = keys
                .map(|(file, representation)| Key {
                    file: file.clone(),
                    representation,
                })
                .collect();
            self.prefetch_selection = selected.map(|file| Key {
                file: file.clone(),
                representation: fit,
            });
            self.prefetch = keys;
            self.workers
                .browser
                .prefetch(self.prefetch_selection.clone(), self.prefetch.clone());
        }
        self.nearby_fits = nearby;
    }

    fn warm_textures(&mut self, ctx: &egui::Context) {
        let Some(current) = self.preview.as_ref() else {
            return;
        };
        // Present the selected photo first and warm at most one neighbor per frame.
        if ctx.cumulative_frame_nr() < self.warm_textures_from_frame {
            return;
        }
        // Reserve space for the current preview and the visible thumbnail strip.
        let mut remaining_bytes =
            (TEXTURE_CACHE_BYTES - (4 << 20)).saturating_sub(current.texture.byte_size());
        for key in self.nearby_fits.iter().flatten() {
            if let Some(warmed) = self.textures.get(key) {
                remaining_bytes = remaining_bytes.saturating_sub(warmed.texture.byte_size());
                continue;
            }
            if let Some(Ok(preview)) = self.workers.browser.cached(key)
                && preview.byte_size() <= remaining_bytes
            {
                self.texture(ctx, key.clone(), &preview);
                ctx.request_repaint();
                break;
            }
        }
    }

    pub(super) fn thumbnail_key(&self, index: usize) -> Option<Key> {
        Some(Key {
            file: self.preview_file_at(PhotoId(index))?.clone(),
            representation: Representation::Thumbnail,
        })
    }

    pub(super) fn current_thumbnail(&mut self, ctx: &egui::Context) -> Option<DisplayedPreview> {
        let key = self.thumbnail_key(self.current?.0)?;
        if let Some(thumbnail) = self.textures.get(&key) {
            return Some(thumbnail.clone());
        }
        let pixels = self.workers.browser.cached(&key)?.ok()?;
        Some(self.texture(ctx, key, &pixels))
    }

    pub(super) fn request_detail(&mut self, request: DetailRequest) {
        if self.connected()
            && !self.fit_pending
            && let Some(file) = self.preview_file().cloned()
        {
            let representation = if file.kind == Kind::Raw && !self.raw_detail_ready {
                if self.viewer.pending {
                    return;
                }
                Representation::Detail
            } else {
                Representation::Region(request)
            };
            self.generation += 1;
            self.workers.browser.invalidate(self.generation);
            self.clear_prefetch();
            self.viewer.detail_started(request);
            self.workers.browser.request(
                self.generation,
                Key {
                    file,
                    representation,
                },
            );
        }
    }

    pub(super) fn zoom_to_fit(&mut self) {
        if self.viewer.pending {
            self.generation += 1;
            self.workers.browser.invalidate(self.generation);
            self.clear_prefetch();
        }
        if self.ram_saving {
            self.workers.browser.release_raw_detail();
        }
        self.viewer.fit();
    }
}

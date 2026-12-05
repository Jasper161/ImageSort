use std::collections::{HashMap, hash_map::Entry};
use std::sync::Arc;

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

use crate::preview::{DetailRequest, PixelRegion, Preview};

const TILE: usize = 512;
const MAX_TILES: usize = 64;
pub const DETAIL_TEXTURE_BYTES: usize = MAX_TILES * TILE * TILE * 4;

#[derive(Default)]
pub struct Viewer {
    scale: Option<f32>,
    pan: Vec2,
    zoom_anchor: Vec2,
    detail: Option<Arc<Preview>>,
    requested: bool,
    pub detail_error: Option<String>,
    pub pending: bool,
    last_request: Option<DetailRequest>,
    first_click: Option<(f64, Pos2)>,
    tiles: HashMap<(usize, usize), egui::TextureHandle>,
}

impl Viewer {
    pub fn fit(&mut self) {
        *self = Self::default();
    }

    pub fn release_detail(&mut self) {
        self.detail = None;
        self.detail_error = None;
        self.pending = false;
        self.last_request = None;
        self.tiles.clear();
    }

    pub fn native(&mut self) {
        self.scale = Some(1.0);
        self.pan = Vec2::ZERO;
        self.zoom_anchor = Vec2::ZERO;
        self.requested = true;
        self.detail_error = None;
    }

    pub fn native_at(&mut self, viewport: Rect, oriented: [usize; 2], ppp: f32, pointer: Pos2) {
        let native_size = as_vec(oriented) / ppp;
        let viewport_size = viewport.size();
        let scale = self
            .scale
            .unwrap_or_else(|| fit_scale(viewport_size, native_size));
        let old_pan = self.pan;
        self.native();
        if scale.is_finite() && scale > 0.0 {
            let old_pan = clamp_pan(old_pan, native_size * scale, viewport_size);
            self.zoom_anchor = pointer - viewport.center();
            let pan = zoom_pan(old_pan, self.zoom_anchor, scale, 1.0);
            self.pan = clamp_pan(pan, native_size, viewport_size);
        }
    }

    pub fn is_native(&self) -> bool {
        self.scale == Some(1.0)
    }

    pub fn is_fit(&self) -> bool {
        self.scale.is_none()
    }

    pub fn zoom_percent(&self, viewport: Vec2, oriented: [usize; 2], pixels_per_point: f32) -> u32 {
        let scale = self
            .scale
            .unwrap_or_else(|| fit_scale(viewport, as_vec(oriented) / pixels_per_point));
        (scale * 100.0).round() as u32
    }

    pub fn replace_resolution(&mut self, previous: [usize; 2], sensor: [usize; 2]) {
        if let Some(scale) = self.scale {
            let ratio = as_vec(sensor) / as_vec(previous);
            // Keep 1:1 zoom in sensor pixels and keep other zoom levels visually stable.
            let next = if self.is_native() {
                scale
            } else {
                scale / ratio.x.max(ratio.y)
            };
            self.pan = self.zoom_anchor + (self.pan - self.zoom_anchor) * ratio * (next / scale);
            self.scale = Some(next);
        }
        self.release_detail();
    }

    pub fn step_zoom(&mut self, viewport: Vec2, oriented: [usize; 2], ppp: f32, steps: i8) {
        let fit = fit_scale(viewport, as_vec(oriented) / ppp);
        if fit.is_finite() && fit > 0.0 {
            self.zoom(fit, 1.25_f32.powi(i32::from(steps)), Vec2::ZERO);
        }
    }

    fn zoom(&mut self, fit: f32, factor: f32, anchor: Vec2) -> f32 {
        let scale = self.scale.unwrap_or(fit);
        let next = (scale * factor).clamp(fit.min(0.05), fit.max(4.0));
        self.pan = zoom_pan(self.pan, anchor, scale, next);
        self.zoom_anchor = anchor;
        self.scale = Some(next);
        self.requested |= next > fit * 1.001;
        next
    }

    pub fn double_click_position(&mut self, response: &egui::Response) -> Option<Pos2> {
        let primary = egui::PointerButton::Primary;
        if response.drag_started_by(primary) {
            self.first_click = None;
        }
        let position = response
            .interact_pointer_pos()
            .filter(|_| response.clicked_by(primary))?;
        let time = response.ctx.input(|input| input.time);
        let options = response.ctx.options(|options| options.input_options);
        // Consume each pair so rapid zoom clicks don't become a triple-click.
        if self.first_click.take().is_some_and(|(start, origin)| {
            time - start < options.max_double_click_delay
                && position.distance(origin) <= options.max_click_dist
        }) {
            return Some(position);
        }
        self.first_click = Some((time, position));
        None
    }

    pub fn double_click_returns_to_fit(
        &self,
        viewport: Vec2,
        oriented: [usize; 2],
        pixels_per_point: f32,
    ) -> bool {
        let fit = fit_scale(viewport, as_vec(oriented) / pixels_per_point);
        self.is_native()
            || self
                .scale
                .is_some_and(|scale| (scale - 1.0).abs() < (scale - fit).abs())
    }

    pub fn detail_ready(&mut self, result: Result<Arc<Preview>, String>) {
        self.pending = false;
        if !self.requested {
            return;
        }
        match result {
            Ok(preview) => {
                self.detail = Some(preview);
                self.tiles.clear();
            }
            Err(error) => self.detail_error = Some(error),
        }
    }

    pub fn paint(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        texture: &egui::TextureHandle,
        oriented: [usize; 2],
        controls: bool,
    ) -> (Rect, Option<DetailRequest>) {
        let rect = response.rect;
        let painter = ui.painter_at(rect);
        let ppp = ui.ctx().pixels_per_point();
        let native = egui::vec2(oriented[0] as f32, oriented[1] as f32) / ppp;
        let fit = fit_scale(rect.size(), native);
        if !fit.is_finite() || fit <= 0.0 {
            return (rect, None);
        }
        let mut scale = self.scale.unwrap_or(fit);
        if controls {
            if response.hovered() {
                let wheel = ui.input(|input| input.raw_scroll_delta.y);
                if wheel != 0.0
                    && let Some(pointer) = response.hover_pos()
                {
                    scale = self.zoom(fit, (wheel * 0.003).exp(), pointer - rect.center());
                }
            }
            if response.dragged_by(egui::PointerButton::Primary) {
                self.pan += ui.input(|input| input.pointer.delta());
                self.zoom_anchor = Vec2::ZERO;
            }
        }
        let size = native * scale;
        self.pan = clamp_pan(self.pan, size, rect.size());
        let mut target = Rect::from_center_size(rect.center() + self.pan, size);
        if scale == 1.0 {
            let physical = (target.min.to_vec2() * ppp).round() / ppp;
            target = Rect::from_min_size(physical.to_pos2(), size);
        }
        painter.image(texture.id(), target, unit_uv(), Color32::WHITE);
        if !self.requested || (scale < 1.0 && scale <= fit * 1.001) {
            self.tiles.clear();
            return (target, None);
        }
        let Some(visible) = visible_region(target, rect, oriented) else {
            return (target, None);
        };
        let wanted = detail_request(visible, oriented, scale);
        let pixel = size / as_vec(oriented);
        if let Some(detail) = &self.detail {
            let detail_rect = Rect::from_min_size(
                target.min + as_vec(detail.region.origin) * pixel,
                as_vec(detail.region.size) * pixel,
            );
            paint_tiles(ui, &painter, rect, detail_rect, detail, &mut self.tiles);
            if detail.region.contains(visible)
                && (detail.divisor == wanted.divisor
                    || (detail.divisor < wanted.divisor
                        && tile_count(visible, detail.divisor) <= MAX_TILES))
            {
                return (target, None);
            }
        }
        let can_retry = self.detail_error.is_none()
            || self.last_request.is_some_and(|last| {
                wanted.divisor > last.divisor
                    || wanted.region.size[0] * wanted.region.size[1] * 4
                        <= last.region.size[0] * last.region.size[1] * 3
            });
        let waiting_for_view = self.pending
            && self
                .last_request
                .is_none_or(|pending| !detail_request_obsolete(pending, visible, wanted.divisor));
        (target, (!waiting_for_view && can_retry).then_some(wanted))
    }

    pub fn detail_started(&mut self, request: DetailRequest) {
        self.pending = true;
        self.detail_error = None;
        self.last_request = Some(request);
    }
}

fn fit_scale(viewport: Vec2, native: Vec2) -> f32 {
    (viewport.x / native.x).min(viewport.y / native.y)
}

fn clamp_pan(pan: Vec2, image: Vec2, viewport: Vec2) -> Vec2 {
    let limit = ((image - viewport) / 2.0).max(Vec2::ZERO);
    pan.clamp(-limit, limit)
}

fn detail_request(visible: PixelRegion, oriented: [usize; 2], scale: f32) -> DetailRequest {
    let origin = visible.origin.map(|start| start.saturating_sub(TILE / 2));
    let size = std::array::from_fn(|axis| {
        (visible.origin[axis] + visible.size[axis] + TILE / 2).min(oriented[axis]) - origin[axis]
    });
    let mut divisor = 1;
    while divisor < 8 && scale < 1.0 {
        if scale * (2 * divisor) as f32 > 1.0 && tile_count(visible, divisor) <= MAX_TILES {
            break;
        }
        divisor *= 2;
    }
    DetailRequest {
        region: PixelRegion { origin, size },
        divisor,
    }
}

fn tile_count(region: PixelRegion, divisor: usize) -> usize {
    let [columns, rows] = region
        .size
        .map(|length| length.div_ceil(TILE * divisor) + 1);
    columns * rows
}

fn detail_request_obsolete(pending: DetailRequest, visible: PixelRegion, divisor: usize) -> bool {
    // Keep useful in-flight work when only a thin edge is newly exposed. A
    // different zoom tier or a pan outside the crop can replace the queued job.
    let center = PixelRegion {
        origin: std::array::from_fn(|axis| visible.origin[axis] + visible.size[axis] / 2),
        size: [1, 1],
    };
    pending.divisor > divisor
        || !pending.region.contains(center)
        || (pending.divisor < divisor && tile_count(visible, pending.divisor) > MAX_TILES)
}

fn as_vec([x, y]: [usize; 2]) -> Vec2 {
    egui::vec2(x as f32, y as f32)
}

fn visible_region(image: Rect, viewport: Rect, dimensions: [usize; 2]) -> Option<PixelRegion> {
    let clip = image.intersect(viewport);
    if !clip.is_positive() {
        return None;
    }
    let pixel = image.size() / as_vec(dimensions);
    let start = (clip.min - image.min) / pixel;
    let end = (clip.max - image.min) / pixel;
    let origin = [start.x as usize, start.y as usize];
    let end = [end.x.ceil() as usize, end.y.ceil() as usize];
    let size =
        std::array::from_fn(|axis| end[axis].min(dimensions[axis]).saturating_sub(origin[axis]));
    (!size.contains(&0)).then_some(PixelRegion { origin, size })
}

fn zoom_pan(pan: Vec2, pointer: Vec2, old: f32, next: f32) -> Vec2 {
    pointer - (pointer - pan) * (next / old)
}

fn unit_uv() -> Rect {
    Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0))
}

fn paint_tiles(
    ui: &egui::Ui,
    painter: &egui::Painter,
    viewport: Rect,
    image: Rect,
    detail: &Preview,
    tiles: &mut HashMap<(usize, usize), egui::TextureHandle>,
) {
    let [width, height] = detail.image.size;
    let pixel = egui::vec2(image.width() / width as f32, image.height() / height as f32);
    let clip = image.intersect(viewport);
    if !clip.is_positive() {
        return;
    }
    let start = (clip.min - image.min) / pixel;
    let end = (clip.max - image.min) / pixel;
    let left = start.x as usize / TILE;
    let top = start.y as usize / TILE;
    let right = (end.x.ceil() as usize).min(width).div_ceil(TILE);
    let bottom = (end.y.ceil() as usize).min(height).div_ceil(TILE);
    let mut visible = Vec::with_capacity(MAX_TILES);
    'rows: for y in top..bottom {
        for x in left..right {
            visible.push((x, y));
            if visible.len() == MAX_TILES {
                break 'rows;
            }
        }
    }
    // Reserve room for the entire visible set before retaining already loaded
    // tiles in a one-tile border. No offscreen texture is uploaded.
    let mut spare = MAX_TILES - visible.len();
    let margin_x = left.saturating_sub(1)..=right;
    let margin_y = top.saturating_sub(1)..=bottom;
    tiles.retain(|&(x, y), _| {
        if visible.contains(&(x, y)) {
            return true;
        }
        if spare > 0 && margin_x.contains(&x) && margin_y.contains(&y) {
            spare -= 1;
            return true;
        }
        false
    });
    let mut uploads = 2;
    for (x, y) in visible {
        let (left, top) = (x * TILE, y * TILE);
        let (w, h) = ((width - left).min(TILE), (height - top).min(TILE));
        let texture = match tiles.entry((x, y)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                if uploads == 0 {
                    ui.ctx().request_repaint();
                    continue;
                }
                uploads -= 1;
                let mut pixels = Vec::with_capacity(w * h);
                for row in top..top + h {
                    let start = row * width + left;
                    pixels.extend_from_slice(&detail.image.pixels[start..start + w]);
                }
                let image = egui::ColorImage::new([w, h], pixels);
                entry.insert(ui.ctx().load_texture(
                    "Detail tile",
                    image,
                    egui::TextureOptions {
                        magnification: if detail.divisor == 1 {
                            egui::TextureFilter::Nearest
                        } else {
                            egui::TextureFilter::Linear
                        },
                        ..egui::TextureOptions::LINEAR
                    },
                ))
            }
        };
        let rect = Rect::from_min_size(
            image.min + egui::vec2(left as f32, top as f32) * pixel,
            egui::vec2(w as f32, h as f32) * pixel,
        );
        painter.image(texture.id(), rect, unit_uv(), Color32::WHITE);
    }
}

#[test]
fn zoom_preserves_image_point_under_pointer() {
    let pointer = egui::vec2(60.0, -43.0);
    let pan = egui::vec2(12.0, 9.0);
    let next = zoom_pan(pan, pointer, 0.5, 2.0);
    assert_eq!((pointer - pan) / 0.5, (pointer - next) / 2.0);
}

#[test]
fn native_zoom_keeps_the_clicked_pixel_of_a_panned_image_under_the_pointer() {
    let viewport = Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(1000.0, 700.0));
    let pointer = viewport.center() + egui::vec2(100.0, -75.0);
    let mut viewer = Viewer {
        scale: Some(0.5),
        pan: egui::vec2(35.0, -25.0),
        ..Default::default()
    };
    let clicked_pixel = (pointer - viewport.center() - viewer.pan) / 0.5;
    viewer.native_at(viewport, [4000, 1600], 1.0, pointer);
    assert!(viewer.is_native());
    assert_eq!(pointer - viewport.center() - viewer.pan, clicked_pixel);
}

#[test]
fn native_zoom_near_image_edge_keeps_the_viewport_covered() {
    let viewport = Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(1000.0, 700.0));
    let pointer = viewport.center() + egui::vec2(490.0, 195.0);
    let mut viewer = Viewer::default();
    viewer.native_at(viewport, [4000, 1600], 1.0, pointer);
    let image = Rect::from_center_size(viewport.center() + viewer.pan, egui::vec2(4000.0, 1600.0));
    assert_eq!(image.bottom(), viewport.bottom());
    assert!(image.contains_rect(viewport));
}

#[test]
fn double_click_uses_the_actual_distance_to_fit_and_native_zoom() {
    let viewport = egui::vec2(1200.0, 900.0);
    let image = [4800, 2400];
    let returns_to_fit = |scale, pixels_per_point| {
        Viewer {
            scale,
            ..Default::default()
        }
        .double_click_returns_to_fit(viewport, image, pixels_per_point)
    };

    assert!(!returns_to_fit(None, 1.0));
    assert!(!returns_to_fit(Some(0.60), 1.0));
    assert!(!returns_to_fit(Some(0.625), 1.0));
    assert!(returns_to_fit(Some(0.65), 1.0));
    assert!(returns_to_fit(Some(1.25), 1.0));
    assert!(!returns_to_fit(Some(0.65), 2.0));
    assert!(returns_to_fit(Some(1.2), 6.0));
    assert!(!returns_to_fit(Some(1.4), 6.0));
}

#[test]
fn native_zoom_requests_original_pixels_including_after_panning() {
    let image = Rect::from_min_size(egui::pos2(-400.0, -300.0), egui::vec2(6000.0, 4000.0));
    let viewport = Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 900.0));
    let dimensions = [6000, 4000];
    let visible = visible_region(image, viewport, dimensions).unwrap();
    assert_eq!(visible.origin, [400, 300]);
    assert_eq!(visible.size, [1600, 900]);
    let request = detail_request(visible, dimensions, 1.0);
    assert_eq!(request.divisor, 1);
    assert!(request.region.contains(visible));
    assert!(!detail_request_obsolete(request, visible, 1));
    assert!(detail_request_obsolete(
        DetailRequest {
            divisor: 2,
            ..request
        },
        visible,
        1,
    ));
    let panned = visible_region(
        image.translate(egui::vec2(-700.0, 0.0)),
        viewport,
        dimensions,
    )
    .unwrap();
    assert!(!request.region.contains(panned));
    assert!(!detail_request_obsolete(request, panned, 1));
    let far_pan = visible_region(
        image.translate(egui::vec2(-1900.0, 0.0)),
        viewport,
        dimensions,
    )
    .unwrap();
    assert!(detail_request_obsolete(request, far_pan, 1));
    assert!(
        detail_request(panned, dimensions, 1.0)
            .region
            .contains(panned)
    );
    assert_eq!(detail_request(visible, dimensions, 0.3).divisor, 2);
}

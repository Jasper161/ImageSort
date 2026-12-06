use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;

use sctk::data_device_manager::data_device::DataDeviceData;
use sctk::data_device_manager::data_offer::DragOffer;
use sctk::reexports::calloop::{PostAction, RegistrationToken};
use sctk::reexports::client::Proxy;
use sctk::reexports::client::protocol::{
    wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
};

use crate::FileDrag;
use crate::state::{State, set_non_blocking};

const URI_LIST: &str = "text/uri-list";
const MAX_URI_LIST: usize = 16 * 1024;

pub(crate) struct Listener {
    pub surface: usize,
    pub callback: Box<dyn Fn(FileDrag) + Send>,
}

#[derive(Default)]
pub(crate) struct Files {
    pub listener: Option<Listener>,
    hovering: Option<WlDataDevice>,
    reading: Option<RegistrationToken>,
}

struct ReceivedOffer(DragOffer);

impl Drop for ReceivedOffer {
    fn drop(&mut self) {
        if self.0.inner().is_alive() {
            self.0.destroy();
        }
    }
}

impl Files {
    fn offer(&self, device: &WlDataDevice) -> Option<DragOffer> {
        let listener = self.listener.as_ref()?;
        let offer = device.data::<DataDeviceData>()?.drag_offer()?;
        (offer.surface.id().as_ptr() as usize == listener.surface
            && offer.with_mime_types(|types| types.iter().any(|mime| mime == URI_LIST)))
        .then_some(offer)
    }

    fn emit(&self, event: FileDrag) {
        if let Some(listener) = &self.listener {
            (listener.callback)(event);
        }
    }

    pub fn motion(&self, device: &WlDataDevice, x: f64, y: f64) {
        if self.hovering.as_ref() == Some(device) {
            self.emit(FileDrag::Hovered([x, y]));
        }
    }

    pub fn leave(&mut self, device: &WlDataDevice) {
        if self.hovering.as_ref() == Some(device) {
            self.hovering = None;
            self.emit(FileDrag::Left);
        }
    }
}

impl State {
    pub(crate) fn file_drag_entered(&mut self, device: &WlDataDevice, x: f64, y: f64) {
        self.files.leave(device);
        let Some(offer) = self.files.offer(device) else {
            return;
        };
        if let Some(previous) = self.files.reading.take() {
            self.loop_handle.remove(previous);
        }
        offer.accept_mime_type(offer.serial, Some(URI_LIST.into()));
        // Selecting a folder always leaves the dragged files in place.
        offer.set_actions(DndAction::Copy, DndAction::Copy);
        self.files.hovering = Some(device.clone());
        self.files.emit(FileDrag::Hovered([x, y]));
    }

    pub(crate) fn read_file_drop(&mut self, device: &WlDataDevice) {
        self.files.leave(device);
        let Some(offer) = self.files.offer(device) else {
            return;
        };
        if offer.inner().version() >= 3 && offer.selected_action != DndAction::Copy {
            return;
        }
        let offer = ReceivedOffer(offer);
        let Ok(pipe) = offer.0.receive(URI_LIST.into()) else {
            return;
        };
        if set_non_blocking(pipe.as_raw_fd()).is_err() {
            return;
        }
        if let Some(previous) = self.files.reading.take() {
            self.loop_handle.remove(previous);
        }
        let mut bytes = Vec::new();
        self.files.reading = self
            .loop_handle
            .insert_source(pipe, move |_, file, state| {
                let mut buffer = [0; 4096];
                // Only read from the registered pipe. It stays open and nonblocking.
                let file = unsafe { file.get_mut() };
                loop {
                    match file.read(&mut buffer) {
                        Ok(0) => {
                            offer.0.finish();
                            state.files.emit(FileDrag::Dropped {
                                position: [offer.0.x, offer.0.y],
                                uri_list: std::mem::take(&mut bytes),
                            });
                            break;
                        }
                        Ok(count) if bytes.len() + count <= MAX_URI_LIST => {
                            bytes.extend_from_slice(&buffer[..count]);
                        }
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            return PostAction::Continue;
                        }
                        Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                        Ok(_) | Err(_) => break,
                    }
                }
                state.files.reading = None;
                PostAction::Remove
            })
            .ok();
    }
}

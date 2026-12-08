//! Smithay Clipboard
//!
//! Provides access to the Wayland clipboard for gui applications. The user
//! should have surface around.

#![deny(clippy::all, clippy::if_not_else, clippy::enum_glob_use)]
use std::ffi::c_void;
use std::io::{Error, Result};
use std::ptr::NonNull;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, Weak};

use sctk::reexports::calloop::channel::{self, Sender};
use sctk::reexports::client::Connection;
use sctk::reexports::client::backend::Backend;

mod drag;
mod mime;
mod state;
mod worker;

type WorkerSender = Sender<worker::Command>;
static WORKERS: Mutex<Vec<(usize, Weak<WorkerSender>)>> = Mutex::new(Vec::new());

/// A file drag targeting the registered surface, in Wayland logical pixels.
pub enum FileDrag {
    Hovered([f64; 2]),
    Left,
    Dropped {
        position: [f64; 2],
        uri_list: Vec<u8>,
    },
}

/// Additional operations on the existing data device for a display.
pub struct DataDevice(WorkerSender);

impl DataDevice {
    /// Find the worker owned by the clipboard on this display.
    pub fn for_display(display: NonNull<c_void>) -> Option<Self> {
        WORKERS
            .lock()
            .unwrap()
            .iter()
            .rev()
            .filter(|(address, _)| *address == display.as_ptr() as usize)
            .find_map(|(_, sender)| sender.upgrade())
            .map(|sender| Self((*sender).clone()))
    }

    /// Listen for incoming file drags on the application's surface.
    pub fn listen_for_files(
        &self,
        surface: NonNull<c_void>,
        callback: impl Fn(FileDrag) + Send + 'static,
    ) -> Result<()> {
        self.0
            .send(worker::Command::ListenForFiles(drag::Listener {
                surface: surface.as_ptr() as usize,
                callback: Box::new(callback),
            }))
            .map_err(|_| Error::other("Wayland data device is unavailable"))
    }

    /// Offer a PNG in the clipboard. Call from a background worker.
    pub fn store_png(&self, contents: Vec<u8>) -> Result<()> {
        let (reply, result) = mpsc::channel();
        self.0
            .send(worker::Command::StorePng(contents, reply))
            .map_err(|_| Error::other("Wayland data device is unavailable"))?;
        result
            .recv_timeout(std::time::Duration::from_secs(2))
            .map_err(|_| Error::other("Wayland data device did not respond"))?
    }
}

/// Access to a Wayland clipboard.
pub struct Clipboard {
    request_sender: Arc<WorkerSender>,
    request_receiver: Receiver<Result<String>>,
    clipboard_thread: Option<std::thread::JoinHandle<()>>,
}

impl Clipboard {
    /// Creates new clipboard which will be running on its own thread with its
    /// own event queue to handle clipboard requests.
    ///
    /// # Safety
    ///
    /// `display` must be a valid `*mut wl_display` pointer, and it must remain
    /// valid for as long as `Clipboard` object is alive.
    pub unsafe fn new(display: *mut c_void) -> Self {
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let connection = Connection::from_backend(backend);

        // Create channel to send data to clipboard thread.
        let (request_sender, rx_chan) = channel::channel();
        // Create channel to get data from the clipboard thread.
        let (clipboard_reply_sender, request_receiver) = mpsc::channel();

        let name = String::from("smithay-clipboard");
        let clipboard_thread = worker::spawn(name, connection, rx_chan, clipboard_reply_sender);
        let request_sender = Arc::new(request_sender);
        WORKERS
            .lock()
            .unwrap()
            .push((display as usize, Arc::downgrade(&request_sender)));

        Self {
            request_receiver,
            request_sender,
            clipboard_thread,
        }
    }

    /// Load clipboard data.
    ///
    /// Loads content from a clipboard on a last observed seat.
    pub fn load(&self) -> Result<String> {
        let _ = self.request_sender.send(worker::Command::Load);

        if let Ok(reply) = self.request_receiver.recv() {
            reply
        } else {
            // The clipboard thread is dead, however we shouldn't crash downstream, so
            // propogating an error.
            Err(std::io::Error::other("clipboard is dead."))
        }
    }

    /// Store to a clipboard.
    ///
    /// Stores to a clipboard on a last observed seat.
    pub fn store<T: Into<String>>(&self, text: T) {
        let request = worker::Command::Store(text.into());
        let _ = self.request_sender.send(request);
    }

    /// Load primary clipboard data.
    ///
    /// Loads content from a  primary clipboard on a last observed seat.
    pub fn load_primary(&self) -> Result<String> {
        let _ = self.request_sender.send(worker::Command::LoadPrimary);

        if let Ok(reply) = self.request_receiver.recv() {
            reply
        } else {
            // The clipboard thread is dead, however we shouldn't crash downstream, so
            // propogating an error.
            Err(std::io::Error::other("clipboard is dead."))
        }
    }

    /// Store to a primary clipboard.
    ///
    /// Stores to a primary clipboard on a last observed seat.
    pub fn store_primary<T: Into<String>>(&self, text: T) {
        let request = worker::Command::StorePrimary(text.into());
        let _ = self.request_sender.send(request);
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let sender = Arc::downgrade(&self.request_sender);
        WORKERS
            .lock()
            .unwrap()
            .retain(|(_, entry)| !entry.ptr_eq(&sender));
        // Shutdown smithay-clipboard.
        let _ = self.request_sender.send(worker::Command::Exit);
        if let Some(clipboard_thread) = self.clipboard_thread.take() {
            let _ = clipboard_thread.join();
        }
    }
}

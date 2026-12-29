//! What is dragged to the window from another program.

use std::io::{ErrorKind, Read};
use std::os::unix::io::AsRawFd;

use sctk::data_device_manager::data_device::DataDeviceData;
use sctk::data_device_manager::data_offer::DragOffer;
use sctk::reexports::calloop::PostAction;
use sctk::reexports::client::Proxy;
use sctk::reexports::client::protocol::wl_data_device::WlDataDevice;
use sctk::reexports::client::protocol::wl_data_device_manager::DndAction;

use crate::state::{State, set_non_blocking};

/// More than this is not read.
const MOST: usize = 1 << 20;

pub struct Drops {
    /// The mime types that are of use, the best first.
    pub kinds: &'static [&'static str],
    /// Called from the thread of the clipboard with the mime type, what was let
    /// go of (None: too much), and where in the window, in logical pixels.
    pub tell: Box<dyn Fn(&'static str, Option<Vec<u8>>, (f64, f64)) + Send>,
}

impl Drops {
    fn best(&self, offer: &DragOffer) -> Option<&'static str> {
        offer.with_mime_types(|has| {
            self.kinds.iter().copied().find(|kind| has.iter().any(|h| h == kind))
        })
    }
}

fn offer(device: &WlDataDevice) -> Option<DragOffer> {
    device.data::<DataDeviceData>()?.drag_offer()
}

impl State {
    /// Says whether it can be let go of here.
    pub(crate) fn drag_entered(&mut self, device: &WlDataDevice) {
        let (Some(drops), Some(offer)) = (&self.drops, offer(device)) else { return };
        let kind = drops.best(&offer);
        offer.accept_mime_type(offer.serial, kind.map(Into::into));
        let action = if kind.is_some() { DndAction::Copy } else { DndAction::empty() };
        offer.set_actions(action, action);
    }

    pub(crate) fn drag_dropped(&mut self, device: &WlDataDevice) {
        let Some(offer) = offer(device) else { return };
        let kind = self.drops.as_ref().and_then(|d| d.best(&offer));
        let pipe = kind.and_then(|k| Some((k, offer.receive(k.into()).ok()?)));
        let Some((kind, pipe)) = pipe.filter(|(_, p)| set_non_blocking(p.as_raw_fd()).is_ok())
        else {
            return offer.destroy();
        };
        let mut buffer = [0; 4096];
        let mut content = Vec::new();
        let _ = self.loop_handle.insert_source(pipe, move |_, file, state| {
            // SAFETY: it is not closed here.
            let file = unsafe { file.get_mut() };
            loop {
                match file.read(&mut buffer) {
                    Ok(0) => {
                        // Without an agreement this would be an error, which
                        // ends the connection.
                        if offer.selected_action == DndAction::Copy {
                            offer.finish();
                        }
                        if let Some(drops) = &state.drops {
                            (drops.tell)(kind, Some(std::mem::take(&mut content)), (offer.x, offer.y));
                        }
                    },
                    Ok(n) if content.len() + n <= MOST => {
                        content.extend_from_slice(&buffer[..n]);
                        continue;
                    },
                    Ok(_) => {
                        if let Some(drops) = &state.drops {
                            (drops.tell)(kind, None, (offer.x, offer.y));
                        }
                    },
                    Err(err) if err.kind() == ErrorKind::WouldBlock => break PostAction::Continue,
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    _ => (),
                }
                offer.destroy();
                break PostAction::Remove;
            }
        });
    }
}

//! What the proxy records of the Mac's own apps.

use std::sync::{
    Arc, RwLock,
    atomic::{AtomicBool, Ordering},
};

use super::Client;

/// Stands for the Mac where a [`Client`] names its simulator.
pub const THIS_MAC: &str = "this-mac";

/// Shared with the window. Changes apply to an app's next connections.
#[derive(Clone, Default)]
pub struct ThisMac {
    pub is_recorded: Arc<AtomicBool>,
    /// The apps whose https requests are read. The others' connections pass through encrypted,
    /// because an app that does not accept Peekwire's certificate could not connect any more.
    pub read_apps: Arc<RwLock<Vec<String>>>,
}

impl ThisMac {
    pub fn records(&self, client: &Client) -> bool {
        client.device != THIS_MAC || self.is_recorded.load(Ordering::Relaxed)
    }

    pub fn reads(&self, client: &Client) -> bool {
        client.device != THIS_MAC || self.read_apps.read().unwrap().contains(&client.app)
    }
}

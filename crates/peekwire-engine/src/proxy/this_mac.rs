//! What the proxy records of the Mac's own apps.

use std::{
    collections::BTreeSet,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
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
    /// The simulators that have Peekwire's certificate. The apps of the others could not connect
    /// any more, so their connections pass through encrypted too. `None` reads all of them, for
    /// whoever installs the certificate themselves.
    pub trusting_simulators: Arc<RwLock<Option<BTreeSet<String>>>>,
}

impl ThisMac {
    pub fn records(&self, client: &Client) -> bool {
        client.device != THIS_MAC || self.is_recorded.load(Ordering::Relaxed)
    }

    pub fn reads(&self, client: &Client) -> bool {
        if client.device == THIS_MAC {
            return self.read_apps.read().unwrap().contains(&client.app);
        }
        // An emulator trusts the certificate before it gets its entrance.
        let trusting = self.trusting_simulators.read().unwrap();
        client.is_emulator
            || trusting
                .as_ref()
                .is_none_or(|it| it.contains(&client.device))
    }
}

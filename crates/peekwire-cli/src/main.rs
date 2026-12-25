//! The proxy without a window: prints the requests of simulators and of the apps on this Mac.
//!
//! The arguments name the Mac apps whose HTTPS is read, such as `curl`.

use std::{env, error::Error, net::SocketAddr, sync::atomic::Ordering};

use peekwire_engine::{
    proxy::{self, Event, address},
    simulator,
};

const PORT: u16 = 9090;

fn main() -> Result<(), Box<dyn Error>> {
    let data_dir = dirs::data_dir()
        .ok_or("Data directory does not exist.")?
        .join("peekwire");
    let addr = SocketAddr::from(([127, 0, 0, 1], PORT));
    let mut proxy = proxy::start(addr, &data_dir, simulator::app_at)?;
    proxy.this_mac.is_recorded.store(true, Ordering::Relaxed);
    proxy
        .this_mac
        .read_apps
        .write()
        .unwrap()
        .extend(env::args().skip(1));

    println!("Peekwire listening on {}", proxy.addr);
    println!("CA: {}", proxy.ca_cert.display());
    while let Some(event) = proxy.events.blocking_recv() {
        match event {
            Event::Request {
                client,
                method,
                uri,
                ..
            } => println!("[{}] {method} {}", client.app, address(&uri)),
            Event::Encrypted { client, uri, .. } => {
                println!("[{}] CONNECT {}", client.app, address(&uri));
            }
            Event::Rejected { client, uri, .. } => {
                eprintln!(
                    "[{}] did not accept the certificate for {}",
                    client.app,
                    address(&uri)
                );
            }
            Event::Failed { error, .. } => eprintln!("{error}"),
            _ => {}
        }
    }
    Ok(())
}

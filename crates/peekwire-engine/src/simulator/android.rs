//! Sends the traffic of the running Android emulators through the proxy.

use std::{
    collections::BTreeMap,
    env,
    net::{Ipv4Addr, TcpStream},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::Context;

use crate::proxy::{Client, Entrance, Entrances, HOST_ADDRESS};

use super::{Device, process::is_emulator_running, restorer::Restorer, run};

/// Turns the proxy off. Without one the setting would only change with the next start.
const NO_PROXY: &str = ":0";
/// Expects adb, the emulator's serial number and the proxy to go back to.
const RESTORE_SCRIPT: &str = r#""$0" -s "$1" shell settings put global http_proxy "$2""#;

const CERTIFICATE: &str = "/data/local/tmp/peekwire.pem";
/// Where the user finds the certificate to install it.
const DOWNLOAD: &str = "/sdcard/Download/peekwire.crt";
/// Puts the certificate among the system's own, whose folder is read-only, by laying a copy of the
/// folder over it. It is gone when the emulator restarts.
///
/// Since Android 14 apps read another folder, and every process has its own view of it: the ones
/// that start the apps and all apps that run already need the copy too.
///
/// Chrome only accepts certificates that the user added, so it goes there as well, where it stays.
const TRUST_SCRIPT: &str = r#"
set -e
store=/system/etc/security/cacerts
newer_store=/apex/com.android.conscrypt/cacerts
user_store=/data/misc/user/0/cacerts-added

mkdir -p $user_store
cp "$certificate" "$user_store/$name"
chown -R system:system $user_store
chmod 755 $user_store
chmod 644 "$user_store/$name"

if cmp -s "$certificate" "$store/$name"; then exit 0; fi

copy=/data/local/tmp/peekwire-cacerts
rm -rf $copy
mkdir -m 700 $copy
if [ -d $newer_store ]; then cp $newer_store/* $copy; else cp $store/* $copy; fi
cp "$certificate" "$copy/$name"
mount -t tmpfs tmpfs $store
mv $copy/* $store
rm -rf $copy
chown root:root $store/*
chmod 644 $store/*
chcon u:object_r:system_file:s0 $store/*

if [ -d $newer_store ]; then
    for zygote in $(pidof zygote zygote64 || true); do
        for pid in $zygote $(ps -o PID= -P $zygote || true); do
            nsenter --mount=/proc/$pid/ns/mnt -- /bin/mount --bind $store $newer_store || true
        done
    done
fi
"#;

/// Keeps the running emulators connected to the proxy. Dropping it gives them their previous
/// proxies back.
pub struct Emulators {
    /// `None` without the Android SDK.
    adb: Option<PathBuf>,
    /// Every emulator gets an entrance to the proxy of its own, because its connections do not tell
    /// which emulator they come from.
    entrances: Entrances,
    ca_cert: PathBuf,
    connected: BTreeMap<String, Emulator>,
}

struct Emulator {
    device: Device,
    #[expect(dead_code, reason = "it only has to be dropped")]
    restorer: Restorer,
    /// Dropped last, so that the emulator does not use it any more.
    #[expect(dead_code, reason = "it only has to be dropped")]
    entrance: Entrance,
}

impl Emulators {
    pub fn new(entrances: Entrances, ca_cert: PathBuf) -> Self {
        Self {
            adb: find_adb(),
            entrances,
            ca_cert,
            connected: BTreeMap::new(),
        }
    }

    pub fn devices(&self) -> impl Iterator<Item = &Device> {
        self.connected.values().map(|it| &it.device)
    }

    /// Connects the emulators that started since the last call.
    pub fn refresh(&mut self) -> anyhow::Result<()> {
        let Some(adb) = &self.adb else {
            return Ok(());
        };
        // adb starts a server that keeps running, so it is left alone as long as possible.
        let list = if is_emulator_running() {
            run(Command::new(adb).arg("devices"))?
        } else {
            String::new()
        };
        self.update(&parse_serials(&list), &adb.clone())
    }

    fn update(&mut self, serials: &[&str], adb: &Path) -> anyhow::Result<()> {
        self.connected
            .retain(|serial, _| serials.contains(&serial.as_str()));
        let mut result = Ok(());
        for serial in serials {
            if self.connected.contains_key(*serial) {
                continue;
            }
            match self.connect(&Adb { path: adb, serial }) {
                Ok(Some(emulator)) => {
                    self.connected.insert(serial.to_string(), emulator);
                }
                Ok(None) => {}
                Err(error) => result = Err(error),
            }
        }
        result
    }

    /// `None` while the emulator is not ready yet.
    fn connect(&self, adb: &Adb) -> anyhow::Result<Option<Emulator>> {
        if adb.shell("getprop sys.boot_completed")?.trim() != "1" {
            return Ok(None);
        }
        // The name is on the first line, and `OK` on the next.
        let answer = adb.run(&["emu", "avd", "name"])?;
        let udid = answer.lines().next().unwrap_or_default().trim();
        let device = |needs_setup| Device {
            name: udid.replace('_', " "),
            udid: udid.to_string(),
            needs_setup,
        };
        let device = match self.trust(adb).with_context(|| {
            format!(
                "could not install the certificate on {}",
                device(false).name
            )
        })? {
            Trust::Everywhere => device(false),
            Trust::NeedsSetup => device(true),
            Trust::NotYet => return Ok(None),
        };

        let previous = adb.shell("settings get global http_proxy")?;
        let previous = match previous.trim() {
            "" | "null" => NO_PROXY,
            previous if is_gone(previous) => NO_PROXY,
            previous => previous,
        };
        let entrance = self.entrances.open(Client {
            app: "Android".to_string(),
            device: device.udid.clone(),
            is_emulator: true,
        })?;
        let restorer = Restorer::new(
            RESTORE_SCRIPT,
            [adb.path.as_os_str(), adb.serial.as_ref(), previous.as_ref()],
        )?;
        adb.shell(&format!(
            "settings put global http_proxy {HOST_ADDRESS}:{}",
            entrance.addr.port()
        ))?;
        Ok(Some(Emulator {
            device,
            restorer,
            entrance,
        }))
    }

    fn trust(&self, adb: &Adb) -> anyhow::Result<Trust> {
        let certificate = self
            .ca_cert
            .to_str()
            .context("its path is not readable text")?;
        if adb.shell("id -u")?.trim() != "0" {
            // Depending on its version, adb calls a refusal a failure or not.
            let answer = adb.run(&["root"]).unwrap_or_else(|error| error.to_string());
            if !answer.contains("production builds") {
                // The connection to the emulator starts anew, as root.
                return Ok(Trust::NotYet);
            }
            adb.run(&["push", certificate, DOWNLOAD])?;
            return Ok(Trust::NeedsSetup);
        }

        let hash = run(Command::new("/usr/bin/openssl")
            .args(["x509", "-noout", "-subject_hash_old", "-in"])
            .arg(certificate))?;
        adb.run(&["push", certificate, CERTIFICATE])?;
        adb.shell(&format!(
            "certificate={CERTIFICATE}\nname={}.0\n{TRUST_SCRIPT}",
            hash.trim()
        ))?;
        Ok(Trust::Everywhere)
    }
}

/// Which apps of an emulator trust the certificate.
enum Trust {
    Everywhere,
    /// Emulators with Google Play protect the system's certificates. The user has to install it,
    /// and only apps that allow it accept it then.
    NeedsSetup,
    NotYet,
}

struct Adb<'a> {
    path: &'a Path,
    serial: &'a str,
}

impl Adb<'_> {
    fn run(&self, args: &[&str]) -> anyhow::Result<String> {
        run(Command::new(self.path).args(["-s", self.serial]).args(args))
    }

    fn shell(&self, script: &str) -> anyhow::Result<String> {
        self.run(&["shell", script])
    }
}

/// Whether `proxy` is one on this Mac that does not run, such as an entrance that Peekwire could
/// not take back because the Mac lost power.
fn is_gone(proxy: &str) -> bool {
    proxy
        .strip_prefix(HOST_ADDRESS)
        .and_then(|it| it.strip_prefix(':')?.parse::<u16>().ok())
        .is_some_and(|port| TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err())
}

fn find_adb() -> Option<PathBuf> {
    let sdks = [
        env::var_os("ANDROID_HOME").map(PathBuf::from),
        env::home_dir().map(|home| home.join("Library/Android/sdk")),
    ];
    sdks.into_iter()
        .flatten()
        .map(|sdk| sdk.join("platform-tools/adb"))
        .find(|adb| adb.exists())
}

/// Reads the output of `adb devices` and leaves out phones and emulators that are not ready.
fn parse_serials(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter_map(|line| line.trim_end().strip_suffix("\tdevice"))
        .filter(|serial| serial.starts_with("emulator-"))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{fs, net::TcpListener, os::unix::fs::PermissionsExt, process};

    use super::*;
    use crate::proxy;

    #[test]
    fn lists_only_ready_emulators() {
        let output = "* daemon started successfully\nList of devices attached\n\
                      emulator-5554\tdevice\nemulator-5556\toffline\nR5CT12\tdevice\n\n";
        assert_eq!(parse_serials(output), ["emulator-5554"]);
    }

    /// Connects and disconnects an emulator with a script in place of adb, and returns the device
    /// and what the script was asked to do, except for questions. `PORT` stands for its entrance.
    fn connect(name: &str, root: &str, uid: &str, proxy: &str) -> (Option<Device>, String) {
        let dir = env::temp_dir().join(format!("peekwire-adb-{name}-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (adb, log) = (dir.join("adb"), dir.join("log"));
        let script = format!(
            r#"#!/bin/sh
shift 2
case "$*" in
    "shell getprop sys.boot_completed") echo 1 ;;
    "shell id -u") echo {uid} ;;
    "shell settings get"*) echo {proxy} ;;
    "emu avd name") printf 'Pixel_9_Pro\r\nOK\r\n' ;;
    root) echo "{root}"; exit 1 ;;
    *) echo "$*" >> "$(dirname "$0")/log" ;;
esac
"#
        );
        fs::write(&adb, script).unwrap();
        fs::set_permissions(&adb, fs::Permissions::from_mode(0o755)).unwrap();
        let proxy = proxy::start(([127, 0, 0, 1], 0).into(), &dir, |_| None).unwrap();

        let mut emulators = Emulators::new(proxy.entrances, proxy.ca_cert.clone());
        emulators.update(&["emulator-5554"], &adb).unwrap();
        let device = emulators.devices().next().cloned();
        emulators.update(&[], &adb).unwrap();

        let log = fs::read_to_string(log).unwrap_or_default();
        let mut log = log.replace(proxy.ca_cert.to_str().unwrap(), "ca.pem");
        let entrance = format!("put global http_proxy {HOST_ADDRESS}:");
        if let Some((_, rest)) = log.split_once(&entrance) {
            let port = rest.lines().next().unwrap().to_string();
            log = log.replacen(&port, "PORT", 1);
        }
        fs::remove_dir_all(dir).unwrap();
        (device, log)
    }

    #[test]
    fn leaves_the_certificate_to_the_user_with_google_play() {
        let refusal = "adbd cannot run as root in production builds";
        let (device, log) = connect("play", refusal, "2000", "null");

        let device = device.unwrap();
        assert_eq!(device.name, "Pixel 9 Pro");
        assert_eq!(device.udid, "Pixel_9_Pro");
        assert!(device.needs_setup);
        assert_eq!(
            log,
            "push ca.pem /sdcard/Download/peekwire.crt\n\
             shell settings put global http_proxy 10.0.2.2:PORT\n\
             shell settings put global http_proxy :0\n"
        );
    }

    #[test]
    fn goes_back_to_another_proxy_on_this_mac_only_while_it_runs() {
        let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let proxy = format!("{HOST_ADDRESS}:{}", other.local_addr().unwrap().port());
        let refusal = "adbd cannot run as root in production builds";

        let (_, log) = connect("other", refusal, "2000", &proxy);
        assert!(log.ends_with(&format!("http_proxy {proxy}\n")), "{log}");

        drop(other);
        let (_, log) = connect("gone", refusal, "2000", &proxy);
        assert!(log.ends_with("http_proxy :0\n"), "{log}");
    }

    #[test]
    fn installs_the_certificate_as_root() {
        let (device, log) = connect("root", "", "0", "proxy.example.com:8080");

        assert!(!device.unwrap().needs_setup);
        assert!(log.starts_with("push ca.pem /data/local/tmp/peekwire.pem\nshell certificate="));
        assert!(log.contains("mount -t tmpfs"));
        assert!(log.ends_with(
            "shell settings put global http_proxy 10.0.2.2:PORT\n\
             shell settings put global http_proxy proxy.example.com:8080\n"
        ));
    }

    #[test]
    fn waits_for_adb_to_become_root() {
        let (device, log) = connect("restart", "restarting adbd as root", "2000", "null");

        assert!(device.is_none());
        assert_eq!(log, "");
    }
}

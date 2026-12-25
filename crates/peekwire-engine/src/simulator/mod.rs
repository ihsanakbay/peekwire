//! Sends the traffic of the booted iOS Simulators and Android emulators through the proxy.
//!
//! iOS Simulators have no proxy setting of their own: they follow the Mac's. The Mac's other apps
//! therefore connect to the proxy too, and [`app_at`] tells them apart.

mod android;
mod certificate;
mod process;
mod restorer;
mod system_proxy;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use anyhow::{Context, bail};
use serde_json::Value;

pub use certificate::{distrust_on_this_mac, is_trusted_on_this_mac, trust_on_this_mac};
pub use process::app_at;
pub use system_proxy::{SystemProxy, restore_leftover};

use crate::proxy::Entrances;
use android::Emulators;

/// About half a minute, as often as Peekwire refreshes a connection.
const MAX_FAILURES: u32 = 10;
/// How long a tool may take. One that hangs would keep the user from disconnecting.
const MAX_RUN_TIME: Duration = Duration::from_secs(60);

/// Keeps the booted simulators and emulators connected to the proxy, the simulators with the help
/// of a [`SystemProxy`]. Dropping it puts the proxy settings of the emulators back.
pub struct Connection {
    ca_cert: PathBuf,
    /// The simulators that were booted when they could be listed last.
    simulators: Vec<Device>,
    /// The booted simulators that already have the certificate.
    trusting: BTreeSet<String>,
    /// How many calls in a row could not install the certificate everywhere.
    failures: u32,
    emulators: Emulators,
}

impl Connection {
    pub fn new(entrances: Entrances, ca_cert: PathBuf) -> Self {
        Self {
            emulators: Emulators::new(entrances, ca_cert.clone()),
            ca_cert,
            simulators: Vec::new(),
            trusting: BTreeSet::new(),
            failures: 0,
        }
    }

    /// Whether there are simulators, which only follow the Mac's proxy.
    pub fn needs_system_proxy(&self) -> bool {
        !self.trusting.is_empty()
    }

    /// The simulators whose apps accept Peekwire's certificate.
    pub fn trusting(&self) -> &BTreeSet<String> {
        &self.trusting
    }

    /// Connects the simulators that started since the last call and returns all that
    /// are connected.
    pub fn refresh(&mut self) -> anyhow::Result<Vec<Device>> {
        let list = run(Command::new("xcrun").args(["simctl", "list", "devices", "booted", "-j"]));
        let list_failure = self
            .update_simulators(list.and_then(|it| parse_devices(&it)))
            .err();
        let mut failure = None;
        for device in &self.simulators {
            if self.trusting.contains(&device.udid) {
                continue;
            }
            match trust(device, &self.ca_cert) {
                Ok(_) => {
                    self.trusting.insert(device.udid.clone());
                }
                Err(error) => failure = Some(error),
            }
        }
        let only_emulators_fail =
            failure.is_none() && list_failure.is_none() && !self.trusting.is_empty();
        let emulator_failure = self.emulators.refresh().err();
        // Without Xcode there are no simulators to list, but emulators work.
        let only_the_list_fails = failure.is_none()
            && list_failure.is_some()
            && self.emulators.devices().next().is_some();
        failure = failure.or(list_failure).or(emulator_failure);
        // A simulator is listed before it has finished starting, so it gets a few more tries.
        self.failures = if failure.is_some() {
            self.failures + 1
        } else {
            0
        };
        if let Some(error) = failure
            && self.failures == MAX_FAILURES
        {
            // The others stay connected.
            if !only_emulators_fail && !only_the_list_fails {
                return Err(error);
            }
            eprintln!("could not connect every device: {error:#}");
        }

        Ok(self
            .simulators
            .iter()
            .filter(|device| self.trusting.contains(&device.udid))
            .chain(self.emulators.devices())
            .cloned()
            .collect())
    }

    /// Keeps the simulators from before when they cannot be listed.
    fn update_simulators(&mut self, booted: anyhow::Result<Vec<Device>>) -> anyhow::Result<()> {
        self.simulators = booted?;
        // One that was shut down may come back erased, without the certificate.
        self.trusting
            .retain(|udid| self.simulators.iter().any(|device| device.udid == *udid));
        Ok(())
    }
}

fn trust(device: &Device, ca_cert: &Path) -> anyhow::Result<String> {
    run(Command::new("xcrun")
        .args(["simctl", "keychain", &device.udid, "add-root-cert"])
        .arg(ca_cert))
    .with_context(|| format!("could not install the certificate on {}", device.name))
}

#[derive(Clone, PartialEq)]
pub struct Device {
    pub name: String,
    /// What identifies it: the UDID of a simulator, or the name of an emulator's virtual device.
    pub udid: String,
    /// Whether its apps trust the certificate only once the user has installed it.
    pub needs_setup: bool,
}

/// Reads the output of `simctl list devices -j`, which groups the devices by runtime.
fn parse_devices(json: &str) -> anyhow::Result<Vec<Device>> {
    let list: Value = serde_json::from_str(json).context("could not read the simulator list")?;
    let runtimes = list["devices"]
        .as_object()
        .context("the simulator list has no devices")?;
    runtimes
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .map(|device| {
            let text = |key: &str| {
                device[key]
                    .as_str()
                    .map(str::to_string)
                    .with_context(|| format!("a simulator has no {key}"))
            };
            Ok(Device {
                name: text("name")?,
                udid: text("udid")?,
                needs_setup: false,
            })
        })
        .collect()
}

/// Runs `command` and returns what it printed.
fn run(command: &mut Command) -> anyhow::Result<String> {
    run_within(MAX_RUN_TIME, command)
}

fn run_within(max_time: Duration, command: &mut Command) -> anyhow::Result<String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("could not run {program}"))?;
    let pid = child.id() as libc::pid_t;
    let (sender, output) = mpsc::channel();
    thread::spawn(move || sender.send(child.wait_with_output()));
    let Ok(output) = output.recv_timeout(max_time) else {
        // SAFETY: only sends a signal.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        bail!(
            "{program} did not answer for {} seconds",
            max_time.as_secs()
        );
    };
    let output = output.with_context(|| format!("could not run {program}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        // networksetup prints its errors to stdout.
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("{program} failed: {}", format!("{stdout}{stderr}").trim());
    }
    Ok(stdout)
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process, time::Instant};

    use super::*;
    use crate::proxy;

    #[test]
    fn keeps_the_simulators_when_they_cannot_be_listed() {
        let dir = env::temp_dir().join(format!("peekwire-list-{}", process::id()));
        let proxy = proxy::start(([127, 0, 0, 1], 0).into(), &dir, |_| None).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let mut connection = Connection::new(proxy.entrances, proxy.ca_cert);
        let simulator = Device {
            name: "iPhone 17".into(),
            udid: "A-1".into(),
            needs_setup: false,
        };
        connection.update_simulators(Ok(vec![simulator])).unwrap();
        connection.trusting.insert("A-1".into());

        assert!(
            connection
                .update_simulators(Err(anyhow::anyhow!("busy")))
                .is_err()
        );
        assert_eq!(connection.simulators.len(), 1);
        assert!(connection.trusting.contains("A-1"));

        connection.update_simulators(Ok(Vec::new())).unwrap();
        assert!(connection.trusting.is_empty());
    }

    #[test]
    fn does_not_wait_for_a_tool_that_hangs() {
        let started = Instant::now();
        let result = run_within(
            Duration::from_millis(100),
            Command::new("/bin/sleep").arg("20"),
        );

        assert!(result.unwrap_err().to_string().contains("did not answer"));
        assert!(started.elapsed() < Duration::from_secs(10));
        // One that prints a lot and ends is read to the end.
        let mut script = Command::new("/bin/sh");
        script.args(["-c", "head -c 200000 /dev/zero | tr '\\0' a"]);
        assert_eq!(run(&mut script).unwrap().len(), 200_000);
    }

    #[test]
    fn lists_devices_of_every_runtime() {
        let devices = parse_devices(
            r#"{"devices": {
                "com.apple.CoreSimulator.SimRuntime.iOS-26-5": [],
                "com.apple.CoreSimulator.SimRuntime.iOS-27-3": [
                    {"name": "iPhone 17", "udid": "A-1", "state": "Booted"},
                    {"name": "iPad Air", "udid": "B-2", "state": "Booted"}
                ]
            }}"#,
        )
        .unwrap();

        let devices: Vec<_> = devices
            .iter()
            .map(|device| (device.name.as_str(), device.udid.as_str()))
            .collect();
        assert_eq!(devices, [("iPhone 17", "A-1"), ("iPad Air", "B-2")]);
    }
}

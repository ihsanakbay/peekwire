use std::{fs, net::SocketAddr, path::Path, process::Command};

use anyhow::Context;
use serde_json::{Value, json};

use super::{restorer::Restorer, run};
use crate::proxy::PAC_PATH;

const NETWORKSETUP: &str = "/usr/sbin/networksetup";

/// Where the file with the previous settings has Peekwire's own address. No service has this name.
const OWN_ADDRESS: &str = "";

/// Expects networksetup, then the service and the address of each setting. An empty address stands
/// for one that was off.
const RESTORE_SCRIPT: &str = r#"
while [ $# -ge 2 ]; do
    if [ -n "$2" ]; then
        "$0" -setautoproxyurl "$1" "$2"
    else
        "$0" -setautoproxystate "$1" off
    fi
    shift 2
done
"#;

/// The Mac's automatic proxy configuration pointing at Peekwire. Dropping it restores the previous
/// one.
///
/// It goes before proxies that are set by hand and lets connections go straight to the server while
/// nobody answers at the address, such as after the Mac went down while connected.
pub struct SystemProxy {
    #[expect(dead_code, reason = "it only has to be dropped")]
    restorer: Restorer,
}

impl SystemProxy {
    /// Saves the previous settings in the file `previous`, for [`restore_leftover`].
    pub fn set(addr: SocketAddr, previous: &Path) -> anyhow::Result<Self> {
        let (settings, url) = (Setting::read_all()?, pac_url(addr));
        let mut saved = to_json(&settings);
        saved[OWN_ADDRESS] = json!(url);
        if let Err(error) = fs::write(previous, saved.to_string()) {
            eprintln!("could not save the Mac's proxy settings: {error}");
        }
        let proxy = Self {
            restorer: spawn_restorer(NETWORKSETUP, &settings, &url)?,
        };

        // Some services, such as a VPN's, may refuse a proxy. One that accepts it is enough.
        let results: Vec<_> = settings
            .iter()
            .map(|setting| networksetup(&["-setautoproxyurl", &setting.service, &url]))
            .collect();
        if results.iter().all(Result::is_err) {
            results
                .into_iter()
                .next()
                .context("the Mac has no network service")??;
        }
        Ok(proxy)
    }
}

/// Restores settings that still point at `addr`, or where Peekwire listened then, because the Mac
/// went down while connected. Turns them off if the file `previous` does not say what they were.
pub fn restore_leftover(addr: SocketAddr, previous: &Path) -> anyhow::Result<()> {
    let url = pac_url(addr);
    let previous: Value = fs::read_to_string(previous)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let settings = leftovers(Setting::read_all()?, &previous, &url);
    drop(spawn_restorer(NETWORKSETUP, &settings, &url)?);
    Ok(())
}

/// Those of `settings` that point at Peekwire, as they were before according to `previous`.
fn leftovers(mut settings: Vec<Setting>, previous: &Value, url: &str) -> Vec<Setting> {
    let is_own = |it: &str| it == url || previous[OWN_ADDRESS] == it;
    settings.retain(|setting| setting.url.as_deref().is_some_and(is_own));
    for setting in &mut settings {
        let before = previous[&setting.service].as_str();
        setting.url = before.filter(|it| !is_own(it)).map(str::to_string);
    }
    settings
}

fn pac_url(addr: SocketAddr) -> String {
    format!("http://{addr}{PAC_PATH}")
}

/// The address of each setting that is on, by service.
fn to_json(settings: &[Setting]) -> Value {
    let mut json = json!({});
    for Setting { service, url } in settings {
        if let Some(url) = url {
            json[service] = json!(url);
        }
    }
    json
}

/// The automatic proxy configuration of a network service.
struct Setting {
    service: String,
    /// `None` when it is off.
    url: Option<String>,
}

impl Setting {
    fn read_all() -> anyhow::Result<Vec<Self>> {
        parse_services(&networksetup(&["-listallnetworkservices"])?)
            .into_iter()
            .map(|service| {
                let output = networksetup(&["-getautoproxyurl", service])?;
                Ok(Self {
                    service: service.to_string(),
                    url: parse_url(&output),
                })
            })
            .collect()
    }
}

fn spawn_restorer(
    networksetup: &str,
    settings: &[Setting],
    peekwire: &str,
) -> anyhow::Result<Restorer> {
    let mut args = vec![networksetup];
    for Setting { service, url } in settings {
        // Never go back to Peekwire itself.
        let url = url.as_deref().filter(|it| *it != peekwire);
        args.extend([service, url.unwrap_or_default()]);
    }
    Restorer::new(RESTORE_SCRIPT, args)
}

fn networksetup(args: &[&str]) -> anyhow::Result<String> {
    run(Command::new(NETWORKSETUP).args(args))
}

/// Reads `-listallnetworkservices`: a line of explanation, then the services. Disabled ones start
/// with an asterisk.
fn parse_services(output: &str) -> Vec<&str> {
    output
        .lines()
        .skip(1)
        .filter(|service| !service.is_empty() && !service.starts_with('*'))
        .collect()
}

/// Reads `-getautoproxyurl`.
fn parse_url(output: &str) -> Option<String> {
    let value = |name: &str| {
        output
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
    };
    (value("Enabled")? == "Yes").then(|| value("URL").map(str::to_string))?
}

#[cfg(test)]
mod tests {
    use std::{env, fs, os::unix::fs::PermissionsExt, process};

    use super::*;

    #[test]
    fn skips_disabled_services() {
        let output = "An asterisk (*) denotes that a network service is disabled.\n\
                      USB 10/100 LAN\n*Thunderbolt Bridge\nWi-Fi\n";
        assert_eq!(parse_services(output), ["USB 10/100 LAN", "Wi-Fi"]);
    }

    #[test]
    fn reads_only_enabled_settings() {
        let output = |enabled| format!("URL: http://example.com/a.pac\nEnabled: {enabled}\n");
        assert_eq!(
            parse_url(&output("Yes")).unwrap(),
            "http://example.com/a.pac"
        );
        assert_eq!(parse_url(&output("No")), None);
        assert_eq!(parse_url("URL: (null)\nEnabled: No\n"), None);
    }

    fn setting(service: &str, url: Option<&str>) -> Setting {
        Setting {
            service: service.to_string(),
            url: url.map(str::to_string),
        }
    }

    /// Runs the restorer with a script that logs its arguments in place of networksetup.
    #[test]
    fn restores_the_previous_settings() {
        let dir = env::temp_dir().join(format!("peekwire-restore-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (script, log) = (dir.join("networksetup"), dir.join("log"));
        fs::write(
            &script,
            "#!/bin/sh\nprintf '%s|' \"$@\" >> \"$(dirname \"$0\")/log\"\necho >> \"$(dirname \"$0\")/log\"\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let peekwire = pac_url(([127, 0, 0, 1], 9191).into());
        let settings = [
            setting("Wi-Fi", None),
            setting("My \"LAN\"", Some("http://example.com/a.pac")),
            setting("USB", Some(&peekwire)),
        ];

        let restorer = spawn_restorer(script.to_str().unwrap(), &settings, &peekwire).unwrap();
        let proxy = SystemProxy { restorer };
        assert!(!log.exists());
        drop(proxy);

        let restored = fs::read_to_string(&log).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(
            restored,
            "-setautoproxystate|Wi-Fi|off|\n\
             -setautoproxyurl|My \"LAN\"|http://example.com/a.pac|\n\
             -setautoproxystate|USB|off|\n"
        );
    }

    #[test]
    fn finds_what_is_left_from_another_port() {
        let (old, new) = (
            "http://127.0.0.1:9191/proxy.pac",
            "http://127.0.0.1:8888/proxy.pac",
        );
        let other = "http://127.0.0.1:1089/proxy.pac";
        let settings = || {
            vec![
                setting("Wi-Fi", Some(old)),
                setting("USB", Some(new)),
                setting("LAN", Some(other)),
                setting("VPN", None),
            ]
        };
        let found = |previous: Value| -> Vec<_> {
            let left = leftovers(settings(), &previous, new).into_iter();
            left.map(|it| (it.service, it.url)).collect()
        };
        let before = "http://example.com/a.pac";

        let previous = json!({ "": old, "Wi-Fi": before, "USB": old });
        let expected = [("Wi-Fi".into(), Some(before.into())), ("USB".into(), None)];
        assert_eq!(found(previous), expected);
        // Written before Peekwire could listen anywhere else.
        assert_eq!(found(json!({})), [("USB".into(), None)]);
    }

    #[test]
    fn remembers_the_previous_settings() {
        let json = to_json(&[
            setting("My \"LAN\"", Some("http://example.com/a.pac")),
            setting("Wi-Fi", None),
        ]);
        assert_eq!(json, json!({ "My \"LAN\"": "http://example.com/a.pac" }));
    }
}

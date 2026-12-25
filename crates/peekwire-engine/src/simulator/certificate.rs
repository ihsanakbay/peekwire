//! Lets the Mac's own apps trust Peekwire's certificate.

use std::{env, path::Path, process::Command, time::Duration};

use anyhow::Context;
use hudsucker::rustls::pki_types::{CertificateDer, pem::PemObject};
use rustls_native_certs::load_native_certs;

use super::run_within;

/// How long the user has to enter their password.
const MAX_WAIT: Duration = Duration::from_secs(5 * 60);

/// Whether the Mac trusts the certificate for connections.
pub fn is_trusted_on_this_mac(ca_cert: &Path) -> anyhow::Result<bool> {
    let certificate = CertificateDer::from_pem_file(ca_cert).context("no certificate")?;
    Ok(load_native_certs().certs.contains(&certificate))
}

/// Has the Mac trust the certificate for connections, which macOS asks the user's password for. Does
/// nothing if it does already.
pub fn trust_on_this_mac(ca_cert: &Path) -> anyhow::Result<()> {
    if is_trusted_on_this_mac(ca_cert)? {
        return Ok(());
    }
    let keychain = env::home_dir()
        .context("could not find the home directory")?
        .join("Library/Keychains/login.keychain-db");
    run_within(
        MAX_WAIT,
        Command::new("/usr/bin/security")
            .args(["add-trusted-cert", "-r", "trustRoot", "-p", "ssl", "-k"])
            .args([&keychain, ca_cert]),
    )?;
    Ok(())
}

/// Takes back [`trust_on_this_mac`], for which macOS asks the user too. The certificate stays in the
/// keychain, where it does nothing any more.
pub fn distrust_on_this_mac(ca_cert: &Path) -> anyhow::Result<()> {
    run_within(
        MAX_WAIT,
        Command::new("/usr/bin/security")
            .arg("remove-trusted-cert")
            .arg(ca_cert),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, process};

    use super::*;
    use crate::proxy::ca::{CERT_FILE, load_or_create};

    #[test]
    fn a_new_certificate_is_not_trusted() {
        let dir = env::temp_dir().join(format!("peekwire-trust-{}", process::id()));
        load_or_create(&dir).unwrap();

        let is_trusted = is_trusted_on_this_mac(&dir.join(CERT_FILE));
        fs::remove_dir_all(&dir).unwrap();

        assert!(!is_trusted.unwrap());
        assert!(is_trusted_on_this_mac(&dir.join(CERT_FILE)).is_err());
    }
}

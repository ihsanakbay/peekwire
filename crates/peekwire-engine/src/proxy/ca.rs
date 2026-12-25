use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    net::IpAddr,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use hudsucker::{
    certificate_authority::{CertificateAuthority, RcgenAuthority},
    hyper::http::uri::Authority,
    rcgen::{
        BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
        IsCa, Issuer, KeyPair, KeyUsagePurpose, SanType, date_time_ymd,
    },
    rustls::{ServerConfig, crypto::aws_lc_rs, pki_types::PrivatePkcs8KeyDer},
};

pub const CERT_FILE: &str = "peekwire-ca.pem";
const KEY_FILE: &str = "peekwire-ca-key.pem";

/// How long the certificate of an IP address is valid. Apple allows no more than 825 days.
const VALIDITY: Duration = Duration::from_secs(365 * 24 * 60 * 60);
/// Emulators whose clock is a bit behind accept a certificate too.
const CLOCK_TOLERANCE: Duration = Duration::from_secs(24 * 60 * 60);

/// Lets all entrances of the proxy use the same certificates.
#[derive(Clone)]
pub struct SharedAuthority {
    domains: Arc<RcgenAuthority>,
    /// Signs the certificates of IP addresses, which hudsucker would issue as if they were domains.
    issuer: Arc<Issuer<'static, KeyPair>>,
    /// What was issued for IP addresses, so that every connection does not get a new certificate.
    addresses: Arc<Mutex<HashMap<IpAddr, Arc<ServerConfig>>>>,
}

impl SharedAuthority {
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let domains =
            RcgenAuthority::new(load_or_create(dir)?, 1_000, aws_lc_rs::default_provider());
        Ok(Self {
            domains: Arc::new(domains),
            issuer: Arc::new(load_or_create(dir)?),
            addresses: Arc::default(),
        })
    }

    fn address_config(&self, address: IpAddr) -> anyhow::Result<ServerConfig> {
        let now = SystemTime::now();
        let mut params = CertificateParams::default();
        // No two certificates of one authority may have the same number.
        let number = now.duration_since(UNIX_EPOCH)?.as_nanos() as u64;
        params.serial_number = Some(number.into());
        params.not_before = (now - CLOCK_TOLERANCE).into();
        params.not_after = (now + VALIDITY).into();
        params.distinguished_name = DistinguishedName::new();
        params
            .distinguished_name
            .push(DnType::CommonName, address.to_string());
        params.subject_alt_names = vec![SanType::IpAddress(address)];
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;

        let key = self.issuer.key();
        let certificate = params.signed_by(key, &self.issuer)?.into();
        let key = PrivatePkcs8KeyDer::from(key.serialize_der()).into();
        let mut config =
            ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()?
                .with_no_client_auth()
                .with_single_cert(vec![certificate], key)?;
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(config)
    }
}

impl CertificateAuthority for SharedAuthority {
    async fn gen_server_config(&self, authority: &Authority) -> Arc<ServerConfig> {
        // An IPv6 address has brackets here.
        let host = authority.host().trim_matches(['[', ']']);
        if let Ok(address) = host.parse() {
            if let Some(config) = self.addresses.lock().unwrap().get(&address) {
                return config.clone();
            }
            match self.address_config(address) {
                Ok(config) => {
                    let config = Arc::new(config);
                    let mut addresses = self.addresses.lock().unwrap();
                    addresses.insert(address, config.clone());
                    return config;
                }
                Err(error) => eprintln!("could not issue a certificate for {address}: {error:#}"),
            }
        }
        self.domains.gen_server_config(authority).await
    }
}

/// Loads the root certificate from `dir`, creating it on first launch.
///
/// Every install gets its own key: anyone holding it can impersonate any site to a device
/// that trusts the certificate.
pub fn load_or_create(dir: &Path) -> anyhow::Result<Issuer<'static, KeyPair>> {
    let cert_path = dir.join(CERT_FILE);
    let key_path = dir.join(KEY_FILE);

    if !cert_path.exists() || !key_path.exists() {
        create(dir, &cert_path, &key_path)?;
    }

    let key = KeyPair::from_pem(&fs::read_to_string(&key_path)?)
        .with_context(|| format!("invalid key in {}", key_path.display()))?;
    Issuer::from_ca_cert_pem(&fs::read_to_string(&cert_path)?, key)
        .with_context(|| format!("invalid certificate in {}", cert_path.display()))
}

fn create(dir: &Path, cert_path: &Path, key_path: &Path) -> anyhow::Result<()> {
    let mut params = CertificateParams::default();
    params
        .distinguished_name
        .push(DnType::CommonName, "Peekwire CA");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    params.not_before = date_time_ymd(2026, 1, 1);
    params.not_after = date_time_ymd(2036, 1, 1);

    let key = KeyPair::generate()?;
    let cert = params.self_signed(&key)?;

    fs::create_dir_all(dir)?;
    // Remove a leftover key first: `mode` only applies to newly created files.
    if key_path.exists() {
        fs::remove_file(key_path)?;
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(key_path)?
        .write_all(key.serialize_pem().as_bytes())?;
    fs::write(cert_path, cert.pem())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        env,
        net::{TcpListener, TcpStream},
        process, thread,
    };

    use hudsucker::rustls::{
        ClientConfig, ClientConnection, RootCertStore, ServerConnection,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    };

    use super::*;

    #[tokio::test]
    async fn issues_certificates_that_clients_accept() {
        let dir = env::temp_dir().join(format!("peekwire-ca-{}", process::id()));
        let authority = SharedAuthority::load(&dir).unwrap();
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_file(dir.join(CERT_FILE)).unwrap())
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
        let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let config = Arc::new(config);

        for (host, name) in [
            ("example.com:443", "example.com"),
            ("192.168.1.20:8443", "192.168.1.20"),
            ("[::1]:8443", "::1"),
        ] {
            let server = authority.gen_server_config(&host.parse().unwrap()).await;
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = ServerConnection::new(server)
                    .unwrap()
                    .complete_io(&mut stream);
            });

            let name = ServerName::try_from(name).unwrap();
            let mut client = ClientConnection::new(config.clone(), name).unwrap();
            let result = client.complete_io(&mut TcpStream::connect(addr).unwrap());
            assert!(result.is_ok(), "{host}: {result:?}");
        }
    }
}

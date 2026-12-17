use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use ironrdp_server::TlsIdentityCtx;
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, KeyPair,
    KeyUsagePurpose, PKCS_RSA_SHA256,
};
use rsa::RsaPrivateKey;
use rsa::pkcs8::EncodePrivateKey;
use rustls_pki_types::PrivatePkcs8KeyDer;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use time::{Duration as TimeDuration, OffsetDateTime};
use tokio_rustls::TlsAcceptor;

pub struct ServerTlsIdentity {
    pub acceptor: TlsAcceptor,
    pub pub_key: Vec<u8>,
    pub cert_der: Vec<u8>,
    pub sha256_fingerprint: String,
    pub sha1_fingerprint: String,
    pub generated_fresh: bool,
}

impl ServerTlsIdentity {
    /// Loads existing `cert.pem` + `key.pem` or generates a persistent 10-year RSA 2048
    /// self-signed certificate (`CN=android-rdps`, `serverAuth` EKU) saved with `0600` permissions.
    pub fn load_or_generate(cert_path: &Path, key_path: &Path) -> Result<Self> {
        let generated_fresh = if !cert_path.exists() || !key_path.exists() {
            generate_and_persist_rsa2048(cert_path, key_path)?;
            true
        } else {
            false
        };

        let ctx = TlsIdentityCtx::init_from_paths(cert_path, key_path)
            .with_context(|| format!("failed to load TLS identity from {}", cert_path.display()))?;
        let acceptor = ctx
            .make_acceptor()
            .context("failed to build rustls TlsAcceptor")?;
        let cert_der = ctx
            .certs
            .first()
            .context("certificate chain is empty")?
            .as_ref()
            .to_vec();

        let sha256_fingerprint = format_colon_hex(&Sha256::digest(&cert_der));
        let sha1_fingerprint = format_colon_hex(&Sha1::digest(&cert_der));

        Ok(Self {
            acceptor,
            pub_key: ctx.pub_key,
            cert_der,
            sha256_fingerprint,
            sha1_fingerprint,
            generated_fresh,
        })
    }
}

fn generate_and_persist_rsa2048(cert_path: &Path, key_path: &Path) -> Result<()> {
    let mut rng = rsa::rand_core::OsRng;
    let rsa_key = RsaPrivateKey::new(&mut rng, 2048).context("failed to generate RSA 2048 key")?;
    let pkcs8_der = rsa_key
        .to_pkcs8_der()
        .context("failed to encode RSA key as PKCS#8 DER")?;

    let key_pair = KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(pkcs8_der.as_bytes()),
        &PKCS_RSA_SHA256,
    )
    .context("rcgen rejected generated RSA 2048 PKCS#8 key")?;

    let mut params = CertificateParams::new(vec!["android-rdps".to_string()])
        .context("failed to construct CertificateParams")?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "android-rdps");
    params.distinguished_name = dn;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];

    let now = OffsetDateTime::now_utc();
    params.not_before = now - TimeDuration::hours(24);
    params.not_after = now + TimeDuration::days(3650);

    let cert = params
        .self_signed(&key_pair)
        .context("failed to self-sign RSA 2048 certificate")?;

    write_secret_file(cert_path, cert.pem().as_bytes())?;
    write_secret_file(key_path, key_pair.serialize_pem().as_bytes())?;
    Ok(())
}

fn write_secret_file(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }

    let tmp_path = path.with_extension("pem.tmp");
    {
        #[cfg(unix)]
        let mut f = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp_path)
        }
        .with_context(|| format!("failed to create {}", tmp_path.display()))?;

        #[cfg(not(unix))]
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)
            .with_context(|| format!("failed to create {}", tmp_path.display()))?;

        f.write_all(contents)
            .and_then(|()| f.sync_all())
            .with_context(|| format!("failed writing {}", tmp_path.display()))?;
    }

    fs::rename(&tmp_path, path).with_context(|| {
        format!(
            "failed renaming {} -> {}",
            tmp_path.display(),
            path.display()
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn format_colon_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        out.push_str(&format!("{b:02X}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_and_reloads_rsa2048_tls_identity_with_dual_fingerprints() {
        let dir = std::env::temp_dir().join(format!("rdps-tls-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cert_path = dir.join("cert.pem");
        let key_path = dir.join("key.pem");

        let id1 = ServerTlsIdentity::load_or_generate(&cert_path, &key_path).unwrap();
        assert!(id1.generated_fresh);
        assert!(!id1.pub_key.is_empty());
        // SHA-256 = 32 bytes = 95 chars with colons; SHA-1 = 20 bytes = 59 chars with colons
        assert_eq!(id1.sha256_fingerprint.len(), 95);
        assert_eq!(id1.sha1_fingerprint.len(), 59);

        let id2 = ServerTlsIdentity::load_or_generate(&cert_path, &key_path).unwrap();
        assert!(!id2.generated_fresh);
        assert_eq!(id1.sha256_fingerprint, id2.sha256_fingerprint);
        assert_eq!(id1.sha1_fingerprint, id2.sha1_fingerprint);

        let _ = fs::remove_dir_all(&dir);
    }
}

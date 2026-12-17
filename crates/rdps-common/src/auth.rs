use md4::{Digest, Md4};
use subtle::ConstantTimeEq;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("password must not be empty")]
    EmptyPassword,
    #[error("nt_hash must be a 32-character hexadecimal string")]
    InvalidNtHashFormat,
}

/// Computes NTLMv2 `nt_hash = hex(MD4(UTF-16LE(password)))`.
pub fn compute_nt_hash(password: &str) -> Result<String, AuthError> {
    if password.is_empty() {
        return Err(AuthError::EmptyPassword);
    }
    let mut hasher = Md4::new();
    for code_unit in password.encode_utf16() {
        hasher.update(code_unit.to_le_bytes());
    }
    let digest = hasher.finalize();
    Ok(bytes_to_hex_lower(&digest))
}

pub fn parse_nt_hash_hex(hex_str: &str) -> Result<[u8; 16], AuthError> {
    let trimmed = hex_str.trim();
    if trimmed.len() != 32 {
        return Err(AuthError::InvalidNtHashFormat);
    }
    let mut out = [0u8; 16];
    let (pairs, _) = trimmed.as_bytes().as_chunks::<2>();
    for (i, &[hi_b, lo_b]) in pairs.iter().enumerate() {
        let hi = hex_nibble(hi_b).ok_or(AuthError::InvalidNtHashFormat)?;
        let lo = hex_nibble(lo_b).ok_or(AuthError::InvalidNtHashFormat)?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

pub fn verify_nt_hash(password: &str, expected_hex: &str) -> Result<bool, AuthError> {
    let expected = parse_nt_hash_hex(expected_hex)?;
    let actual_hex = compute_nt_hash(password)?;
    let actual = parse_nt_hash_hex(&actual_hex)?;
    Ok(actual.ct_eq(&expected).into())
}

/// Strips Windows `DOMAIN\user` prefix or `user@domain` UPN suffix unless `strict_domain` rejects it.
pub fn normalize_username(raw: &str, strict_domain: Option<&str>) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    let strict = strict_domain.map(str::trim).filter(|s| !s.is_empty());

    if let Some((domain, user)) = raw.split_once('\\') {
        let user = user.trim();
        if user.is_empty() {
            return None;
        }
        if let Some(expected_dom) = strict
            && domain != "."
            && !domain.eq_ignore_ascii_case(expected_dom)
        {
            return None;
        }
        return Some(user.to_ascii_lowercase());
    }

    if let Some((user, domain)) = raw.split_once('@') {
        let user = user.trim();
        if user.is_empty() {
            return None;
        }
        if let Some(expected_dom) = strict
            && !domain.eq_ignore_ascii_case(expected_dom)
        {
            return None;
        }
        return Some(user.to_ascii_lowercase());
    }

    if strict.is_some() {
        return None;
    }

    Some(raw.to_ascii_lowercase())
}

pub fn matches_username(
    client_user: &str,
    configured_user: &str,
    strict_domain: Option<&str>,
) -> bool {
    let configured = configured_user.trim();
    if configured.is_empty() {
        return false;
    }
    match normalize_username(client_user, strict_domain) {
        Some(norm) => norm.eq_ignore_ascii_case(configured),
        None => false,
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn bytes_to_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_known_nt_hash_vector() {
        // Classic MS-NLMP test vector: NT Hash("Password") = a4f49c406510bdcab6824ee7c30fd852
        let hash = compute_nt_hash("Password").unwrap();
        assert_eq!(hash, "a4f49c406510bdcab6824ee7c30fd852");
        assert!(verify_nt_hash("Password", &hash).unwrap());
        assert!(!verify_nt_hash("password", &hash).unwrap());
    }

    #[test]
    fn strips_windows_domain_and_upn() {
        assert_eq!(
            normalize_username(r"DESKTOP-PC\Android", None),
            Some("android".into())
        );
        assert_eq!(
            normalize_username(r".\android", None),
            Some("android".into())
        );
        assert_eq!(
            normalize_username("MicrosoftAccount\\android@outlook.com", None),
            Some("android@outlook.com".into())
        );
        assert_eq!(
            normalize_username("android@corp.local", None),
            Some("android".into())
        );
        assert!(matches_username(r"WORKGROUP\kylin", "kylin", None));
        assert!(matches_username("kylin@domain.local", "Kylin", None));
    }

    #[test]
    fn enforces_strict_domain_when_configured() {
        assert!(matches_username(r"MYDOM\kylin", "kylin", Some("mydom")));
        assert!(matches_username(r".\kylin", "kylin", Some("mydom")));
        assert!(!matches_username(r"OTHER\kylin", "kylin", Some("mydom")));
        assert!(!matches_username("kylin", "kylin", Some("mydom")));
    }
}

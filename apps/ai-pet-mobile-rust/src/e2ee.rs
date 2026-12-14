//! RFC 5869 HKDF-SHA256 deterministic key derivation for P3 Cloud Tunnel
//! blind forwarding (`authKey` separated from `e2eeKey`).
//!
//! Built directly on `sha2::Sha256` with zero extra Cargo dependencies so it
//! produces bit-identical keys across Rust, Node `crypto.hkdfSync`, Swift
//! `CryptoKit`, and Android `javax.crypto`.

use serde_json::json;
use sha2::{Digest, Sha256};
use std::ffi::{c_char, CStr, CString};

pub const INFO_TUNNEL_AUTH: &[u8] = b"baifan-cloud-tunnel-auth-v1";
pub const INFO_TUNNEL_E2EE: &[u8] = b"baifan-cloud-tunnel-e2ee-v1";

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

/// RFC 5869 HKDF-SHA256 deriving a 32-byte key.
pub fn hkdf_sha256_32(ikm: &[u8], salt: &[u8], info: &[u8]) -> [u8; 32] {
    let actual_salt = if salt.is_empty() { &[0u8; 32][..] } else { salt };
    let prk = hmac_sha256(actual_salt, ikm);
    let mut t1_input = Vec::with_capacity(info.len() + 1);
    t1_input.extend_from_slice(info);
    t1_input.push(1u8);
    hmac_sha256(&prk, &t1_input)
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn derive_tunnel_keys(pairing_token: &str, device_id: &str) -> ([u8; 32], [u8; 32]) {
    let salt = device_id.as_bytes();
    let ikm = pairing_token.as_bytes();
    let auth_key = hkdf_sha256_32(ikm, salt, INFO_TUNNEL_AUTH);
    let e2ee_key = hkdf_sha256_32(ikm, salt, INFO_TUNNEL_E2EE);
    (auth_key, e2ee_key)
}

#[no_mangle]
pub unsafe extern "C" fn kw_tunnel_derive_keys(
    pairing_token: *const c_char,
    device_id: *const c_char,
) -> *mut c_char {
    if pairing_token.is_null() || device_id.is_null() {
        return std::ptr::null_mut();
    }
    let (Ok(tok), Ok(dev)) = (
        CStr::from_ptr(pairing_token).to_str(),
        CStr::from_ptr(device_id).to_str(),
    ) else {
        return std::ptr::null_mut();
    };
    if tok.trim().len() < 24 || dev.trim().is_empty() {
        return std::ptr::null_mut();
    }
    let (auth, e2ee) = derive_tunnel_keys(tok.trim(), dev.trim());
    let payload = json!({
        "authKeyHex": hex_encode(&auth),
        "e2eeKeyHex": hex_encode(&e2ee),
    });
    CString::new(payload.to_string()).map_or(std::ptr::null_mut(), CString::into_raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc5869_test_case_1_matches_exact_bytes() {
        // RFC 5869 Appendix A.1 (first 32 bytes of OKM)
        let ikm = [0x0bu8; 22];
        let salt = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c,
        ];
        let info = [0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9];
        let okm = hkdf_sha256_32(&ikm, &salt, &info);
        assert_eq!(
            hex_encode(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf"
        );
    }

    #[test]
    fn auth_and_e2ee_keys_are_domain_separated() {
        let (auth, e2ee) = derive_tunnel_keys("0123456789abcdef0123456789abcdef", "mac-dev-01");
        assert_ne!(auth, e2ee);
        let (auth2, _) = derive_tunnel_keys("0123456789abcdef0123456789abcdef", "mac-dev-02");
        assert_ne!(auth, auth2);
    }
}

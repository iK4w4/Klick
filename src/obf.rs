//! String obfuscation.
//!
//! Important strings (file names, the registry path, the credit
//! links) are stored XOR-encoded and decoded only at the moment
//! of use, so a plain `strings` dump of the exe shows none of
//! them. This stops casual copying and rebranding; no local exe
//! can be made truly uncrackable, and this does not pretend
//! otherwise.

const KEY: u8 = 0x5A;

/// Decode an XOR-encoded byte string. The decoded bytes are
/// UTF-8: a byte-to-char cast would be a Latin-1 mapping,
/// silently wrong for any string containing a byte >= 0x80.
/// Invalid UTF-8 decodes to an empty string rather than garbage.
pub fn decode(bytes: &[u8]) -> String {
    // The input passes through black_box on purpose: decode
    // is a tiny pure function over constant slices, and the
    // optimizer can evaluate it at compile time and embed the
    // DECODED strings in the exe. An opaque input keeps the XOR
    // a runtime act, which is the entire point of the module.
    let bytes = std::hint::black_box(bytes);
    let raw: Vec<u8> = bytes.iter().map(|b| b ^ KEY).collect();
    String::from_utf8(raw).unwrap_or_default()
}

/// Decode an XOR-encoded string as NUL-terminated UTF-16, for
/// the wide Win32 APIs.
pub fn decode_w(bytes: &[u8]) -> Vec<u16> {
    let mut v: Vec<u16> = decode(bytes).encode_utf16().collect();
    v.push(0);
    v
}

/// The credit links on the About card, encoded like everything
/// else in this module and decoded only when a button is clicked.
const TELEGRAM_X: &[u8] = &[
    0x32, 0x2E, 0x2E, 0x2A, 0x29, 0x60, 0x75, 0x75, 0x2E, 0x74, 0x37, 0x3F, 0x75, 0x33, 0x11, 0x6E,
    0x2D, 0x6E,
];
const GITHUB_X: &[u8] = &[
    0x32, 0x2E, 0x2E, 0x2A, 0x29, 0x60, 0x75, 0x75, 0x3D, 0x33, 0x2E, 0x32, 0x2F, 0x38, 0x74, 0x39,
    0x35, 0x37, 0x75, 0x33, 0x11, 0x6E, 0x2D, 0x6E, 0x75, 0x11, 0x36, 0x33, 0x39, 0x31,
];

pub fn telegram_url() -> String {
    decode(TELEGRAM_X)
}

pub fn github_url() -> String {
    decode(GITHUB_X)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_round_trip() {
        // "klick.toml" XOR 0x5A — the same bytes config.rs stores.
        let enc: &[u8] = &[0x31, 0x36, 0x33, 0x39, 0x31, 0x74, 0x2E, 0x35, 0x37, 0x36];
        assert_eq!(decode(enc), "klick.toml");
        assert_eq!(decode_w(enc).len(), 11);
    }

    #[test]
    fn credit_links_decode() {
        assert_eq!(telegram_url(), "https://t.me/iK4w4");
        assert_eq!(github_url(), "https://github.com/iK4w4/Klick");
    }
}

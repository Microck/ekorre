//! Standard Base64 (RFC 4648, section 4), for HTTP Basic logins.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut group = [0; 4];
        group[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(group);
        // One byte gives two characters, two give three and three give four.
        for position in 0..4 {
            text.push(if position <= chunk.len() {
                ALPHABET[(bits >> (18 - 6 * position) & 63) as usize].into()
            } else {
                '='
            });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    /// The test vectors in section 10 of the RFC, and one that uses `+` and `/`.
    #[test]
    fn encodes_the_vectors_of_the_rfc() {
        for (input, expected) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
            (&[0xfb, 0xef, 0xff], "++//"),
        ] {
            assert_eq!(super::encode(input), expected);
        }
    }
}

use sha2::{Digest, Sha256};

/// The checksum as people and files write it.
pub(crate) fn sha256(bytes: impl AsRef<[u8]>) -> String {
    to_lower_hex(&Sha256::digest(bytes))
}

pub(crate) fn to_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use std::fs;
}

//! A typed secret: masked in debug output, never copied by growing, and
//! overwritten when it is no longer needed.

/// Longer than any password or one-time code a person types or pastes.
pub(crate) const MAX_SECRET_BYTES: usize = 4096;

pub(crate) struct Secret(Vec<u8>);

impl Default for Secret {
    fn default() -> Self {
        // Reserved once: a growing buffer would leave copies behind.
        Self(Vec::with_capacity(MAX_SECRET_BYTES))
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Secret {
    pub(crate) fn from_text(text: &str) -> Self {
        let mut secret = Self::default();
        secret.push_bytes(text.as_bytes());
        secret
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Characters to mask on screen.
    pub(crate) fn chars(&self) -> usize {
        self.0.iter().filter(|&&byte| byte & 0xc0 != 0x80).count()
    }

    /// False when full, and then nothing is added.
    pub(crate) fn push_bytes(&mut self, bytes: &[u8]) -> bool {
        if self.0.len() + bytes.len() > MAX_SECRET_BYTES {
            return false;
        }
        self.0.extend_from_slice(bytes);
        true
    }

    pub(crate) fn push(&mut self, ch: char) -> bool {
        let mut utf8 = [0; 4];
        let added = self.push_bytes(ch.encode_utf8(&mut utf8).as_bytes());
        wipe(&mut utf8);
        added
    }

    pub(crate) fn pop(&mut self) {
        while let Some(last) = self.0.last_mut() {
            let continuation = *last & 0xc0 == 0x80;
            wipe(std::slice::from_mut(last));
            self.0.pop();
            if !continuation {
                break;
            }
        }
    }

    /// Drops the first `count` bytes.
    pub(crate) fn remove_front(&mut self, count: usize) {
        let kept = self.0.len().saturating_sub(count);
        let start = self.0.len() - kept;
        self.0.copy_within(start.., 0);
        wipe(&mut self.0[kept..]);
        self.0.truncate(kept);
    }

    pub(crate) fn clear(&mut self) {
        wipe(&mut self.0);
        self.0.clear();
    }
}

/// Zeroes memory in a way the compiler may not skip.
pub(crate) fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: `byte` is a valid, exclusive reference.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_whole_characters_and_hides_the_text() {
        let mut secret = Secret::default();
        for ch in "pa\u{df}\u{1f511}\t".chars() {
            assert!(secret.push(ch));
        }
        assert_eq!(secret.bytes(), "pa\u{df}\u{1f511}\t".as_bytes());
        assert_eq!(secret.chars(), 5);
        assert_eq!(format!("{secret:?}"), "Secret");
        secret.pop();
        secret.pop();
        assert_eq!(secret.bytes(), "pa\u{df}".as_bytes());
        secret.remove_front(1);
        assert_eq!(secret.bytes(), "a\u{df}".as_bytes());
        secret.remove_front(100);
        assert!(secret.is_empty());
        secret.pop();
        assert!(secret.is_empty());
    }

    #[test]
    fn removed_text_is_overwritten_and_the_buffer_never_moves() {
        let mut secret = Secret::default();
        let start = secret.0.as_ptr();
        assert!(secret.push_bytes(&[b'x'; MAX_SECRET_BYTES]));
        assert!(!secret.push('y'));
        assert_eq!(secret.0.as_ptr(), start);
        secret.pop();
        secret.clear();
        // SAFETY: the buffer keeps its capacity and every byte was initialized.
        let old = unsafe { std::slice::from_raw_parts(start, MAX_SECRET_BYTES) };
        assert!(old.iter().all(|&byte| byte == 0));
    }
}

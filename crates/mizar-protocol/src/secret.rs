//! Volatile wiping for secret key and seed material.
//!
//! The crate has no zeroize dependency. Writes go through `write_volatile` so
//! the compiler cannot elide them as dead stores before a buffer is dropped.

/// Overwrite every byte with zero through volatile writes.
pub(crate) fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned mutable reference into `bytes`.
        unsafe {
            std::ptr::write_volatile(byte, 0);
        }
    }
    std::hint::black_box(bytes);
}

/// Overwrite a string's contents and clear it.
///
/// Zero is valid UTF-8 (`NUL`), so the bytes can be wiped in place before the
/// length is reset.
pub(crate) fn wipe_string(value: &mut String) {
    // SAFETY: replacing every byte with 0 keeps the string valid UTF-8.
    unsafe {
        wipe(value.as_bytes_mut());
    }
    value.clear();
}

#[cfg(test)]
mod tests {
    use super::{wipe, wipe_string};

    #[test]
    fn wipe_clears_arrays_and_strings() {
        let mut bytes = [0xa5u8; 32];
        wipe(&mut bytes);
        assert_eq!(bytes, [0u8; 32]);
        let mut secret = String::from("super-secret");
        wipe_string(&mut secret);
        assert!(secret.is_empty());
    }
}

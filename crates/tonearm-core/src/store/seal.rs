//! How saved data is locked on a Mac: with one key, which the Keychain keeps,
//! so macOS asks about Tonearm once at most rather than for each file.

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};

pub(super) const KEY_LEN: usize = 32;

fn cipher(key: &[u8]) -> Option<LessSafeKey> {
    Some(LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, key).ok()?))
}

/// `input` locked with `key`, after the random number it was locked with.
pub(super) fn seal(key: &[u8], input: &[u8]) -> Option<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).ok()?;
    let mut locked = input.to_vec();
    cipher(key)?.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut locked).ok()?;
    Some([&nonce[..], &locked].concat())
}

/// What `seal` locked. None with another key, or once changed.
pub(super) fn open(key: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let (nonce, locked) = sealed.split_at_checked(NONCE_LEN)?;
    let mut opened = locked.to_vec();
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let length = cipher(key)?.open_in_place(nonce, Aad::empty(), &mut opened).ok()?.len();
    opened.truncate(length);
    Some(opened)
}

/// The key, made the first time. None when the Keychain won't give it: a new
/// one then would lose everything the old one locked.
#[cfg(target_os = "macos")]
pub(super) fn key() -> Option<[u8; KEY_LEN]> {
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::sync::OnceLock;
    const NOT_FOUND: i32 = -25300;
    static KEY: OnceLock<Option<[u8; KEY_LEN]>> = OnceLock::new();
    *KEY.get_or_init(|| match get_generic_password("Tonearm", "saved data") {
        Ok(key) => key.try_into().ok(),
        Err(e) if e.code() == NOT_FOUND => {
            let mut key = [0; KEY_LEN];
            SystemRandom::new().fill(&mut key).ok()?;
            set_generic_password("Tonearm", "saved data", &key).ok()?;
            Some(key)
        }
        Err(e) => {
            eprintln!("the Keychain kept its key: {e}");
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_key_opens_what_it_locked() {
        let key = [7; KEY_LEN];
        let sealed = seal(&key, b"a sign in").unwrap();
        assert_eq!(open(&key, &sealed).unwrap(), b"a sign in");
        assert_ne!(sealed, seal(&key, b"a sign in").unwrap());
        assert_eq!(open(&[8; KEY_LEN], &sealed), None);
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(open(&key, &changed), None);
        assert_eq!(open(&key, b"short"), None);
        assert_eq!(open(&key, &seal(&key, b"").unwrap()).unwrap(), b"");
    }
}

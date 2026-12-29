//! What the game's programs know and we don't ship: the key that signs messages, and the dictionary
//! that unpacks them. Both are read from the installed game.

use std::path::Path;

use anyhow::{Context, Result};
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// How messages over TCP are signed.
pub const SIGNATURE: usize = 32;
const KEY: usize = 32;
const DICTIONARY: usize = 352;
const DICTIONARY_START: &[u8] = b"GBX\x06\x00BUUR";
/// The programs keep the key on a multiple of this.
const ALIGNMENT: usize = 16;
/// A random key has hardly any zeros, unlike most of a program.
const MOST_ZEROS: usize = 3;

/// A short message with its signature, which only the right key reproduces.
const SAMPLE_HEAD: &[u8] = &[0x80, 3];
const SAMPLE_BODY: &[u8] = &[9, 0, 0, 0, 7];
const SAMPLE_SIGNATURE: [u8; SIGNATURE] = [
    0x22, 0xe7, 0x0c, 0xdd, 0x17, 0x83, 0xa1, 0xfa, 0x7b, 0x2d, 0xfa, 0x95, 0x48, 0xf5, 0xf5, 0xfa, 0x26,
    0x6c, 0xba, 0x89, 0x5d, 0xf1, 0xa8, 0x90, 0x0c, 0xc6, 0x51, 0x9f, 0x74, 0x15, 0x8b, 0x80,
];

#[derive(Clone)]
pub struct Secret {
    key: Hmac<Sha256>,
    pub dictionary: Vec<u8>,
}

impl Secret {
    /// Read it from the game's folder, given its folder of packs.
    pub fn of_game(packs: &Path) -> Result<Self> {
        let program = packs.parent().context("the packs have no folder around them")?.join("Trackmania.exe");
        let bytes = std::fs::read(&program).with_context(|| format!("reading {}", program.display()))?;
        Self::find(&bytes).context("this version of the game signs its messages in another way")
    }

    fn find(program: &[u8]) -> Option<Self> {
        let place = program.windows(DICTIONARY_START.len()).position(|at| at == DICTIONARY_START)?;
        let dictionary = program.get(place..place + DICTIONARY)?.to_vec();
        let is_likely = |key: &[u8]| key.iter().filter(|&&byte| byte == 0).count() <= MOST_ZEROS;
        let keys = program.windows(KEY).step_by(ALIGNMENT).filter(|key| is_likely(key));
        keys.map(|key| Self::new(key, Vec::new()))
            .find(|secret| secret.sign(SAMPLE_HEAD, SAMPLE_BODY) == SAMPLE_SIGNATURE)
            .map(|secret| Self { dictionary, ..secret })
    }

    fn new(key: &[u8], dictionary: Vec<u8>) -> Self {
        let key = Hmac::new_from_slice(key).expect("a key may have any length");
        Self { key, dictionary }
    }

    /// Sign a message, which has zeros where the signature goes.
    pub fn sign(&self, head: &[u8], body: &[u8]) -> [u8; SIGNATURE] {
        let mut signing = self.key.clone();
        signing.update(head);
        signing.update(&[0; SIGNATURE]);
        signing.update(body);
        signing.finalize().into_bytes().into()
    }

    /// Any key will do between our own programs.
    #[cfg(test)]
    pub fn for_tests() -> Self {
        Self::new(&[7; KEY], vec![0; DICTIONARY])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_without_the_key_is_refused() {
        let mut program = vec![0x5a; 4096];
        assert!(Secret::find(&program).is_none());
        program[64..64 + DICTIONARY_START.len()].copy_from_slice(DICTIONARY_START);
        assert!(Secret::find(&program).is_none());
    }

    #[test]
    #[ignore = "needs the installed game"]
    fn the_installed_game_has_the_key() {
        let game = gearbox_packs::install::Game::locate(None).unwrap();
        let secret = Secret::of_game(&game.packs).unwrap();
        assert_eq!(secret.sign(SAMPLE_HEAD, SAMPLE_BODY), SAMPLE_SIGNATURE);
    }
}

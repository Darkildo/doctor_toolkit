//! The bytes of the `apti` block: reading by offset, and adding to the end.

use crate::{Error, Result};

/// The loader of the game stops at a pointer from here on
/// (`(unsigned)(…) < 0xfffff`, `0x005A4850`).
pub const MAX_POINTER: usize = 0xF_FFFF;

/// The block with the movie. Pointers are offsets in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Data(pub(super) Vec<u8>);

impl Data {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn outside(at: usize) -> Error {
        Error::malformed("apx movie", at, "a pointer leads out of the movie")
    }

    pub fn byte(&self, at: usize) -> Result<u8> {
        self.0.get(at).copied().ok_or_else(|| Self::outside(at))
    }

    pub fn word(&self, at: usize) -> Result<u32> {
        at.checked_add(4)
            .and_then(|end| self.0.get(at..end))
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or_else(|| Self::outside(at))
    }

    /// A word that is a count or an offset.
    pub fn at(&self, at: usize) -> Result<usize> {
        Ok(self.word(at)? as usize)
    }

    pub fn words(&self, at: usize, count: usize) -> Result<Vec<u32>> {
        if count > self.0.len() / 4 {
            return Err(Error::malformed("apx movie", at, "a count is too large"));
        }
        (0..count).map(|k| self.word(at + 4 * k)).collect()
    }

    pub fn floats<const N: usize>(&self, at: usize) -> Result<[f32; N]> {
        let mut out = [0.0; N];
        for (k, value) in out.iter_mut().enumerate() {
            *value = f32::from_bits(self.word(at + 4 * k)?);
        }
        Ok(out)
    }

    /// The text at `at`; the texts of the game are in its own 8-bit set and
    /// almost always ASCII.
    pub fn text(&self, at: usize) -> Result<String> {
        let rest = self.0.get(at..).unwrap_or_default();
        let len = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| Error::malformed("apx movie", at, "a text does not end"))?;
        Ok(String::from_utf8_lossy(&rest[..len]).into_owned())
    }

    /// The text the pointer at `at` leads to; empty for no pointer.
    pub fn text_of(&self, at: usize) -> Result<String> {
        match self.at(at)? {
            0 => Ok(String::new()),
            to => self.text(to),
        }
    }

    // ---- writing ----

    pub(super) fn put(&mut self, at: usize, value: u32) {
        self.0[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Adds `bytes` at the end on a word boundary; returns where they are.
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<u32> {
        self.0.resize(self.0.len().next_multiple_of(4), 0);
        let at = self.0.len();
        self.0.extend_from_slice(bytes);
        if self.0.len() >= MAX_POINTER {
            return Err(Error::InvalidArgument(
                "the movie would be larger than 1 MB, which the game does not load".into(),
            ));
        }
        Ok(at as u32)
    }

    pub(super) fn push_words(&mut self, words: &[u32]) -> Result<u32> {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        self.push(&bytes)
    }

    pub(super) fn push_text(&mut self, text: &str) -> Result<u32> {
        let mut bytes = text.as_bytes().to_vec();
        if bytes.contains(&0) {
            return Err(Error::InvalidArgument("a text has a NUL inside".into()));
        }
        bytes.push(0);
        self.push(&bytes)
    }
}

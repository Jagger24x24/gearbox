//! Writes the values of game files, the opposite of [`crate::reader::Reader`].

use crate::reader::{FACADE, SKIP};

#[derive(Default)]
pub struct Writer {
    bytes: Vec<u8>,
    ids: Vec<String>,
}

impl Writer {
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    pub fn u32(&mut self, value: u32) {
        self.bytes(&value.to_le_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.bytes(&value.to_le_bytes());
    }

    pub fn zeros(&mut self, words: usize) {
        self.bytes(&vec![0; 4 * words]);
    }

    /// Bytes with their length before them.
    pub fn data(&mut self, data: &[u8]) {
        self.u32(data.len() as u32);
        self.bytes(data);
    }

    pub fn string(&mut self, text: &str) {
        self.data(text.as_bytes());
    }

    /// A name, which later mentions only refer back to.
    pub fn id(&mut self, name: &str) {
        self.begin_ids();
        if let Some(known) = self.ids.iter().position(|id| id == name) {
            return self.u32(0x4000_0001 + known as u32);
        }
        self.ids.push(name.to_owned());
        self.u32(0x4000_0000);
        self.string(name);
    }

    /// A name that the game knows by a number.
    pub fn numbered_id(&mut self, number: u32) {
        self.begin_ids();
        self.u32(number);
    }

    fn begin_ids(&mut self) {
        const ID_VERSION: u32 = 3;
        if self.ids.is_empty() {
            self.u32(ID_VERSION);
        }
    }

    /// A part that a reader who doesn't know it can skip.
    pub fn skippable(&mut self, id: u32, write: impl FnOnce(&mut Self)) {
        self.u32(id);
        self.u32(SKIP);
        let length_at = self.bytes.len();
        self.u32(0);
        write(self);
        let length = (self.bytes.len() - length_at - 4) as u32;
        self.bytes[length_at..length_at + 4].copy_from_slice(&length.to_le_bytes());
    }

    /// Ends the parts of a node.
    pub fn end_node(&mut self) {
        self.u32(FACADE);
    }
}

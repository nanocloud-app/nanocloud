//! Which chunks of an upload have arrived: one bit per chunk.
//!
//! The bitmap is stored as a BLOB in the `uploads` row (1 million chunks
//! take 125 KB) and sent to clients as a short list of ranges, which for a
//! typical upload (chunks arriving roughly in order) is a single pair:
//! `[[0, 41]]` means chunks 0 to 41 are in.

/// Received chunks of one upload. Bit `i` lives in byte `i / 8`, at
/// position `i % 8` (least significant bit first).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    bytes: Vec<u8>,
    len: u32,
}

impl Bitmap {
    /// An empty bitmap for `len` chunks.
    pub fn new(len: u32) -> Self {
        Self {
            bytes: vec![0; byte_len(len)],
            len,
        }
    }

    /// Restores a stored bitmap. `None` if the stored bytes do not fit
    /// `len` chunks (a damaged row).
    pub fn from_bytes(bytes: Vec<u8>, len: u32) -> Option<Self> {
        (bytes.len() == byte_len(len)).then_some(Self { bytes, len })
    }

    /// The stored form.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Number of chunks the bitmap covers.
    pub fn len(&self) -> u32 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether chunk `index` has arrived. Indexes past the end never have.
    pub fn get(&self, index: u32) -> bool {
        index < self.len && self.bytes[(index / 8) as usize] & (1 << (index % 8)) != 0
    }

    /// Marks chunk `index` as arrived. Returns `false` if it already was
    /// (or lies past the end).
    pub fn set(&mut self, index: u32) -> bool {
        if index >= self.len || self.get(index) {
            return false;
        }
        self.bytes[(index / 8) as usize] |= 1 << (index % 8);
        true
    }

    /// How many chunks have arrived.
    pub fn count(&self) -> u32 {
        // Bits past `len` are never set, so counting whole bytes is exact.
        self.bytes.iter().map(|byte| byte.count_ones()).sum()
    }

    /// Whether every chunk has arrived.
    pub fn is_complete(&self) -> bool {
        self.count() == self.len
    }

    /// The arrived chunks as inclusive `[first, last]` ranges, in order.
    pub fn ranges(&self) -> Vec<[u32; 2]> {
        let mut ranges: Vec<[u32; 2]> = Vec::new();
        for index in (0..self.len).filter(|&index| self.get(index)) {
            match ranges.last_mut() {
                Some(range) if range[1] + 1 == index => range[1] = index,
                _ => ranges.push([index, index]),
            }
        }
        ranges
    }
}

fn byte_len(len: u32) -> usize {
    len.div_ceil(8) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_can_be_marked_and_counted() {
        let mut bitmap = Bitmap::new(10);
        assert_eq!(bitmap.as_bytes().len(), 2);
        assert!(!bitmap.get(3));
        assert!(bitmap.set(3));
        assert!(!bitmap.set(3), "setting twice reports no change");
        assert!(bitmap.get(3));
        assert!(!bitmap.set(10), "past the end");
        assert!(!bitmap.get(10));
        assert_eq!(bitmap.count(), 1);
        assert!(!bitmap.is_complete());
        for index in 0..10 {
            bitmap.set(index);
        }
        assert!(bitmap.is_complete());
    }

    #[test]
    fn received_chunks_are_reported_as_merged_ranges() {
        let mut bitmap = Bitmap::new(20);
        assert!(bitmap.ranges().is_empty());
        for index in [0, 1, 2, 5, 7, 8, 19] {
            bitmap.set(index);
        }
        assert_eq!(bitmap.ranges(), [[0, 2], [5, 5], [7, 8], [19, 19]]);
    }

    #[test]
    fn chunk_bitmap_survives_being_stored() {
        let mut bitmap = Bitmap::new(17);
        bitmap.set(16);
        let restored = Bitmap::from_bytes(bitmap.as_bytes().to_vec(), 17).unwrap();
        assert_eq!(restored, bitmap);
        assert!(Bitmap::from_bytes(vec![0; 2], 17).is_none());
    }

    #[test]
    fn bitmap_of_an_empty_file_is_complete() {
        let bitmap = Bitmap::new(0);
        assert!(bitmap.is_empty());
        assert!(bitmap.is_complete());
        assert!(bitmap.as_bytes().is_empty());
    }
}

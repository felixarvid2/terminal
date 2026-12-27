//! Numbers, texts and lists as bytes, for a terminal that is to go on in
//! another process (kept.rs, log.rs). Small and quick to write: it is done
//! while the terminal waits.

#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn byte(&mut self, b: u8) {
        self.0.push(b);
    }

    pub fn flag(&mut self, b: bool) {
        self.byte(b.into());
    }

    /// Seven bits in each byte, the lowest first. Small ones take one byte.
    pub fn number(&mut self, n: impl TryInto<u64>) {
        // Nothing here is less than 0.
        let mut n: u64 = n.try_into().unwrap_or(0);
        while n >= 0x80 {
            self.0.push(n as u8 | 0x80);
            n >>= 7;
        }
        self.0.push(n as u8);
    }

    /// A number that may be less than 0.
    pub fn signed(&mut self, n: i64) {
        self.number((n << 1 ^ n >> 63) as u64);
    }

    pub fn float(&mut self, n: f32) {
        self.0.extend(n.to_bits().to_le_bytes());
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        self.number(bytes.len());
        self.0.extend_from_slice(bytes);
    }

    pub fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    pub fn maybe<T>(&mut self, it: Option<T>, write: impl FnOnce(&mut Self, T)) {
        self.flag(it.is_some());
        if let Some(it) = it {
            write(self, it);
        }
    }

    pub fn list<T>(&mut self, items: impl ExactSizeIterator<Item = T>, mut write: impl FnMut(&mut Self, T)) {
        self.number(items.len());
        items.for_each(|i| write(self, i));
    }
}

/// None, from any of these: that is not what was written.
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn byte(&mut self) -> Option<u8> {
        let (b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*b)
    }

    pub fn flag(&mut self) -> Option<bool> {
        self.byte().map(|b| b != 0)
    }

    pub fn number<N: TryFrom<u64>>(&mut self) -> Option<N> {
        let mut n = 0_u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            n |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return n.try_into().ok();
            }
        }
        None
    }

    pub fn signed(&mut self) -> Option<i64> {
        let n: u64 = self.number()?;
        Some((n >> 1) as i64 ^ -((n & 1) as i64))
    }

    pub fn float(&mut self) -> Option<f32> {
        let (bytes, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(f32::from_bits(u32::from_le_bytes(*bytes)))
    }

    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let n: usize = self.number()?;
        let (bytes, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(bytes)
    }

    pub fn text(&mut self) -> Option<&'a str> {
        std::str::from_utf8(self.bytes()?).ok()
    }

    /// The outer None: broken.
    pub fn maybe<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<Option<T>> {
        if self.flag()? { read(self).map(Some) } else { Some(None) }
    }

    pub fn list<T>(&mut self, mut read: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let n: usize = self.number()?;
        // Not room for them all at once: the number may be wrong.
        (0..n).map(|_| read(self)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let mut w = Writer::default();
        let numbers = [0, 1, 127, 128, 300, u64::from(u32::MAX), u64::MAX];
        w.list(numbers.iter(), |w, n| w.number(*n));
        let signed = [0, -1, 1, -64, 64, i64::MIN, i64::MAX];
        w.list(signed.iter(), |w, n| w.signed(*n));
        w.float(-0.25);
        w.text("å日");
        w.maybe(Some(3_u8), Writer::byte);
        w.maybe(None, Writer::byte);
        let mut r = Reader(&w.0);
        assert_eq!(r.list(Reader::number::<u64>).unwrap(), numbers);
        assert_eq!(r.list(Reader::signed).unwrap(), signed);
        assert_eq!((r.float(), r.text()), (Some(-0.25), Some("å日")));
        assert_eq!((r.maybe(Reader::byte), r.maybe(Reader::byte)), (Some(Some(3)), Some(None)));
        assert_eq!(r.byte(), None);
        // Too large for what is asked for, or cut off.
        assert_eq!(Reader(&[0x80, 0x04]).number::<u8>(), None);
        assert_eq!(Reader(&[0x80]).number::<u64>(), None);
        assert_eq!(Reader(&[5, 1]).bytes(), None);
        assert_eq!(Reader(&[0xff; 12]).number::<u64>(), None);
    }
}

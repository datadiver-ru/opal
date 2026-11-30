//! Простое двоичное кодирование записей (до шифрования). Без serde: меньше кода —
//! меньше неожиданностей; формат версионируется первым байтом каждой записи.

use zeroize::Zeroizing;

use crate::error::{Result, StoreError};

pub(crate) struct Writer(Zeroizing<Vec<u8>>);

impl Writer {
    pub fn new(version: u8) -> Self {
        let mut v = Zeroizing::new(Vec::with_capacity(256));
        v.push(version);
        Self(v)
    }
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn raw(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
    /// Байты с длиной (u32).
    pub fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(&(v.len() as u32).to_be_bytes());
        self.0.extend_from_slice(v);
        self
    }
    pub fn str(&mut self, v: &str) -> &mut Self {
        self.bytes(v.as_bytes())
    }
    pub fn finish(self) -> Zeroizing<Vec<u8>> {
        self.0
    }
}

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// Проверяет версию записи.
    pub fn new(data: &'a [u8], version: u8) -> Result<Self> {
        match data.first() {
            Some(&v) if v == version => Ok(Self { data, pos: 1 }),
            _ => Err(StoreError::Corrupt),
        }
    }
    /// Принимает любую из версий записи; возвращает, какую именно.
    pub fn any(data: &'a [u8], versions: &[u8]) -> Result<(Self, u8)> {
        match data.first() {
            Some(&v) if versions.contains(&v) => Ok((Self { data, pos: 1 }, v)),
            _ => Err(StoreError::Corrupt),
        }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(StoreError::Corrupt)?;
        let s = self.data.get(self.pos..end).ok_or(StoreError::Corrupt)?;
        self.pos = end;
        Ok(s)
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().expect("4 байта")))
    }
    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().expect("8 байт")))
    }
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("N байт"))
    }
    pub fn bytes(&mut self) -> Result<&'a [u8]> {
        let len = u32::from_be_bytes(self.take(4)?.try_into().expect("4 байта")) as usize;
        self.take(len)
    }
    pub fn string(&mut self) -> Result<String> {
        String::from_utf8(self.bytes()?.to_vec()).map_err(|_| StoreError::Corrupt)
    }
    pub fn end(self) -> Result<()> {
        if self.pos == self.data.len() {
            Ok(())
        } else {
            Err(StoreError::Corrupt)
        }
    }
}

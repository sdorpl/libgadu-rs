//! Na podstawie dodatku Hejka GG (`src/proto.rs`).
//!
//! Najprostsze kodowanie protobuf, którego używa GG 11 (pakiety logowania, wiadomości,
//! potwierdzeń). Tylko typy potrzebne wtyczce: liczby `varint`, `fixed32`, `fixed64` i ciągi
//! bajtów. Dekoder jest odporny na obce dane: każde pole sprawdza długość, nieznane pola są
//! pomijane, błąd formatu kończy się `None`.

/// Rodzaj pola (wire type).
const VARINT: u8 = 0;
const FIXED64: u8 = 1;
const BYTES: u8 = 2;
const FIXED32: u8 = 5;

/// Koder wiadomości protobuf; pola dopisuje się w kolejności numerów.
#[derive(Default)]
pub struct Writer(pub Vec<u8>);

pub fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

impl Writer {
    fn key(&mut self, field: u32, kind: u8) {
        put_varint(&mut self.0, (u64::from(field) << 3) | u64::from(kind));
    }

    pub fn varint(&mut self, field: u32, v: u64) -> &mut Self {
        self.key(field, VARINT);
        put_varint(&mut self.0, v);
        self
    }

    pub fn fixed32(&mut self, field: u32, v: u32) -> &mut Self {
        self.key(field, FIXED32);
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn fixed64(&mut self, field: u32, v: u64) -> &mut Self {
        self.key(field, FIXED64);
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn bytes(&mut self, field: u32, v: &[u8]) -> &mut Self {
        self.key(field, BYTES);
        put_varint(&mut self.0, v.len() as u64);
        self.0.extend_from_slice(v);
        self
    }

    pub fn string(&mut self, field: u32, v: &str) -> &mut Self {
        self.bytes(field, v.as_bytes())
    }
}

/// Wartość pola po odczycie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

/// Odczyt liczby `varint` z początku `buf`: (wartość, liczba bajtów).
pub fn get_varint(buf: &[u8]) -> Option<(u64, usize)> {
    let mut v: u64 = 0;
    for (i, b) in buf.iter().enumerate().take(10) {
        v |= u64::from(b & 0x7f).checked_shl(7 * i as u32)?;
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

/// Wszystkie pola wiadomości w kolejności z danych: (numer, wartość). `None` – zły format.
pub fn fields(mut buf: &[u8]) -> Option<Vec<(u32, Value<'_>)>> {
    let mut out = Vec::new();
    while !buf.is_empty() {
        let (key, n) = get_varint(buf)?;
        buf = &buf[n..];
        let field = u32::try_from(key >> 3).ok()?;
        let value = match (key & 7) as u8 {
            VARINT => {
                let (v, n) = get_varint(buf)?;
                buf = &buf[n..];
                Value::Int(v)
            }
            FIXED64 => {
                let raw: [u8; 8] = buf.get(..8)?.try_into().ok()?;
                buf = &buf[8..];
                Value::Int(u64::from_le_bytes(raw))
            }
            FIXED32 => {
                let raw: [u8; 4] = buf.get(..4)?.try_into().ok()?;
                buf = &buf[4..];
                Value::Int(u64::from(u32::from_le_bytes(raw)))
            }
            BYTES => {
                let (len, n) = get_varint(buf)?;
                let len = usize::try_from(len).ok()?;
                let end = n.checked_add(len)?;
                let data = buf.get(n..end)?;
                buf = &buf[end..];
                Value::Bytes(data)
            }
            _ => return None,
        };
        out.push((field, value));
    }
    Some(out)
}

/// Odczytana wiadomość z dostępem do pól po numerze (ostatnie wystąpienie wygrywa).
pub struct Message<'a>(Vec<(u32, Value<'a>)>);

impl<'a> Message<'a> {
    pub fn parse(buf: &'a [u8]) -> Option<Self> {
        fields(buf).map(Self)
    }

    pub fn int(&self, field: u32) -> Option<u64> {
        self.0.iter().rev().find_map(|(f, v)| match v {
            Value::Int(i) if *f == field => Some(*i),
            _ => None,
        })
    }

    pub fn bytes(&self, field: u32) -> Option<&'a [u8]> {
        self.0.iter().rev().find_map(|(f, v)| match v {
            Value::Bytes(b) if *f == field => Some(*b),
            _ => None,
        })
    }

    /// Tekst UTF-8; błędne sekwencje zastępowane znakiem zastępczym.
    pub fn string(&self, field: u32) -> Option<String> {
        self.bytes(field)
            .map(|b| String::from_utf8_lossy(b).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_round_trip() {
        for v in [0u64, 1, 127, 128, 300, 0xffff_ffff, u64::MAX] {
            let mut b = Vec::new();
            put_varint(&mut b, v);
            assert_eq!(get_varint(&b), Some((v, b.len())));
        }
        assert_eq!(get_varint(&[0x80, 0x80]), None);
        assert_eq!(get_varint(&[0xff; 11]), None);
    }

    #[test]
    fn writer_and_reader_agree() {
        let mut w = Writer::default();
        w.varint(1, 4)
            .fixed64(10, u64::MAX - 1)
            .fixed32(5, 0x03ee_ff77)
            .string(7, "Hejka")
            .bytes(2, &[1, 2, 3]);
        let m = Message::parse(&w.0).unwrap();
        assert_eq!(m.int(1), Some(4));
        assert_eq!(m.int(5), Some(0x03ee_ff77));
        assert_eq!(m.string(7).as_deref(), Some("Hejka"));
        assert_eq!(m.bytes(2), Some(&[1u8, 2, 3][..]));
        assert_eq!(m.int(10), Some(u64::MAX - 1));
        assert_eq!(m.int(9), None);
    }

    #[test]
    fn broken_data_is_rejected() {
        // Długość ciągu większa niż dane.
        assert!(fields(&[0x12, 0x05, 1, 2]).is_none());
        // Ucięte fixed32 i fixed64.
        assert!(fields(&[0x2d, 1, 2]).is_none());
        assert!(fields(&[0x09, 1, 2, 3]).is_none());
        // Nieobsługiwany rodzaj pola (grupa).
        assert!(fields(&[0x0b]).is_none());
        assert_eq!(fields(&[]).unwrap().len(), 0);
    }
}

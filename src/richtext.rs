//! Stary format danych wiadomości (pole 7 `richText`) i obrazki przesyłane w sesji – jak
//! w kliencie GG na Androida:
//!
//! - blok **2** – atrybuty tekstu: długość (`u16`), wpisy: pozycja (`u16`), flagi (`u8`);
//!   flaga 0x80 – obrazek (dalej 2 bajty, rozmiar `u32`, CRC32 `u32`), flaga 0x08 – kolor
//!   (3 bajty RGB);
//! - blok **4** – prośba o obrazek: rozmiar, CRC32;
//! - blok **5** / **6** – pierwsza / dalsza porcja obrazka: rozmiar, CRC32, (w 5 nazwa pliku
//!   w CP1250 zakończona zerem), dane do końca.
//!
//! Obrazek wysyła się starym pakietem wiadomości `SEND_MSG` (0x0b) porcjami po 1900 bajtów
//! (pierwsza krótsza o nazwę pliku). Dane z sieci są obce: obrazek większy niż
//! [`MAX_IMAGE`] jest pomijany, porcje bez wcześniejszego wpisu – też.

use std::collections::HashMap;

use crate::cp1250;
use crate::packet::{client, encode, le16, le32};

/// Największy przyjmowany obrazek.
pub const MAX_IMAGE: u32 = 4 * 1024 * 1024;
/// Porcja danych obrazka (klient GG).
pub const CHUNK: usize = 1900;
/// Klasa wiadomości w starym pakiecie z obrazkiem (klient GG: 0x28).
pub const IMAGE_CLASS: u32 = 0x28;
/// Najwięcej obrazków oczekiwanych naraz.
const MAX_PENDING: usize = 64;

/// Bloki danych.
pub const BLOCK_ATTRIBUTES: u8 = 2;
pub const BLOCK_IMAGE_REQUEST: u8 = 4;
pub const BLOCK_IMAGE_REPLY: u8 = 5;
pub const BLOCK_IMAGE_REPLY_MORE: u8 = 6;

/// Obrazek GG: rozmiar i CRC32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageKey {
    pub size: u32,
    pub crc: u32,
}

impl ImageKey {
    pub fn of(data: &[u8]) -> Self {
        let mut c = flate2::Crc::new();
        c.update(data);
        Self {
            size: data.len() as u32,
            crc: c.sum(),
        }
    }
}

/// Obrazek w treści wiadomości (pozycja w tekście).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageRef {
    pub position: u16,
    pub key: ImageKey,
}

/// Atrybut tekstu (pozycja, flagi, kolor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub position: u16,
    pub flags: u8,
    pub color: Option<[u8; 3]>,
}

/// Wynik odczytu pola 7.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RichText {
    pub formats: Vec<Format>,
    pub images: Vec<ImageRef>,
    /// Prośba rozmówcy o obrazek (blok 4).
    pub image_request: Option<ImageKey>,
    /// Porcja obrazka (blok 5/6): klucz, nazwa pliku (tylko w pierwszej), dane.
    pub image_part: Option<(ImageKey, Option<String>, Vec<u8>)>,
}

/// Odczyt pola 7. Uszkodzony blok kończy odczyt (to, co już odczytane, zostaje).
pub fn parse(b: &[u8]) -> RichText {
    let mut out = RichText::default();
    let mut at = 0;
    while at < b.len() {
        let kind = b[at];
        match kind {
            BLOCK_ATTRIBUTES => {
                let Some(len) = le16(b, at + 1) else { break };
                let len = usize::from(len);
                if len == 0 {
                    break;
                }
                let end = (at + 3 + len).min(b.len());
                let mut i = at + 3;
                while i + 3 <= end {
                    let (Some(position), flags) = (le16(b, i), b[i + 2]) else {
                        break;
                    };
                    if flags & 0x80 != 0 {
                        let (Some(size), Some(crc)) = (le32(b, i + 5), le32(b, i + 9)) else {
                            break;
                        };
                        out.images.push(ImageRef {
                            position,
                            key: ImageKey { size, crc },
                        });
                        i += 13;
                    } else if flags & 0x08 != 0 {
                        let color = b.get(i + 3..i + 6).map(|c| [c[0], c[1], c[2]]);
                        out.formats.push(Format {
                            position,
                            flags,
                            color,
                        });
                        i += 6;
                    } else {
                        out.formats.push(Format {
                            position,
                            flags,
                            color: None,
                        });
                        i += 3;
                    }
                }
                at = at + 3 + len;
            }
            BLOCK_IMAGE_REQUEST => {
                if let (Some(size), Some(crc)) = (le32(b, at + 1), le32(b, at + 5)) {
                    out.image_request = Some(ImageKey { size, crc });
                }
                break;
            }
            BLOCK_IMAGE_REPLY | BLOCK_IMAGE_REPLY_MORE => {
                let (Some(size), Some(crc)) = (le32(b, at + 1), le32(b, at + 5)) else {
                    break;
                };
                let mut data_at = at + 9;
                let mut name = None;
                if kind == BLOCK_IMAGE_REPLY {
                    let Some(nul) = b[data_at.min(b.len())..].iter().position(|&c| c == 0) else {
                        break;
                    };
                    name = Some(cp1250::from_cp1250(&b[data_at..data_at + nul]));
                    data_at += nul + 1;
                }
                out.image_part = Some((
                    ImageKey { size, crc },
                    name,
                    b[data_at.min(b.len())..].to_vec(),
                ));
                break;
            }
            _ => break,
        }
    }
    out
}

/// Stary pakiet wiadomości z danymi obrazka: adresat, numer 0, klasa 0x28, bajt 0, dane.
fn old_message(to: u32, data: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(13 + data.len());
    body.extend_from_slice(&to.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&IMAGE_CLASS.to_le_bytes());
    body.push(0);
    body.extend_from_slice(data);
    encode(client::SEND_MSG, &body)
}

/// Prośba o obrazek do nadawcy (blok 4; format z libgadu – klient GG na Androida o obrazki
/// nie prosi, tylko na prośby odpowiada).
pub fn image_request(to: u32, key: ImageKey) -> Vec<u8> {
    let mut d = vec![BLOCK_IMAGE_REQUEST];
    d.extend_from_slice(&key.size.to_le_bytes());
    d.extend_from_slice(&key.crc.to_le_bytes());
    old_message(to, &d)
}

/// Obrazek porcjami do `to` (pierwsza z nazwą pliku, porcje 1900 bajtów, pierwsza krótsza
/// o długość nazwy bez jednego znaku – jak klient GG).
pub fn image_reply(to: u32, file_name: &str, data: &[u8]) -> Vec<Vec<u8>> {
    let key = ImageKey::of(data);
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let first = offset == 0;
        let room = if first {
            CHUNK
                .saturating_sub(file_name.len().saturating_sub(1))
                .max(1)
        } else {
            CHUNK
        };
        let n = room.min(data.len() - offset);
        let mut d = vec![if first {
            BLOCK_IMAGE_REPLY
        } else {
            BLOCK_IMAGE_REPLY_MORE
        }];
        d.extend_from_slice(&key.size.to_le_bytes());
        d.extend_from_slice(&key.crc.to_le_bytes());
        if first {
            d.extend_from_slice(file_name.as_bytes());
            d.push(0);
        }
        d.extend_from_slice(&data[offset..offset + n]);
        out.push(old_message(to, &d));
        offset += n;
        if offset >= data.len() {
            return out;
        }
    }
}

/// Obrazek w trakcie odbioru.
#[derive(Debug)]
struct Incoming {
    name: String,
    data: Vec<u8>,
}

/// Odebrany obrazek.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub key: ImageKey,
    pub name: String,
    pub data: Vec<u8>,
}

/// Obrazki jednej sesji: oczekiwane (z bloku 2 odebranych wiadomości) i własne do wysłania
/// na prośbę.
#[derive(Debug, Default)]
pub struct Images {
    expected: HashMap<ImageKey, Option<Incoming>>,
    own: HashMap<ImageKey, (String, Vec<u8>)>,
}

impl Images {
    /// Obrazek z treści wiadomości – czekamy na jego dane.
    pub fn expect(&mut self, key: ImageKey) {
        if key.size <= MAX_IMAGE && self.expected.len() < MAX_PENDING {
            self.expected.entry(key).or_insert(None);
        }
    }

    /// Porcja obrazka; pełny obrazek – zwrócony (i zapomniany).
    pub fn part(&mut self, key: ImageKey, name: Option<String>, chunk: &[u8]) -> Option<Image> {
        let slot = self.expected.get_mut(&key)?;
        if let Some(name) = name {
            *slot = Some(Incoming {
                name,
                data: Vec::with_capacity(key.size as usize),
            });
        }
        let inc = slot.as_mut()?;
        let room = (key.size as usize).saturating_sub(inc.data.len());
        inc.data.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if inc.data.len() < key.size as usize {
            return None;
        }
        let inc = self.expected.remove(&key)??;
        // Suma się nie zgadza – obrazek odrzucony.
        (ImageKey::of(&inc.data) == key).then_some(Image {
            key,
            name: inc.name,
            data: inc.data,
        })
    }

    /// Własny obrazek do wysłania na prośbę rozmówcy.
    pub fn register(&mut self, name: &str, data: Vec<u8>) -> ImageKey {
        let key = ImageKey::of(&data);
        self.own.insert(key, (name.to_owned(), data));
        key
    }

    /// Prośba rozmówcy: pakiety z obrazkiem (klient GG usuwa obrazek po wysłaniu).
    pub fn request(&mut self, from: u32, key: ImageKey) -> Option<Vec<Vec<u8>>> {
        let (name, data) = self.own.remove(&key)?;
        Some(image_reply(from, &name, &data))
    }

    pub fn clear(&mut self) {
        self.expected.clear();
        self.own.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::Decoder;

    #[test]
    fn attributes() {
        let mut b = vec![2, 0, 0];
        b.extend_from_slice(&[0, 0, 0x01]); // pogrubienie od 0
        b.extend_from_slice(&[3, 0, 0x08, 1, 2, 3]); // kolor
        b.extend_from_slice(&[5, 0, 0x80, 9, 1]);
        b.extend_from_slice(&10u32.to_le_bytes());
        b.extend_from_slice(&0xabcdu32.to_le_bytes());
        let len = (b.len() - 3) as u16;
        b[1..3].copy_from_slice(&len.to_le_bytes());
        let r = parse(&b);
        assert_eq!(r.formats.len(), 2);
        assert_eq!(r.formats[1].color, Some([1, 2, 3]));
        assert_eq!(
            r.images,
            vec![ImageRef {
                position: 5,
                key: ImageKey {
                    size: 10,
                    crc: 0xabcd
                }
            }]
        );
    }

    #[test]
    fn image_round_trip() {
        let data: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        let packets = image_reply(7, "a.png", &data);
        assert_eq!(packets.len(), 3);
        let mut imgs = Images::default();
        let key = ImageKey::of(&data);
        imgs.expect(key);
        let mut got = None;
        for p in packets {
            let mut d = Decoder::default();
            d.push(&p);
            let pkt = d.next_packet().unwrap().unwrap();
            assert_eq!(pkt.kind, client::SEND_MSG);
            assert_eq!(le32(&pkt.body, 8), Some(IMAGE_CLASS));
            let r = parse(&pkt.body[13..]);
            let (k, name, chunk) = r.image_part.unwrap();
            got = imgs.part(k, name, &chunk).or(got);
        }
        let img = got.unwrap();
        assert_eq!((img.name.as_str(), img.data), ("a.png", data));
        // obrazek, o który nie proszono – pominięty
        assert!(imgs.part(key, Some("x".into()), &[1]).is_none());
    }

    #[test]
    fn requests_answered_once() {
        let mut imgs = Images::default();
        let key = imgs.register("p.gif", b"GIF89a....".to_vec());
        let req = image_request(9, key);
        let r = parse(&req[8 + 13..]);
        assert_eq!(r.image_request, Some(key));
        assert!(imgs.request(9, key).is_some());
        assert!(imgs.request(9, key).is_none());
    }
}

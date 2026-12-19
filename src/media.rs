//! Obrazki przed wysłaniem: usunięcie metadanych, które zdradzają miejsce, urządzenie
//! i autora – jak klient GG na Androida przed wysłaniem zdjęcia przez Dysk GG.
//!
//! Klient GG kasuje z EXIF m.in. położenie (`GPS*`), producenta i model aparatu (`Make`,
//! `Model`), program (`Software`), autora (`Artist`, `Copyright`, `CameraOwnerName`), numery
//! seryjne (`BodySerialNumber`, `ImageUniqueID`), opisy (`ImageDescription`, `UserComment`,
//! `MakerNote`), daty (`DateTime*`, `OffsetTime*`, `SubSecTime*`) i miniaturę. Tu ostrożniej:
//! z EXIF zostaje **tylko orientacja** (`Orientation` – bez niej zdjęcie z telefonu leżałoby
//! na boku), reszta znika. Poza EXIF znikają też inne bloki z tymi samymi danymi:
//!
//! - JPEG: segment XMP (APP1 `http://ns.adobe.com/…`), APP13 (Photoshop/IPTC), komentarze
//!   (COM); profil barw (APP2) i JFIF/Adobe (APP0/APP14) zostają;
//! - PNG: `eXIf`, teksty (`tEXt`, `zTXt`, `iTXt` – także XMP) i `tIME`;
//! - WebP: `EXIF` i `XMP `.
//!
//! Dane obrazu (piksele) zostają bajt w bajt. Treść nierozpoznana albo uszkodzona – bez
//! zmian (nie zgadujemy).

use img_parts::jpeg::{Jpeg, markers};
use img_parts::png::Png;
use img_parts::webp::{CHUNK_XMP, WebP};
use img_parts::{Bytes, ImageEXIF};

/// Metadane usunięte z obrazka (JPEG, PNG, WebP); orientacja z EXIF zostaje. Inna albo
/// nieczytelna treść – zwrócona bez zmian.
pub fn strip_metadata(data: Vec<u8>) -> Vec<u8> {
    let kind = Kind::of(&data);
    let Some(kind) = kind else {
        return data;
    };
    let b = Bytes::from(data);
    strip(kind, b.clone()).unwrap_or_else(|| b.to_vec())
}

/// Czy obrazek ma metadane, które [`strip_metadata`] by usunęło (np. do testu albo
/// komunikatu).
pub fn has_metadata(data: &[u8]) -> bool {
    Kind::of(data).is_some() && strip_metadata(data.to_vec()) != data
}

#[derive(Clone, Copy)]
enum Kind {
    Jpeg,
    Png,
    WebP,
}

impl Kind {
    fn of(d: &[u8]) -> Option<Self> {
        if d.starts_with(b"\xff\xd8\xff") {
            Some(Self::Jpeg)
        } else if d.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if d.len() >= 12 && &d[..4] == b"RIFF" && &d[8..12] == b"WEBP" {
            Some(Self::WebP)
        } else {
            None
        }
    }
}

fn strip(kind: Kind, b: Bytes) -> Option<Vec<u8>> {
    match kind {
        Kind::Jpeg => {
            let mut img = Jpeg::from_bytes(b).ok()?;
            let exif = img.exif().map(|e| clean_exif(&e));
            img.segments_mut().retain(|s| {
                let c = s.contents();
                !(s.marker() == markers::APP1 && c.starts_with(b"http://ns.adobe.com/")
                    || s.marker() == markers::APP13
                    || s.marker() == markers::COM)
            });
            img.set_exif(exif.flatten().map(Bytes::from));
            Some(img.encoder().bytes().to_vec())
        }
        Kind::Png => {
            let mut img = Png::from_bytes(b).ok()?;
            let exif = img.exif().map(|e| clean_exif(&e));
            for kind in [*b"tEXt", *b"zTXt", *b"iTXt", *b"tIME"] {
                img.remove_chunks_by_type(kind);
            }
            img.set_exif(exif.flatten().map(Bytes::from));
            Some(img.encoder().bytes().to_vec())
        }
        Kind::WebP => {
            let mut img = WebP::from_bytes(b).ok()?;
            let exif = img.exif().map(|e| clean_exif(&e));
            img.remove_chunks_by_id(CHUNK_XMP);
            // `set_exif` przelicza też flagi VP8X (EXIF/XMP).
            img.set_exif(exif.flatten().map(Bytes::from));
            Some(img.encoder().bytes().to_vec())
        }
    }
}

/// EXIF (TIFF, bez przedrostka `Exif\0\0`) z samą orientacją; brak orientacji albo
/// nieczytelny EXIF – `None` (EXIF znika cały).
fn clean_exif(tiff: &[u8]) -> Option<Vec<u8>> {
    let exif = exif::Reader::new().read_raw(tiff.to_vec()).ok()?;
    let o = exif
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)?
        .value
        .get_uint(0)?;
    let o = u16::try_from(o).ok().filter(|o| (1..=8).contains(o))?;
    Some(orientation_tiff(o))
}

/// Najmniejszy EXIF: nagłówek TIFF (little-endian), IFD0 z jednym wpisem `Orientation`
/// (0x0112, SHORT, 1), bez następnego IFD.
fn orientation_tiff(o: u16) -> Vec<u8> {
    let mut t = Vec::with_capacity(26);
    t.extend_from_slice(b"II*\0");
    t.extend_from_slice(&8u32.to_le_bytes());
    t.extend_from_slice(&1u16.to_le_bytes());
    t.extend_from_slice(&0x0112u16.to_le_bytes());
    t.extend_from_slice(&3u16.to_le_bytes());
    t.extend_from_slice(&1u32.to_le_bytes());
    t.extend_from_slice(&o.to_le_bytes());
    t.extend_from_slice(&[0, 0]);
    t.extend_from_slice(&0u32.to_le_bytes());
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IFD0 z wpisami ASCII/SHORT i podkatalogiem GPS (little-endian).
    fn tiff_with(orientation: Option<u16>) -> Vec<u8> {
        // Wpisy: Make (ASCII), Model (ASCII), [Orientation], GPS IFD (LONG -> offset).
        let make = b"Aparat\0";
        let model = b"Model X\0";
        let n: u16 = if orientation.is_some() { 4 } else { 3 };
        let ifd0_len = 2 + 12 * usize::from(n) + 4;
        let data_at = 8 + ifd0_len;
        let make_at = data_at;
        let model_at = make_at + make.len();
        let gps_at = model_at + model.len();
        let mut t = b"II*\0".to_vec();
        t.extend_from_slice(&8u32.to_le_bytes());
        t.extend_from_slice(&n.to_le_bytes());
        let entry = |t: &mut Vec<u8>, tag: u16, typ: u16, count: u32, val: u32| {
            t.extend_from_slice(&tag.to_le_bytes());
            t.extend_from_slice(&typ.to_le_bytes());
            t.extend_from_slice(&count.to_le_bytes());
            t.extend_from_slice(&val.to_le_bytes());
        };
        entry(&mut t, 0x010f, 2, make.len() as u32, make_at as u32);
        entry(&mut t, 0x0110, 2, model.len() as u32, model_at as u32);
        if let Some(o) = orientation {
            entry(&mut t, 0x0112, 3, 1, u32::from(o));
        }
        entry(&mut t, 0x8825, 4, 1, gps_at as u32);
        t.extend_from_slice(&0u32.to_le_bytes());
        t.extend_from_slice(make);
        t.extend_from_slice(model);
        // GPS IFD: GPSLatitudeRef = "N".
        t.extend_from_slice(&1u16.to_le_bytes());
        entry(&mut t, 0x0001, 2, 2, u32::from_le_bytes(*b"N\0\0\0"));
        t.extend_from_slice(&0u32.to_le_bytes());
        t
    }

    fn segment(marker: u8, contents: &[u8]) -> Vec<u8> {
        let mut s = vec![0xff, marker];
        s.extend_from_slice(&((contents.len() + 2) as u16).to_be_bytes());
        s.extend_from_slice(contents);
        s
    }

    fn jpeg(orientation: Option<u16>) -> Vec<u8> {
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend_from_slice(&tiff_with(orientation));
        let mut j = vec![0xff, 0xd8];
        j.extend(segment(markers::APP0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
        j.extend(segment(markers::APP1, &exif));
        j.extend(segment(
            markers::APP1,
            b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>GPS</x:xmpmeta>",
        ));
        j.extend(segment(markers::APP2, b"ICC_PROFILE\0\x01\x01profil"));
        j.extend(segment(markers::APP13, b"Photoshop 3.0\0iptc"));
        j.extend(segment(markers::COM, b"komentarz"));
        j.extend(segment(markers::DQT, &[0; 65]));
        j.extend(segment(markers::SOS, &[1, 1, 0, 0, 0x3f, 0]));
        j.extend_from_slice(b"\x12\x34pixels\xff\xd9");
        j
    }

    fn contains(h: &[u8], n: &[u8]) -> bool {
        h.windows(n.len()).any(|w| w == n)
    }

    #[test]
    fn jpeg_keeps_only_orientation() {
        let src = jpeg(Some(6));
        assert!(has_metadata(&src));
        let out = strip_metadata(src.clone());
        for gone in [
            &b"Aparat"[..],
            b"Model X",
            b"xmpmeta",
            b"Photoshop",
            b"komentarz",
        ] {
            assert!(!contains(&out, gone), "{}", String::from_utf8_lossy(gone));
        }
        // Profil barw, JFIF i dane obrazu zostają.
        assert!(contains(&out, b"ICC_PROFILE") && contains(&out, b"JFIF"));
        assert!(out.ends_with(b"\x12\x34pixels\xff\xd9"));
        // Orientacja zostaje w EXIF i daje się przeczytać.
        let img = Jpeg::from_bytes(Bytes::from(out.clone())).unwrap();
        let exif = exif::Reader::new()
            .read_raw(img.exif().unwrap().to_vec())
            .unwrap();
        let o = exif
            .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
            .unwrap();
        assert_eq!(o.value.get_uint(0), Some(6));
        assert!(
            exif.get_field(exif::Tag::GPSLatitudeRef, exif::In::PRIMARY)
                .is_none()
        );
        // Drugi raz – bez zmian.
        assert!(!has_metadata(&out));
    }

    #[test]
    fn jpeg_without_orientation_loses_exif() {
        let out = strip_metadata(jpeg(None));
        let img = Jpeg::from_bytes(Bytes::from(out)).unwrap();
        assert!(img.exif().is_none());
    }

    #[test]
    fn png_and_webp() {
        let mut png = Png::from_bytes(Bytes::from_static(
            b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01\x08\x02\0\0\0\x90wS\xde\0\0\0\0IEND\xaeB`\x82",
        ))
        .unwrap();
        png.set_exif(Some(Bytes::from(tiff_with(Some(3)))));
        let pos = png.chunks().len() - 1;
        png.chunks_mut().insert(
            pos,
            img_parts::png::PngChunk::new(*b"tEXt", Bytes::from_static(b"Author\0Jan")),
        );
        let src = png.encoder().bytes().to_vec();
        let out = strip_metadata(src);
        assert!(!contains(&out, b"Aparat") && !contains(&out, b"Author"));
        let png = Png::from_bytes(Bytes::from(out)).unwrap();
        assert_eq!(png.exif().map(|e| e.to_vec()), Some(orientation_tiff(3)));

        // WebP (VP8L 1×1) z EXIF i XMP.
        let mut webp = WebP::from_bytes(Bytes::from_static(
            b"RIFF\x1a\0\0\0WEBPVP8L\x0d\0\0\0\x2f\0\0\0\x10\x07\x10\x11\x11\x88\x88\xfe\x07\0",
        ))
        .unwrap();
        webp.set_exif(Some(Bytes::from(tiff_with(None))));
        webp.chunks_mut().push(img_parts::riff::RiffChunk::new(
            CHUNK_XMP,
            img_parts::riff::RiffContent::Data(Bytes::from_static(b"<xmp>GPS</xmp>")),
        ));
        let out = strip_metadata(webp.encoder().bytes().to_vec());
        assert!(!contains(&out, b"Aparat") && !contains(&out, b"<xmp>"));
        let webp = WebP::from_bytes(Bytes::from(out)).unwrap();
        assert!(webp.exif().is_none() && !webp.has_chunk(CHUNK_XMP));
    }

    #[test]
    fn other_and_broken_data_unchanged() {
        assert_eq!(strip_metadata(b"GIF89a....".to_vec()), b"GIF89a....");
        let broken = b"\xff\xd8\xff\xe1\xff\xff".to_vec();
        assert_eq!(strip_metadata(broken.clone()), broken);
        assert!(!has_metadata(b"plik"));
    }
}

//! Stany GG – kody i reguły klienta GG na Androida: kod „z opisem” wybierany według tego, czy
//! opis jest pusty, flaga 0x4000 przy opisie, wartość 0x23 – „bez zmiany stanu”.

pub const NOT_AVAIL: u8 = 0x01;
pub const AVAIL: u8 = 0x02;
pub const BUSY: u8 = 0x03;
pub const AVAIL_DESCR: u8 = 0x04;
pub const BUSY_DESCR: u8 = 0x05;
pub const BLOCKED: u8 = 0x06;
pub const INVISIBLE: u8 = 0x14;
pub const NOT_AVAIL_DESCR: u8 = 0x15;
pub const INVISIBLE_DESCR: u8 = 0x16;
pub const FFC: u8 = 0x17;
pub const FFC_DESCR: u8 = 0x18;
/// Stan 0x19 / 0x20 (z opisem) – w kliencie GG para jak pozostałe, nazwa nieznana.
pub const STATUS_19: u8 = 0x19;
pub const STATUS_19_DESCR: u8 = 0x20;
pub const DND: u8 = 0x21;
pub const DND_DESCR: u8 = 0x22;
/// „Bez zmiany” – przy ponownym łączeniu klient GG zostawia stan z poprzedniej sesji.
pub const NOT_SET: u8 = 0x23;

/// Flaga: stan z opisem.
pub const DESCR_MASK: u32 = 0x4000;
/// Flaga: widoczny tylko dla znajomych.
pub const FRIENDS_MASK: u32 = 0x8000;
/// Flagi logowania przy stanie „bez zmiany” (klient GG: `0x2400`).
pub const KEEP_FLAGS: u32 = 0x2400;

/// Kod stanu w wariancie z opisem albo bez (według tego, czy opis jest pusty).
pub fn with_description(status: u8, description: &str) -> u8 {
    let d = !description.is_empty();
    let pair = |plain: u8, descr: u8| if d { descr } else { plain };
    match status {
        NOT_AVAIL | NOT_AVAIL_DESCR => pair(NOT_AVAIL, NOT_AVAIL_DESCR),
        AVAIL | AVAIL_DESCR => pair(AVAIL, AVAIL_DESCR),
        BUSY | BUSY_DESCR => pair(BUSY, BUSY_DESCR),
        INVISIBLE | INVISIBLE_DESCR => pair(INVISIBLE, INVISIBLE_DESCR),
        FFC | FFC_DESCR => pair(FFC, FFC_DESCR),
        STATUS_19 | STATUS_19_DESCR => pair(STATUS_19, STATUS_19_DESCR),
        DND | DND_DESCR => pair(DND, DND_DESCR),
        other => other,
    }
}

/// Stan bez wariantu opisu.
pub fn base(status: u8) -> u8 {
    match status {
        NOT_AVAIL | NOT_AVAIL_DESCR => NOT_AVAIL,
        AVAIL | AVAIL_DESCR => AVAIL,
        BUSY | BUSY_DESCR => BUSY,
        INVISIBLE | INVISIBLE_DESCR => INVISIBLE,
        FFC | FFC_DESCR => FFC,
        STATUS_19 | STATUS_19_DESCR => STATUS_19,
        DND | DND_DESCR => DND,
        other => other,
    }
}

/// Czy stan oznacza połączenie (nie 0 i nie „niedostępny”).
pub fn is_online(status: u8) -> bool {
    !matches!(base(status), 0 | NOT_AVAIL)
}

/// Pełny kod stanu do wysłania: młodszy bajt – wariant według opisu, wyższe bity bez zmian,
/// przy opisie flaga [`DESCR_MASK`].
pub fn wire(status: u32, description: &str) -> u32 {
    let code = (status & !0xff) | u32::from(with_description(status as u8, description));
    if description.is_empty() {
        code
    } else {
        code | DESCR_MASK
    }
}

/// Kod stanu do logowania i zmiany stanu: przy „bez zmiany” (albo `keep`) – [`KEEP_FLAGS`]
/// i bez opisu.
pub fn login_code(status: u32, description: &str, keep: bool) -> (u32, Option<&str>) {
    if keep || status as u8 == NOT_SET {
        ((status & 0xff) | KEEP_FLAGS, None)
    } else {
        (
            wire(status, description),
            Some(description).filter(|d| !d.is_empty()),
        )
    }
}

/// Najdłuższy opis (bajty UTF-8) – limit serwera.
pub const MAX_DESCRIPTION: usize = 255;

/// Opis przycięty do limitu na granicy znaku.
pub fn clip_description(d: &str) -> &str {
    if d.len() <= MAX_DESCRIPTION {
        return d;
    }
    let mut end = MAX_DESCRIPTION;
    while !d.is_char_boundary(end) {
        end -= 1;
    }
    &d[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants() {
        assert_eq!(with_description(AVAIL, "x"), AVAIL_DESCR);
        assert_eq!(with_description(AVAIL_DESCR, ""), AVAIL);
        assert_eq!(with_description(STATUS_19, "x"), STATUS_19_DESCR);
        assert_eq!(base(DND_DESCR), DND);
        assert!(is_online(INVISIBLE_DESCR));
        assert!(!is_online(NOT_AVAIL_DESCR));
        assert!(!is_online(0));
        assert_eq!(wire(u32::from(BUSY) | FRIENDS_MASK, "a"), 0xc005);
        assert_eq!(login_code(u32::from(NOT_SET), "a", false), (0x2423, None));
        assert_eq!(login_code(u32::from(AVAIL), "", true), (0x2402, None));
        assert_eq!(clip_description(&"ż".repeat(200)).len(), 254);
    }
}

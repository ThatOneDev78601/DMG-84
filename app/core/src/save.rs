//! TI-Boy CE save AppVars (`<ROM>SAV`) and ordinary emulator `.sav` files.
//!
//! A save AppVar body is one type byte (0 = raw, 1 = LZF) followed by the data.
//! LZF data starts with its two-byte uncompressed size (see `src/lzf.asm`).

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

const MAX_LIT: usize = 1 << 5;
const MAX_OFF: usize = 1 << 13;
const MAX_REF: usize = (1 << 8) + (1 << 3);

/// Battery RAM sizes TI-Boy CE creates, plus the 48-byte clock footer MBC3 games add.
pub const RTC_FOOTER: usize = 48;

/// Unpack a `<ROM>SAV` AppVar body into the bytes other emulators use.
pub fn unpack(body: &[u8]) -> Result<Vec<u8>> {
    let damaged = || Error::Save("the save data is damaged and could not be unpacked".into());
    match body.split_first() {
        Some((0, raw)) => Ok(raw.to_vec()),
        Some((1, packed)) => {
            let size = u16::from_le_bytes(packed.get(..2).ok_or_else(damaged)?.try_into().unwrap());
            lzf_decompress(&packed[2..], size as usize).ok_or_else(damaged)
        }
        _ => Err(damaged()),
    }
}

/// Pack raw battery RAM the way TI-Boy CE stores it, using whichever form is smaller.
pub fn pack(raw: &[u8]) -> Result<Vec<u8>> {
    let size = u16::try_from(raw.len()).map_err(|_| Error::Save("that save is too large".into()))?;
    let mut out = vec![1];
    out.extend_from_slice(&size.to_le_bytes());
    lzf_compress(raw, &mut out);
    if out.len() > raw.len() + 1 {
        out.clear();
        out.push(0);
        out.extend_from_slice(raw);
    }
    Ok(out)
}

fn lzf_decompress(src: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    let mut i = 0;
    while out.len() < size {
        let ctrl = *src.get(i)? as usize;
        i += 1;
        if ctrl < MAX_LIT {
            out.extend_from_slice(src.get(i..i + ctrl + 1)?);
            i += ctrl + 1;
        } else {
            let mut len = ctrl >> 5;
            if len == 7 {
                len += *src.get(i)? as usize;
                i += 1;
            }
            let offset = ((ctrl & 0x1F) << 8) + *src.get(i)? as usize + 1;
            i += 1;
            let start = out.len().checked_sub(offset)?;
            for k in 0..len + 2 {
                out.push(out[start + k]);
            }
        }
    }
    (out.len() == size && i == src.len()).then_some(out)
}

fn lzf_compress(src: &[u8], out: &mut Vec<u8>) {
    let hash = |i: usize| {
        let v = (src[i] as u32) << 16 | (src[i + 1] as u32) << 8 | src[i + 2] as u32;
        (v.wrapping_mul(0x9E37_79B1) >> 19) as usize
    };
    let mut table = vec![usize::MAX; 1 << 13];
    let mut i = 0;
    let mut lit = 0;
    while i < src.len() {
        let mut matched = 0;
        let mut offset = 0;
        if i + 2 < src.len() {
            let h = hash(i);
            let cand = std::mem::replace(&mut table[h], i);
            if cand != usize::MAX && i - cand <= MAX_OFF {
                let max = (src.len() - i).min(MAX_REF);
                matched = (0..max).take_while(|&k| src[cand + k] == src[i + k]).count();
                offset = i - cand - 1;
            }
        }
        if matched < 3 {
            i += 1;
            continue;
        }
        flush_literals(&src[lit..i], out);
        let len = matched - 2;
        if len < 7 {
            out.push((len << 5 | offset >> 8) as u8);
        } else {
            out.push((7 << 5 | offset >> 8) as u8);
            out.push((len - 7) as u8);
        }
        out.push(offset as u8);
        for k in i + 1..i + matched {
            if k + 2 < src.len() {
                table[hash(k)] = k;
            }
        }
        i += matched;
        lit = i;
    }
    flush_literals(&src[lit..], out);
}

fn flush_literals(lits: &[u8], out: &mut Vec<u8>) {
    for run in lits.chunks(MAX_LIT) {
        out.push(run.len() as u8 - 1);
        out.extend_from_slice(run);
    }
}

/// Fit an imported `.sav` to what the calculator expects, keeping its clock footer if needed.
pub fn fit_import(sav: &[u8], current: Option<&[u8]>) -> Result<Vec<u8>> {
    let ram = match sav.len() {
        n @ (512 | 2048 | 8192 | 32768) => n,
        // VBA writes a 44-byte clock footer, most other emulators 48 bytes.
        n if n == 32768 + RTC_FOOTER || n == 32768 + 44 => 32768,
        n if n == 8192 + RTC_FOOTER || n == 8192 + 44 => 8192,
        n => {
            return Err(Error::Save(format!(
                "a {n}-byte file is not a Game Boy save this calculator can use"
            )))
        }
    };
    let Some(current) = current else { return Ok(sav.to_vec()) };
    let want = current.len();
    let want_ram = if want > 8192 && want % 8192 == RTC_FOOTER { want - RTC_FOOTER } else { want };
    if ram != want_ram {
        return Err(Error::Save(format!(
            "this save is for a different game: it holds {ram} bytes and the calculator's game uses {want_ram}"
        )));
    }
    let mut out = current.to_vec();
    let n = sav.len().min(want);
    out[..n].copy_from_slice(&sav[..n]);
    Ok(out)
}

/// What a Pokémon Crystal save says about itself, so backups can be told apart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trainer {
    pub name: String,
    pub id: u16,
    pub hours: u16,
    pub minutes: u8,
    pub badges: u32,
    pub party: u8,
    pub caught: u32,
}

/// Read trainer details from an international Pokémon Crystal save.
///
/// Returns `None` unless the game's own checksum matches, so other games and
/// half-written saves never show made-up details. Offsets are from PKHeX's `SAV2Offsets`.
pub fn crystal_trainer(sav: &[u8]) -> Option<Trainer> {
    const PRIMARY: std::ops::RangeInclusive<usize> = 0x2009..=0x2B82;
    let data = sav.get(..0x8000)?;
    let sum = data[PRIMARY].iter().fold(0u16, |s, &b| s.wrapping_add(b as u16));
    let stored = u16::from_le_bytes([data[0x2D0D], data[0x2D0E]]);
    let name = &data[0x200B..0x200B + 11];
    // An erased save sums to zero and "matches", so also insist on a terminated name.
    if sum != stored || !name.contains(&0x50) {
        return None;
    }
    let name = decode_text(name);
    if name.is_empty() {
        return None;
    }
    Some(Trainer {
        name,
        id: u16::from_be_bytes([data[0x2009], data[0x200A]]),
        hours: u16::from_be_bytes([data[0x2052], data[0x2053]]),
        minutes: data[0x2054],
        badges: data[0x23E5].count_ones() + data[0x23E6].count_ones(),
        party: data[0x2865].min(6),
        caught: data[0x2A27..0x2A47].iter().map(|b| b.count_ones()).sum(),
    })
}

/// A synthetic Crystal save with a valid checksum.
#[cfg(any(test, feature = "sim"))]
pub(crate) fn demo_save(name: &str, hours: u16) -> Vec<u8> {
    let mut s = vec![0u8; 0x8000 + RTC_FOOTER];
    for (i, b) in s.iter_mut().enumerate().take(0x1800) {
        *b = (i as u32).wrapping_mul(2654435761).to_le_bytes()[3];
    }
    s[0x2009..0x200B].copy_from_slice(&54321u16.to_be_bytes());
    s[0x200B..0x2016].fill(0x50);
    for (i, c) in name.bytes().enumerate() {
        s[0x200B + i] = 0x80 + c - b'A';
    }
    s[0x2052..0x2054].copy_from_slice(&hours.to_be_bytes());
    s[0x2054] = 34;
    s[0x23E5] = 0b1111;
    s[0x2865] = 6;
    s[0x2A27] = 0xFF;
    let sum = s[0x2009..=0x2B82].iter().fold(0u16, |t, &b| t.wrapping_add(b as u16));
    s[0x2D0D..0x2D0F].copy_from_slice(&sum.to_le_bytes());
    s
}

fn decode_text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|&&b| b != 0x50)
        .map(|&b| match b {
            0x7F => ' ',
            0x80..=0x99 => (b'A' + b - 0x80) as char,
            0xA0..=0xB9 => (b'a' + b - 0xA0) as char,
            0xF6..=0xFF => (b'0' + b - 0xF6) as char,
            0xE3 => '-',
            0xE6 => '?',
            0xE7 => '!',
            0xE8 => '.',
            0xEA => 'é',
            0xEF => '♂',
            0xF5 => '♀',
            _ => '·',
        })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x1234_5678u32;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    #[test]
    fn pack_round_trips_every_shape_of_data() {
        let mut runs = vec![0u8; 32816];
        runs[5000..5100].fill(7);
        for raw in [
            vec![],
            vec![9],
            vec![1, 2, 3],
            vec![0; 8192],
            runs,
            noise(32768),
            demo_save("GOLD", 12),
            b"abcabcabcabcabcabcabcabc".to_vec(),
        ] {
            let packed = pack(&raw).unwrap();
            assert_eq!(unpack(&packed).unwrap(), raw);
            assert!(packed.len() <= raw.len() + 3, "{} -> {}", raw.len(), packed.len());
        }
        assert!(pack(&vec![0; 32768]).unwrap().len() < 500);
    }

    #[test]
    fn decodes_a_hand_made_stream() {
        // literal "ab", then copy 6 bytes from 2 back => "abababab"
        let body = [1, 8, 0, 1, b'a', b'b', 4 << 5, 1];
        assert_eq!(unpack(&body).unwrap(), b"abababab");
    }

    #[test]
    fn damaged_saves_are_errors_not_panics() {
        assert!(unpack(&[]).is_err());
        assert!(unpack(&[2, 0, 0]).is_err());
        assert!(unpack(&[1, 8]).is_err());
        assert!(unpack(&[1, 8, 0, 4 << 5, 200]).is_err());
        let packed = pack(&demo_save("RED", 1)).unwrap();
        for cut in 0..packed.len().min(400) {
            assert!(unpack(&packed[..packed.len() - 1 - cut]).is_err());
        }
    }

    #[test]
    fn reads_trainer_only_when_checksum_is_valid() {
        let mut s = demo_save("ROCKY", 41);
        let t = crystal_trainer(&s).unwrap();
        assert_eq!((t.name.as_str(), t.id, t.hours, t.minutes), ("ROCKY", 54321, 41, 34));
        assert_eq!((t.badges, t.party, t.caught), (4, 6, 8));
        s[0x2100] ^= 1;
        assert_eq!(crystal_trainer(&s), None);
        assert_eq!(crystal_trainer(&[0; 8192]), None);
        assert_eq!(crystal_trainer(&vec![0; 32768]), None);
    }

    #[test]
    fn import_keeps_the_clock_and_rejects_the_wrong_game() {
        let mut current = vec![1u8; 32816];
        current[32768..].fill(9);
        let fitted = fit_import(&vec![5; 32768], Some(&current)).unwrap();
        assert_eq!(fitted.len(), 32816);
        assert!(fitted[..32768].iter().all(|&b| b == 5));
        assert!(fitted[32768..].iter().all(|&b| b == 9));
        assert!(fit_import(&vec![5; 8192], Some(&current)).is_err());
        assert!(fit_import(&vec![5; 1000], None).is_err());
        assert_eq!(fit_import(&vec![5; 32812], Some(&current)).unwrap().len(), 32816);
    }
}

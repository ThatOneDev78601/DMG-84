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
///
/// TI-Boy CE (`setup.asm` / `mbc.asm`) stores:
/// - `0..20`: 5 little-endian `u32` latched MBC3 RTC registers (S, M, H, DL, DH)
/// - `20..40`: 5 little-endian `u32` current MBC3 RTC registers (S, M, H, DL, DH)
/// - `40..48`: little-endian `u64` UTC Unix timestamp in seconds (upper 16 bits zero)
pub const RTC_FOOTER: usize = 48;

const WEEK_SECS: u64 = 7 * 86_400;
/// Unix epoch (`1970-01-01T00:00:00Z`) was a Thursday (`4` in Crystal's `0 = Sun..6 = Sat`).
const EPOCH_WEEKDAY: u64 = 4;
/// International Pokémon Crystal SRAM `wStartDay..=wStartSecond` (`0x2048..=0x204B`).
const CRYSTAL_START_CLOCK: usize = 0x2048;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RtcRegs {
    pub seconds: u8,
    pub minutes: u8,
    pub hours: u8,
    pub days: u16,
    pub halted: bool,
    pub day_carry: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrystalClock {
    pub weekday: u8,
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RtcInfo {
    pub current: RtcRegs,
    pub latched: RtcRegs,
    pub timestamp: u64,
    pub in_game: Option<CrystalClock>,
}

pub fn has_rtc_footer(sav: &[u8]) -> bool {
    sav.len() == 32_768 + RTC_FOOTER || sav.len() == 8_192 + RTC_FOOTER
}

fn read_u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

fn decode_rtc_regs(bytes: &[u8]) -> RtcRegs {
    let dl = read_u32_le(&bytes[12..16]) as u16;
    let dh = read_u32_le(&bytes[16..20]) as u8;
    RtcRegs {
        seconds: (read_u32_le(&bytes[0..4]) & 0x3F) as u8,
        minutes: (read_u32_le(&bytes[4..8]) & 0x3F) as u8,
        hours: (read_u32_le(&bytes[8..12]) & 0x1F) as u8,
        days: (dl & 0xFF) | (u16::from(dh & 0x01) << 8),
        halted: dh & 0x40 != 0,
        day_carry: dh & 0x80 != 0,
    }
}

fn write_rtc_regs(bytes: &mut [u8], days: u16, hours: u8, minutes: u8, seconds: u8) {
    let fields = [
        u32::from(seconds),
        u32::from(minutes),
        u32::from(hours),
        u32::from(days & 0xFF),
        u32::from((days >> 8) & 1),
    ];
    for (slot, val) in bytes.chunks_exact_mut(4).zip(fields) {
        slot.copy_from_slice(&val.to_le_bytes());
    }
}

fn crystal_start_secs(sav: &[u8]) -> Option<u64> {
    if sav.len() < 0x8000 || crystal_trainer(&sav[..0x8000]).is_none() {
        return None;
    }
    let [day, hour, min, sec] = [
        sav[CRYSTAL_START_CLOCK],
        sav[CRYSTAL_START_CLOCK + 1],
        sav[CRYSTAL_START_CLOCK + 2],
        sav[CRYSTAL_START_CLOCK + 3],
    ];
    if day >= 7 || hour >= 24 || min >= 60 || sec >= 60 {
        return None;
    }
    Some(((u64::from(day) * 24 + u64::from(hour)) * 60 + u64::from(min)) * 60 + u64::from(sec))
}

fn clock_from_week_secs(total: u64) -> CrystalClock {
    let secs = total % WEEK_SECS;
    CrystalClock {
        weekday: (secs / 86_400) as u8,
        hours: ((secs % 86_400) / 3600) as u8,
        minutes: ((secs % 3600) / 60) as u8,
        seconds: (secs % 60) as u8,
    }
}

pub fn rtc_decode(sav: &[u8]) -> Option<RtcInfo> {
    if !has_rtc_footer(sav) {
        return None;
    }
    let footer = &sav[sav.len() - RTC_FOOTER..];
    let latched = decode_rtc_regs(&footer[0..20]);
    let current = decode_rtc_regs(&footer[20..40]);
    let timestamp = u64::from_le_bytes(footer[40..48].try_into().unwrap());
    let in_game = crystal_start_secs(sav).map(|start| {
        let rtc_secs = ((u64::from(current.days) * 24 + u64::from(current.hours)) * 60
            + u64::from(current.minutes))
            * 60
            + u64::from(current.seconds);
        clock_from_week_secs(start + rtc_secs)
    });
    Some(RtcInfo { current, latched, timestamp, in_game })
}

/// Sync the 48-byte MBC3 clock footer to `unix_secs` / `local_offset_secs`.
///
/// For valid Pokémon Crystal saves (`wStart*` at `0x2048..=0x204B`), solves `rtc_current`
/// and `rtc_latched` so `wStart + rtc_current` matches the PC's local weekday and clock
/// without mutating bytes inside the checksummed SRAM blocks.
pub fn rtc_patch(sav: &mut [u8], unix_secs: u64, local_offset_secs: i32) -> Result<()> {
    if !has_rtc_footer(sav) {
        return Err(Error::Save("this save does not have a 48-byte MBC3 clock footer".into()));
    }
    let start_opt = crystal_start_secs(sav);
    let local_secs = i128::from(unix_secs) + i128::from(local_offset_secs) + i128::from(EPOCH_WEEKDAY * 86_400);
    let target_week = local_secs.rem_euclid(i128::from(WEEK_SECS)) as u64;
    let footer_offset = sav.len() - RTC_FOOTER;
    let footer = &mut sav[footer_offset..];
    if let Some(start) = start_opt {
        let rtc_secs = (target_week + WEEK_SECS - start) % WEEK_SECS;
        let days = (rtc_secs / 86_400) as u16;
        let hours = ((rtc_secs % 86_400) / 3600) as u8;
        let minutes = ((rtc_secs % 3600) / 60) as u8;
        let seconds = (rtc_secs % 60) as u8;
        write_rtc_regs(&mut footer[0..20], days, hours, minutes, seconds);
        write_rtc_regs(&mut footer[20..40], days, hours, minutes, seconds);
    }
    // TI-Boy CE checks the upper 16 bits of the 64-bit timestamp are zero.
    let ts48 = unix_secs & 0xFFFF_FFFF_FFFF;
    footer[40..48].copy_from_slice(&ts48.to_le_bytes());
    Ok(())
}

/// An empty cartridge can have a running clock before the player first saves.
pub(crate) fn is_blank_sram(raw: &[u8]) -> bool {
    let data = match raw.len().checked_sub(RTC_FOOTER) {
        Some(len) if len >= 512 && len.is_power_of_two() => &raw[..len],
        _ => raw,
    };
    if data.is_empty() || [0, 0xff].iter().any(|&erased| data.iter().all(|&b| b == erased)) {
        return true;
    }
    // Crystal may initialize only sRTCStatusFlags before the first in-game save.
    const RTC_STATUS: usize = 0x0c60;
    data.len() == 0x8000 && data[RTC_STATUS] == 0x80
        && data[..RTC_STATUS].iter().chain(&data[RTC_STATUS + 1..]).all(|&b| b == 0)
}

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
    #[serde(default)]
    pub johto_badges: u8,
    #[serde(default)]
    pub kanto_badges: u8,
    #[serde(default)]
    pub female: bool,
    pub party: u8,
    pub caught: u32,
}

mod crystal_names;
mod crystal_inspect;
pub use crystal_inspect::{crystal_details, CrystalDetails, CrystalDiff, PartyChange, PartyMon};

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
        johto_badges: data[0x23E5].count_ones() as u8,
        kanto_badges: data[0x23E6].count_ones() as u8,
        female: data[0x3E3D] == 1,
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
    let species = [152, 161, 163, 25, 74, 129];
    s[0x2866..0x286C].copy_from_slice(&species);
    s[0x286C] = 0xFF;
    for (slot, species) in species.into_iter().enumerate() {
        let offset = 0x286D + slot * 48;
        s[offset] = species;
        s[offset + 6..offset + 8].copy_from_slice(&54321u16.to_be_bytes());
        s[offset + 21] = slot as u8;
        s[offset + 31] = 8 + slot as u8;
        s[0x29CF + slot * 11] = 0x50;
    }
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
            0x80..=0x99 => char::from(b'A' + (b - 0x80)),
            0xA0..=0xB9 => char::from(b'a' + (b - 0xA0)),
            0xC0..=0xC5 => ['Ä', 'Ö', 'Ü', 'ä', 'ö', 'ü'][usize::from(b - 0xC0)],
            0xF6..=0xFF => char::from(b'0' + (b - 0xF6)),
            0xE0 => '\'',
            0xE3 => '-',
            0xE6 => '?',
            0xE7 => '!',
            0xE8 | 0xF2 => '.',
            0xE9 => '&',
            0xEA => 'é',
            0xEF => '♂',
            0xF3 => '/',
            0xF4 => ',',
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
        assert_eq!((t.badges, t.party, t.caught, t.female), (4, 6, 8, false));
        s[0x3E3D] = 1;
        assert!(crystal_trainer(&s).unwrap().female);
        s[0x3E3D] = 0;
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

    #[test]
    fn rtc_decode_and_patch_crystal_and_non_crystal() {
        let mut s = demo_save("ROCKY", 41);
        // Thu 15:17:22 start clock inside primary SRAM (recompute checksum).
        s[0x2048..0x204C].copy_from_slice(&[4, 15, 17, 22]);
        let sum = s[0x2009..=0x2B82].iter().fold(0u16, |t, &b| t.wrapping_add(b as u16));
        s[0x2D0D..0x2D0F].copy_from_slice(&sum.to_le_bytes());
        let snap = s[..0x8000].to_vec();

        // 2026-12-13T02:25:10Z -> EST (-18000s) is Saturday 2026-12-12 21:25:10.
        let unix_secs = 1_797_128_710u64;
        let offset = -5 * 3600;
        rtc_patch(&mut s, unix_secs, offset).unwrap();
        assert_eq!(&s[..0x8000], &snap[..], "Crystal SRAM and checksums must stay untouched");

        let info = rtc_decode(&s).unwrap();
        assert_eq!(info.timestamp, unix_secs);
        assert_eq!(info.in_game, Some(CrystalClock { weekday: 6, hours: 21, minutes: 25, seconds: 10 }));
        assert_eq!(info.current, info.latched);
        assert!(!info.current.halted && !info.current.day_carry);

        // Non-Crystal 8KB + 48B footer preserves registers and updates timestamp cleanly.
        let mut small = vec![0u8; 8_192 + RTC_FOOTER];
        small[8_192 + 20] = 42;
        rtc_patch(&mut small, unix_secs, offset).unwrap();
        let small_info = rtc_decode(&small).unwrap();
        assert_eq!(small_info.timestamp, unix_secs);
        assert_eq!(small_info.current.seconds, 42);
        assert_eq!(small_info.in_game, None);

        assert_eq!(rtc_decode(&vec![0u8; 32_768]), None);
        assert!(rtc_patch(&mut vec![0u8; 32_768], unix_secs, offset).is_err());
    }
}

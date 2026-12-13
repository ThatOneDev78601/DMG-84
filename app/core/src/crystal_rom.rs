//! TI-Boy AppVar encoding, following calc84maniac's tiboyce-romgen packing order.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::tifile::Variable;
use crate::{Error, Result};

const BANK_SIZE: usize = 0x4000;
const ROM_SIZE: usize = 128 * BANK_SIZE;
const MAX_PAYLOAD: usize = 65_512;
const PREFIX: &str = "Pokem";

pub(crate) fn read(path: &Path) -> Result<Vec<Variable>> {
    let mut rom = Vec::with_capacity(ROM_SIZE);
    File::open(path)?.take(ROM_SIZE as u64 + 1).read_to_end(&mut rom)?;
    validate_header(&rom)?;
    encode(&rom)
}

fn validate_header(rom: &[u8]) -> Result<()> {
    // The wizard still uses Crystal's existing game and save names. Check the
    // cartridge header so a different game cannot be installed over those files.
    if rom.len() != ROM_SIZE || &rom[0x134..0x13F] != b"PM_CRYSTAL\0"
        || rom[0x143] != 0xC0 || rom[0x147..0x14A] != [0x10, 0x06, 0x03]
    {
        return Err(Error::File("Choose a 2 MiB Pokémon Crystal ROM with the Crystal cartridge header (.gbc).".into()));
    }
    let checksum = rom[0x134..0x14D].iter().fold(0u8, |sum, &byte| sum.wrapping_sub(byte).wrapping_sub(1));
    if checksum != rom[0x14D] {
        return Err(Error::File("The ROM has an invalid Game Boy header checksum.".into()));
    }
    Ok(())
}

fn encode(rom: &[u8]) -> Result<Vec<Variable>> {
    let mut remaining: Vec<_> = rom.chunks_exact(BANK_SIZE).enumerate().map(|(i, bank)| {
        let last = bank[BANK_SIZE - 1];
        let different = bank.iter().rposition(|&byte| byte != last);
        let len = match different {
            None if last == 0 => 0,
            None => 1,
            Some(i) if (i + 1) % 256 == 0 => i + 2,
            Some(i) => (i + 1).next_multiple_of(256),
        };
        (i as u8, len)
    }).collect();
    let banks = remaining.len() as u8;
    let mut vars = Vec::new();
    while !remaining.is_empty() {
        remaining.sort_unstable_by_key(|&(index, len)| (len, index));
        let count = best_fit(&mut remaining);
        let mut body = Vec::with_capacity(MAX_PAYLOAD);
        for _ in 0..count {
            let (index, length) = remaining.pop().expect("packed bank");
            let start = usize::from(index) * BANK_SIZE;
            body.push(index);
            body.extend_from_slice(&(length as u16).to_le_bytes());
            body.extend_from_slice(&rom[start..start + length]);
        }
        vars.push(Variable::appvar(&format!("{PREFIX}R{:02}", vars.len()), &body, true)?);
    }
    let title = b"Pokemon Crystal";
    let mut metadata = b"TIBOYCE\0".to_vec();
    metadata.extend([banks, title.len() as u8]);
    metadata.extend_from_slice(title);
    vars.push(Variable::appvar(PREFIX, &metadata, true)?);
    Ok(vars)
}

fn best_fit(banks: &mut [(u8, usize)]) -> usize {
    const WORDS: usize = MAX_PAYLOAD / 64 + 1;
    let mut reachable = vec![[0u64; WORDS]; banks.len() + 1];
    reachable[0][0] = 1;
    for (i, &(_, length)) in banks.iter().enumerate() {
        let (earlier, later) = reachable.split_at_mut(i + 1);
        let previous = &earlier[i];
        let next = &mut later[0];
        *next = *previous;
        let shift_words = (length + 3) / 64;
        let shift_bits = (length + 3) % 64;
        for (word, &bits) in previous.iter().take(WORDS - shift_words).enumerate() {
            let dest = word + shift_words;
            next[dest] |= bits << shift_bits;
            if shift_bits != 0 && dest + 1 < WORDS {
                next[dest + 1] |= bits >> (64 - shift_bits);
            }
        }
    }
    let has_sum = |row: usize, sum: usize| reachable[row][sum / 64] & (1 << (sum % 64)) != 0;
    let mut sum = (0..=MAX_PAYLOAD).rev().find(|&n| has_sum(banks.len(), n)).unwrap();
    let mut count = 0;
    for index in (0..banks.len()).rev() {
        let length = banks[index].1 + 3;
        if sum >= length && has_sum(index, sum - length) {
            sum -= length;
            count += 1;
            banks.swap(index, banks.len() - count);
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_crystal_headers_without_matching_the_rom_contents() {
        let mut rom = vec![0; ROM_SIZE];
        rom[0x134..0x13F].copy_from_slice(b"PM_CRYSTAL\0");
        rom[0x143] = 0xC0;
        rom[0x147..0x14A].copy_from_slice(&[0x10, 0x06, 0x03]);
        rom[0x14D] = rom[0x134..0x14D].iter().fold(0u8, |sum, &byte| sum.wrapping_sub(byte).wrapping_sub(1));
        validate_header(&rom).unwrap();
        rom[0x200] ^= 0xFF;
        validate_header(&rom).unwrap();
        assert!(validate_header(&rom[..ROM_SIZE - 1]).is_err());
        rom[0x14D] ^= 1;
        assert!(validate_header(&rom).is_err());
        rom[0x134] = b'X';
        rom[0x14D] = rom[0x134..0x14D].iter().fold(0u8, |sum, &byte| sum.wrapping_sub(byte).wrapping_sub(1));
        assert!(validate_header(&rom).is_err());
    }

    #[test]
    fn chunks_reconstruct_the_rom_using_tiboy_bank_padding() {
        let mut rom: Vec<_> = (0..ROM_SIZE).map(|n| (n * 31) as u8).collect();
        rom[BANK_SIZE - 117..BANK_SIZE].fill(0xff);
        rom[BANK_SIZE..2 * BANK_SIZE].fill(0);
        let files = encode(&rom).unwrap();
        assert_eq!(files.last().unwrap().body().unwrap(), b"TIBOYCE\0\x80\x0fPokemon Crystal");
        let mut rebuilt = vec![0; ROM_SIZE];
        let mut seen = [false; 128];
        for file in &files[..files.len() - 1] {
            let mut body = file.body().unwrap();
            assert!(body.len() <= MAX_PAYLOAD);
            while !body.is_empty() {
                let bank = usize::from(body[0]);
                let len = u16::from_le_bytes([body[1], body[2]]) as usize;
                assert!(!seen[bank]);
                seen[bank] = true;
                let data = &body[3..3 + len];
                let out = &mut rebuilt[bank * BANK_SIZE..(bank + 1) * BANK_SIZE];
                out[..len].copy_from_slice(data);
                out[len..].fill(data.last().copied().unwrap_or(0));
                body = &body[3 + len..];
            }
        }
        assert!(seen.into_iter().all(|x| x));
        assert_eq!(rebuilt, rom);
    }
}

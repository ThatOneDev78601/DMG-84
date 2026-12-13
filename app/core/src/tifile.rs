//! Reading and writing TI calculator files (.8xp, .8xv, .8xg and friends).

use crate::{Error, Result};

pub const TYPE_PROGRAM: u8 = 0x05;
pub const TYPE_PROTECTED_PROGRAM: u8 = 0x06;
pub const TYPE_APPVAR: u8 = 0x15;
pub const TYPE_APP: u8 = 0x24;

const SIGNATURE: &[u8; 8] = b"**TI83F*";
const HEADER_LEN: usize = 55;

/// One variable as stored on a calculator.
///
/// `data` is the raw variable body. For programs and AppVars it starts with a
/// two-byte little-endian length, exactly as TI-OS stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: Vec<u8>,
    pub kind: u8,
    pub version: u8,
    pub archived: bool,
    pub data: Vec<u8>,
}

impl Variable {
    pub fn appvar(name: &str, body: &[u8], archived: bool) -> Result<Variable> {
        let len = u16::try_from(body.len())
            .map_err(|_| Error::File("that is too large for one AppVar".into()))?;
        let mut data = len.to_le_bytes().to_vec();
        data.extend_from_slice(body);
        Ok(Variable {
            name: name.as_bytes().to_vec(),
            kind: TYPE_APPVAR,
            version: 0,
            archived,
            data,
        })
    }

    pub fn display_name(&self) -> String {
        display_name(&self.name)
    }

    /// The AppVar/program body without its length prefix.
    pub fn body(&self) -> Result<&[u8]> {
        let bad = || Error::File(format!("{} has a damaged length field", self.display_name()));
        let len = u16::from_le_bytes(self.data.get(..2).ok_or_else(bad)?.try_into().unwrap());
        self.data.get(2..2 + len as usize).ok_or_else(bad)
    }
}

pub fn display_name(name: &[u8]) -> String {
    if name.first() == Some(&0x5D) && name.len() == 2 && name[1] < 6 {
        return format!("L{}", name[1] + 1);
    }
    name.iter()
        .map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '?' })
        .collect()
}

pub fn type_label(kind: u8) -> &'static str {
    match kind {
        0x00 | 0x0C => "Number",
        0x01 | 0x0D => "List",
        0x02 => "Matrix",
        0x03 => "Equation",
        0x04 => "String",
        TYPE_PROGRAM | TYPE_PROTECTED_PROGRAM => "Program",
        0x07 => "Picture",
        0x08 => "GDB",
        0x0F..=0x11 => "Window",
        TYPE_APPVAR => "AppVar",
        0x17 => "Group",
        0x1A => "Image",
        TYPE_APP => "App",
        _ => "Other",
    }
}

/// Lists, matrices, pictures etc. use two-byte token names where the second byte can be zero.
fn read_name(field: &[u8], kind: u8) -> Vec<u8> {
    if matches!(kind, 0x01..=0x04 | 0x07 | 0x08 | 0x0D | 0x1A)
        && matches!(field[0], 0x3C | 0x5C | 0x5D | 0x5E | 0x60 | 0x61 | 0xAA)
        && field[2..].iter().all(|&b| b == 0)
    {
        return field[..2].to_vec();
    }
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    field[..end].to_vec()
}

fn le16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

pub fn parse(raw: &[u8]) -> Result<Vec<Variable>> {
    let bad = |why: &str| Error::File(why.to_string());
    if raw.starts_with(b"**TIFL**") {
        return Err(bad(
            "this is a Flash app or OS file. Only programs, AppVars and other variables can be sent",
        ));
    }
    if raw.get(..8) != Some(SIGNATURE.as_slice()) {
        return Err(bad("this is not a TI-84 Plus file"));
    }
    let body_len = le16(raw, 53).ok_or_else(|| bad("the file is cut short"))?;
    let body = raw
        .get(HEADER_LEN..HEADER_LEN + body_len)
        .ok_or_else(|| bad("the file is cut short"))?;
    let stored = le16(raw, HEADER_LEN + body_len).ok_or_else(|| bad("the file is cut short"))?;
    if stored != checksum(body) as usize {
        return Err(bad("the file's checksum is wrong, so it is damaged"));
    }

    let mut vars = Vec::new();
    let mut pos = 0;
    while pos < body.len() {
        let damaged = || bad("a variable inside the file is damaged");
        let hdr = le16(body, pos).ok_or_else(damaged)?;
        if hdr != 11 && hdr != 13 {
            return Err(damaged());
        }
        let entry = body.get(pos + 2..pos + 2 + hdr).ok_or_else(damaged)?;
        let len = le16(entry, 0).ok_or_else(damaged)?;
        let kind = entry[2];
        let name = read_name(&entry[3..11], kind);
        let (version, archived) = if hdr == 13 {
            (entry[11], entry[12] & 0x80 != 0)
        } else {
            (0, false)
        };
        let start = pos + 2 + hdr + 2;
        if le16(body, pos + 2 + hdr) != Some(len) || name.is_empty() {
            return Err(damaged());
        }
        let data = body.get(start..start + len).ok_or_else(damaged)?.to_vec();
        vars.push(Variable { name, kind, version, archived, data });
        pos = start + len;
    }
    if vars.is_empty() {
        return Err(bad("there is nothing inside this file"));
    }
    Ok(vars)
}

pub fn write(var: &Variable, comment: &str) -> Result<Vec<u8>> {
    let len = u16::try_from(var.data.len()).map_err(|_| Error::File("variable too large".into()))?;
    let mut body = Vec::with_capacity(var.data.len() + 17);
    body.extend_from_slice(&13u16.to_le_bytes());
    body.extend_from_slice(&len.to_le_bytes());
    body.push(var.kind);
    let mut name = [0u8; 8];
    let n = var.name.len().min(8);
    name[..n].copy_from_slice(&var.name[..n]);
    body.extend_from_slice(&name);
    body.push(var.version);
    body.push(if var.archived { 0x80 } else { 0 });
    body.extend_from_slice(&len.to_le_bytes());
    body.extend_from_slice(&var.data);
    let body_len =
        u16::try_from(body.len()).map_err(|_| Error::File("variable too large".into()))?;

    let mut out = Vec::with_capacity(body.len() + HEADER_LEN + 2);
    out.extend_from_slice(SIGNATURE);
    out.extend_from_slice(&[0x1A, 0x0A, 0x00]);
    let mut text = [0u8; 42];
    for (slot, b) in text.iter_mut().zip(comment.bytes().filter(u8::is_ascii)) {
        *slot = b;
    }
    out.extend_from_slice(&text);
    out.extend_from_slice(&body_len.to_le_bytes());
    out.extend_from_slice(&body);
    out.extend_from_slice(&checksum(&body).to_le_bytes());
    Ok(out)
}

fn checksum(body: &[u8]) -> u16 {
    body.iter().fold(0u16, |s, &b| s.wrapping_add(b as u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAUNCHER: &[u8] = include_bytes!("../../../release/TIBOYLNK.8xp");
    const EMULATOR: &[u8] = include_bytes!("../../../release/TIBoyLnk.8xv");
    const USBDRV: &[u8] = include_bytes!("../../../release/usbdrvce.8xv");
    const ARTIFICE_V2_1: &[u8] = include_bytes!("../../../release/artifice/arTIfiCE_v2.1.8xp");
    const ARTIFICE_V3_PRGM: &[u8] = include_bytes!("../../../release/artifice/v3/arTIfiCE.8xp");
    const ARTIFICE_V3_TRIGGER: &[u8] = include_bytes!("../../../release/artifice/v3/INEQUVAR.8xv");

    #[test]
    fn reads_the_release_files() {
        for (raw, name, kind, archived) in [
            (LAUNCHER, "TIBOYLNK", TYPE_PROTECTED_PROGRAM, false),
            (EMULATOR, "TIBoyLnk", TYPE_APPVAR, false),
            (USBDRV, "USBDRVCE", TYPE_APPVAR, true),
            (ARTIFICE_V2_1, "A", TYPE_PROGRAM, true),
            (ARTIFICE_V3_PRGM, "PPPP", TYPE_PROGRAM, false),
            (ARTIFICE_V3_TRIGGER, "INEQUVAR", TYPE_APPVAR, false),
        ] {
            let vars = parse(raw).unwrap();
            assert_eq!(vars.len(), 1);
            assert_eq!(vars[0].display_name(), name);
            assert_eq!(vars[0].kind, kind);
            assert_eq!(vars[0].archived, archived);
            assert_eq!(vars[0].body().unwrap().len() + 2, vars[0].data.len());
        }
    }

    #[test]
    fn written_files_read_back() {
        let var = Variable::appvar("PokemSAV", &[1, 2, 3, 4], true).unwrap();
        assert_eq!(parse(&write(&var, "backup").unwrap()).unwrap(), vec![var]);
    }

    #[test]
    fn detects_damage_and_wrong_files() {
        let mut broken = LAUNCHER.to_vec();
        broken[100] ^= 1;
        assert!(parse(&broken).unwrap_err().to_string().contains("damaged"));
        assert!(parse(&LAUNCHER[..200]).is_err());
        assert!(parse(b"hello").is_err());
        assert!(parse(b"**TIFL**abc").unwrap_err().to_string().contains("OS file"));
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn list_names_keep_their_zero_byte() {
        assert_eq!(read_name(&[0x5D, 0, 0, 0, 0, 0, 0, 0], 1), vec![0x5D, 0]);
        assert_eq!(display_name(&[0x5D, 0]), "L1");
        assert_eq!(read_name(b"ABC\0\0\0\0\0", 5), b"ABC");
    }
}

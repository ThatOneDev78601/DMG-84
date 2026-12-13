//! TI's USB file-transfer protocol (DUSB), the one TI Connect CE speaks.
//!
//! Message layouts are the ones already proven on real TI-84 Plus CE hardware by
//! `pc/dusb_tool.py` and the project's first backup script.

use std::future::Future;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::tifile::Variable;
use crate::{Error, Result};

/// A pair of USB bulk endpoints.
pub trait Pipe: Send {
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<()>> + Send;
    /// Read one USB transfer. `Ok(None)` means nothing arrived before the timeout.
    fn read(&mut self, timeout: Duration) -> impl Future<Output = Result<Option<Vec<u8>>>> + Send;
}

const RAW_BUF_REQ: u8 = 1;
const RAW_BUF_ALLOC: u8 = 2;
const RAW_DATA: u8 = 3;
const RAW_DATA_LAST: u8 = 4;
const RAW_ACK: u8 = 5;
const ACK_BODY: [u8; 2] = [0xE0, 0x00];

const V_MODE_SET: u16 = 0x0001;
const V_MODE_ACK: u16 = 0x0012;
const V_PARAM_REQ: u16 = 0x0007;
const V_PARAM_DATA: u16 = 0x0008;
const V_DIR_REQ: u16 = 0x0009;
const V_VAR_HDR: u16 = 0x000A;
const V_RTS: u16 = 0x000B;
const V_VAR_REQ: u16 = 0x000C;
const V_VAR_CNTS: u16 = 0x000D;
const V_VAR_MODIFY: u16 = 0x0010;
const V_DATA_ACK: u16 = 0xAA00;
const V_DELAY_ACK: u16 = 0xBB00;
const V_EOT: u16 = 0xDD00;
const V_ERROR: u16 = 0xEE00;

const P_DEVICE_ID: u16 = 0x0005;
const P_FREE_RAM: u16 = 0x000E;
const P_FREE_ARCHIVE: u16 = 0x0011;
const P_OS_VERSION: u16 = 0x0052;
const P_BOOT_VERSION: u16 = 0x0053;
const P_PYTHON: u16 = 0x005D;

const A_SIZE: u16 = 1;
const A_TYPE: u16 = 2;
const A_ARCHIVED: u16 = 3;
const A_VERSION: u16 = 8;
// TI-OS uses a different ID for the type filter than VAR_HDR uses for type.
const VAR_TYPE_FILTER: u16 = 0x0011;

const REPLY: Duration = Duration::from_secs(10);
/// Writing to Archive can trigger a garbage collect that takes a minute or more.
const REPLY_STORE: Duration = Duration::from_secs(180);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub device_id: Option<String>,
    pub os: String,
    pub boot: String,
    pub python: bool,
    pub free_ram: u64,
    pub free_archive: Option<u64>,
}

/// A directory entry: what is on the calculator, without its contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: Vec<u8>,
    pub kind: u8,
    pub size: usize,
    pub archived: bool,
    pub version: u8,
    type_attr: Vec<u8>,
}

impl Entry {
    pub fn display_name(&self) -> String {
        crate::tifile::display_name(&self.name)
    }
}

pub struct Dusb<P: Pipe> {
    pipe: P,
    limit: usize,
}

fn protocol(msg: impl Into<String>) -> Error {
    Error::Transfer(msg.into())
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0, |n, &x| n << 8 | x as u64)
}

/// Bounds-checked big-endian reader for calculator replies.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.0.len() {
            return Err(protocol("the calculator sent a reply that was cut short"));
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn num(&mut self, n: usize) -> Result<usize> {
        Ok(be(self.take(n)?) as usize)
    }
}

impl<P: Pipe> Dusb<P> {
    pub async fn open(pipe: P) -> Result<Dusb<P>> {
        let mut d = Dusb { pipe, limit: 250 };
        d.raw_write(RAW_BUF_REQ, &250u32.to_be_bytes()).await?;
        // A previous program may have left unread packets behind; skip up to a few.
        for _ in 0..8 {
            let (kind, body) = d.raw_read(Duration::from_secs(4)).await?;
            if kind == RAW_BUF_ALLOC && body.len() >= 4 {
                d.limit = (be(&body[..4]) as usize).min(250);
                if d.limit <= 6 {
                    return Err(protocol("the calculator offered an unusable buffer size"));
                }
                let mode: Vec<u8> =
                    [3u16, 1, 0, 0, 2000].iter().flat_map(|n| n.to_be_bytes()).collect();
                d.send(V_MODE_SET, &mode).await?;
                d.recv(&[V_MODE_ACK], REPLY).await?;
                return Ok(d);
            }
        }
        Err(protocol("the calculator did not answer. Put it on the home screen and replug it"))
    }

    async fn raw_write(&mut self, kind: u8, body: &[u8]) -> Result<()> {
        let mut pkt = (body.len() as u32).to_be_bytes().to_vec();
        pkt.push(kind);
        pkt.extend_from_slice(body);
        let exact = pkt.len().is_multiple_of(64);
        self.pipe.write(&pkt).await?;
        if exact {
            self.pipe.write(&[]).await?;
        }
        Ok(())
    }

    async fn raw_read(&mut self, timeout: Duration) -> Result<(u8, Vec<u8>)> {
        loop {
            let data = self.pipe.read(timeout).await?.ok_or_else(|| {
                protocol("the calculator stopped responding. Put it on the home screen and replug it")
            })?;
            if data.is_empty() {
                continue;
            }
            if data.len() < 5 || be(&data[..4]) as usize != data.len() - 5 {
                return Err(protocol("the calculator sent a malformed packet"));
            }
            return Ok((data[4], data[5..].to_vec()));
        }
    }

    async fn send(&mut self, kind: u16, body: &[u8]) -> Result<()> {
        self.send_with(kind, body, &mut |_, _| {}).await
    }

    async fn send_with(
        &mut self,
        kind: u16,
        body: &[u8],
        progress: &mut (dyn FnMut(usize, usize) + Send),
    ) -> Result<()> {
        let mut pkt = (body.len() as u32).to_be_bytes().to_vec();
        pkt.extend_from_slice(&kind.to_be_bytes());
        pkt.extend_from_slice(body);
        let total = pkt.len();
        let mut sent = 0;
        while sent < total {
            let end = (sent + self.limit).min(total);
            let raw = if end == total { RAW_DATA_LAST } else { RAW_DATA };
            self.raw_write(raw, &pkt[sent..end]).await?;
            let (ack, ack_body) = self.raw_read(REPLY).await?;
            if ack != RAW_ACK || ack_body != ACK_BODY {
                return Err(protocol(format!("expected an acknowledgement, got packet type {ack}")));
            }
            sent = end;
            progress(sent, total);
        }
        Ok(())
    }

    /// Receive one message of an expected type, riding out "please wait" replies and
    /// end-of-transmission markers, which some OS versions add after a file and some do not.
    async fn recv(&mut self, expected: &[u16], timeout: Duration) -> Result<(u16, Vec<u8>)> {
        self.recv_with(expected, timeout, &mut |_, _| {}).await
    }

    async fn recv_with(
        &mut self,
        expected: &[u16],
        timeout: Duration,
        progress: &mut (dyn FnMut(usize, usize) + Send),
    ) -> Result<(u16, Vec<u8>)> {
        loop {
            let mut buf = Vec::new();
            loop {
                let (raw, body) = self.raw_read(timeout).await?;
                if raw != RAW_DATA && raw != RAW_DATA_LAST {
                    return Err(protocol(format!("unexpected packet type {raw}")));
                }
                buf.extend_from_slice(&body);
                self.raw_write(RAW_ACK, &ACK_BODY).await?;
                if buf.len() >= 4 {
                    progress(buf.len(), be(&buf[..4]) as usize + 6);
                }
                if raw == RAW_DATA_LAST {
                    break;
                }
            }
            if buf.len() < 6 || be(&buf[..4]) as usize != buf.len() - 6 {
                return Err(protocol("the calculator sent a malformed message"));
            }
            let kind = be(&buf[4..6]) as u16;
            let body = buf.split_off(6);
            match kind {
                k if expected.contains(&k) => return Ok((k, body)),
                V_DELAY_ACK | V_EOT => continue,
                V_ERROR => return Err(calculator_error(&body)),
                k => return Err(protocol(format!("unexpected reply {k:#06X}"))),
            }
        }
    }

    pub async fn info(&mut self) -> Result<Info> {
        let ids = [P_DEVICE_ID, P_FREE_RAM, P_FREE_ARCHIVE, P_OS_VERSION, P_BOOT_VERSION, P_PYTHON];
        let mut req = (ids.len() as u16).to_be_bytes().to_vec();
        ids.iter().for_each(|id| req.extend_from_slice(&id.to_be_bytes()));
        self.send(V_PARAM_REQ, &req).await?;
        let (_, body) = self.recv(&[V_PARAM_DATA], REPLY).await?;

        let mut c = Cursor(&body);
        let mut info = Info::default();
        for _ in 0..c.num(2)? {
            let id = c.num(2)? as u16;
            if c.num(1)? != 0 {
                continue;
            }
            let len = c.num(2)?;
            let val = c.take(len)?;
            let text = || String::from_utf8_lossy(val).trim_matches('\0').trim().to_string();
            match id {
                P_DEVICE_ID if val.iter().any(|&byte| byte != 0) => {
                    info.device_id = Some(format!("{:x}", Sha256::digest(val)));
                }
                P_FREE_RAM => info.free_ram = be(val),
                P_FREE_ARCHIVE if !val.is_empty() => info.free_archive = Some(be(val)),
                P_OS_VERSION => info.os = text(),
                P_BOOT_VERSION => info.boot = text(),
                P_PYTHON => info.python = be(val) != 0,
                _ => {}
            }
        }
        Ok(info)
    }

    pub async fn list(&mut self) -> Result<Vec<Entry>> {
        let mut req = 4u32.to_be_bytes().to_vec();
        for attr in [A_SIZE, A_TYPE, A_ARCHIVED, A_VERSION] {
            req.extend_from_slice(&attr.to_be_bytes());
        }
        req.extend_from_slice(&[0, 1, 0, 1, 0, 1, 1]);
        self.send(V_DIR_REQ, &req).await?;
        let mut out = Vec::new();
        loop {
            let (kind, body) = self.recv(&[V_VAR_HDR, V_EOT], REPLY).await?;
            if kind == V_EOT {
                return Ok(out);
            }
            out.push(parse_header(&body)?);
        }
    }

    pub async fn fetch(
        &mut self,
        entry: &Entry,
        progress: &mut (dyn FnMut(usize, usize) + Send),
    ) -> Result<Variable> {
        let mut req = vec![0, entry.name.len() as u8];
        req.extend_from_slice(&entry.name);
        req.extend_from_slice(&[0, 1, 0xFF, 0xFF, 0xFF, 0xFF]);
        for n in [3, A_ARCHIVED, A_VERSION, A_SIZE, 1, VAR_TYPE_FILTER, 4] {
            req.extend_from_slice(&n.to_be_bytes());
        }
        req.extend_from_slice(&entry.type_attr);
        req.extend_from_slice(&[0, 0]);
        self.send(V_VAR_REQ, &req).await?;
        let (_, hdr) = self.recv(&[V_VAR_HDR], REPLY).await?;
        let mut c = Cursor(&hdr);
        c.take(1)?;
        let n = c.num(1)?;
        if c.take(n)? != entry.name.as_slice() {
            return Err(protocol("the calculator sent a different file than the one requested"));
        }
        let (_, data) = self.recv_with(&[V_VAR_CNTS], REPLY, progress).await?;
        // Pick up the trailing end marker now if this OS sends one.
        self.drain_eot().await?;
        if data.len() != entry.size {
            return Err(protocol(format!(
                "{} arrived incomplete ({} of {} bytes)",
                entry.display_name(),
                data.len(),
                entry.size
            )));
        }
        Ok(Variable {
            name: entry.name.clone(),
            kind: entry.kind,
            version: entry.version,
            archived: entry.archived,
            data,
        })
    }

    async fn drain_eot(&mut self) -> Result<()> {
        if let Some(data) = self.pipe.read(Duration::from_millis(400)).await? {
            if data.len() >= 5 && matches!(data[4], RAW_DATA | RAW_DATA_LAST) {
                self.raw_write(RAW_ACK, &ACK_BODY).await?;
            }
        }
        Ok(())
    }

    pub async fn delete(&mut self, entry: &Entry) -> Result<()> {
        let mut req = vec![0, entry.name.len() as u8];
        req.extend_from_slice(&entry.name);
        req.extend_from_slice(&[0, 0, 1]); // name terminator and one source attribute
        req.extend_from_slice(&VAR_TYPE_FILTER.to_be_bytes());
        req.extend_from_slice(&[0, 4]);
        req.extend_from_slice(&entry.type_attr);
        // Honor file protection. An empty destination tells TI-OS to delete the variable.
        req.extend_from_slice(&[0, 0, 0, 0, 0]);
        self.send(V_VAR_MODIFY, &req).await?;
        self.recv(&[V_DATA_ACK], REPLY_STORE).await?;
        Ok(())
    }

    pub async fn store(
        &mut self,
        var: &Variable,
        archived: bool,
        progress: &mut (dyn FnMut(usize, usize) + Send),
    ) -> Result<()> {
        let mut rts = vec![0, var.name.len() as u8];
        rts.extend_from_slice(&var.name);
        rts.push(0);
        rts.extend_from_slice(&(var.data.len() as u32).to_be_bytes());
        rts.push(1); // replace silently, the way TI Connect does after you confirm
        let attrs: [(u16, &[u8]); 3] = [
            (A_TYPE, &[0xF0, 0x0F, 0x00, var.kind]),
            (A_ARCHIVED, &[archived as u8]),
            (A_VERSION, &[0, 0, 0, var.version]),
        ];
        rts.extend_from_slice(&(attrs.len() as u16).to_be_bytes());
        for (id, val) in attrs {
            rts.extend_from_slice(&id.to_be_bytes());
            rts.extend_from_slice(&(val.len() as u16).to_be_bytes());
            rts.extend_from_slice(val);
        }
        self.send(V_RTS, &rts).await?;
        self.recv(&[V_DATA_ACK], REPLY_STORE).await?;
        self.send_with(V_VAR_CNTS, &var.data, progress).await?;
        self.recv(&[V_DATA_ACK], REPLY_STORE).await?;
        self.send(V_EOT, &[]).await
    }
}

fn parse_header(body: &[u8]) -> Result<Entry> {
    let mut c = Cursor(body);
    c.take(1)?; // folder, always empty on this family
    let n = c.num(1)?;
    let name = c.take(n)?.to_vec();
    if n > 0 {
        c.take(1)?;
    }
    let mut e = Entry { name, kind: 0, size: 0, archived: false, version: 0, type_attr: vec![] };
    for _ in 0..c.num(2)? {
        let id = c.num(2)? as u16;
        if c.num(1)? != 0 {
            continue;
        }
        let len = c.num(2)?;
        let val = c.take(len)?;
        match id {
            A_SIZE => e.size = be(val) as usize,
            A_TYPE => {
                e.kind = *val.last().ok_or_else(|| protocol("a file has no type"))?;
                e.type_attr = val.to_vec();
            }
            A_ARCHIVED => e.archived = be(val) != 0,
            A_VERSION => e.version = val.last().copied().unwrap_or(0),
            _ => {}
        }
    }
    if e.type_attr.len() != 4 {
        return Err(protocol("a file on the calculator has an unreadable type"));
    }
    Ok(e)
}

fn calculator_error(body: &[u8]) -> Error {
    let code = body.get(..2).map(be).unwrap_or(0) as u16;
    // Meanings from libticalcs (dusb_cmd.cc `usb_errors` and error.cc).
    let why = match code {
        0x0004 | 0x000D | 0x000E => "the calculator does not accept that file name",
        0x0008 => "the calculator reported a transmission error. Try again",
        0x000C => "there is not enough room on the calculator",
        0x0011 => "the calculator is busy. Put it on the home screen and try again",
        0x0012 => "that file is locked on the calculator, so it cannot be replaced",
        0x001B => "that file is too large for the calculator",
        0x002B => "the calculator's battery is too low",
        _ => "the calculator reported an error",
    };
    protocol(format!("{why} (code {code:#06X})"))
}

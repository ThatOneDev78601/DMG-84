//! Finding calculators on USB and moving bytes to and from them.

use std::time::Duration;

use nusb::transfer::{Buffer, Bulk, ControlOut, ControlType, In, Out, Recipient, TransferError};
use nusb::{DeviceInfo, Endpoint, Interface};
use tokio::time::timeout;

use crate::cable::{LinkPort, PortEvent, Side};
use crate::dusb::Pipe;
use crate::frame::Frame;
use crate::{Error, Result};

const TI_VENDOR: u16 = 0x0451;
const TI_PRODUCTS: [u16; 2] = [0xE008, 0xE001];
const EP_IN: u8 = 0x81;
const EP_OUT: u8 = 0x02;
const LINK_PRODUCT: &str = "TIBoyLink";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// At the TI-OS home screen, ready for file transfers.
    Files,
    /// Inside TIBOYLNK with Link Cable connected.
    Link,
}

/// A calculator seen on USB.
#[derive(Clone)]
pub struct Found {
    /// Identifies the physical USB port, so it stays the same when the calculator
    /// switches between TI-OS and link mode.
    pub port: String,
    /// Changes on every replug or mode switch.
    pub session: String,
    pub mode: Mode,
    /// Windows only: the calculator has no usable USB driver yet.
    pub needs_driver: bool,
    device: Device,
}

#[derive(Clone)]
enum Device {
    Usb(Box<DeviceInfo>),
    #[cfg(any(test, feature = "sim"))]
    Demo(usize),
}

/// Where calculators come from.
#[derive(Clone)]
pub enum Source {
    Usb,
    #[cfg(any(test, feature = "sim"))]
    Demo(std::sync::Arc<crate::demo::World>),
}

impl Source {
    pub async fn scan(&self) -> Result<Vec<Found>> {
        match self {
            Source::Usb => scan_usb().await,
            #[cfg(any(test, feature = "sim"))]
            Source::Demo(world) => Ok(world
                .plugged_in()
                .into_iter()
                .map(|(n, mode)| Found {
                    port: format!("demo-{n}"),
                    session: format!("demo-{n}:{mode:?}"),
                    mode,
                    needs_driver: false,
                    device: Device::Demo(n),
                })
                .collect()),
        }
    }

    pub async fn open_files(&self, found: &Found) -> Result<AnyPipe> {
        match (&found.device, self) {
            (Device::Usb(info), _) => {
                let (iface, ep_in, ep_out) = claim(info).await?;
                Ok(AnyPipe::Usb(UsbPipe { _iface: iface, ep_in, ep_out }))
            }
            #[cfg(any(test, feature = "sim"))]
            (Device::Demo(n), Source::Demo(world)) => Ok(AnyPipe::Demo(world.open_files(*n))),
            #[cfg(any(test, feature = "sim"))]
            (Device::Demo(_), Source::Usb) => Err(Error::Usb("not a real calculator".into())),
        }
    }

    /// Connect to a calculator in link mode and tell it which side of the cable it is.
    pub async fn open_link(&self, found: &Found, side: Side) -> Result<LinkPort> {
        match (&found.device, self) {
            (Device::Usb(info), _) => open_link_usb(info, side).await,
            #[cfg(any(test, feature = "sim"))]
            (Device::Demo(n), Source::Demo(world)) => Ok(world.open_link(*n, side)),
            #[cfg(any(test, feature = "sim"))]
            (Device::Demo(_), Source::Usb) => Err(Error::Usb("not a real calculator".into())),
        }
    }
}

async fn scan_usb() -> Result<Vec<Found>> {
    let devices = nusb::list_devices().await.map_err(|e| Error::Usb(e.to_string()))?;
    let mut out: Vec<Found> = devices
        .filter(|d| d.vendor_id() == TI_VENDOR && TI_PRODUCTS.contains(&d.product_id()))
        .map(|info| {
            let chain: Vec<String> = info.port_chain().iter().map(u8::to_string).collect();
            let port = format!("{}-{}", info.bus_id(), chain.join("."));
            // The OS caches this string, so reading it never disturbs a TI-OS calculator.
            let link = info.product_string().is_some_and(|p| p.contains(LINK_PRODUCT));
            Found {
                session: format!("{port}@{}:{link}", info.device_address()),
                mode: if link { Mode::Link } else { Mode::Files },
                needs_driver: needs_driver(&info),
                port,
                device: Device::Usb(Box::new(info)),
            }
        })
        .collect();
    out.sort_by(|a, b| a.port.cmp(&b.port));
    Ok(out)
}

#[cfg(windows)]
fn needs_driver(info: &DeviceInfo) -> bool {
    !info.driver().is_some_and(|d| d.eq_ignore_ascii_case("winusb"))
}

#[cfg(not(windows))]
fn needs_driver(_: &DeviceInfo) -> bool {
    false
}

fn usb_error(e: nusb::Error) -> Error {
    use nusb::ErrorKind::*;
    Error::Usb(match e.kind() {
        Busy => "another program is using this calculator. Quit TI Connect CE and try again".into(),
        _ if cfg!(windows) && e.os_error() == Some(5) =>
            "Windows denied USB access (error 5). Close TI Connect CE or any other calculator app.".into(),
        PermissionDenied => "the computer would not allow access to this calculator".into(),
        Disconnected | NotFound => "the calculator was unplugged".into(),
        _ => format!("USB error: {e}"),
    })
}

fn transfer_error(e: TransferError) -> Error {
    Error::Usb(match e {
        TransferError::Disconnected => "the calculator was unplugged".into(),
        other => format!("USB transfer failed: {other}"),
    })
}

async fn claim(info: &DeviceInfo) -> Result<(Interface, Endpoint<Bulk, In>, Endpoint<Bulk, Out>)> {
    let device = info.open().await.map_err(usb_error)?;
    let iface = device.claim_interface(0).await.map_err(usb_error)?;
    let ep_in = iface.endpoint::<Bulk, In>(EP_IN).map_err(usb_error)?;
    let ep_out = iface.endpoint::<Bulk, Out>(EP_OUT).map_err(usb_error)?;
    Ok((iface, ep_in, ep_out))
}

/// Bulk endpoints of a calculator in TI-OS, for file transfers.
pub struct UsbPipe {
    _iface: Interface,
    ep_in: Endpoint<Bulk, In>,
    ep_out: Endpoint<Bulk, Out>,
}

pub enum AnyPipe {
    Usb(UsbPipe),
    #[cfg(any(test, feature = "sim"))]
    Demo(crate::sim::FileCalc),
}

impl Pipe for AnyPipe {
    async fn write(&mut self, data: &[u8]) -> Result<()> {
        match self {
            AnyPipe::Usb(p) => p.write(data).await,
            #[cfg(any(test, feature = "sim"))]
            AnyPipe::Demo(p) => p.write(data).await,
        }
    }
    async fn read(&mut self, wait: Duration) -> Result<Option<Vec<u8>>> {
        match self {
            AnyPipe::Usb(p) => p.read(wait).await,
            #[cfg(any(test, feature = "sim"))]
            AnyPipe::Demo(p) => p.read(wait).await,
        }
    }
}

impl Pipe for UsbPipe {
    async fn write(&mut self, data: &[u8]) -> Result<()> {
        self.ep_out.submit(Buffer::from(data.to_vec()));
        match timeout(Duration::from_secs(5), self.ep_out.next_complete()).await {
            Ok(done) => done.status.map_err(transfer_error),
            Err(_) => {
                self.ep_out.cancel_all();
                self.ep_out.next_complete().await;
                Err(Error::Usb(
                    "the calculator is not accepting data. Put it on the home screen and replug it".into(),
                ))
            }
        }
    }

    async fn read(&mut self, wait: Duration) -> Result<Option<Vec<u8>>> {
        // On a timeout the read stays queued, so a late packet is never lost.
        if self.ep_in.pending() == 0 {
            self.ep_in.submit(Buffer::new(4096));
        }
        match timeout(wait, self.ep_in.next_complete()).await {
            Ok(done) => {
                done.status.map_err(transfer_error)?;
                Ok(Some(done.buffer[..done.actual_len].to_vec()))
            }
            Err(_) => Ok(None),
        }
    }
}

async fn open_link_usb(info: &DeviceInfo, side: Side) -> Result<LinkPort> {
    let (iface, mut ep_in, mut ep_out) = claim(info).await?;
    iface
        .control_out(
            ControlOut {
                control_type: ControlType::Vendor,
                recipient: Recipient::Device,
                request: 0xFF,
                value: side.hint(),
                index: 0,
                data: &[],
            },
            Duration::from_millis(800),
        )
        .await
        .map_err(transfer_error)?;

    let (port, mut remote) = LinkPort::pair();
    tokio::spawn(async move {
        while ep_in.pending() < 4 {
            ep_in.submit(Buffer::new(64));
        }
        let reason = 'connected: loop {
            tokio::select! {
                biased;
                () = remote.events.closed() => break "closed".to_string(),
                done = ep_in.next_complete() => {
                    if let Err(e) = done.status {
                        break transfer_error(e).to_string();
                    }
                    for frame in Frame::parse_all(&done.buffer[..done.actual_len]) {
                        if remote.events.send(PortEvent::Frame(frame)).is_err() {
                            break 'connected "closed".to_string();
                        }
                    }
                    let mut again = done.buffer;
                    again.clear();
                    ep_in.submit(again);
                }
                frame = remote.frames.recv(), if ep_out.pending() == 0 => {
                    // The calculator handles one frame per transfer, so never batch them.
                    match frame {
                        Some(f) => ep_out.submit(Buffer::from(f.0.to_vec())),
                        None => break "closed".to_string(),
                    }
                }
                done = ep_out.next_complete(), if ep_out.pending() > 0 => {
                    if let Err(e) = done.status {
                        break transfer_error(e).to_string();
                    }
                }
            }
        };
        ep_in.cancel_all();
        ep_out.cancel_all();
        // Retire cancelled transfers and release the WinUSB handle before the
        // cable is marked closed and the engine tries to open it again.
        let _ = timeout(Duration::from_millis(750), async {
            tokio::join!(
                async { while ep_in.pending() > 0 { ep_in.next_complete().await; } },
                async { while ep_out.pending() > 0 { ep_out.next_complete().await; } },
            );
        }).await;
        drop(ep_in);
        drop(ep_out);
        drop(iface);
        let _ = remote.events.send(PortEvent::Closed(reason));
    });
    Ok(port)
}


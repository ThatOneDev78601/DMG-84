//! Everything DMG-84 does that is not user interface.

pub mod arq;
pub mod backup;
pub mod cable;
mod crystal_rom;
#[cfg(any(test, feature = "sim"))]
pub mod demo;
pub mod dusb;
pub mod engine;
pub mod frame;
pub mod online;
pub mod save;
#[cfg(any(test, feature = "sim"))]
pub mod sim;
pub mod tifile;
pub mod update;
pub mod usb;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    File(String),
    #[error("{0}")]
    Save(String),
    #[error("{0}")]
    Transfer(String),
    #[error("{0}")]
    Usb(String),
    #[error("{0}")]
    Online(String),
    #[error("{0}")]
    Other(String),
    #[error("could not read or write a file: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

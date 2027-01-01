//! The phone: addresses, the cookie, who may ask, and files. It listens on this computer only, and Tailscale brings the
//! phone there.
#![expect(clippy::todo, unused_variables, reason = "the server is still to be written")]

pub mod app;
pub mod pair;
pub mod push;

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use powercrew_core::crew::api::{Act, Ask, Done, FileKind, Kept, News, Subscription};
use powercrew_core::crew::{DeviceId, RequestId};
use tokio::sync::watch;

/// What the web asks of the crew. All of them come back at once and can wait for the disk, so they are called where that
/// harms nobody. An error is a trouble of the computer: the phone gets a 500 and tries again.
pub trait Crew: Send + Sync + 'static {
    /// The number of the last news. It changes when there are some.
    fn number(&self) -> watch::Receiver<u64>;
    /// `None`: this device was forgotten.
    fn news(&self, device: DeviceId, ask: &Ask) -> Result<Option<News>>;
    /// It is on the disk when this comes back. The same `once` gets the same answer.
    fn act(&self, device: DeviceId, act: Act) -> Result<Result<Done, Refusal>>;
    /// Keeps a picture. Its content was checked.
    fn keep(&self, kind: FileKind, bytes: &[u8]) -> Result<Kept>;
    fn file(&self, id: &str) -> Result<Option<(PathBuf, FileKind)>>;

    /// Whose cookie has this hash.
    fn device(&self, hash: &str) -> Result<Option<DeviceId>>;
    fn pair(&self, name: &str, hash: &str) -> Result<DeviceId>;
    /// `None` after the phone said that it is gone.
    fn subscribe(&self, device: DeviceId, subscription: Option<&Subscription>) -> Result<()>;
}

/// An act that was not done, with its status and a sentence for the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// 404: it is gone. 409: too late, or not now.
    pub status: u16,
    pub no: String,
}

/// Answers until the program ends. `address` is the only one that it answers to, such as
/// `https://mac.example.ts.net`. While Tailscale shows it to the whole world, it answers nobody.
pub async fn serve<C: Crew>(
    listener: TcpListener,
    address: String,
    codes: Arc<pair::Codes>,
    crew: Arc<C>,
) -> Result<()> {
    todo!()
}

/// The page of a request, for a notice.
pub fn page(address: &str, request: Option<RequestId>) -> String {
    match request {
        Some(request) => format!("{address}/#/r/{request}"),
        None => format!("{address}/#/mac"),
    }
}

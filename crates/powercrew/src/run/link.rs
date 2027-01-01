//! The open line between a running job and the service.

use std::io;
use std::time::Duration;

use powercrew_core::governor::Mode;
use powercrew_core::proto::{ToClient, ToService};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::timeout;

use crate::client::{Trouble, hello};
use crate::paths::Home;

/// How long a service that works takes at most for its first word.
pub const GREETING: Duration = Duration::from_secs(3);

pub struct Link {
    lines: Lines<BufReader<OwnedReadHalf>>,
    writer: OwnedWriteHalf,
}

impl Link {
    pub async fn open(home: &Home) -> Result<(Link, Mode), Trouble> {
        let path = home.socket().map_err(|error| Trouble::Failed(error.to_string()))?;
        let stream = timeout(GREETING, UnixStream::connect(path)).await;
        let stream = stream.map_err(|_| Trouble::Slow)?.map_err(|error| Trouble::from_connect(&error))?;
        let (reader, writer) = stream.into_split();
        let mut link = Link { lines: BufReader::new(reader).lines(), writer };
        link.send(&hello()).await.map_err(|error| Trouble::from_connect(&error))?;
        match timeout(GREETING, link.next()).await {
            Ok(Some(ToClient::Welcome { mode, .. })) => Ok((link, mode)),
            Ok(Some(ToClient::Failed { message })) => Err(Trouble::Failed(message)),
            Ok(Some(other)) => Err(Trouble::Failed(format!("unexpected greeting: {other:?}"))),
            Ok(None) => Err(Trouble::Away),
            Err(_) => Err(Trouble::Slow),
        }
    }

    pub async fn send(&mut self, message: &ToService) -> io::Result<()> {
        let mut line = serde_json::to_string(message)?;
        line.push('\n');
        self.writer.write_all(line.as_bytes()).await
    }

    /// The next thing the service says, or `None` when the line is cut. Safe to drop half way.
    pub async fn next(&mut self) -> Option<ToClient> {
        loop {
            let line = self.lines.next_line().await.ok()??;
            // A newer service may say things this version does not know.
            if let Ok(message) = serde_json::from_str(&line) {
                return Some(message);
            }
        }
    }
}

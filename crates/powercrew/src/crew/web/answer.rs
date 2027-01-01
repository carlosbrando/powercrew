//! Everything that goes out of the door: pages, answers and files, with the rules that the browser has to keep.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use http_body_util::channel::{Channel, Sender};
use http_body_util::{Either, Full};
use hyper::body::Bytes;
use hyper::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG,
    HeaderMap, HeaderName, IF_NONE_MATCH, RANGE, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use hyper::{Response, StatusCode};
use powercrew_core::crew::api::{FileKind, No};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;
use tokio::task::spawn_blocking;

pub type Answer = Response<Either<Full<Bytes>, Channel<Bytes, io::Error>>>;

/// What agents wrote can only ever be looked at, and no other page can show or read anything from here.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
    img-src 'self' blob:; media-src 'self' blob:; manifest-src 'self'; worker-src 'self'; base-uri 'none'; \
    form-action 'none'; frame-ancestors 'none'";
const CHUNK: u64 = 64 << 10;

fn answer(status: StatusCode, kind: &str, kept: &str, body: impl Into<Bytes>) -> Answer {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, kind)
        .header(CACHE_CONTROL, kept)
        .header(CONTENT_SECURITY_POLICY, POLICY)
        .header(X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(REFERRER_POLICY, "no-referrer")
        .header(HeaderName::from_static("cross-origin-resource-policy"), "same-origin")
        .body(Either::Left(Full::new(body.into())))
        .expect("all of these are plain texts")
}

pub fn json(status: StatusCode, value: &impl Serialize) -> Answer {
    let text = serde_json::to_vec(value).expect("it is made of texts and numbers");
    answer(status, "application/json", "no-store", text)
}

pub fn no(status: StatusCode, no: &str) -> Answer {
    json(status, &No { no: no.to_owned() })
}

/// A file of the page. The browser asks each time whether its copy is still good.
pub fn page(kind: &str, bytes: &'static [u8], asked: &HeaderMap) -> Answer {
    let tag = format!("\"{}\"", hex(&Sha256::digest(bytes)));
    let is_known = asked.get(IF_NONE_MATCH).is_some_and(|known| *known == *tag);
    let (status, body) = if is_known { (StatusCode::NOT_MODIFIED, &[][..]) } else { (StatusCode::OK, bytes) };
    let mut page = answer(status, kind, "no-cache", body);
    page.headers_mut().insert(ETAG, tag.parse().expect("it is made of digits"));
    page
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The part that was asked for, from the first byte to the one after the last.
#[derive(Debug, PartialEq, Eq)]
enum Part {
    All,
    Some(u64, u64),
    /// There is nothing there.
    Beyond,
}

/// Anything but one plain range gets the whole file, as the standard has it.
fn part(asked: &HeaderMap, size: u64) -> Part {
    let read = || {
        let (from, to) = asked.get(RANGE)?.to_str().ok()?.strip_prefix("bytes=")?.split_once('-')?;
        let number = |text: &str| text.bytes().all(|c| c.is_ascii_digit()).then(|| text.parse::<u64>().ok())?;
        Some(match (from, to) {
            ("", last) => (size.saturating_sub(number(last)?), size),
            (from, "") => (number(from)?, size),
            (from, to) => {
                let (from, to) = (number(from)?, number(to)?);
                (from <= to).then_some((from, size.min(to.saturating_add(1))))?
            }
        })
    };
    match read() {
        None => Part::All,
        Some((from, to)) if from < to => Part::Some(from, to),
        Some(_) => Part::Beyond,
    }
}

/// A picture, a film or a text. Its content never changes, so the phone keeps it. Has to be called where waiting for the
/// disk harms nobody.
pub fn file(path: &Path, kind: FileKind, asked: &HeaderMap, only_head: bool) -> io::Result<Answer> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let kind = match kind {
        FileKind::Jpeg => "image/jpeg",
        FileKind::Png => "image/png",
        FileKind::Mp4 => "video/mp4",
        FileKind::Text => "text/plain; charset=utf-8",
    };
    let (status, from, to, range) = match part(asked, size) {
        Part::All => (StatusCode::OK, 0, size, None),
        Part::Some(from, to) => {
            (StatusCode::PARTIAL_CONTENT, from, to, Some(format!("bytes {from}-{}/{size}", to - 1)))
        }
        Part::Beyond => (StatusCode::RANGE_NOT_SATISFIABLE, 0, 0, Some(format!("bytes */{size}"))),
    };
    let mut answer = answer(status, kind, "private, max-age=31536000, immutable", "");
    let headers = answer.headers_mut();
    headers.insert(ACCEPT_RANGES, "bytes".parse().expect("a plain word"));
    headers.insert(CONTENT_LENGTH, (to - from).into());
    if let Some(range) = range {
        headers.insert(CONTENT_RANGE, range.parse().expect("words and digits"));
    }
    if !only_head && to > from {
        file.seek(SeekFrom::Start(from))?;
        let (sender, body) = Channel::new(1);
        *answer.body_mut() = Either::Right(body);
        spawn_blocking(move || pour(file, to - from, sender));
    }
    Ok(answer)
}

/// A piece at a time, because a film is larger than what one answer may take of the memory.
fn pour(mut file: File, mut left: u64, mut sender: Sender<Bytes, io::Error>) {
    while left > 0 {
        let mut piece = vec![0; left.min(CHUNK) as usize];
        if let Err(error) = file.read_exact(&mut piece) {
            return sender.abort(error);
        }
        left -= piece.len() as u64;
        // The phone left.
        if Handle::current().block_on(sender.send_data(piece.into())).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_plain_range_counts() {
        let of = |range: &str, size| part(&HeaderMap::from_iter([(RANGE, range.parse().unwrap())]), size);
        assert_eq!(part(&HeaderMap::new(), 10), Part::All);
        for (range, expected) in [
            ("bytes=0-1", Part::Some(0, 2)),
            ("bytes=4-", Part::Some(4, 10)),
            ("bytes=-3", Part::Some(7, 10)),
            ("bytes=-30", Part::Some(0, 10)),
            ("bytes=9-99", Part::Some(9, 10)),
            ("bytes=0-18446744073709551615", Part::Some(0, 10)),
            ("bytes=10-", Part::Beyond),
            ("bytes=10-12", Part::Beyond),
            ("bytes=-0", Part::Beyond),
            ("bytes=3-2", Part::All),
            ("bytes=0-1,4-5", Part::All),
            ("bytes=+1-2", Part::All),
            ("bytes=99999999999999999999-", Part::All),
            ("bytes=-", Part::All),
            ("lines=0-1", Part::All),
        ] {
            assert_eq!(of(range, 10), expected, "{range}");
        }
        assert_eq!(of("bytes=0-", 0), Part::Beyond);
    }
}

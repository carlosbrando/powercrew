//! Notices: only the phone can read them, and only Powercrew can send them. RFC 8030 (sending), 8188 and 8291
//! (encryption) and 8292 (who sends).

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use powercrew_core::REPOSITORY;
use powercrew_core::crew::Moment;
use powercrew_core::crew::api::{Push, Subscription};
use ring::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
use ring::error::Unspecified;
use ring::hkdf::{HKDF_SHA256, KeyType, Prk, Salt};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::json;

const CURL: &str = "/usr/bin/curl";
/// How long the notice waits for a phone that is off, in seconds.
const KEPT: u32 = 24 * 3600;
/// The makers of phones refuse who proves itself anew more than once per hour, and a proof that is older than a day.
const PROOF_LASTS: Moment = 12 * 3600;
const PROOF_IS_USED: Moment = 10 * 3600;
/// What a screen shows is much shorter. With this, a notice always fits into the 4096 bytes that are sent.
const LONGEST_TITLE: usize = 100;
const LONGEST_BODY: usize = 400;
/// The size of the only part that there is.
const RECORD: u32 = 4096;

/// The pair of keys that says who sends.
pub struct Keys {
    pair: EcdsaKeyPair,
    /// What goes out at this moment. It is encrypted, and is written over by the next one.
    outgoing: PathBuf,
    curl: PathBuf,
    /// Proofs by who they are for, with their time. It also lets only one notice out at a time.
    proofs: Mutex<BTreeMap<String, (Moment, String)>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Yes,
    /// The phone is not there any more. Its subscription has to be forgotten.
    Gone,
    /// No network, or the other side has too much to do.
    Later,
}

impl Keys {
    /// Reads the file, or makes it, closed to other users.
    pub fn open(file: &Path) -> Result<Keys> {
        let random = SystemRandom::new();
        // `uninstall` knows this name as a copy that was cut short.
        let mut outgoing = file.as_os_str().to_owned();
        outgoing.push(".0.tmp");
        let outgoing = PathBuf::from(outgoing);
        let secret = match fs::read(file) {
            Ok(secret) => secret,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let secret = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random)
                    .map_err(|_| anyhow!("cannot make the key of the notices"))?;
                write_closed(&outgoing, secret.as_ref())
                    .and_then(|()| fs::rename(&outgoing, file))
                    .context("cannot write push.key")?;
                secret.as_ref().to_vec()
            }
            Err(error) => return Err(error).context("cannot read push.key"),
        };
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &secret, &random)
            .map_err(|_| anyhow!("push.key is damaged. Without it a new one is made, and each phone asks again"))?;
        Ok(Keys { pair, outgoing, curl: CURL.into(), proofs: Mutex::default() })
    }

    /// For the browser: `App::key`.
    pub fn public(&self) -> String {
        BASE64.encode(self.pair.public_key())
    }

    /// Encrypts and sends. Only the known hosts of phones and browsers are ever called.
    pub fn send(&self, to: &Subscription, push: &Push, now: Moment) -> Sent {
        let (Some(origin), Some(notice)) = (origin(&to.endpoint), encrypt(to, &short(push))) else {
            return Sent::Gone;
        };
        let mut proofs = self.proofs.lock().expect("nobody panics while holding it");
        let mut sent = || {
            let proof = self.proof(&mut proofs, origin, now).ok()?;
            write_closed(&self.outgoing, &notice).ok()?;
            self.call(&to.endpoint, &proof).ok()
        };
        let sent = sent();
        let _ = fs::remove_file(&self.outgoing);
        match sent {
            Some(200..=299) => Sent::Yes,
            Some(404 | 410) => Sent::Gone,
            _ => Sent::Later,
        }
    }

    /// The header that says who sends.
    fn proof(
        &self,
        proofs: &mut BTreeMap<String, (Moment, String)>,
        origin: &str,
        now: Moment,
    ) -> Result<String, Unspecified> {
        if let Some((made, proof)) = proofs.get(origin)
            && (0..PROOF_IS_USED).contains(&(now - made))
        {
            return Ok(proof.clone());
        }
        let owner = format!("https://github.com/{REPOSITORY}");
        let claims = json!({"aud": origin, "exp": now + PROOF_LASTS, "sub": owner}).to_string();
        let text = format!("{}.{}", BASE64.encode(r#"{"typ":"JWT","alg":"ES256"}"#), BASE64.encode(claims));
        let signature = BASE64.encode(self.pair.sign(&SystemRandom::new(), text.as_bytes())?);
        let proof = format!("vapid t={text}.{signature}, k={}", self.public());
        proofs.insert(origin.to_owned(), (now, proof.clone()));
        Ok(proof)
    }

    /// The status of the answer. Address and proof go through a pipe, because other users can see the arguments.
    fn call(&self, endpoint: &str, proof: &str) -> Result<u16> {
        let mut body = std::ffi::OsString::from("@");
        body.push(&self.outgoing);
        let mut curl = Command::new(&self.curl)
            .args(["--disable", "--silent", "--globoff", "--proto", "=https", "--tlsv1.2", "--max-time", "20"])
            .args(["--output", "/dev/null", "--write-out", "%{http_code}", "--config", "-", "--data-binary"])
            .arg(body)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let config = format!(
            "url = \"{endpoint}\"\nheader = \"Authorization: {proof}\"\nheader = \"TTL: {KEPT}\"\n\
             header = \"Urgency: high\"\nheader = \"Content-Encoding: aes128gcm\"\n\
             header = \"Content-Type: application/octet-stream\"\n"
        );
        // Whoever does not read it does not answer either.
        let _ = curl.stdin.take().context("a pipe")?.write_all(config.as_bytes());
        let said = curl.wait_with_output()?;
        Ok(String::from_utf8_lossy(&said.stdout).trim().parse()?)
    }
}

fn write_closed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let _ = fs::remove_file(path);
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Whom to call, when it is somebody that brings notices to phones and browsers. The phone says the address, so it could
/// be that of any other computer, and hold orders for `curl`.
pub fn origin(endpoint: &str) -> Option<&str> {
    const KNOWN: [&str; 2] = ["fcm.googleapis.com", "updates.push.services.mozilla.com"];
    let (host, path) = endpoint.strip_prefix("https://")?.split_once('/')?;
    let is_known = super::tailscale::is_host(host) && (KNOWN.contains(&host) || host.ends_with(".push.apple.com"));
    let is_plain = path.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._~:/?=&%+,;@".contains(&c));
    (is_known && is_plain).then(|| &endpoint[.."https://".len() + host.len()])
}

fn short(push: &Push) -> Vec<u8> {
    let mut push = push.clone();
    push.notification.title = push.notification.title.chars().take(LONGEST_TITLE).collect();
    push.notification.body = push.notification.body.chars().take(LONGEST_BODY).collect();
    serde_json::to_vec(&push).expect("it is made of texts and numbers")
}

/// `None` when the keys of the phone are none.
fn encrypt(to: &Subscription, text: &[u8]) -> Option<Vec<u8>> {
    let random = SystemRandom::new();
    // Some browsers write the padding, and some do not.
    let read = |text: &str| BASE64.decode(text.trim_end_matches('=')).ok();
    let (phone, auth) = (read(&to.keys.p256dh)?, read(&to.keys.auth)?);
    let secret = EphemeralPrivateKey::generate(&ECDH_P256, &random).ok()?;
    let ours = secret.compute_public_key().ok()?;
    let mut salt = [0; 16];
    random.fill(&mut salt).ok()?;
    let phone = UnparsedPublicKey::new(&ECDH_P256, phone);
    let lock = |shared: &[u8]| lock(shared, phone.bytes(), ours.as_ref(), &auth, salt, text);
    agree_ephemeral(secret, &phone, lock).ok()?.ok()
}

/// The whole body of the message: salt, size, our key, and the locked text.
fn lock(
    shared: &[u8],
    phone: &[u8],
    ours: &[u8],
    auth: &[u8],
    salt: [u8; 16],
    text: &[u8],
) -> Result<Vec<u8>, Unspecified> {
    let both = Salt::new(HKDF_SHA256, auth).extract(shared);
    let key = derive::<32>(&both, &[b"WebPush: info\0", phone, ours])?;
    let (key, nonce) = message_keys(&key, &salt)?;
    let mut locked = [text, &[2]].concat();
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut locked)?;
    Ok([&salt[..], &RECORD.to_be_bytes(), &[ours.len() as u8], ours, &locked].concat())
}

fn message_keys(key: &[u8], salt: &[u8]) -> Result<(LessSafeKey, Nonce), Unspecified> {
    let key = Salt::new(HKDF_SHA256, salt).extract(key);
    let nonce = Nonce::assume_unique_for_key(derive(&key, &[b"Content-Encoding: nonce\0"])?);
    let key = derive::<16>(&key, &[b"Content-Encoding: aes128gcm\0"])?;
    Ok((LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key)?), nonce))
}

fn derive<const SIZE: usize>(from: &Prk, info: &[&[u8]]) -> Result<[u8; SIZE], Unspecified> {
    struct Size(usize);
    impl KeyType for Size {
        fn len(&self) -> usize {
            self.0
        }
    }
    let mut key = [0; SIZE];
    from.expand(info, Size(SIZE))?.fill(&mut key)?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use powercrew_core::crew::api::SubscriptionKeys;
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey as Signer};
    use serde_json::Value;

    use super::super::tests::stand_in;
    use super::*;

    fn bytes(text: &str) -> Vec<u8> {
        BASE64.decode(text).unwrap()
    }

    #[test]
    fn the_example_of_rfc_8291_comes_out() {
        let body = lock(
            &bytes("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs"),
            &bytes("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"),
            &bytes("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"),
            &bytes("BTBZMqHH6r4Tts7J_aSIgg"),
            bytes("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap(),
            b"When I grow up, I want to be a watermelon",
        );
        let expected = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6Tlz\
                        AC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";
        assert_eq!(BASE64.encode(body.unwrap()), expected);
    }

    /// Opens what was sent, as the phone does.
    fn unlock(phone: EphemeralPrivateKey, auth: &[u8], body: &[u8]) -> Vec<u8> {
        let (salt, rest) = body.split_at(16);
        assert_eq!(rest[..5], [0, 0, 16, 0, 65]);
        let (theirs, locked) = rest[5..].split_at(65);
        let public = phone.compute_public_key().unwrap();
        agree_ephemeral(phone, &UnparsedPublicKey::new(&ECDH_P256, theirs), |shared| {
            let both = Salt::new(HKDF_SHA256, auth).extract(shared);
            let key = derive::<32>(&both, &[b"WebPush: info\0", public.as_ref(), theirs]).unwrap();
            let (key, nonce) = message_keys(&key, salt).unwrap();
            let mut text = locked.to_vec();
            let text = key.open_in_place(nonce, Aad::empty(), &mut text).unwrap();
            text.strip_suffix(&[2]).unwrap().to_vec()
        })
        .unwrap()
    }

    /// A `curl` that keeps what it was given and answers with this.
    fn keys(place: &Path, answer: &str) -> Keys {
        let curl = place.join("curl");
        let here = place.display();
        let script = format!(
            "echo \"$*\" >{here}/args\ncat >{here}/config\nfor body; do :; done\ncat \"${{body#@}}\" >{here}/body\n{answer}"
        );
        stand_in(&curl, &script);
        Keys { curl, ..Keys::open(&place.join("push.key")).unwrap() }
    }

    fn push() -> Push {
        serde_json::from_str(include_str!("../../../tests/http/push.json")).unwrap()
    }

    fn phone(auth: &[u8]) -> (EphemeralPrivateKey, Subscription) {
        let secret = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).unwrap();
        let p256dh = BASE64.encode(secret.compute_public_key().unwrap());
        let keys = SubscriptionKeys { p256dh, auth: BASE64.encode(auth) };
        (secret, Subscription { endpoint: "https://web.push.apple.com/made-up".into(), keys })
    }

    #[test]
    fn the_phone_reads_what_was_sent_and_apple_can_tell_who_sent_it() {
        let place = tempfile::tempdir().unwrap();
        let keys = keys(place.path(), "echo 201");
        let (secret, to) = phone(&[7; 16]);
        let now = 1_798_770_000;
        assert_eq!(keys.send(&to, &push(), now), Sent::Yes);
        let read = |name: &str| fs::read_to_string(place.path().join(name)).unwrap();
        let text = unlock(secret, &[7; 16], &fs::read(place.path().join("body")).unwrap());
        assert_eq!(serde_json::from_slice::<Push>(&text).unwrap(), push());

        let config = read("config");
        assert!(config.contains("url = \"https://web.push.apple.com/made-up\"\n") && config.contains("TTL: 86400"));
        let proof = config.split_once("vapid t=").unwrap().1.split_once('"').unwrap().0;
        let (token, key) = proof.split_once(", k=").unwrap();
        assert_eq!(key, keys.public());
        let (signed, signature) = token.rsplit_once('.').unwrap();
        let signer = Signer::new(&ECDSA_P256_SHA256_FIXED, bytes(key));
        signer.verify(signed.as_bytes(), &bytes(signature)).unwrap();
        let claims: Value = serde_json::from_slice(&bytes(signed.split_once('.').unwrap().1)).unwrap();
        assert_eq!(
            (&claims["aud"], claims["exp"].as_i64()),
            (&"https://web.push.apple.com".into(), Some(now + 43_200))
        );

        let arguments = read("args");
        assert!(
            !arguments.contains("made-up") && !arguments.contains("vapid"),
            "other users can see them: {arguments}"
        );
        assert!(!keys.outgoing.exists());

        for (later, is_the_same) in [(3_599, true), (35_999, true), (36_000, false), (-1, false)] {
            keys.send(&to, &push(), now);
            let before = read("config");
            keys.send(&to, &push(), now + later);
            assert_eq!(read("config") == before, is_the_same, "{later}");
            keys.proofs.lock().unwrap().clear();
        }
    }

    #[test]
    fn a_long_notice_is_cut_and_still_fits() {
        let mut long = push();
        long.notification.title = "\u{1}".repeat(5_000);
        long.notification.body = "🚣".repeat(5_000);
        let (secret, to) = phone(&[7; 16]);
        let body = encrypt(&to, &short(&long)).unwrap();
        assert!(body.len() <= 4096, "{}", body.len());
        let read: Push = serde_json::from_slice(&unlock(secret, &[7; 16], &body)).unwrap();
        assert_eq!(read.notification.body, "🚣".repeat(LONGEST_BODY));
    }

    #[test]
    fn the_answer_says_what_to_do_with_the_phone() {
        let place = tempfile::tempdir().unwrap();
        let (_, to) = phone(&[7; 16]);
        for (answer, sent) in [
            ("echo 410", Sent::Gone),
            ("echo 404", Sent::Gone),
            ("echo 429", Sent::Later),
            ("echo 503", Sent::Later),
            ("echo 000; exit 6", Sent::Later),
            ("exit 1", Sent::Later),
        ] {
            assert_eq!(keys(place.path(), answer).send(&to, &push(), 0), sent, "{answer}");
        }
        let nobody = Keys { curl: "/no/such/curl".into(), ..keys(place.path(), "") };
        assert_eq!(nobody.send(&to, &push(), 0), Sent::Later);
    }

    #[test]
    fn nobody_else_is_ever_called() {
        for good in ["https://web.push.apple.com/Q1-x_y", "https://fcm.googleapis.com/fcm/send/a:b-c"] {
            assert!(origin(good).is_some(), "{good}");
        }
        for bad in [
            "http://web.push.apple.com/a",
            "https://push.apple.com.example.com/a",
            "https://example.com/.push.apple.com/a",
            "https://evilpush.apple.com/a",
            "https://web.push.apple.com:8080/a",
            "https://a@web.push.apple.com/a",
            "https://example.com#.push.apple.com/a",
            "https://127.0.0.1/a",
            "https://web.push.apple.com",
            "https://web.push.apple.com/a\"\noutput = \"/tmp/made-up",
            "https://web.push.apple.com/a\\",
        ] {
            assert_eq!(origin(bad), None, "{bad}");
        }
        let place = tempfile::tempdir().unwrap();
        let keys = keys(place.path(), "echo 201");
        fs::remove_file(place.path().join("args")).unwrap();
        let (_, mut to) = phone(&[7; 16]);
        to.keys.p256dh = "BMadeUpKey".into();
        assert_eq!(keys.send(&to, &push(), 0), Sent::Gone, "nobody could read it");
        to.endpoint = "https://127.0.0.1/a".into();
        assert_eq!(keys.send(&to, &push(), 0), Sent::Gone);
        assert!(!place.path().join("args").exists());
    }

    #[test]
    fn the_key_is_made_once_and_closed_to_others() {
        let place = tempfile::tempdir().unwrap();
        let file = place.path().join("push.key");
        fs::write(place.path().join("push.key.0.tmp"), "half of a k").unwrap();
        let public = Keys::open(&file).unwrap().public();
        assert_eq!(bytes(&public).len(), 65);
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(Keys::open(&file).unwrap().public(), public);
        assert_eq!(fs::read_dir(place.path()).unwrap().count(), 1);
        fs::write(&file, "damaged").unwrap();
        assert!(Keys::open(&file).is_err());
    }
}

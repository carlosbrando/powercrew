//! One more phone: a code that works once, and `powercrew phone`, which shows it.
#![expect(clippy::todo, unused_variables, reason = "the codes are still to be written")]

use anyhow::Result;

use crate::paths::Home;
use crate::text::Lang;

/// The code that counts at this moment, if there is one. It lives for ten minutes, for one phone and for five tries, and
/// is never written down.
#[derive(Default)]
pub struct Codes {}

impl Codes {
    /// Makes one and forgets the one from before.
    pub fn new_code(&self) -> String {
        todo!()
    }

    /// Whether this is the code. Uses up a try, or the code.
    pub fn take(&self, code: &str) -> bool {
        todo!()
    }
}

/// `powercrew phone`: looks at Tailscale, says that the name of this computer becomes public and waits for a yes, opens the
/// way for the phone, writes the address to the settings and shows the QR code.
pub fn phone(home: &Home, lang: Lang) -> Result<i32> {
    todo!()
}

/// Closes the way again, for `powercrew service stop` and `powercrew uninstall`. Without one, it does nothing.
pub fn close(home: &Home) -> Result<()> {
    todo!()
}

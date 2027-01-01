//! What the owner types once: a project, an account, the work of another program. Each of them prepares what takes long and
//! then tells the service, which is the only one that writes to `crew.db`.
#![expect(clippy::todo, unused_variables, reason = "the commands are still to be written")]

use std::path::{Path, PathBuf};

use anyhow::Result;
use powercrew_core::crew::Brand;

use crate::paths::Home;
use crate::text::Lang;

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum BrandArg {
    Claude,
    Codex,
}

impl From<BrandArg> for Brand {
    fn from(brand: BrandArg) -> Brand {
        match brand {
            BrandArg::Claude => Brand::Claude,
            BrandArg::Codex => Brand::Codex,
        }
    }
}

/// Makes the clone of the crew, looks whether main can be pushed to, and adds the project.
pub fn add_project(home: &Home, lang: Lang, folder: &Path) -> Result<i32> {
    todo!()
}

/// Reads the recipe in this folder, lists its steps and runs none.
pub fn check_project(lang: Lang, folder: &Path) -> Result<i32> {
    todo!()
}

/// Without a name, it is the login that the program uses by itself. Otherwise it opens the official sign-in here.
pub fn add_account(home: &Home, lang: Lang, brand: Brand, name: Option<&str>, share: bool) -> Result<i32> {
    todo!()
}

/// Signs in again.
pub fn sign_in(home: &Home, lang: Lang, brand: Brand, name: Option<&str>) -> Result<i32> {
    todo!()
}

pub struct Taken {
    pub folder: PathBuf,
    pub pull: Option<u64>,
    pub says: String,
}

/// Takes over what another program began.
pub fn take(home: &Home, lang: Lang, taken: &Taken) -> Result<i32> {
    todo!()
}

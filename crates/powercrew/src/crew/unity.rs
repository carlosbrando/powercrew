//! `powercrew unity`: an open Editor that is proven to have the version that is asked for. It knows nothing of the crew.
#![expect(clippy::todo, unused_variables, reason = "the Editor is still to be asked")]

use std::path::PathBuf;

use anyhow::Result;

/// The exit codes: fine, the change is wrong, the computer is wrong, and a window of Unity waits for a click.
pub const WRONG: i32 = 1;
pub const MACHINE: i32 = crate::run::NOT_NOW;
pub const CLICK: i32 = 18;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Open the Editor if there is none, compile, and prove that it has this version
    Ready(Ready),
    /// Do the same and run tests. Without any test, it fails
    Test(Test),
}

#[derive(clap::Args)]
pub struct Ready {
    /// The folder of the project
    #[arg(long)]
    pub project: PathBuf,
    /// The git tree that is in the folder
    #[arg(long)]
    pub version: String,
    /// Close the Editor first
    #[arg(long)]
    pub reopen: bool,
    /// Leave no Editor open: each run has its own
    #[arg(long)]
    pub cold: bool,
}

#[derive(clap::Args)]
pub struct Test {
    #[command(flatten)]
    pub ready: Ready,
    /// A file with the names of the tests, one per line. Without it, all of them
    #[arg(long)]
    pub tests: Option<PathBuf>,
    /// A category that does not run. Can be repeated
    #[arg(long)]
    pub skip: Vec<String>,
    /// Where `tests.json` goes
    #[arg(long)]
    pub out: PathBuf,
    /// PlayMode or EditMode
    #[arg(long, default_value = "PlayMode")]
    pub mode: String,
}

/// Says what is wrong on standard error, in English, because an agent reads it.
pub fn command(command: Command) -> Result<i32> {
    todo!()
}

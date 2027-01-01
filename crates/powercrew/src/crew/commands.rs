//! The commands of the crew. Each of them only leads to the part that does the work.

use std::path::PathBuf;

use anyhow::Result;
use clap::Subcommand;

use super::setup::{self, BrandArg, Taken};
use super::web::pair;
use super::{mcp, steps, unity};
use crate::paths::Home;
use crate::text::Lang;

#[derive(Subcommand)]
pub enum Command {
    /// Projects that the crew works on
    #[command(subcommand)]
    Project(ProjectCommand),
    /// Accounts of Claude Code and Codex that the crew may use
    #[command(subcommand)]
    Account(AccountCommand),
    /// Show a code for one more phone
    Phone,
    /// Go on with the work that another program left in a folder
    Take {
        #[arg(long)]
        folder: PathBuf,
        /// The number of its pull request
        #[arg(long)]
        pull: Option<u64>,
        /// What is missing, in your words
        #[arg(long)]
        says: String,
    },
    /// An open Editor with the right version, for scripts and for the crew
    #[command(subcommand)]
    Unity(unity::Command),
    /// The tools that an agent of the crew sees
    #[command(hide = true)]
    Mcp,
    /// Runs one step that the service wrote down
    #[command(hide = true)]
    Step { file: PathBuf },
}

#[derive(Subcommand)]
pub enum ProjectCommand {
    /// Add the project in this folder
    Add { folder: PathBuf },
    /// Read its powercrew.toml, list its steps and run none
    Check {
        #[arg(default_value = ".")]
        folder: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum AccountCommand {
    /// Use the login that is there, or give a name and sign in to one more
    Add {
        brand: BrandArg,
        name: Option<String>,
        /// Let requests move to it from another account of the same brand without asking
        #[arg(long)]
        share: bool,
    },
    /// Sign in again
    Login { brand: BrandArg, name: Option<String> },
}

impl Command {
    /// Whether it changes what belongs to the person who types it.
    pub fn is_for_the_owner(&self) -> bool {
        matches!(
            self,
            Command::Project(ProjectCommand::Add { .. }) | Command::Account(_) | Command::Phone | Command::Take { .. }
        )
    }
}

pub fn command(home: &Home, lang: Lang, command: Command) -> Result<i32> {
    match command {
        Command::Project(ProjectCommand::Add { folder }) => setup::add_project(home, lang, &folder),
        Command::Project(ProjectCommand::Check { folder }) => setup::check_project(lang, &folder),
        Command::Account(AccountCommand::Add { brand, name, share }) => {
            setup::add_account(home, lang, brand.into(), name.as_deref(), share)
        }
        Command::Account(AccountCommand::Login { brand, name }) => {
            setup::sign_in(home, lang, brand.into(), name.as_deref())
        }
        Command::Phone => pair::phone(home, lang),
        Command::Take { folder, pull, says } => setup::take(home, lang, &Taken { folder, pull, says }),
        Command::Unity(command) => unity::command(command),
        Command::Mcp => mcp::serve(home),
        Command::Step { file } => steps::carry_out(home, &file),
    }
}

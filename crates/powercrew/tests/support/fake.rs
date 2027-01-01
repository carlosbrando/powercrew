//! Stands in for Unity, Claude and other programs in the tests. Copied under another name, it runs the script that is
//! next to it (`claude` runs `claude.sh`) and exits with its code, so the process has the name that matters.

use std::os::unix::process::ExitStatusExt;
use std::process::{Command, exit};

fn main() {
    let me = std::env::current_exe().and_then(std::fs::canonicalize).expect("it has a path");
    let mut args = std::env::args_os();
    let status = Command::new("/bin/sh").arg(me.with_extension("sh")).args(args.by_ref().skip(1)).status();
    let status = status.expect("there is a shell");
    exit(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
}

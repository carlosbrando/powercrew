//! `powercrew mcp`: the tools that an agent sees. It runs in the folder of the request, which is how the service knows who
//! is asking, and only passes calls on.
#![expect(clippy::todo, unused_variables, reason = "the protocol is still to be written")]

use anyhow::Result;

use crate::paths::Home;

/// Answers on standard output until standard input is closed. The tools are those of the role that the service names. When
/// the service is away, each call waits for it for a moment and then says so.
pub fn serve(home: &Home) -> Result<i32> {
    todo!()
}

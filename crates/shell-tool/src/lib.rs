//! The `bash` tool. Commands run through [`otto_sandbox`]; only an explicit
//! `off` sandbox mode runs them unsandboxed.

pub mod bash;
mod bash_output;

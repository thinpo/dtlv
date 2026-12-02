//! elle — a Rust reimplementation of the kdb+/q-dialect runtime core.
//!
//! See `elle/docs/elle_requirements_spec_en.md` in the parent repository for
//! the requirement identifiers referenced throughout the source.

pub mod error;
pub mod value;
pub mod ast;
pub mod lexer;
pub mod parser;
pub mod format;
pub mod json;
pub mod memory;
pub mod qlib;
pub mod eval;
pub mod cli;

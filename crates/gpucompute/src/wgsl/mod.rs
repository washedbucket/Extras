//! WGSL front end: text to a typed module (`ir`). `compile` is the entry point; `spirv` turns the result into SPIR-V
//! and `interp` runs it on the processor.

pub mod ast;
pub mod cgen;
pub mod fold;
pub mod ir;
pub mod lex;
pub mod parse;
pub mod sema;
pub mod spirv;

use std::fmt;

#[derive(Clone, Debug)]
pub struct Error {
    pub line: u32,
    pub msg: String,
}

impl Error {
    pub fn new(line: u32, msg: impl Into<String>) -> Error {
        Error { line, msg: msg.into() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WGSL error at line {}: {}", self.line, self.msg)
    }
}

impl std::error::Error for Error {}

/// Parses and checks a WGSL module.
pub fn compile(source: &str) -> Result<ir::Module, Error> {
    let tokens = lex::lex(source)?;
    let decls = parse::parse(tokens)?;
    sema::check(&decls)
}

//! Strict external parameter protocols and their adapters.

#[cfg(feature = "aip160")]
pub mod aip160;
pub(crate) mod parser;
pub(crate) mod raw;
mod rpc;
#[cfg(feature = "rsql")]
pub mod rsql;

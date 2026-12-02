//! FlyBase MCP server library. The binary in main.rs is a thin wrapper.
pub mod backends;
pub mod config;
pub mod error;
pub mod limits;
pub mod migrate;
pub mod output;
pub mod report;
pub mod server;
pub mod telemetry;
pub mod tools;

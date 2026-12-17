// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! VersionLoom: one GitHub release per group of Minecraft versions that share the same build.

pub mod adapt;
pub mod announce;
pub mod build;
pub mod classfile;
pub mod cli;
pub mod compat;
pub mod config;
pub mod error;
pub mod github;
pub mod group;
pub mod init;
pub mod jars;
pub mod labs;
pub mod labs_fabric;
pub mod model;
pub mod notes;
pub mod plan;
pub mod preprocess;
pub mod platforms;
pub mod publish;
pub mod sources;
pub mod smoke;
pub mod stores;
pub mod table;
pub mod time;
pub mod upload;
pub mod versions;

pub use error::{Error, Result};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

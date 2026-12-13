//! Plico 归档引擎核心。
//!
//! 这一层不依赖 Tauri，也不碰界面：GUI 与 `plic` 命令行共用同一套
//! 格式探测、条目模型与读取接口。

pub mod detect;
pub mod entry;
pub mod error;
pub mod extract;
pub mod meta;
pub mod reader;
pub mod space;

pub use detect::{detect, Format};
pub use entry::Entry;
pub use error::{sanitize_entry_path, PlicoError, Result};
pub use meta::{apply as apply_metadata, DirStamps};
pub use extract::{
    resolve_target, unique_path, write_entry_stream, ConflictAsk, ConflictPolicy, ExtractOptions,
    ExtractReport, Progress,
};
pub use reader::{ArchiveInfo, ArchiveReader};
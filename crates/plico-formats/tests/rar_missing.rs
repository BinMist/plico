//! 「本机没有 rar」时的报错文案。
//!
//! 单独一个测试程序：它要改进程级的 `PLICO_RAR_CLI`，和 `rar_write.rs` 那些
//! 用例放在同一个进程里会互相干扰（并行线程共享环境变量）。

use std::fs;

use plico_formats::{create, CreateOptions, OutputFormat};

fn noop(_: plico_core::Progress) {}

#[test]
fn missing_rar_cli_gives_actionable_error() {
    // 明确把可执行文件指到不存在的位置，验证文案而不是「找不到格式」
    std::env::set_var("PLICO_RAR_CLI", "/nonexistent/rar");
    let dir = std::env::temp_dir().join(format!("plico-rar-missing-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("docs")).unwrap();
    fs::write(dir.join("docs/a.txt"), b"x").unwrap();
    let archive = dir.join("x.rar");
    let err = create(
        &archive,
        &[dir.join("docs")],
        &CreateOptions { format: OutputFormat::Rar, ..CreateOptions::default() },
        &mut noop,
        &|| false,
    )
    .unwrap_err();
    let text = format!("{err}");
    assert!(text.contains("rar"), "错误里要说清装什么：{text}");
    assert!(text.contains("brew") || text.contains("rarlab"), "{text}");
    std::env::remove_var("PLICO_RAR_CLI");
}
//! P13：分卷命名识别（四种叫法都要能拼回原包）。

use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p13-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// RAR 分卷走「首卷交给 7zz」，materialize 只还原路径、不拼字节。
fn head(dir: &PathBuf, name: &str) -> PathBuf {
    plico_formats::materialize(&dir.join(name)).unwrap()
}

fn joined(dir: &PathBuf, name: &str) -> Vec<u8> {
    let path = dir.join(name);
    let merged = plico_formats::materialize(&path).unwrap();
    let bytes = fs::read(&merged).unwrap();
    // 拼接产物落在临时目录，测完清掉，别把 /tmp 堆满
    let _ = fs::remove_file(&merged);
    bytes
}

#[test]
fn dot_001_parts_join_in_order() {
    let dir = temp_dir("dot001");
    fs::write(dir.join("a.zip.001"), b"aaa").unwrap();
    fs::write(dir.join("a.zip.002"), b"bbb").unwrap();
    fs::write(dir.join("a.zip.003"), b"ccc").unwrap();
    assert_eq!(joined(&dir, "a.zip.001"), b"aaabbbccc");
}

#[test]
fn rar_new_style_parts_yield_head_volume() {
    let dir = temp_dir("part-rar");
    fs::write(dir.join("big.part1.rar"), b"11").unwrap();
    fs::write(dir.join("big.part2.rar"), b"22").unwrap();

    // RAR 分卷不能拼接：卷头写着「后面还有卷」，只能把首卷交给 7zz 由它顺藤摸瓜
    assert_eq!(head(&dir, "big.part1.rar"), dir.join("big.part1.rar"));
    // 打开第二段也要还原到第一段
    assert_eq!(head(&dir, "big.part2.rar"), dir.join("big.part1.rar"));
}

#[test]
fn rar_new_style_zero_padded_head() {
    let dir = temp_dir("part-rar-pad");
    fs::write(dir.join("sd.part01.rar"), b"x").unwrap();
    fs::write(dir.join("sd.part02.rar"), b"y").unwrap();
    assert_eq!(head(&dir, "sd.part02.rar"), dir.join("sd.part01.rar"));
}

#[test]
fn rar_old_style_volumes_head() {
    let dir = temp_dir("old-rar");
    fs::write(dir.join("old.rar"), b"head").unwrap();
    fs::write(dir.join("old.r00"), b"-r00").unwrap();
    fs::write(dir.join("old.r01"), b"-r01").unwrap();
    assert_eq!(head(&dir, "old.rar"), dir.join("old.rar"));
    assert_eq!(head(&dir, "old.r01"), dir.join("old.rar"));
}

#[test]
fn zip_spanning_volumes_put_zip_last() {
    let dir = temp_dir("zip-span");
    fs::write(dir.join("pack.z01"), b"one").unwrap();
    fs::write(dir.join("pack.z02"), b"two").unwrap();
    fs::write(dir.join("pack.zip"), b"tail").unwrap();
    assert_eq!(joined(&dir, "pack.z01"), b"onetwotail");
    assert_eq!(joined(&dir, "pack.zip"), b"onetwotail");
}

#[test]
fn single_file_is_not_treated_as_split() {
    let dir = temp_dir("single");
    fs::write(dir.join("plain.zip"), b"PK\x03\x04data").unwrap();
    let merged = plico_formats::materialize(&dir.join("plain.zip")).unwrap();
    assert_eq!(merged, dir.join("plain.zip"));
}
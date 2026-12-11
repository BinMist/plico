// macOS 下不需要隐藏控制台窗口，这条属性只为将来可能的 Windows 版留位。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    plico_lib::run()
}
// Finder Sync 扩展的入口。
//
// appex 的入口不是 NSApplicationMain：系统需要 Foundation 的 NSExtensionMain，它负责
// 与 PlugInKit 握手、按 Info.plist 的 NSExtensionPrincipalClass 实例化 FinderSync 对象
// 并接管 run loop。用 NSApplicationMain 时进程虽然活下来（pgrep 有命中），但扩展对象
// 从未被创建（日志里没有 ready），Finder 也拿不到 menu，右键菜单不出现。
//
// NSExtensionMain 没有公开的 Swift 声明，用 @_silgen_name 直接绑符号；等同于 Xcode 给
// appex 默认加的 `-e _NSExtensionMain`。
import Foundation

@_silgen_name("NSExtensionMain")
func NSExtensionMain() -> Int32

exit(NSExtensionMain())
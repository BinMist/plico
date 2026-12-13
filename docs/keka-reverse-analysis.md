# Keka 1.4.3 逆向分析（静态 / bundle 层）

分析对象：`/Applications/Keka.app`（1.4.3，build 5464，2024-07-01 签名）。
方法：`Info.plist`、`otool`/`nm`、`file`/`lipo`、`codesign`、资源目录遍历、`strings`。不含逻辑层反汇编。

## 一、外层：一个很小的 ObjC 壳

| 项 | 结果 |
| --- | --- |
| 主二进制 | `Contents/MacOS/Keka`，**472 KB**，universal（x86_64 + arm64） |
| 语言 | Objective-C + AppKit，nib 驱动（9 个 nib），无 Swift 运行时、无 SwiftUI、无 Web 前端 |
| 链接框架 | Cocoa、AppKit、Foundation、**WebKit**、QuartzCore、CoreImage（arm64 侧）、Security、IOKit、AudioToolbox、**FinderSync**、Sparkle（`@rpath`） |
| 最低系统 | 10.10（`LSMinimumSystemVersion`） |
| 签名 | `Developer ID Application: Jorge Garcia Armero (4FG648TM2A)`，hardened runtime，**已公证**（`spctl` = Notarized Developer ID） |
| 沙盒 | **开启**。entitlements 只有四条：`app-sandbox`、`application-groups`（`4FG648TM2A.group.com.aone.keka`）、`files.bookmarks.app-scope`、`files.user-selected.read-write` |

主二进制只占总体积的 1.5%，其余全是引擎和资源——这是个纯粹的"调度壳"。

## 二、体积构成（32 MB）

| 部分 | 体积 | 占比 |
| --- | --- | --- |
| `Resources/` | 18 MB | 56% |
| `MacOS/`（含 17 个引擎） | 12 MB | 38% |
| `Frameworks/Sparkle.framework` | 1.9 MB | 6% |
| `PlugIns/KekaFinderIntegration.appex` | 272 KB | <1% |
| 主二进制 | 472 KB | 1.5% |

`Resources/` 里最大的是图标：**58 个 `.icns`**（每个格式一枚，`7z.icns` 488 KB、`Keka.icns` 864 KB、`Keka-Extraction-Package.icns` 456 KB）。

## 三、引擎层：17 个独立 CLI，一种格式一个进程

Keka 不在进程内解压，全部 `NSTask` 拉起外部二进制（主二进制里有 `NSTask`/`NSPipe`/`NSFileHandle`）：

| 二进制 | 体积 | 角色 |
| --- | --- | --- |
| `keka7zz` | 2.5 MB | 7-Zip **24.07**（字符串自述 `Modified by aone for Keka`），7z/xz/zip/tar/gzip/bzip2 主力 |
| `7z.so` | 1.9 MB | 7-Zip 的 codec 动态库 |
| `kekaunar` | 1.8 MB | The Unarchiver 引擎（rar/iso/lha 等冷门格式的读取兜底） |
| `keka7z` | 552 KB | 旧版 7z CLI，兼容特定场景（CHANGELOG 提到分卷 zip 曾有专用路径） |
| `kekaunrar` | 376 KB | UnRAR（RAR 解压） |
| `kekatar` | 728 KB | bsdtar（tar 家族精细控制） |
| `kekazstd` | 756 KB | zstd |
| `kekabrotli` `kekalz4` `kekalzip` `kekapigz` `kekapbzip2` `kekalbzip2` `kekasnzip` `kekaxz` `kekalrzip` `kekakwet` | 52–236 KB | 单算法 CLI：brotli / lz4 / lzip / pigz / pbzip2 / lbzip2 / snzip / xz / lrzip / kwet |
| `liblzma.5.dylib` `liblzo2.2.dylib` | 228/136 KB | 上面几个的依赖 |
| `Codecs/Rar.so` | — | RAR codec 插件（bundle） |

全部 universal（x86_64 + arm64）。`Licenses/` 里逐条放了 7-Zip、bsdtar、lz4、brotli、lrzip、acefile 等许可文本，说明它对 GPL/LGPL 的隔离策略是"独立进程 + 单独许可文件"。

**自解压模块**：`Resources/Modules/7z.sfx.module`、`Rar.sfx.module`（各 78–94 KB），`Info.plist` 里带 `MODULE_7z.sfx_CHK` / `MODULE_Rar.sfx_CHK` 两个校验值，`Resources/kekakey` 是 **DSA 公钥**（`BEGIN PUBLIC KEY`）——运行前用公钥验模块完整性，1.4.1 起模块还压过（"compressed and only used if needed"）。

## 四、UI：9 个 nib，一个主窗口 + 任务窗口 + 独立设置

`Resources/Base.lproj/`：`main.nib`、`task.nib`、`taskLegacy.nib`、`preferences.nib`、`advanced.nib`、`advancedWindowPopover.nib`、`logPopoverView.nib`、`loveView.nib`、`about.nib`。

- 主窗口：工具栏（`NSToolbar`，含 `NSToolbarFlexibleSpaceItem`）+ 拖放区；自定义控制器类可见 `AdvancedWindow`、`CloseController`、`DefaultExtractLocationController`、`DefaultNameController`、`DefaultSaveLocationController`、`UseDefaultPasswordOnAdvancedWindow`。
- 任务窗口：`task.nib` 是队列（多任务行 + 进度），另留 `taskLegacy.nib` 兼容老系统。
- 设置是独立窗口（`preferences.nib`），不是现代 Settings scene。
- 反馈细节：`NSHapticFeedbackManager`（触感）、`NSSound`、`NSUserNotification`（通知走老的 `NSUserNotificationCenter`，未用 `UNUserNotificationCenter`）、`loveView.nib` + `CAKeyframeAnimation` + `CIFilter`（关于页的爱心动画）、`About.html` + `Keka.css` + 老的 `WebView`（不是 WKWebView）：字符串里有 `aboutWebView`、`About.html`，WebKit 只服务于「关于」页的 HTML 渲染，主界面完全不经过它。

## 五、系统集成

- **服务菜单三条**：`Send to Keka`（⌃⇧K）、`Extract using Keka`（⌃⇧X）、`Compress using Keka`（⌃⇧C），都吃 `NSFilenamesPboardType`、限定 `FilePath` 上下文。
- **URL scheme**：`keka://`（`CFBundleURLTypes`，role = Editor）。
- **Finder 扩展**：`PlugIns/KekaFinderIntegration.appex`，`NSExtensionPointIdentifier = com.apple.FinderSync`，独立 bundle id `com.aone.keka.KekaFinderIntegration`，也是 sandbox + app group 共享。主二进制里有 `FIFinderSyncController status` 之类的字符串，说明会检测扩展是否启用。
- **文档类型 65 组**（`CFBundleDocumentTypes`，7Z/LZMA/LZOP/LZIP/LZ4/ZIP/ZIPX/XZ/tar 家族/raring 等），配合 58 枚格式图标。
- **更新**：Sparkle 2.0.0（`SPUUpdater` / `SPUStandardUserDriver`），未自研。
- **本地化**：27 种语言（含 `zh-Hans` / `zh-Hant`），每个 nib 配 `.strings`，菜单项也本地化。

## 六、和 Plico 对照

| | Keka 1.4.3 | Plico 0.3.0（当前） |
| --- | --- | --- |
| 体积 | 32 MB | 18 MB |
| 主程序 | ObjC 壳 472 KB | Rust 单体 12 MB |
| 引擎 | 17 个 CLI + codec 插件，进程外 | 1 个 `7zz`（5.4 MB）+ 库内自研 reader/writer |
| UI | AppKit + nib | Tauri 2 + Vue 3（WebView） |
| 沙盒 | 开（app-scope bookmarks） | 关（V1 ad-hoc 签名） |
| 更新 | Sparkle 2 | tauri-plugin-updater |
| Finder 集成 | FinderSync 扩展 + 3 个服务 | 文档类型声明 + `plico://` |
| 语言 | 27 | 2（中/英） |

**WebKit 那条结论可以钉死**：Keka 也链 WebKit，但只用一个 `WebView` 实例渲染 `About.html`，主界面是纯 AppKit。所以"WebView 拖慢 Plico"这个怀疑跟 Keka 无关——它压根不是 WebView 应用。反过来说，我们的列表卡顿要往虚拟滚动窗口、IPC 分页粒度、Rust 侧索引缓存上找，不是 WebView 的原罪。

**值得抄的**：

1. 一格式一进程的隔离——某个引擎崩了不带垮主程序，许可也能按进程隔离（我们对 RAR 的法律顾虑也是靠"不内置写入"解决，思路一致）。
2. 自解压模块的签名校验（DSA 公钥 + 校验值写进 Info.plist），比"信任包内二进制"稳。
3. 三条系统服务带固定快捷键，比只做 URL scheme 更贴 Finder 使用习惯。
4. 每格式一枚图标 + 65 组文档类型，访达里辨识度高。
5. `taskLegacy.nib` 这种"旧窗口留一份"的做法说明它兼容老系统是刻意成本，我们只做 macOS 14+ 可以完全不背。

**不必抄的**：nib 手搓 UI（我们要的是声明式 + 可迭代）、老的 `NSUserNotification`（已弃用）、独立 `preferences.nib`（Tauri 下独立窗口就够）。

## 七、源码对照（2026-12-13 补）

先说结论：**Keka 的 macOS/iOS 主程序并不开源**，所以「对照源码」只能对照一半——第三方引擎和本地化，拿不到它的调度层。

**1. 仓库（`github.com/aonez/Keka`，master，35 MB）里没有应用源码。**
`*.m` / `*.swift` 文件数 = **0**，也没有 `.xcodeproj` / `.xcworkspace`。实际内容是：

| 目录 | 内容 |
| --- | --- |
| `Translations-macOS/` | 34 个语区的 `.lproj`/strings（含 `convert` 脚本） |
| `Translations-iOS/` | 23 个 `.xcloc`（说明还有 iOS 版，同样闭源） |
| `Translations-Web/` | 官网 PHP 语言包（仓库 language 显示 PHP 就来自这里） |
| `Bin/` | **第三方源码包**：`unar.tgz`、`lbzip2.tgz`、`lzip.tgz`、`plzip.tgz` |
| `Wiki/`、`Img/` | 图片与视频，无代码 |
| `tests/test_convert.py` | 只测「翻译文件转换脚本」，不测压缩逻辑 |

`Bin/` 这四个包对应我们分析的 `kekaunar`/`kekalbzip2`/`kekalzip`/`kekaplzip`，说明这些引擎是**从源码自己编**进包里的（另外 `keka7zz` 那个 "Modified by aone" 的说法见下条）。

**2. `aonez/7zip` 不是 Keka 的补丁分支，是官方 7-Zip 的镜像。**
提交历史只有 9 条，全部是版本号：22.00 → 22.01 → 23.01 → 24.05 → 24.06 → 24.07 → 24.08，没有任何 Keka 相关改动；在源码里 grep `keka`/`aone` 命中 0 个文件。所以二进制里那句 `Modified by aone for Keka` 体现在**构建配置**（裁剪、macOS 编译参数、universal 打包）上，而不是源码改动。

**3. 真正能"对照"的是二进制里的参数模板。**
主程序虽是编译产物，但 ObjC 拼接的命令参数以字面量形式留在 `__TEXT` 里，可以完整还原它的引擎调用约定：

| 参数 | Keka 用法 | 我们的现状 |
| --- | --- | --- |
| `-bsp1` | 进度走 stdout 解析 | ✅ 一样 |
| `-mx0/1/3/5/7/9` | 界面 5 档，映射到这 6 个值（注意是**跳档**，不是连续 0–9） | 滑杆 0–9 直接透传 |
| `-mmt%i` / `-mt%i` | 显式把线程数设成 CPU 数 | 不传，靠 7zz 默认（默认就是全核） |
| `-mhe` | 可选（高级窗口能开加密头） | 固定 `-mhe=off`（读支持 `on`） |
| `-p%i` / `-stdinpass` | 两条路径都有，密码能走 stdin 不进 `ps` | ✅ `-p` + stdin |
| `-myv=1900` | 7z 格式兼容 7-Zip 19.00（CHANGELOG 明确提过） | 不传 |
| `-ms=on` / `-ms=off` | 固实压缩开关 | 不传 |
| `-snl` / `-snh` / `-snld` | 符号链接三种策略 | 不传，随默认 |
| `-aou` | 解压冲突时自动改名 | 自己在 Rust 里实现 rename |
| `-mem=AES256` | ZIP 走 AES-256 加密 | ✅ 等价（`zip` crate 的 `with_aes_encryption(Aes256)`），不提供 ZipCrypto |
| `-myv`、`zlib-level=%i`、`bzip2-level=%i` | ZIP 内部按算法单独设级别 | 未区分 |
| `-hfs`、`-sft`、`-ep1`、`-ssc` | HFS 属性、Windows 时间戳、路径模式、大小写 | 未用 |

另有一条非参数层的信息：字符串里有 `Failed to save the password to the Keychain` / `Failed to remove the previous password in the Keychain`，说明**Keka 把密码存钥匙串**，而我们目前明文写 `prefs.json`（早已记为技术债）。

**4. 可落地的四项（按性价比排序）**

1. 压缩级别改成 5 档 → `0/1/3/5/7/9`。UI 上"存储/快/正常/慢/极限"跟 Keka 一致，也避免用户在同一档位附近反复试参数。
2. 7z 加 `-myv=1900`，兼容老 7-Zip 解压端；这是我们最容易踩的兼容坑，Keka 明显是为兼容性专门加的。
3. 密码迁到 Keychain（`security` / `keyring` crate 都行），`prefs.json` 只留"是否已设密码"。
4. ~~ZIP 加密~~ 已具备（AES-256，与 Keka 等价），无需再动；补一条验证即可：我们的 AES zip 与 `7zz -mem=AES256` 互相能开。

**5. 对不到的**：任务队列的并发/调度、进度解析具体正则、冲突策略的边界、Finder 扩展菜单项、格式自动识别打分逻辑——这些都在闭源层，只能靠行为实验。

## 八、局限

- bundle 级静态分析 + 字面量级参数还原，没有反汇编语义层（不还原控制流）。
- Keka 主程序闭源，源码对照只能覆盖第三方引擎与本地化；精确行为仍需黑盒实验。
- 结论里的「我们的现状」来自本地 `crates/plico-formats` 与 `crates/plico-core` 的实际代码，若要逐条闭环应配一轮 `7zz` 参数 A/B。
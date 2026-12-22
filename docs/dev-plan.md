# Plico・V1 开发规划

> 定位：macOS 上 “打开就能看懂” 的压缩解压工具。不是 7-Zip 的功能复刻，而是把「查看归档内容 → 挑着解压 / 就地打包」这条动线做顺。
> **已定：V1 仅 macOS（Apple Silicon + Intel 双架构），并提供 Finder 右键菜单。**

## 1. 目标与非目标

**V1 要解决的三件事**



1. 双击压缩包能直接看到里面有什么（列表、目录树、文本 / 图片预览），而不是先解压到某个临时目录。

2. 从归档里挑一部分解出来，冲突处理有明确策略，不会静默覆盖。

3. 拖几个文件进窗口就能打包，压缩级别用「快 / 标准 / 极限」三档表达，不暴露参数字典。

**明确不做（V1）**



* 不做 Windows / Linux 版本。核心层仍不写 macOS 专属逻辑，但 **不为此提前做抽象**，等真有第二平台时再重构。

* 不做归档内文件的编辑替换（增删条目留到 V2）。

* 不做分卷、恢复记录、固实压缩包的高级参数。

* 不做 Mac App Store 上架（与 Fraqon 一致：ad-hoc 签名 + 官网分发）。

## 2. 技术选型



| 层      | 选择                                                                            | 理由                                                |
| ------ | ----------------------------------------------------------------------------- | ------------------------------------------------- |
| 壳      | Tauri 2                                                                       | 与 feron /reqon/fraqon 一致，可复用打包与 updater 经验        |
| 前端     | Vue 3 + TypeScript + Vite + Pinia                                             | 家族统一；列表 / 树交互比 React 生态里现成组件更可控                   |
| UI     | TDesign Vue Next（表格 / 树 / 弹窗）+ 自绘细节                                           | reqon 已验证；归档列表需要虚拟滚动，TDesign Table 支持             |
| 核心     | 独立 Rust crate，不依赖 tauri                                                       | 保证 CLI 与 GUI 共用同一套引擎，测试不启 UI                      |
| 压缩引擎   | 纯 Rust 优先：`zip` / `tar` / `flate2` / `zstd` / `xz2` / `bzip2` / `sevenz-rust` | 无 C 依赖、交叉编译干净；`zip` 9.x 已在 feron 中验证可用            |
| RAR 解压 | `unrar` crate（绑定官方 UnRAR 源码），单独 crate + feature 隔离                            | 目前唯一稳定的 RAR5 读取方案；许可为 “仅解压” 非自由许可，必须隔离以保护核心协议     |
| 可选兜底   | `libarchive`（vendored 构建）                                                     | 为 V1.1 的 cab /lzh/iso/xar 预留，V1 不引入，避免 cmake 构建负担 |

**为什么不直接用 7-Zip 二进制桥接**：进程桥接在进度、取消、路径校验上都要靠解析 stdout，边界条件多；且分发体积与签名会多一层麻烦。仅在 7z 加密写入实测不达标时才降级为可选后端（见风险 R2）。

## 3. 代码结构



```
plico/
├─ Cargo.toml               # workspace: core / formats / cli / src-tauri
├─ crates/
│  ├─ plico-core/           # 格式探测、条目模型、解压/压缩引擎、任务队列、错误类型
│  ├─ plico-formats/        # 各格式实现，一格式一文件，feature 开关
│  └─ plico-cli/            # 二进制 `plic`
├─ src/                     # Vue 前端
├─ src-tauri/               # Tauri 壳、commands、事件
├─ docs/
├─ scripts/                 # 打包、签名、fixture 生成
└─ tests/fixtures/          # 归档样本（小体积入库，大文件由脚本生成）
```

`plico-core` 内部模块：



* `detect` —— 魔数优先、扩展名兜底；识别 `.tar.gz` 双层、`.zip.001` 分卷、伪装扩展名（`photo.jpg` 实际是 zip）。

* `entry` —— `Entry { path, size, compressed, mtime, mode, crc, is_dir, is_encrypted }`。

* `reader` —— `trait ArchiveReader { fn entries(&self, range) -> Vec<Entry>; fn open_entry(&self, path) -> impl Read; }`，强制流式。

* `writer` —— `trait ArchiveWriter { fn add_file(&mut self, src, opts); fn finish(self); }`。

* `extract` —— 冲突策略、路径净化、进度回调、取消令牌。

* `create` —— 三档预设映射到各格式参数（zip: deflate 1/6/9；7z: LZMA2 级别；tar.zst: level 1/10/19）。

* `job` —— 单队列 + 并发信号量（压缩 `min(cores,4)`，解压 `min(cores,2)` 以控制磁盘争用）。

## 4. 对外接口草案

Tauri commands（全部异步，返回 `job_id` 或句柄）：



| 命令                                              | 说明                                                                     |
| ----------------------------------------------- | ---------------------------------------------------------------------- |
| `archive_open(path)`                            | 返回 `{ handle, format, entry_count, encrypted, is_solid }`；只读头部，不解压     |
| `archive_list(path, offset, limit, query, sort, desc)` | 分页取条目；筛选与排序在后端做，10 万条也只回当前页                            |
| `archive_entry(path, entry, limit)`             | 读单个条目内容，8MB 上限、base64 回传，供预览面板                                            |
| `archive_preview(handle, path)`                 | 流式读取单个条目，超 8MB 的二进制只给前 8MB                                             |
| `archive_extract(handle, paths, dest, options)` | 选项：`conflict: overwrite\|skip\|rename\|ask`、`password`、`preserve_mode` |
| `create_archive(sources, dest, format, level)`  | 压缩一组文件/目录；`format: zip\|tar\|tar.gz`、`level: 0-9`，进度复用 `job://` 事件 |
| `job_cancel(job_id)` / `job_status(job_id)`     | 取消为协作式，已完成条目不回滚                                                        |

事件：`job://progress`（节流 16ms 合并，字段 `job_id, current, total, bytes, entry, rate`）、`job://done`、`job://error`。

## 5. 格式支持矩阵



| 格式                                        | 读取  | 写入    | 备注                                    |
| ----------------------------------------- | --- | ----- | ------------------------------------- |
| zip                                       | ✅   | ✅     | ZIP64；写入 UTF-8 文件名，等级 0–9；支持 AES-256 加密 |
| 7z                                        | ✅   | ✅     | 读走 `sevenz-rust`；写入明文，**不支持加密**（见 R2）  |
| tar / tar.gz                              | ✅   | ✅     | 写入支持 tar、tar.gz                       |
| tar.bz2 / tar.xz / tar.zst                | ✅   | ✅     | 读取按内层 ustar 判定；写入复用同一套 sink           |
| gz / bz2 / xz / zst（单文件）                 | ✅   | ❌     | 单文件模式，自动去后缀                           |
| rar / rar5                                | ⏳   | ❌     | 受 `unrar` 许可限制，尚未接入                    |
| iso / cab / lzh / xar                     | ⏳   | ❌     | V1.1 走 libarchive 兜底后端               |

## 6. 里程碑与验收

**P0・骨架（约 3 天）**

workspace 建好，Tauri 起窗口，`plico-core` 能识别格式并列出 zip 条目。

验收：`cargo test -p plico-core` 对 6 个格式样本全部识别正确；`pnpm tauri dev` 能打开窗口。

**P1・解压全链路（约 1 周）**

流式解压 + 进度 + 取消 + 三种冲突策略 + RAR 只读。

验收：4GB 的 zip 解压内存峰值 < 120MB；解压中途取消后无残留半成品文件；构造 `../../etc/passwd` 与 symlink 逃逸样本全部被拦截。

**P2・创建归档（约 1 周）**

三档压缩预设、密码、拖拽打包、目标路径推断（同名文件自动加序号）。

验收：zip / 7z /tar.zst 三种产物用系统 `unzip`、7-Zip、`tar` 交叉验证可正常解压；1GB 混合文件 zip 标准档 ≥ 150MB/s。

**P2 已完成（2026-12-11）**

- 解压补齐：7z（`sevenz-rust`，读头部拿条目表、按块流式解）、单文件 gz/bz2/xz/zst，以及 tar.bz2 / tar.xz / tar.zst —— 复合格式靠“解出前 512 字节看 ustar”判定，所以 `.tar.bz2` 不会被当成单文件流。
- 创建归档：`plic a <archive> <sources…> [--format zip|tar|tar.gz] [--level 0-9]`；目录递归收、归档内以目录名为根、符号链接不跟且计入 `skipped`、取消或失败会删掉半截产物。
- 校验：`plic t <archive>` 逐条读到底（zip 比 CRC32，7z 比块校验），失败按退出码 12。
- 分页：`archive_list(path, offset, limit)` 返回 `{ offset, total, entries }`，Rust 侧加单归档缓存，`archive_info` 与 `archive_list` 共用一次解析；前端每页 500 条，滚动到未加载的页时先渲染空白占位再补。
- 顺带修正：tar/7z/单文件流不在头部记录压缩后体积，原来「压缩比」会显示 1.00x，改用归档文件体积兜底。
- 测试：`plico-formats` 测试增至 33 项，覆盖 7z 真归档读写、三种 tar 复合格式、四种单文件流、创建三种格式、重复解压改名、截断归档校验失败、符号链接跳过。
- 实测：20000 条目的 zip 打开从 15 秒降到 1 秒内，滚到第 8500 行按页拉取正常。

**P2 未做（下阶段）**

- ~~单文件压缩（`plic c` 直接产出 `.gz/.bz2/.xz/.zst`）~~ 已在「P2 补・单文件压缩」交付。
- ~~7z 加密写入（`sevenz-rust` 0.6.1 的 writer 没有密码 API）~~ 已在「P2 补・7z 加密写入（桥接 7zz）」交付；限制是只能 `-mhe=off`（文件名不加密）、不支持分卷。

**P2 补・写入侧格式与密码（2026-12-11）**

- `OutputFormat` 扩到 7 种：zip / 7z / tar / tar.gz / tar.bz2 / tar.xz / tar.zst；`from_path` 按 `.7z`、`.tar.bz2|.tbz2`、`.tar.xz|.txz`、`.tar.zst|.tzst` 反推格式。
- 写入实现：tar 家族统一走 `tar_sink()`（Gz / Bz2 / Xz / zstd `Encoder` 包 `File`），7z 走 `SevenZWriter::push_archive_entry`，都套同一个 `CancelReader`——取消时 read 返回 `Interrupted`，产物照旧删。
- 密码：`CreateOptions.password` 只对 zip 生效，用 `zip::write::FileOptions::with_aes_encryption(AesMode::Aes256, …)`，**不提供 ZipCrypto**（已知明文攻击）。其余格式带密码直接报错「{fmt} 不支持加密写入，请改选 zip」，不做静默降级。
- 读加密归档：`by_index_raw` 拿条目表（不需要密码），解压/预览时才 `by_index_decrypt`；密码错映射为 `PlicoError::BadPassword`（退出码 11），无密码时提前返回 `PasswordRequired`。
- CLI：`plic a out.7z src` / `plic a out.tar.zst src --level max` / `plic a out.zip src -p 口令`。
- GUI：压缩面板格式改成三列网格（zip 上标「可加密」），下面一行密码输入（非 zip 自动置灰并提示不支持）；打开加密归档弹 `PasswordDialog`，解锁后密码在本次会话内复用，预览/解压撞到密码错误会重新弹窗并自动重试原操作。
- 验证：`plic t` 对本轮 5 个产物全部通过；系统 `tar -tjf` 能读 tar.bz2、`unzip -l` 能列 AES zip 条目；无密码 `plic t sec.zip` 退出码 11。
- 测试：`p2.rs` 增至 12 项，新增 `creates_7z_and_compressed_tars`、`zip_password_roundtrip`。

**P2 补・单文件压缩（2026-12-11）**

- `OutputFormat` 增 4 个单流变体 `Gz / Bz2 / Xz / Zstd`，`is_single_stream()` 把「有没有包结构」这个判断集中到一处；`from_path` 认 `.gz/.bz2/.xz/.zst`（`.tar.gz` 等仍先匹配，不会串味）。
- `write_stream`：不走 collect、不建条目表，64KB 一块读进来直接喂编码器，边写边回进度、看取消标记（取消就删半截产物）。单流装不下文件夹、多选、分卷，三种情况都返回明确提示而不是静默降级。
- **踩坑**：一开始把编码器塞进 `tar_sink` 的 `Box<dyn Write>`，zstd 只靠 drop 收尾，产物缺少帧尾，解压时 `incomplete frame` 直接失败。改成四种编码器各自持具体类型、结束时显式 `finish()`。`tar.zst` 不受影响（tar 读到结束块就停），但也记一笔：依赖 drop 收尾是有隐患的。
- `--verify` 对单流走 `plico_formats::verify` 重解一遍；`--delete-source` 也是产物写成功之后才删。
- CLI 新增 `plic c <out.gz> <file>`（别名 `compress`），`--level/--delete-source/--verify` 与 `plic a` 同名同义；`plic a out.gz file` 也照常可用（扩展名推断）。
- 验证：四种格式各写一遍再用 `plic x` 解回来，`cmp` 逐字节一致；gz/bz2 另用系统 `gzip -dc` / `bzip2 -dc` 交叉验证（本机没有 xz / zstd 命令）。测试新增 `creates_single_stream_files`、`single_stream_rejects_directory_and_many_sources`，`plico-formats` 19 项、全 workspace 63 项全绿。
- GUI 压缩面板没加这 4 个入口：它是按文件夹/多选打包设计的，单流只容一个文件，放进去只会让人踩「文件夹装不下」的错。命令层（`create_archive`）认这些格式字符串，后续要接随时能接。

**P2 补・7z 加密写入（桥接 7zz，2026-12-11）**

- `sevenz-rust` 0.6.1 的 writer 没有 password 接口，自己写不出加密 7z，所以改为调用 7-Zip 官方 `7zz` 二进制完成写入：`SevenZ + password` 时 `create_one` 直接分流到 `sevenzip_cli::write_encrypted`，其余路径仍走原生 writer。
- 系统上没有 `7z/7zz/7za`、也没有 Homebrew，所以把 `7zz`（23.01，universal：x86_64 + arm64，5.4MB）随 app 分发：放在 `src-tauri/binaries/`，`bundle.resources` 声明后落到 `Contents/Resources/binaries/7zz`；许可文件一起带上。
- `find_7zz()` 查找顺序：`PLICO_7ZZ` 环境变量 → 可执行文件同目录 → `../Resources/binaries/7zz`（app 内命中这条）→ `PATH` 里的 `7zz/7z/7za`。找不到时报「找不到 7-Zip 组件」而不是静默失败。
- 密码用 `-p`（不带值）+ 往子进程 stdin 写一行，避免密码出现在 `ps` 里。进度靠 `-bsp1`，输出形如 `  0%`，按 `\r`/`\n` 切行解析成百分比（`files_done = bytes_done = pct`）；取消时 `kill()` 子进程并删掉半截产物；`--verify` 再跑一次 `7zz t -p`。
- **必须开 `aes256` feature**：`sevenz-rust` 默认不带 AES，导致开出来的加密包连条目都列不出（`UnsupportedCompressionMethod("AES256SHA256")`）。开了之后读写才对齐。
- **取舍：写入口径固定 `-mhe=off`**（只加密内容、不加密文件名）。`-mhe=on` 的包 `sevenz-rust` 连头都解不了，会直接报「需要密码」（即使密码正确）。所以 Plico 自己写的加密包能读回，别人用 `-mhe=on` 写的包暂时读不了。
- 顺带修的真 bug：`SevenZReader::read_entry` 一直把 `password` 丢掉（`load(&self.path, None)`），加密包里的文本/图片预览必然失败。
- **预览的坑**：命中目标条目就 `return Ok(false)` 提前收尾，会让所在块的 CRC 对不上，7z 把它报成 `MaybeBadPassword(ChecksumVerificationFailed)`。改成两段式：先早退试一次，失败则完整重跑一遍（非目标条目也读到 `sink` 里，不然照样校验不过）。代价是加密包预览会解全包，仅限「预览一条」这种小数据量场景，可接受。
- 错误密码原来被报成「读取失败：Corrupted input data (LZMA2:0)」——密码错了解出来是随机字节，解压器当成坏数据。`hint_password` 现在同时覆盖 `Corrupt` / `Io` 文案里的 corrupt、checksum、password 关键词，以及「给了密码还说要密码」的情况，统一转成「密码错误」；没给密码仍是「归档已加密，需要密码」。
- 分卷：加密 7z 走 `7zz` 产物是 `.7z.001/.002…`，和现有单文件分卷命名不一致，暂时明确报错「加密 7z 暂不支持分卷」；GUI 上选了 7z 且填了密码时分割输入直接禁用并给提示。
- **加密识别**：`-mhe=off` 的包文件名是明文，`info.encrypted` 要靠自己判断。先试过扫头部找 AES 方法 ID（06 F1 07 01），但 7z 的编码头本身会被压缩（kEncodedHeader），小包里连 marker 都找不到，实测误判。最终改成「不带密码试读第一条流」：解不出来就是加密，读得出来就是明文——判定准确，代价是打开 7z 时多读一次首个条目。GUI 拿到 `encrypted` 才会弹密码框。
- 签名：`scripts/build-finder-sync.sh` 里补了对 `Contents/Resources/binaries/7zz` 的内层签名（嵌套代码必须先签内层），之后 `codesign --verify --deep --strict` 通过。
- GUI 端到端：压缩面板选 7Z + 密码（分割自动禁用并提示）→ 创建成功；打开加密 7z 时标题显示「已加密」并弹密码框，输入密码后列表、空格预览文本都正常（截图 `docs/p2-7z-preview.png`）。顺带修掉一个体验问题：`store.open` 原先不等首页返回就把 `loading` 置回 false，新建归档后会自动打开、列表会闪一下「没有匹配的条目」，改成 `await this.loadPage(0)` 后再收尾。
- 验证（`PLICO_7ZZ` 指向解包出来的 7zz）：`plic a /tmp/s.7z /tmp/p3src -p 123` → 6310B；`plic l` 正常列出 5 个文件；`plic t -p 123` 校验通过；`plic x -C … -p 123` 解出 5 个文件且 `cmp` 逐字节一致；`7zz l -p123` 显示 `5 files, 3 folders` 且条目标记 `A`（加密）。错误密码在解压、校验、预览三条路径上都报「密码错误」；明文 7z 预览行为不变。

**P4b・Finder 同步扩展（2026-12-11）**

- 产物是 `Plico.app/Contents/PlugIns/PlicoFinderSync.appex`（Swift + FinderSync 框架，源码 `src-tauri/finder-sync/`）。监视整块磁盘（`directoryURLs = [/]`），桌面、下载、外接盘都能命中。
- 右键一级菜单三项：单选中归档时「用 Plico 解压到此处」，单选文件夹或多选时「用 Plico 压缩为 zip」，任何情况都有「在 Plico 中打开」；归档文件挂一个右下角角标。
- **扩展跑在沙箱里，不能解压也不能起子进程**，所以它只负责拼 URL：`plico://extract?src=…&dest=…`、`plico://compress?src=…&out=…`。主程序在 `src-tauri/Info.plist` 注册 `plico` scheme，`RunEvent::Opened` 里交给新增的 `urlcmd` 模块，和 GUI/CLI 共用同一套 Rust 引擎；干完往前端推 `finder-action` 事件，窗口唤回前台并显示提示条（成功进 `notice`，失败进 `error`）。
- 踩坑一：**Finder Sync 必须带 `com.apple.security.app-sandbox`**，不带时 `pluginkit -a` 返回 0、什么都不报，`pluginkit -m` 里也永远不出现。
- 踩坑二：签名**不能用 `codesign --deep`**——它会把外层 app 的 entitlements 套到 appex 上，沙箱标记被冲掉，扩展立刻从 pluginkit 消失。现在脚本不带 `--deep`，并在最后 grep entitlements 做断言。
- 踩坑三：角标 API 是 `setBadgeImage(_:label:forBadgeIdentifier:)`，参数是标识字符串不是 URL；图像在 `init` 里按标识注册，`requestBadgeIdentifier(for:)` 只决定每个文件挂哪个标识。
- 构建：`scripts/build-finder-sync.sh`，必须在 `npm run tauri build -- --bundles app` 之后跑（脚本会编译 appex、拷进 PlugIns、整体重签、`pluginkit -a` 注册）。签名身份取本机 Apple Development 证书，没有就退 ad-hoc；`PLICO_SIGN_IDENTITY` 可覆盖。
- 验证：`pluginkit -m -i app.plico.desktop.FinderSync` 显示 `+`（已启用）；`open "plico://extract?src=/tmp/p3.zip&dest=/tmp/ext-finder"` 解出 5 个文件；`plico://compress` 产出 6829 字节 zip；系统日志里 PlicoFinderSync 带着 AppSandbox 被 Finder 拉起。
- **未验证**：Finder 右键菜单的实际弹出与角标绘制——模拟右键需要辅助功能权限，这台机器没有，必须人工试。首次启用还要在「系统设置 → 通用 → 登录项与扩展 → 访达扩展」勾上 Plico。
- 截图：`docs/p4b-finder-sync.png`（URL 唤起后主窗口的提示条）。

**P4a・压缩面板改 Keka 风（2026-12-11）**

- 布局按 Keka 重排：顶栏左「压缩」、右格式选择器（彩色格式图标 + 大写名称 + 上下箭头），点开是右对齐的 7 项下拉，不是之前的三列网格。
- 参数收进一块浅灰圆角卡片：`压缩方式：标准` + 四档滑块（存储 / 快速 / 标准 / 慢速，轨道带刻度线，当前档加粗）+ 密码行（右侧锁图标，加密后变强调色）。
- 滑块用原生 `input[type=range]` 自绘：2px 轨道 + 14px 白色圆点带阴影，标签点击也能换档；等级映射 0 / 1 / 6 / 9。
- 源列表、存储位置、同名提示保留（Keka 没有这些，因为它靠拖入即执行；我们把它们压到卡片外，尽量不打断 Keka 的节奏）。
- 深色模式同步：轨道/刻度/下拉阴影都单独调过。

**P4a・分割（分卷）与重复密码（2026-12-11）**

- 面板补上 Keka 卡片里剩下的两行：`分割：__ MB`（右侧 chevron 拉出 1/5/10/50/100/500 MB 预设）、`密码` 下面的 `重复：__`。密码两次不一致时卡片底部出红字并禁用「压缩」，非数字或 ≤0 的分卷值同样拦住。
- 分卷不是 PKZIP 多卷格式（zip crate 不支持、各类解压工具兼容性也差），而是把成品按固定大小连续切成 `xxx.zip.001 / .002 / …`：64 KB 缓冲流式切、`sync_all`、切完删掉原始整包，空归档也至少留一段。
- 读侧透明：`materialize()` 在 `open / extract / verify` 入口把分卷按 mtime+长度 hash 拼到临时目录（先写 `.joining` 再 rename），所以 `plic l a.zip.001`、GUI 双击 `.001` 都能直接打开，不用先手工 `cat`。
- 选临时文件而不是跨段 `Read + Seek`，是因为三套 reader（zip / tar / 7z）都要泛型化改造，收益不抵改动面；代价是首次打开多一次拼接 IO，缓存按包失效。
- CLI：`plic a out.zip src --split 5M`，`parse_size()` 支持 K/M/G 与纯字节数；带分卷时提示改成「已按 5 MB 分卷，共 2 段」，不再误报成同名改名。
- 已知限制：分卷产物是裸切段，**系统 unzip 与 Finder 双击打不开**，只有 Plico 能直接读（或手工合并）。
- 测试：`p2.rs` 增至 13 项，`split_archive_is_readable_without_manual_join` 用 40 个伪随机 4 KB 文件把归档撑过 16 KB，断言原包被删、段数 > 1、`.001` 条目数与解压内容逐字节一致。

**P3 补・最近打开 / 压缩记录（2026-12-11）**

- 侧栏那两个灰了很久的入口点亮了：`最近打开` / `压缩记录`。两份记录各留 30 条，存在 app data 下的 `history.json`（identifier 目录），不引数据库——只是「最近几条、点了能重开」，sqlite 太重。
- 结构 `{opened: [...], created: [...]}`，每条 `{path, name, count, bytes, at}`。写入策略：同路径去重后插到队头、超出 30 丢尾部；进程内用 `Mutex` 串行写，避免压缩线程和 UI 线程同时写坏 JSON。
- 记录时机：`archive_info` 打开成功才记（打不开的路径不进列表）；压缩任务在 `job://done` 之前记 `outputs[0]`。
- 列表行：文件名 + 缩短后的路径 + `N 项 · 大小 · 相对时间`（刚刚 / N 分钟前 / N 小时前 / M 月 D 日），点一行直接重开，失败就在提示条报错。右上「清空」只清当前这一类。
- 视图状态进 store（`view: archive | opened | created`）：标题栏跟视图换（`最近打开 2 条`），状态栏改显「N 条记录」，归档视图才有压缩比；历史视图下「解压…」禁用，避免对着看不见的归档操作。点历史行会自动切回归档视图。

**P4a・主窗口改成 Keka 形态（2026-12-11）**

- 没打开归档时，主窗口就是 Keka 那个窄窗：**340×310 pt**（Keka 实测 335×270，视觉对齐取整），min 340×260；顶栏 50pt 内红绿灯居中（`trafficLightPosition {x:20,y:20}`），右边是格式选择器。
- 内容区三段：116pt 的虚线拖放区（点开是选文件）、四个勾选项（排除 Mac 资源文件 / 验证压缩完整性 / 压缩完成后删除源文件 / 分别压缩每个文件）、勾删除时的红字警告。点拖放区选文件、或者把文件拖到窗口上，**立刻开始压到桌面**——Keka 没有「开始」按钮，这里也不加。
- 打开归档（双击、⌘O、Finder 服务）才切到浏览形态：窗口自己撑到 **1000×680**，min 提到 760×460；程序路径由 `syncWindowSize()` 统一管，先放小 min 再 setSize，否则会被旧 min 卡住。
- 踩到的坑：`setSize` / `setMinSize` 需要 capabilities 里显式开 `core:window:allow-set-size`、`core:window:allow-set-min-size`，否则 promise 直接 reject、窗口纹丝不动（被我的 catch 吞了，表面看像逻辑没跑）。
- 新增 `验证压缩完整性`：`CreateOptions.verify`，写完在切分**之前**对整包跑一遍 `verify()`，失败就删产物并整单报错；加密包用同一个密码校验。
- 共用整理：格式表与 `stemOf()` 从 `CreateDialog.vue` 抽到 `src/formats.ts`，主窗选择器与压缩面板用同一份。

**P4a・卡片外三勾选项（2026-12-11）**

- 参数卡片下方补上 Keka 那组 checkbox：`排除 Mac 资源文件（.DS_Store、._*）`（默认勾）、`分别压缩每个文件`（源少于 2 个时置灰）、`压缩后删除原文件`（勾上后底部出红字「原文件会被删除，且无法撤销」）。
- 排除清单：`.DS_Store`、`._*`（AppleDouble）、`__MACOSX`、`.Spotlight-V100`、`.Trashes`、`.fseventsd`、`.TemporaryItems`、`.DocumentRevisions-V100`、`.AppleDouble`。只作用于目录递归时，直接拖入的文件不拦——用户点名的东西照收。
- `each` 模式在 `create()` 入口分派到 `create_each()`：每个源单独一个包，落在 `archive` 同目录、用「源名 + 格式主扩展名」命名（`alpha.zip` / `beta.zip`），各自仍走同名加序号；进度的 100 万刻度按源数摊平，总条数单调不退。
- `delete_source` 只在**整包写完（含分卷切完）之后**才删源，失败或取消一律不动源；删的是 `remove_dir_all` / `remove_file`，报告里回 `deleted` 计数。
- `CreateReport` 新增 `outputs: Vec<PathBuf>`（分卷各段 / each 的多个包）与 `deleted`；Tauri `JobDone` 同步透传，提示条改为「已创建 N 个归档，共 M 个文件…已删除 K 个源」。
- CLI：`--keep-mac`（反向开关）、`--delete-source`、`--each`；each 时逐行列出产物。
- 测试：`p2.rs` 增至 16 项，新增 `skips_mac_junk_by_default`（4 个垃圾文件只收 1 个）、`each_mode_packages_every_source_separately`（不出合并包）、`delete_source_runs_only_after_success`。

**P4a・Finder 服务菜单（2026-12-11）**

- 右击文件 → 服务 → 「用 Plico 解压到此处」「用 Plico 压缩为 zip」两条，走系统 NSServices（`src-tauri/Info.plist` 的 `NSServices` 声明 + `NSPortName: Plico`）。
- 方法没走 Swift/ObjC 桥，而是 objc runtime 给 `NSApplication` 类补 `extractHere:userData:error:` / `createZip:userData:error:`，再用 `NSRegisterServicesProvider` 把端口以 `Plico` 打开——不注册这一步，LaunchServices 会报 “never opened its Services port”。
- 路径从 `NSFilenamesPboardType` 取（Finder 一直在用），主线程只抄路径，干活丢后台线程，完成后推 `service://result`，界面用现有提示条显示「已解压 N 个归档」，并闪一下 Dock 图标（`request_user_attention`，不抢焦点）。
- 落点规则与 Finder 一致：解压到旁边的同名目录（`a.tar.gz` → `a/`），撞名加序号不覆盖；压缩生成 `folder.zip` / `a.txt.zip`，同样不覆盖。
- 加密归档在服务里没有输密码的机会，计入失败并提示「需要密码，请在 Plico 里打开输入」，不是静默跳过。
- 注意：**只有 .app bundle 才有 Info.plist**，`cargo run` / `npm run tauri dev` 起的裸二进制不注册服务，验收要走 `npm run tauri build -- --bundles app` 的产物。
- 验证：`NSPerformService` 端到端触发两条服务，产物与副作用都对；`services.rs` 3 项单测覆盖解压撞名、压缩撞名、不支持的类型。

**P3 补・拖拽导出（2026-12-11）**

- 列表行可以直接拖到访达或别的应用里，落地就是解压后的文件副本——比走「解压…选目录」少两步。
- 后端 `prepare_drag(path, entries, password)` 把选中条目解到 `temp_dir/plico-drag/<hash>/`，hash 取自归档路径 + 排序后的条目名，同一组选中反复拖落点固定；用 `ConflictPolicy::Overwrite` 保证重复拖不会退成 `文件 (1)`。返回 `DragItem{name, path}`，前端拼成 `text/uri-list` 的 `file://` 列表，同时给 `text/plain` 写名字。
- 拖拽数据必须在 `dragstart` 的同一帧里塞进去，而解压是异步的，所以 `pointerdown` 时先预热：`warmDrag` 起一次 `prepare_drag` 把结果放进 `dragCache`（键 = 归档路径 + 排序后的条目），`dragstart` 命中就直接 `setData`；没命中则 `preventDefault` 并提示「正在准备文件，稍等再拖一次」。正在解压（`store.job` 存在）或条目超过 50 项时跳过预热，避免和主任务抢 IO。
- 踩坑：行原来是 `<button>`，Safari/WKWebView 不会从 button 元素起拖拽（`draggable` 被忽略），改成 `<div role="option">` 挂在 `role="listbox"` 里，配 `user-select: none` 和 `-webkit-user-drag: element`。占位行原来靠 `:disabled` 挡点击，现在由 `pointer-events: none` 承担。
- 验证：自动化只在 `dataTransfer` 层面确认到两条正确的 `file://` URI（落在 `/var/folders/.../T/plico-drag/<hash>/p3src/` 下），**真实跨应用拖拽无法自动化**（无辅助功能权限时 CGEvent 的鼠标事件被系统丢弃），手感需人工试。
- 清理：`plico-drag/<hash>/` 会按选中组合累积，所以启动时在后台线程跑一次 `cleanup_drag_cache`，把 mtime 早于 24 小时的子目录整个删掉（建目录和解压都会刷新 mtime，判断的是「最后一次使用时间」）。当天用过的目录留着，重复拖同一组条目仍然命中缓存。
- 截图：`docs/p3-drag-export.png`。

**P3 补・右键上下文菜单（2026-12-11）**

- 行上右键弹出原生感浮层，四项：预览、解压所选 (N)…、复制路径、在访达中显示；右键未选中的行会先把它选中，已多选的保留整组。
- 定位 clamp 在窗口内（左右上下各留 8px），点空白、滚列表、窗口失焦/缩放、Esc 都会收起；Esc 优先关菜单再关预览。
- 「在访达中显示」新增 `reveal_in_finder`，用 `open -R` 选中 zip 本身——归档内条目没有磁盘路径，指向压缩包才不会让人误解。
- 复制路径**没用** `navigator.clipboard`：webview 里没有用户手势时写入会被静默拒绝（第一版实测剪贴板内容根本没变）。改成后端 `copy_to_clipboard` 走 `pbcopy`，前端保留 clipboard API 与 textarea 两级兜底。多选时按行拼接，提示条回「已复制 N 条路径」。
- 样式照 macOS 菜单：208px 宽、8px 圆角、`saturate(180%) blur(24px)` 毛玻璃、项高 24px、hover 用系统强调色填充，深色模式另配底色。
- 截图：`docs/p4a-context-menu.png`。

**P3 补・解压所选（2026-12-11）**

- 工具栏在 `selection.length > 0` 时多出「解压所选 (N)…」，强调色描边、跟在「解压…」左边；点击选目录后走同一个 `extract_archive(only)` 通道，进度/取消/冲突策略全部复用。
- 根因修在 `ExtractOptions::accepts`：原来只做精确匹配，选中目录（`p3src/docs`）时，子项 `p3src/docs/note.txt` 一个都对不上，结果是「什么都没解出来」。现在改成「精确匹配，或选中项作为目录前缀 + `/`」，一次覆盖解压所选、双击目录、Finder 服务里的单条解压。
- 测试：`extract.rs` 新增 `only_matches_files_and_folders`，断言选目录只落该子树、选文件不带兄弟；总数 61 项全绿。
- 截图：`docs/p4a-extract-selected.png`（选中 docs + readme.md 后工具栏出现「解压所选 (2)…」）。

**P3 补・目录树折叠与预览增强（2026-12-11）**

- 折叠放在 Rust 侧算：`archive_list` 新增第 7 个参数 `collapsed: Vec<String>`，`view_indices` 过滤掉折叠目录底下的所有条目，折叠集合排好序参与缓存 key（否则收起后序列不变）。
- 折叠的目录行本身保留、三角转成朝右，只有子项消失——和 Finder 一致；`total` 随视图变小，状态栏仍报归档真实条目数。
- 行内加了 12px 折叠三角（16px 图标左侧），点击 `@click.stop` 不触发行选中；`store.toggleCollapse` 清空分页并重拉视图，`collapseAll` 备用。切换归档时折叠状态清空。
- 图片预览可缩放：滚轮按 1.12 步进（上限 8x、下限 15%）、放大后拖动平移、双击在 1x / 2x 间切换，meta 行右侧 `− 100% ＋` 三点控件，换图自动复位到 100%。
- PDF 预览保留内嵌 `<embed>`（WKWebView 能渲染但**没有翻页控件**），meta 行补「用预览打开」：后端 `open_entry_externally` 把该条目解到 `plico-preview` 临时目录，再用 `open -a Preview` 交给系统预览，翻页缩放交给 PDFKit。
- 踩坑：解压到临时目录会还原包内层级（`p3src/docs/manual.pdf`），第一版按 basename 拼路径导致 `open` 报「文件不存在」，改为原路径与 basename 双候选。
- 踩坑：直接 `open` 会走系统默认 PDF 应用，这台机器上是 WPS，体验与文案都对不上；固定 `-a Preview` 后一致。
- 列头右侧加了「全部收起 / 全部展开」切换（绝对定位在预留的 76px 里，行与列头同 padding，两列右边界仍对齐）：收起时把所有顶层目录一次折起来，整棵树只剩最外一层；有折叠时文案变「全部展开」。
- 键盘按 Finder 的习惯补 `←` / `→`：展开的目录按左收起、收起的目录或文件按左退回父目录；收起的目录按右展开、展开的目录按右选中第一个子项；输入框里不抢键。
- 折叠不再清空选中（原来点一下就丢选中）：收起时只清掉该子树里的选中项，展开时选中项留在原处。
- `↑` / `↓` 逐行移动：后端新增 `archive_neighbor(path, entry, delta, query, sort, desc, collapsed)`，在当前视图序列里取上/下一行，返回视图序号（到边界返回 null 停住，不环绕）；前端拿到序号后按 `index * 28px` 把该行滚进视口并补发分页请求。
- 没有选中时 `↓` 落第一行、`↑` 落最后一行；按住连发时用 `navPending` / `navQueued` 只保留最后一次位移，避免一串 IPC 排队。
- 移动只走「当前视图」：筛选、排序、折叠后的序列都会被尊重，不会选到看不见的条目。
- `⌘↑` / `⌘↓` 跳首尾：不改命令签名，前端把位移放大到 1e9，后端越界时 `clamp` 到首尾（普通 ↑/↓ 到头的表现因此也统一成「停住不动」，不再返回 null）。
- 验证：`↓ ↓ ↓`（落在 manual.pdf）→ `⌘↓` → `⌘↑`，最终停在首行 `p3src`，两步都生效。
- 测试：`cargo test --workspace` 60 项全绿，`view_indices` 调用点同步补了 `&[]` 参数。
- 截图：`docs/p3-tree-collapse.png`（折叠 + 图片预览）、`docs/p3-pdf-preview.png`（PDF + 用预览打开）、`docs/p3-collapse-all.png`（全部收起后只剩顶层目录）、`docs/p3-keyboard-nav.png`（←/→/↑/↓ 后停在 readme.md）、`docs/p3-keyboard-jump.png`（⌘↑ 跳回首行）。

**P2 补・GUI 压缩入口（2026-12-11）**

- 工具栏新增「压缩…」，弹出居中面板（460px、圆角 12、遮罩 16% 黑）：源列表可增删、存储位置、格式、压缩等级三档。
- 后端 `create_archive(sources, dest, format, level)` 直接复用 `plico-formats::create`，进度/完成/错误走同一套 `job://` 事件，状态栏显示「压缩中 X%」。
- 源：面板内「添加文件…」（多选）/「添加文件夹…」，也可把文件直接拖进窗口——面板开着时拖拽是加源，否则仍是打开归档。
- 目标：默认落在桌面、以第一个源命名，跟着格式换扩展名（`~/Desktop/p3src.zip`）；手改过「更改…」之后不再自动重算。
- 等级：快速 1 / 标准 6 / 最大 9，映射到 `CreateOptions.level`；符号链接仍跳过并计入提示。
- 完成后自动打开产物，提示条显示「已创建 xxx.zip，含 N 个文件」。
- 同名自动加序号：目标已存在时落为 `p3src (1).zip`、再压一次是 `(2)`，绝不覆盖。resolve 在 `plico-formats::create` 内部做，所以 CLI 与 GUI 行为一致；面板里通过 `resolve_archive_path` 预先算出真实路径，改路径/格式后立刻显示「同名文件已存在，将存为「p3src (1).zip」」，完成后按服务端返回的 `dest` 打开与提示。
- 顺手修掉一个会崩的真 bug：`view_indices` 的行号缓存 key 只有 `query|sort|desc`，不含归档路径。压缩完自动打开新包时，旧包（8 条）的行号被拿去索引新包（5 条）→ `archive_list` 越界 panic。现在 key 带路径，并在换归档时清空缓存，补了回归测试 `view_cache_is_per_archive`。

**P3・归档浏览与预览（约 1.5 周）**

归档内容以 Finder 风格列表 + 目录树呈现，支持排序、筛选、全选反选、文本 / 图片 / PDF 预览、双击即 “解压此项到…”。

验收：10 万条目 zip 打开到可交互 < 800ms；预览不落临时文件。

**P3 已完成（2026-12-11）**

- 浏览：列头可切换 名称 / 大小 / 压缩后 三列排序（再点一次反向），筛选框按路径模糊匹配（大小写不敏感、180ms 防抖）。
- 排序与筛选都放在 Rust 侧：`archive_list` 只回当前页，行号序列按 `query|sort|desc` 缓存，翻页不重算；旧请求用 viewId 丢弃，避免快速改条件时出现错行。
- 选择：单击选中、⌘ 单击多选、⌘A 全选已加载项、Esc 清空，状态栏显示「已选 N 项」。
- 预览：选中后按空格（或点行）打开右侧面板，文本按等宽字体渲染、图片走 blob URL、PDF 用 `<embed>` 原生渲染，全程不落临时文件；后缀对不上内容（比如二进制改名 .txt）会退回“不支持预览”。
- 单条解压：双击行或面板里的「解压此项…」，走 `ExtractOptions.only` 只解这一个条目（目录则整棵子树），不用整包重扫；⌘ 多选时一起解。
- 键盘：⌘O 打开、⌘A 全选、空格预览、回车解压此项、Esc 关闭预览/清空选择。
- 实测：10 万条目 zip（10MB，STORE）打开时解析条目表 0.35s（debug 构建），窗口冷启动到可交互约 4s，滚动按页拉取正常。

**P3 未做（下阶段）** —— 以下三项已在本页「P3 补・…」各节交付：

- ~~目录树的折叠/展开~~ 已做（`P3 补・目录树折叠与预览增强`）。
- ~~图片缩放平移、PDF 翻页~~ 已做（图片滚轮缩放/拖动/双击，PDF 交「用预览打开」）；大文本高亮仍未做。
- ~~最近打开 / 压缩记录侧栏~~ 已做（各 30 条，存在 `history.json`）；多窗口仍未做。

**P4・系统集成（约 1 周）**

`Info.plist` 声明常见归档类型、支持 “用 Plico 打开”、Finder 服务菜单（压缩为 zip / 解压到此处）、`plic` CLI 与 GUI 共用核心。

验收：Finder 右键 “压缩为 Plico 归档” 可用；`plic x a.zip -C out` 与 GUI 输出逐字节一致（同参数同版本）。

**P5・打磨与分发（约 1 周）**

深浅色、i18n（中 / 英）、偏好设置、`tauri-plugin-updater`、ad-hoc 签名 + dmg 打包 + 官网下载页。

验收：干净机器安装后能自动更新一版；Gatekeeper 提示有明确图文说明。

合计约 5–6 周，按单人投入估算；P1 与 P2 可并行推进（写入路径不依赖读取路径）。

## 7. 风险与对策



* **R1 RAR 许可**：`unrar` 仅允许解压、禁止用于创建 RAR，且分发需随附许可文本。对策：独立 crate `plico-rar`，README 与关于页明示；若后续要求全自由许可，替换为 XADMaster（LGPL）或放弃 RAR 支持。

* **R2 7z 加密写入**：`sevenz-rust` 的 AES 写入成熟度待验证。对策：P2 第一天先做 spike，不通过则 V1 只支持 7z 明文创建 + 加密解压，并在 UI 上禁用该项而非报错。

* **R3 路径穿越与符号链接逃逸**：归档是天然的攻击面。对策：路径解析后必须仍在目标目录内；绝对路径、`..`、Windows 保留名直接拒绝；symlink 默认不还原，仅在有设置时按白名单处理。

* **R4 大归档内存**：条目列表分页、单条目流式、`zip` 中央目录本身可能数百 MB。对策：列表用 `mmap` 走中央目录，只解析到 UI 需要的字段。

* **R5 分发签名**：无 Developer ID 时首次打开会被 Gatekeeper 拦。对策：沿用 Fraqon 方案，官网给 “按住 Control 打开” 的图文说明，updater 用 minisign 独立校验。

* **R6 并发把磁盘打满**：多任务同时解压会互相拖慢。对策：全局队列串行化写入，进度按字节加权而非条目数。

## 8. 测试与工程约束



* fixture 入库：每格式 2–3 个小样本（<50KB），大文件与畸形样本由 `scripts/gen-fixtures.sh` 生成。

* 必测清单：空归档、嵌套 20 层路径、中文与 emoji 文件名、4GB 以上 ZIP64、密码错误、CRC 损坏、截断文件、分卷缺卷。

* 前端只测 store 与格式化函数（Vitest），不对 DOM 做重快照。

* 每次改动结束启动应用供你亲自验收，不自行判定 “完成”。

## 9. 待你拍板的四件事



1. **平台范围**：V1 只做 macOS（含 Intel + Apple Silicon），还是同步上 Windows？后者会把 P4 的工作量翻倍。

2. **是否要 Finder 右键菜单**：需要申请 “服务” 菜单项和默认打开程序，属于系统集成里最费时的一块，可以后置。

3. **CLI 是否首发**：`plic` 一旦公开就要背兼容性承诺，可以先内部用、不写进 V1 对外文档。

4. **界面基线**：沿用 reqon 的 TDesign 观感，还是走更贴近 Finder 的系统原生风（列表行高、选中色、右键菜单都用系统语义）？归档列表是高频操作区，这一项影响最大。
## 11. 进度记录

**P0 已完成（2026-12-11）**

- Rust 工作区：`plico-core` / `plico-formats` / `plico-cli` / `src-tauri` 四包，`cargo test` 20 项全绿。
- 格式探测覆盖 zip / 7z / rar / tar / gz / bz2 / xz / zst 及 tar.gz 复合格式；魔数优先，扩展名不参与判定。
- 读取实现：zip、tar、tar.gz（含 ZIP64、中文与 emoji 文件名），其余格式返回 `Unsupported` 而非假装成功。
- 路径净化 `sanitize_entry_path` 落地并有测试，`../` 与绝对路径样本全部拦截。
- CLI：`plic l` / `plic i` 可用，`--json` 带 schema 版本，退出码按契约实现。
- GUI：Finder 风窗口骨架（52px 工具栏、220px 侧栏、28px 行高、无分隔线），支持拖拽、⌘O、带路径启动。
- 图标与样本生成脚本：`scripts/gen-icon.py`、`scripts/gen-fixtures.sh`。

**P1 已完成（2026-12-11）**

- 解压引擎：`plico-core::extract` 流式写入（64KB 分块）、写同目录 `.plico-part` 临时文件再 rename、每块检查取消标志、取消时删临时文件。
- 冲突策略三档：`overwrite` / `skip` / `rename`（默认，重名落为 `a (1).txt`），路径净化在解压侧再次生效，`../` 条目一律拦截并计入 `unsafe_entries`。
- 进度与取消：后台线程按 80ms 节流推 `job://progress`，`job://done` / `job://error` 收尾；`cancel_job` 走 `AtomicBool`，CLI 取消退出码 130。
- 测试：`plico-core` 18 项、`plico-formats` 16 项（含 8 项解压集成测试：结构、tar.gz、traversal 零逃逸、rename/skip/overwrite、取消无残留、进度单调）。
- CLI：`plic x <archive> [-C dir] [--conflict …] [-p]`，进度写 stderr，stdout 只出结果。
- GUI：工具栏「解压…」→ 选目标目录 → 工具栏下 2px 进度条 + 状态栏「解压中 X% · 当前文件 · 取消」→ 完成提示条；提示条移到工具栏下方，空态也能显示错误。

**P1 收尾时顺手修的三处**

- 强调色变量写成 `AccentColor, #0a84ff` 是非法值，整个 `--accent` 失效，进度条与「取消」都不显色，改为 `--accent: AccentColor;` 并在使用处留 fallback。
- 列表改为固定行高窗口化渲染（只渲染视口内的行 + 上下定位），两万条目的归档从 15 秒以上降到 4 秒内可交互。
- 大归档打开时若列表还没回来，界面会停在空白而非空态，提示条已提到工具栏下方以便暴露错误。

**P2 收尾时的状态**

- 格式补齐已完成（7z / 单文件流 / tar 复合格式）。
- 创建归档已完成：CLI `plic a`、`plic t`，GUI「压缩…」面板。
- `archive_list` 已改 offset/limit 分页。

**P5・检查更新（2026-12-11）**

- 仓库托管到 Gitee：`https://gitee.com/binsail/plico`。建仓时 API 默认给了私有库，检查更新需要匿名可读，已改为公开。
- Rust 侧 `src-tauri/src/update.rs`：`ureq` 3.6 直连 `releases/latest`，失败回退 `raw/main/version.json`；`is_newer` 按数字段比较（`v` 前缀、`-beta` 后缀都能吃）。网络请求包在 `spawn_blocking` 里，不占 UI 线程。
- `open_external_url` 只放行 `http(s)`，走 `open` 子进程，避免被拼成 `file://` 之类的路径打开本地东西。
- 前端：首页底部一行「Plico x.y.z · 检查更新」，有新版才弹 `UpdateDialog`（说明文字可滚动，Escape 关闭，卡片宽度跟随窄窗收缩）；已是最新或失败都走提示条。
- 踩过的坑：`UpdateDialog` 一开始挂在 `.window` 里，而首页形态下 `.window` 是 `v-else` 不渲染，于是「有新版」时只闪一条提示、卡片根本不出现。改挂到根级（和 `HomeView` 同级）才通。
- 临时建了个 `v0.2.0` Release 验证卡片与「去下载」，验完删除，`releases/latest` 回到 `v0.1.0`。

**决策：7-Zip 二进制随包分发（2026-12-11，已确认）**

- 接受 `7zz`（23.01，universal，5.4MB）随 app 分发，换取加密 7z 写入在 Windows/macOS 上行为一致，不必依赖用户自己装 7-Zip。
- 许可处置：`bundle.resources` 同时带 `7zz-License.txt`（官方原文，含 LGPL 与 unRAR 限制说明）和 `LGPL-2.1.txt`（全文），均落在 `Contents/Resources/binaries/`；README 写明源码获取地址与两条限制（不得用 unRAR 重造 RAR 压缩、改动后不得以 7-Zip 之名分发）。
- 只用子进程调用，不链接其代码，Plico 主体保持 MIT/Apache 双许可；后续若要换版本，替换 `src-tauri/binaries/` 下文件后重跑 `scripts/build-finder-sync.sh` 重签内层二进制。
- 代价：成品体积 +5.4MB（约 16MB），启动时首次加密 7z 写入会多一次进程拉起开销。

**读取 `-mhe=on`（加密头 7z）**

- 允许写入边 `-mhe=off` 由用户确认保留；读取侧补上 `-mhe=on`。`sevenz-rust` 本身能解密加密头，只要把密码交给 `SevenZReader::new`，所以不需要再多桥一层 CLI。
- `SevenZReader::open_with_password` 三态：不带密码且头部加密 → 交一个「锁定」读取器（条目为空、`info.headerEncrypted = true`），界面据此弹密码框；带对密码 → 正常列条目，同时用「无密码能否打开」反推出 `headerEncrypted`；带错密码 → 统一报 `BadPassword`（不能报成包损坏）。
- `plico_formats::open_with_password` 是把密码透到格式层的唯一入口；`extract` / `verify` 直接吃 `options.password`，不需要两套路径。
- Tauri 侧缓存按「锁定态 / 解锁态」分开存：同一个包重新打开时不会命中上次解锁的条目、却拿不到密码。
- 前端：`archive_info` / `archive_list` / `archive_neighbor` 都带 `password`；`setPassword` 时若 `headerEncrypted` 且条目为 0，触发 `unlockHeader()` 重读 info 与第一页；加密头未解锁时不去取页，避免闪「没有匹配的条目」。
- 测试：`seven_zip_header_encrypted`（用 7zz 现造 `-mhe=on` 包）覆盖锁定态、解锁、错密码、解压落盘、校验五条路径；没有 7zz 时跳过。

**P5 补・技术债三件（2026-12-11）**

- **RAR 读取**：Rust 侧的 rar 解析库基本都是 unrar 的 C++ 绑定，构建要编 C++；而 `7zz` 已经随包（7z 加密写入在用），官方实现更可靠，所以走子进程。
  - 列目录用 `7zz l -slt` 的技术格式，解析 `Path / Folder / Size / Packed Size / Modified / Attributes / Encrypted` 六七个字段；`Folder = +` 或 `Attributes` 以 `D` 开头都算目录。
  - 加密头（`-hp`）不给密码时 `7zz` 直接打不开，按 7z 那条老路交「锁定态」读取器（条目空、`headerEncrypted`），界面照常弹密码框；带了密码还打不开判 `BadPassword`，不能报成损坏。
  - 解压不能逐条起进程：RAR 常是 solid 的，每条都从头解一遍会把 10 个文件解成 10 倍时间。改成先 `7zz x -o<暂存>` 一次解到目标目录下的 `.plico-rar-*`，再走 `resolve_target` + `write_entry_stream` 搬进目标目录——路径净化、冲突三档、取消、临时文件 rename 全都复用既有逻辑，不另写一套。暂存目录无论成败都删。
  - 预览走 `7zz x -so <archive> <path>`，读到上限就关管道并 `kill`，避免为预览一条就把整包解完（solid 包里这条退不掉，但至少不落盘）。
  - 校验用 `7zz t`。
  - 测试：`parse_listing` 一组单测覆盖列表解析、密码文案识别、进度百分比、mtime 换算；集成测试 `reads_rar_when_sample_provided` 需要 `PLICO_RAR=/path/to.rar`，没给就跳过（7-Zip 不能写 RAR，样本造不出来）。
- **预览语法高亮**：`src/highlight.ts` 自己写，不引第三方库——归档内容不可信，少一个依赖少一份风险。每种语言拼一个带命名分组的正则，单遍扫过，命中之外全部转义，所以文件里写 `<script>` 也只会当字符显示。支持 js/ts/json/css/html/rust/python/shell/sql/markdown/yaml 十类，其余扩展名照旧纯文本；超过 20 万字符跳过（正则在几十万字符上跑会卡预览）。
- **多窗口**：`⌘N` 走 `new_window` 命令建新 webview 窗口，窗口形态与主窗口一致（340×310、Overlay 标题栏、红绿灯位置）。
  - 后端 `ArchiveCache` 从「单个当前归档」改成按窗口 label 分槽，两个窗口各看各的包，谁也不会把对方的行号缓存顶掉；窗口 `Destroyed` 时清掉对应槽位与待开路径。
  - `PendingOpen` 也按 label 存，新窗口带路径打开时只有它自己能取走。
  - `job://` 事件从 `app.emit`（广播）改成 `window.emit`：否则一个窗口压缩，两个窗口一起弹进度。Finder 那边（`urlcmd`）改为投给当前聚焦窗口，找不到再回落到 `main`。
  - 回归测试 `view_cache_is_per_window`：main 与 win-1 各算各的，中间来回切不串。

**P5 全量（2026-12-12）**

- **偏好设置**：`src-tauri/src/prefs.rs` 一个 JSON（`~/Library/Application Support/app.plico.desktop/prefs.json`），九个字段全带默认值、`#[serde(default)]`，所以老版本写下的文件加字段也能读。写入前 `sanitize()` 收边界值（语言只认 system/zh/en、冲突策略三选一、格式七选一、保留天数 0–365），手改文件改坏了也不会把行为带跑。
  - 设置面板跟压缩面板一样是 sheet（`⌘,` 或工具栏「设置…」），改一项立刻落盘、没有保存按钮；面板宽度 `min(380px, 100vw - 24px)`，340 的主窗口里也不会溢出。
  - 真正接进逻辑的九项：语言、启动查更新、列表路径提示、冲突策略（`extractTo` 用它，不再写死 rename）、解压后访达定位、默认压缩格式、默认排除 Mac 元数据、默认校验、拖拽临时目录保留天数（0 表示不清理）。
- **中英双语**：`src/i18n.ts` 自己写 `t()`（约 30 行），不引 vue-i18n——两种语言、百来个键，多一个依赖不值。`locale` 是 ref，模板里 `t()` 读了它所以切语言会重渲染。语言偏好支持「跟随系统」，按 `navigator.language` 判。
  - 后端提示也要按语言发：`prefs::locale()` 在 setup 时定一次、`prefs_set` 时刷新，`services.rs` 的 Finder 服务结果与 `urlcmd.rs` 的 `plico://` 提示都走它。
  - 引擎错误（`PlicoError` 的 Display）保持中文，CLI 也在用同一份；英文界面下由 `tError()` 按前缀兜住常见几类（密码、损坏、取消、不安全路径…），认不出来的原样显示，不吞错。
  - 访达扩展跑在沙箱里读不到主 app 的偏好文件，菜单标题按**系统语言**走（`Locale.preferredLanguages`），符合 Finder 菜单的惯例。
- **应用内自动更新**：`tauri-plugin-updater` + `tauri-plugin-process`。端点 `https://gitee.com/binsail/plico/raw/main/latest.json`，公钥写进 `tauri.conf.json`；私钥与密码放 `~/.config/plico/`（不进仓库）。
  - 检查更新先问插件（`latest.json`），拿到就弹卡片且能直接装；没拿到再退回 Gitee Release API（只能看说明）。两路都失败才报错。
  - 安装流程：下载 → 验 minisign 签名 → 解包到临时目录 → 替换 app → `relaunch()`。失败把错误写进提示条，不吞。
- **dmg 与官网**：`scripts/package-dmg.sh` 用 Tauri 生成的 `bundle_dmg.sh`，源换成注入扩展之后的成品 app（`tauri build --bundles dmg` 打的是注入前的包，右键菜单会缺项）。文案改为纯 markdown（`docs/site.md`）：下载、格式表、安装与 Gatekeeper 放行说明、CLI 用法；不发布在线页面，下载入口直接给 Gitee Release 列表。
- **发版脚本** `scripts/release.sh`：打包 → 注入扩展重签 → 打 dmg → 重打 `.app.tar.gz` 并签名 → 生成 `latest.json` → 建 Gitee Release 传两个产物 → 提交推送。
- **本轮踩到的坑**：
  - 全局 `.row` 是绝对定位的列表行样式，设置面板用了同名 class 直接重叠成一团；改成 `pref-row` 前缀。教训：全局样式里的通用名词（row/section/item）在 scoped 组件里要加前缀。
  - `tar` 打 app 会带出 `._Plico.app`（扩展属性的 AppleDouble），Tauri 更新器解包直接报 `failed to unpack ._Plico.app`；必须 `COPYFILE_DISABLE=1 tar --no-mac-metadata`。
  - 更新端点强制 https，本地用 http 调试要开 `dangerousInsecureTransportProtocol`（只在测试配置里开）。
  - 更新是一次替换整个 bundle：验证方法是往旧包里塞一个 `INSTALL_MARKER`，装完标记消失、进程 PID 变化，才算真的换掉了。

## P6 主窗口按 Keka 重做（2026-12-12）

用户决策：**不要归档浏览器，要 Keka**——功能、页面、样式都对齐它。于是把 P3/P4 建立的浏览形态整体撤掉。

**撤掉的**：侧栏（位置 / 最近打开 / 压缩记录）、条目列表与分页窗口化、目录树折叠、`↑↓` / `⌘↑↓` / `←→` / `⌘A` 键盘导航、多选与「解压所选」、右键菜单、条目预览（文本高亮 / 图片缩放 / PDF）、拖拽导出到访达、多窗口浏览、压缩面板（CreateDialog）。对应的 `HomeView.vue`、`CreateDialog.vue`、`stores/archive.ts` 一并删除；Rust 侧命令与引擎保留（CLI 仍在用）。

**新的主窗口**（`src/components/KekaWindow.vue` + `src/stores/tasks.ts`）：

* 340×310 任务队列窗口，深色 `#232326`，交通灯 (13,14)，右上角一颗格式按钮（7z / zip / tar / tar.gz / tar.bz2 / tar.xz / tar.zst），点开是下拉表，选完立刻写 `prefs.defaultFormat`。
* 拖入分流：`isArchivePath()` 按扩展名判断，包 → `extract()` 解到 `dirname(archive)`，非包 → `compress()` 压到 `dirname(source)`。`plico://open` 与 `take_pending_open` 走同一套分流（双击归档解压，双击别的压缩），Finder「用 Plico 打开」因此也一致。
* 任务行：文件图标 + `创建 “x.zip”` / `解压 “x.zip”`，运行中 3px 蓝色进度条 + 取消按钮，完成后 ✓，点一下 `reveal_in_finder`。多任务并行（后端按 jobId 分流），最多留 30 条。
* 命名：单源取源名，多源取「归档」；`resolve_archive_path` 处理同名加序号。**踩坑**：`open -a` / 拖拽有时给带尾斜杠的路径，`basename` 算成空串，产物变成 `.zip` —— 加 `normalize()` 去尾斜杠。
* 压缩参数全部来自偏好：level、splitMb、password、excludeMac、verify。

**设置改独立窗口**：原来在主窗口里弹 sheet，340 宽塞不下九项，改成 `open_settings` 命令开第二个 WebviewWindow（380×620），`index.html?view=settings` 分流到 `SettingsApp.vue`。面板转深色，补 Keka 的压缩方法滑杆（0–9）、分卷 MB、压缩密码三行；`.slider` 用自定义 track/thumb，否则深色下原生滑块肥得离谱。顺手删掉「列表里显示条目路径」（列表已不存在）。

**偏好新增字段**：`level`(0–9, 默认 5)、`split_mb`(0–10240)、`password`(明文，空不加密)，Rust `sanitize()` 收边界，前端 `prefs.ts` 同步。

**验证**：`npm run build`（vue-tsc）通过；`cargo test --workspace` 77 项全绿；打包后 GUI 走通——空态、`open -a Plico /tmp/p6src` 得 `/tmp/p6src.zip`（内含 p6src/a.txt、b.txt，314B）、`open -a Plico /tmp/p5.zip` 得「已解压 3 个文件」、设置窗口滑杆/分卷/密码三行正常。版本升 0.3.0。

**遗留**：任务行的「暂停」没做（后端只有 cancel）；压缩密码明文存 prefs，若要更稳当应走钥匙串。

**最后一个坑**：设置窗口的「完成」点了没反应——窗口 label 是 `settings`，没写进 `capabilities/default.json` 的 `windows` 列表，于是 `getCurrentWindow().close()` 被权限层静默拒绝。把 `settings` 加进去并显式给 `core:window:allow-close` 后正常关闭。

**补：打开方式里选不到 Plico（2026-12-12）**。现象是访达「打开方式 → 其他…」里 Plico 灰着、`添加` 不可用——因为 `Info.plist` 只有 `NSServices` 和 URL scheme，**没有任何 `CFBundleDocumentTypes`**，LaunchServices 认为它不能开文档。补了五组声明（zip、7z、tar 家族、单文件压缩流、rar），`LSHandlerRank` 统一 `Alternate`（做备选、不抢默认），`App.vue` 的 `RunEvent::Opened` 处理早就有了，所以声明完就能用。验证方式：`NSWorkspace.urlsForApplications(toOpen:)` 里出现 Plico，且 `open -b app.plico.desktop x.zip` 能解出内容。

**补：顶部菜单中文化（2026-12-12）**。Tauri 默认给的是英文 `File/Edit/View/Window/Help`，跟 Keka 的中文菜单对不上。改成在 `setup` 里 `app.set_menu(build_menu(...))` 整份自建：应用菜单（关于/检查更新…/设置…/服务/隐藏/退出）、文件（打开归档…⌘O、选择文件以压缩…⇧⌘O、关闭窗口⌘W）、编辑（系统预置撤销/重做/剪切/拷贝/粘贴/全选）、窗口（最小化/缩放/前置窗口）、帮助。点击经 `on_menu_event` 分发：设置、关于、帮助直连 Rust，选文件和检查更新发 `menu://*` 事件给前端。系统自带的「全部关闭」「退出并保留窗口」原本也是英文，加 `CFBundleDevelopmentRegion=zh_CN` 与 `CFBundleLocalizations=[zh-Hans,en]` 后跟着变中文（这两条由 AppKit 插入，删不掉）。

**补二：把窗口/帮助菜单交给系统（2026-12-12）**。第一版手写了「最小化 / 缩放 / 前置窗口」，跟 Keka 比少了填充、居中、移动与调整大小、全屏平铺和窗口列表——那些是 AppKit 给 `NSApp.windowsMenu` 自动补的，不是 Keka 自己画的。改成 `built.windows.set_as_windows_menu_for_nsapp()` + `built.help.set_as_help_menu_for_nsapp()` 之后一次全齐，本地化也跟着系统走；文件菜单按 Keka 改成「打开…（⌘O）/ 选择文件以压缩…（⇧⌘O）/ 关闭（⌘W）」，编辑补了删除。Keka 的「新建 / 新窗口 / 打开最近使用 / 保存 / 另存为 / 页面设置」属于文档模型，Plico 单窗口、无"打开态"，没跟。

**技术债清理（2026-12-12）**，三处都是"看着能用、实际空转"的洞：

- **`.001` 不认包**：`ARCHIVE_EXT` 只到 `.zst`，把 `a.zip.001` 拖进来会被当成普通文件去**压缩**——而引擎侧的 `materialize()` 早就支持按段拼接读取。补上 `.001`，同时加 `displayName()`，任务行显示 `a.zip` 而不是 `a.zip.001`（分卷序号不是名字的一部分）。验证：`plic a /tmp/spl.zip /tmp/src1 --split 1M` 造三段，`open -a Plico spl.zip.001` 得「解压 “spl.zip” / 已解压 2 个文件」。
- **拼接缓存不回收**：`materialize()` 把整包拼到 `temp_dir()/plico-split-{hash}.bin` 且刻意不删（同一份分卷可能被反复打开），于是一个 3 GB 的分卷包就在临时目录里留一份 3 GB 副本，永不过期。`cleanup_split_cache()` 按 mtime 扫，超过 `tempKeepDays` 的删掉，和 `cleanup_drag_cache()` 一起在启动线程里跑。顺带发现 52 个 `plico-extract-only-dir-*`（P3 预览期产物，现在的代码已经没人写它），一并按同一阈值清。验证：把假文件 `touch -t 202612010000` 再重启，文件消失；一天内的缓存保留。
- **历史只写不读**：`history::record_opened` 原来只在 `archive_info` 里调，P6 撤掉归档浏览器后就再没人调了，`opened` 永远是空的，而 `history.json` 一直在写。改成解压成功分支记录 + 压缩成功分支记 `record_created`，再 `refresh_menu()` 重建菜单；文件菜单里长出「最近打开」子菜单（前 8 条，空时一条 disabled 的「没有记录」），菜单项只带序号 `recent:<n>`，点击时现取路径后 `emit_to("main", "plico://open", path)`，复用前端既有的"包就解、别的就压"分流。`set_menu` 只能在主线程做，所以 `refresh_menu()` 绕一趟 `run_on_main_thread`。验证：解压后菜单立刻出现该包，点条目能重新解出一份。

**P7a・归档浏览（2026-12-12）**

- 主窗口仍然是 Keka 那个队列形态，浏览走独立窗口（label `browse`，`index.html?view=browse`，760×540）。只开一个：已经开着就复用，换包靠 `browse://open` 事件推路径过去，后端每个窗口只有一份归档缓存槽，开多了纯浪费。
- 列表是虚拟滚动 + 分页：前端按 `offset/limit` 每次拿 500 条，按 28px 固定行高只渲染视口内那十几行。5 万条目的 zip 打开即时，翻页不掉帧（AX 树里始终只有 16 行，可作证）。
- 目录用扁平路径 + `collapsed` 集合折叠，后端 `view_indices` 已经把折叠、筛选、排序都算成一条索引序列并带缓存键，前端只管拿区间。
- 双击文件 → `open_entry_externally` 用系统默认应用打开；`-mhe=on` 的包先问密码（`readArchiveInfo` 的 `headerEncrypted`），输对了再列。
- 顺手补了 zip 条目的修改时间：zip 存的是 DOS 格式的本地墙钟，之前一直 `mtime: None`，所以时间列只有 tar/7z/rar 有值。`msdos_to_unix()` 先按 UTC 算天数再减系统时区偏移（`libc::localtime_r` 的 `tm_gmtoff`），`days_from_civil` 自己写，不为几行日期换算拉日期库。
- 入口三个：菜单「文件 → 浏览归档…」（⌘B，走 `menu://browse-archive` 到前端选包）、双击主窗口里解压完的任务行、`plico://browse?src=<路径>`（给脚本和快捷指令用，也是这轮验证的主要手段）。
- 踩坑：全局 `styles.css` 里的 `.row` 是浅色主题的（`color: var(--text)` 近黑），在深色浏览窗里把文件名压成一片黑，得在组件里 `color: inherit` 压回来。另外 `setTitle` 需要 `core:window:allow-set-title`，否则窗口标题一直停在 "Plico"。

**P7b・选择与解压所选（2026-12-12）**

- 主窗口和浏览窗口解压时都遵守新偏好 `extract_into_folder`（默认 true）：目标变成 `<归档所在目录>/<归档名>/`，`archiveStem()` 先去掉 `.001` 再按最长扩展名去尾，`a.tar.gz.001` 也能得到 `a`。设置窗口「解压」分区多一行开关，关掉就回到平铺。
- 浏览窗口每行多一个复选框，三态：勾满（`on`，自身在 `picked` 里或位于某个已选前缀之下）、半勾（`part`，目录下有子项被选中但自己不在选中集里）、空。勾目录只存一个带尾斜杠的前缀，勾子项存完整路径，两者混用由 `pickState()` 归并。
- 「整选目录后取消某个子项」要先把目录摊平：`expandExcept(dir, skip)` 用 `archive_list`（`query=dir`，每页 1000 条）把该目录下的路径全拉出来，替换掉前缀、再排除被点掉的那一个，父目录随之变半勾。
- 底栏在 `picked.length > 0` 时显示「已选 N 项 / 解压所选…」，走 `extract_archive(path, dest, conflict, only, password)`，`job://progress|done|error` 只认本窗口 `jobId`；完成后清空选择并显示「已解压 N 个文件到 <归档名>/」，平铺时只说「已解压 N 个文件」。
- 空格键切换当前行勾选，换包时清空选择与状态。
- 踩坑一：`pickState` 把"位于已选前缀之下"也算 `on`，于是 `toggleEntry` 先判 `on` 就只会把子项"移除"，父前缀还在 → 界面毫无变化。改成先判 `pickedSet` 精确命中，再判是否落在某个父前缀里（走 `expandExcept`）。
- 踩坑二：完成文案最初拼的是 `basename(archive)`，于是「已解压 4 个文件到 demo.zip」——目标其实是文件夹，改成 `archiveStem() + "/"`。
- 踩坑三：平铺模式一度显示「已解压 1 个文件到 tmp」（父目录名），没有信息量；改成不带目标的 `browse.extractedFlat`。顺手删掉三个加了没用上的 i18n 键（`browse.selectAll` / `browse.clearSelection` / `browse.everything`）。
- 验证：`npm run build` 通过、`.app` 重打包；`/tmp/demo.zip` 上「勾 stores 整选 → 取消 prefs.ts」得「已选 2 项」，产物只有 `src/stores/{tasks,update}.ts`；再叠勾 `src/App.vue` 解压得「已解压 4 个文件到 demo/」，`/tmp/demo/demo/src/App.vue` 与 stores 两个文件齐全；关掉 `extractIntoFolder` 后勾 `d` 目录解压，产物在 `/tmp/d/b.txt`（就地平铺）。

## P8 引擎参数对齐 Keka（2026-12-13）

依据是 `docs/keka-reverse-analysis.md` 里从 `keka7zz` 二进制 strings 挖出来的参数模板：能落的四项全落了，落不了的记下原因。

- **压缩五档**：设置里从连续 0–9 改成 Keka 那套跳档 `0/1/3/5/7/9`（存储 / 快 / 正常 / 慢 / 极限）。前端 `LEVEL_PRESETS` 只做映射，`prefs.level` 存 0–4 的档位号；Rust `sanitize()` 把旧版本存的 0–9（含 6、8 这类跳档外的值）按最近档折回，9→4、7|8→3、3..=6→2、2→1，其余→0。既有 `prefs.json` 不用手改。
- **固实压缩 `-ms=on/off`**：新增 `solid` 开关，只对 7z 有意义。开着时压缩走内置 7zz（`write_with_7zz`），关着仍走纯 Rust writer。开关旁有一行提示说明「体积更小、压缩更慢」。
- **符号链接 `-snl` / 跟随**：新增 `SymlinkPolicy{Skip, Store, Follow}`。跳过 = 只记进 `skipped`；保留链接 = `-snl`（只有 7z 能写，其它格式选它直接报错）；跟随目标 = 用 `fs::metadata` 取目标真身写进包，断链算跳过，目录跟随有 `MAX_FOLLOW_DEPTH=64` 与 canonical 集合防环。**踩坑**：canonical 路径入集合后递归结束必须 `remove`，否则同源的真目录会被先到的链接占位而整棵漏掉——这条是 `p8.rs` 的 `symlink_policies` 测试抓出来的。
- **AES zip 互操作**：我们写 `-mem=AES256` 的 zip，7zz `t -p` 能验；7zz 写的 AES zip 我们也能解。写成双向测试 `zip_aes_interop_with_7zz`，避免以后只测自己那一半。
- **`-myv=1900` 没跟（重要）**：Keka 参数里有它，但本机 7-Zip 23.01 对 `-myv=1900 / 19.00 / 21.07` 在 `a` 命令下一律回 `E_INVALIDARG`，`7zz -h` 里也搜不到该选项；24.09 的下载源返回的又不是归档。结论是这参数只对 Keka 自己那份 fork 生效，照抄会把压缩写崩，因此实现里**不放**，只留在这份文档与测试注释里。
- **分卷 × 新路径**：分卷 + 固实/保留链接（都要走 7zz writer）目前不支持，会明确报「这种 7z 写入方式暂不支持分卷」，不静默降级。
- **偏好跨窗口同步**：设置窗口和主窗口是两个 WebView 上下文，原来改完默认格式，主窗口顶部按钮还显示旧值、而压缩已按新值走，界面与行为对不上。后端 `prefs_set` 成功后 `emit("prefs://changed", prefs)`，前端 `App.vue` 收到就 `prefs.apply()`，主窗口的格式徽标、浏览窗口的解压目标都即时刷新。
- **`plico://settings`**：顺手补的 URL 动作。之前用 `open "plico://settings"` 会弹「不认识的动作：settings」，现在直接开设置窗口，方便脚本/快捷指令。

**验证**：

- `cargo test --workspace` 全绿（`plico-formats` 的 `p8.rs` 四项：`solid_7z_roundtrip`、`symlink_policies`、`store_symlink_rejected_for_zip`、`zip_aes_interop_with_7zz`；`plico` 侧 `legacy_level_maps_to_nearest_preset`），`npm run build`（vue-tsc）通过。
- CLI：`PLICO_7ZZ=/tmp/7zun/7zz plic a /tmp/p8out.7z /tmp/p8src --solid --level 9` → `7zz l -slt` 得 `Solid = +`；同参数不加 `--solid` 得 `Solid = -`；解回后文件 `cmp` 一致。
- GUI 端到端：设置里把格式切 7Z、档位拖到极限、打开固实，截图确认三处 UI；`prefs.json` 落盘 `level:4 / solid:true`；主窗「选择文件…」选两个 300 KB 随机文件压缩，产物 `归档.7z` 在 `7zz l -slt` 里是 `Solid = +`，条目 `a.bin`、`b.bin` 齐全；再把设置里的格式改回 ZIP，主窗口右上角徽标即时从 7Z 变 ZIP（跨窗口同步生效）。

## P9 钥匙串、加密分卷、全选（2026-12-13）

三件事一起做，都是「上一轮明确欠着」的：

- **密码迁钥匙串**：`prefs.json` 不再存明文。Rust 侧新增 `src-tauri/src/keychain.rs`，走系统 `security` 命令（`add-generic-password -U` / `find-generic-password -w` / `delete-generic-password`），服务名 `app.plico.desktop`、账号 `compress-password`。没有引 `security-framework`：只有存/读/删三件事，多一个 FFI 依赖不值当，出问题还能在终端里照着复现。
  - 偏好字段从 `password: String` 换成 `remember_password: bool`；压缩时前端**不传**密码，后端在 `create_archive` 里判 `rememberPassword` 再去钥匙串取。
  - 旧数据迁移：`password` 字段保留成只读别名（`skip_serializing`），`load()` 读到非空就写进钥匙串、把文件重写一遍抹掉明文；`legacy_password_is_never_written_back` 测试盯着「序列化结果里不能有 password / 明文」。
  - 设置面板：输入框变成「写入通道」，回车/失焦即存钥匙串并清空输入框；已保存时输入框显示「已保存在钥匙串，输入新密码可替换」，右侧多一个「清除」按钮。密码读写失败会在提示行里显示原因，不静默。
- **加密 7z 分卷**：上一版这里是硬拒绝（「这种 7z 写入方式暂不支持分卷」）。现在 7zz 先写整包，`create()` 的统一后处理再按 `split` 切成 `.001/.002`，读取侧本来就是「按段拼接再解密」，所以两边自然对上。顺手把 `OutputFormat::SevenZ.supports_password()` 改成 true（能写靠的是内置 7zz，不是 sevenz-rust），并把删源从 writer 里挪回 `create()` 的统一后处理——切分完才删，中途失败不会丢源。
  - `p9.rs` 的 `encrypted_7z_split_roundtrip`：1 MB 伪随机数据 + 512 KB 一段，断言切出 ≥2 段、每段不超限、整包已被删除、第一段当入口能列出条目并逐字节解对，错误的密码必须报错。
- **P7c 的尾巴：全选 / 取消选择**：新命令 `archive_paths` 复用 `view_indices`，返回当前视图（筛选、排序、折叠都算）里的全部**文件**路径——目录不单独返回，勾选状态由子孙推出。底栏在 `total > 0` 时显示「全选」（已选状态换成「取消选择」）。
  - 踩坑：完成文案原来先判 `outputs.length > 1` 再判 `parts > 1`，而分卷时 outputs 同样多于一条，于是「切成 2 段」被显示成「已分别创建 2 个包」。改成先判 `parts`，标题也把 `.001` 去掉，回到整包名。

**验证**：

- `cargo test --workspace` 全绿（新增 `p9.rs` 1 项、`prefs` 迁移测试 1 项），`npm run build` 通过，`.app` 重打包。
- 迁移：手写 `password: "legacy-9000"` 进 `prefs.json` 再启动 → 文件里 `password` 键消失、`rememberPassword: true`，`security find-generic-password` 能读回 `legacy-9000`。
- 端到端：设置里格式 7Z + 分卷 1 MB（偏好走 keychain 里的密码），主窗选三个 400 KB 文件压缩 → 产物 `归档.7z.001`（1 MB）与 `.002`（148 KB）；`7zz l -slt -plegacy-9000` 显示 `7zAES`、条目齐全；`7zz t -pwrong` 报错。
- 全选：`/tmp/demo.zip`（101 条目，其中 12 个目录）点「全选」得「已选 89 项」，点「取消选择」回到 101 个条目。
- 清除：设置里点「清除」后 `security find-generic-password` 报 item not found、`rememberPassword: false`。

**补：逐条勾满目录自动转勾满（2026-12-13）**

P7b 留下的第二个尾巴。之前把 `src/stores` 里的文件一条条勾上，目录只会一直是半勾——因为选中集里存的是三条具体路径，没人替它归纳。

- 新逻辑在 `BrowseApp.vue`：勾上文件后拿它的祖先目录链（浅→深）依次检查，某目录下的**全部文件**都在选中集里，就把这些路径换成一个目录前缀；上层目录先收掉，下层自然被覆盖，不用重复展开。
- 「全部文件」通过 `filesUnder(dir)` 拿，按归档缓存住（`filesCache`，换包时清空），50k 条目的包也不会因为勾一下就翻整包。
- 「全选」同样跑一遍收敛：否则全选后所有目录都停在半勾。现在 `/tmp/demo.zip`（101 条目 / 12 个目录）全选显示「已选 5 项」（5 个顶层目录），目录行全部是勾满。
- 顺手修了前缀比较的边界问题：目录前缀不带尾斜杠，`startsWith("src")` 会把 `src2.txt` 也算成已选。`pickState` 与 `isPicked` 都改成 `path === prefix || path.startsWith(prefix + "/")`。

验证：清空选择后逐条勾 `prefs.ts / tasks.ts / update.ts`，勾到第三条时 `stores` 变成勾满、底栏从「已选 3 项」变成「已选 1 项」（即 `src/stores` 这一个前缀）。

## P10 GBK 条目名、任务并发上限（2026-12-13）

两件都是「跟别的工具对比时最扎眼」的差：

- **GBK 条目名**：Windows 上的中文压缩工具很常见地直接把 GBK 字节写进 zip、不置 UTF-8 标志位，以前 `zip` crate 的 `name()` 走 CP437 兜底，中文名全是问号或乱码，列表里认不出、按名字精确取单条也匹配不上。现在 `zip_reader.rs` 统一用 `name_raw()` 自己解码：先当 UTF-8，失败再按 GBK（`encoding_rs::GBK`，GB18030 解码器）解一次，仍失败才落到替换字符。列表、解压、按名匹配三处共用 `decode_name`，不会出现「列表里是中文、解压出来是乱码」。
  - 依赖只加 `encoding_rs`（无 C 依赖，体积几十 KB）。
  - 测试 `tests/p10.rs` 手工拼一个 store 方式的最小 zip（本地头 + 中央目录 + EOCD，自己算 CRC32），条目名用 GBK 字节且不置 UTF-8 位：断言列表能读出 `文档/说明.txt`、`数据.bin`、`plain/ascii.txt`，整包解压后路径和内容都对，`only = ["文档/说明.txt"]` 能精确命中。
- **任务并发上限**：以前 `compress()` / `extract()` 拿到路径就直接 `invoke`，同时丢十个包就是十个引擎进程一起抢磁盘。现在任务先进队列（`status: "queued"`，行里显示「等待中…」，可取消），`pump()` 按偏好里的「同时进行的任务」（1–4，默认 2）逐个启动；任何任务 done / failed / cancelled 后再 pump 一次接着补位。
  - 任务 id 与后端 jobId 解耦：排队时只有本地 id，真启动后拿到 jobId 记在 `task.jobId`，事件侧按 `jobId ?? id` 找任务。
  - 队列顺序按入队先后（`tasks` 数组是新的在前，所以取末尾那个 queued），先来的先跑。
  - 取消排队中的任务只丢闭包，不必惊动后端；`clearFinished` 只清已结束的，排队的留下。
- **顺手修**：0 字节文件不产生数据块回调，全是空文件的包（脚本生成的目录树很常见）进度条一直停在 0%。`zip_reader` 每收一个条目补报一次进度，现在能看到 `2% · file_00990.txt`。

**验证**：

- `cargo test --workspace` 全绿（新增 `p10.rs` 2 项），`npm run build`（vue-tsc）通过，`.app` 重打包。
- GBK：`python3` 手拼 `/tmp/gbk.zip`（3 条，前两条中文名用 GBK 字节），`unzip -l` 显示乱码，Plico 浏览窗正常显示「说明.txt / 数据.bin / ascii.txt」。
- 并发：偏好设 1，连开 `q1/q2/q3.zip`（各 5 万条目）→ q1 显示 `2% · file_00990.txt`，q2/q3 显示「等待中…」；q1 结束后 q2 自动接上。

## P11 加密文件名、任务暂停、系统通知（2026-12-13）

上一轮遗留的三个「要不要做」的问题，这轮直接落地了两件、定了一件：

- **7z 加密文件名（`-mhe=on` 写入）**：以前这里是硬编码 `-mhe=off`，注释写着「sevenz-rust 解不了加密头」。实际写一遍读一遍——`open_with_password` 能正常列出条目、解出内容，错密码也会明确报错，那条注释是过时的假设。现在 `CreateOptions.header_encryption` 打开就传 `-mhe=on`（没有密码时忽略），设置面板多一个「加密文件名（7z）」开关，CLI 加 `--encrypt-header`。
  - 顺带补了 `plic l -p <密码>`：加密头的包不给密码连条目名都读不出来，列表命令没密码入口等于没法用。
  - 测试 `tests/p11.rs`：写一个 `-mhe=on` 的包 → 无密码打开 `entries()` 必须为空且 `header_encrypted` 为真 → 带密码能列出 `a.txt`/`b.txt` 并逐字节解出 → 错密码必须 `Err`。
- **任务暂停**：后端 `Jobs` 从 `Arc<AtomicBool>` 换成 `JobControl { cancel, paused }`，`should_cancel` 回调在暂停时原地 40ms 轮询等恢复——引擎侧一行不改，停点落在条目/块边界上。取消会顺手解掉暂停，否则卡在暂停里永远收不到取消。
  - 前端 `TaskStatus` 多一个 `paused`，任务行右侧多一颗 ⏸ / ▶，暂停时进度条保留、副标题写「已暂停 · 手头这一条写完就停住」；暂停中的任务仍占并发名额，恢复后重新 `pump()`。
- **系统通知**：接入 `tauri-plugin-notification`，任务跑完且窗口不在前台时发一条（「已创建 x.zip」/「已解压 x.zip（N 个文件）」），前台就不打扰。首次触发会走 macOS 的授权提示。
- **两个明确不做的**（这轮只给结论，不写代码）：
  - **RAR 写入**：RAR 的压缩编码是 RARLAB 私有的，开源的 `7zz` 只能解不能压；要写得随包分发 RARLAB 的 `rar` 命令行（许可不允许随商业应用再分发）。所以 Plico 不内置 RAR 写入。Keka 能做 RAR 写入也是因为它调的是用户自己装的 `rar`——这条已在 2026-12-14 跟进（见文末「RAR 写入」），做法与 Keka 一致：系统里有 `rar` 才提供这个格式。
  - **QuickLook 插件**：需要单独一个 `.appex` 扩展 target（Xcode 工程 + 扩展签名 + 系统注册），不是加个 Rust 模块能解决的；按现在的 ad-hoc 签名分发方式，装进去也不会被 QuickLook 认。放到有 Developer ID 之后再做。

**验证**：

- `cargo test --workspace` 全绿（新增 `p11.rs` 1 项，`p2.rs` 的 `CreateOptions` 初始化补字段），`npm run build`（vue-tsc）通过，`.app` 重打包。
- 加密头：设置里勾「加密文件名（7z）」+ 钥匙串已存密码，拖 `/tmp/mhesrc2` 压缩 → `7zz l -p"" /tmp/mhesrc2.7z` 报错（无密码读不到），`7zz l -slt -pplico-123` 显示 `Method = LZMA2:18 7zAES` 且条目齐全，`plic l -pplico-123` 能列出 5 条，不带密码 0 条。
- 暂停：5 万条目的包开跑，点 ⏸ 后文件数停在 21434 不动、副标题变「已暂停」，点 ▶ 后继续增长；点 ✕ 能正常取消。
- 通知：任务完成时窗口不在前台，系统弹出「Plico 通知」授权（截图见会话），允许后即是横幅。

## 补：设置面板控件交回系统绘制（2026-12-13）

设置面板里的下拉框和输入框原来是自定义的深色方块（`#3a3a3f` + 1px 描边 + 5px 圆角），箭头、按下高亮、焦点环全是自己画的近似值，跟系统里其它 App 的 popup button 一比就露馅。

- `.popup` / `.num` / `.text` 改回 `appearance: auto`，圆角、双箭头、按下高亮、焦点环都由 AppKit 画。
- 面板底色是固定的深色，所以显式声明 `color-scheme: dark`：浅色系统外观下原生控件也不会被画成白底。
- 只保留宽度、字号、内边距这类布局约束，不再覆盖背景和描边。

验证：设置窗口截图（`docs/p12-settings.png`）里语言、同名策略、默认格式、并发数、符号链接五处下拉框都是系统 popup button 的形态，分卷的数字框也跟着变成原生输入框。

## P12 元数据保真（2026-12-13）

解压出来的东西要跟原来一样，这条以前只做了一半：条目表里读到了时间和权限，写盘时一个都没还原。

- **修改时间**：新增 `plico-core/src/meta.rs`，`apply_metadata(path, mode, mtime)` 用 `utimensat` 回填 mtime（只改 mtime，不动 atime）。zip / 7z / tar 家族 / tar 内层、gzip 单流全部接上。gzip 额外读文件头里的 MTIME 还原；写 `.gz` 时也把源文件时间写进头（`GzBuilder::mtime`），否则永远是 0。
- **zip 写入带时间**：`SimpleFileOptions` 之前没设 `last_modified_time`，库里默认 1980-01-01——自己压的 zip 解出来全是这个日期。新增 `zip_time.rs` 做 Unix 秒 ↔ DOS 时间戳双向换算（含时区偏移），写入时逐条带上。
- **目录时间**：目录的 mtime 会被「往里写文件」这个动作刷掉，所以 `DirStamps` 把这些目录攒起来，全部写完再倒序回填。
- **zip 权限位**：`unix_mode()` 之前读了没用，解压后不 `chmod`，解出来的 `.sh` 没有执行位。现在跟 tar 一样走 `apply_metadata`。7z 的 Unix mode 存在 Windows 属性的高 16 位（`0x8000` 标记），能读到就还原；7-Zip 的 macOS 版根本不写这个字段，所以自己压的 7z 仍然只有 644/755 的默认值。
- **空目录**：压缩时目录从不写成条目，空文件夹整个消失（`tar` / `zip` / 内置 7z writer 都一样），解压侧也补不出来。现在 `Candidate.is_dir` 标记目录条目，三个 writer 分别用 `add_directory` / `append_dir` / 空壳 entry 落盘；7z 读取器在解压成功后按条目表补建（`for_each_entries` 不会把无内容的目录交给回调）。
- **根目录整体改名**：目录条目参与冲突消解后暴露了一个更糟的问题——`src` 撞名被改成 `src (1)`，里面的文件却还按 `src/...` 写，结果是空目录加一堆散落在原处的文件。新增 `plan_root()`：整包只有一个顶层目录、且目标已有同名目录时，把根目录整体映射成 `src (1)`，子条目跟着走；策略不是「保留两者」时不动。空壳目录（只有目录没有文件）直接复用，密码打错重试不会一路 `(1) (2)`。
- **空目录不带展开三角**：有了目录条目后列表里会多出空文件夹行，箭头点了没反应。浏览窗打开时顺带拉一次全量路径算出「有子项的目录」，条目超过 2 万条就不算、退化成全部显示箭头。
- **目录冲突只合并不改名**：目录撞名时按 `Overwrite` 解析，避免出现 `sub (1)` 这种被子文件带出来的怪名字。

测试 `crates/plico-formats/tests/p12.rs`：zip 时间+执行位、tar 时间、7z 时间、目录时间、空目录往返、根目录整体改名；`p2` 里两处旧断言跟着改了（重复解压现在是整体落 `docs (1)`，不再是逐文件 `a (1).txt`）。

## P13 解压到…、同名询问、WinRAR 分卷（2026-12-13）

三件都是「别人这么做、我们没有」的功能债。

- **解压到…**：文件菜单新增「解压到…」（`Cmd+Shift+E`），先选包、再选落点，解出来的东西直接放在挑的目录里，不再套一层同名文件夹；归档浏览窗的底栏也加了同名按钮，只解当前勾选的条目。后端 `extract_archive` 早就支持任意 `dest`，缺的只是入口。
- **同名询问**：`ConflictPolicy` 增加 `Ask`，设置里的「同名文件」多一档「每次都问我」。撞名时解压线程停下来发 `job://conflict`，前端弹窗给「跳过 / 保留两者 / 替换」，勾上「其余同名文件都这样处理」后同一个任务不再逐条问。等答复期间每 200ms 醒一次看有没有取消，超过 120 秒没人理按「保留两者」收场；CLI 和 URL 方式解压没有询问通道，`Ask` 自动退化成「保留两者」。核心的询问点集中在 `ExtractOptions::target()`，四个读取器都走它，不再各自读 `options.conflict`。
- **WinRAR 分卷**：`split_parts` 重写，现在认四种命名——`a.zip.001…`、`a.part1.rar / a.part01.rar`、`a.z01… + a.zip`、`a.rar + a.r00…`；打开中间任意一段也能从第一段找起。老式 `.z01` 跨卷的最后一段是 `.zip`，拼接顺序要把它排在最后，这点单独有测试兜着。

测试：`crates/plico-formats/tests/p13.rs` 六个用例覆盖四种分卷命名和「单个文件不当分卷」；`plico-core` 里补了 `Ask` 有无回调两种分支。GUI 实测：把偏好设为「每次都问我」后解压撞名包，弹窗出现、勾选「都这样处理」点「保留两者」，第二个文件没有再问，落盘 `run (1).sh`、`a (1).txt`。

## P14 通知授权、速度与剩余时间、手动校验、条目拖出（2026-12-13）

四项都是「用久了才会发现少」的细节。

- **系统通知授权**：`tauri-plugin-notification` 在桌面端把 `permission_state()` / `request_permission()` 写死返回 Granted，用户在系统设置里把通知关掉后，应用仍然以为发得出去，通知就静默消失。新增 `src-tauri/src/notify_auth.rs`（仅 macOS），直接用 objc2 问 `UNUserNotificationCenter`：`status()` 走 `getNotificationSettingsWithCompletionHandler`、`request()` 走 `requestAuthorizationWithOptions`，都带超时；另给 `open_notification_settings()` 打开通知面板。设置里的「系统通知」一行按真实状态显示「已开启 / 已被关闭（去系统设置…）/ 尚未授权（允许…）」。
- **速度与剩余时间**：之前进度条只有一个百分比，长得慢也看不出是不是卡住。后端新增 `ProgressEmitter`，80ms 节流 + 指数滑动平均算速度，速度够快（>64KB/s）时给出剩余秒数；前端任务行在按钮前显示「1.2 MB/s · 剩余 12s」，只在运行中显示。
- **手动校验**：菜单「校验归档…」（`Cmd+Shift+K`）选包后走 `plico_formats::verify` 全量读一遍，结果用 toast 报；归档浏览窗底栏也有「校验」按钮，结果显示在状态行。
- **条目拖出到访达**：接 `tauri-plugin-drag`，按下行后移动超过 5px 起拖，先把选中条目解到临时目录（复用原有 `prepare_drag`），再交给系统拖拽会话，图标是画在 canvas 上的一张纸。纯点击不受影响（拖动后吞掉一次 click）。

**代价与取舍**（改动比预期深）：

- `drag` 2.1.1 依赖老的 gtk 0.18，加进来后整个 workspace 的 `tauri` 被解到 2.12.7（原来是 2.13.0），前端 `@tauri-apps/api` 跟着锁到 2.12.5、`@tauri-apps/plugin-dialog` 锁到 2.8.4，否则 `tauri build` 的版本一致性检查直接拦下。
- tauri 2.12.7 没有 `PredefinedMenuItem::delete`（2.13 才加），编辑菜单里的「删除」项只能先去掉；⌘⌫ 在文本框里的行为待观察。
- 为腾磁盘清过一次 `target/debug` 增量缓存（当时根卷只剩 125Mi，构建直接报 No space left）。

## 浅色模式（2026-12-13）

主窗口一直是写死的深色（`#232326` + 一堆 `rgba(255,255,255,α)`），系统是浅色外观时整块面板仍然黑着。改成跟系统外观走：

- `styles.css` 里补一组新的全局变量：`--ink-rgb`（墨色，深色下 `255 255 255`、浅色下 `0 0 0`）、`--bg-window`、`--bg-elevated`、`--scrim`、`--shadow-pop`，并在 `prefers-color-scheme: dark` 里给回原来的值。
- 组件里的字色、描边、hover 一律从 `rgba(255,255,255,α)` 换成 `rgb(var(--ink-rgb) / α)`，透明度一点没改，所以深色下渲染结果和改之前一致。
- 面板底色 `#232326` / `#2c2c30` 换成 `--bg-window` / `--bg-elevated`；遮罩、弹窗投影也变量化，浅色下投影从 0.55 收到 0.18。
- 空态那个压缩包图标原本是写死的几层灰，改成用墨色透明度叠出来，浅色下自动变成浅灰。
- 设置面板原来显式 `color-scheme: dark`（为了让原生下拉框走深色），改成 `light dark`，否则浅色下原生控件还是黑的。

验：把本机外观切到浅色（用 `defaults write app.plico.desktop NSRequiresAquaSystemAppearance -bool YES` 只影响本应用，不动系统）截图核对主窗、浏览窗、设置窗；核对完把这个 key 删掉。深色下的数值与改之前完全一致，靠变量映射保证。

## 压缩预设（2026-12-13）

格式、档位、固实、分卷、是否跳 Mac 元数据、写完回读、符号链接策略——这套参数每次都要去设置里重调，攒成一条预设直接选。

- 后端 `src-tauri/src/presets.rs`：单独落 `presets.json`（不塞 prefs，条目多了不该拖着偏好文件一起走），进程内缓存一份列表；`presets_list` / `presets_save` / `presets_delete` 三个命令都回整份列表。id 用时间戳生成，`sanitize` 把格式、档位、分卷、链接策略收回合法值，读坏了当没有。
- 前端 `stores/presets.ts`：列表镜像 + `apply()` 把预设灌进偏好（只改偏好，不写回预设文件，用户随后手调也成立）+ `currentAs()` 从当前偏好攒一条。
- 界面：右上角格式菜单下半截加「预设」区，一行两行文本（名字 + 格式 · 档位 · 固实 · 分卷 · 加密文件名），当前偏好与之完全一致的打勾；行尾 hover 出 ×，删掉；「将当前设置存为预设…」就地变成输入框，回车保存，默认名是「格式 + 档位」。菜单加了 `max-height: calc(100vh - 56px)`，窗口矮的时候整块可滚，不然存为预设那行会被窗口底边切掉。

验证：菜单里存「备份 7z 极限」→ 切回 ZIP → 点预设，格式回到 7Z 且勾选跟着走；再删掉，`presets.json` 回到 `[]`。

## 队列排序与插队（2026-12-13）

并发满了之后，排队的任务只能干等，想先跑后面那条没有办法——Keka 也没有，但这一条是队列本身该有的。

- 顺序语义改了：`tasks` 数组顺序就是执行顺序，`enqueue` 从 `unshift` 改成 `push`，`pump()` 取「第一个 queued」而不是「最后一个」；列表自上而下 = 先跑在上，新任务追加到底部，已结束的留在原位不再跳来跳去。
- `move(id, index)`：只在 `status === "queued"` 时接受，splice 摘出再插回；`prioritize(id)` = 找到第一个 queued 的下标再调 `move`。
- 拖拽：按下排队行记 Y，移动超过 4px 才算拖动（纯点击不受影响），拖动中每次 `pointermove` 用各行的中线算出插入位，实时调 `move()`；`setPointerCapture` 兜住拖出行外的情况；拖完吞掉一次 click，免得触发「点按在访达显示」。
- 插队按钮：排队行 hover 时在右上角浮出一颗 ↑，点一下到队首。
- `trim()` 顺手改对：原来是超 30 条直接截断，会把排队中的任务一起砍掉；现在只摘最早的 `done / failed / cancelled`。

已知：拖拽这条交互没能在自动化里验完（Plico 窗口被前台窗口盖住时 `app.drag` 直接拒绝，合成鼠标事件又不被 WKWebView 接收），靠人工试。插队链路已实测：并发 1 时点 d4 的 ↑，d4 从第三位跳到 d2 前面并随后接管执行。

## 断点续传（2026-12-13）

解压一个几十 G 的包要跑十几分钟，中途退出、崩溃、被系统杀掉，之前是全白干——重来一遍还得占同样久的磁盘。这一轮给解压加了账本。

- 账本落在 `~/Library/Application Support/app.plico.desktop/jobs/<jobId>/`：`meta.json` 记源、目标目录、冲突策略、开始时间；`done.log` 每写完一个条目追加一行（归档内路径），攒 8 条落一次盘。
- 任务成功结束时整目录删掉；失败或取消留着。一个条目都没写成（密码打错、包坏了）的记录不算数，`jobs_pending` 读取时顺手清掉，不留垃圾。
- 启动时前端调 `jobs_pending` 扫一遍，任务列表顶部摆一行「上次没解完 “x.7z” · 已解 80 项」，点「继续」就从断点接着解，点 × 丢掉这条记录。中途取消任务也会就地刷新出这一行。
- 续跑是**条目级**：`ExtractOptions` 新增 `skip_entries`（已写完的集合）与 `on_entry_done`（记账回调）。zip / tar 家族 / 7z 的循环在净化、`accepts` 之后判一次 `is_done` 就直接跳过，写完一个条目回调记账；RAR 走 7zz 暂存再搬运，跳过落在搬运那一步（重解到暂存这一步躲不掉，RAR 只读、量很小，先这样）。
- 续跑时冲突策略强制成覆盖：已完成的条目被 skip 集合挡掉，剩下的条目上次压根没落地，不存在撞名；如果沿用原来的 `Rename`，反而会因为目标根目录已经存在（就是上次建的）把整包解到 `x (1)` 里去。`plan_root` 也因此不会介入。

取舍与已知边界：

- 只做了解压侧。压缩是整包重写（7z 还走 CLI），续传等于重写，没有意义；真要续，得先改 writer 支持固定条目表，收益不值得。
- 账本按条目记，不按字节。单个超大文件（比如一个 20G 的 tar 成员）中断后仍要重解这一条——条目是写入的原子单位（临时文件 + rename），按字节续传要动每个 reader 的写入路径。
- 上次解压如果因为根目录撞名被改名到了 `x (1)`，续跑会回到 `x`：剩下的条目落在原名字下，已在 `x (1)` 里的那批留在原处。极端情况，不做特殊处理。
- 加密包在密码还没到位的阶段就中断，续跑仍会先要密码；密码错的那次没有条目落盘，账本会被清掉。

测试：`crates/plico-formats/tests/resume.rs` 两个用例——半量 skip 时「跳过的 + 补写的」等于整包条目数、且被跳过的文件确实没被重写；全量 skip 时一个条目都不写。GUI 实测：480 个条目的 `big.tar.gz` 解到第 80 个时退出应用，重启后出现续传行，点「继续」得到「已解压 400 个文件 · 跳过 80 个」，磁盘上 480 个文件齐全、账本目录被清空。

## 批量建包（2026-12-13）

一次拖进十个文件夹，Keka 是每个各打一个包；我们之前只有 CLI 的 `--each`，GUI 一律合成一个「归档.zip」。这一轮把批量补齐，并且让它经得起一半失败。

- 偏好多一条 `each_source`（默认关），设置面板「压缩」区加「多个项目时各自成包」，文案点明「关着会合成一个包」。开关即时生效，不重启。
- `tasks.compress()`：`prefs.eachSource && sources.length > 1` 时把 `each` 传给后端，任务名变成「批量建包（N 项）」，`batchSize` 跟着任务走（完成时靠它判断这批的语义，而不是数产物个数——一个源失败时产物会少一个）。
- 后端 `create_each` 改成容错循环：`Cancelled` 整批停；其它错误只 `failed += 1` 继续下一个源；一个包都没建出来时返回错误，免得界面打勾说「已创建 0 个包」。`CreateReport.failed` → `JobDone.failed` 一路带到前端。
- 完成提示分三种：分卷（`parts > 1`）、批量（有 `batchSize`）、单包。批量成功报「已分别创建 N 个包」，有失败报「已分别创建 N 个包 · M 个失败」；标题就是「批量建包（N 项）」，不再套一层「创建 “…”」。任务行的落点改成第一批产物所在目录，点一下定位过去。
- 顺手修了「一次选多个文件用 Plico 打开」的老问题：`RunEvent::Opened` 原来每个路径单独 emit 一次，窗口还没加载完的那几次直接丢（实测三个路径只进去最后一个）。现在路径先进后端队列 `PendingFiles`，事件只发一个 `plico://pending` 信号，前端把整批 `take_pending_files` 取走再交给 `tasks.accept()`——既防丢，也让「各自成包」真正拿到一批，而不是被拆成几次单个处理。

验证：

- `crates/plico-formats/tests/batch.rs` 三例：三个源出三个包且各自只装自己那一支、不留合集占位；一个坏源只计失败、好源照建；全失败报错。
- GUI 实测（`open -g -a Plico.app /tmp/bt/a /tmp/bt/b /tmp/bt/c`）：开关开 → `a.7z`/`b.7z`/`c.7z` 各含自己那支，列表一行「批量建包（3 项）· 已分别创建 3 个包」；开关关 → 单个「归档.7z」。设置面板里勾选落盘为 `eachSource: true`。

已知：失败那一路只做了单元测试，没在 GUI 造出一个真失败的源（`chmod 000` 会让 `open` 命令在系统层就先失败），完成提示的「M 个失败」文案未经实机触发。

## 7z 解压改走 7zz（2026-12-14）

7z 的 LZMA/LZMA2 解码是纯 CPU 活。之前解压走 sevenz-rust 单线程逐条读，一个包再大也只吃一个核；7zz 按块开线程，同一份物料上 CPU 时间差 5 倍以上。写入早就用 7zz 了，这次把**读取侧的解压与校验**也接过去，纯 Rust 的 reader 保留给列目录与预览（读条目表不需要解内容）。

- `sevenz_reader::extract` 先找 7zz：找得到就走 CLI，找不到退回原来的纯 Rust 路径——不随包 7zz 的构建仍然能解，只是慢。
- **两条路按「会不会撞名」分**：
  - 直解：没有任何条目会在目标里撞到已存在路径时（全新目标，或策略是覆盖），7zz 直接 `x` 到目标目录。少一份暂存体积、少一次搬运。
  - 暂存：可能有冲突、只解部分条目、或带续传排除集合时，先解到 `dest/.plico-7z-<pid>-<ts>` 再逐条按策略搬（`stage.rs::merge_stage`，与 RAR 共用同一套搬运逻辑）。路径净化、冲突改名、续传记账都还在 plico-core，行为与纯 Rust 路径一致。
- 7zz 不建「只有目录项、没有文件」的空目录（裸 `7zz x` 也不建），直解完按条目表补一遍，并把目录 mtime 倒序套回去；文件的权限位与 mtime 由 7zz 自己保留（实测 0755 / 0600 / 2020 年的时间都还原了）。
- 直解失败或被取消时，把「本次之前不存在的顶层项」整棵删掉——7zz 一个进程写完，中途挂掉会留半截文件，不清掉下次重来就撞上半成品。
- 校验（`verify`）也改走 `7zz t`，多核跑完再回结果。

顺手修掉一个老 bug：**7zz 的 `-p` 不带值只认终端输入**，用管道喂 stdin 会被当成空密码。RAR 之前一直是这么递密码的，等于加密 RAR 一解就报密码错；现在密码拼进参数（`-p<secret>`），与 7-Zip 官方命令行一致。代价是进程存活期间密码对 `ps` 可见，这条写在这里备案。

实测（M 系列 Mac，同机同盘）：

| 物料 | 纯 Rust | 走 7zz | 倍数 |
| --- | --- | --- | --- |
| 600 MB 可压文本，8 个块（非固实） | 1.62 s / CPU 1.44 s | 0.40 s / CPU 0.31 s | 4.1× |
| 1.2 GB 混合（含 40% 随机数据） | 4.7 s / CPU 3.0 s | 5.1 s / CPU 0.53 s | CPU 少 5.7×，墙钟被磁盘写限住 |

后一种是极端对照：输出量大到磁盘成为瓶颈时，换 7zz 也快不了多少；但真实包大多是有压缩率的（上表第一行），CPU 才是瓶颈。

回归：`crates/plico-formats/tests/p16.rs` 六例——全新目标直解（含空目录、权限、mtime）、撞名保留两者（老目录不动、新内容落到 `docs (1)`）、只解指定条目、加密 7z 对错密码、7z 续传跳过、7z 分卷。GUI 实测：600 MB 的 `x.7z` 解出 8 个文件、无临时目录残留；再解一次撞名，落到 `src (1)`，原目录未动。

已知边界：

- 直解这条路没有逐条目记账，中断后账本里一条都没有，续传等于整包重来；要条目级续传得让 7zz 解到暂存再搬（`skip_entries` 存在时自动走那条）。
- 固实（solid）7z 是一个大块，7zz 也只有一个线程在解，换过来只有常数级收益。
- 符号链接由 7zz 按 Unix 语义还原（建真链接），纯 Rust 路径没有这条能力，两者行为不同。

## RAR 写入（2026-12-14）

RAR 是专有格式，7-Zip 只有解压代码（unRAR 许可也明令不许拿它重建压缩算法），所以写入这条唯一的路是**调 RARLAB 官方的 `rar` 命令行**。`rar` 的许可不允许随应用分发，因此做成「系统里装了就用、没装就不摆这个选项」：

- 后端新增 `rar_cli.rs`：`find_rar()` 依次看 `PLICO_RAR_CLI` 环境变量 → 可执行文件同级 / `../Resources/rar` / `../Resources/binaries/rar` → `PATH` → `/opt/homebrew/bin/rar`、`/usr/local/bin/rar`、`/Applications/rar/rar`。找不齐就给一句能照做的提示（去 rarlab.com 下 macOS 版，或 `brew install --cask rar`），而不是笼统的「不支持」。
- 新增命令 `rar_available`：前端拿它决定格式下拉里要不要出现 RAR（`formats.ts` 的 `FORMATS` 里已有这一项，`KekaWindow.vue` 与 `SettingsDialog.vue` 按可用性过滤）。
- 写入在 `create_one` 里**提前分流**：`rar a -r -y -idp -m<N> [-s] [-ol] [-x…] [-p/-hp<secret>] [-v<bytes>b] <archive> <names…>`，cwd 切到源的父目录、名字按 `work_dir_and_names` 算，包里路径与 zip / 7z 一致（`docs/a.txt`）。分卷、固实、加密头全部由 `rar` 一次做完，不再走「写完再切分」那套后处理；`verify` 与 `delete_source` 在分支内自己收尾（失败会把已产出的卷一起删掉）。
- 压缩等级 0–9 映射到 RAR 的 `-m0..-m5`：`min(5, level*5/9)`。符号链接 `Store` 的校验从「只允许 7z」放宽到「7z 或 rar」（`-ol`）。
- **进度**：`rar` 没有百分比输出（`-idp` 在非 tty 下也只吐逐条 `Adding … OK`），因此按逐条命中累加文件数与字节，名字→大小的表在写之前先走一遍。
- **分卷命名**：新版 `rar` 产出 `x.part1.rar`（不补零），老版是 `x.part001.rar`，收集时两种都认，`parts` 按实际卷数报给界面。

顺手修的两个读侧问题（都是这轮实测撞出来的）：

- `materialize` 之前把 RAR 分卷**拼成一个大文件**再读，而 RAR 卷头写着「后面还有卷」，拼出来的东西 7zz 直接报头错。改为 `rar_volume_head()` 还原到首卷（`.part1.rar` / `.part001.rar` / `.r00` 前面那个 `.rar`），交给 7zz 自己顺着读。
- `rar_reader::run`（列目录、校验）还在用「裸 `-p` + stdin」递密码，等于加密头包永远解不开；改成 `-p<secret>`。另外条目加密但没给密码时**直接报缺密码**，不再让 7zz 去读终端（非交互下会吐一句 `Break signaled`）。

测试：`crates/plico-formats/tests/rar_write.rs` 四例——写成普通包并读回（含空目录）、内容加密 + `-hp` 加密头（对/错密码）、分卷（`.part1.rar` 命名 + 从首卷读回 4 MB）、找不到 `rar` 时的提示文案。没装 `rar` 的机器上这些用例自动跳过（`PLICO_RAR_CLI=/path/to/rar` 才跑）；`p13` 里三例分卷识别随之改成断言「返回首卷路径」而不是「拼字节」。

实测（`/tmp/rarlab/rar`，RAR 7.12 trial）：`docs/` 打成 `a.rar` 后 7zz 能列能解、空目录保留；12 MB 随机数据 `--split 5m` 切成 `sp.part1..3.rar`，从首卷解回 12,000,000 字节且 CRC 对；`--encrypt-header` 的包不给密码时报 `PasswordRequired`、错密码报 `BadPassword`、对密码正常解出 2 个文件。GUI 侧 RAR 选项只在 `rar_available` 为真时出现，本机没装 `rar` 所以界面默认看不到这一项（用 `PLICO_RAR_CLI` 指到试用版可验证）。

已知边界：

- 没有 `rar` 就没有 RAR 写入，这是许可决定的，不是实现取舍；要随包分发得先换掉 RARLAB 的授权。
- `rar` 的 `-v` 只按字节算，界面上「5 MB」这类档位会精确传 `-v5242880b`，与 7z 的进位方式略有差别。
- RAR 分卷不能像 zip / 7z 那样自己切（卷格式有内部交叉引用），所以「分卷」在 RAR 下完全交给 `rar`，7z 那条的 `split_archive` 后处理对它不生效。

## P19 格式面补齐：ISO 只读、lzma / lzip / brotli / lz4（2026-12-14）

按 `docs/plan-2026-12-14.md` 的 P19 落地。四条单流格式都能读写，ISO 只读。

- **探测**（`plico-core/src/detect.rs`）：`Format` 加 `Lzma / Lzip / Brotli / Lz4 / Iso` 五个变体。lzip 认 `LZIP` 魔数，lz4 认 `\x04\x22\x4d\x18`（帧魔数）；ISO 在 512 字节头之外单独 seek 到 32769 读 5 字节比 `CD001`，并要求扩展名是 `iso / cdr / udf`（个别数据库文件也会在 32KB 处撞上这几个字节）。**`.lzma` 与 `.br` 本身没有魔数**，只能按扩展名兜底——错认的代价只是解码器报错，不会误伤别的格式。
- **读取**（`stream_reader.rs`）：`Codec` 扩到 8 个值。`.lzma` 走 `xz2` 的 alone 解码器（13 字节头它自己吃），lzip 走 `lzma-rust2` 的 `LzipReader`（纯 Rust，能处理多成员），brotli 走 `brotli::Decompressor`，lz4 走 `lz4_flex::frame::FrameDecoder`。
- **写入**（`create.rs`）：`OutputFormat` 加四个变体，`write_stream` 补四个 arm。`.lzma` 用 liblzma 的 alone 编码器（字典按等级 1M/8M/32M 分档，避免 9 级白吃 64MB 内存）；lzip 用 `LzipWriter`（`LzipOptions::default()` 已按规范锁死 lc=3 lp=0 pb=2）；brotli 把 0–9 映射到 0–11 的质量档、窗口 22 位；lz4 直接 `FrameEncoder`。三者都显式 `finish()`/`flush()`，不靠 Drop 收尾（否则错误被吞、zstd 那类帧尾还会缺）。
- **ISO**（`iso_reader.rs`，新增）：不自写 ISO9660/UDF 解析，转交随包的 `7zz`。列目录用 `l -slt`，条目预览用 `e -so`，整包解压走 `stage_dir/stage_extract/merge_stage` 那套暂存目录（与 RAR 同款）。顺带把 `7zz` 的调用与 `l -slt` 解析抽成 `cli_list.rs`，RAR 与 ISO 共用，`rar_reader.rs` 里那份重复实现删掉。
- **复合格式**：`tar.lz / tar.lz4 / tar.br / tar.lzma` 不做两层识别——先当单流解出 `.tar`，用户再解一层。这类组合在野外极罕见，为它加一层「解出来再看是不是 tar」的探测不划算（代码与文档里都写了）。
- **入口**：CLI `--format` 收 `lzma / lz / lzip / br / brotli / lz4`；Tauri 的 `create_archive` 同样收；前端 `formats.ts` 的 `FORMATS`、`api.ts` 的 `CreateFormat`、`stores/tasks.ts` 的 `EXT_OF`、主窗下拉与设置面板的默认格式一并补齐；打开对话框的扩展名加 `lzma / lz / br / lz4 / iso / cdr / udf`；`prefs.rs` 与 `presets.rs` 的格式白名单收这四个（否则选完会被 sanitize 悄悄改回 zip）。

测试（`crates/plico-formats/tests/p19.rs`，10 例）：

- 四种单流自往返：写出去 → `open` 读条目 → `read_entry` 比对 → `extract` 落盘比对。
- **双向互操作**：我们的 `.lzma` 用 `xz -dc --format=lzma` 解出来一致；`.br` 用 `brotli -dc`、`.lz4` 用 `lz4 -dc` 同理；反方向，`xz --format=lzip` 与 `lz4` 造的包我们也能读。工具不在的机器自动跳过。
- 单流格式喂目录要给出「文件夹装不下」的明确提示，且不留半成品文件。
- ISO：`hdiutil makehybrid` 造样本（7-Zip 只能读 ISO，造不出来）→ 探测为 `iso` → 列条目 → 读单文件 → 整镜像解压落盘。

已知取舍：

- 本机没有 `lzip` 命令行，lzip 的互操作靠 `xz --format=lzip` 双向验证（已通过）。
- ISO 只读：写侧不提供「打包成 ISO」，需要时用 `7zz a -tiso`（7-Zip 本身也不支持写 ISO，实测报 `E_NOTIMPL`）。

## P20 写侧可靠性：空间预检与残卷清理（2026-12-14）

按 `docs/plan-2026-12-14.md` 的 P20 落地。三条里落了两条，第三条（7z 恢复记录）经实测在 7-Zip 命令行上不可行，改为不实现。

- **空间预检**（`plico-core/src/space.rs`，新增）：`available_space(dir)` 用 `statvfs` 读目标所在卷的可用量，路径还不存在时向上找最近一个存在的祖先（新建包的目标目录往往就是这种情况）；`ensure_space(dir, needed)` 不足时报 `PlicoError::NoSpace`，文案是「空间不足：还差 X（需要 Y，/path 只有 Z 可用）」，退出码 31（沿用 coreutils 的 `ENOSPC` 习惯）。非 unix 平台返回 `None`，不预检也不误报。
- **估算口径**：打包按 `bytes × 1.05 + 64 MB` 留水位（`create_estimate`），因为压缩比不可预知，只能防「明显装不下」；解压按条目表 `total_size` 汇总，再加同档水位。宁可放过临界值，也不要卡住本来能成的任务。
- **插入位置**：解压在 `plico-formats/src/lib.rs` 的 `extract` 里，17 个格式分支统一在 `plan_root` 之前判一次；打包在 `create.rs` 里三处——单流在 `write_stream` 解开目标路径之后、归档主路径在算完 `bytes_total` 之后、RAR 走 `measure_bytes`（借 `collect` 先量一遍，因为 `rar` 是外部进程，没法边写边判）。
- **残卷清理**：`split_archive` 改成先 `split_into_parts` 切完再删整包，中途失败就按 `{index:03}` 逐个删已落盘的卷，不留 `x.zip.001` 这类半套。单包失败路径原本就会删主包，这次一并核对了暂存目录。
- **7z 恢复记录——实测否决**：`7zz` 23.01 与 25.01 执行 `a -rr3` / `-rr3%` / `-rr=3` 一律 `Command Line Error: Too long switch`，`-mrr=3` / `-mre=30k` 一律 `E_INVALIDARG`；`7zz a -h` 与官方 `MANUAL/` 全文都没有 recovery 相关条目；Keka 源码里也 grep 不到。结论是 7-Zip 命令行根本无法创建恢复记录（图形版另有一套内部实现）。因此 `CreateOptions.recovery`、`-rr` 透传、`prefs.recovery`、设置面板档位、i18n 文案、CLI `--recovery` 全部删除，不在产品里留一个永远不生效的开关。真要做只能按 7z 规范自己写 `kRecovery` 流，得单独立期评估。

测试（`crates/plico-formats/tests/p20.rs`，4 例）：

- 改坏包中间一个字节后 `verify` 报损坏。
- 源文件不可读导致打包失败，断言目标目录不留半截包。
- `ensure_space` 传 `u64::MAX / 4` 必报「空间不足」。
- 正常小包不被预检误伤，解压能读回原文。

真机验证：`hdiutil` 造 20 MB 的 APFS 小卷挂在 `/Volumes/PlicoTest`，往里压 40 MB 随机文件，得到「空间不足：还差 84.7 MB（需要 104.1 MB，/Volumes/PlicoTest 只有 19.3 MB 可用）」，卷上没留下任何文件。

已知边界：

- 预检是「开跑前的一次判断」，不是配额；压缩中盘被别的东西占满仍会拿到 `ENOSPC`，只是这种情况不再常见。
- 压缩比没法预估，1.05 这个系数对已压缩素材（视频、图片）偏紧，对文本偏松，只用于挡明显不够的场景。
- 解压的 `total_size` 依赖条目表自报大小，恶意包或格式不规范的包可能少报，此时预检形同虚设，落盘仍是唯一真相。

顺带修掉两处 RAR 写侧的既有缺陷（P20 跑全量测试时暴露）：

- **分卷识别对不上**：`collect_outputs` 用「完整文件名 + `.part`」去匹配，而 `rar` 实际按「去掉 `.rar` 的基名」命名（`x.rar` → `x.part1.rar`），结果分卷包被判成「0 卷」、清理残卷时也删不到。改成按基名匹配，`.part1.rar` / `.part001.rar` 都认。
- **加密头包被当成损坏**：`7zz l` 遇到 `-hp` 包会去读终端，我们把 stdin 设成 null，它拿到 EOF 就报 `Break signaled`，这句不在密码特征词里，于是界面看到的是「归档损坏」而不是「需要密码」。把 `Break signaled` 加入密码特征（仅用于列目录判定的这一步）。
- 顺带把「没有 rar 时的报错文案」那个用例拆成独立测试程序 `tests/rar_missing.rs`——它要改进程级环境变量，和 `rar_write.rs` 的并行用例同进程会互相干扰。

## P21 zip 解压并行化（2026-12-14）

按 `docs/plan-2026-12-14.md` 的 P21 落地。结论先行：**真正的瓶颈不是单线程，是每条目一次 `fsync`**；把两者都处理掉之后，解压快了一个数量级。

测量物料：600 MB 源（4 个 100 MB 文本 + 2000 个 32 KB 小文件）打成 73 MB 的 zip（`7zz a -tzip -mx5`）。测法见 `crates/plico-formats/tests/bench_zip.rs`（`#[ignore]`，`cargo test --release --test bench_zip -- --ignored`）。

| 形态 | 墙钟 | CPU | 并行度 | 吞吐 |
| --- | --- | --- | --- | --- |
| 基线：串行 + 每条目 fsync | 8.54 s | 1.67 s | 0.20x | 70 MiB/s |
| 只去掉 fsync | 1.58 s | 2.20 s | 1.39x | 381 MiB/s |
| 去掉 fsync + 按条并行 | 0.69–0.79 s | 2.38 s | 3.4x | 761–869 MiB/s |

分组看更清楚：只解 4 个大文件 0.55 s → 0.45 s（并行收益有限，本来就接近磁盘带宽）；只解 2000 个小文件 7.53 s → 0.44 s，**17 倍**——瓶颈全在「每个文件一次 fsync」上。

- **去掉逐条目 `fsync`**（`plico-core/src/extract.rs` 的 `write_entry_stream`）：写临时文件 → `rename` 已经保证了「要么完整、要么不存在」，`sync_all` 额外承诺的只是「断电也不丢」，代价是 2000 个文件多出 7 秒。7-Zip 与 Keka 都不这么做。取舍写进代码注释：断电场景的落盘交给系统。
- **按条并行**（`zip_reader.rs`）：zip 没有固实压缩，条目之间天然独立。分两段——先串行规划（撞名策略、目录条目、断点续传跳过都在这一段算，否则并发 `exists()` 会同时看到「不存在」），再按条并行解。每个工作线程自带一份 `ZipArchive`（`zip` crate 的读取接口要 `&mut`，共享得加锁，重开一次只解析中央目录，比锁竞争便宜）。
- **进度与取消**：进度回调不是 `Sync`，只能留在主线程；工作线程把字节数、已完条目丢进原子量，主线程每 50 ms 读一次往外报，同时盯着 `should_cancel` 立一个 `stop` 旗。取消后已落盘的条目保留，临时文件按原路径清掉。
- **同名条目**：串行版本靠「第一个写完后第二个 `stat` 就能看到」自然改名，并行时两条会同时看不到对方，所以在规划阶段自己记一份占位表（`claim`）。实测 `zip` crate 会按名字去重，同名条目根本拼不出来，这条防线实际覆盖的是 `a.txt` 与 `./a.txt` 这种归一化后撞车的情形。
- **打包侧：不换 7zz**。计划里写的是「先做 (b) 直接调 `7zz a -tzip -mmt=on`」，实测在同一物料上 7zz 反而更慢：墙钟 14.68 s、CPU 60.95 s，我们自己的串行 writer 是 5.30 s / 5.15 s CPU（7zz 在这里的 deflate 多线程把 CPU 吃成了 12 倍，产出完全一样 73.4 MB）。所以 zip 写入维持现状；要再快只能自己按条并行压缩再按序写中央目录，那是另一个量级的活，没进本期。

测试（`crates/plico-formats/tests/p21.rs`，3 例）：150 个文件的包解开后逐条比对内容；归一化撞名的两个条目分别落到 `dup.txt` 与 `dup (1).txt`；160 MB 的包解到中途取消，返回 `Cancelled` 且目标目录里没有 `.plico-part` 残留。

端到端复验：`plic extract /tmp/pbench/bench.zip -C <dir>` 进度从 0% 走到 100%，2004 个文件、605 MB 全部落盘，抽检 4 个文件 `cmp` 一致。

计划里的验收口径（「CPU 时间至少降 40%」）**没达成，也不该这么定**：CPU 时间从 1.67 s 涨到 2.38 s，多出来的部分全是并行本身的开销。快的来源是去掉了 I/O 等待，不是少算了 CPU。下一版计划改按吞吐与墙钟定验收。

## P22 信息与引导：归档属性 / 最近记录 / 首启引导（2026-12-14）

按 `docs/plan-2026-12-14.md` 的 P22 落地，三块都做了，实测中另揪出两个真 bug。

**归档属性**（`crates/plico-formats/src/technical.rs`，新增）：头部摘要行从纯文本改成按钮，点开是一块 12 项的面板——格式、条目数、原始大小、压缩后、压缩率、加密、分卷、压缩方法、固实、块数、磁盘占用、首条 CRC。

- 数据源是 `7zz l -slt`，但**只在点开时才跑**（`archive_properties` 命令），不挂在 `archive_info` 上：打开一个 600 MB 的包时多跑一次外部进程，列目录会被拖慢一倍。
- 解析按「第一个 `----------` 之前的归档段」两段走：段内 `Key = Value` 是归档级属性，段后才是条目级，首条 CRC 取条目段第一条。最初把判断写反，`solid` 恒为 `None`，单测 `parses_archive_section` 就是钉这个的。
- 分卷数按命名数卷：`x.7z.001` 与 `x.part1.rar` 是两套风格，先由 `volume_base` 认出基名再数同前缀文件。最初只匹配 `.001` 结尾，RAR 分卷恒报 1 卷。
- zip / tar 这类没有「压缩方法、固实、块数」概念的格式，对应项留空而不是编一个值。

**最近记录**（`src/components/HistoryDrawer.vue`，新增；入口是主窗底部齿轮左边的时钟按钮）：右侧抽屉 + 半透明遮罩，两 tab（打开过 / 压缩过），搜索按名字或路径过滤，按「今天 / 昨天 / 本周 / 更早」分组。点一条：打开过的进浏览窗，压缩过的在访达里显示；行内 hover 出「在访达中显示」按钮；底部「清空记录」只清当前 tab（复用 `history_clear`）。

**首启引导**：主窗空状态里插一张卡，三行「拖文件压缩 / 拖包解压 / ⌘O 看内容」，点「知道了」写 `prefs.onboarded = true`，之后不再出现。`Prefs` 里这个字段带 `#[serde(default)]`，旧 `prefs.json` 缺字段就是 false，老用户升级后能看到一次。

**实测揪出的两个 bug**：

- **抽屉整片叠成一行**：抽屉里的 `.list` / `.row` / `.name` / `.sub` 撞上了 `src/styles.css` 的全局列表样式——`.row` 是 `position: absolute` + `height: var(--row-height)`，于是每条记录都叠在同一个位置，文字糊成一团。scoped 只提高选择器优先级，不拦别的样式表里的同名类。改法是把抽屉内所有类名收进 `h` 前缀命名空间（`hlist` / `hrow` / `hname` / `hsub` / `hgroup` / `htime` / `hempty`），不再复用全局类名。截图前后对比确认修好。
- **删掉的包报「暂不支持 unknown 格式」**：最近记录里会躺着已经删掉或移走的路径，`detect` 打不开文件返回 `Unknown`，界面就照着格式名拼出这句话。在 `cached_archive` 入口加一次存在性判断，直接报「文件不在了：/path」。用 `/Users/binsail/Documents/plico-test-7z.7z`（已删）点进去复验通过。

测试：`crates/plico-formats/tests/p22.rs` 3 例——zip 报方法 / 首条 CRC / 单卷；7z 报 `solid` / 块数 / `LZMA2:12`；分卷包从首卷和中间卷数出同样的卷数。全量 `cargo test --workspace` 绿，`vue-tsc --noEmit` 绿。

真机验收（新包，后台启动）：属性面板在 `solid.7z` 上给出 `7z / 2 个条目 / 12 B / 172 B / 0.07× / 加密否 / 1 卷 / LZMA2:12 / 固实是 / 块 1 / 磁盘 172 B / CRC 363A3020`；抽屉两个 tab 的分组、搜索过滤、清空按钮均正常；引导卡在 `onboarded` 为 false 时出现。

已知边界：

- 属性面板的「磁盘占用」直接取 7z 自报的物理大小，APFS 稀疏或克隆文件会与 Finder 显示的不完全一致。
- 分卷数靠数同目录同基名的文件，卷被单独挪走后会少报。
- 属性面板每次展开都跑一次 `7zz`（约 20 ms 起，大包随条目数涨），未做缓存；包里密码错误时面板留空，不额外弹窗。

## P23 Finder 与 QuickLook（2026-12-14）

按 `docs/plan-2026-12-14.md` 的 P23 落地。结论先行：**QuickLook 扩展能做，而且已经能用了**；Finder 服务补上「读偏好里的默认格式」与「多选合成一个包」，菜单标题不再写死 `zip`。

### QuickLook：先验证，能做才投工时

计划要求先做可行性验证，验证结论是**能**：

| 卡点 | 现象 | 解法 |
| --- | --- | --- |
| entitlements 写不进去 | `swiftc -emit-library` / `clang -bundle` 产出的 MH_DYLIB、MH_BUNDLE 用 `codesign --entitlements` **静默丢弃**，`codesign -d --entitlements -` 全空 | 宿主可执行文件必须是 **MH_EXECUTE**：`clang -fobjc-arc -fmodules -framework Cocoa -framework Quartz -Wl,-e,_NSExtensionMain -Wl,-undefined,dynamic_lookup` |
| 插件被拒 | `pkd` 报 `plug-ins must be sandboxed` | 上一步之后 entitlements 才写得进（`app-sandbox` + `files.user-selected.read-only`） |
| 宿主位置 | `pkd` 报 `plug-ins outside containing apps must be protected by SIP` | 宿主 app 必须在 `/Applications`；`/tmp`、`~/Applications` 都被拒 |
| 面板永远转圈 | `NSExtensionPrincipalClass` 写成 Swift 风格 `ZipQL.ZipPreview` | ObjC 里写裸类名 `PlicoPreview` |

验证路径只能靠 GUI：本会话里 `qlmanage -p` 报 `4099` 连不上 UI Service，`qlmanage -t` 只问 thumbnail provider，不碰 preview extension——只有 Finder 里按空格才算数。

**实现**：`crates/plico-ql`（`staticlib`，暴露 `plico_ql_list` / `plico_ql_free` 两个 C 函数，返回 `{format, entries, totalSize, encrypted, headerEncrypted, truncated, list[]}`，默认最多 400 条）+ `src-tauri/quicklook/Preview.m`（摘要行 + 两列条目表，「名称」600pt、「大小」右对齐 96pt、行高 21、交替行色、无网格线）+ `scripts/build-quicklook.sh`（编静态库 → 链 appex → 写 Info.plist/entitlements → 单独签 appex、整体重签 app → `lsregister`/`pluginkit`/`qlmanage -r`）。

踩过的坑：Rust 侧 struct 忘了 `#[serde(rename_all = "camelCase")]`，ObjC 读 `totalSize` 拿到 `nil`，摘要行少了大小——加上后恢复正常。

验过：`solid.7z` 空格显示「solid.7z — 7z · 2 个条目 · 12 B」与 `a.txt`/`b.txt` 两行；`nest.zip` 显示 5 条目，`sub/deep/c.txt` 路径完整。**没验**：加密头 7z、rar、tar.gz 的预览，只有逻辑上覆盖（同一份列表代码）。旧探针 `app.plico.qlprobe.preview` 会抢同类型，需 `pluginkit -e ignore -i` 禁掉。

### Finder 服务：默认格式 + 一次一个包

- **标题不再写死格式**：`NSServices` 的菜单标题由 `Info.plist` 静态决定，`LaunchServices` 不支持运行时按 `prefs.defaultFormat` 改，而计划里「压缩为 7z」那种写法没有直接实现路径。改成固定的「用 Plico 压缩」/「用 Plico 解压到此处」，实际格式读偏好，结果提示里点明（「已压缩 3 项为 7z」）。Keka 的菜单也是这个路子（`使用 Keka 压缩` / `使用 Keka 提取`）。
- **多选合成一个包**：原实现是逐个文件各出一个包，与 Finder/Keka 语义不符。改成一次 `create` 装进同一个归档，包名对齐 Finder：单项取项目名，多项取共同父目录名，落在那个目录里；撞名走 `unique_path`。`gz` 这类单文件流装不下多条目，多选时回退 `zip`。
- **格式表收敛**：新增 `OutputFormat::parse(&str)`，GUI/Finder 服务共用一张表，少一处漏项机会。
- `dispatch` 里带上 `prefs::default_format`，服务方法从 `createZip:` 改名 `createArchive:`（`Info.plist` 的 `NSMessage` 同步改）。

**注册表坑**：改完 `Info.plist` 后右键菜单仍显示旧标题。`pbs -dump_pboard` 里看到服务绑在 `/private/tmp/updtest/Plico.app`——一个早先更新测试留下的副本。删掉那份副本、`lsregister -u` 后重启 Plico，`pbs` 里的 `NSBundlePath` 才指到当前产物。

真机验收（新包，后台启动）：Finder 里选中 `a.bin`/`b.bin`/`c.bin` → 服务 → 用 Plico 压缩 → 目录里只多出 **一个** `p9src.7z`（偏好 `defaultFormat = 7z`），`7zz l` 查到 3 个条目、各 400 kB。菜单里同时能看到 Keka 的三项，标题风格一致。

测试：`services::tests` 4 例全绿（新增 `compresses_multi_selection_into_one_archive`：多选 + `7z` 格式只产出一个包）；`plico-ql` 2 例；全量 `cargo test --workspace` 与 `vue-tsc --noEmit` 绿。

已知边界：

- QuickLook 摘要行不带图标，条目表是纯文本两列，没有按目录折叠——够用，但不及 Keka 的预览面板。
- 列表上限 400 条，超出时 `truncated = true`，界面目前不显示「还有 N 条」的提示。
- appex 依赖宿主在 `/Applications`，开发态从 `target/release` 直接跑时 `pluginkit` 能登记，但预览是否生效未测——正式安装路径不受影响。
- 服务菜单是静态文案：改了默认格式不会改菜单标题，只有结果提示会变。

## P24a 扩展装配合并（2026-12-14）

结论先行：**装配缺口堵上了**——一个命令就能把两个扩展一起装进 `Plico.app`，dmg 里能查到两个 appex；但装配过程中撞到一个新的真问题：**pkd 拒绝加载这两个扩展**（详见下文「新发现」）。

### 改了什么

| 文件 | 改动 |
| --- | --- |
| `scripts/build-extensions.sh` | 新增。两个扩展脚本只负责产 appex 并单独签名（`PLICO_SKIP_FINAL_SIGN=1`），最后由它统一签嵌套的 `7zz`、签宿主、校验 `codesign --verify --strict`、逐个检查 appex 的 `app-sandbox`、注册并打印状态 |
| `scripts/build-finder-sync.sh` | 加 `PLICO_SKIP_FINAL_SIGN`，被合并调用时不再自己重签宿主 |
| `scripts/build-quicklook.sh` | 同上；`CFBundleShortVersionString` 从 `tauri.conf.json` 读，不再写死 `0.3.0` |
| `scripts/package-dmg.sh` | 打 dmg 前断言两个 appex 都在，缺一个就退出 |
| `scripts/release.sh` | `build-finder-sync.sh` 换成 `build-extensions.sh` |

顺序为什么重要：两个脚本原本各自在结尾重签整个 app，谁后跑谁把对方已签的 appex 封进自己的签名里，并且 `7zz` 只在前一个脚本里签——顺序一错就出现「一个扩展在、另一个不在」或「7zz 签名失效」。

实跑结果：`PlugIns/` 两个 appex 齐、`codesign --verify --strict` 通过、dmg 挂载后同样两个 appex 都在、`pluginkit -m` 里两个 bundle id 都登记。

### 新发现：扩展被 pkd 拒收

`pbs`/`pluginkit` 一切正常，但 Finder 里既没有访达扩展的右键项，日志里是这个：

```
pkd: rejecting; Ignoring mis-configured plugin at [/Applications/Plico.app/Contents/PlugIns/PlicoQuickLook.appex]:
     plug-ins outside containing apps must be protected by SIP.
Finder: Plugin <app.plico.desktop.FinderSync> ... must have pid! Extension request will fail
```

已排除的因素：`codesign --verify --strict` 两个 appex 与宿主都通过；沙盒 entitlements 都在（`app-sandbox` + `files.user-selected.*`）；宿主与扩展同签名、同 TeamIdentifier；app 放在 `/Applications`；`lsregister -f` + `pluginkit -a` + `killall Finder` 都做过；换成全新路径 `/Applications/PlicoTest.app` 同样被拒——**不是 pkd 缓存**。

值得注意：上一轮 P23 里 QuickLook 在 `/Applications/Probe.app` 是**真的被加载过的**（空格预览出过条目表）。现在同一套 appex 在 Plico.app 里被拒，说明成功条件里还有一个我们没定位到的变量（很可能与 PK23 时 Probe 的构造方式或签名状态有关）。**在定位清楚之前，不能声称两个扩展装好即可用。**

留给下一步：对照 Probe 与当前包的差异（逐个字段比对 Info.plist、签名 flags、entitlements、目录结构、`SecStaticCodeCheckValidity` 结果），必要时抓 `pkd` 的 `--predicate 'process == "pkd"'` 全量日志看它到底拿哪条判据拒的。

## 修：主窗太矮，首启引导卡与底部按钮被裁（2026-12-14）

现象：默认 340×310 的窗口装不下「空态插图 + 标题 + 提示 + 引导卡 + 两个按钮 + 底栏」，`.keka` 的 `overflow: hidden` 把上下一起裁掉——引导卡右侧文字和「选择文件…／解压…」都被切。

改法三处：

- 窗口尺寸：默认 360×430、最小 340×380（`tauri.conf.json` 与 `lib.rs` 的主窗构建两处都要改——配置负责首次创建，代码里那处是运行时再开窗用的，只改一处会出现「新窗口是对的、首窗还是矮的」）。
- 空态可滚：`.empty` 加 `overflow-y: auto`，内容包一层 `.empty-inner` 用 `margin: auto` 居中——有余量时居中，不够时从顶部开始并保留滚动空间，不会像 `justify-content: center` 那样把顶部裁掉。
- 引导卡自适应宽度：`width: 100% / max-width: 268px`、`box-sizing: border-box`、列表项 `overflow-wrap: anywhere`；两个按钮加 `margin-top: 14px` 与卡片拉开。

真机复验（`/Applications` 装新版）：引导卡三行文案完整、`知道了`、`选择文件…`、`解压…`、底栏 `v0.3.0` 与两个图标全部可见；设置窗（独立 760×540）内容区可滚、`完成` 常驻底部，无裁切。

## zip 打包并行化（2026-12-14）

结论先行：**zip 写入从单线程改成「并行压缩 + 按序写中央目录」，真实文本语料 331 MB 上墙钟 3.96 s → 1.30 s（3.0×），CPU 2.87 s → 3.22 s**。产物与串行版逐字节等价（`7zz t`、系统 `unzip -t`、`plico test` 全通过，解压后 `diff -r` 一致，mtime 保留）。

### 为什么不能继续用 `zip::ZipWriter`

`ZipWriter::start_file` 内部自己压：喂进去的必须是原始字节，没法灌「已经 deflate 好的数据」。而并行化的前提就是「压缩在 worker 里完成、写入在主线程按序拼」。所以并行路径自己拼 ZIP 记录：local header（含 zip64 extra）、central directory、EOCD（条目数或偏移超限时补 zip64 EOCD + locator）。

### 两段式

| 阶段 | 做什么 | 谁做 |
| --- | --- | --- |
| 1 压缩 | 读源 → deflate → 算 CRC32 → 落 spool（≤16 MiB 进内存，超过落 `/tmp` 临时文件） | `min(核数, 8)` 个 worker，抢一个原子索引 |
| 2 写入 | 按原顺序写 local header + 搬运 spool → 中央目录 → EOCD | 主线程 |

主线程在阶段 1 就是用 `recv_timeout(80ms)` 轮询：刷进度（和串行的 80 ms 节流观感一致）、检查取消旗标。取消时置原子旗标让 worker 提前退出，返回 `Cancelled`；通道因此断开也要判成取消而不是崩溃。

不并行的两条路径留在 `create.rs` 原实现：**AES 加密**（AES 状态机无法分段灌入预压缩数据）、**`PLICO_ZIP_SERIAL=1`**（保留做 A/B 对照与出问题时的退路）。

### 顺手修的两个坑

- **压缩级别以前对 zip 完全无效**：串行路径只按 `level == 0` 切 Stored，其余一律库默认（6）。现在真正按级别压，「极限」才有意义。
- **level 9 比 level 8 差 1.8%**：flate2 走 zlib-rs 后端时 lv9 明显劣化（80 MB 文本：lv7/8 = 50.59 MB，lv9 = 51.55 MB）。所以压缩级别夹到 1–8，「极限」按 8 跑——不能让用户选了最高档反而更大。

### 测量

语料 `/tmp/pbench`：3×80 MB 类日志文本 + 1200×32 KB 随机二进制，共 331.3 MB。

| 实现 | 墙钟 | CPU | 产物 |
| --- | --- | --- | --- |
| 串行（旧） | 3.96 s | 2.87 s | 182.5 MiB |
| 并行（新，level 5） | **1.30 s** | 3.22 s | 182.5 MiB |
| 并行（lv9 → 8） | 1.95 s | 4.34 s | 191.2 MiB（比串行 lv6 的 191.4 MiB 略小） |

CPU 时间上涨是预期的（压缩本身要花同样的钱，并行把它摊到多核），验收看墙钟与吞吐：**81 MiB/s → 255 MiB/s**。

### 测试

新增 `crates/plico-formats/tests/parallel_zip.rs` 四例：601 条目（含 20 MB 大条目走临时 spool）顺序与内容逐字节校验、`level=0` 存储往返、开跑即取消、进度回调到达 `files_done == files_total`。全量 `cargo test --workspace` 与 `vue-tsc --noEmit` 绿；测试跑完 `/tmp` 无残留 spool 文件。

已知边界：

- 大条目 spool 落在 `std::env::temp_dir()`：如果临时卷与目标卷不同、且临时卷空间不足，会先失败在 spool 而不是目标卷。20 MB 以上单文件多时内存省下来了，但临时盘要留够量。
- 加密 zip 当时仍是单线程（已在随后一节并行化）；RAR 写入、7z 写入未动。
- zip64 分支只有构造逻辑与代码审读，没有真机 4 GiB 以上语料验证（磁盘也放不下）。

## 加密 zip 并行化（AES-256 / AE-2，2026-12-14）

结论先行：**加密 zip 也走并行了**。245 MB 语料（3×60 MB 文本 + 800×32 KB）加密打包墙钟 2.95 s → 1.50 s（约 2×）；产物 `7zz t -p` 全通过、7zz 解压后与源目录逐字节一致、错密码被拒，自研读取器（`plico test --password`）同样校验通过。

### 为什么可以并行

`zip::ZipWriter` 的 AES 在它自己的写入状态机里，边压边加密，没法灌预压缩数据。但 WinZip 的 AES 是**逐条目独立**的：每条目一个随机 salt、一套 PBKDF2 派生密钥、一段独立 CTR 流、一个独立 HMAC 认证码。所以只要按规范逐条目把加密封包拼出来，就能像不加密时一样并行。

新增 `crates/plico-formats/src/zip_aes.rs`：

| 环节 | 实现 |
| --- | --- |
| 密钥派生 | PBKDF2-HMAC-SHA1，1000 轮，66 字节 = AES key(32) + HMAC key(32) + 口令校验值(2)。手写 20 行，不再拉 pbkdf2 依赖 |
| 加密 | AES-256-CTR，**小端** 128 位计数器、初值 1（WinZip 的变体，和 NIST 的大端不同） |
| 认证 | HMAC-SHA1(密文) 取前 10 字节，接在密文后 |
| 包结构 | `[16B salt][2B 校验值][密文][10B MAC]`，即条目 data 区的完整内容 |
| 头部 | 方法字段写 **99**、general flag bit0 置加密位、版本号 51、CRC 字段写 **0**（AE-2 不校验 CRC）；extra `0x9901` = 版本 2 + "AE" + 强度 3 + 真实方法 |

加密在压缩链末端：`源 → deflate → AES-CTR+HMAC → spool`，仍然落在同一条 `pump` 里，进度、取消、CRC 逻辑不分叉。

### 顺手修的一个性能坑

spool 收尾原本做了 `sync_data()`。对上百 MB 的临时文件来说，这会把脏页硬刷下去——实测加密打包一次从 1.3 s 变成 **19 s**。spool 只是同进程马上要读回的临时数据，不需要持久化保证，已去掉 fsync。

### 测量

| 实现 | 墙钟 | CPU | 产物 |
| --- | --- | --- | --- |
| 串行库实现（旧，加密） | 2.94 / 3.03 s | 2.33 s | 140.31 MB |
| 并行（新，加密，level 5） | **1.25 / 1.87 s** | 2.70 s | 140.28 MB |

并行版产物略小，是因为压缩级别现在真的生效（旧串行路径固定用库默认级别）。提速没有不加密时那么高（2× vs 3×）：AES-CTR + HMAC + 逐条目 PBKDF2 是纯增加的计算量，`user` 从 2.33 s 涨到 2.70 s。

### 测试

`tests/parallel_zip.rs` 新增 `encrypted_parallel_roundtrip`：25 条目（含 18 MB 大条目走临时 spool）加密往返、断言头部出现 `0x9901` extra、错密码必须报错。原有 `p2::zip_password_roundtrip`（含「非 zip 格式加密码要报错」）与 `p11` 的加密包用例全部按新写入器通过。全量 `cargo test --workspace` 与 `vue-tsc --noEmit` 绿。

真机外部校验（245 MB 包）：`7zz t -p` 通过、`7zz x -p` 解出后 `diff -r` 一致、`7zz t` 用错密码报 5 个条目错误；`plico test --password` 通过。

已知边界：

- 兼容性只验到 7-Zip；WinZip / macOS 归档实用工具（AE-2 支持情况）未实测，Windows 资源管理器对 AES zip 也不支持（Keka 同样如此）。
- 空文件也会走完整加密流程（salt+校验值+MAC 共 28 字节开销），与 7zz 行为一致。
- 每条目 PBKDF2 1000 轮：几万个小文件时这部分会成为固定开销，暂未做「同 salt 复用」之类的优化（那会削弱安全边界）。

## P25・7z 写入默认走 7zz（2026-12-14）

结论先行：**7z 打包默认交给 7zz 了**。199 MB 语料（3×50 MB 文本 + 500×32 KB 小文件）墙钟 77.2 s → 20.6 s（**3.75×**），代价是产物大 0.37%。内置 `sevenz-rust` 只在找不到 7zz 时兜底。

### 判定怎么改的

原来是「有密码 / 开固实 / 存符号链接」才走 7zz，其余走内置 writer。现在：

```rust
let use_7zz = format == SevenZ && find_7zz().is_some();
```

理由：`sevenz-rust` 0.6.1 是单线程 LZMA2、没有 BCJ 过滤器，而 7zz 是 `-mmt` 多核 + 全套过滤器。加密、固实、`-snl` 本来就只有 7zz 能做，现在只是把默认路径也统一过去。

### 顺手修掉的四个坑

| 问题 | 症状 | 修法 |
| --- | --- | --- |
| 相对路径写到源目录 | CLI 用相对路径（`plic add out.7z dir`）会打印「已创建」，文件却躺在源目录里——7zz 在 `current_dir(&cwd)` 里跑，相对路径按源目录解析 | 传给 7zz 的归档路径统一换绝对路径（`rar_cli` 同病同修） |
| stderr 管道没人读 | 7zz 告警多时写满缓冲，进程卡死 | `stderr(Stdio::null())` |
| Mac 元数据没排除 | 「跳过 .DS_Store / ._*」只在内置 writer 生效，7zz 路经会把它们打进包 | 加 `-xr!.DS_Store -xr!._* -xr!__MACOSX` |
| 符号链接被跟随 | 7zz 默认 `-snl-` 即跟随链接，「跳过」语义变成把链接目标打进包（可能打出一整个目录） | 先扫一遍 symlink，按相对路径逐个 `-x!` 排除 |

### 测量

| 写入路径 | 墙钟 | user | 产物 |
| --- | --- | --- | --- |
| 内置 writer（旧默认） | 77.19 s | 56.7 s | 100.18 MB |
| 7zz（新默认，`-mx=6 -ms=off`） | **20.55 s** | 38.5 s | 100.56 MB |

产物略大来自字典/匹配器差异（同样 `-mx=6`，7zz 的 LZMA2 字典更小），0.37% 换 3.75× 墙钟是划算的；要更小就开「固实」，那本来就只能在 7zz 上做。

### 测试

新增 `tests/p25.rs`：7z 打包后空目录仍在、`.DS_Store` / `._*` 被排除、符号链接按「跳过」不出现在包里（无 7zz 时自动跳过该用例）。全量 `cargo test --workspace`（`PLICO_7ZZ` 指向 7zz 23.01）与 `vue-tsc --noEmit` 绿。

手工验证：加密（`-p` 走 stdin，`LZMA2:15 7zAES`）、固实（`Solid = +`）、相对路径落盘位置、`7zz t -p` 校验。

已知边界：

- 进度只能按 7zz 的百分比走，拿不到「当前文件名」；内置 writer 那条能报文件名。
- 找不到 7zz 时退回内置 writer：此时「加密 / 固实 / 保留符号链接」仍会明确报错（内置做不到），不会静默降级。
- 非固实仍是默认（和改之前一致）；Keka 默认固实，要不要跟它对齐另议。

## P26・appex 装配进构建脚本 + Probe.app 差异定位（2026-12-14）

结论先行两条：

1. **扩展「装不上」和签名身份无关，是两条流程问题**：①发布/审查走的是裸 `tauri build`，它根本不认 appex，产出的 `Contents/PlugIns` 是空的；②手动装的时候先 `pluginkit -a <appex>` 再注册宿主，pkd 会把它当「不属于任何 app 的孤立插件」，于是报那句把人带偏的 `plug-ins outside containing apps must be protected by SIP`。
2. 现在 `npm run app` 一条命令出「扩展齐全 + 自检通过」的包，`npm run install-app` 装上并注册（宿主先于 appex），发包脚本也改成走前者。

### Probe.app 与当前包的差异

`~/Applications/Probe.app` 是之前手搓的最小宿主 + 抽屉里唯一一个 QuickLook appex，它一直是能注册的，所以「它行、Plico 不行」的差异很值得抄。

| 维度 | Probe.app | 旧 Plico.app（裸 build） | 现在 |
| --- | --- | --- | --- |
| 宿主签名 | adhoc | adhoc | Apple Development（Team MCJL6VLRBQ） |
| 宿主 entitlements | 无 | 有（硬运行时相关） | 同旧 |
| appex 签名 | adhoc | —（没有 appex） | Apple Development |
| appex entitlements | app-sandbox + user-selected.read-only | — | 同 Probe |
| PlugIns 内容 | ZipQL.appex | **空目录** | FinderSync + QuickLook |
| 位置 | ~/Applications | /Applications | /Applications |
| 注册结果 | 成功 | 无插件可注册 | 成功 |

结论：**adhoc 完全够用**——Probe 从签名到沙箱标记都是 adhoc，照样被 pkd 接受。所以「必须买 Developer ID 才能加载扩展」是错的，买不买只影响公证和 Gatekeeper 首启体验。真正缺的是「包里有东西」和「注册顺序」。

### SIP 报错的复现与定性

同一份 adhoc 包，只换注册方式，结果完全不同：

| 实验 | 宿主位置 | 注册动作 | pkd 结果 |
| --- | --- | --- | --- |
| A | /tmp | 只 `pluginkit -a appex` | ✗ `plug-ins outside containing apps must be protected by SIP` |
| B | /tmp | 先 `lsregister -f 宿主` 再 `pluginkit -a appex` | ✓ 注册成功 |
| C | ~/Applications | 先 lsregister 再 -a | ✓ |
| D | /Applications | 先 lsregister 再 -a | ✓ |
| E | 任意 | appex 不带 app-sandbox 重签 | ✗ `plug-ins must be sandboxed`（这条是字面意思） |

也就是说这句「SIP」是**误导性的旁支报错**：pkd 解析不出 appex 的宿主（LaunchServices 还不认识这个 app），就把它当独立插件，独立插件必须待在 SIP 保护区里。宿主一注册，containment 立刻成立，同一个 /tmp 路径也能过。此前记的「装 /tmp 或 ~/Applications 被拒」是当时少了宿主注册这一步。

顺带确认另一条纪律：appex 必须带 `com.apple.security.app-sandbox`，否则 pkd 只丢一句 `plug-ins must be sandboxed` 就忽略，Finder 里什么都不显示。

### 改了什么

| 文件 | 变更 |
| --- | --- |
| `scripts/build-app.sh`（新） | 打包 → 注入两个 appex → 统一重签 → 自检；自检不过非零退出 |
| `scripts/install-app.sh`（新） | 停旧实例 → 覆盖安装 → **先 lsregister 宿主、再 pluginkit -a appex** → 校验注册 → 后台启动 |
| `scripts/release.sh` | 两步（裸 build + build-extensions）合并成 `./scripts/build-app.sh`，避免再退回裸 build |
| `package.json` | 新增 `npm run app` / `npm run install-app` |
| `scripts/build-extensions.sh` | 沙箱校验从 `codesign … \| grep -q` 改成先收全再匹配 |

最后那条是踩出来的：`set -euo pipefail` 下 `codesign … | grep -q` 会因为 grep 提前退出把 codesign 打成 SIGPIPE，整条流水线返回 141，被 `if` 判成「沙箱标记丢了」。同理 `codesign … | awk '{…; exit}'` 也会 141——自检里两处都改成读全量再匹配。

自检内容：两个 appex 存在、各自 `codesign --verify --strict` 通过、都带 app-sandbox、宿主签名校验通过、随包 7zz 在、打印签名的 Authority 与 TeamIdentifier。缺一项就退出非零，不会再产出「看起来成功其实没扩展」的包。

### 验证

- `npm run app` 全流程通过，产物 `Contents/PlugIns` 两个 appex 齐全，宿主签名 `Apple Development: 136208716@qq.com (LFG25526BM)` / Team `MCJL6VLRBQ`。
- `npm run install-app` 后 `pluginkit -m -i app.plico.desktop.FinderSync` 显示 `+`（已启用），quicklook 也在列表里，Parent Bundle 指向 `/Applications/Plico.app`。
- `cargo test --workspace` 30 个测试套件全绿，`vue-tsc --noEmit` 无错。

### 已知边界

- **QuickLook 运行期没验到**：`qlmanage -t/-p` 在本会话里挂死（老问题，4099 连不上 UI service），只能确认注册状态，缩略图/预览是否真的画出来要你在访达里亲自看。
- **Finder 菜单没自动验**：`pluginkit` 显示已启用，但「右键 → 用 Plico 压缩」是否出现属于 GUI 行为，需要你点一下确认。
- 扩展仍是 arm64 单架构，跟主程序一致；要不要出 x86_64 等 Developer ID 决定一起定。
- Release 通道没跑（`release.sh` 会传 Gitee 并改 latest.json），本轮只验证到「构建 + 安装 + 注册」。

## P27・换成正式 Logo（2026-12-14）

结论先行：应用图标从早年的「三条灰横条」换成正式 Logo——蓝色收纳盒 + 白色 P + 青色文件与向上箭头。Dock、访达、DMG 卷标、快速预览面板都取自同一份 `icon.icns`，源文件留在 `docs/Plico-Logo-variants/`。

### 怎么取的图

设计给了 17 个变体（`00-master` 到 `16-variant-montage`），应用图标记用的是 `07-icon-color-transparent.png`——只有它是不带文字、不带上色的独立图形。处理步骤：

1. 按 alpha 通道切掉透明边（906×850 的实际画布）；
2. 等比缩到 **84%** 后居中放进 1024×1024 透明画布；
3. `npx tauri icon` 生成全套 PNG / ICNS / ICO。

84% 是照着 macOS Big Sur 之后的图标栅格定的：图标上下左右各留约 8% 空白。同时渲了 90% 那档对比，90% 的盒体几乎顶满画布，和系统 App 摆一起偏大一圈，所以取 84%。

### 换掉了什么

| 位置 | 处理 |
| --- | --- |
| `src-tauri/icons/icon.icns` | 全新（61 KB → 1.18 MB，包含 1024 母版） |
| `src-tauri/icons/*.png`、`icon.ico` | 重新生成，Windows 那套 `Square*.png` 一并更新（暂未用） |
| 空状态插图 | **没动**——那是界面里的线稿小插图，不是品牌标识，混用会让主窗显得吵 |
| 仓库根 `app-icon.png` | 旧 `gen-icon.py` 的产物，已不再被引用，留着当历史 |

`npx tauri icon` 会顺手生成 `icons/android/`、`icons/ios/`，macOS 项目用不上，已删掉，避免仓库里多出两棵无意义的目录树。

### 验证

- 32px 缩略图单独放大看过：盒体轮廓、P、箭头都还认得出，没有糊成一团。
- 装进 `/Applications` 后 `Contents/Resources/icon.icns` 与源文件 MD5 一致，Dock 侧已刷新（旧实例被杀掉重开）。
- 素材本身 7.8 MB。0.3.2 之后开源仓库不再携带这些设计过程稿（`docs/Plico-Logo-variants/` 已进 `.gitignore`），发布用的图标固化在 `src-tauri/icons`。

### 已知边界

- 图标只有一份 1024 母版，没做「浅色/深色」两套（macOS 的图标外观变体支持从 Sonoma 才有，暂不需要）。
- 单色/反白变体（`08`、`09`、`10`）暂时没用上，将来做菜单栏常驻或小尺寸工具栏时可以直接取。

## P28・macOS 元数据保真（2026-12-14）

结论先行：打包时会把扩展属性（Finder 彩色标签、下载来源、资源叉）一起写进包，解压时还原。zip 用 macOS 通行的 `__MACOSX/…/._name` AppleDouble 记录，tar 用 pax 的 `SCHILY.xattr.*`；7z 和 RAR 没有存放位置，开关对它们不生效。设置里给了独立开关，默认开。

### 为什么是这个路线

先摸清 macOS 自己怎么写，再照抄：

1. `ditto -c -k --sequesterRsrc` 造样本 → 每个带属性的文件配一条 `__MACOSX/<dir>/._<name>`，内容是 AppleDouble。
2. `tar -cf` 对照 → bsdtar 同样塞 `._name` 独立成员，而不是 pax 的 `SCHILY.xattr.*`（我们写的是 pax，读的时候两种都认）。
3. 逐字节解 AppleDouble 布局，最终生成的字节与 ditto 产物**逐字节一致**（同一组属性下 `cmp` 无差异）。

AppleDouble 里两个反直觉的点，写错就白忙：

| 细节 | 正确的写法 | 写错的后果 |
| --- | --- | --- |
| 偏移 | 全部是「从文件开头算」的绝对值 | ditto 把 `._name` 当普通文件解，报 `File exists`，属性一条都不还原 |
| 名字长度 | u16，**含结尾 NUL** | 同上，自己解析器反而能过，测不出问题 |
| 值区 | 首尾相接不补齐 | 数据长度字段对不上 |
| 条目表 | id=9（FinderInfo 块）+ 一条空的 id=2（资源叉） | 少 id=2 也能读，但和 ditto 不一致 |

调这块的时候，只跑自己的往返测试是没用的——自洽的错误布局照样全绿，是拿 `ditto -x -k` 交叉验证才暴露出来的，所以 `p28.rs` 里保留了一条直接调 `ditto` 的测试。

### 改了什么

| 位置 | 改动 |
| --- | --- |
| `crates/plico-formats/src/xattr.rs` | 新增：`read` / `write`（libc）、`build_apple_double` / `parse_apple_double` |
| `create.rs` | `keep_xattrs` 生效；zip 追加 `__MACOSX/` 与各级目录条目 + `._name` 记录；tar 写 pax |
| `zip_parallel.rs` | `EntrySpec` 支持内存条目、带 `is_metadata` 标记；进度只数真实文件 |
| `zip_reader.rs` | 先把 `._name` 收进内存再规划；`__MACOSX` 不当文件解出，写完回贴属性 |
| `tar_reader.rs` | 读 `SCHILY.xattr.*` 回贴 |
| `crates/plico-formats/src/lib.rs` | 「只有一个顶层目录」的判断不吃 `__MACOSX`，撞名照样整体改名 |
| `crates/plico-ql/src/lib.rs` | 快速预览不列 `__MACOSX`，条目数按可见文件算 |
| `crates/plico-core/src/extract.rs` | `ExtractOptions.keep_xattrs` |
| `src-tauri` | `create_archive` 参数、`Prefs.keep_xattrs`、各调用点字段 |
| 前端 | 偏好、api、任务接线；设置面板新增一行开关 + 说明 |

### 验证

- `cargo test --workspace` 全绿（含新增 `crates/plico-formats/tests/p28.rs` 5 条：zip 往返、开关关掉不写、tar pax 往返、7z 不报错、`ditto -x -k` 认我们的记录）。
- `npx vue-tsc --noEmit` 无错。
- 装进 `/Applications` 后台跑起来，设置面板里能看到「保留扩展属性与 Finder 标签」默认勾选。

### 已知边界

- **7z / RAR 存不了**：格式里没有放 xattr 的字段，开关对它们只是无效，UI 上只写了提示，没有灰显。
- **每个文件都可能带一条 sidecar**：APFS 上新建文件自带 `com.apple.provenance`，所以 `__MACOSX` 下的记录数量与文件数相当。ditto 也是这样，暂时不做裁剪（裁掉会丢 Gatekeeper 的来源信息）。
- **资源叉只读不写**：id=2 记录我们只写空条目，真的资源叉（老 PSD、剪贴板替身）不会被打包。
- 上次磁盘写满的老问题又撞了两次：删掉 `target/release`、`target/debug/incremental` 才腾出空间重建，这两处都是可再生的构建产物。

## P29・收口四处语义缺口（2026-12-14）

结论先行：上一轮盘出来的四个「看得见但不致命」的问题一起收了——RAR 不再从格式菜单里消失、预设开始携带「保留元数据」、设置里的元数据开关会如实说明当前格式用不用得上、7zz 这条兜底路径的进度条终于显示正在压哪个文件。顺手修掉了一条会随机变红的解压取消测试。

### 改了什么

| 位置 | 改动 |
| --- | --- |
| `src/components/KekaWindow.vue` | RAR 常驻格式菜单；没装 `rar` 时压暗 + 挂「需安装」小字，点它或套用存了 RAR 的预设都跳到 rarlab 下载页，不会把偏好改成写不出来的格式 |
| `src-tauri/src/presets.rs` | `Preset.keep_xattrs`，字段级 `#[serde(default = "keep_true")]`：老 `presets.json` 缺这条时按「保留」读，不会被静默改成不保留 |
| `src/{types.ts,stores/presets.ts}` | 预设镜像同步带 `keepXattrs`；判重、应用、新建三处都算进这一项 |
| `src/components/KekaWindow.vue` | 预设摘要只在「不留元数据」时追加一截标签，默认值不占位 |
| `src/components/SettingsDialog.vue` | 当前默认格式是 7z / RAR / 单流时，开关那行压暗并追加一句「当前默认格式没有存放位置」；开关本身仍可改（它影响的是 zip、tar） |
| `crates/plico-formats/src/sevenzip_cli.rs` | `parse_percent` → `parse_progress`，从 `  5% 12 - name` / `  0% 1 + dir` 里取名字，填进 `Progress.current`；新增 4 条单测 |
| `crates/plico-formats/src/{zip_reader,tar_reader}.rs` | 任务进来就已被取消时立刻返回 `Cancelled`，不建目录、不落字节；zip 的规划循环里也逐条查一次取消 |

### 为什么这么改

- **RAR 以前是「藏起来」**：菜单里干脆不列 RAR，用户只会以为「这软件不支持 RAR」，实际上是本机缺 `rar`。灰显 + 一句安装办法比藏起来诚实，也比弹错误框轻。
- **预设不带 `keepXattrs` 是 P28 的尾巴**：P28 只把开关加到了全局偏好，用预设压缩时这一项被预设覆盖不到，等于预设管不着元数据。
- **取消测试会随机红**：`cancel_leaves_no_partial_files` 传的是「立刻取消」，但以前取消只在工作线程里检查，小文件有可能在线程收到停止信号前就整条落地，`walk()` 一看到文件就失败。补上入口处的早退后，取消语义变成「没开始就什么都没写」，测试从概率通过变成确定通过。
- **7zz 的进度以前只有百分比**：`-bsp1` 的输出里本来就带文件名，只是被扔掉了；补上后与自研 writer 那条路径的进度体验一致。

### 验证

- `cargo test --workspace` 全绿（`sevenzip_cli` 新增 4 条进度解析单测；`src-tauri/src/presets.rs` 新增 2 条：老 `presets.json` 缺 `keepXattrs` 读成「保留」、`keepXattrs` 参与预设判重；`cancel_leaves_no_partial_files` 连跑多次稳定）。
- `npx vue-tsc --noEmit` 无错。
- 构建、安装、后台启动审查；格式菜单里 RAR 显示为灰项并带「需安装」，设置面板在 7z 下多出黄色提示行。

### 已知边界

- 灰显的 RAR 仍可点，点了是「去下载」而不是「禁止」；装好 `rar` 不用重启，但要重开一次设置/菜单才会重新探测（`rar_available` 在窗口挂载时问一次）。
- 资源叉依旧只写空的 id=2 记录，真资源叉还没打包。

## P30・发版与「更新后扩展失效」修复（2026-12-14）

结论先行：0.3.0 正式发到 Gitee Release，随后又在真实更新流程里挖出一个只有更新过才会撞上的问题——应用内更新是整包替换，更新完 macOS 会把快速预览扩展记成「未启用」，空格预览直接失效。修好后补发 0.3.1。

### 发版结论

| 版本 | 状态 | 说明 |
| --- | --- | --- |
| 0.3.0 | 已发 | P19–P29 全量功能，`latest.json` 指向它；从 0.2.0 实测「检查更新 → 下载 → 安装 → 重启」通过 |
| 0.3.1 | 已发 | 修更新后 appex 掉启用状态；功能与 0.3.0 相同 |

两版都是 arm64 thin + Apple Development 签名，别的机器首次打开需要右键「打开」；Developer ID 与公证仍未做。

### 更新后扩展失效：怎么发现的

在 0.2.0 上点「下载并安装」升到 0.3.0，装完 `pluginkit -m` 里 `app.plico.desktop.quicklook` 前面**少了 `+`**（FinderSync 还是 `+`）。也就是整包替换之后 pkd 把新 appex 当成了新东西，登记上了但没启用。命令行装的不会出现，因为 `install-app.sh` 自己跑了 `lsregister` + `pluginkit -a`，而更新走的是 Tauri 的整包替换，没人补这一步。

### 改了什么

| 位置 | 改动 |
| --- | --- |
| `src-tauri/src/extensions.rs` | 新增：版本号与 `app_config_dir/extensions-version` 不一致时，后台线程跑 `lsregister -f` → 两个 appex 各 `pluginkit -a` + `pluginkit -e use -i` → `qlmanage -r`，然后写入当前版本 |
| `src-tauri/src/lib.rs` | setup 里挂 `extensions::ensure`（仅 macOS） |
| `version.json` / 三处版本号 | 0.3.1 |

只在**版本变化**时动手，所以用户手动在「系统设置 → 通用 → 登录项与扩展」里关掉的扩展不会每次启动被强行打开——这一点专门验过。

### 验证

- 反向：装 0.3.1 → `pluginkit -e ignore` 关掉快速预览 → 删掉版本标记 → 重启应用 → 自动恢复成 `+`，标记写回 0.3.1。
- 正向：标记已是 0.3.1 时关掉扩展再启动 → 保持关闭，不被抢回。
- 端到端：装 0.3.0 dmg → 应用内更新到 0.3.1 → 重启后两个扩展都是 `+`，`extensions-version` = 0.3.1。
- 线上：`latest.json` = 0.3.1，两个 Release 的 dmg / app.tar.gz 都是 200；远端更新包与本地 sha256 一致，tar 内 `PlugIns` 两个 appex 齐全；dmg 挂载后同样齐全。

### 已知边界

- 更新包仍然只覆盖 `darwin-aarch64`，Intel 机器没有条目，也就不会被提示更新（真装了也跑不起来）。
- 首次打开仍需右键（无 Developer ID / 无公证），下载页还没有写这句提示。

## P31 · 红绿灯对齐头部行 + 浅色纯白

用户发截图指出：左上角三颗按钮贴在窗口顶端，跟右上角的格式按钮不在一条线上；同时浅色模式背景是 `#ececed` 灰，希望改成纯白。

### 改了什么

| 位置 | 改动 |
| --- | --- |
| `src/styles.css` | `--bg-window`：`#ececed` → `#ffffff`；暗色主题补一条 `--bg-window: #1e1e1e`，免得纯白底吃掉浅色字 |
| `src-tauri/src/chrome.rs` | 新增：把三个标准按钮（tag 0/1/2）的垂直中心摆到窗口顶部往下 `HEADER_HEIGHT / 2 = 23pt`，即 `.keka-head`（46px）那条中线上；窗口 `Resized` 时重算 |
| `src-tauri/src/lib.rs` | `mod chrome`；setup 里对 `main` / `browse` 各摆一次并在 400ms 后再补一次；`new_window` 建窗后同样处理；`app.run` 收到 `WindowEvent::Resized` 时对 `main` 与 `win-*` 重算 |
| `src-tauri/tauri.conf.json` | `trafficLightPosition` `{13,14}` → `{13,23}`（只影响 tao 给的初始容器高度与横向缩进） |

### 踩到的两个坑

- **`trafficLightPosition` 的 y 不控制按钮纵向位置**。翻 `tao 0.37.3` 的 `inset_traffic_lights`：它只改标题栏容器的高度和按钮的 x，按钮始终贴着容器顶端，所以光调这个值永远对不齐。
- **自己 `setFrame` 也不能直接按 `superview.bounds` 算**。macOS 26 上按钮父视图是 360×37 的标题栏容器，但它并不贴在窗口顶部（实测差 7pt），按 `bounds.height - 23 - h/2` 算出来中心落在 30pt 处，比目标低 7pt。改成摆一次 → 用 `convertRect:toView:nil` 换算到窗口坐标 → 量实际中心 → 补差值，循环两次收敛。

### 验证

- 应用内自测（`chrome.rs` 内临时打印后已删）：三颗按钮 `center_from_top = 23`，与格式按钮（`height: 24px`，在 46px 头里居中）同高。
- 截图（`screencapture -l <window id>`）：三颗圆点中心 22.5pt、7Z 按钮中心 23.25pt，肉眼一条线；背景 `#ffffff`。
- 注意：本机在远程/录屏状态下，窗口左上角会被 macOS 26 的窗口共享指示胶囊（独立窗口 `WindowSharingSessionButton`，66×20）盖住，区域截图看不到圆点，只有按窗口号截图才看得到；AX 报出来的按钮位置（offset 8 / 16×16）与实际渲染不符，不能用作判据。

### 签名决策（2026-12-14 定）

不买 Developer ID。Plico 维持 `Apple Development: 136208716@qq.com (LFG25526BM)` / Team `MCJL6VLRBQ` 签名，定位为**内部测试分发**：不做公证、不出 Intel/universal 包、不追求双击即开。别的机器首次打开右键「打开」即可，这条写进下载页即可，不再作为缺陷跟踪。

## P31.1 · 加密 zip 的三方互操作验证（D8）

用的是 P29 之后一直在用的三套工具：7-Zip 23.01（`/tmp/7zun/7zz`）、Keka（`/Applications/Keka.app`，走它的 `--cli 7zz`）、以及 macOS 自带的 libarchive（`bsdtar 3.5.3 / libarchive 3.7.4`，`ditto` 和归档实用工具都走这条）。

### 正向：Plico 造的 AES zip 别人能不能解

语料：4 个文件（空文件、300 KB 随机、`中文 名称.txt`、普通文本），密码含空格 `p@ss w0rd`。

| 读取方 | 结果 |
| --- | --- |
| 7-Zip `7zz t/x -p` | **通过**，4 条目全部正确 |
| Keka（`Keka --cli 7zz x`） | **通过**，内容逐字节一致 |
| libarchive（`bsdtar -x --passphrase`） | **内容正确但报错**：每个加密条目打一行 `Unsupported ZIP compression method (aes)`，进程 `exit 1`，解出的文件哈希与源一致 |
| Info-ZIP `unzip` 6.0 | 不支持 AES（`need PK compat. v5.1`），属预期 |
| `ditto -x -k` | 需要交互式密码，脚本里无法验证；行为同 libarchive 待确认 |

### 反向：别人造的 AES zip Plico 能不能解

| 产物 | 结果 |
| --- | --- |
| 7-Zip `-mem=AES256` | **通过**，4 文件一致 |
| Keka 打包（`--cli 7zz a -mem=AES256`） | **通过**，4 文件一致 |
| 密码错误 | 明确报「密码错误」，退出码 11，不落半成品文件 |

### 查到的三件事

1. **libarchive 对我们的包报错、对 7-Zip 的包不报**。已做过排除：把 7-Zip 的包逐项注入我们头部的差异（UTF-8 标志位、`version made by`、外部属性、去掉 `0x000a` 时间戳 extra、条目顺序、`__MACOSX` 目录项），注入后 `bsdtar` 依旧 `exit 0`；反向把我们的包清掉 UTF-8 位、改 `version made by`、把 AES 里的方法从 Deflate 降成 Store，**依旧 `exit 1`**。所以触发条件还没定位，剩下要逐字节 bisect 头部。
2. **7-Zip / Keka 在 AES 里一律用 Store**（`-mem=AES256` 时即使指定 `-mm=Deflate` 也退化成 Store），我们的写入器是 AES-256 + Deflate。这个差异不是告警的原因（我们的 Store 版同样告警），但对第三方读者更友好。
3. **顺手发现的真缺陷**：我们写的 `__MACOSX` 目录条目 DOS 时间戳是 0，`7zz l` 显示成 `1980-01-01 00:00:00`。

### 结论

互操作性本身是通的——AES-256 加密内容在 7-Zip 与 Keka 上都完好，反向也通。唯一没清的是 libarchive 那条「能解但报错」的路径，它会污染脚本的退出码，也可能让访达双击后弹「操作失败」。下一步优先级：先让人在访达里双击一次确认表现，再决定要不要花半天做头部 bisect。

### P31.1 续：告警的根因（已修）

前面 bisect 到一半没定位，是因为一直在看**主条目**的头部。真正的触发点是那些 `__MACOSX/…/._name` 元数据条目——去读 libarchive 的 `archive_read_support_format_zip.c` 才看清：它读 AppleDouble 时会单独判一次压缩方法，只认 `0`（Store）和 `8`（Deflate），AES 的 `99` 直接落到 `default`，打的就是那句不带编号的 `Unsupported ZIP compression method (aes)`。带编号的那句才是主数据路径。所以告警条数一直等于 `._*` 条目数（4 个文件 → 4 条），而我之前注入头部差异怎么改都不影响。

修法（`crates/plico-formats/src/create.rs`）：

| 改动 | 理由 |
| --- | --- |
| 有密码时不再写 AppleDouble | 加密的 `._name` 触发上述告警；明文塞进加密包又会通过 `__MACOSX/` 树把文件名泄露出去。两头不划算，加密包干脆不带元数据 |
| `__MACOSX/…` 目录条目给上真实时间 | 原来留空，DOS 时间落到 `1980-01-01 00:00:00`，`7zz l` 里很难看 |
| `settings.keepXattrs.tip` 补一句「加密 zip 不写」 | 开关在加密场景下不生效，得写出来，和 P29 那条橙色提示同一套口径 |

验证：

- `plic add enc.zip src -p …` 后 `bsdtar -x --passphrase` → **exit 0**，无任何告警，内容哈希与源一致；`7zz l` 里不再有 `__MACOSX`，目录时间正常。
- 未加密包行为不变（仍写 AppleDouble），`bsdtar` 同样是 exit 0。
- 新增回归测试 `encrypted_zip_leaves_the_metadata_tree_out`（`tests/p28.rs`），钉住「加密包不含 `__MACOSX`」且内容能正确解回。
- `cargo test --workspace` 全绿（新增 1 条，共 19 个测试文件全通过）、`npx vue-tsc --noEmit` 无错。

### P33 收尾：真资源叉、zip64、一键回归

计划里剩的三项缺陷一次清掉。

#### D5 资源叉写真实数据

`xattr.rs` 原来的 AppleDouble 把 `com.apple.ResourceFork` 当普通 xattr 塞进 ATTR 表，条目表里 id=2 只写了个长度 0 的占位——用 `xattr -p` 读回来是空的。改成和 `ditto` 同构：

| 位置 | 之前 | 现在 |
| --- | --- | --- |
| ATTR 表 | 资源叉混在普通属性里 | 只放普通属性，资源叉被摘出去 |
| 条目表 | 9 号 FinderInfo + 2 号空占位 | 9 号 FinderInfo 在前、2 号在后，指向文件尾的真实数据块 |
| 没有资源叉时 | 长度 0 占位 | 偏移指到文件末尾、长度 0（与 ditto 一致） |
| 读回 | 不解析 2 号 | 长度非 0 时还原成 `com.apple.ResourceFork` |

验证：2048 字节假资源叉经 zip 往返后 `xattr -p -x` 两侧一致；`ditto -x -k` 解我们打的包，资源叉也一致（说明不是「只有自己能读」）。新增单测 `resource_fork_goes_into_the_id2_slot`，钉住条目顺序 9/2、2 号偏移长度指向真实块、解析能还原。

#### D7 zip64：用强制开关代替 4 GiB 语料

本机磁盘只剩 2.4 GiB（`target` 占 8.5G），造不出 4 GiB+ 语料。`zip_parallel.rs::write_archive` 顶部加了一个测试专用开关：

```
let force_zip64 = std::env::var_os("PLICO_FORCE_ZIP64").is_some();
```

它同时 OR 进 `big`（每条记录是否带 zip64 扩展字段）和 `needs_zip64`（是否写 zip64 EOCD + locator），所以一条命令就能把三段 64 位链路全走一遍。生产环境不设这个变量，行为与之前完全一致。

验证：`PLICO_FORCE_ZIP64=1 plic add z64.zip src` 的产物 → `7zz t` 通过、`bsdtar -x` exit 0 且内容一致、Plico 自解一致。新增 `tests/zip64.rs`（独立进程，避免环境变量串到别的用例），断言产物里有 `50 4b 06 06`（zip64 EOCD）与 `50 4b 06 07`（locator）并能解回。

**口径要说清**：真 >4 GiB 单文件、真 >65535 条目、真 >4 GiB 偏移这三种「量大到必须 64 位」的情形仍然没实测，覆盖的是「64 位编码路径本身」。等磁盘宽裕时再补，属于验证债而不是已知缺陷。

#### D11 一键回归

新脚本 `scripts/check.sh`，挂到 `npm run check`：

| 段 | 做什么 |
| --- | --- |
| 依赖 | 缺 `7zz` 就下 `7z2301-mac.tar.xz`、缺 `rar` 就下 `rarmacos-arm-712.tar.gz`，缓存在 `~/.cache/plico-test`（不再依赖 `/tmp`，一清就整轮白跑）；再现场用 rar 压一份 `.rar` 给 `p2` 的读取用例 |
| Rust | 导出 `PLICO_7ZZ` / `PLICO_RAR_CLI` / `PLICO_RAR` 后跑 `cargo test --workspace`；失败时额外 grep 出 `error` / `FAILED` / `panicked` 行，免得被 `tail` 截掉 |
| 前端 | `npx vue-tsc --noEmit` |
| 结论 | 一行通过/失败，退出码透传给 npm |

依赖没备齐时直接退出 1，而不是「环境变量缺失 → 用例静默跳过 → 全绿」。这一点是脚本存在的意义：之前 `PLICO_RAR` 指到不存在的路径，那组用例只是 `eprintln!` 一句就过了。

实测：冷启动下载 → 全量测试 → 类型检查一把过。

### P34 双击压缩包不再弹窗

反馈是「解压操作不需要这个弹窗，直接解压到当前目录」。原来双击压缩包会拉起主窗（一个只有任务行的 360×430 小窗），内容还默认落到同名文件夹里。

改法：主窗在 `tauri.conf.json` 里改成 `visible: false`，什么时候露脸由外面那件事决定。

| 场景 | 行为 |
| --- | --- |
| 双击压缩包 / 拖到 Dock 图标 / 「用 Plico 打开」 | 窗口不出现，包直接解在**压缩包所在目录**（不套同名文件夹） |
| 空手启动（点 Dock、Launchpad） | 前端初始化完主动 `show_main`，窗口照常出现 |
| 隐藏着的时候点 Dock 图标 | 走 `RunEvent::Reopen` 把窗口叫回来（启动后 2.5s 内的 Reopen 忽略，那是 `open -a` 顺手送的） |
| 拖进已经开着的窗口 | 仍按「解压到同名文件夹」偏好走，这是应用内操作，用户看得见 |

踩了三个坑，都记在这儿：

1. **Opened 事件比 setup 还早**。第一次实现里判断「主窗可见吗」，可那时 `get_webview_window("main")` 还是 `None`，代码 `continue` 掉了，标记没立起来，5 秒兜底计时器照样把窗口弹出来。现在窗口不存在也按「藏着」处理。
2. **`open -a` 会先送一个 Reopen**。系统一激活就把窗口显示出来，静默解压白做。启动后 2.5 秒内的 Reopen 直接忽略（此时用户不可能点 Dock）。
3. **500ms 兜底太早**。现在兜底拉到 5 秒，只防 webview 挂掉；正常显示由前端决定——它才知道待处理列表是不是空的，比后端猜时间可靠。

另外两处配套：加密包撞上密码时先把窗口叫出来（`show_main`），否则密码框会弹在一个看不见的窗口里；`tasks.accept` 加 `beside` 参数，从外部丢进来的包走「解到包旁边」，拖进窗口的仍按偏好。

跟进（用户反馈「未加密包还是弹窗」）：真正漏的是 `Reopen`——访达双击除送文件，还会把应用激活，这次激活和「用户点 Dock」在系统层面是同一个事件，之前只在启动后 2.5s 内屏蔽，运行中再双击照样把窗口顶出来。现在改成「最近 1.5s 内有文件进来就忽略 Reopen」（`LAST_FILE_OPEN` 时间戳），点 Dock 因为没有文件事件，不受影响。

验证（都跑了）：

- 双击 `pack.zip` → 可见窗口「无」，`a.txt`/`b.txt` 落在包旁边。
- 隐藏状态下点 Dock → 窗口回来。
- 空手启动 → 窗口 4 秒内出现。
- `npm run check` 全绿。

### P35 压缩高级参数 + 三处体验债

这一轮先补对 Keka 的功能差距（线程数、排除规则），再把用户点出来的三个小毛病一并清掉。

**压缩高级参数**

| 能力 | 落地 |
| --- | --- |
| 压缩线程 | `CreateOptions.threads`：7z 走 `-mmt=N`，zip 走自研并行写入器的 worker 上限（0 = 自动，7z 吃满核、zip 封顶 8） |
| 排除规则 | `CreateOptions.exclude`：`*` / `?` 通配，按「整条相对路径 / 文件名 / 任一目录段」三套口径匹配；zip、tar 在建包时剪枝，7z 交给 `-xr!` 并同步统计口径 |
| 入口 | 设置面板「压缩线程」「排除规则」；CLI `--threads` / `--exclude`（可重复） |

实测（90 MB 随机数据，debug 构建）：7z `-mmt=1` 29.3s → `-mmt=8` 6.9s；zip `--threads 1` 20.9s → `--threads 8` 6.1s。排除规则的 zip/7z 两端到端用例在 `crates/plico-formats/tests/exclude.rs`。

顺手修掉一个统计 bug：7z 走 7zz 时报告的数来自 `measure()`，它原先不认排除规则，会报「4 个文件、跳过 0」，而包里其实只有 2 个。现在两边共用 `is_excluded`。

**进度条闪一下**

几十毫秒就完的小包会先画出一条 0% 空条，再连任务一起消失。改成 260ms 观察窗：任务跑满 260ms 才出条，窗口内完成的任务只剩「完成」那一行；暂停中的任务条照旧保留。

**340pt 窄窗的格式菜单**

菜单右缘跟头部 12px 内边距对齐（原来 10px，视觉上和格式按钮错开 2px），加 `max-width: calc(100vw - 24px)`；格式名 + 「需安装 rar」改成单行、超长省略号，不再把行高顶开。

**7z 属性面板补全**

`Technical` 原来只解析归档段的 `Method` / `Solid` / `Blocks` / `Headers Size` 和第一条文件的 CRC。现在按条目逐条累计：

| 字段 | 来源 | 面板 |
| --- | --- | --- |
| 字典大小 | `LZMA2:24` → 16 MiB（含 `BCJ LZMA2:22` 这类前缀） | 新增「字典大小」 |
| 块大小 | 条目里的 `Block` 序号分组累加，取最大一块 | 新增「块大小」，全部块挂在 tooltip |
| CRC 覆盖 | 有 CRC 的条目数 / 条目总数（目录不算） | 新增「CRC 覆盖 3/3 条」 |
| 首条 CRC | 保持原样 | 保留 |

验证：新增 `tests/technical.rs`（无 7zz 时跳过）；界面实测 `s.7z` 显示 `LZMA2:19 / 字典 512 KB / 块数 1 / 块大小 488.3 KB / CRC 3/3 条 / 首条 58EDA908`。

**测试与磁盘**

`p21` 的取消用例原来造 160 MB 临时数据，磁盘一紧就直接 ENOSPC 挂掉。改成 64 MB、取消阈值 12ms，跑完 0.19s。`npm run check` 全绿。

## P36 深度测试与 7z 写入加固（2026-12-14）

完整报告见 `docs/test-report-2026-12-14.md`。要点：

- 功能矩阵 63 项断言全过（7 种目录型归档 + 8 种单文件流，含第三方互操作）。
- 7z 写入从「让 7zz 自己递归」改成「候选清单 `@list` 显式喂给 7zz」，修掉三个真问题：符号链接环导致整包失败、emoji 文件名被判成非法条目、排除规则被 7zz 重扫绕过。
- 7zz 的 stderr 改为边读边留尾部，失败时错误信息里带上 7zz 原话。
- flate2 后端显式锁 `zlib-rs`；性能复测改用 release（早前 debug 测出的「zip 慢 10 倍」是构建模式假象）。128 MiB 不可压：Plico zip 2.39 s（ditto 2.48 s）、7z 6.37 s（7zz 6.89 s）、tar.gz 1.70 s（bsdtar 2.30 s）；解包 zip 0.28 s（ditto 0.74 s）、7z 0.26 s（7zz 2.46 s）。
- 新增 `crates/plico-formats/tests/sevenzip_listfile.rs`；`tests/batch.rs` 条目数断言按「7z 包内不含非空目录条目」的新口径调整。
- 遗留：`--symlinks store` 对 7z 尚未真正生效（`collect` 里 Store 与 Skip 同分支），已写进报告待修。

## P37 Finder 右键菜单（2026-12-16）

目标：在访达里直接右键选「用 Plico 压缩」，不用先开 App。此前右键能看到的「服务 ▸ 用 Plico 压缩」来自主 App 的 `NSServices`，能力只有「压成 zip、不带格式选择」。

**做了什么**

- `FinderSync.swift`：`menu(for:)` 支持单个文件夹 / 单个普通文件 / 多选三种压缩入口；新增 `compressMenu` 子菜单，格式为 zip / 7z / tar.gz；归档文件不给压缩项，只给「用 Plico 解压到此处」；另外补了「在 Plico 中打开」。菜单文案跟系统语言走（扩展在沙箱里读不到 App 内的语言偏好）。
- `urlcmd.rs`：`plico://compress` 支持 `src` / `src2` / `src3`… 多源 + `format`（`7z` / `tgz` / 其它按 zip），默认输出名按「单文件去后缀、单目录用目录名、多选用父目录名」生成；成功后不再把窗口叫到前台（失败仍然叫回来）。
- 扩展加载根因：appex 的入口必须是 Foundation 的 `NSExtensionMain`，用 `NSApplicationMain` 时进程能活下来（`pgrep` 有命中、`pluginkit` 显示启用），但扩展对象从未被创建，Finder 拿不到菜单。`main.swift` 改成 `@_silgen_name("NSExtensionMain")` 后菜单立刻出现。

**验证（GUI，实机）**

- 右键 `a.txt`：出现 `用 Plico 压缩此文件 ▸ 压缩为 zip / 压缩为 7z / 压缩为 tar.gz` 与 `在 Plico 中打开`；点「压缩为 zip」后 `a (1).zip` 落在同目录（原有 `a.zip` 已存在，Plico 自动加序号），主窗口没有抢前台。
- 右键 `a.zip`：只有 `用 Plico 解压到此处` 与 `在 Plico 中打开`，没有压缩项。
- 归档文件在图标上出现「归档」徽标（badge），非归档文件没有。
- `npm run check` 全绿（注意：`cargo test -p plico-formats --test batch` 需要 `PLICO_7ZZ`，否则三条 7z 用例会假失败）。

**发布前抓到的一个真 bug（0.3.2 修）**

批量建 7z 时临时清单文件叫 `plico-7z-<pid>-<纳秒>.list`。同一进程里两个线程同时建包，纳秒可能相同 → 清单文件撞车，先跑完的那个 `remove_file` 把另一个正在读的清单删掉，7zz 报 `errno=2` 退出 1，结果就是「三个源只出了两个包」。`cargo test --workspace` 因为多测试并行跑，大约三成概率复现。改成 `plico-7z-<pid>-<自增序号>-<纳秒>.list` 后连跑 8 轮全绿。另外 `create_each` 里单个源的失败原因不再被吞掉（原来是 `Err(_)`），现在会打印到 stderr，少一个包时能看到 7zz 的原话。

## P38 开源到 GitHub（2026-12-22）

- 许可证定为 MIT（`LICENSE`），版权行写 BinSail。
- 仓库不再携带 7-Zip 的 `7zz` 二进制与 `docs/Plico-Logo-variants/` 设计稿：前者改成 `scripts/fetch-7zz.sh`（`npm run fetch-7zz`）从 7-zip.org 拉取，`build-app.sh` 打包前会自动调用；后者是 7.8 MB 的过程稿，发布用图标已固化在 `src-tauri/icons`。两者都进了 `.gitignore`。
- 注意历史：`0b72c2d` 之前的提交里仍含 5.4 MB 的 7zz blob（当时随包分发、附了 LGPL 文本）。不重写历史是因为远端已有 v0.3.0–v0.3.2 的 tag 与 Release，重写会让这些指向对不上。
- GitHub 仓库 `BinMist/plico`（public），topics：macos / tauri / rust / vue / zip / 7z / compression / finder-extension / quicklook。推送用 SSH（本机 `id_ed25519` 已加到账号），`origin` 仍是 Gitee、upstream 保持 `origin/main`，GitHub 用 `git push github main`。
- 发行与更新通道不动：dmg 与 `latest.json` 仍在 Gitee Release。

## P39 GitHub 变成第二个下载源（2026-12-22）

- GitHub Release `v0.3.2` 已建，资产是 Gitee 那两份同一构建：`Plico_0.3.2_aarch64.dmg` 与 `Plico_0.3.2_aarch64.app.tar.gz`（各 11 MB）。下载地址 `https://github.com/BinMist/plico/releases/download/v0.3.2/...`，实测 200、11,527,570 字节。
- `scripts/release.sh` 加了 GitHub 段：按 tag 找 Release，没有就用 notes + 安装说明建一个；上传前先查同名资产（GitHub 重复 POST 会 422），已存在就跳过；令牌从钥匙串 `security find-internet-password -s github.com -w` 取，没有就只发 Gitee，不中断。结尾补了 `git push github main`（远端不存在则跳过）。用 `TAG=v0.3.2` 跑过这段，两个资产都正确识别为「已存在，跳过」。
- 应用内「检查更新」**没有**改：还是 Gitee 的 `latest.json`，因为 0.3.x 已装用户靠它升级。要双源得发 0.3.3（`tauri.conf` 的 endpoints 加一条，`latest.json` 得按源各出一份，否则 GitHub 那份仍指向 Gitee 下载地址）。
- 应用内帮助/关于/爱心的链接从 Gitee 改到 GitHub（`lib.rs` 五处），下次发版生效。
- 踩坑：`echo "... $TAG（中文括号"` 在 macOS 自带的 bash 3.2 里会把全角括号的字节吃进变量名，报 `TAG?: unbound variable`。以后变量后面紧跟中文一律写 `${TAG}`。

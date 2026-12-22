# Plico

macOS 归档工具。拖进来就压，拖进来就解——窗口里只有任务，没有列表。

Rust + Tauri 2 + Vue 3。读 zip / 7z / tar 家族 / gz·bz2·xz·zst·lzma·lz·br·lz4 / RAR / ISO，写 zip（AES-256）/ 7z（可连文件名加密）/ tar 家族 / 单文件流。界面按 Keka 的形态做，另外带访达右键菜单与快速预览扩展。

## 快速开始

需要 Xcode 命令行工具、Node 20+、Rust stable。

```bash
npm install
npm run fetch-7zz     # 拉取随包分发的 7zz（仓库不含该二进制）
npm run tauri dev     # 起窗口
npm run app           # 出一条能直接装的 app（含两个扩展 + 签名 + 自检）
npm run check         # 一键回归：依赖准备 → Rust 测试 → 前端类型检查
```

`npm run check` 会自己把 7zz 与 rar 下载到 `~/.cache/plico-test`；没有 rar 时相关用例跳过，不会假装通过。

## 下载

两个渠道，同一份构建（都从同一次 `scripts/release.sh` 产出、同一个签名）：

- GitHub Releases：<https://github.com/BinMist/plico/releases>（有 `latest.json` 里的版本说明）
- Gitee Releases：<https://gitee.com/binsail/plico/releases>

只提供 Apple Silicon（arm64）的 dmg。没有 Developer ID 公证，首次打开被拦时右键 → 打开。

## 仓库与发行

- 代码、提交历史、问题跟踪以 GitHub 为主仓：<https://github.com/BinMist/plico>
- 应用内「检查更新」仍读 Gitee 的 `latest.json`：已装的 0.3.x 靠这个地址升级，换掉会让老用户断更。GitHub 那边的 `main` 与 Gitee 保持同一个提交，`scripts/release.sh` 发版时会同时往两处 Release 上传产物。
- 本地两个远端：`origin` = Gitee，`github` = GitHub。`git push origin main && git push github main` 保持同步。

## 许可证

代码以 [MIT](LICENSE) 许可发布。

仓库**不包含** 7-Zip 的 `7zz` 二进制，构建时由 `scripts/fetch-7zz.sh` 从 7-zip.org 下载。该二进制不适用上面的 MIT 许可：它是 LGPL-2.1（含 unRAR 限制）的第三方程序，对应许可证原文在 `src-tauri/binaries/7zz-License.txt` 与 `LGPL-2.1.txt`，随发布产物一起分发。RAR 的写入需要系统安装 RARLAB 的 `rar` 命令行，本仓库不分发。

产品名与图标不在 MIT 授权范围内。

---

以下是开发过程中的实现笔记，按版本累积：

当前是 P6，主窗口按 Keka 的形态重做：340×310 的任务队列窗口，右上角一颗格式按钮，其余都在设置里。拖入文件/文件夹按当前格式压到旁边，拖入压缩包直接解到它所在目录；多个任务可以并存，每个任务一条细进度条和一颗取消按钮。往日的归档列表、目录树、预览、多选批量、拖拽导出全都撤掉了——Plico 回到"压缩器"，引擎没变，命令行也没变。

## 结构

```
crates/plico-core      格式探测、条目模型、路径净化
crates/plico-formats   zip / 7z / tar 家族读写实现
crates/plico-cli       plic 命令行
src/                   Vue 3 界面（Keka 形态）
src-tauri/             Tauri 壳与命令
docs/dev-plan.md       开发规划
```

## 开发

```bash
npm install
cargo test                 # 核心与格式层
npm run tauri dev          # 起窗口
cargo run -p plico-cli -- l tests/fixtures/sample.zip
```

样本归档由 `scripts/gen-fixtures.sh` 生成，图标由 `scripts/gen-icon.py` 生成。

## 已完成 / 未完成

- 已完成：任务可暂停/恢复、完成时发系统通知（窗口不在前台才打扰）、7z 可连文件名一起加密；zip 条目名兼容 GBK（Windows 打包的中文名不再乱码）；解压还原修改时间与执行位、空目录不丢、重名时整个根目录一起改名；支持 WinRAR 的 `.part1.rar` / `.z01+.zip` / `.r00` 分卷命名，撞名可以选「每次都问我」，「解压到…」可自选落点；读取覆盖 zip / 7z / tar 家族 / gz / bz2 / xz / zst / lzma / lz / br / lz4 / RAR（含 `-mhe=on` 加密头与分卷）/ ISO 镜像，写入 zip（AES-256）/ 7z（含加密）/ RAR（需系统装有 RARLAB 的 `rar` 命令行）/ tar 家族 / 单文件流；Keka 形态的任务队列、拖入即压/解、格式下拉、多任务并行与取消、完成即在访达中定位；独立设置窗口（语言、同名策略、默认格式、压缩方法滑杆、分卷、密码、排除 Mac 元数据、校验、启动检查更新、临时目录保留）；中英双语；应用内自动更新；dmg 分发；访达扩展；CLI 与 GUI 同源。
- 未完成：签名公证（要 Apple Developer ID，当前 ad-hoc 签名）、Intel Mac 构建、Windows 版本。见 `docs/dev-plan.md`。

## 主窗口

340×310，跟着 Keka 的度量走：

- 右上角 `ZIP` 按钮点开是格式表（7z / zip / tar / tar.gz / tar.bz2 / tar.xz / tar.zst / lzma / lz / br / lz4），选完立刻落盘，下一次拖入就用它。
- 拖文件或文件夹进窗口 = 压缩。单源以源名命名，多源叫「归档」，产物落在源旁边，同名自动加序号。
- 拖压缩包进窗口 = 解压，解到包所在目录，同名文件按设置里的策略处理（默认保留两者）。
- 任务行：文件图标 + `创建 "x.zip"` / `解压 "x.zip"`，运行中有一条 3px 蓝色进度条、一颗暂停（⏸ / ▶）和一颗取消按钮；完成后打勾，点一下在访达里定位产物。
- 一次丢进一堆包也不会一起抢磁盘：超过设置里「同时进行的任务」数量的，行里显示「等待中…」排着，前一个结束自动接上。队列顺序就是执行顺序，自上而下先跑在上；排队行可以直接拖动换位，hover 时浮出的 ↑ 一键插到队首。
- 一次拖进多个项目时，默认合成一个包；设置里打开「多个项目时各自成包」后，每个源各打一个包（Keka 的行为），落在各自旁边、以源名命名。一个源失败不拖累整批，完成时报「已分别创建 N 个包 · M 个失败」。
- 7z 的解压与校验交给内置 7zz 多核跑（可压物料上比自家单线程 reader 快 4 倍左右），列目录与预览仍走内置 reader，不需要起进程。
- 解压断点续传：中途退出、崩溃或被取消，下次打开会在列表顶部摆一行「上次没解完 …」，点「继续」只补没写完的条目。进度按条目记账，落在 `~/Library/Application Support/app.plico.desktop/jobs/`；压缩不做续传（整包重写，续等于重来）。
- 空状态：拖放提示 + 「选择文件…」「解压…」两个按钮，`⌘O` 也能选包解压。
- 底部右下一个滑杆图标开设置（`⌘,` 同效）。

双击归档、Finder 里「用 Plico 打开」、把文件拖到 Dock 图标，都会走到同一个入口：包就解，非包就压。

归档类型在 `src-tauri/Info.plist` 的 `CFBundleDocumentTypes` 里声明（zip / 7z / tar 家族 / gz·bz2·xz·zst / rar），`LSHandlerRank` 是 `Alternate`：只在「打开方式」里作为可选项出现，不去抢系统默认。改完这个文件必须重新打包并 `lsregister -f` 一次，访达的菜单才会认。

## 菜单

顶部菜单整份自建（`build_menu`，在 `src-tauri/src/lib.rs`），中文，条目只留 Plico 真有的东西，对齐 Keka 的分组：

- **Plico**：关于 Plico / 检查更新… / 设置…（⌘,）/ 服务 / 隐藏 Plico / 隐藏其它 / 全部显示 / 退出 Plico。
- **文件**：打开…（⌘O）/ 浏览归档…（⌘B）/ 最近打开（解压成功的包，最多 8 条，选一条即重新解压）/ 选择文件以压缩…（⇧⌘O）/ 关闭（⌘W）。列表来自 `history.json`，每次任务完成重建一次菜单。
- **编辑**：撤销 / 重做 / 剪切 / 拷贝 / 粘贴 / 删除 / 全选，全走系统预置项，输入框里也正常（自动填充、听写、表情符号由系统补）。
- **窗口**：只写了最小化 / 缩放 / 前置窗口，其余交给系统——把它挂成 `NSApp.windowsMenu` 后，填充、居中、移动与调整大小、全屏平铺、窗口列表都由 macOS 自己补，和 Keka 一模一样。
- **帮助**：Plico 帮助（Gitee 仓库页）/ 给 Plico 一些 Love ♥ / 第三方组件。

选文件、弹更新卡片这类要前端参与的动作，走 `menu://*` 事件到主窗口；设置、关于、帮助能直连后端就在 Rust 里做完。AppKit 自己塞的几条（全部关闭、全部最小化、退出并保留窗口）靠 `CFBundleDevelopmentRegion=zh_CN` + `CFBundleLocalizations` 跟着变中文，条目本身删不掉。

## 浏览归档

主窗口只管排队，看内容在另一个窗口：菜单「文件 → 浏览归档…」（⌘B）、或双击一条解压完的任务。窗口只开一个，换包时复用同一个窗口。

- 列表按需分页：一次向后端要 500 条，滚到哪取到哪，5 万条目的包也只渲染视口里的十几行（`archive_list` 的 `offset/limit`）。
- 目录是扁平路径 + 折叠，不是真建树；点目录行前面的三角或双击目录行收起/展开，收起状态参与后端的视图键，换筛选条件不会把折叠状态丢掉。
- 「名称 / 大小 / 压缩后」列头可排序，顶部筛选框按子串过滤（后端 `view_indices` 一次算完并缓存）。
- 双击文件用系统默认应用打开（后端 `open_entry_externally`）；`-mhe=on` 的 7z 会先要密码，输对了才列条目。
- 每行左侧有复选框，勾目录等于勾整棵子树（显示勾满），只勾了一部分子项时目录显示半勾；空格键切换当前行。底栏有「全选」（按当前筛选与折叠取全部文件）与「取消选择」；逐个把某个目录里的文件勾满时，这一堆路径会自动收成勾整个目录（Keka 也是这样），选中后出现「已选 N 项 / 解压所选…」，只解压选中的那些（后端 `extract_archive` 的 `only` 参数）。
- 解压目标受设置里的「解压到同名文件夹」控制：开启时进 `<归档所在目录>/<归档名>/`，关闭时就地平铺。
- 脚本/快捷指令可以直接开：`plico://browse?src=<归档路径>`。

## 设置

独立窗口（Keka 也是独立 Preferences），改一项存一项，没有保存按钮。存在 `~/Library/Application Support/app.plico.desktop/prefs.json`。

- 通用：语言（跟随系统 / 简体中文 / English）、启动时检查更新。
- 解压：同名策略（保留两者 / 跳过 / 覆盖）、解压到同名文件夹（默认开，关掉就平铺到归档所在目录）、解压完成后在访达中显示。
- 压缩：默认格式、同时进行的任务（1–4，默认 2，多出来的排队）、加密文件名（7z，`-mhe=on`）、压缩方法五档滑杆（存储 / 快 / 正常 / 慢 / 极限，真正传给引擎的是 0/1/3/5/7/9）、7z 固实压缩（`-ms=on`）、符号链接策略（跳过 / 保留链接（仅 7z）/ 跟随目标）、分卷（MB，0 不分卷）、压缩密码、排除 Mac 资源文件、校验结果。

改设置会广播到所有窗口（`prefs://changed`），主窗口顶部的格式按钮立刻跟着变，不会出现「设置里是 7z、实际按 zip 压」的错位。
- 维护：拖拽临时文件保留天数。

压缩密码存 macOS 钥匙串（`security` 通用密码项，服务名 `app.plico.desktop`），`prefs.json` 里只留一个「有没有存过」的布尔值；老版本留下的明文密码会在启动时自动搬进钥匙串并从文件里抹掉。密码只用于本机压缩任务，不参与更新与任何联网。

## 更新与发版

「检查更新」走两条源，谁先给答案用谁：

1. **`latest.json` + `tauri-plugin-updater`**（能直接装）：仓库根的 `latest.json` 通过 Gitee raw 提供，里面是版本号、说明、`darwin-aarch64` 的下载地址和 minisign 签名。插件校验签名、解包、替换 app、重启，全程不用打开浏览器。
2. **Gitee Release API**（只能看说明）：`releases/latest` 的 `tag_name` / `body` / `html_url`；再退一步读仓库根 `version.json`。这条在 `latest.json` 落后或插件不可用时兜底。

签名密钥不在仓库里：私钥 `~/.config/plico/updater.key`、密码 `~/.config/plico/updater-key.password`（都 0600），公钥写在 `src-tauri/tauri.conf.json` 的 `plugins.updater.pubkey`。**这两个文件丢了就没法再给老版本推更新**，要么备份，要么换密钥后让用户手动重装一次。

发版一条命令：

```bash
scripts/release.sh
```

它会：打包 app → 注入访达扩展并重签 → 用成品 app 打 dmg → 重打 `.app.tar.gz` 并签名 → 生成 `latest.json` → 在 Gitee 建 Release 并上传 dmg / tar.gz → 提交并推送 `latest.json`、`version.json`。

发版前记得改三处版本号（`package.json`、根 `Cargo.toml` 的 `[workspace.package] version`、`src-tauri/tauri.conf.json`）与 `version.json` 的说明。

两个坑已经踩过：

- **dmg 必须用 `scripts/package-dmg.sh` 打**，不能用 `tauri build --bundles dmg`：后者打 dmg 时用的还是注入扩展之前的 app，装到机器上右键菜单会缺项。
- **`tar` 要带 `COPYFILE_DISABLE=1 --no-mac-metadata`**：否则 bsdtar 会把扩展属性写成归档里的 `._Plico.app`，更新器解包时直接报 `failed to unpack`。

## 宣传文案

不做官网网页，文案只在 `docs/site.md`。下载地址就是 Gitee Release 列表：<https://gitee.com/binsail/plico/releases>。

## 第三方组件

**7-Zip 23.01（`7zz`，universal 二进制，5.4MB）** — 用于 7z 的加密写入与 RAR / RAR5 的读取，其余格式全走 Rust 实现。许可为 LGPL-2.1（大部分代码）+ 带 unRAR 限制的 LGPL（少量代码）+ BSD 3-clause，官方许可文本随包放在 `Contents/Resources/binaries/7zz-License.txt`，LGPL-2.1 全文放在同目录 `LGPL-2.1.txt`。源码可从 <https://www.7-zip.org/a/7z2301-src.7z> 取得；需要替换 7-Zip 版本时，换 `src-tauri/binaries/` 下的 `7zz` 与两份许可文本即可，`scripts/build-finder-sync.sh` 会重签内层二进制。

两条限制需要一直遵守：unRAR 源码不能用来重建 RAR 压缩算法（所以 Plico 自己不写 RAR——RAR 写入调的是 RARLAB 官方的 `rar` 命令行，装没装由系统决定）；改动了 7-Zip 的话不能以 7-Zip 之名继续分发。Plico 只用子进程调用 `7zz`，没有链接它的代码，主体仍是 MIT/Apache 双许可。

体积上，`7zz` 占 app 体积的三分之一（成品约 18MB，压缩后 dmg 约 8MB）。

## CLI 用法

```bash
plic l <archive>            # 列条目
plic i <archive>            # 看归档信息
plic x <archive> -C out     # 解压，--conflict overwrite|skip|rename
plic a out.zip src docs     # 创建归档，--level 0-9
plic a out.7z src           # 格式也可由扩展名推断：.7z/.tar.bz2/.tar.xz/.tar.zst…
plic a out.zip src -p 口令      # 加密压缩：zip 用 AES-256，7z 走随包的 7zz
plic a out.zip src --split 5M  # 分卷，切成 out.zip.001 / .002…
plic a out.zip a b --each      # 分别打包，得到 a.zip / b.zip
plic a out.zip src --delete-source  # 写完删源（不可恢复）
plic c out.gz file          # 单文件压缩：out.gz / out.bz2 / out.xz / out.zst，扩展名决定编码器
plic t <archive>            # 校验完整性
plic p <archive> <entry>    # 输出单个条目内容到 stdout
plic x a.zip --entry docs/a.txt -C out   # 只解压指定条目
```

支持读取：zip / 7z / tar / tar.gz / tar.bz2 / tar.xz / tar.zst / gz / bz2 / xz / zst。
支持写入：zip（AES-256 加密）/ 7z（含加密，走随包的 7-Zip `7zz`，写出来是 `-mhe=off` 即文件名不加密、不支持分卷；读取则 `-mhe=on` 的加密头包也认，输密码后才列目录）/ tar / tar.gz / tar.bz2 / tar.xz / tar.zst，以及单文件流 gz / bz2 / xz / zst（`plic c`，一次一个文件，不支持分卷）。

## Finder 服务

装好 `.app` 后（需要 bundle，`cargo run` 的裸二进制不行），在 Finder 里右击文件 → 服务：

- **用 Plico 解压到此处**：解到旁边的同名目录，`a.tar.gz` 得到 `a/`，撞名自动加序号。
- **用 Plico 压缩为 zip**：在源文件旁边生成 `folder.zip` / `a.txt.zip`，同样不覆盖已有文件。

处理在后台线程跑，完成后主窗口飘一条结果，并闪一下 Dock 图标，不抢焦点。加密归档因为没机会输密码，会提示「需要密码，请在 Plico 里打开输入」。

# Plico

macOS 归档工具。打开就能看懂压缩包里有什么，挑着解压，拖进去就打包。

当前进度到 P5：界面中英双语（跟随系统，可在设置里锁定），`⌘,` 打开设置面板（语言、同名文件策略、默认压缩格式、默认排除 Mac 资源文件、默认校验、解压后在访达中显示、启动时检查更新、拖拽临时文件保留天数、列表显示条目路径，设置写在本机 `prefs.json` 立即生效），应用内检查更新并直接下载安装（`tauri-plugin-updater` + minisign 签名，源是 Gitee 上的 `latest.json`，失败回落 Gitee Release API），分发用 `scripts/package-dmg.sh` 打出带访达扩展的 dmg、`scripts/release.sh` 一条命令发版，官网下载页在 `site/index.html`。

读取覆盖 zip / 7z / tar 家族 / gz / bz2 / xz / zst，写入覆盖 zip（含 AES-256 加密）/ 7z（含加密）/ tar / tar.gz / tar.bz2 / tar.xz / tar.zst，以及单文件流 gz / bz2 / xz / zst，能浏览、筛选、排序、预览并挑着解压（多选后工具栏出现「解压所选」），右键菜单里有预览、解压所选、复制路径、在访达中显示，列表里的条目可以直接拖到访达或其它应用里导出（拖拽用的临时目录在启动时自动清掉一天前的）。CLI 与 GUI 共用同一套引擎。装了 Plico 的访达扩展后，右键归档直接「用 Plico 解压到此处」、右键文件夹「用 Plico 压缩为 zip」，归档还会带个小角标。

## 结构

```
crates/plico-core      格式探测、条目模型、路径净化
crates/plico-formats   zip / 7z / tar 家族读写实现
crates/plico-cli       plic 命令行
src/                   Vue 3 界面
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

- 已完成：魔数 + 复合格式探测、全格式读取（含 RAR / RAR5）、流式解压与进度/取消、挑条目解压、校验、7 种写入格式、zip AES-256 与 7z 加密、加密头 7z 读取、分页列表、排序筛选、目录树折叠、文本（带轻量语法高亮）/图片（可缩放平移）/PDF 预览、多窗口、中英双语、偏好设置面板、应用内自动更新、dmg 分发、Finder 风界面。
- 未完成：签名公证（要 Apple Developer ID，当前 ad-hoc 签名）、Intel Mac 构建、Windows 版本。见 `docs/dev-plan.md`。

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

## 下载页

`site/index.html` 是单文件自包含的官网下载页（无外链资源），下载按钮指向 Gitee Release 列表。改了之后重新发布：

```bash
cd site && lark-cli apps +deploy --file-path ./index.html
```

线上地址：<https://fcn5hiac6s8r.doubao.link/app/app_17kt0yr0j8d>

## 第三方组件

**7-Zip 23.01（`7zz`，universal 二进制，5.4MB）** — 用于 7z 的加密写入与 RAR / RAR5 的读取，其余格式全走 Rust 实现。许可为 LGPL-2.1（大部分代码）+ 带 unRAR 限制的 LGPL（少量代码）+ BSD 3-clause，官方许可文本随包放在 `Contents/Resources/binaries/7zz-License.txt`，LGPL-2.1 全文放在同目录 `LGPL-2.1.txt`。源码可从 <https://www.7-zip.org/a/7z2301-src.7z> 取得；需要替换 7-Zip 版本时，换 `src-tauri/binaries/` 下的 `7zz` 与两份许可文本即可，`scripts/build-finder-sync.sh` 会重签内层二进制。

两条限制需要一直遵守：unRAR 源码不能用来重建 RAR 压缩算法（所以 Plico 只读 RAR，不提供 RAR 写入）；改动了 7-Zip 的话不能以 7-Zip 之名继续分发。Plico 只用子进程调用 `7zz`，没有链接它的代码，主体仍是 MIT/Apache 双许可。

体积上，`7zz` 占 app 体积的三分之一（成品约 18MB，压缩后 dmg 约 7.9MB）。

## CLI 用法（P2 起可用）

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

处理在后台线程跑，完成后主窗口提示条说明结果，并闪一下 Dock 图标，不抢焦点。加密归档因为没机会输密码，会提示「需要密码，请在 Plico 里打开输入」。

## 主窗口

没打开归档时是 Keka 那种窄窗（340×310）：顶栏右上选格式，中间虚线拖放区，下面四个勾选项（排除 Mac 资源文件 / 验证压缩完整性 / 压缩完成后删除源文件 / 分别压缩每个文件）。把文件拖上去或点拖放区选文件就**直接压到桌面**，没有额外的确认步骤。

打开归档后窗口才撑成 1000×680 的浏览形态，左边栏、列表、预览都在。目录行左侧的三角可以收起整棵子树，列头右上有「全部收起 / 全部展开」，键盘 `↑` `↓` 逐行移动（`⌘↑` `⌘↓` 跳首尾）、`←` `→` 收起、展开或退回父目录；右侧预览里图片支持滚轮缩放、放大后拖动、双击切 1x/2x，PDF 点「用预览打开」交给系统 PDFKit 翻页；文本按扩展名做轻量语法高亮（超过 20 万字符自动退回纯文本）。`⌘N` 新开窗口，每个窗口各看各的归档。侧栏的「最近打开」「压缩记录」各记 30 条（存在本机 app data 的 `history.json`），点一条直接重开。

![主窗口](docs/p4a-window-home.png)

## GUI 压缩

工具栏「压缩…」打开面板，布局参照 Keka：右上角是格式选择器（zip / 7z / tar / tar.gz / tar.bz2 / tar.xz / tar.zst），参数收在一块灰底卡片里——四档压缩方式滑块（存储 / 快速 / 标准 / 慢速）、分卷大小（带 1/5/10/50/100 MB 预设）、密码与重复密码。分卷产物是 `xxx.zip.001 / .002…` 连续切段，Plico 能直接打开，系统 unzip 需先手工合并。卡片下方还有三个勾选项：排除 Mac 资源文件（`.DS_Store` / `._*`，默认勾）、分别压缩每个文件（每个源一个包）、压缩后删除原文件（勾上会红字提醒，写完才删）。添加文件/文件夹（或直接把文件拖进窗口）、选存储位置也在这个面板里。默认存到桌面并以第一个源命名；目标同名时自动退成 `p3src (1).zip`（不覆盖），面板里会提前显示最终文件名。完成后自动打开产物并提示「已创建 xxx.zip，含 N 个文件」。

密码对 zip（AES-256，不是可被明文攻击的 ZipCrypto）和 7z 生效，选其他格式时输入框置灰；加密 7z 的分卷输入会被禁用（产物命名与现有分卷不一致）。打开加密归档会弹密码框，解锁后本次会话复用；解压与预览撞到密码错误会重新弹窗。

![压缩面板](docs/p4a-create-formats.png)

分割预设与密码校验：

![勾选项](docs/p4a-options.png)

![分割预设](docs/p4a-split-menu.png)

![密码不一致](docs/p4a-password-mismatch.png)

![格式选择](docs/p4a-create-menu.png)

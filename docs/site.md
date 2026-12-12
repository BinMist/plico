# Plico 官网文案

这份文档取代原先的 `site/index.html` 在线页面。只留文字，不做网页。

- 版本：0.2.0
- 系统要求：macOS 12 及以上，Apple Silicon（arm64）
- 下载：<https://gitee.com/binsail/plico/releases>
- 源代码：<https://gitee.com/binsail/plico>

## 标题与简介

**压缩与解压，干净利落。**

Plico 是一个为 macOS 从零写起的归档工具。窗口只有 340×310，形态照 Keka：拖进去就压，拖进去就解，剩下的事都在设置里。

体积 18 MB · ad-hoc 签名 · 首次打开需在「系统设置 → 隐私与安全性」放行。

## 功能

窗口里只有任务，没有列表。

- **拖进来就压**：文件或文件夹拖进窗口，按右上角选的格式压到源旁边，进度条走的是真实字节数。
- **拖进来就解**：压缩包拖进来，直接解到它所在目录；同名文件保留两者、跳过还是覆盖，设置里定。
- **多任务并行**：一次拖一堆也不排队，每个任务有独立的进度与取消按钮；完成后点一下在访达里定位。
- **格式随手换**：右上角一颗按钮，7z / zip / tar 家族七选一，选完立刻生效。
- **独立设置窗口**：压缩方法滑杆、分卷、密码、排除 Mac 元数据、默认格式、语言，改一项存一项。
- **访达扩展**：右键直接「用 Plico 解压到此处」「压缩此文件夹」，不用先开窗口。
- **菜单也是中文**：检查更新、设置、打开归档都在该在的位置，快捷键跟系统习惯一致。

## 格式支持

写 zip / 7z 时支持密码；7z 用随包的 7-Zip 23.01 引擎，RAR 只读。

| | |
| --- | --- |
| 读取 | zip · 7z · rar / rar5 · tar · tar.gz · tar.bz2 · tar.xz · tar.zst · gz · bz2 · xz · zst |
| 写入 | zip · 7z · tar · tar.gz · tar.bz2 · tar.xz · tar.zst |
| 加密 | zip（ZipCrypto）· 7z（AES-256，含加密文件名包读取） |
| 分卷 | zip / 7z 支持按 MB 切分，加密 7z 不分卷 |

## 安装

没有 Apple Developer ID，所以系统会给一次「未验证开发者」的提示。

1. 下载 `Plico_0.2.0_aarch64.dmg`，双击打开。
2. 把 Plico 拖到 Applications 文件夹。
3. 第一次打开如果被拦下，到「系统设置 → 隐私与安全性」点「仍要打开」；或在终端执行：

   ```bash
   xattr -dr com.apple.quarantine /Applications/Plico.app
   ```

4. 启用访达扩展：「系统设置 → 通用 → 登录项与扩展 → 访达扩展」勾上 Plico。

当前构建是 Apple Silicon（arm64）。Intel Mac 需要自行 `cargo build`，7-Zip 二进制已随包提供 universal 版。

## 命令行

`plic` 和 app 共享 `plico-core` / `plico-formats`，行为一致。

```bash
plic l  project.7z            # 列目录
plic x  project.7z -o ./out   # 解压
plic c  src -o src.zip        # 压缩
plic t  project.7z            # 校验
plic l  project.7z --json     # stdout 只出数据
```

CLI 的退出码是固定的：0 成功、2 用法错误、3 归档损坏、4 需要密码、5 冲突未解决。脚本里可以放心用。

## 页脚

© 2026 Plico · 用 Tauri 2 + Rust 写的。第三方组件：7-Zip 23.01（LGPL-2.1 + unRAR 限制）。
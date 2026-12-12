# Plico 官网文案

这份文档取代原先的 `site/index.html` 在线页面。只留文字，不做网页。

- 版本：0.2.0
- 系统要求：macOS 12 及以上，Apple Silicon（arm64）
- 下载：<https://gitee.com/binsail/plico/releases>
- 源代码：<https://gitee.com/binsail/plico>

## 标题与简介

**压缩与解压，干净利落。**

Plico 是一个为 macOS 从零写起的归档工具。列表是自绘的，键盘能走完所有操作；界面按 Finder 的度量来，放进系统里不突兀。

体积 7.9 MB · ad-hoc 签名 · 首次打开需在「系统设置 → 隐私与安全性」放行。

## 功能

不追求塞满功能，只把常用的几件事做顺。

- **流式解压**：大包边解边写，进度条走的是真实字节数。同名文件可选保留两者、跳过或覆盖。
- **目录树与逐行导航**：`↑` `↓` 逐行移动，`←` `→` 收起展开，`⌘↑` `⌘↓` 首尾跳转。
- **多选批量操作**：`⌘A` 全选后一次解压所选，或右键复制路径、在访达中定位。
- **预览带语法高亮**：空格预览代码与文本，十种语言着色，超过 200 KB 自动退回纯文本。
- **拖到 Finder 即解压**：把选中的条目直接拖出窗口，落到桌面或任意文件夹，等价于解压到那里。
- **访达扩展**：右键直接「用 Plico 解压到此处」「压缩此文件夹」，不用先开窗口。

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
import Cocoa
import FinderSync

/// Finder 里的 Plico 入口：右键菜单 + 归档文件角标。
///
/// 动作都交给 Plico.app 里的 `plic` CLI 或主程序执行 —— 扩展自己不解压、
/// 不碰归档格式，格式支持始终只有一份（Rust 那套）。
@objc(FinderSync)
class FinderSync: FIFinderSync {
    /// 归档后缀，判断「能不能解压」用
    private static let archiveExtensions: Set<String> = [
        "zip", "7z", "tar", "gz", "tgz", "bz2", "tbz2", "tbz",
        "xz", "txz", "zst", "tzst", "rar",
    ]

    /// 右键菜单里的四项
    private enum Action: Int {
        case extractHere = 1
        case compress = 2
        case openInPlico = 3
    }

    override init() {
        super.init()
        // 监视整块磁盘：桌面、下载、外接盘都能命中，比逐个目录注册省事
        FIFinderSyncController.default().directoryURLs = [URL(fileURLWithPath: "/")]
        if let badge = archiveBadge {
            FIFinderSyncController.default().setBadgeImage(badge, label: L("badge"), forBadgeIdentifier: "archive")
        }
        NSLog("PlicoFinderSync: ready")
    }

    // MARK: - 菜单

    override func menu(for menuKind: FIMenuKind) -> NSMenu? {
        let items = FIFinderSyncController.default().selectedItemURLs() ?? []
        guard !items.isEmpty else { return nil }

        let menu = NSMenu(title: "")
        let tag = ObjectIdentifier(menu).hashValue

        if let archive = singleArchive(in: items) {
            add(menu, L("extractHere"), action: .extractHere, tag: tag, argument: archive)
        }
        if items.count == 1, let folder = singleFolder(in: items) {
            add(menu, L("compressFolder"), action: .compress, tag: tag, argument: folder)
        } else if items.count > 1 {
            add(menu, String(format: L("compressMany"), items.count), action: .compress, tag: tag)
        }
        add(menu, L("openInPlico"), action: .openInPlico, tag: tag)
        return menu
    }

    /// 菜单标题跟系统语言走：扩展跑在沙箱里读不到主 app 的偏好文件，
    /// 而 Finder 菜单本来就该跟系统走，不跟 app 内的语言设置走。
    private func L(_ key: String) -> String {
        let zh = Locale.preferredLanguages.first?.hasPrefix("zh") ?? false
        switch (key, zh) {
        case ("badge", true): return "归档"
        case ("badge", false): return "Archive"
        case ("extractHere", true): return "用 Plico 解压到此处"
        case ("extractHere", false): return "Extract Here with Plico"
        case ("compressFolder", true): return "用 Plico 压缩此文件夹"
        case ("compressFolder", false): return "Compress This Folder with Plico"
        case ("compressMany", true): return "用 Plico 压缩为 zip（%d 项）"
        case ("compressMany", false): return "Compress %d Items to Zip with Plico"
        case ("openInPlico", true): return "在 Plico 中打开"
        case ("openInPlico", false): return "Open in Plico"
        default: return key
        }
    }

    private func add(_ menu: NSMenu, _ title: String, action: Action, tag: Int, argument: Any? = nil) {
        let item = NSMenuItem(title: title, action: #selector(handle(_:)), keyEquivalent: "")
        item.target = self
        item.tag = action.rawValue
        item.representedObject = argument
        menu.addItem(item)
    }

    // MARK: - 动作

    @objc private func handle(_ sender: NSMenuItem) {
        guard let action = Action(rawValue: sender.tag) else { return }
        let targets = FIFinderSyncController.default().selectedItemURLs() ?? []

        switch action {
        case .extractHere:
            guard let archive = singleArchive(in: targets) else { return }
            send("extract", [
                "src": archive.path,
                "dest": archive.deletingLastPathComponent().path,
            ])
        case .compress:
            guard let first = targets.first else { return }
            let base = targets.count == 1 ? first : first.deletingLastPathComponent()
            let stem: String
            if targets.count == 1 {
                stem = first.deletingPathExtension().lastPathComponent
            } else {
                stem = base.lastPathComponent
            }
            // 一组多选时打成一个包，名字取所在目录
            send("compress", [
                "src": first.path,
                "out": base.appendingPathComponent("\(stem).zip").path,
            ])
        case .openInPlico:
            guard let first = targets.first else { return }
            let app = Bundle.main.bundleURL
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .deletingLastPathComponent()
            NSWorkspace.shared.open([first], withApplicationAt: app, configuration: .init()) { _, _ in }
        }
    }

    /// 扩展在沙箱里，解压/压缩不能自己做，扔给主程序
    private func send(_ action: String, _ params: [String: String]) {
        var components = URLComponents()
        components.scheme = "plico"
        components.host = action
        components.queryItems = params.map { URLQueryItem(name: $0.key, value: $0.value) }
        guard let url = components.url else { return }
        NSLog("PlicoFinderSync: open \(url)")
        NSWorkspace.shared.open(url)
    }

    // MARK: - 选择判定

    private func singleArchive(in urls: [URL]) -> URL? {
        guard urls.count == 1 else { return nil }
        return isArchive(urls[0]) ? urls[0] : nil
    }

    private func singleFolder(in urls: [URL]) -> URL? {
        guard urls.count == 1 else { return nil }
        var isDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: urls[0].path, isDirectory: &isDir), isDir.boolValue else {
            return nil
        }
        return urls[0]
    }

    private func isArchive(_ url: URL) -> Bool {
        var ext = url.pathExtension.lowercased()
        // .tar.gz / .tar.bz2 这类只看最后一段，判断够用；.tbz2 之类已单列
        if ext.isEmpty {
            ext = url.lastPathComponent.split(separator: ".").last.map(String.init)?.lowercased() ?? ""
        }
        return Self.archiveExtensions.contains(ext)
    }

    // MARK: - 角标

    private lazy var archiveBadge: NSImage? = {
        // 用系统图标拼一个小角标，省去打包 tiff 资源
        guard let image = NSImage(systemSymbolName: "archivebox.fill", accessibilityDescription: "归档") else {
            return nil
        }
        let size = NSSize(width: 16, height: 16)
        let canvas = NSImage(size: size)
        canvas.lockFocus()
        image.draw(in: NSRect(origin: .zero, size: size))
        canvas.unlockFocus()
        return canvas
    }()

    override func requestBadgeIdentifier(for url: URL) {
        // 图像在 init 里按标识注册，这里只决定每个文件挂哪个标识
        FIFinderSyncController.default().setBadgeIdentifier(isArchive(url) ? "archive" : "", for: url)
    }
}

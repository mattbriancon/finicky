import AppKit
import Foundation
import Observation

@MainActor
@Observable
public final class MenuModel {
    public struct DisplayLine: Identifiable, Equatable, Sendable {
        public let id: Int
        public let title: String
        public let fullText: String

        public init(id: Int, title: String, fullText: String) {
            self.id = id
            self.title = title
            self.fullText = fullText
        }
    }

    public static let maxDisplayLines = 40
    public static let maxLineLength = 110
    public static let truncatedPrefixLength = 107
    public static let overflowNotice = "More details available with Copy"
    public static let starterConfig = """
        default_browser = "chrome"

        [browsers.chrome]
        app = "Google Chrome"

        """

    public private(set) var configPath: String = ""
    public private(set) var statusMessage: String = "Loading configuration…"
    public private(set) var diagnosticPath: String = ""
    public private(set) var statusFailed: Bool = false
    public private(set) var actionError: String?
    public private(set) var configuredVisible: Bool = true
    public private(set) var forcedVisible: Bool = false

    @ObservationIgnored
    private var onReload: @MainActor () -> Void

    @ObservationIgnored
    private var onMenuOpened: @MainActor () -> Void

    @ObservationIgnored
    private let openFileHandler: @MainActor (_ path: String, _ bundleID: String, _ onError: @escaping @MainActor (Error) -> Void) -> Void

    @ObservationIgnored
    private let copyToPasteboardHandler: @MainActor (_ text: String) -> Void

    @ObservationIgnored
    private let requestShowMenuHandler: @MainActor () -> Void

    public init(
        configuredVisible: Bool = true,
        onReload: @escaping @MainActor () -> Void = {},
        onMenuOpened: @escaping @MainActor () -> Void = {},
        openFileHandler: (@MainActor (_ path: String, _ bundleID: String, _ onError: @escaping @MainActor (Error) -> Void) -> Void)? = nil,
        copyToPasteboardHandler: (@MainActor (_ text: String) -> Void)? = nil,
        requestShowMenuHandler: (@MainActor () -> Void)? = nil
    ) {
        self.configuredVisible = configuredVisible
        self.onReload = onReload
        self.onMenuOpened = onMenuOpened
        self.openFileHandler = openFileHandler ?? Self.defaultOpenFile
        self.copyToPasteboardHandler = copyToPasteboardHandler ?? Self.defaultCopyToPasteboard
        self.requestShowMenuHandler = requestShowMenuHandler ?? {
            StatusBarMenuOpener.openMenuWhenAvailable()
        }
    }

    public func configure(
        configuredVisible: Bool,
        onReload: (@MainActor () -> Void)? = nil,
        onMenuOpened: (@MainActor () -> Void)? = nil
    ) {
        self.configuredVisible = configuredVisible
        if let onReload {
            self.onReload = onReload
        }
        if let onMenuOpened {
            self.onMenuOpened = onMenuOpened
        }
    }

    public var isFailed: Bool {
        statusFailed || (actionError?.isEmpty == false)
    }

    public var isStatusItemVisible: Bool {
        configuredVisible || isFailed || forcedVisible
    }

    public var canOpenConfig: Bool {
        !configPath.isEmpty
    }

    public var canReloadConfig: Bool {
        true
    }

    public var canCopyDetails: Bool {
        true
    }

    public var canViewLogs: Bool {
        !diagnosticPath.isEmpty
    }

    public var details: String {
        let message: String
        if let actionError, !actionError.isEmpty {
            message = "Finicky needs attention\n\(actionError)\n\n\(statusMessage)"
        } else {
            message = statusMessage
        }
        return "\(message)\n\nConfiguration\n\(configPath)"
    }

    public var displayLines: [DisplayLine] {
        let lines = details.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var result: [DisplayLine] = []
        var displayed = 0
        for line in lines {
            guard !line.isEmpty else { continue }
            displayed += 1
            if displayed > Self.maxDisplayLines {
                result.append(DisplayLine(id: result.count, title: Self.overflowNotice, fullText: Self.overflowNotice))
                break
            }
            let title = Self.truncateLine(line)
            result.append(DisplayLine(id: result.count, title: title, fullText: line))
        }
        return result
    }

    public var tooltip: String {
        let firstLine = details.split(separator: "\n", omittingEmptySubsequences: false).first.map(String.init) ?? ""
        return "Finicky: \(firstLine)"
    }

    public static func truncateLine(_ text: String) -> String {
        guard text.count > maxLineLength else { return text }
        return String(text.prefix(truncatedPrefixLength)) + "…"
    }

    public func setStatus(path: String, message: String, logPath: String, failed: Bool) {
        configPath = path
        statusMessage = message
        diagnosticPath = logPath
        statusFailed = failed
        actionError = nil
    }

    public func showError(_ error: Error) {
        showErrorMessage(error.localizedDescription)
    }

    public func showErrorMessage(_ message: String) {
        actionError = message
    }

    public func reload() {
        onReload()
    }

    public func notifyMenuOpened() {
        onMenuOpened()
    }

    public func requestShowMenu() {
        forcedVisible = true
        requestShowMenuHandler()
    }

    public func openConfig() {
        guard !configPath.isEmpty else { return }
        let fileManager = FileManager.default
        if !fileManager.fileExists(atPath: configPath) {
            let parent = URL(fileURLWithPath: configPath).deletingLastPathComponent()
            do {
                try fileManager.createDirectory(at: parent, withIntermediateDirectories: true)
                try Self.starterConfig.write(toFile: configPath, atomically: true, encoding: .utf8)
            } catch {
                showError(error)
                return
            }
        }
        openFileHandler(configPath, "com.apple.TextEdit") { [weak self] error in
            self?.showError(error)
        }
    }

    public func viewLogs() {
        guard !diagnosticPath.isEmpty else { return }
        openFileHandler(diagnosticPath, "com.apple.Console") { [weak self] error in
            self?.showError(error)
        }
    }

    public func copyDetails() {
        copyToPasteboardHandler(details)
    }

    private static func defaultOpenFile(
        path: String,
        bundleID: String,
        onError: @escaping @MainActor (Error) -> Void
    ) {
        let workspace = NSWorkspace.shared
        guard let appURL = workspace.urlForApplication(withBundleIdentifier: bundleID) else {
            let error = NSError(
                domain: NSCocoaErrorDomain,
                code: NSFileNoSuchFileError,
                userInfo: [NSLocalizedDescriptionKey: "Could not find \(bundleID)"]
            )
            onError(error)
            return
        }
        workspace.open(
            [URL(fileURLWithPath: path)],
            withApplicationAt: appURL,
            configuration: NSWorkspace.OpenConfiguration()
        ) { _, error in
            guard let error else { return }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    onError(error)
                }
            }
        }
    }

    private static func defaultCopyToPasteboard(text: String) {
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }
}

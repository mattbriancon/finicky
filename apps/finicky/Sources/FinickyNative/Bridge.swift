import Foundation

public struct LaunchOptions: Sendable, Equatable {
    public let openMenuOnLaunch: Bool
    public let showStatusItem: Bool
    public let keepRunning: Bool

    public init(openMenuOnLaunch: Bool, showStatusItem: Bool, keepRunning: Bool) {
        self.openMenuOnLaunch = openMenuOnLaunch
        self.showStatusItem = showStatusItem
        self.keepRunning = keepRunning
    }
}

public struct URLOpener: Sendable, Equatable {
    public let name: String?
    public let bundleID: String?
    public let path: String?

    public init(name: String? = nil, bundleID: String? = nil, path: String? = nil) {
        self.name = name
        self.bundleID = bundleID
        self.path = path
    }
}

public struct FinickyBridge: Sendable {
    public let handleURL: @Sendable (_ url: String, _ opener: URLOpener, _ openInBackground: Bool) -> Void
    public let observeForeground: @Sendable (_ bundleID: String) -> Void
    public let menuOpened: @Sendable () -> Void
    public let reloadConfig: @Sendable () -> Void

    public init(
        handleURL: @escaping @Sendable (_ url: String, _ opener: URLOpener, _ openInBackground: Bool) -> Void = { _, _, _ in },
        observeForeground: @escaping @Sendable (_ bundleID: String) -> Void = { _ in },
        menuOpened: @escaping @Sendable () -> Void = {},
        reloadConfig: @escaping @Sendable () -> Void = {}
    ) {
        self.handleURL = handleURL
        self.observeForeground = observeForeground
        self.menuOpened = menuOpened
        self.reloadConfig = reloadConfig
    }
}

@MainActor
public final class FinickyRuntime {
    public static let shared = FinickyRuntime()

    public var bridge = FinickyBridge()
    public var launchOptions = LaunchOptions(openMenuOnLaunch: false, showStatusItem: true, keepRunning: true)
    public let menuModel = MenuModel()

    private init() {}

    public func configure(bridge: FinickyBridge, launchOptions: LaunchOptions) {
        self.bridge = bridge
        self.launchOptions = launchOptions
        self.menuModel.configure(
            configuredVisible: launchOptions.showStatusItem,
            onReload: bridge.reloadConfig,
            onMenuOpened: bridge.menuOpened
        )
    }
}

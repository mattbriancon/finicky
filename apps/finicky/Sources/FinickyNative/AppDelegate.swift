import AppKit
import Foundation

@MainActor
public final class FinickyAppDelegate: NSObject, NSApplicationDelegate {
    private var receivedURL = false
    private var foregroundObserver: NSObjectProtocol?

    public override init() {
        super.init()
    }

    public func applicationWillFinishLaunching(_ notification: Notification) {
        let runtime = FinickyRuntime.shared
        let workspaceCenter = NSWorkspace.shared.notificationCenter
        foregroundObserver = workspaceCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: nil
        ) { notification in
            let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            let bundleID = app?.bundleIdentifier ?? ""
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    FinickyRuntime.shared.bridge.observeForeground(bundleID)
                }
            }
        }

        let frontBundleID = NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? ""
        runtime.bridge.observeForeground(frontBundleID)

        NotificationCenter.default.addObserver(
            self,
            selector: #selector(handleMenuBeginTracking(_:)),
            name: NSMenu.didBeginTrackingNotification,
            object: nil
        )

        NotificationCenter.default.addObserver(
            self,
            selector: #selector(handleMenuEndTracking(_:)),
            name: NSMenu.didEndTrackingNotification,
            object: nil
        )

        NSAppleEventManager.shared().setEventHandler(
            self,
            andSelector: #selector(handleGetURLEvent(_:withReplyEvent:)),
            forEventClass: AEEventClass(kInternetEventClass),
            andEventID: AEEventID(kAEGetURL)
        )
    }

    @objc
    private func handleMenuBeginTracking(_ notification: Notification) {
        let model = FinickyRuntime.shared.menuModel
        model.notifyMenuOpened()
        if let trackedMenu = notification.object as? NSMenu {
            model.applyTooltips(to: trackedMenu)
        }
    }

    @objc
    private func handleMenuEndTracking(_ notification: Notification) {
        FinickyRuntime.shared.menuModel.notifyMenuClosed()
    }

    public func applicationDidFinishLaunching(_ notification: Notification) {
        let runtime = FinickyRuntime.shared
        if !receivedURL {
            runtime.menuModel.notifyMenuOpened()
        }
        if runtime.launchOptions.openMenuOnLaunch {
            runtime.menuModel.requestShowMenu()
        }
    }

    public func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        let runtime = FinickyRuntime.shared
        runtime.menuModel.notifyMenuOpened()
        runtime.menuModel.requestShowMenu()
        return true
    }

    public func application(_ sender: NSApplication, openFile filename: String) -> Bool {
        let fileURL = URL(fileURLWithPath: filename)
        FinickyRuntime.shared.bridge.handleURL(fileURL.absoluteString, URLOpener(), false)
        return true
    }

    @objc
    public func handleGetURLEvent(
        _ event: NSAppleEventDescriptor,
        withReplyEvent replyEvent: NSAppleEventDescriptor
    ) {
        guard let urlString = event.paramDescriptor(forKeyword: AEKeyword(keyDirectObject))?.stringValue else {
            return
        }
        let pid = event.attributeDescriptor(forKeyword: AEKeyword(keySenderPIDAttr))?.int32Value ?? 0
        receivedURL = true

        let runtime = FinickyRuntime.shared
        let frontApp = NSWorkspace.shared.frontmostApplication
        // Assume Finicky is in front if we are not keeping running, since there's no good way
        // to detect if Finicky was launched in the background.
        let finickyIsInFront = !runtime.launchOptions.keepRunning || (frontApp == NSRunningApplication.current)

        let opener: URLOpener
        if let application = NSRunningApplication(processIdentifier: pid) {
            opener = URLOpener(
                name: application.localizedName,
                bundleID: application.bundleIdentifier,
                path: application.bundleURL?.path
            )
        } else {
            opener = URLOpener()
        }

        // If Finicky isn't frontmost, open the browser in the background by default.
        runtime.bridge.handleURL(urlString, opener, !finickyIsInFront)
    }

    public func application(
        _ application: NSApplication,
        willContinueUserActivityWithType userActivityType: String
    ) -> Bool {
        userActivityType == NSUserActivityTypeBrowsingWeb
    }

    public func application(
        _ application: NSApplication,
        continue userActivity: NSUserActivity,
        restorationHandler: @escaping ([any NSUserActivityRestoring]) -> Void
    ) -> Bool {
        guard userActivity.activityType == NSUserActivityTypeBrowsingWeb,
              let url = userActivity.webpageURL else {
            return false
        }
        FinickyRuntime.shared.bridge.handleURL(url.absoluteString, URLOpener(), false)
        return true
    }
}

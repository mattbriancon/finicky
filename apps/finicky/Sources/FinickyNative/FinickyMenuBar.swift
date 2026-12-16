import AppKit
import SwiftUI

public struct FinickyApp: App {
    @NSApplicationDelegateAdaptor(FinickyAppDelegate.self) private var appDelegate
    private let model = FinickyRuntime.shared.menuModel

    public init() {}

    public var body: some Scene {
        MenuBarExtra(
            isInserted: Binding(
                get: { model.isStatusItemVisible },
                set: { _ in }
            )
        ) {
            FinickyMenuContent(model: model)
        } label: {
            FinickyStatusIcon(model: model)
        }
        .menuBarExtraStyle(.menu)
    }
}

struct FinickyMenuContent: View {
    let model: MenuModel

    var body: some View {
        Menu("Config") {
            ForEach(model.displayLines) { line in
                Text(verbatim: line.title)
                    .help(line.fullText)
            }
            Divider()
            Button("Open") {
                model.openConfig()
            }
            .disabled(!model.canOpenConfig)
            Button("Reload") {
                model.reload()
            }
            .disabled(!model.canReloadConfig)
            Button("Copy") {
                model.copyDetails()
            }
            .disabled(!model.canCopyDetails)
        }
        Button("View Logs") {
            model.viewLogs()
        }
        .disabled(!model.canViewLogs)
        Button("Quit") {
            NSApp.terminate(nil)
        }
        .keyboardShortcut("q")
    }
}

struct FinickyStatusIcon: View {
    let model: MenuModel

    private static let normalIcon: NSImage? = {
        guard let iconPath = Bundle.main.path(forResource: "menu-bar", ofType: "icns"),
              let image = NSImage(contentsOfFile: iconPath) else {
            return nil
        }
        image.isTemplate = true
        image.size = NSSize(width: 18, height: 18)
        return image
    }()

    var body: some View {
        Group {
            if model.isFailed {
                Image(systemName: "exclamationmark.circle")
                    .accessibilityLabel("Finicky needs attention")
            } else if let icon = Self.normalIcon {
                Image(nsImage: icon)
                    .renderingMode(.template)
            } else {
                Image(systemName: "safari")
            }
        }
        .help(model.tooltip)
    }
}

@MainActor
enum StatusBarMenuOpener {
    static func findStatusBarButton(in windows: [NSWindow]) -> NSStatusBarButton? {
        for window in windows {
            if let button = findButton(in: window.contentView) {
                return button
            }
        }
        return nil
    }

    private static func findButton(in view: NSView?) -> NSStatusBarButton? {
        guard let view else { return nil }
        if let button = view as? NSStatusBarButton {
            return button
        }
        for subview in view.subviews {
            if let button = findButton(in: subview) {
                return button
            }
        }
        return nil
    }

    static func openMenuWhenAvailable(remainingAttempts: Int = 5) {
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if let button = findStatusBarButton(in: NSApp.windows) {
                    button.performClick(nil)
                } else if remainingAttempts > 0 {
                    DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(50)) {
                        MainActor.assumeIsolated {
                            openMenuWhenAvailable(remainingAttempts: remainingAttempts - 1)
                        }
                    }
                }
            }
        }
    }
}

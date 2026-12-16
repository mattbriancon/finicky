import AppKit
import SwiftUI

public struct FinickyApp: App {
    @NSApplicationDelegateAdaptor(FinickyAppDelegate.self) private var appDelegate
    private let model = FinickyRuntime.shared.menuModel

    public init() {}

    public var body: some Scene {
        let isInserted = model.isStatusItemVisible
        MenuBarExtra(
            isInserted: Binding(
                get: { isInserted },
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
        ForEach(Array(model.menuItems.enumerated()), id: \.offset) { _, entry in
            switch entry {
            case let .submenu(title, items):
                Menu(title) {
                    ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                        renderLeaf(item)
                    }
                }
            default:
                renderLeaf(entry)
            }
        }
    }

    @ViewBuilder
    private func renderLeaf(_ entry: MenuModel.MenuEntry) -> some View {
        switch entry {
        case let .statusLine(line):
            Text(verbatim: line.title)
                .help(line.fullText)
        case .separator:
            Divider()
        case let .action(title, action, enabled):
            if action == .quit {
                Button(title) {
                    perform(action)
                }
                .disabled(!enabled)
                .keyboardShortcut("q")
            } else {
                Button(title) {
                    perform(action)
                }
                .disabled(!enabled)
            }
        case .submenu:
            EmptyView()
        }
    }

    private func perform(_ action: MenuModel.MenuAction) {
        switch action {
        case .openConfig: model.openConfig()
        case .reloadConfig: model.reload()
        case .copyDetails: model.copyDetails()
        case .viewLogs: model.viewLogs()
        case .quit: NSApp.terminate(nil)
        }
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

    static func openMenuWhenAvailable(
        remainingAttempts: Int = 40,
        onOpened: @escaping @MainActor () -> Void = {}
    ) {
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if let button = findStatusBarButton(in: NSApp.windows) {
                    button.performClick(nil)
                    onOpened()
                } else if remainingAttempts > 0 {
                    DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(50)) {
                        MainActor.assumeIsolated {
                            openMenuWhenAvailable(
                                remainingAttempts: remainingAttempts - 1,
                                onOpened: onOpened
                            )
                        }
                    }
                }
            }
        }
    }
}

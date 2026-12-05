import AppKit
import Security

// No argument parsing, URL/file handlers, services, IPC endpoints, or launch-time
// Keychain work. This window is an isolated SYNTHETIC acceptance instrument.
@MainActor
final class AcceptanceApp: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private let store = KeyStore()
    private let worker = DispatchQueue(label: "org.otto.synthetic.acceptance.keychain")
    private var window: NSWindow!
    private var statusLabel: NSTextField!
    private var buttons: [NSButton] = []
    private var cancelButton: NSButton!
    private var machine = AcceptanceStateMachine()
    // Resource ownership mirrors running/draining/stopping, but is not a second
    // authorization decision. Invalidation NEVER releases an in-flight worker.
    private enum Resources {
        case idle
        case active(AcceptanceCheck, AcceptanceAttempt, Timer)
    }
    private var resources: Resources = .idle
    private var workspaceObservers: [NSObjectProtocol] = []
    private var distributedObservers: [NSObjectProtocol] = []

    func applicationDidFinishLaunching(_ notification: Notification) {
        buildWindow()
        observeLifecycle()
        NSApp.setActivationPolicy(.regular)
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        render()
    }

    private func buildWindow() {
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 700, height: 620),
            styleMask: [.titled, .closable, .miniaturizable],
            backing: .buffered, defer: false
        )
        window.title = "Otto — SYNTHETIC Keychain Acceptance"
        window.delegate = self
        window.isReleasedWhenClosed = false
        window.center()
        window.sharingType = .none
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 16
        stack.translatesAutoresizingMaskIntoConstraints = false
        let heading = NSTextField(labelWithString: "Synthetic test only — never real session data")
        heading.font = .boldSystemFont(ofSize: 18)
        stack.addArrangedSubview(heading)
        stack.addArrangedSubview(label(
            "This app never opens session files. All copies and upgrades with the same signed acceptance group "
                + "share one fixed synthetic entry. No key, identity, path, or raw error is displayed or logged."
        ))
        stack.addArrangedSubview(label(
            "Use Create, Open, then Probe. Repeat Probe after each Open, in another instance, after lock/unlock, "
                + "and after an upgrade. Delete affects only this shared synthetic fixture. No operation runs automatically."
        ))
        let actions: [(String, Selector)] = [
            ("Create synthetic probe", #selector(createClicked(_:))),
            ("Open interactively", #selector(openClicked(_:))),
            ("Probe noninteractively", #selector(probeClicked(_:))),
            ("Delete synthetic probe", #selector(deleteClicked(_:))),
        ]
        for offset in stride(from: 0, to: actions.count, by: 2) {
            let row = NSStackView()
            row.orientation = .horizontal
            row.spacing = 8
            for (title, selector) in actions[offset..<(offset + 2)] {
                let button = NSButton(title: title, target: self, action: selector)
                button.bezelStyle = .rounded
                row.addArrangedSubview(button)
                buttons.append(button)
            }
            stack.addArrangedSubview(row)
        }
        cancelButton = NSButton(title: "Cancel in-flight check", target: self, action: #selector(cancelClicked(_:)))
        cancelButton.bezelStyle = .rounded
        stack.addArrangedSubview(cancelButton)
        statusLabel = label("Ready. No Keychain access has occurred. Click a button in this foreground window to start.")
        statusLabel.font = .systemFont(ofSize: 14, weight: .medium)
        stack.addArrangedSubview(statusLabel)
        stack.addArrangedSubview(label(
            "Open may hand focus to the macOS authentication prompt for up to 60 seconds. Switching to an ordinary "
                + "app, hiding, locking, sleeping, or quitting cancels the check. Any result is released without showing a key."
        ))
        let content = window.contentView!
        content.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 22),
            stack.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -22),
            stack.topAnchor.constraint(equalTo: content.topAnchor, constant: 22),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: content.bottomAnchor, constant: -22),
        ])
        let menu = NSMenu()
        let appItem = NSMenuItem()
        menu.addItem(appItem)
        let appMenu = NSMenu()
        appMenu.addItem(withTitle: "Quit Synthetic Acceptance", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu
        NSApp.mainMenu = menu
    }

    private func label(_ text: String) -> NSTextField {
        let field = NSTextField(wrappingLabelWithString: text)
        field.isSelectable = false
        field.maximumNumberOfLines = 0
        field.preferredMaxLayoutWidth = 656
        field.widthAnchor.constraint(equalToConstant: 656).isActive = true
        field.setContentCompressionResistancePriority(.required, for: .vertical)
        return field
    }

    @objc private func createClicked(_ sender: NSButton) { start(.create, sender: sender) }
    @objc private func openClicked(_ sender: NSButton) { start(.open, sender: sender) }
    @objc private func probeClicked(_ sender: NSButton) { start(.probe, sender: sender) }
    @objc private func deleteClicked(_ sender: NSButton) { start(.delete, sender: sender) }

    private func start(_ requested: AcceptanceOperation, sender: NSButton) {
        // Focus/button identity only admits an explicit request. Neither it nor
        // the resulting observation grants any reusable authorization.
        let origin: AcceptanceButtonOrigin = foregroundWindow
            && buttons.contains(where: { $0 === sender }) && sender.isEnabled
            ? .foregroundButton : .unavailable
        send(.button(requested, origin))
    }

    private var foregroundWindow: Bool {
        NSApp.isActive && window.isKeyWindow && window.isVisible && !window.isMiniaturized
    }

    private var requestPhase: AcceptanceRequestPhase {
        switch resources {
        case .idle: return .finished
        case .active(_, let attempt, _): return attempt.requestPhase
        }
    }

    private func send(_ event: AcceptanceStateMachine.Event) {
        for effect in machine.transition(event) {
            switch effect {
            case .start(let check): launch(check)
            case .invalidate(let id):
                guard case .active(let check, let attempt, let timer) = resources,
                    check.id == id else { preconditionFailure("Missing active acceptance resource") }
                timer.invalidate()
                attempt.cancel()
            case .release(let id):
                guard case .active(let check, _, let timer) = resources,
                    check.id == id else { preconditionFailure("Mismatched acceptance completion") }
                timer.invalidate()
                resources = .idle
            }
        }
        render()
    }

    private func launch(_ check: AcceptanceCheck) {
        guard case .idle = resources else { preconditionFailure("Overlapping acceptance check") }
        let current = AcceptanceAttempt(operation: check.operation)
        let timer = Timer.scheduledTimer(withTimeInterval: 60, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.send(.deadline(check.id)) }
        }
        resources = .active(check, current, timer)
        let backend = store
        worker.async { [weak self] in
            let result = backend.perform(check.operation, attempt: current)
            DispatchQueue.main.async { [weak self] in
                self?.send(.completed(check.id, result, NSApp.isActive ? .foreground : .background))
            }
        }
    }

    private func render() {
        statusLabel.stringValue = machine.presentation.text
        statusLabel.textColor = machine.observation == .securityRegression ? .systemRed : .labelColor
        for button in buttons { button.isEnabled = machine.canStart && foregroundWindow }
        cancelButton.isEnabled = machine.canCancel && NSApp.isActive
    }

    @objc private func cancelClicked(_ sender: NSButton) {
        guard foregroundWindow, sender === cancelButton, sender.isEnabled else { return }
        send(.interrupt(.cancel))
    }

    private static func focus(of app: NSRunningApplication?) -> AcceptanceFocus {
        guard let app else { return .unknown }
        if app.processIdentifier == ProcessInfo.processInfo.processIdentifier { return .thisProcess }
        return isAppleAuthenticationUI(app) ? .verifiedAuthenticationUI : .otherApplication
    }

    func applicationDidBecomeActive(_ notification: Notification) { send(.activated) }

    func applicationDidResignActive(_ notification: Notification) {
        let destination = Self.focus(of: NSWorkspace.shared.frontmostApplication)
        // A resign notification may precede the workspace frontmost update.
        // Preserve the existing bounded prompt handoff, not a focus-based grant.
        let handoff: AcceptanceFocus
        if case .thisProcess = destination { handoff = .unknown } else { handoff = destination }
        if let event = machine.focusLeftEvent(handoff, request: requestPhase) { send(event) }
    }

    func applicationDidHide(_ notification: Notification) { send(.interrupt(.hidden)) }
    func windowDidBecomeKey(_ notification: Notification) { render() }
    func windowDidResignKey(_ notification: Notification) { render() }
    func windowWillMiniaturize(_ notification: Notification) { send(.interrupt(.minimized)) }
    func windowDidDeminiaturize(_ notification: Notification) { render() }

    private func observeLifecycle() {
        let workspace = NSWorkspace.shared.notificationCenter
        let interruptions: [(Notification.Name, AcceptanceInterruption)] = [
            (NSWorkspace.willSleepNotification, .sleep), (NSWorkspace.screensDidSleepNotification, .sleep),
            (NSWorkspace.sessionDidResignActiveNotification, .sessionInactive),
            (NSWorkspace.willPowerOffNotification, .powerOff),
        ]
        for (name, reason) in interruptions {
            workspaceObservers.append(workspace.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.send(.interrupt(reason)) }
            })
        }
        workspaceObservers.append(workspace.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { [weak self] notification in
            let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            MainActor.assumeIsolated {
                guard let self,
                    let event = self.machine.focusLeftEvent(Self.focus(of: app), request: self.requestPhase)
                else { return }
                self.send(event)
            }
        })
        // Distributed lock/screen-saver notifications are cancellation signals
        // only: they can never authorize access or start a new operation.
        let distributed = DistributedNotificationCenter.default()
        for name in ["com.apple.screenIsLocked", "com.apple.screensaver.didstart"] {
            distributedObservers.append(distributed.addObserver(
                forName: Notification.Name(name), object: nil, queue: .main
            ) { [weak self] _ in MainActor.assumeIsolated { self?.send(.interrupt(.locked)) } })
        }
    }

    private static func isAppleAuthenticationUI(_ app: NSRunningApplication) -> Bool {
        let identifiers = [
            "com.apple.SecurityAgent", "com.apple.CoreServicesUIAgent",
            "com.apple.LocalAuthentication.UIAgent",
        ]
        guard let identifier = app.bundleIdentifier, identifiers.contains(identifier) else { return false }
        var code: SecCode?
        let attributes = [kSecGuestAttributePid as String: NSNumber(value: app.processIdentifier)]
        guard SecCodeCopyGuestWithAttributes(nil, attributes as CFDictionary, [], &code)
            == errSecSuccess, let code else { return false }
        var requirement: SecRequirement?
        let rule = "anchor apple and identifier \"\(identifier)\""
        guard SecRequirementCreateWithString(rule as CFString, [], &requirement)
            == errSecSuccess, let requirement else { return false }
        return SecCodeCheckValidity(code, [], requirement) == errSecSuccess
    }

    func windowWillClose(_ notification: Notification) { NSApp.terminate(nil) }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        send(.terminate)
        return .terminateNow
    }

    func applicationWillTerminate(_ notification: Notification) {
        send(.terminate)
        for observer in workspaceObservers { NSWorkspace.shared.notificationCenter.removeObserver(observer) }
        for observer in distributedObservers { DistributedNotificationCenter.default().removeObserver(observer) }
    }

    // Reject OS file-open events without reading even metadata. There are no
    // URL schemes or Apple-event command handlers registered by this source.
    func application(_ application: NSApplication, open urls: [URL]) {}
    func application(_ sender: NSApplication, openFile filename: String) -> Bool { false }
    func application(_ sender: NSApplication, openFiles filenames: [String]) {
        sender.reply(toOpenOrPrint: .failure)
    }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool { false }
    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { false }
}

MainActor.assumeIsolated {
    let application = NSApplication.shared
    let delegate = AcceptanceApp()
    application.delegate = delegate
    withExtendedLifetime(delegate) { application.run() }
}

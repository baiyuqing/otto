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
    private var attempt: AcceptanceAttempt?
    private var operation: AcceptanceOperation?
    private var pending: AcceptanceStatus?
    private var timeout: Timer?
    private var stopping = false
    private var securityRegression = false
    private var workspaceObservers: [NSObjectProtocol] = []
    private var distributedObservers: [NSObjectProtocol] = []

    func applicationDidFinishLaunching(_ notification: Notification) {
        buildWindow()
        observeLifecycle()
        NSApp.setActivationPolicy(.regular)
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        updateButtons()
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
        // A launch event, URL, filename, timer, restored state, or status change
        // cannot call the backend. No UI text field accepts external input.
        guard !stopping, attempt == nil, NSApp.isActive, window.isKeyWindow,
            window.isVisible, !window.isMiniaturized,
            buttons.contains(where: { $0 === sender }), sender.isEnabled
        else { return }
        pending = nil
        let current = AcceptanceAttempt(operation: requested)
        attempt = current
        operation = requested
        show(requested.isInteractive
            ? "Interactive check in progress. Approve or cancel only the macOS prompt for this synthetic entry."
            : "Synthetic check in progress. No authentication UI is allowed for this operation.")
        updateButtons()
        timeout = Timer.scheduledTimer(withTimeInterval: 60, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.cancelOutstanding() }
        }
        let backend = store
        worker.async { [weak self] in
            let result = backend.perform(requested, attempt: current)
            DispatchQueue.main.async { [weak self] in
                self?.completed(result, attempt: current)
            }
        }
    }

    private func completed(_ result: AcceptanceStatus, attempt completed: AcceptanceAttempt) {
        guard attempt === completed else { return }
        timeout?.invalidate()
        timeout = nil
        attempt = nil
        operation = nil
        // A successful noninteractive read is always visible, even if a
        // lifecycle cancellation raced it. It cannot be overwritten by PASS.
        if case .noninteractiveRegression = result {
            securityRegression = true
            show(AcceptanceStatus.noninteractiveRegression.text)
        }
        guard !stopping else { return }
        if completed.isCancelled, !securityRegression {
            pending = .cancelled
        } else {
            pending = result
        }
        if NSApp.isActive { publishPending() }
        updateButtons()
    }

    private func publishPending() {
        if securityRegression {
            show(AcceptanceStatus.noninteractiveRegression.text)
            pending = nil
        } else if let pending {
            show(pending.text)
            self.pending = nil
        }
    }

    private func show(_ text: String) {
        statusLabel.stringValue = securityRegression ? AcceptanceStatus.noninteractiveRegression.text : text
        statusLabel.textColor = securityRegression ? .systemRed : .labelColor
    }

    private func updateButtons() {
        let available = !stopping && attempt == nil && NSApp.isActive && window.isKeyWindow
            && window.isVisible && !window.isMiniaturized
        for button in buttons { button.isEnabled = available }
        cancelButton.isEnabled = !stopping && attempt != nil && NSApp.isActive
    }

    @objc private func cancelClicked(_ sender: NSButton) {
        guard NSApp.isActive, window.isKeyWindow, sender === cancelButton else { return }
        cancelOutstanding()
    }

    private func cancelOutstanding() {
        timeout?.invalidate()
        timeout = nil
        pending = nil
        if let attempt {
            attempt.cancel()
            // Retain the cancelled attempt until its worker returns: a second
            // operation must never overlap an outstanding Security call.
            show(AcceptanceStatus.cancelled.text)
        } else {
            show("Inactive or interrupted. No key is cached by the app. Click a button again in the foreground.")
        }
        updateButtons()
    }

    func applicationDidBecomeActive(_ notification: Notification) {
        publishPending()
        updateButtons()
    }

    func applicationDidResignActive(_ notification: Notification) {
        if operation?.isInteractive == true, attempt?.isCancelled == false,
            attempt?.hasSubmittedRequest == true {
            if let frontmost = NSWorkspace.shared.frontmostApplication,
                frontmost.processIdentifier != ProcessInfo.processInfo.processIdentifier,
                !Self.isAppleAuthenticationUI(frontmost) {
                cancelOutstanding()
                return
            }
            // Authentication UI itself can deactivate the app. Do not require
            // an impossible second click while that modal system UI has focus.
            // There is no retained key or session to lock. The sole outstanding
            // context is bounded by completion, cancellation, and the timer.
            show("Focus handed off during the interactive check. No other operation is accepted; return to this window to see the fixed result.")
            updateButtons()
        } else {
            cancelOutstanding()
        }
    }

    func applicationDidHide(_ notification: Notification) { cancelOutstanding() }
    func windowDidBecomeKey(_ notification: Notification) { updateButtons() }
    func windowDidResignKey(_ notification: Notification) { updateButtons() }
    func windowWillMiniaturize(_ notification: Notification) { cancelOutstanding() }
    func windowDidDeminiaturize(_ notification: Notification) { updateButtons() }

    private func observeLifecycle() {
        let workspace = NSWorkspace.shared.notificationCenter
        for name in [
            NSWorkspace.willSleepNotification, NSWorkspace.screensDidSleepNotification,
            NSWorkspace.sessionDidResignActiveNotification, NSWorkspace.willPowerOffNotification,
        ] {
            workspaceObservers.append(workspace.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.cancelOutstanding() }
            })
        }
        workspaceObservers.append(workspace.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { [weak self] notification in
            let pid = (notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication)?.processIdentifier
            MainActor.assumeIsolated {
                guard let self, self.attempt != nil, let pid,
                    pid != ProcessInfo.processInfo.processIdentifier,
                    let app = NSRunningApplication(processIdentifier: pid)
                else { return }
                if self.operation?.isInteractive == true, Self.isAppleAuthenticationUI(app) { return }
                self.cancelOutstanding()
            }
        })
        // Distributed lock/screen-saver notifications are cancellation signals
        // only: they can never authorize access or start a new operation.
        let distributed = DistributedNotificationCenter.default()
        for name in ["com.apple.screenIsLocked", "com.apple.screensaver.didstart"] {
            distributedObservers.append(distributed.addObserver(
                forName: Notification.Name(name), object: nil, queue: .main
            ) { [weak self] _ in MainActor.assumeIsolated { self?.cancelOutstanding() } })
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
        stopping = true
        cancelOutstanding()
        return .terminateNow
    }

    func applicationWillTerminate(_ notification: Notification) {
        stopping = true
        cancelOutstanding()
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

let application = NSApplication.shared
let delegate = AcceptanceApp()
application.delegate = delegate
application.run()

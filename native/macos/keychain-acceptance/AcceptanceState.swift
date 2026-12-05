// Pure transition logic. No AppKit, Keychain, credentials, timers, or OS calls.
// A foreground button admits a REQUEST, never authorization. Even `opened` is
// only an observation of this synthetic check: there is no authorized state,
// reusable context, cached key, or effect that grants access to another check.
enum AcceptanceOperation: Sendable, Equatable {
    case create, open, probe, delete
    var isInteractive: Bool { self == .open }
}

enum AcceptanceStatus: Sendable, Equatable {
    case created, alreadyExists, opened, noninteractiveDenied, noninteractiveRegression
    case deleted, missing, identityRejected, cancelled, unavailable, failed

    var text: String {
        switch self {
        case .created:
            return "Synthetic probe created. No existing entry was replaced. Creation is not an isolation test."
        case .alreadyExists:
            return "The synthetic probe already exists; it was not changed. Open it, then run the noninteractive probe."
        case .opened:
            return "The 32-byte synthetic key was read and immediately released. No key is displayed or retained. Run the noninteractive probe next."
        case .noninteractiveDenied:
            return "PASS for this probe only: the new noninteractive context returned interactionNotAllowed. Repeat after interactive open and in another app instance."
        case .noninteractiveRegression:
            return "SECURITY REGRESSION: a new noninteractive context read the synthetic entry. This is NOT acceptable. Stop acceptance; do not use this design for real sessions."
        case .deleted:
            return "Only the fixed synthetic probe entry was deleted. No session or production entry was queried."
        case .missing:
            return "The synthetic probe is absent. No isolation conclusion is possible. Create it explicitly first."
        case .identityRejected:
            return "Signed identity or acceptance entitlement rejected. No Keychain operation was attempted. This is NOT proof of noninteractive isolation."
        case .cancelled:
            return "Check cancelled; no result is accepted. A create or delete already submitted may have completed. Nothing is retried automatically."
        case .unavailable:
            return "This check is unavailable. No isolation conclusion is possible; check signing and local authentication setup."
        case .failed:
            return "Check failed or returned an unexpected result. No isolation conclusion is possible. Nothing is retried automatically."
        }
    }

    func observed(for operation: AcceptanceOperation) -> Self {
        switch self {
        case .created, .alreadyExists: return operation == .create ? self : .failed
        case .opened: return operation == .open ? self : .failed
        case .noninteractiveDenied: return operation == .probe ? self : .failed
        case .deleted: return operation == .delete ? self : .failed
        case .noninteractiveRegression, .missing, .identityRejected, .cancelled, .unavailable, .failed: return self
        }
    }
}

struct AcceptanceID: Hashable, Sendable { let sequence: UInt64 }
struct AcceptanceCheck: Equatable, Sendable {
    let id: AcceptanceID
    let operation: AcceptanceOperation
}

// The serial worker's actual request gate, protected by AcceptanceAttempt's
// lock. Exactly one submit is possible. Cancel-before-submit forbids the call;
// cancel-after-submit invalidates the context but cannot undo Security's work.
// Finish is terminal; the UI's draining state, not this gate, rejects late data.
enum AcceptanceRequestPhase: Sendable, Equatable {
    case prepared, submitted, cancelledBeforeSubmission, cancelledAfterSubmission, finished
}
enum AcceptanceSubmission: Equatable { case submit, reject }
struct AcceptanceRequestLifecycle {
    private(set) var phase: AcceptanceRequestPhase = .prepared

    mutating func submit() -> AcceptanceSubmission {
        guard case .prepared = phase else { return .reject }
        phase = .submitted
        return .submit
    }

    mutating func cancel() {
        switch phase {
        case .prepared: phase = .cancelledBeforeSubmission
        case .submitted: phase = .cancelledAfterSubmission
        case .cancelledBeforeSubmission, .cancelledAfterSubmission, .finished: break
        }
    }

    mutating func finish() { phase = .finished }
}

enum AcceptanceInterruption: CaseIterable, Equatable {
    case cancel, timeout, focusLost, hidden, minimized, locked, sleep, sessionInactive, powerOff

    var clearsResult: Bool { self == .locked || self == .sleep || self == .sessionInactive }
}
enum AcceptanceFocus { case thisProcess, verifiedAuthenticationUI, unknown, otherApplication }
enum AcceptanceButtonOrigin { case foregroundButton, unavailable }
enum AcceptanceVisibility { case foreground, background }
enum AcceptanceObservation: Equatable {
    case unobserved
    case reported(AcceptanceStatus)
    case securityRegression
}
enum AcceptancePresentation: Equatable {
    case ready, checking(AcceptanceOperation), authenticationHandoff, interrupted, inactive, stopped
    case result(AcceptanceStatus)

    var text: String {
        switch self {
        case .ready:
            return "Ready. No Keychain access has occurred. Click a button in this foreground window to start."
        case .checking(let operation):
            return operation.isInteractive
                ? "Interactive check in progress. Approve or cancel only the macOS prompt for this synthetic entry."
                : "Synthetic check in progress. No authentication UI is allowed for this operation."
        case .authenticationHandoff:
            return "Focus handed off during the interactive check. No other operation is accepted; return to this window to see the fixed result."
        case .interrupted:
            return AcceptanceStatus.cancelled.text
                + " Waiting for the in-flight system request to return; no new check can start."
        case .inactive:
            return "Inactive or interrupted. No key is cached by the app. Click a button again in the foreground."
        case .stopped: return "Acceptance app is stopping. No new check is accepted."
        case .result(let status): return status.text
        }
    }
}

struct AcceptanceStateMachine {
    enum Phase: Equatable {
        case ready
        case running(AcceptanceCheck)
        case draining(AcceptanceCheck, AcceptanceInterruption)
        case awaitingForeground(AcceptanceStatus)
        case stopping(AcceptanceCheck)
        case stopped
    }
    enum Event {
        case button(AcceptanceOperation, AcceptanceButtonOrigin)
        case completed(AcceptanceID, AcceptanceStatus, AcceptanceVisibility)
        case deadline(AcceptanceID)
        case interrupt(AcceptanceInterruption)
        case focusLeft(AcceptanceFocus, AcceptanceRequestPhase)
        case activated
        case terminate
    }
    enum Effect: Equatable {
        case start(AcceptanceCheck)
        case invalidate(AcceptanceID)
        case release(AcceptanceID)
    }

    private(set) var phase: Phase = .ready
    private(set) var observation: AcceptanceObservation = .unobserved
    private var message: AcceptancePresentation = .ready
    private var sequence: UInt64 = 0

    var presentation: AcceptancePresentation {
        observation == .securityRegression ? .result(.noninteractiveRegression) : message
    }

    var activeCheck: AcceptanceCheck? {
        switch phase {
        case .running(let check), .draining(let check, _), .stopping(let check): return check
        case .ready, .awaitingForeground, .stopped: return nil
        }
    }

    // AppKit/workspace notifications can arrive after a check has completed.
    // Only a running request is eligible for a focus-loss transition.
    func focusLeftEvent(_ destination: AcceptanceFocus, request: AcceptanceRequestPhase) -> Event? {
        guard case .running = phase else { return nil }
        return .focusLeft(destination, request)
    }

    var canStart: Bool {
        switch phase {
        case .ready, .awaitingForeground: return true
        case .running, .draining, .stopping, .stopped: return false
        }
    }

    var canCancel: Bool {
        if case .running = phase { return true }
        return false
    }

    // Closed transition table (all unlisted state/event pairs are no-ops):
    // ready/awaiting + foreground button -> running(new monotonically unique ID)
    // running + cancel/deadline/lock/sleep/hide/ordinary focus loss -> draining
    // idle ordinary loss preserves result; lock/sleep/session inactivity clear it
    // running + submitted interactive authentication focus -> SAME running check
    // running/draining + matching completion -> ready/awaitingForeground; release
    // draining NEVER starts a check, even after focus returns or a deadline fires
    // awaitingForeground + activation -> ready (publish observation, not access)
    // running/draining + terminate -> stopping; ready/awaiting -> stopped
    // stopping + matching completion -> stopped; no state restarts from stopped
    // Stale deadlines/completions cannot finish/cancel a different active ID.
    // EXCEPTION: any reported noninteractive success latches a visible regression,
    // even stale, cancelled, backgrounded or stopping. It never becomes PASS.
    mutating func transition(_ event: Event) -> [Effect] {
        switch event {
        case .button(let operation, let origin):
            guard case .foregroundButton = origin, canStart else { return [] }
            let (next, overflow) = sequence.addingReportingOverflow(1)
            guard !overflow else { phase = .stopped; message = .stopped; return [] }
            sequence = next
            let check = AcceptanceCheck(id: AcceptanceID(sequence: next), operation: operation)
            phase = .running(check)
            message = .checking(operation)
            return [.start(check)]
        case .completed(let id, let status, let visibility):
            if status == .noninteractiveRegression { observation = .securityRegression }
            switch phase {
            case .running(let check) where check.id == id:
                settle(status.observed(for: check.operation), visibility: visibility)
            case .draining(let check, _) where check.id == id:
                settle(.cancelled, visibility: visibility)
            case .stopping(let check) where check.id == id:
                phase = .stopped
                message = .stopped
            default: return []
            }
            return [.release(id)]
        case .deadline(let id):
            guard case .running(let check) = phase, check.id == id else { return [] }
            return interrupt(.timeout)
        case .interrupt(let reason): return interrupt(reason)
        case .focusLeft(let destination, let request):
            if case .thisProcess = destination { return [] }
            if case .running(let check) = phase, check.operation == .open,
                case .submitted = request {
                switch destination {
                case .verifiedAuthenticationUI, .unknown:
                    // This is only a bounded focus exception, NOT authentication.
                    // Keep the same ID and original timer; never extend or retry.
                    message = .authenticationHandoff
                    return []
                case .thisProcess, .otherApplication: break
                }
            }
            return interrupt(.focusLost)
        case .activated:
            if case .awaitingForeground(let status) = phase {
                phase = .ready
                message = .result(status)
            }
            return []
        case .terminate:
            switch phase {
            case .running(let check), .draining(let check, _):
                phase = .stopping(check)
                message = .stopped
                return [.invalidate(check.id)]
            case .ready, .awaitingForeground:
                phase = .stopped
                message = .stopped
            case .stopping, .stopped: break
            }
            return []
        }
    }

    private mutating func interrupt(_ reason: AcceptanceInterruption) -> [Effect] {
        switch phase {
        case .running(let check):
            clearOrdinaryObservation(if: reason)
            phase = .draining(check, reason)
            message = .interrupted
            return [.invalidate(check.id)]
        case .ready, .awaitingForeground:
            guard reason.clearsResult else { return [] }
            clearOrdinaryObservation(if: reason)
            phase = .ready
            message = .inactive
        case .draining:
            clearOrdinaryObservation(if: reason)
        case .stopping, .stopped: break
        }
        return []
    }

    private mutating func clearOrdinaryObservation(if reason: AcceptanceInterruption) {
        if reason.clearsResult && observation != .securityRegression { observation = .unobserved }
    }

    private mutating func settle(_ status: AcceptanceStatus, visibility: AcceptanceVisibility) {
        if observation != .securityRegression { observation = .reported(status) }
        switch visibility {
        case .foreground:
            phase = .ready
            message = .result(status)
        case .background: phase = .awaitingForeground(status)
        }
    }
}

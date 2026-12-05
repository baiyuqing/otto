// Compile with AcceptanceState.swift ONLY. This runner never links AppKit,
// Security or LocalAuthentication and never instantiates AcceptanceAttempt.
// Assertions exercise the exact transition and request-gate code used by the app.
import Foundation

@main
struct StateTests {
    static var assertions = 0

    static func expect(_ condition: @autoclosure () -> Bool, _ message: String,
                       line: UInt = #line) {
        assertions += 1
        if !condition() {
            fputs("FAIL StateTests.swift:\(line): \(message)\n", stderr)
            exit(1)
        }
    }

    static func start(_ machine: inout AcceptanceStateMachine,
                      _ operation: AcceptanceOperation = .open) -> AcceptanceCheck {
        let effects = machine.transition(.button(operation, .foregroundButton))
        guard effects.count == 1, case .start(let check) = effects[0] else {
            fatalError("Expected exactly one request start")
        }
        expect(machine.phase == .running(check), "start records active ID and operation")
        expect(!machine.canStart && machine.canCancel, "running owns its slot")
        return check
    }

    static func requestGate() {
        var before = AcceptanceRequestLifecycle()
        expect(before.phase == .prepared, "new gate is prepared")
        before.cancel()
        expect(before.phase == .cancelledBeforeSubmission, "cancel before submit is explicit")
        expect(before.submit() == .reject, "cancel before submit forbids Security call")
        before.cancel()
        expect(before.phase == .cancelledBeforeSubmission, "duplicate cancel preserves non-submission")
        before.finish()
        expect(before.phase == .finished && before.submit() == .reject, "finish cannot resubmit")
        before.cancel()
        expect(before.phase == .finished, "cancel cannot revive finished request")

        var after = AcceptanceRequestLifecycle()
        expect(after.submit() == .submit && after.phase == .submitted, "first submit admitted")
        expect(after.submit() == .reject, "duplicate submit forbidden")
        after.cancel()
        expect(after.phase == .cancelledAfterSubmission, "submitted mutation may already have happened")
        after.cancel()
        expect(after.phase == .cancelledAfterSubmission, "duplicate cancel preserves possible mutation")
        expect(after.submit() == .reject, "cancel after submit never retries")
        after.finish()
        expect(after.phase == .finished && after.submit() == .reject, "finished after cancel is terminal")

        var finished = AcceptanceRequestLifecycle()
        finished.finish()
        finished.cancel()
        expect(finished.phase == .finished && finished.submit() == .reject, "finish before submit is terminal")
    }

    static func explicitRequestOnly() {
        var machine = AcceptanceStateMachine()
        expect(machine.phase == .ready && machine.observation == .unobserved, "launch is inert")
        expect(machine.presentation == .ready, "launch says no Keychain access")
        let events: [AcceptanceStateMachine.Event] = [
            .activated, .focusLeft(.verifiedAuthenticationUI, .submitted),
            .focusLeft(.thisProcess, .submitted), .deadline(AcceptanceID(sequence: 100)),
            .completed(AcceptanceID(sequence: 100), .opened, .foreground),
            .button(.open, .unavailable), .button(.probe, .unavailable),
        ]
        for event in events {
            expect(machine.transition(event).isEmpty, "lifecycle/focus/stale completion cannot start work")
            expect(machine.activeCheck == nil, "no focus or observation grants active request")
            expect(machine.observation == .unobserved, "stale success is not an accepted verdict")
        }
        for operation in [AcceptanceOperation.create, .open, .probe, .delete] {
            let check = start(&machine, operation)
            let status: AcceptanceStatus
            switch operation {
            case .create: status = .created
            case .open: status = .opened
            case .probe: status = .noninteractiveDenied
            case .delete: status = .deleted
            }
            expect(machine.transition(.completed(check.id, status, .foreground)) == [.release(check.id)],
                   "matching completion releases one request")
            expect(machine.observation == .reported(status), "result is observational only")
            expect(machine.phase == .ready && machine.activeCheck == nil, "opened does not retain access")
            expect(machine.presentation == .result(status), "normal fixed status preserved")
        }
    }

    static func interruptionsDrain() {
        for operation in [AcceptanceOperation.create, .open, .probe, .delete] {
            for reason in AcceptanceInterruption.allCases {
                var machine = AcceptanceStateMachine()
                let first = start(&machine, operation)
                let interrupt: AcceptanceStateMachine.Event = reason == .timeout
                    ? .deadline(first.id) : .interrupt(reason)
                expect(machine.transition(interrupt) == [.invalidate(first.id)], "interrupt only invalidates context")
                expect(machine.phase == .draining(first, reason), "cancelled worker keeps its ID until return")
                expect(!machine.canStart && !machine.canCancel, "draining cannot overlap/re-cancel")
                expect(machine.observation == .unobserved, "cancel is not a backend verdict")
                // A stuck Security call cannot be dislodged by a timer, focus,
                // repeated button press or a mismatched completion.
                let ignored: [AcceptanceStateMachine.Event] = [
                    .button(.open, .foregroundButton), .button(.probe, .foregroundButton),
                    .activated, .deadline(first.id), .interrupt(reason),
                    .focusLeft(.verifiedAuthenticationUI, .submitted),
                    .completed(AcceptanceID(sequence: first.id.sequence + 100), .opened, .foreground),
                ]
                for event in ignored {
                    expect(machine.transition(event).isEmpty, "stuck draining request never starts or releases")
                    expect(machine.phase == .draining(first, reason), "draining ID is stable")
                }
                expect(machine.transition(.completed(first.id, .opened, .foreground)) == [.release(first.id)],
                       "only cancelled request's own completion releases slot")
                expect(machine.observation == .reported(.cancelled), "late result after interrupt is discarded")
                expect(machine.presentation == .result(.cancelled), "late open never reports authorization")
                let second = start(&machine, .probe)
                expect(second.id.sequence > first.id.sequence, "fresh attempt IDs never reused")
                expect(machine.transition(.deadline(first.id)).isEmpty, "stale timer cannot cancel new attempt")
                expect(machine.transition(.completed(first.id, .opened, .foreground)).isEmpty,
                       "duplicate old completion cannot finish new attempt")
                expect(machine.activeCheck == second && machine.phase == .running(second), "new ID stays active")
            }
        }
    }

    static func focusHandoffIsNotAuthorization() {
        let requestPhases: [AcceptanceRequestPhase] = [
            .prepared, .submitted, .cancelledBeforeSubmission, .cancelledAfterSubmission, .finished,
        ]
        let destinations: [AcceptanceFocus] = [.thisProcess, .verifiedAuthenticationUI, .unknown, .otherApplication]
        for operation in [AcceptanceOperation.create, .open, .probe, .delete] {
            for request in requestPhases {
                for destination in destinations {
                    var machine = AcceptanceStateMachine()
                    let check = start(&machine, operation)
                    let effects = machine.transition(.focusLeft(destination, request))
                    let unchanged: Bool
                    switch destination {
                    case .thisProcess: unchanged = true
                    case .verifiedAuthenticationUI, .unknown: unchanged = operation == .open && request == .submitted
                    case .otherApplication: unchanged = false
                    }
                    if unchanged {
                        expect(effects.isEmpty && machine.phase == .running(check), "focus exception keeps SAME check")
                    } else {
                        expect(effects == [.invalidate(check.id)], "ordinary focus/unsubmitted handoff cancels")
                        expect(machine.phase == .draining(check, .focusLost), "focus loss drains worker")
                    }
                    expect(machine.observation == .unobserved, "focus never counts as authentication")
                    expect(machine.transition(.activated).isEmpty, "activation never emits work")
                    expect(machine.activeCheck == check && !machine.canStart, "focus return cannot admit second check")
                }
            }
        }
        var machine = AcceptanceStateMachine()
        let check = start(&machine)
        _ = machine.transition(.focusLeft(.verifiedAuthenticationUI, .submitted))
        expect(machine.presentation == .authenticationHandoff, "native prompt handoff remains supported")
        expect(machine.transition(.deadline(check.id)) == [.invalidate(check.id)], "prompt handoff does not remove original timeout")
    }

    static func ordinaryFocusAndPrivacyLifecycle() {
        // The fresh-process walkthrough switches to Finder after a completed
        // check. Neither that round trip nor hiding/minimizing is a lock event.
        let ordinary: [AcceptanceStateMachine.Event] = [
            .focusLeft(.otherApplication, .finished), // Finder
            .focusLeft(.unknown, .finished),
            .interrupt(.hidden), .interrupt(.minimized), .interrupt(.powerOff),
        ]
        for status in [AcceptanceStatus.opened, .noninteractiveDenied, .failed, .cancelled] {
            var machine = AcceptanceStateMachine()
            let operation: AcceptanceOperation = status == .noninteractiveDenied ? .probe : .open
            let check = start(&machine, operation)
            _ = machine.transition(.completed(check.id, status, .foreground))
            expect(machine.focusLeftEvent(.otherApplication, request: .finished) == nil,
                   "adapter ignores Finder activation when no check is running")
            for event in ordinary {
                expect(machine.transition(event).isEmpty, "finished check cannot be invalidated by ordinary focus")
                expect(machine.phase == .ready && machine.presentation == .result(status),
                       "Finder/hide/minimize keep the finished result")
                expect(machine.observation == .reported(status), "ordinary loss keeps the observation")
            }
            expect(machine.transition(.activated).isEmpty, "Finder return does not start a check")
            expect(machine.presentation == .result(status) && machine.canStart, "return displays finished result")
        }

        var pending = AcceptanceStateMachine()
        let pendingCheck = start(&pending)
        _ = pending.transition(.completed(pendingCheck.id, .opened, .background))
        expect(pending.focusLeftEvent(.otherApplication, request: .finished) == nil,
               "adapter does not send focus loss while awaiting foreground")
        for event in ordinary {
            expect(pending.transition(event).isEmpty, "ordinary loss cannot discard pending result")
            expect(pending.phase == .awaitingForeground(.opened), "pending observation survives Finder/hide")
            expect(pending.observation == .reported(.opened), "pending result stays recorded")
        }
        expect(pending.transition(.activated).isEmpty, "Finder return publishes without starting work")
        expect(pending.presentation == .result(.opened), "pending result is shown on return")

        var regression = AcceptanceStateMachine()
        let regressionCheck = start(&regression, .probe)
        _ = regression.transition(.completed(regressionCheck.id, .noninteractiveRegression, .foreground))
        for event in ordinary + [.interrupt(.locked), .interrupt(.sleep), .interrupt(.sessionInactive)] {
            expect(regression.transition(event).isEmpty, "no idle event may release a regression")
            expect(regression.observation == .securityRegression
                   && regression.presentation == .result(.noninteractiveRegression),
                   "security regression remains visible across Finder and privacy transitions")
        }

        for privacy in [AcceptanceInterruption.locked, .sleep, .sessionInactive] {
            for background in [false, true] {
                var machine = AcceptanceStateMachine()
                let check = start(&machine, .probe)
                _ = machine.transition(.completed(check.id, .noninteractiveDenied,
                                                  background ? .background : .foreground))
                expect(machine.transition(.interrupt(privacy)).isEmpty, "privacy event has no worker to cancel")
                expect(machine.phase == .ready && machine.presentation == .inactive,
                       "privacy event clears finished and pending displays")
                expect(machine.observation == .unobserved, "privacy event clears ordinary observation")
                expect(machine.transition(.activated).isEmpty, "unlock is not a new request")
                expect(machine.presentation == .inactive, "stale pending verdict cannot reappear after unlock")
                expect(machine.transition(.completed(check.id, .noninteractiveDenied, .foreground)).isEmpty,
                       "stale completion cannot restore a cleared result")
            }
            var running = AcceptanceStateMachine()
            let active = start(&running)
            guard let focus = running.focusLeftEvent(.otherApplication, request: .submitted) else {
                fatalError("Running adapter must send focus loss")
            }
            expect(running.transition(focus) == [.invalidate(active.id)], "Finder invalidates active check")
            expect(running.phase == .draining(active, .focusLost), "ordinary focus still drains worker")
            expect(running.focusLeftEvent(.otherApplication, request: .submitted) == nil,
                   "adapter ignores duplicate focus loss while draining")
            expect(running.transition(.interrupt(privacy)).isEmpty, "privacy event does not release draining worker")
            expect(running.phase == .draining(active, .focusLost), "privacy event retains in-flight ID")
            expect(running.transition(.completed(active.id, .opened, .foreground)) == [.release(active.id)],
                   "cancelled check releases only on its own callback")
            expect(running.presentation == .result(.cancelled), "late success is rejected")

            var privacyFirst = AcceptanceStateMachine()
            let check = start(&privacyFirst)
            expect(privacyFirst.transition(.interrupt(privacy)) == [.invalidate(check.id)],
                   "privacy event still invalidates in-flight work")
            expect(privacyFirst.phase == .draining(check, privacy), "privacy cancellation retains active ID")
        }
    }

    static func backgroundAndVerdicts() {
        var machine = AcceptanceStateMachine()
        let check = start(&machine)
        expect(machine.transition(.completed(check.id, .opened, .background)) == [.release(check.id)],
               "background completion releases finished worker")
        expect(machine.phase == .awaitingForeground(.opened), "background display deferred explicitly")
        expect(machine.observation == .reported(.opened), "observation still is not access")
        expect(machine.transition(.activated).isEmpty, "foreground publication emits no request")
        expect(machine.phase == .ready && machine.presentation == .result(.opened), "foreground displays fixed observation")
        expect(machine.transition(.activated).isEmpty, "repeated activation inert")
        let probe = start(&machine, .probe)
        _ = machine.transition(.completed(probe.id, .opened, .foreground))
        expect(machine.observation == .reported(.failed), "wrong-operation result cannot imply success")

        let next = start(&machine)
        _ = machine.transition(.completed(next.id, .opened, .background))
        _ = machine.transition(.interrupt(.locked))
        _ = machine.transition(.activated)
        expect(machine.presentation == .inactive, "lock clears deferred normal result")

        for result in [AcceptanceStatus.missing, .identityRejected, .unavailable, .failed, .cancelled] {
            let probe = start(&machine, .probe)
            _ = machine.transition(.completed(probe.id, result, .foreground))
            expect(machine.observation == .reported(result), "inconclusive result never becomes isolation PASS")
            expect(machine.presentation != .result(.noninteractiveDenied), "only denied is probe PASS")
        }
    }

    static func regressionAlwaysVisible() {
        // Every phase, including stale callbacks after shutdown, latches this
        // observational security verdict independently of request authorization.
        for scenario in 0..<7 {
            var machine = AcceptanceStateMachine()
            let check = start(&machine, .probe)
            let reportedID: AcceptanceID
            switch scenario {
            case 0: reportedID = check.id // running
            case 1:
                _ = machine.transition(.interrupt(.cancel))
                reportedID = check.id
            case 2:
                _ = machine.transition(.completed(check.id, .noninteractiveDenied, .foreground))
                reportedID = check.id // stale in ready
            case 3:
                _ = machine.transition(.completed(check.id, .noninteractiveDenied, .background))
                reportedID = check.id // stale while awaiting foreground
            case 4:
                _ = machine.transition(.terminate)
                reportedID = check.id // stopping
            case 5:
                _ = machine.transition(.terminate)
                _ = machine.transition(.completed(check.id, .cancelled, .background))
                reportedID = check.id // stopped
            default: reportedID = AcceptanceID(sequence: 100) // wrong ID while running
            }
            let phaseBefore = machine.phase
            let effects = machine.transition(.completed(reportedID, .noninteractiveRegression, .background))
            expect(machine.observation == .securityRegression, "regression latches in every phase")
            expect(machine.presentation == .result(.noninteractiveRegression), "regression is visible even background/stopping")
            if reportedID != check.id {
                expect(effects.isEmpty && machine.phase == phaseBefore, "stale regression cannot release active worker")
            }
            for event: AcceptanceStateMachine.Event in [
                .activated, .interrupt(.locked), .interrupt(.sleep), .deadline(check.id),
                .completed(check.id, .noninteractiveDenied, .foreground),
            ] {
                _ = machine.transition(event)
                expect(machine.presentation == .result(.noninteractiveRegression), "regression cannot be overwritten by PASS/cancel/focus")
            }
            if machine.canStart {
                let next = start(&machine, .probe)
                _ = machine.transition(.completed(next.id, .noninteractiveDenied, .foreground))
                expect(machine.presentation == .result(.noninteractiveRegression), "later independent PASS never hides regression")
            }
        }
    }

    static func terminationIsClosed() {
        for cancelled in [false, true] {
            var machine = AcceptanceStateMachine()
            let check = start(&machine, .create)
            if cancelled { _ = machine.transition(.interrupt(.sleep)) }
            expect(machine.transition(.terminate) == [.invalidate(check.id)], "termination invalidates outstanding context")
            expect(machine.phase == .stopping(check), "termination retains outstanding ID")
            for event: AcceptanceStateMachine.Event in [
                .terminate, .activated, .button(.open, .foregroundButton), .deadline(check.id),
                .completed(AcceptanceID(sequence: 100), .created, .foreground),
            ] {
                expect(machine.transition(event).isEmpty, "stopping cannot start/release wrong ID")
                expect(machine.phase == .stopping(check), "stopping retains slot")
            }
            expect(machine.transition(.completed(check.id, .created, .foreground)) == [.release(check.id)],
                   "matching stopping completion releases once")
            expect(machine.phase == .stopped && machine.presentation == .stopped, "late mutation does not restart or publish success")
            expect(machine.transition(.completed(check.id, .created, .foreground)).isEmpty, "duplicate completion ignored")
            expect(machine.transition(.button(.open, .foregroundButton)).isEmpty, "stopped never reopens")
        }
        var idle = AcceptanceStateMachine()
        expect(idle.transition(.terminate).isEmpty && idle.phase == .stopped, "idle termination is closed")
    }

    static func main() {
        requestGate()
        explicitRequestOnly()
        interruptionsDrain()
        focusHandoffIsNotAuthorization()
        ordinaryFocusAndPrivacyLifecycle()
        backgroundAndVerdicts()
        regressionAlwaysVisible()
        terminationIsClosed()
        print("PASS: actual acceptance state/request logic, \(assertions) deterministic assertions; no OS credentials or UI")
    }
}

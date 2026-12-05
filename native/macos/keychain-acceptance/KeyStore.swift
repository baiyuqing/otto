import Darwin
import Foundation
import LocalAuthentication
import Security

// This is a SYNTHETIC acceptance fixture, never a production session key store.
// The fixed UUID deliberately lets separately launched copies and upgrades test
// the same entry. No caller can supply a service, account, group, or key bytes.
enum AcceptanceOperation: Sendable {
    case create
    case open
    case probe
    case delete

    var isInteractive: Bool { self == .open }
}

enum AcceptanceStatus: Sendable {
    case created
    case alreadyExists
    case opened
    case noninteractiveDenied
    case noninteractiveRegression
    case deleted
    case missing
    case identityRejected
    case cancelled
    case unavailable
    case failed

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
}

// Shared only between the UI and its one serial worker. LAContext.invalidate()
// is the cancellation mechanism; there is never an authenticated context cache.
final class AcceptanceAttempt: @unchecked Sendable {
    let context: LAContext
    private let lock = NSLock()
    private var stopped = false
    private var submitted = false

    init(operation: AcceptanceOperation) {
        context = LAContext()
        context.touchIDAuthenticationAllowableReuseDuration = 0
        context.interactionNotAllowed = !operation.isInteractive
        context.localizedReason = NSLocalizedString(
            "Open only the synthetic Otto acceptance probe for this foreground check.",
            comment: "System authentication reason; never contains session or user data"
        )
    }

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return stopped
    }

    var hasSubmittedRequest: Bool {
        lock.lock()
        defer { lock.unlock() }
        return submitted
    }

    func beginRequest() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard !stopped else { return false }
        submitted = true
        return true
    }

    func cancel() {
        lock.lock()
        stopped = true
        lock.unlock()
        context.invalidate()
    }

    func finish() {
        context.invalidate()
    }
}

final class KeyStore: @unchecked Sendable {
    private static let service = "org.otto.synthetic.otto-session-acceptance.v1"
    private static let account = "9f6c4081-fbc8-47c9-8b8b-03c59a312e70"
    private static let groupSuffix = ".otto-session-acceptance"
    private static let keyLength = 32

    // Constructing KeyStore does nothing. Even signature checks run only after
    // the UI has admitted an explicit foreground button action.
    func perform(_ operation: AcceptanceOperation, attempt: AcceptanceAttempt) -> AcceptanceStatus {
        defer { attempt.finish() }
        guard !attempt.isCancelled else { return .cancelled }
        guard let group = Self.signedAcceptanceGroup() else { return .identityRejected }
        guard !attempt.isCancelled else { return .cancelled }
        return autoreleasepool {
            var query: [String: Any] = [
                kSecClass as String: kSecClassGenericPassword,
                kSecAttrService as String: Self.service,
                kSecAttrAccount as String: Self.account,
                kSecAttrAccessGroup as String: group,
                kSecAttrSynchronizable as String: false,
                kSecUseDataProtectionKeychain as String: true,
                kSecUseAuthenticationContext as String: attempt.context,
            ]
            switch operation {
            case .create:
                return create(query: &query, attempt: attempt)
            case .open, .probe:
                return read(query: &query, operation: operation, attempt: attempt)
            case .delete:
                guard attempt.beginRequest() else { return .cancelled }
                let status = SecItemDelete(query as CFDictionary)
                if attempt.isCancelled { return .cancelled }
                if status == errSecSuccess { return .deleted }
                return Self.failure(status)
            }
        }
    }

    private func create(query: inout [String: Any], attempt: AcceptanceAttempt) -> AcceptanceStatus {
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(
            kCFAllocatorDefault,
            kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
            .userPresence,
            &error
        ) else {
            _ = error?.takeRetainedValue()
            return .unavailable
        }
        // No Swift Data conversion, extra key copy, or persistent application
        // buffer. Security may make internal copies beyond our control.
        let bytes = UnsafeMutableRawPointer.allocate(byteCount: Self.keyLength, alignment: 16)
        defer {
            _ = memset_s(bytes, Self.keyLength, 0, Self.keyLength)
            bytes.deallocate()
        }
        guard SecRandomCopyBytes(kSecRandomDefault, Self.keyLength, bytes) == errSecSuccess else {
            return .unavailable
        }
        guard let value = CFDataCreateWithBytesNoCopy(
            kCFAllocatorDefault,
            bytes.assumingMemoryBound(to: UInt8.self),
            Self.keyLength,
            kCFAllocatorNull
        ) else { return .unavailable }
        query[kSecAttrAccessControl as String] = access
        query[kSecValueData as String] = value
        defer { query.removeValue(forKey: kSecValueData as String) }
        guard attempt.beginRequest() else { return .cancelled }
        let status = withExtendedLifetime(value) { SecItemAdd(query as CFDictionary, nil) }
        if attempt.isCancelled { return .cancelled }
        if status == errSecSuccess { return .created }
        if status == errSecDuplicateItem { return .alreadyExists }
        return Self.failure(status)
    }

    private func read(
        query: inout [String: Any], operation: AcceptanceOperation, attempt: AcceptanceAttempt
    ) -> AcceptanceStatus {
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        query[kSecReturnData as String] = true
        guard attempt.beginRequest() else { return .cancelled }
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        // Do not bridge to Swift Data: it could introduce a copy. Keychain owns
        // the immutable CFData allocation, which has no supported secure-wipe
        // API. Release promptly within the enclosing autoreleasepool instead
        // of mutating immutable storage or making another wipeable copy.
        defer { result = nil }
        if operation == .probe && status == errSecSuccess {
            // Even a cancelled or malformed successful probe is a regression;
            // cancellation must never hide an unauthorized successful read.
            return .noninteractiveRegression
        }
        if attempt.isCancelled { return .cancelled }
        if operation == .probe && status == errSecInteractionNotAllowed {
            return .noninteractiveDenied
        }
        guard status == errSecSuccess else { return Self.failure(status) }
        guard let result, CFGetTypeID(result) == CFDataGetTypeID() else { return .failed }
        let data = unsafeDowncast(result, to: CFData.self)
        return CFDataGetLength(data) == Self.keyLength ? .opened : .failed
    }

    private static func failure(_ status: OSStatus) -> AcceptanceStatus {
        switch status {
        case errSecItemNotFound: return .missing
        case errSecUserCanceled: return .cancelled
        case errSecNotAvailable, errSecInteractionNotAllowed: return .unavailable
        default: return .failed
        }
    }

    private static func signedAcceptanceGroup() -> String? {
        var code: SecCode?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code else { return nil }
        var requirement: SecRequirement?
        guard SecRequirementCreateWithString(
            "anchor apple generic" as CFString, [], &requirement
        ) == errSecSuccess, let requirement else { return nil }
        guard SecCodeCheckValidity(code, SecCSFlags(rawValue: kSecCSStrictValidate), requirement)
            == errSecSuccess else { return nil }
        var staticCode: SecStaticCode?
        guard SecCodeCopyStaticCode(code, [], &staticCode) == errSecSuccess,
            let staticCode else { return nil }
        var information: CFDictionary?
        guard SecCodeCopySigningInformation(
            staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &information
        ) == errSecSuccess, let information else { return nil }
        let signing = information as NSDictionary
        guard let flags = signing[kSecCodeInfoFlags] as? NSNumber,
            flags.uint32Value & SecCodeSignatureFlags.adhoc.rawValue == 0,
            flags.uint32Value & SecCodeSignatureFlags.runtime.rawValue != 0,
            let team = signing[kSecCodeInfoTeamIdentifier] as? String,
            team.utf8.count == 10,
            team.utf8.allSatisfy({ (65...90).contains($0) || (48...57).contains($0) }),
            let identifier = signing[kSecCodeInfoIdentifier] as? String,
            let bundleIdentifier = Bundle.main.bundleIdentifier,
            identifier == bundleIdentifier,
            let task = SecTaskCreateFromSelf(kCFAllocatorDefault)
        else { return nil }

        // A missing optional entitlement is normal. A read failure or malformed
        // value fails closed. Reject debug and common hardened-runtime escapes.
        for name in [
            "get-task-allow", "com.apple.security.get-task-allow",
            "com.apple.security.cs.debugger",
            "com.apple.security.cs.disable-library-validation",
            "com.apple.security.cs.allow-dyld-environment-variables",
            "com.apple.security.cs.allow-unsigned-executable-memory",
            "com.apple.security.cs.allow-jit",
            "com.apple.security.cs.disable-executable-page-protection",
        ] {
            var error: Unmanaged<CFError>?
            let value = SecTaskCopyValueForEntitlement(task, name as CFString, &error)
            if let error { _ = error.takeRetainedValue(); return nil }
            if let value {
                guard CFGetTypeID(value) == CFBooleanGetTypeID(),
                    CFEqual(value, kCFBooleanFalse) else { return nil }
            }
        }
        var error: Unmanaged<CFError>?
        let entitlement = SecTaskCopyValueForEntitlement(task, "keychain-access-groups" as CFString, &error)
        if let error { _ = error.takeRetainedValue(); return nil }
        guard let groups = entitlement as? [String], groups.count == 1,
            let group = groups.first,
            group.hasPrefix(team + "."), group.hasSuffix(groupSuffix),
            group.utf8.allSatisfy({
                (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0)
                    || $0 == 45 || $0 == 46
            }),
            !group.contains("..")
        else { return nil }
        return group
    }
}

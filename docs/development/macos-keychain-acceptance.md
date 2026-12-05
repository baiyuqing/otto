# macOS foreground Keychain acceptance

This developer check is **not a private-chat mode**. It neither opens an Otto session nor changes where Otto stores conversations. Do not enter any chat content, Mac password, signing password or credentials into the probe. The key it creates is synthetic. Authenticate only through macOS's own dialog.

## What is being tested?

A conversation encryption key is not a password someone remembers. The proposed design generates a different random 32-byte key for every encrypted conversation. The disk journal holds ciphertext. The Mac Data Protection Keychain holds the key under the signed application's access group with device-only accessibility, synchronization disabled, and a user-presence requirement on reads. The system decides how the person authenticates; Otto does not receive their login password or any fingerprint data. Possessing a copy of the journal is not a recovery mechanism. Even on the original Mac, a new instance must not silently borrow an earlier instance's approval.

The acceptance app exercises the **item policy**, not that whole design. Its single fixed test item lets two instances agree which key they are testing and lets an upgrade open the same item. A regular Otto release must never use its test group or service name. The probe returns only fixed statuses, never key bytes. A no-UI read of an absent item is **not** a successful isolation test. This gate does not prove a session codec, trusted provider routing, or the absence of other transcript copies.

## Offline state checks

Run `make test-keychain-acceptance` before signing. It runs the offline Python tests and, on macOS, the native state tests and compile-only checks for both architectures. Native binaries and compiler caches stay under the current checkout's ignored `target/keychain-state-tests/`. To run just those native checks, use `python3 native/macos/keychain-acceptance/test_state.py`; they exercise the same transitions as the app without opening the Keychain. Cancellation holds the operation slot until the matching worker finishes; a timeout never starts a second operation. This is deliberately less convenient than automatically retrying a possibly still-running system call.

## Run on a disposable macOS login

Use an isolated test user on a physical Mac with the supported authentication mechanism. Do not point a developer test at a personal login, enumerate existing credentials, commit a profile, or send signing material in chat. The Data Protection Keychain is selected by the OS for the logged-in user; making a legacy file-based test keychain is not a substitute. Build and inspect the release-shaped signed bundle before launching. The normal Otto build must not invoke this procedure. Keep signed bundles and staging files under the current checkout's ignored `target/keychain-acceptance/`.

From the feature checkout, configure `OTTO_MACOS_SIGNING_IDENTITY` and `OTTO_MACOS_PROVISIONING_PROFILE` locally. Set `BUNDLE_ID` and `ACCESS_GROUP` to the authorized test identifiers, not production identifiers. The group must end in `.otto-session-acceptance`. Start with `preflight`; repeat with `build` only after it succeeds. Use a new output path, never a pre-existing bundle. From the checkout root:

```sh
mkdir -p target/keychain-acceptance
python3 scripts/keychain-acceptance/build.py preflight \
  --bundle-id "$BUNDLE_ID" --access-group "$ACCESS_GROUP" \
  --output target/keychain-acceptance/OttoKeychainAcceptance.app
```

A profile is an allowance, not a template for the app's signed entitlements. The requested group must be a literal acceptance group authorized by the profile, either by name or by the same team's wildcard. Only that literal group goes in the app signature. A missing `get-task-allow` does not enable debugging. Preflight must authenticate the attached CMS content and its profile signer before interpreting the plist; successfully unpacking a plist is not proof of trust. If a stage fails, check the indicated local profile, toolchain or signing setup; do not paste the profile or raw signing output into the test record. Preflight is not a substitute for signing the bundle and exercising it on the target Mac.

Record the OS build, probe revision, and pass/fail/blocked for each observation below. Do not retain any key, chat, system prompt contents, profile, certificate, or identifying device information in the test record.

| Check | Action | Required observation |
| --- | --- | --- |
| No implicit authority | Launch the release-shaped app without clicking a control. | No item is created, no history is read, and no authentication appears. An unsigned, ad hoc, debug-entitled or improperly entitled build must not accept a key operation. |
| Baseline | Create the synthetic entry. Read it interactively and authorize using the system sheet. | Read succeeds, but no key or plaintext is displayed or exported. A duplicate creation does not replace the existing entry. |
| Fresh process | Leave the first instance open with its completed result. Switch to Finder and start a second instance of the same signed bundle (or use `open -n`); run the noninteractive probe, then an interactive read. Return to the first window. | The first result survives the Finder round trip; it grants no access to the second instance. A noninteractive read of the **existing** item reports interaction required. Interactive read requires fresh authorization. Cancel leaves the item unchanged. A silent success is a regression, not a pass. |
| User lifecycle | Lock/unlock the screen, sleep/wake, switch users, and quit/relaunch. Exercise an in-flight authorization where possible. | No affirmative result after cancellation or invalidation. After returning to the original account a new legitimate read still needs authorization; a noninteractive read still cannot retrieve the existing key. Record untested cases as such. |
| Authorized upgrade | Rebuild as an upgrade with the same application identity, using a fresh visible output directory. Open the new revision before deleting the test item. | Authorized read of the old item succeeds after new authentication. Unauthorized or differently entitled code must not retrieve it. An item-not-found result alone is not proof of access-group isolation. |
| Removal | Close other instances. Use the probe's explicit delete control, then try opening again. | The test item is gone. No other item was selected and no unrelated store is modified. |

Treat these observations as separate from permission to read: clicking Open starts an attempt; it is not an authorization result. For the cancel/timeout cases, hold up completion, invalidate the attempt, then deliver the original completion twice. Neither callback may produce an authorized result or clear a newer attempt. Check the same sequence across lock/sleep and a foreground switch. A noninteractive read that actually obtained data is a failed security check even if the attempt was concurrently cancelled. An interrupted create/delete may already have changed the synthetic item; verify its state in a fresh attempt rather than automatically repeating the operation. Never report an OS event you did not exercise as a passing test.

A passing compile or simulated profile test cannot establish that Apple honored the item's policy in a signed bundle. A missing profile, missing signing identity, untested prompt, unexpected authentication reuse, or failure to distinguish denial from absence leaves the release gate **blocked**. Do not relax entitlements, move the key into a file, or enable a chat UI to get past it.

Platform references: Apple Developer, *TN3137: On Mac keychain APIs and implementations*; *Restricting keychain item accessibility*; *Accessing Keychain Items with Face ID or Touch ID*.

# Changelog

Weekly notes for changes on `main` and links to published release notes.
See the [user manual](docs/user-manual.md) for current behavior and the
[changelog rules](docs/development/workflow.md#changelog) for maintenance.

## Unreleased

- The filtered shell proxy can now verify synthetic TUN answers for allowed
  destinations using the [same enrolled resolver as web tools](docs/manual/safety-and-tools.md#optional-dns-verification-for-tun-networks).
  Administrators can instead [delegate exact TCP 443 hosts to a trusted local SOCKS5 relay](docs/manual/shell-sandbox.md)
  for synthetic answers. This delegates final address checks, not destination grants.

- Web tools reject mixed DNS answers and follow only same-origin redirects.
  Synthetic TUN addresses are no longer trusted by route alone. Use real DNS
  answers or [enroll a verification resolver](docs/manual/safety-and-tools.md#optional-dns-verification-for-tun-networks)
  on macOS or Linux. Web policy events omit request data.

- The TUI keeps your reading position when you scroll up during a reply.
  Click `NEW MESSAGES BELOW` or press `Ctrl+End` to follow output again.

- macOS Bash now separates simultaneous commands’ sandbox denials. Opt in to
  [filtered networking](docs/manual/shell-sandbox.md) for domain rules, local
  socket exceptions and destination approvals. The local TUI lets you approve
  once, for this session or persistently for one host and port. Review and
  revoke them with `/sandbox grants` and `/sandbox revoke`. The default remains
  `allow`; restart when entering or leaving `filtered`.

## Weekly archive

- [2026-12-21](docs/changelog/2026-12-21.md)
- [2026-12-14](docs/changelog/2026-12-14.md)
- [2026-12-07](docs/changelog/2026-12-07.md)
- [2026-11-30](docs/changelog/2026-11-30.md)
- [2026-11-23](docs/changelog/2026-11-23.md)
- [2026-11-16](docs/changelog/2026-11-16.md)
- [2026-11-09](docs/changelog/2026-11-09.md)
- [2026-11-02](docs/changelog/2026-11-02.md)

## 0.5.1 - 2026-12-25

[Release notes](docs/changelog/releases.md#051---2026-12-25)

## 0.5.0 - 2026-11-07

[Release notes](docs/changelog/releases.md#050---2026-11-07)

## 0.4.8 - 2026-10-08

[Release notes](docs/changelog/releases.md#048---2026-10-08)

## 0.4.5 - 2026-10-07

[Release notes](docs/changelog/releases.md#045---2026-10-07)

## 0.4.4 - 2026-10-07

[Release notes](docs/changelog/releases.md#044---2026-10-07)

## Earlier compatibility

[Release notes](docs/changelog/releases.md#earlier-compatibility)

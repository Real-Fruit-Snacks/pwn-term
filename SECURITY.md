# Security Policy

## Reporting a Vulnerability

This policy covers security issues in `pwn-term`, such as shell quoting breakout, path confinement bypass, credential leakage, or terminal escape handling.

Keep sensitive details private. Leave identifying information, logs and attachments out of public issues and pull requests.

Open the affected repository’s **Security** tab and choose [**Report a vulnerability**](https://github.com/Real-Fruit-Snacks/pwn-term/security/advisories/new) if it’s available. Otherwise, [request a private contact](https://github.com/Real-Fruit-Snacks/.github/issues/new?template=contact.yml). That request is public, so leave out the details.

Once you have a private channel, include reproduction steps, the affected version (`pwn-term --version`), and your operating system.

Expect an acknowledgement within seven days. Once the issue is confirmed, the maintainer will explain the planned fix or mitigation.

## Security Defaults

- **Clipboard (`OSC 52`):** Disabled by default (`osc52_clipboard = "disabled"`). Opt-in `focused-only` enforces focused window + focused pane + 64 KiB cap.
- **Credential masking:** Secrets are redacted from `status --json`, masked in the `Ctrl+K` palette and inline placeholder prompts until toggled with `Tab`, and never serialized in status snapshots.
- **Bracketed paste:** Iterative sanitization strips paste-end escape sequences (`ESC[201~` and C1 equivalents) and every control character except tab and line end before pasting into a PTY.
- **Recording confinement:** Target names are validated against traversal, recording files are created exclusively (`create_new`), and Unix transcripts/sockets are created with `0o600` permissions.

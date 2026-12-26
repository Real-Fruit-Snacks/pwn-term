# Security Policy

## Reporting a Vulnerability

If you find a security issue in `pwn-term` (such as shell quoting breakout, path confinement bypass, credential leakage, or terminal escape handling), please open a private security advisory at:

- https://github.com/Real-Fruit-Snacks/pwn-term/security/advisories/new

Please include reproduction steps, the affected version (`pwn-term --version`), and your operating system.

## Security Defaults

- **Clipboard (`OSC 52`):** Disabled by default (`osc52_clipboard = "disabled"`). Opt-in `focused-only` enforces focused window + focused pane + 64 KiB cap.
- **Credential masking:** Secrets are redacted from `status --json`, masked in the `Ctrl+K` palette and inline placeholder prompts until toggled with `Tab`, and never serialized in status snapshots.
- **Bracketed paste:** Iterative sanitization strips paste-end escape sequences (`ESC[201~` and C1 equivalents) and every control character except tab and line end before pasting into a PTY.
- **Recording confinement:** Target names are validated against traversal, recording files are created exclusively (`create_new`), and Unix transcripts/sockets are created with `0o600` permissions.

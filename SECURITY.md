# Security Policy

## Supported Versions

| Version | Supported |
| ------- | --------- |
| `0.7.x` | Yes       |
| `< 0.7` | No (please upgrade via `install.sh` or **Tools → Check for Updates…**) |

## Reporting a Vulnerability

If you discover a security vulnerability (especially around `sudoers`, `asusfanctl` privilege boundaries, `self-update`, `install.sh`, or `uninstall.sh`), please **do not** open a public issue containing exploit details.

Instead, report it privately via **GitHub Security Advisories** on this repository (`https://github.com/mriza/asus-fan-setting/security/advisories/new`).

Please include:
- A clear description of the issue and its potential impact.
- Steps to reproduce (using `--dry-run` or `ASUS_FAN_TEST_ROOT` where possible).
- Affected version (`asusfanctl --version`) and Linux distribution/kernel.

## Security Design Overview

`asus-fan-setting` handles root-owned hardware fan control (`/sys/class/hwmon/...`) and applies the following protections:

1. **Privilege separation:** The root-owned CLI/daemon (`asusfanctl` at `/opt/asus-fan-ctl/bin/asusfanctl`) is completely headless and links zero GUI, graphics, or OpenSSL libraries. The desktop UI (`asusfangui`) runs strictly unprivileged in user-space (`~/.local/bin/asusfangui`).
2. **Restricted `sudoers` allowlist & bounded input handling:** `/etc/sudoers.d/asusfanctl` permits only 17 explicit subcommands without wildcards or `--state-dir` (including fixed `save-profile user1`, `save-profile user2`, and `clear-logs` entries), validated with `visudo -cf` on a temporary file before being moved into place. `asusfanctl save-profile` reads strictly from stdin with a `65_536`-byte cap, rejects malformed/oversized input (exit `2`), and rejects curves below the interpolated `Factory Default` floor or with mismatched channels (exit `1`) before touching `profiles.json` or `hwmon`. Profile imports in `asusfangui` open with `O_NONBLOCK` + `fstat` regular-file checks before reading (`65_536`-byte cap) to prevent FIFO hangs, and read-only CLI helpers in `command.rs` cap stdout at `64 KiB` with non-blocking timeouts.
3. **Runtime `sudo` caller guard:** When executed with `euid == 0` and a non-root `SUDO_USER`, `asusfanctl` rejects `--state-dir` (exit `2`) and ignores all `ASUS_FAN_*` override environment variables.
4. **Hardened self-update pipeline:** `asusfanctl self-update` accepts no arbitrary URL or archive path flags, fetches strictly from hardcoded GitHub Releases endpoints over HTTPS (`rustls`), restricts redirects (max 5 hops) to HTTPS on `github.com` / `*.githubusercontent.com`, verifies `install.sh` against `SHA256SUMS.txt` before execution in a `0700` temp dir, and delegates atomic installation to `install.sh --from-updater` (which verifies the release tarball SHA-256 and enforces `--proto-redir '=https'`, `--connect-timeout 15`, and `--max-time`).
5. **Safe piped installs & unprivileged `$HOME` writes:** When invoked non-root via `curl ... | bash`, `install.sh` downloads and SHA-256-verifies the tarball as the regular user before invoking `sudo` only for privileged system install steps. For all writes and desktop/icon cache refreshes inside `${target_home}`, `install.sh` drops privileges via `runuser`/`sudo -u "$target_user"` and streams files over stdin—performing zero root writes, directory creation, or `chown` calls inside `$HOME` to prevent symlink-following privilege escalation during `self-update`.
6. **Hardware, event log & state safety:** System Power Mode is strictly read-only, runtime-suspended NVIDIA dGPUs are never woken by telemetry, state is stored as validated atomic JSON (never sourced as shell code), `factory_default.json` is preserved across normal operations and upgrades, and `/var/lib/asus-fan-ctl/events.log` is capped at `300` JSONL entries under its own `.events.lock` with best-effort writes (`0644`) that never abort fan operations or write under `--dry-run`.

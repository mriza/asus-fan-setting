# Security Policy

## Supported Versions

| Version | Supported |
| ------- | --------- |
| `0.9.x` | Yes       |
| `< 0.9.0` | No (please upgrade manually to `v0.9.0+` via `asusfanctl install --version v0.9.0`, or via **Tools → Check for Updates…** on `0.9.0+`) |

## Reporting a Vulnerability

If you discover a security vulnerability (especially around `sudoers`, `asusfanctl` privilege boundaries, `self-update`, `asusfanctl install`, `asusfanctl uninstall`, or `asusfangui` Host/UI IPC), please **do not** open a public issue containing exploit details.

Instead, report it privately via **GitHub Security Advisories** on this repository (`https://github.com/mriza/asus-fan-setting/security/advisories/new`).

Please include:
- A clear description of the issue and its potential impact.
- Steps to reproduce (using `--dry-run` or `ASUS_FAN_TEST_ROOT` where possible).
- Affected version (`asusfanctl --version`) and Linux distribution/kernel.

## Security Design Overview

`asus-fan-setting` handles root-owned hardware fan control (`/sys/class/hwmon/...`) and applies the following protections:

1. **Privilege separation & 0%-GPU split-process UI:** The root-owned CLI/daemon/installer (`asusfanctl` at `/opt/asus-fan-ctl/bin/asusfanctl`) is completely headless and links zero GUI, graphics, or OpenSSL libraries. The desktop application (`asusfangui` at `~/.local/bin/asusfangui`) runs strictly unprivileged in user-space as a lightweight 0%-GPU Host/Tray process (`host.rs`) that spawns an on-demand GPUI child (`--ui-window=<view>`) communicating over bounded `16 KiB` (`MAX_IPC_LINE_BYTES = 16 * 1024`) newline-delimited JSON stdio IPC (`ipc.rs`), exiting cleanly on EOF or oversized/invalid frames.
2. **Restricted `sudoers` allowlist & bounded input handling:** `/etc/sudoers.d/asusfanctl` permits only 19 explicit subcommands without wildcards or `--state-dir` (including fixed `battery-limit-status`, `set-battery-limit`, `save-profile user1`, `save-profile user2`, and `clear-logs` entries; `install`, `uninstall`, and internal helpers are intentionally excluded), validated with `visudo -cf` on a temporary file before being moved into place. `asusfanctl save-profile` reads strictly from stdin with a `65_536`-byte cap, rejects malformed/oversized input (exit `2`), and rejects curves below the interpolated `Factory Default` floor or with mismatched channels (exit `1`) before touching `profiles.json` or `hwmon`. Profile imports in `asusfangui` open with `O_NONBLOCK` + `fstat` regular-file checks before reading (`65_536`-byte cap) to prevent FIFO hangs, and read-only CLI helpers in `command.rs` cap stdout at `64 KiB` with non-blocking timeouts.
3. **Runtime `sudo` caller guard:** When executed with `euid == 0` and a non-root `SUDO_USER`, `asusfanctl` rejects `--state-dir` (exit `2`) and ignores all `ASUS_FAN_*` override environment variables (`ASUS_FAN_TEST_ROOT` is honored only when `euid != 0`). Privileged `asusfanctl install` (`euid == 0`) also disables current-working-directory payload fallback to prevent untrusted payload loading from shared directories.
4. **Privilege-dropped `$HOME` install & uninstall:** `asusfanctl install` and `asusfanctl uninstall` verify that target paths under `${target_home}` do not traverse symlinks, explicitly enforce `0755` on `/opt/asus-fan-ctl`, `/opt/asus-fan-ctl/bin`, and `/opt/asus-fan-ctl/bin/asusfanctl`, and drop privileges (`CommandExt::uid`/`gid` + `libc::setgroups(0, null)`) to invoke `/opt/asus-fan-ctl/bin/asusfanctl internal-write-user-file` / `internal-remove-user-artifacts` (with `uninstall` cleaning user artifacts before deleting `/opt/asus-fan-ctl/`). Zero root writes, directory creations, or `chown` calls occur inside `$HOME`.
5. **Hardened pure-Rust self-update pipeline:** `asusfanctl self-update` accepts no arbitrary URL or archive path flags, fetches strictly from hardcoded GitHub Releases endpoints over HTTPS (`rustls`), restricts redirects (max 5 hops) to HTTPS on `github.com` / `*.githubusercontent.com`, verifies the release tarball (`asus-fan-setting-<tag>-linux-x86_64.tar.gz`) against `SHA256SUMS.txt` before extracting via `tar -xzf --no-same-owner` into a private `0700` temp directory under `/tmp`, and runs `<extracted>/asusfanctl install --from-updater --payload-dir <extracted>`. Because the extracted `asusfanctl` binary is executed from `/tmp`, `/tmp` must not be mounted `noexec`.
6. **Hardware, event log & state safety:** System Power Mode is strictly read-only, runtime-suspended NVIDIA dGPUs are never woken by telemetry, state is stored as validated atomic JSON (never sourced as shell code), `factory_default.json` is preserved across normal operations and upgrades, and `/var/lib/asus-fan-ctl/events.log` is capped at `300` JSONL entries under its own `.events.lock` with best-effort writes (`0644`) that never abort fan operations or write under `--dry-run`.

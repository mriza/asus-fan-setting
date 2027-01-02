# Security Policy

## Supported Versions

| Version | Supported |
| ------- | --------- |
| `0.10.x` | Yes       |
| `< 0.10.0` | No (please upgrade to `v0.10.0` via `.deb`/`.rpm` package, `./asusfanctl-linux-x86_64 install --version v0.10.0`, or **Tools → Check for Updates…** on manual installs) |

## Reporting a Vulnerability

If you discover a security vulnerability (especially around `sudoers`, `asusfanctl` privilege boundaries, `InstallOrigin` guards, `self-update`, `asusfanctl install`, `asusfanctl uninstall`, `.deb`/`.rpm` maintainer scripts, or `asusfangui` Host/UI IPC), please **do not** open a public issue containing exploit details.

Instead, report it privately via **GitHub Security Advisories** on this repository (`https://github.com/mriza/asus-fan-setting/security/advisories/new`).

Please include:
- A clear description of the issue and its potential impact.
- Steps to reproduce (using `--dry-run` or `ASUS_FAN_TEST_ROOT` where possible).
- Affected version (`asusfanctl --version`) and Linux distribution/kernel.

## Security Design Overview

`asus-fan-setting` handles root-owned hardware fan control (`/sys/class/hwmon/...`) and applies the following protections:

1. **System-wide privilege separation & 0%-GPU split-process UI:** The headless CLI/daemon (`asusfanctl`) is installed root-owned at `/usr/bin/asusfanctl` (`.deb`/`.rpm`) or `/opt/asus-fan-ctl/bin/asusfanctl` symlinked at `/usr/local/bin/asusfanctl` (manual `.tar.gz`), and links zero GUI, graphics, D-Bus, or OpenSSL libraries. The desktop application (`asusfangui`) is installed root-owned at `/usr/bin/asusfangui` (`.deb`/`.rpm`) or `/opt/asus-fan-ctl/bin/asusfangui` symlinked at `/usr/local/bin/asusfangui` (manual `.tar.gz`), and runs strictly unprivileged as a 0%-GPU Host/Tray process (`host.rs`) that spawns an on-demand GPUI child (`--ui-window=<view>`) communicating over bounded `16 KiB` (`MAX_IPC_LINE_BYTES = 16 * 1024`) newline-delimited JSON stdio IPC (`ipc.rs`), exiting cleanly on EOF or oversized/invalid frames.
2. **Multi-user `sudoers` split (18 vs 19 commands) & bounded input handling:** `/etc/sudoers.d/asusfanctl` (`0440`, validated with `visudo -cf` before placement) contains only explicit wildcard-free subcommands (no `--state-dir`, no `install`, `uninstall`, or `internal-*` helpers):
   - **18 base commands** (no `self-update`): granted to `%sudo` (`.deb`), `%wheel` (`.rpm`), and `%asusfan` (both system packages and manual `.tar.gz` installs).
   - **19 commands** (18 base + `self-update`): granted only on manual `.tar.gz` installs to admin groups (`%sudo`/`%wheel`, or the validated invoking user when neither group exists).
   `asusfanctl save-profile` reads strictly from stdin with a `65_536`-byte cap, rejects malformed/oversized input (exit `2`), and rejects curves below the interpolated `Factory Default` floor or with mismatched channels (exit `1`) before touching `profiles.json` or `hwmon`. Profile imports in `asusfangui` open with `O_NONBLOCK` + `fstat` regular-file checks before reading (`65_536`-byte cap) to prevent FIFO hangs, and read-only CLI helpers in `command.rs` cap stdout at `64 KiB` with non-blocking timeouts.
3. **Read-only mode for unauthorized users:** `asus-fan-core::installer::can_control_hardware()` checks `euid == 0` or membership in `sudo`, `wheel`, or `asusfan`. Users outside those groups remain in read-only mode (live sysfs telemetry only, all write controls disabled, guidance banner prompting `sudo usermod -aG asusfan <username>`).
4. **`InstallOrigin` `self-update` and dual-install conflict guards:** `classify_install_origin` canonicalizes `current_exe()` (handling symlinks and merged-`/usr`) so `/usr/bin/asusfanctl` and `/usr/bin/asusfangui` always classify as `SystemPackage`, while `/usr/local/bin/*` and `/opt/asus-fan-ctl/bin/*` classify as `ManualTarball`. On `SystemPackage`, `asusfanctl self-update` refuses to run and `asusfangui` hides `[Update Now]`, directing users to `apt`, `dnf`, or `zypper`. Bidirectional conflict guards prevent mixing `.deb`/`.rpm` and manual `.tar.gz` installs (`asusfanctl install`/`uninstall` refuse when `/usr/bin/asusfanctl` exists; `.deb` `preinst` and `.rpm` `%pre` refuse when `/opt/asus-fan-ctl`, `/usr/local/bin/asusfanctl`, or `/usr/local/bin/asus-fan-ctl` exists).
5. **Runtime `sudo` caller guard:** When executed with `euid == 0` and a non-root `SUDO_USER`, `asusfanctl` rejects `--state-dir` (exit `2`) and ignores all `ASUS_FAN_*` override environment variables (`ASUS_FAN_TEST_ROOT` is honored only when `euid != 0`). Privileged `asusfanctl install` (`euid == 0`) also disables current-working-directory payload fallback to prevent untrusted payload loading from shared directories.
6. **Privilege-dropped `$HOME` migration & cleanup:** Manual `asusfanctl install` and `asusfanctl uninstall` verify that target paths under `${target_home}` do not traverse symlinks, explicitly enforce `0755` on `/opt/asus-fan-ctl`, `/opt/asus-fan-ctl/bin`, and payload binaries, and drop privileges (`CommandExt::uid`/`gid` + `libc::setgroups(0, null)`) to invoke `/opt/asus-fan-ctl/bin/asusfanctl internal-write-user-file` / `internal-remove-user-artifacts` (with `--preserve-config` during upgrades so `~/.config/asusfangui/` and migrated `~/.config/autostart/asusfangui.desktop` are retained). Zero root writes, directory creations, or `chown` calls occur inside `$HOME`.
7. **Hardened pure-Rust self-update pipeline (manual `.tar.gz` only):** `asusfanctl self-update` accepts no arbitrary URL or archive path flags, fetches strictly from hardcoded GitHub Releases endpoints over HTTPS (`rustls`), restricts redirects (max 5 hops) to HTTPS on `github.com` / `*.githubusercontent.com`, verifies the release tarball (`asus-fan-setting-<tag>-linux-x86_64.tar.gz`) against `SHA256SUMS.txt`, prevalidates and extracts in-process into a private `0700` temp directory under `/tmp` (rejecting traversal, symlinks, hardlinks, devices, FIFOs, duplicate paths, and oversized payloads), and runs `<extracted>/asusfanctl install --from-updater --payload-dir <extracted>`. Because the extracted `asusfanctl` binary is executed from `/tmp`, `/tmp` must not be mounted `noexec`.
8. **Hardware, event log & state safety:** System Power Mode is strictly read-only, runtime-suspended NVIDIA dGPUs are never woken by telemetry, state is stored as validated atomic JSON (never sourced as shell code), `factory_default.json` is preserved across normal operations and upgrades, and `/var/lib/asus-fan-ctl/events.log` is capped at `300` JSONL entries under its own `.events.lock` with best-effort writes (`0644`) that never abort fan operations or write under `--dry-run`.

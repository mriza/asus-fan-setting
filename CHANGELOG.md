# Changelog

All notable changes to `asus-fan-setting` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.0] - 2026-12-25

### Added
- **Full Rust dual-binary workspace (`asus-fan-core`, `asusfanctl`, `asusfangui`):**
  - `asusfanctl` headless CLI and systemd daemon with zero GUI, graphics, or OpenSSL shared library dependencies (`rustls` + `libc` only).
  - `asusfangui` native **GPUI `0.3`** desktop application installed in user-space (`~/.local/`) with live 2-second in-process telemetry polling (no subprocess spawn per poll).
- **In-app Check for Updates (`Tools → Check for Updates…`):**
  - Checks GitHub Releases via HTTPS (`rustls`) with strict host/redirect validation (`github.com` / `*.githubusercontent.com`), mandatory SHA-256 verification of the release's standalone `install.sh` against `SHA256SUMS.txt`, explicit restart confirmation modal, and handoff to `install.sh --from-updater` followed by clean detached restart.
- **Distro-independent 3-asset GitHub Releases (`ubuntu-22.04`, `glibc 2.35+`):**
  - `asus-fan-setting-<tag>-linux-x86_64.tar.gz` (without `install.sh`), standalone `install.sh`, and `SHA256SUMS.txt` covering both.
  - Automated GitHub Actions `ci.yml` and tag-triggered `release.yml` workflows (`make_latest: true` for stable tags).
- **Hardened privilege separation & updater safety:**
  - Explicit `/etc/sudoers.d/asusfanctl` subcommand allowlist (validated with `visudo -cf` before moving into place; blocks `--state-dir`).
  - Runtime `euid == 0 && non-root SUDO_USER` guard rejecting `--state-dir` and stripping `ASUS_FAN_*` override environment variables under `sudo`.
  - Bounded `curl` timeouts (`--connect-timeout 15 --max-time 30|180`) and `--proto-redir '=https'` in `install.sh`.
  - `install.sh` copies `uninstall.sh` to `/opt/asus-fan-ctl/uninstall.sh` (`0755`) for easy removal after `curl | bash` installs.
- **Repository documentation & templates:** `CHANGELOG.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, GitHub issue templates, and PR template.

### Changed
- `install.sh` is now completely distro-independent (no `dnf`, `apt`, `pacman`, `zypper`, or `python3`/`PySide6` required), safe when piped via `curl ... | bash`, validates sudoers before replacing binaries, and uses atomic same-directory temp write + `chmod` + `mv -f`.
- `uninstall.sh` stops active watcher services before running `reset`, avoids broken `exec sudo bash "$0"` on piped stdin, and removes all current and legacy v1/v2 systemd units (including `*.wants` symlinks), sudoers rules, binaries, desktop entries, icons, and state directories.
- Ported the `100x` formal BFS property checker (`crates/asus-fan-core/examples/check_properties.rs`) and isolated mutation runner (`verify/mutate.py`, 11 planted defects, `survived=0`) to Rust.

### Removed
- Removed legacy Python/PySide6 implementation (`asus_fan/`, `bin/`, `desktop/asus-fan-switcher.desktop`, `tests/`, `verify/check_properties.py`) after achieving parity and passing all verification gates.

## [0.2.0] - 2026-12-21

### Added
- Universal dynamic support for 1-, 2-, and 3-fan ASUS laptops (`ZenBook`, `VivoBook`, `TUF`, `ProArt`, `ROG`).
- Live CPU/iGPU/battery-safe NVIDIA dGPU temperature monitoring and per-fan RPM display.
- Bundled 128×128 custom PNG application icon (`assets/asus-rog.png`) and systemwide desktop menu shortcut.
- Complete English translation of code, comments, UI, tests, and documentation.
- State-aware upgrade handling in `install.sh`, MIT `LICENSE`, and `CONTRIBUTING.md`.

### Fixed
- Escaped Qt mnemonic in `Balanced — Manual lock (cool && smooth)`.
- Held state lock across initialization check and config read in the watcher.

## [0.1.0] - 2026-12-15

### Added
- Initial `asus-fan-setting` dynamic `hwmon` fan curve controller with `Factory Default`, `Quiet`, `Balanced`, and `Performance` profiles, read-only system Power Mode tracking (KDE `Power Save → Quiet`), atomic JSON state storage, systemd boot/wake/watch persistence, PySide6 GUI, and `100x` verification suite.

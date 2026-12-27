# Contributing to asus-fan-setting

Contributions, bug reports, and pull requests are welcome!

## Reporting Issues

When reporting hardware detection or fan curve issues, please include:
1. Laptop model (`cat /sys/class/dmi/id/product_name`) and Linux kernel version (`uname -r`).
2. Output of `asusfanctl status` (feel free to redact any sensitive details if present).
3. Steps to reproduce the issue and expected vs. actual behavior.

## Development Setup

`asus-fan-setting` is a 3-crate Rust workspace (edition 2021) using GPUI `0.3` for the desktop UI.

```bash
git clone git@github.com:mriza/asus-fan-setting.git
cd asus-fan-setting
```

### Linux System Build Dependencies (GPUI)

- **Ubuntu 22.04+ / Debian:**
  ```bash
  sudo apt-get update && sudo apt-get install -y --no-install-recommends \
    build-essential pkg-config clang \
    libfontconfig1-dev libfreetype6-dev \
    libxkbcommon-dev libxkbcommon-x11-dev \
    libwayland-dev libx11-xcb-dev libxcb1-dev \
    libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libvulkan1 mesa-vulkan-drivers
  ```
- **Fedora:**
  ```bash
  sudo dnf install -y \
    gcc pkgconf-pkg-config \
    fontconfig-devel freetype-devel \
    libxkbcommon-devel libxkbcommon-x11-devel \
    wayland-devel libX11-devel libxcb-devel \
    xcb-util-renderutil-devel vulkan-loader-devel
  ```

### Repository Layout

- `crates/asus-fan-core/` — shared domain logic (`hwmon.rs`, `curves.rs`, `power_mode.rs`, `state.rs`, `event_log.rs`, `controller.rs`, `watcher.rs`, `sensors.rs`, `updater.rs`, `command.rs`, `fs_util.rs`, `error.rs`) plus `examples/check_properties.rs` and `examples/mutate.rs`
- `crates/asusfanctl/` — headless CLI and systemd daemon binary (`/opt/asus-fan-ctl/bin/asusfanctl`, zero graphics/GUI/OpenSSL linkage)
- `crates/asusfangui/` — user-space GPUI `0.3` desktop GUI (`~/.local/bin/asusfangui`), including `app.rs`, `backend.rs`, `views.rs`, `theme.rs`, `widgets.rs`, `settings/` (`mod.rs`, `general_tab.rs`, `curves_tab.rs`, `curve_canvas_view.rs`), `settings_store.rs`, `curve_canvas.rs`, `curve_editor.rs`, `logs_model.rs`, `logs_view.rs`, `tray.rs`, `tray_menu.rs`, `tray_model.rs`, `autostart.rs`, `update_modal.rs`, and `update_modal_view.rs`
- `systemd/` — `asus-fan-boot.service`, `asus-fan-wake.service`, and `asus-fan-watch.service` unit files
- `desktop/` — `asusfangui.desktop.in` template rendered into `~/.local/share/applications/asusfangui.desktop`
- `install.sh` / `uninstall.sh` — distro-independent state-aware installer and uninstaller
- `verify/` — `100x` authentic failure traces (`red/`) and `ledger.tsv`

## Non-Negotiable Design Invariants

Every change must preserve these core constraints:
1. **Headless `asusfanctl` linkage:** `asusfanctl` must never link `vulkan`, `wayland`, `xcb`, `x11`, `xkbcommon`, `fontconfig`, `freetype`, or `libssl` (TLS uses `ureq` with `rustls`).
2. **Strictly read-only toward system Power Mode:** Never write to `platform_profile`, `throttle_thermal_policy`, or invoke `tuned-adm` / `powerprofilesctl` to mutate power profiles.
3. **Dynamic `hwmon` detection:** Never persist `/sys/class/hwmon/hwmonN` paths statically across runs. Always match `name == "asus_custom_fan_curve"` and handle both `1` (°C) and `1000` (m°C) temperature scales.
4. **Validated atomic JSON state:** Write JSON atomically (temp file + `fsync` + `rename`) under `flock`; never source state from shell scripts.
5. **Immutable `factory_default.json` & strict custom-profile floor:** Normal operations (`setup`, `set-mode`, `sync`, `watch`, `reset`, `save-profile`, `self-update`, upgrades) must never delete or overwrite the captured factory curve backup, and saving `user1`/`user2` curves below the interpolated `Factory Default` floor must be strictly rejected (never silently auto-lifted).
6. **Bounded, non-blocking event logging:** Never log periodic temperature/RPM polls or no-op watcher ticks; never let `events.log` I/O failures abort fan operations; cap `events.log` at `300` entries under `.events.lock`; never write `events.log` or state files when `--dry-run` is active.
7. **Battery-safe GPU polling:** Always check PCI `runtime_status` before calling `nvidia-smi` so a runtime-suspended discrete GPU is never woken up.
8. **Sudoers & updater security boundaries:** Reject `--state-dir` and strip `ASUS_FAN_*` override env vars when running via `sudo` (`euid == 0` with non-root `SUDO_USER`); keep `/etc/sudoers.d/asusfanctl` wildcard-free at the fixed 17-entry allowlist (including `save-profile user1`, `save-profile user2`, and `clear-logs`); drop privileges via `runuser`/`sudo -u "$target_user"` for all `${target_home}` writes and cache updates in `install.sh` (zero root writes or `chown` in `$HOME`); enforce HTTPS-only GitHub endpoints (`github.com` / `*.githubusercontent.com`) and SHA-256 verification before running `install.sh --from-updater`.
9. **English-only codebase and docs:** Keep all code, comments, UI text, tests, and documentation in English.

## Required Verification Before Opening a Pull Request

All checks below must pass cleanly (never run tests or `install.sh` against live `/sys/class/hwmon` during automated testing; use `--dry-run` with `--state-dir` or `ASUS_FAN_TEST_ROOT`):

```bash
# 1. Check formatting and lints (when rustfmt/clippy are installed)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# 2. Run full workspace unit and integration test suite
cargo test --workspace

# 3. Run 100x explicit-state exhaustive BFS property checker
cargo run --quiet -p asus-fan-core --example check_properties

# 4. Run 100x mutation testing (must report survived=0 and keep verify/ledger.tsv hashes synced)
cargo run --quiet -p asus-fan-core --example mutate

# 5. Verify release build linkage and shell syntax
cargo build --release --workspace
ldd target/release/asusfanctl
bash -n install.sh uninstall.sh
```

## Community & Security

- Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).
- To report security vulnerabilities privately, see [SECURITY.md](SECURITY.md).

## Pull Request Checklist

- [ ] Followed TDD for new logic or bug fixes.
- [ ] `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings` pass.
- [ ] `cargo test --workspace` passes.
- [ ] `cargo run --quiet -p asus-fan-core --example check_properties` passes all 6 exhaustive properties.
- [ ] `cargo run --quiet -p asus-fan-core --example mutate` kills all 13 planted defects (`survived=0`) and updates `verify/ledger.tsv`.
- [ ] `ldd target/release/asusfanctl` shows no GUI, graphics, or OpenSSL libraries.
- [ ] Commit messages are concise and descriptive (e.g., `feat(curves): ...`, `fix(watcher): ...`, `ci,docs: ...`).

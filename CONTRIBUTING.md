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

- `crates/asus-fan-core/` — shared domain logic (`hwmon.rs`, `curves.rs`, `power_mode.rs`, `state.rs`, `event_log.rs`, `controller.rs`, `watcher.rs`, `sensors.rs`, `updater.rs`, `installer.rs`, `command.rs`, `fs_util.rs`, `error.rs`) plus `examples/check_properties.rs` and `examples/mutate.rs`
- `crates/asusfanctl/` — headless CLI, systemd daemon, and pure-Rust installer/uninstaller (`/usr/bin/asusfanctl` on `.deb`/`.rpm`, `/opt/asus-fan-ctl/bin/asusfanctl` symlinked at `/usr/local/bin/asusfanctl` on manual `.tar.gz`; zero graphics/GUI/D-Bus/OpenSSL linkage)
- `crates/asusfangui/` — split-process desktop app (`/usr/bin/asusfangui` on `.deb`/`.rpm`, `/opt/asus-fan-ctl/bin/asusfangui` symlinked at `/usr/local/bin/asusfangui` on manual `.tar.gz`), including the 0%-GPU Host/Tray process (`host.rs`), bounded `16 KiB` JSON-line stdio IPC (`ipc.rs`), two-mode entry (`main.rs`), and on-demand GPUI `0.3` child UI (`app.rs`, `backend.rs`, `views.rs`, `theme.rs`, `widgets.rs`, `settings/` (`mod.rs`, `general_tab.rs`, `curves_tab.rs`, `curve_canvas_view.rs`, `battery_limit.rs`), `settings_store.rs`, `curve_canvas.rs`, `curve_editor.rs`, `logs_model.rs`, `logs_view.rs`, `tray.rs`, `tray_menu.rs`, `tray_model.rs`, `autostart.rs`, `update_modal.rs`, and `update_modal_view.rs`)
- `packaging/deb/` — native Debian/Ubuntu package metadata (`control.in`, `preinst`, `postinst`, `prerm`, `postrm`, `sudoers`)
- `packaging/rpm/` — native RPM spec and sudoers policy (`asus-fan-setting.spec`, `sudoers`)
- `systemd/` — `asus-fan-boot.service`, `asus-fan-wake.service`, and `asus-fan-watch.service` unit files (targeting `/usr/local/bin/asusfanctl`; rewritten to `/usr/bin/asusfanctl` during `.deb`/`.rpm` staging)
- `desktop/` — `asusfangui.desktop.in` template rendered into `/usr/share/applications/asusfangui.desktop` (`.deb`/`.rpm`) or `/usr/local/share/applications/asusfangui.desktop` (manual `.tar.gz`)
- `verify/` — `100x` authentic failure traces (`red/`) and `ledger.tsv`

## Non-Negotiable Design Invariants

Every change must preserve these core constraints:
1. **Headless `asusfanctl` linkage:** `asusfanctl` must never link `vulkan`, `wayland`, `xcb`, `x11`, `xkbcommon`, `fontconfig`, `freetype`, or `libssl` (TLS uses `ureq` with `rustls`).
2. **0%-GPU Host/UI split:** `crates/asusfangui/src/host.rs` must never import or call `gpui` or `gpui_platform` (`! grep -n "gpui" crates/asusfangui/src/host.rs`), keeping the standby tray host GPU-free while `--ui-window` GPUI children exit cleanly on close when `minimize_to_tray` and a tray host are active, communicating solely over bounded `16 KiB` (`MAX_IPC_LINE_BYTES`) JSON-line IPC (`ipc.rs`).
3. **Zero shell scripts or Python dependencies:** `git ls-files '*.sh' '*.py'` must remain empty, with zero `python3`, `bash`, or `curl` invocations in production code or tests (`! grep -rn "python3" crates/`).
4. **Strictly read-only toward system Power Mode:** Never write to `platform_profile`, `throttle_thermal_policy`, or invoke `tuned-adm` / `powerprofilesctl` to mutate power profiles.
5. **Dynamic `hwmon` detection:** Never persist `/sys/class/hwmon/hwmonN` paths statically across runs. Always match `name == "asus_custom_fan_curve"` and handle both `1` (°C) and `1000` (m°C) temperature scales.
6. **Validated atomic JSON state:** Write JSON atomically (temp file + `fsync` + `rename`) under `flock`; never source state from shell scripts.
7. **Immutable `factory_default.json` & strict custom-profile floor:** Normal operations (`setup`, `set-mode`, `sync`, `watch`, `reset`, `save-profile`, `self-update`, upgrades) must never delete or overwrite the captured factory curve backup, and saving `user1`/`user2` curves below the interpolated `Factory Default` floor must be strictly rejected (never silently auto-lifted).
8. **Bounded, non-blocking event logging:** Never log periodic temperature/RPM polls or no-op watcher ticks; never let `events.log` I/O failures abort fan operations; cap `events.log` at `300` entries under `.events.lock`; never write `events.log` or state files when `--dry-run` is active.
9. **Battery-safe GPU polling:** Always check PCI `runtime_status` before calling `nvidia-smi` so a runtime-suspended discrete GPU is never woken up.
10. **Sudoers, packaging, installer & updater security boundaries:** Reject `--state-dir` and strip `ASUS_FAN_*` override env vars when running via `sudo` (`euid == 0` with non-root `SUDO_USER`); honor `ASUS_FAN_TEST_ROOT` only when `euid != 0`; keep `/etc/sudoers.d/asusfanctl` wildcard-free with **18** base commands (`.deb`/`.rpm` and `%asusfan`, no `self-update`) and **19** commands (adding `self-update`) only for manual `.tar.gz` admin groups (`%sudo`/`%wheel`, or validated invoking user); enforce `InstallOrigin` guards (`SystemPackage` refuses `self-update`) and bidirectional `.deb`/`.rpm` vs manual `.tar.gz` conflict guards; preserve `%preun` `$1 -eq 0` guard in `packaging/rpm/asus-fan-setting.spec` so upgrades do not stop `asus-fan-watch.service`; drop privileges via `CommandExt::uid`/`gid` + `libc::setgroups(0, null)` for all `${target_home}` migrations, removals, and cache updates in `installer.rs` (zero root writes, symlink traversal, or `chown` in `$HOME`); enforce HTTPS-only GitHub endpoints (`github.com` / `*.githubusercontent.com`) and SHA-256 verification before in-process extraction + `<extracted>/asusfanctl install --from-updater --payload-dir <extracted>` (note `/tmp` must not be mounted `noexec` for `self-update`).
11. **English-only codebase and docs:** Keep all code, comments, UI text, tests, and documentation in English.

## Required Verification Before Opening a Pull Request

All checks below must pass cleanly (never run tests or `asusfanctl install` against live `/sys/class/hwmon` during automated testing; use `--dry-run` with `--state-dir` or `ASUS_FAN_TEST_ROOT`):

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

# 5. Verify release build linkage, 0%-GPU host isolation, and zero .sh/.py or python3 usage
cargo build --release --workspace
ldd target/release/asusfanctl
test -z "$(git ls-files '*.sh' '*.py')"
! grep -n "gpui" crates/asusfangui/src/host.rs
! grep -rn "python3" crates/

# 6. Verify packaging metadata locally (sudoers, deb maintainer scripts, .deb, .rpm)
PATH="/usr/sbin:/sbin:${PATH}" visudo -cf packaging/deb/sudoers
PATH="/usr/sbin:/sbin:${PATH}" visudo -cf packaging/rpm/sudoers
for s in preinst postinst prerm postrm; do sh -n "packaging/deb/${s}"; done
dpkg-deb --root-owner-group --build <deb-stage-dir> asus-fan-setting_0.10.0_amd64.deb
dpkg-deb --info asus-fan-setting_0.10.0_amd64.deb
dpkg-deb --contents asus-fan-setting_0.10.0_amd64.deb
rpmbuild --define "_topdir <rpm-topdir>" --define "app_version 0.10.0" -bb packaging/rpm/asus-fan-setting.spec
rpm -qp --requires <built-rpm> && rpm -qpl <built-rpm> && rpm -qp --scripts <built-rpm>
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
- [ ] `test -z "$(git ls-files '*.sh' '*.py')"` passes (and zero `gpui` imports in `host.rs`; zero `python3`/`bash`/`curl` in code or tests).
- [ ] Packaging checks (`visudo -cf`, `sh -n`, `dpkg-deb`, `rpmbuild -bb`) pass when packaging metadata or workflows are touched.
- [ ] Commit messages are concise and descriptive (e.g., `feat(curves): ...`, `fix(watcher): ...`, `ci,docs: ...`).

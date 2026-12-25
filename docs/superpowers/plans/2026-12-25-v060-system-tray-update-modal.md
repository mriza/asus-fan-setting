# v0.6.0 System Tray (KDE & GNOME) & 3-Button Check for Updates Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a D-Bus StatusNotifierItem (SNI) + DBusMenu system tray indicator compatible with KDE Plasma and GNOME AppIndicator (with single-instance launch, `--minimized`, minimize-to-tray, and optional autostart) and update the Check for Updates modal to the exact 3-button layout (`[Check Update]`, `[Update Now]`, `[Close]`, with `[Cancel]` while checking).

**Architecture:** `crates/asusfangui` promotes 3 crates already present in `Cargo.lock` (`zbus 5.19.0` with `async-io`, `futures-lite 2.7.0`, `png 0.18.1`) with zero new transitive dependencies or C libraries. Pure state/formatting/conversion logic lives in `tray_model.rs`, `autostart.rs`, `settings_store.rs`, and `update_modal.rs`, while `tray.rs` runs D-Bus SNI + DBusMenu + single-instance ownership on a dedicated `"asusfan-tray"` thread. `main.rs` sets `QuitMode::Explicit`, keeps one persistent `Entity<FanSwitcherApp>` alive across hide/show cycles, and wraps the switcher UI in a thin `MainWindowView`. `asusfanctl` and `/etc/sudoers.d/asusfanctl` (17 fixed entries) remain completely untouched so `v0.5.0 → v0.6.0` updates seamlessly in-app.

**Tech Stack:** Rust (2021 edition), `gpui 0.3.0`, `zbus 5.19.0` (`async-io`), `futures-lite 2.7.0`, `png 0.18.1`, `serde`, `serde_json`, `libc`, Bash (`uninstall.sh`).

**Spec:** [docs/superpowers/specs/2026-12-25-v060-system-tray-update-modal-design.md](../specs/2026-12-25-v060-system-tray-update-modal-design.md)

## Global Constraints

- **Zero new transitive dependencies** in `Cargo.lock` and **zero new native C libraries** (`crates/asusfangui/Cargo.toml` promotes only `zbus = { version = "5", default-features = false, features = ["async-io"] }`, `futures-lite = "2"`, `png = "0.18"`).
- **`asusfanctl` untouched & headless:** zero D-Bus, GUI, graphics, or OpenSSL linkage (verified by `ldd target/release/asusfanctl`); `/etc/sudoers.d/asusfanctl` unchanged at 17 fixed entries.
- **100% English** for all code, comments, UI text, tests, docs, and commit messages.
- **Preserve all security & hardware invariants:** strictly read-only system Power Mode, battery-safe NVIDIA dGPU check, immutable `factory_default.json`, `euid == 0 && non-root SUDO_USER` boundary, HTTPS/GitHub redirect allowlist + SHA-256 verification before `install.sh --from-updater`, zero Python files, tags `v0.3.0`/`v0.4.0`/`v0.5.0` untouched.
- **Lifecycle & UX rules:** never leave an invisible orphan process when no `StatusNotifierWatcher` exists; never allow duplicate tray instances; never start an update without explicit **`[Update Now]`**; always shut down `TrayHandle` (releasing `io.github.mriza.AsusFanSwitcher`) **before** `spawn_detached_self()`.
- **Exact Check for Updates modal button states:**
  - Opening immediately checks GitHub Releases (`Checking`).
  - `Available`: **`[Check Update]`** (enabled), **`[Update Now]`** (enabled), **`[Close]`** (enabled).
  - `UpToDate` / `Ahead` / `Error`: **`[Check Update]`** (enabled), **`[Close]`** (enabled) — no `[Update Now]`.
  - `Checking`: **`[Check Update]`** (disabled), **`[Cancel]`** (enabled).
  - `Updating`: progress card only (non-dismissible).
- **Full local verification suite:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `check_properties`, `mutate` (`survived=0`), `cargo build --release --workspace`, `ldd target/release/asusfanctl`, `bash -n install.sh uninstall.sh`.

## Review Focus

1. **Legacy `v0.5.0` `settings.json` migration:** JSON files lacking `minimize_to_tray` and `start_minimized` must deserialize cleanly with defaults `(true, false)` while preserving `poll_interval_secs` — pinned in Task 1 (`gui_state_tests.rs`).
2. **Closing main window without a tray host (`tray_available == false`):** `should_minimize_on_close` must return `false` so the app quits cleanly rather than stranding an invisible process — pinned in Task 1 (`gui_state_tests.rs`) and wired in Task 4 (`on_window_closed`).
3. **Cancel + quick re-open race during update check:** clicking **`[Cancel]`** while `Checking` and quickly re-opening must never allow an older HTTP check response to overwrite a newer check or reopen a dismissed modal — pinned in Task 2 (`update_modal.rs` transition test) and Task 4 (`update_check_gen: u64` guard).
4. **D-Bus name release on `self-update` restart:** `tray.shutdown()` must drop the `zbus::Connection` and release `io.github.mriza.AsusFanSwitcher` **before** `spawn_detached_self()` runs, so the new `v0.6.0+` binary does not see the old instance and exit `0` — enforced in Task 3 (`TrayHandle::shutdown`) and Task 4 (`RunSelfUpdate` success handler).
5. **Clean autostart removal on uninstall:** `uninstall.sh` must delete `${TARGET_HOME}/.config/autostart/asusfangui.desktop` so login never launches a removed binary — pinned in Task 2 (`packaging_tests.rs`).

---

## File Map

| File | Responsibility |
|---|---|
| `crates/asusfangui/Cargo.toml` | Modify: promote `zbus` (`5`, `async-io`), `futures-lite` (`2`), `png` (`0.18`) |
| `crates/asusfangui/src/tray_model.rs` | Create: `TraySnapshot`, `TrayCommand`, `TrayMenuEntry`, tooltip/menu builders, RGBA→ARGB32 PNG decoder, `should_minimize_on_close` |
| `crates/asusfangui/src/autostart.rs` | Create: XDG autostart path resolution, `.desktop` renderer (`--minimized`), atomic write/remove |
| `crates/asusfangui/src/settings_store.rs` | Modify: add defaulted `minimize_to_tray` (`true`) and `start_minimized` (`false`) to `GuiSettings` |
| `crates/asusfangui/src/update_modal.rs` | Modify: allow re-check (`OpenAndCheck`) from `Available`, keep `ConfirmUpdate` strictly in `Available`, allow `Close` (`[Cancel]`) in `Checking` |
| `uninstall.sh` | Modify: remove `${TARGET_HOME}/.config/autostart/asusfangui.desktop` |
| `crates/asusfangui/src/tray.rs` | Create: D-Bus single-instance (`io.github.mriza.AsusFanSwitcher`), `org.kde.StatusNotifierItem`, `com.canonical.dbusmenu`, `NameOwnerChanged` watcher tracking, 5s `--minimized` startup wait, `TrayHandle` |
| `crates/asusfangui/src/lib.rs` | Modify: export `pub mod autostart; pub mod tray; pub mod tray_model;` |
| `crates/asusfangui/src/main.rs` | Modify: `QuitMode::Explicit`, `--minimized` flag, `start_tray_or_present`, persistent `Entity<FanSwitcherApp>`, `on_window_closed` minimize vs quit |
| `crates/asusfangui/src/app.rs` | Modify: `MainWindowView` wrapper support, tray handle/command pump, 10s watcher-lost grace reopen, auto-open on hidden `SelectMode` error, `update_check_gen`, `tray.shutdown()` before `spawn_detached_self()` |
| `crates/asusfangui/src/views.rs` | Modify: `MainWindowView` `Render`, exact 3-button Check for Updates modal (`[Check Update]`, `[Update Now]`, `[Close]`, and `[Cancel]` while `Checking`) |
| `crates/asusfangui/src/settings_view.rs` | Modify: add `"System Tray & Startup"` card in `General` tab |
| `crates/asus-fan-core/examples/mutate.rs` | Modify: version `0.6.0`, add `tray_model.rs`, `tray.rs`, `autostart.rs` to `GUI_WAIVER_FILES` |
| `Cargo.toml`, `Cargo.lock`, `crates/asusfanctl/tests/cli_tests.rs`, `README.md`, `CHANGELOG.md`, `verify/ledger.tsv` | Modify/Regenerate: bump `0.6.0`, update version test assertions, sync docs and verification ledger |

---

### Task 1: Pure Tray Model, Autostart & Backward-Compatible `GuiSettings`

**Files:**
- Modify: `crates/asusfangui/Cargo.toml`
- Modify: `crates/asusfangui/src/lib.rs`
- Modify: `crates/asusfangui/src/settings_store.rs`
- Create: `crates/asusfangui/src/tray_model.rs`
- Create: `crates/asusfangui/src/autostart.rs`
- Test: `crates/asusfangui/tests/gui_state_tests.rs`

**Interfaces:**
- Consumes: `asus_fan_core::event_log::LogLevel`, `png::Decoder`, `serde`, `serde_json`.
- Produces:
  - `tray_model::{TraySnapshot, TrayCommand, TrayMenuEntry, format_tray_tooltip, build_tray_menu_items, decode_png_to_argb32, should_minimize_on_close}`
  - `autostart::{resolve_autostart_path, render_autostart_desktop, sync_autostart_file}`
  - `settings_store::GuiSettings { version, poll_interval_secs, minimize_to_tray, start_minimized }`

- [ ] **Step 1: Write failing tests in `crates/asusfangui/tests/gui_state_tests.rs`**

- Update existing `GuiSettings` struct literals in `settings_store_default_clamp_and_atomic_roundtrip` to include `minimize_to_tray` and `start_minimized`, plus assert:
  - Legacy `v0.5.0` JSON `{"version":1,"poll_interval_secs":5}` loads with `poll_interval_secs == 5`, `minimize_to_tray == true`, `start_minimized == false`.
  - Round-trip preserves `minimize_to_tray == false, start_minimized == true` with mode `0o644`.
- `tray_model_tooltip_menu_argb32_and_close_guard`:
  - `format_tray_tooltip` covers: initialized active (`"Performance"`, CPU `46°C 4400 RPM`, GPU `39°C 3600 RPM`), sleeping dGPU (`"Sleeping"`), `[WARN]` / `[ERROR]` alert suffix, and uninitialized fallback (`"ASUS Fan Curve Switcher — Not initialized"`).
  - `build_tray_menu_items` returns: disabled header label, separator, all 7 modes (`factory`, `auto`, `quiet`, `balanced`, `performance`, `user1`, `user2`) with `checked: Some(true)` strictly on `snapshot.user_mode`, disabled when `!initialized || busy`, separator, `Open Switcher`, `Settings…`, `Logs…`, `Check for Updates…`, separator, `Quit`.
  - `decode_png_to_argb32` encodes a real 2×1 RGBA PNG fixture (`[R=0x11,G=0x22,B=0x33,A=0x44]`) into big-endian `[0x44,0x11,0x22,0x33,...]` and rejects invalid bytes with `Err`.
  - `should_minimize_on_close`: `(true, true) -> true`, `(true, false) -> false`, `(false, true) -> false`, `(false, false) -> false`.
- `autostart_render_and_atomic_sync_lifecycle`:
  - `render_autostart_desktop` contains `Exec=/home/u/.local/bin/asusfangui --minimized`, `Icon=/home/u/.local/share/icons/hicolor/128x128/apps/asusfangui.png`, `X-GNOME-Autostart-enabled=true`.
  - `sync_autostart_file(path, true, ...)` creates parent dirs and writes mode `0o644`.
  - `sync_autostart_file(path, false, ...)` deletes the file; calling it again when missing returns `Ok(())`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p asusfangui --test gui_state_tests`
Expected: FAIL with missing `tray_model`, `autostart`, and `GuiSettings` fields.

- [ ] **Step 3: Promote cached dependencies in `crates/asusfangui/Cargo.toml` and implement `tray_model.rs`, `autostart.rs`, and `settings_store.rs`**

- In `crates/asusfangui/Cargo.toml`, add:
  - `futures-lite = "2"`
  - `png = "0.18"`
  - `zbus = { version = "5", default-features = false, features = ["async-io"] }`
- Export `pub mod autostart;` and `pub mod tray_model;` in `crates/asusfangui/src/lib.rs`.
- Implement `crates/asusfangui/src/tray_model.rs` (`TraySnapshot`, `TrayCommand` including `WatcherLost` and `WatcherAvailable`, `TrayMenuEntry`, `format_tray_tooltip`, `build_tray_menu_items`, `decode_png_to_argb32`, `should_minimize_on_close`).
  - `decode_png_to_argb32` sets `png::Transformations::EXPAND | png::Transformations::STRIP_16` and handles `Rgb` (alpha `0xff`), `Rgba`, `Grayscale`, and `GrayscaleAlpha`.
- Implement `crates/asusfangui/src/autostart.rs` (`resolve_autostart_path`, `render_autostart_desktop`, `sync_autostart_file` using atomic temp file + `sync_all` + `0o644` + `rename`, ignoring `NotFound` on delete).
- Extend `GuiSettings` in `crates/asusfangui/src/settings_store.rs` with `#[serde(default = "default_minimize_to_tray")] pub minimize_to_tray: bool` (`true`) and `#[serde(default)] pub start_minimized: bool` (`false`).

- [ ] **Step 4: Run checks and verify zero new transitive crates**

Run: `cargo fmt --all -- --check && cargo clippy -p asusfangui --all-targets -- -D warnings && cargo test -p asusfangui --test gui_state_tests && git diff --stat Cargo.lock`
Expected: PASS; `git diff Cargo.lock` adds **zero** new package entries (only dependency edges on `asusfangui`).

- [ ] **Step 5: Commit**

```bash
git add -- crates/asusfangui/Cargo.toml Cargo.lock crates/asusfangui/src/lib.rs crates/asusfangui/src/settings_store.rs crates/asusfangui/src/tray_model.rs crates/asusfangui/src/autostart.rs crates/asusfangui/tests/gui_state_tests.rs
git commit -m "feat(gui): add pure tray model, autostart helper, and tray settings"
```

---

### Task 2: Check for Updates 3-Button State Machine & Uninstaller Autostart Cleanup

**Files:**
- Modify: `crates/asusfangui/src/update_modal.rs`
- Modify: `uninstall.sh`
- Test: `crates/asusfangui/tests/gui_state_tests.rs`
- Test: `crates/asus-fan-core/tests/packaging_tests.rs`

**Interfaces:**
- Consumes: existing `UpdateModalState`, `UpdateEvent`, `UpdateAction`.
- Produces: `UpdateModalState::transition` allowing `OpenAndCheck` from `Available` and `Close` (`[Cancel]`) from `Checking`, plus `uninstall.sh` cleanup of `${TARGET_HOME}/.config/autostart/asusfangui.desktop`.

- [ ] **Step 1: Write failing tests in `gui_state_tests.rs` and `packaging_tests.rs`**

- In `crates/asusfangui/tests/gui_state_tests.rs`:
  - Assert `UpdateModalState::Available { info }.transition(UpdateEvent::OpenAndCheck)` returns `(UpdateModalState::Checking, UpdateAction::CheckLatest)`.
  - Assert `UpdateModalState::Checking.transition(UpdateEvent::Close)` returns `(UpdateModalState::Hidden, UpdateAction::None)` (`[Cancel]`).
  - Assert `UpdateModalState::UpToDate { .. }`, `Ahead { .. }`, and `Error { .. }` ignore `ConfirmUpdate` and transition to `(Checking, CheckLatest)` on `OpenAndCheck`.
  - Assert `UpdateModalState::Updating { .. }` ignores `Close` and `OpenAndCheck`.
- In `crates/asus-fan-core/tests/packaging_tests.rs`:
  - Seed `${user_home}/.config/autostart/asusfangui.desktop` in the uninstall test and assert it is removed after `uninstall.sh` runs.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p asusfangui --test gui_state_tests && cargo test -p asus-fan-core --test packaging_tests`
Expected: FAIL (`Available` ignores `OpenAndCheck`; autostart file survives `uninstall.sh`).

- [ ] **Step 3: Update `update_modal.rs` and `uninstall.sh`**

- In `crates/asusfangui/src/update_modal.rs`: include `Self::Available { .. }` in the `OpenAndCheck` match arm alongside `Hidden | UpToDate | Ahead | Error`.
- In `uninstall.sh`: add `"${TARGET_HOME}/.config/autostart/asusfangui.desktop"` to the user-space `rm -f` list.

- [ ] **Step 4: Run tests and shell syntax check**

Run: `cargo fmt --all -- --check && cargo clippy -p asusfangui --all-targets -- -D warnings && cargo test -p asusfangui --test gui_state_tests && cargo test -p asus-fan-core --test packaging_tests && bash -n uninstall.sh`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -- crates/asusfangui/src/update_modal.rs uninstall.sh crates/asusfangui/tests/gui_state_tests.rs crates/asus-fan-core/tests/packaging_tests.rs
git commit -m "feat(update,uninstall): allow re-check from Available and remove autostart entry on uninstall"
```

---

### Task 3: D-Bus Single-Instance, SNI (`StatusNotifierItem`) & `DBusMenu` Backend (`tray.rs`)

**Files:**
- Create: `crates/asusfangui/src/tray.rs`
- Modify: `crates/asusfangui/src/lib.rs`

**Interfaces:**
- Consumes: Task 1 (`tray_model::*`), `zbus 5.19.0` (`Connection`, `interface`, `object_server::SignalEmitter`, `zvariant::OwnedValue`, `zvariant::ObjectPath`, `MessageStream`), `futures_lite::future::block_on`.
- Produces:
  - `tray::SINGLE_INSTANCE_BUS_NAME: &str = "io.github.mriza.AsusFanSwitcher"`
  - `tray::SINGLE_INSTANCE_OBJECT_PATH: &str = "/io/github/mriza/AsusFanSwitcher"`
  - `tray::TrayHandle` with `is_available(&self) -> bool`, `update_snapshot(&self, snapshot: TraySnapshot)`, `shutdown(&self)` (idempotent)
  - `tray::StartupOutcome { AlreadyRunning, Started { tray: TrayHandle, commands: mpsc::Receiver<TrayCommand>, available_at_start: bool } }`
  - `tray::start_tray_or_present(initial: TraySnapshot, icon_png: Vec<u8>, icon_theme_path: Option<PathBuf>, minimized: bool) -> StartupOutcome`

- [ ] **Step 1: Verify `zbus 5.19.0` macro & `SignalEmitter` signatures in `~/.cargo/registry/src/*/zbus-5.19.0/src/` (read-only check) and create `crates/asusfangui/src/tray.rs`**

Implement cleanly inside `crates/asusfangui/src/tray.rs`:
- Single-instance check: attempt `Connection::session()` and request `SINGLE_INSTANCE_BUS_NAME` with `RequestNameFlags::DoNotQueue` (no replace). If already owned:
  - If `!minimized`, call `Present()` on `(SINGLE_INSTANCE_BUS_NAME, SINGLE_INSTANCE_OBJECT_PATH, SINGLE_INSTANCE_BUS_NAME)` (best-effort, bounded timeout).
  - Return `StartupOutcome::AlreadyRunning`.
- When session D-Bus is unreachable, return `StartupOutcome::Started` with a disconnected/no-op `TrayHandle` (`is_available() == false`, `available_at_start: false`) so the app still launches normally as a window.
- When this instance owns the name, spawn thread `"asusfan-tray"` driving `futures_lite::future::block_on`:
  - Serve 3 objects on the `Connection`:
    1. `/io/github/mriza/AsusFanSwitcher` (`io.github.mriza.AsusFanSwitcher`): `Present()` → sends `TrayCommand::ShowMainWindow`.
    2. `/StatusNotifierItem` (`org.kde.StatusNotifierItem`): `Category="Hardware"`, `Id="asusfangui"`, `Title="ASUS Fan Curve Switcher"`, `Status="Active"`, `WindowId=0u32`, `IconName="asusfangui"`, `IconThemePath`, `IconPixmap` (decoded once via `decode_png_to_argb32`), `Menu="/MenuBar"`, `ItemIsMenu=false`, `ToolTip`, `Activate` / `SecondaryActivate` → `TrayCommand::ToggleMainWindow`, `ContextMenu`, `Scroll`, signals `NewToolTip`, `NewStatus`, `NewIcon`.
    3. `/MenuBar` (`com.canonical.dbusmenu`): `Version=3`, `TextDirection="ltr"`, `Status="normal"`, `IconThemePath`, `GetLayout`, `GetGroupProperties`, `GetProperty`, `Event` (`"clicked"` → sends matching `TrayCommand`), `EventGroup`, `AboutToShow`, `AboutToShowGroup`, signal `LayoutUpdated(revision, 0)`.
  - Check `org.freedesktop.DBus.NameHasOwner("org.kde.StatusNotifierWatcher")`; if owned, call `RegisterStatusNotifierItem("/StatusNotifierItem")` and set `available = true`.
  - When `minimized == true` and watcher not yet owned, poll up to **5s** in **250ms** slices before signaling startup readiness (`available_at_start`).
  - Listen to `org.freedesktop.DBus.NameOwnerChanged` for `arg0 == "org.kde.StatusNotifierWatcher"`:
    - non-empty `new_owner`: re-register `/StatusNotifierItem`, set `available = true`, send `TrayCommand::WatcherAvailable`.
    - empty `new_owner`: set `available = false`, send `TrayCommand::WatcherLost`.
  - Internal event loop processes snapshot updates (emitting `NewToolTip` / `LayoutUpdated` only when tooltip or menu entries changed) and exits cleanly on shutdown signal, explicitly dropping `zbus::Connection` so `SINGLE_INSTANCE_BUS_NAME` is released immediately before `join()` returns.
- Export `pub mod tray;` in `crates/asusfangui/src/lib.rs`.

- [ ] **Step 2: Run formatting, clippy, and unit tests**

Run: `cargo fmt --all -- --check && cargo clippy -p asusfangui --all-targets -- -D warnings && cargo test -p asusfangui`
Expected: PASS with 0 warnings.

- [ ] **Step 3: Commit**

```bash
git add -- crates/asusfangui/src/tray.rs crates/asusfangui/src/lib.rs
git commit -m "feat(gui): implement D-Bus single-instance, StatusNotifierItem, and DBusMenu tray backend"
```

---

### Task 4: Persistent `Entity<FanSwitcherApp>`, `MainWindowView`, Tray Command Pump & 3-Button Update Modal

**Files:**
- Modify: `crates/asusfangui/src/main.rs`
- Modify: `crates/asusfangui/src/app.rs`
- Modify: `crates/asusfangui/src/views.rs`

**Interfaces:**
- Consumes: Task 1 (`tray_model::*`, `settings_store::GuiSettings`), Task 2 (`update_modal::*`), Task 3 (`tray::{StartupOutcome, TrayHandle, start_tray_or_present}`).
- Produces: complete tray-backed window lifecycle and exact 3-button Check for Updates modal.

- [ ] **Step 1: Refactor `FanSwitcherApp` lifecycle and add `MainWindowView` in `app.rs` / `main.rs` / `views.rs`**

In `crates/asusfangui/src/app.rs`:
- Add fields on `FanSwitcherApp`:
  - `pub main_window: Option<WindowHandle<MainWindowView>>`
  - `pub minimize_to_tray: bool`
  - `pub start_minimized: bool`
  - `pub tray: Option<Arc<TrayHandle>>`
  - `quitting: bool`
  - `update_check_gen: u64`
  - `watcher_lost_deadline: Option<Instant>`
- Add `pub fn build_tray_snapshot(&self) -> TraySnapshot` and push `tray.update_snapshot(...)` whenever `PollMessage`, `refresh_status`, `refresh_logs`, or `busy` changes.
- Add `pub fn open_main_window(&mut self, cx: &mut Context<Self>)` (single-instance opener creating `MainWindowView { app: cx.entity(), focus_handle }` with existing `WINDOW_TITLE`, `WINDOW_WIDTH_PX`, `WINDOW_INITIAL_HEIGHT_PX`, `WINDOW_MIN_HEIGHT_PX`, `is_resizable: false`, `app_id: "asusfangui"`).
- Add `pub fn quit_app(&mut self, cx: &mut Context<Self>)` (sets `quitting = true`, closes `main_window` / `settings_window` / `logs_window`, calls `tray.shutdown()`, then `cx.quit()`).
- Add `pub fn set_minimize_to_tray(&mut self, enabled: bool)`, `pub fn set_start_minimized(&mut self, enabled: bool)`, `pub fn tray_available(&self) -> bool`, `pub fn handle_main_window_closed(&mut self, cx: &mut Context<Self>)` (uses `should_minimize_on_close(self.minimize_to_tray, self.tray_available())`; if false or `self.quitting`, calls `quit_app`).
- Poll `mpsc::Receiver<TrayCommand>` in the existing 100–250ms async channel loop:
  - `ShowMainWindow`: `open_main_window` (or activate if open).
  - `ToggleMainWindow`: if open and `tray_available()`, close `main_window`; else `open_main_window`.
  - `OpenSettings` / `OpenLogs`: call existing single-instance openers.
  - `OpenCheckUpdate`: `open_main_window`, then `open_update_check`.
  - `SelectMode(mode)`: if `status.initialized && !busy`, apply via `run_privileged_cmd(&["set-mode", &mode])`; on failure while `main_window.is_none()`, store error in `self.feedback`, refresh logs + tray snapshot, and automatically call `open_main_window`.
  - `WatcherLost`: if `main_window.is_none() && settings_window.is_none() && logs_window.is_none()`, set `watcher_lost_deadline = Some(Instant::now() + Duration::from_secs(10))`.
  - `WatcherAvailable`: clear `watcher_lost_deadline = None`.
  - On each timer tick, if `watcher_lost_deadline.is_some_and(|d| Instant::now() >= d)`: clear deadline, and if `!self.tray_available() && self.main_window.is_none() && self.settings_window.is_none() && self.logs_window.is_none()`, call `open_main_window`.
  - `Quit`: `quit_app`.
- **Update check generation guard & restart handoff:**
  - Increment `self.update_check_gen` on every `UpdateAction::CheckLatest` and on `UpdateEvent::Close` while `Checking`. Ignore `CheckSucceeded`/`CheckFailed` arriving with a mismatched generation (prevents canceled checks from reopening modal or overwriting a newer check).
  - On `self-update` returning `status == "updated"`, call `if let Some(tray) = &self.tray { tray.shutdown(); }` **before** `spawn_detached_self()`.
  - Also export `pub fn installed_gui_path_for_autostart() -> PathBuf` and `pub fn installed_icon_path_for_autostart() -> PathBuf` (or reuse `installed_gui_path` / `installed_icon_path` made `pub(crate)`) for Task 5.

In `crates/asusfangui/src/views.rs`:
- Define `pub struct MainWindowView { pub app: Entity<FanSwitcherApp>, pub focus_handle: FocusHandle }` observing `app` and delegating `Render` to `FanSwitcherApp`.
- Update `render_update_modal` button rows strictly per spec:
  - `Checking`: **`[Check Update]`** (disabled) and **`[Cancel]`** (enabled → `close_update_modal`).
  - `Available`: **`[Check Update]`** (secondary, enabled → `open_update_check`), **`[Update Now]`** (primary, enabled → `confirm_update`), **`[Close]`** (secondary, enabled → `close_update_modal`). Keep version diff, truncated release notes, release URL link, and `RESTART_WARNING_COPY`.
  - `UpToDate` / `Ahead` / `Error`: **`[Check Update]`** (enabled → `open_update_check`) and **`[Close]`** (enabled → `close_update_modal`). No `[Update Now]`.
  - `Updating`: progress card only (no dismiss buttons).

In `crates/asusfangui/src/main.rs`:
- Parse `--minimized` from `std::env::args().skip(1)`.
- Before `application().run(...)`, build initial `TraySnapshot`? Better: inside `application().run(...)`, call `cx.set_quit_mode(QuitMode::Explicit)`, create `Entity<FanSwitcherApp>`, call `start_tray_or_present(...)`:
  - On `StartupOutcome::AlreadyRunning`: call `cx.quit(); return;`.
  - On `StartupOutcome::Started { tray, commands, available_at_start }`: attach `tray` + `commands` pump to `FanSwitcherApp`; if `!(minimized && available_at_start)`, call `open_main_window`.
  - Wire `cx.on_window_closed` to call `handle_main_window_closed` for `main_window`, and clear `settings_window` / `logs_window` on secondary close.

- [ ] **Step 2: Run formatting, clippy, and workspace tests**

Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS with 0 warnings.

- [ ] **Step 3: Commit**

```bash
git add -- crates/asusfangui/src/main.rs crates/asusfangui/src/app.rs crates/asusfangui/src/views.rs
git commit -m "feat(gui): wire persistent tray lifecycle, MainWindowView, and 3-button update modal"
```

---

### Task 5: `Settings → General` "System Tray & Startup" Card (`settings_view.rs`)

**Files:**
- Modify: `crates/asusfangui/src/settings_view.rs`

**Interfaces:**
- Consumes: Task 1 (`autostart::{resolve_autostart_path, sync_autostart_file}`, `settings_store::{GuiSettings, save_settings}`), Task 4 (`FanSwitcherApp::{minimize_to_tray, start_minimized, tray_available, set_minimize_to_tray, set_start_minimized}`, `installed_gui_path` / `installed_icon_path`).
- Produces: complete `"System Tray & Startup"` card in `Settings → General`.

- [ ] **Step 1: Add `"System Tray & Startup"` card in `render_general_tab`**

Place between `"Background Watcher Service (read-only)"` and `"File Locations (read-only)"`:
- Read-only status row: `System tray host` pill (`Connected` green if `app.tray_available()`, `Unavailable` amber otherwise).
- Toggle button/checkbox row: **`Minimize to system tray when closing`** (updates `app.set_minimize_to_tray`, persists full `GuiSettings` via `save_settings`, shows inline status/error).
- Toggle button/checkbox row: **`Start minimized in system tray on login`** (updates `app.set_start_minimized`, persists `GuiSettings`, calls `sync_autostart_file` using `resolve_autostart_path()`, installed GUI binary path or `std::env::current_exe()`, and icon path, showing inline status/error).
- Ensure `apply_poll_interval` preserves the current `minimize_to_tray` and `start_minimized` fields instead of resetting them to defaults!

- [ ] **Step 2: Run formatting, clippy, and workspace tests**

Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS with 0 warnings.

- [ ] **Step 3: Commit**

```bash
git add -- crates/asusfangui/src/settings_view.rs
git commit -m "feat(gui): add System Tray & Startup card in Settings General tab"
```

---

### Task 6: `100x` Verification, Mutation Coverage, Version Bump `0.6.0` & Docs Sync

**Files:**
- Modify: `crates/asus-fan-core/examples/mutate.rs`
- Modify: `Cargo.toml`
- Modify: `Cargo.lock`
- Modify: `crates/asusfanctl/tests/cli_tests.rs`
- Modify: `README.md`
- Modify: `CHANGELOG.md`
- Regenerate: `verify/ledger.tsv`

**Interfaces:**
- Consumes: all changes from Tasks 1–5.
- Produces: verified `v0.6.0` release candidate ready for manual KDE Plasma testing and tagging.

- [ ] **Step 1: Update `mutate.rs`, bump workspace to `0.6.0`, update version test assertions, and sync docs**

- In `crates/asus-fan-core/examples/mutate.rs`:
  - Bump `TEMP_WORKSPACE_CARGO_TOML` version from `"0.5.0"` to `"0.6.0"`.
  - Add `"crates/asusfangui/src/autostart.rs"`, `"crates/asusfangui/src/tray.rs"`, and `"crates/asusfangui/src/tray_model.rs"` to `GUI_WAIVER_FILES` (keep sorted).
- In `Cargo.toml`: bump `[workspace.package] version = "0.6.0"`.
- In `crates/asusfanctl/tests/cli_tests.rs`: update the `0.5.0` CLI version assertions to `0.6.0`.
- In `README.md` and `CHANGELOG.md`: document the KDE/GNOME System Tray indicator, `--minimized`, single-instance behavior, optional autostart toggle, `uninstall.sh` autostart cleanup, and the 3-button Check for Updates modal (`[Check Update]`, `[Update Now]`, `[Close]`, `[Cancel]` while checking).

- [ ] **Step 2: Run the full local verification gate**

Run:
```bash
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && cargo run --release -p asus-fan-core --example check_properties && cargo run --release -p asus-fan-core --example mutate && cargo build --release --workspace && ldd target/release/asusfanctl && bash -n install.sh uninstall.sh
```
Expected:
- `fmt`: 0 diffs
- `clippy`: 0 warnings
- `test`: all workspace tests pass
- `check_properties`: 6/6 PASS
- `mutate`: `killed=13, survived=0`
- `ldd target/release/asusfanctl`: zero D-Bus, GUI, graphics, or OpenSSL linkage
- `bash -n`: exit 0

- [ ] **Step 3: Commit release prep and refreshed ledger**

```bash
git add -- Cargo.toml Cargo.lock README.md CHANGELOG.md crates/asus-fan-core/examples/mutate.rs crates/asusfanctl/tests/cli_tests.rs verify/ledger.tsv
git commit -m "chore(release): bump v0.6.0, update GUI waivers, and sync docs"
```

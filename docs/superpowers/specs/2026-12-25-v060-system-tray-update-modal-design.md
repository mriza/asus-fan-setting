# v0.6.0 Design Specification — System Tray Indicator (KDE & GNOME) and 3-Button Check for Updates Modal

- **Status:** Draft (pending user approval)
- **Target Release:** `v0.6.0` (Stage 2 of 2: follows `v0.5.0` interactive curve canvas)
- **Date:** 2026-12-25
- **New Transitive Dependencies:** **None** (`Cargo.lock` gains zero new crates and zero new native C libraries). `crates/asusfangui/Cargo.toml` promotes 3 crates already present in `Cargo.lock`:
  - `zbus = { version = "5", default-features = false, features = ["async-io"] }` (`5.19.0`, already used transitively by `gpui_platform_linux`)
  - `futures-lite = "2"` (`2.7.0`, already in `Cargo.lock`)
  - `png = "0.18"` (`0.18.1`, already in `Cargo.lock`)
- **`asusfanctl` Impact:** **None** (stays strictly headless with zero D-Bus, graphics, GUI, or OpenSSL linkage; `/etc/sudoers.d/asusfanctl` stays unchanged at 17 fixed entries).

---

## 1. Intent & Why

After publishing and manually verifying `v0.5.0` (interactive ROG-Control-Center-style curve canvas, draft-only JSON export/import, local log timestamps, Copy/Clear Logs, and read-only `asus-fan-watch.service` status), the user requested Stage 2:

1. A native **System Tray indicator** using D-Bus **StatusNotifierItem (SNI) + DBusMenu** that works natively on **KDE Plasma** and stays compatible with **GNOME** (via AppIndicator/KStatusNotifierItem), with single-instance behavior, optional minimize-to-tray on close, and optional start-minimized autostart.
2. A clear **3-button Check for Updates modal** where opening the modal only checks for updates and displays **`[Check Update]`**, **`[Update Now]`** (only when an update is available), and **`[Close]`**.

Keeping the tray directly inside `asusfangui` ensures the user can test upgrading directly from **`v0.5.0 → v0.6.0`** via the existing in-app updater (`install.sh --from-updater`) with zero changes to the 2-binary layout, systemd services, or sudoers allowlist.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **KDE & GNOME Compatible System Tray:** Implement `org.kde.StatusNotifierItem` (`/StatusNotifierItem`) and `com.canonical.dbusmenu` (`/MenuBar`) inside `asusfangui` via `zbus 5` (`async-io`), with automatic re-registration when `org.kde.StatusNotifierWatcher` restarts (e.g., `plasmashell` or GNOME Shell restart).
2. **Single-Instance & `--minimized` Launch:** Claim session D-Bus name `io.github.mriza.AsusFanSwitcher`. Launching a second instance without `--minimized` asks the running instance to `Present()` its main window and exits `0`; launching with `--minimized` exits `0` quietly if already running, or skips opening the main window on startup **only** when a tray host is available.
3. **Rich Tray Tooltip & Quick-Switch Menu:**
   - Left-click toggles the main switcher window (show/hide).
   - Tooltip shows active profile, CPU/GPU temperatures, RPMs, and any latest alert severity.
   - Right-click context menu shows read-only status summary, quick mode switches (`Factory Default`, `Auto`, `Quiet`, `Balanced`, `Performance`, `User 1`, `User 2` with checkmark on active mode), `Open Switcher`, `Settings…`, `Logs…`, `Check for Updates…`, and `Quit`.
4. **Minimize-to-Tray & Optional Autostart:**
   - Add backward-compatible `minimize_to_tray: bool` (default `true`) and `start_minimized: bool` (default `false`) to `GuiSettings` (`settings.json`).
   - Expose a **"System Tray & Startup"** card in `Settings → General` with a read-only tray connection pill (`Connected` / `Unavailable`) and toggles for both preferences (toggling autostart atomically writes/removes `~/.config/autostart/asusfangui.desktop`).
5. **Check for Updates 3-Button Modal:**
   - Opening the modal checks GitHub Releases and never starts downloading/installing automatically.
   - In `Available` state, render **3 buttons**: **`[Check Update]`**, **`[Update Now]`**, and **`[Close]`**.
   - In `UpToDate`, `Ahead`, and `Error` states, render **2 buttons**: **`[Check Update]`** and **`[Close]`** (no `[Update Now]`).
   - In `Checking` state, disable `[Check Update]` and rename `[Close]` to **`[Cancel]`** (enabled, dismisses the modal and discards the in-flight check response).
6. **Clean Uninstall:** Remove `${TARGET_HOME}/.config/autostart/asusfangui.desktop` in `uninstall.sh`.

### Non-Goals
- Adding a 3rd binary (e.g., `asusfantray`) or changing `asusfanctl` / `systemd/` / `install.sh` sudoers rules.
- Supporting legacy XEmbed system trays (X11-only tray icons).
- Changing `asusfangui` curves, logs, or settings storage formats beyond the two defaulted `GuiSettings` fields.
- Modifying existing Git tags `v0.3.0`, `v0.4.0`, or `v0.5.0`.

### Anti-Goals (Must Never Happen)
- **Never** leave an invisible orphan process running with no window when no `StatusNotifierWatcher` is available (always fall back to showing the main window and quitting on close).
- **Never** allow duplicate tray icons from multiple `asusfangui` launches.
- **Never** hold the D-Bus single-instance name across `spawn_detached_self()` during in-app update restart (shut down `TrayHandle` cleanly **before** spawning the new binary).
- **Never** automatically download or execute `self-update` simply by opening the Check for Updates modal — only explicit **`[Update Now]`** triggers `self-update`.
- **Never** link `zbus`, `png`, GUI, graphics, or OpenSSL libraries into `asusfanctl`.
- **Never** leave `~/.config/autostart/asusfangui.desktop` behind after running `uninstall.sh`.

---

## 3. Approaches Considered

| Decision | Chosen | Rejected & Why |
|---|---|---|
| Tray integration | In-process `zbus 5` (`StatusNotifierItem` + `DBusMenu`) in `asusfangui` | **Separate `asusfantray` binary:** breaks the 2-binary architecture and complicates in-app `v0.5.0 → v0.6.0` updates. **External `ksni` / `tray-icon` crate:** introduces new crates/dependencies when `zbus 5.19.0`, `futures-lite 2.7.0`, and `png 0.18.1` are already in `Cargo.lock`. |
| Window hide/show lifecycle | Persistent `Entity<FanSwitcherApp>` + close/reopen thin `MainWindowView` wrapper | **OS window hide (`unmap`):** zero-cost idle is harder to coordinate across Wayland/X11 in `gpui 0.3.0`, and closing/reopening `MainWindowView` reuses the exact pattern already proven by `SettingsView` and `LogsView` while eliminating GPU redraws when hidden. |
| PNG icon decoding for `IconPixmap` | Promote existing `png 0.18.1` crate from `Cargo.lock` | **Adding `image` crate back:** heavier dependency surface than decoding a single embedded 128×128 RGBA PNG. |
| Check for Updates modal actions | `[Check Update]` + conditional `[Update Now]` (only when `Available`) + `[Close]` | Keeping separate `Retry` / `Cancel` / `Update & Restart` button labels — user explicitly requested unified `[Check Update]`, `[Update Now]`, and `[Close]`. |

---

## 4. Detailed Design Specification

### 4.1 Single-Instance D-Bus Service & `--minimized` Flag
- **Bus coordinates:**
  - Well-known name: `io.github.mriza.AsusFanSwitcher`
  - Object path: `/io/github/mriza/AsusFanSwitcher`
  - Interface: `io.github.mriza.AsusFanSwitcher`
  - Method: `Present()` (no args, no return) — sends `TrayCommand::ShowMainWindow` to the GPUI loop.
- **CLI flag:** Parse `--minimized` in `asusfangui/src/main.rs` (simple argument scan — no new `clap` dependency in `asusfangui`).
- **Startup flow:**
  1. Attempt to connect to the session D-Bus and request `io.github.mriza.AsusFanSwitcher` (`DoNotQueue` / replace disabled).
  2. If **another instance already owns** `io.github.mriza.AsusFanSwitcher`:
     - If `!minimized`, call `Present()` on the existing instance (best-effort, short timeout).
     - Exit `0` cleanly without opening any window or registering a tray icon.
  3. If **this instance owns** the name (or if session D-Bus itself is unreachable):
     - Start the tray service on the dedicated `asusfan-tray` thread (if D-Bus is reachable), register `/StatusNotifierItem` with `org.kde.StatusNotifierWatcher` if present, and set `tray_available`.
     - If `--minimized` is passed and D-Bus is reachable but `org.kde.StatusNotifierWatcher` is not yet registered at login, wait up to **5 seconds** (polling every 250 ms) for the watcher before deciding *(builder-check call: prevents autostart racing `plasmashell` / GNOME Shell AppIndicator without delaying normal launches)*.
     - If `minimized && tray_available`, do **not** open the main window on startup.
     - Otherwise, open `MainWindowView` immediately (ensuring no invisible orphan process when no tray host exists; never auto-hide a fallback window once opened).
- **Restart handoff during `self-update`:**
  - Before calling `spawn_detached_self()`, invoke `tray.shutdown()` so the D-Bus connection drops and `io.github.mriza.AsusFanSwitcher` is released **before** the new `asusfangui` process starts and tries to claim it.

### 4.2 Pure Models & Preferences

#### `crates/asusfangui/src/tray_model.rs` (pure, zero D-Bus/GPUI imports)
- `TraySnapshot`:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct TraySnapshot {
      pub initialized: bool,
      pub user_mode: Option<String>,
      pub effective_profile: Option<String>,
      pub system_power_mode: String,
      pub cpu_temp_c: Option<i32>,     // rounded °C for concise tooltip/menu
      pub cpu_rpm: Option<i32>,
      pub gpu_label: String,           // e.g. "39°C" or "Sleeping"
      pub gpu_rpm: Option<i32>,
      pub alert_level: Option<LogLevel>,
      pub busy: bool,
  }
  ```
- `TrayCommand`:
  - `ToggleMainWindow`
  - `ShowMainWindow`
  - `OpenSettings`
  - `OpenLogs`
  - `OpenCheckUpdate`
  - `SelectMode(String)`
  - `Quit`
- `TrayMenuEntry`:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum TrayMenuEntry {
      Label { id: i32, text: String },
      Separator { id: i32 },
      Action { id: i32, text: String, enabled: bool, checked: Option<bool>, command: TrayCommand },
  }
  ```
- Fixed menu IDs:
  - Header status line (`Label`, disabled)
  - Separator
  - Mode quick-switch items (`factory`, `auto`, `quiet`, `balanced`, `performance`, `user1`, `user2`): `checked: Some(active)` where `active` matches `snapshot.user_mode.as_deref()`; `enabled: snapshot.initialized && !snapshot.busy`.
  - Separator
  - `Open Switcher` → `ShowMainWindow`
  - `Settings…` → `OpenSettings`
  - `Logs…` → `OpenLogs`
  - `Check for Updates…` → `OpenCheckUpdate`
  - Separator
  - `Quit` → `Quit`
- Helpers:
  - `pub fn format_tray_tooltip(snapshot: &TraySnapshot) -> String` (concise single-line summary, e.g., `ASUS Fan — Performance | CPU 46°C 4400 RPM · GPU 39°C 3600 RPM`, plus ` [WARN]` / ` [ERROR]` when `alert_level` is set; safe fallback when uninitialized: `ASUS Fan Curve Switcher — Not initialized`).
  - `pub fn build_tray_menu_items(snapshot: &TraySnapshot) -> Vec<TrayMenuEntry>`.
  - `pub fn decode_png_to_argb32(png_bytes: &[u8]) -> Result<(i32, i32, Vec<u8>), String>` (decodes RGBA/RGB/grayscale PNG via `png 0.18` into big-endian `(A, R, G, B)` byte vector required by SNI `IconPixmap`).
  - `pub fn should_minimize_on_close(minimize_to_tray: bool, tray_available: bool) -> bool` (`minimize_to_tray && tray_available`).

#### `crates/asusfangui/src/autostart.rs` (pure path/render + atomic file sync)
- `pub fn resolve_autostart_path() -> Option<PathBuf>`: `$XDG_CONFIG_HOME/autostart/asusfangui.desktop` (if absolute and non-empty), else `$HOME/.config/autostart/asusfangui.desktop`.
- `pub fn render_autostart_desktop(exec_path: &Path, icon_path: &Path) -> String`:
  ```ini
  [Desktop Entry]
  Type=Application
  Name=ASUS Fan Curve Switcher
  Comment=Start ASUS Fan Curve Switcher minimized in the system tray
  Exec=<exec_path> --minimized
  Icon=<icon_path>
  Terminal=false
  Categories=System;Utility;
  StartupNotify=false
  X-GNOME-Autostart-enabled=true
  ```
- `pub fn sync_autostart_file(path: &Path, enabled: bool, exec_path: &Path, icon_path: &Path) -> io::Result<()>`:
  - When `enabled == true`: creates parent directory, atomically writes `0o644` file via temp file + `sync_all` + `rename` (reusing or mirroring `settings_store.rs` pattern).
  - When `enabled == false`: removes `path`, ignoring `io::ErrorKind::NotFound`.

#### `crates/asusfangui/src/settings_store.rs`
- Extend `GuiSettings` with backward-compatible defaulted fields so `v0.5.0` `settings.json` files deserialize seamlessly:
  ```rust
  #[serde(default = "default_minimize_to_tray")]
  pub minimize_to_tray: bool, // default: true
  #[serde(default)]
  pub start_minimized: bool,  // default: false
  ```
- Keep `load_settings` fallback behavior and `save_settings` atomic `0o644` writes intact.

### 4.3 D-Bus SNI & DBusMenu Service (`crates/asusfangui/src/tray.rs`)
- Runs on a dedicated thread named `"asusfan-tray"` driving `futures_lite::future::block_on`.
- Uses `zbus::Connection::session()` (no Tokio runtime — strictly `async-io` feature).
- **Interfaces served:**
  1. `/io/github/mriza/AsusFanSwitcher` — `io.github.mriza.AsusFanSwitcher`:
     - `Present()` → sends `TrayCommand::ShowMainWindow`.
  2. `/StatusNotifierItem` — `org.kde.StatusNotifierItem`:
     - Properties:
       - `Category`: `"Hardware"`
       - `Id`: `"asusfangui"`
       - `Title`: `"ASUS Fan Curve Switcher"`
       - `Status`: `"Active"`
       - `WindowId`: `0u32`
       - `IconName`: `"asusfangui"`
       - `IconThemePath`: `~/.local/share/icons/hicolor/128x128/apps` (when directory exists, else `""`)
       - `IconPixmap`: `Vec<(i32, i32, Vec<u8>)>` decoded once at startup from `load_app_icon_bytes()` via `decode_png_to_argb32` (guarantees crisp icon on GNOME AppIndicator and KDE even when running an uninstalled release build!)
       - `Menu`: `ObjectPath("/MenuBar")`
       - `ItemIsMenu`: `false` (left-click invokes `Activate`, right-click opens DBusMenu)
       - `ToolTip`: `(String, Vec<(i32, i32, Vec<u8>)>, String, String)` (`("", vec![], "ASUS Fan Curve Switcher", formatted_tooltip)`)
     - Methods:
       - `Activate(_x: i32, _y: i32)` → sends `TrayCommand::ToggleMainWindow`
       - `SecondaryActivate(_x: i32, _y: i32)` → sends `TrayCommand::ToggleMainWindow`
       - `ContextMenu(_x: i32, _y: i32)` → no-op (hosts using DBusMenu read `/MenuBar`)
       - `Scroll(_delta: i32, _orientation: &str)` → no-op
     - Signals: `NewToolTip()`, `NewStatus(status: &str)`, `NewIcon()`
  3. `/MenuBar` — `com.canonical.dbusmenu`:
     - Properties: `Version: u32 = 3`, `TextDirection: &str = "ltr"`, `Status: &str = "normal"`, `IconThemePath: Vec<String>`
     - Methods:
       - `GetLayout(parent_id: i32, recursion_depth: i32, property_names: Vec<String>) -> (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>))`
       - `GetGroupProperties(ids: Vec<i32>, property_names: Vec<String>) -> Vec<(i32, HashMap<String, OwnedValue>)>`
       - `GetProperty(id: i32, name: &str) -> OwnedValue`
       - `Event(id: i32, event_id: &str, data: OwnedValue, timestamp: u32)` (on `"clicked"`, resolves `TrayCommand` for `id` and sends it on command channel)
       - `EventGroup(events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32>`
       - `AboutToShow(id: i32) -> bool` (returns `true` if layout revision changed, else `false`)
       - `AboutToShowGroup(ids: Vec<i32>) -> (Vec<i32>, Vec<i32>)`
     - Signal: `LayoutUpdated(revision: u32, parent: i32)`
- **Watcher registration & resilience:**
  - Queries `org.freedesktop.DBus.NameHasOwner("org.kde.StatusNotifierWatcher")`. If owned, calls `org.kde.StatusNotifierWatcher.RegisterStatusNotifierItem("/StatusNotifierItem")` and sets `tray_available = true` (atomic bool).
  - Subscribes to `org.freedesktop.DBus.NameOwnerChanged` filtered for `arg0 == "org.kde.StatusNotifierWatcher"`:
    - When `new_owner` becomes non-empty (watcher starts or restarts after `plasmashell` / GNOME Shell reload): re-registers `/StatusNotifierItem` and sets `tray_available = true`.
    - When `new_owner` becomes empty: sets `tray_available = false` so closing the main window quits cleanly. If zero windows (`main_window`, `settings_window`, `logs_window`) are open when the watcher vanishes, start a **10-second grace timer**; if the watcher has not returned when it expires, automatically reopen `MainWindowView` *(builder-check call: survives `plasmashell --replace` / GNOME Shell restarts without flashing while guaranteeing no permanent invisible orphan process)*. Cancel the grace timer immediately if the watcher re-registers.
- **Public handle:**
  - `TrayHandle`:
    - `pub fn is_available(&self) -> bool`
    - `pub fn update_snapshot(&self, snapshot: TraySnapshot)` (triggers `NewToolTip` + `LayoutUpdated` only when tooltip/menu state actually changes, avoiding D-Bus spam on identical ticks)
    - `pub fn shutdown(&mut self)` (signals tray thread to exit, drops `zbus::Connection` cleanly releasing bus name, joins thread with bounded wait)
  - Note: `Drop for TrayHandle` calls `shutdown()` best-effort.

### 4.4 Window Lifecycle & `MainWindowView` Refactor (`main.rs`, `app.rs`, `views.rs`, `settings_view.rs`)
- **Persistent state entity & GPUI quit mode:**
  - Call `cx.set_quit_mode(QuitMode::Explicit)` at startup inside `application().run(...)` *(builder-check note: `gpui 0.3.0` defaults to `QuitMode::LastWindowClosed` on Linux, which would otherwise terminate the process when hiding the main window to the tray)*.
  - `Entity<FanSwitcherApp>` is created once at startup inside `application().run(...)` and retained for the entire lifetime of the process (even when zero windows are open).
  - A thin `pub struct MainWindowView { app: Entity<FanSwitcherApp>, focus_handle: FocusHandle }` implements `Render` (observing `app`) and delegates rendering to `FanSwitcherApp`.
  - `FanSwitcherApp` stores `pub main_window: Option<WindowHandle<MainWindowView>>`, `pub minimize_to_tray: bool`, `pub start_minimized: bool`, `pub tray: Option<Arc<Mutex<TrayHandle>>>` (or `Arc<TrayHandle>` using internal mutex/channel for lock-free snapshot updates and explicit shutdown).
- **Tray command pump:**
  - `FanSwitcherApp` polls the `mpsc::Receiver<TrayCommand>` inside the existing async task timer (reusing the same 100–250ms loop already driving `PollMessage` — zero busy-waiting).
  - Command dispatch:
    - `ShowMainWindow`: if `main_window` is open, activate it; else open `MainWindowView` centered and activate.
    - `ToggleMainWindow`: if `main_window` is open, close/hide it (only when `tray_available`); else open & activate it.
    - `OpenSettings` / `OpenLogs`: reuse existing single-instance openers (`open_settings_window` / `open_logs_window`).
    - `OpenCheckUpdate`: ensure `MainWindowView` is visible/activated, then invoke `open_check_update_modal`.
    - `SelectMode(mode)`: if `status.initialized && !busy`, run `apply_mode(&mode)` via `run_privileged_cmd(&["set-mode", &mode])`, refresh status + tray snapshot, and sync `mode_choice`/`manual_profile`. On failure while `main_window` is hidden, record the error in `self.feedback`, refresh logs + tray tooltip, and automatically open/activate `MainWindowView` so the user sees the error immediately *(builder-check call: avoids silent failures without adding an `org.freedesktop.Notifications` dependency)*.
    - `Quit`: close `main_window`, `settings_window`, `logs_window`, call `tray.shutdown()`, and call `cx.quit()`.
- **Close behavior (`Close`, `Escape`, WM `X`):**
  - Inside `cx.on_window_closed`:
    - When `main_window_id` closes:
      - Clear `main_window = None`.
      - If `should_minimize_on_close(app.minimize_to_tray, tray_available)` and `!quitting`: keep running in the tray (secondary windows `Settings`/`Logs` may stay open or be left independent).
      - Else: close secondary windows, call `tray.shutdown()`, and call `cx.quit()`.
- **Telemetry → Tray sync:**
  - Whenever `FanSwitcherApp` processes a `PollMessage`, `refresh_status`, or `refresh_logs`, it builds a fresh `TraySnapshot` and sends it to `tray.update_snapshot(...)`.
- **`Settings → General` additions:**
  - Add a **"System Tray & Startup"** card between `Background Watcher Service (read-only)` and `File Locations (read-only)`:
    - Status row: `System tray host` pill (`Connected` green if `tray_available`, `Unavailable` amber otherwise).
    - Checkbox/toggle row: **"Minimize to system tray when closing"** (default ON; saves `settings.json` immediately).
    - Checkbox/toggle row: **"Start minimized in system tray on login"** (default OFF; saves `settings.json` and calls `sync_autostart_file(...)`, showing inline save status or error).

### 4.5 Check for Updates 3-Button Modal (`update_modal.rs`, `views.rs`, `app.rs`)
- **State machine update (`update_modal.rs`):**
  - Allow `UpdateEvent::OpenAndCheck` from `Hidden | UpToDate { .. } | Ahead { .. } | Available { .. } | Error { .. }` → `(Self::Checking, UpdateAction::CheckLatest)`. (No duplicate event needed, or add explicit `ReCheck` alias if clearer — builder's choice; `OpenAndCheck` covers it cleanly.)
  - Ensure `ConfirmUpdate` is accepted **only** from `Self::Available { .. }` → `(Self::Updating { .. }, UpdateAction::RunSelfUpdate(vec!["self-update"]))`.
  - Keep `UpdateModalState::Updating` non-dismissible on `Close`.
- **Modal button layout (`views.rs`):**
  - **`Available` (3 buttons, right-aligned):**
    1. `[Check Update]` (`button_secondary("btn-update-check", "Check Update", true)` → triggers `OpenAndCheck`)
    2. `[Update Now]` (`button_primary("btn-update-confirm", "Update Now", true)` → triggers `confirm_update`)
    3. `[Close]` (`button_secondary("btn-update-close", "Close", true)` → closes modal)
    - Modal body continues showing version comparison (`vX → vY`), truncated release notes, clickable release URL link, and `RESTART_WARNING_COPY`.
  - **`UpToDate` / `Ahead` / `Error` (2 buttons):** `[Check Update]` and `[Close]` (no `[Update Now]`).
  - **`Checking` (2 buttons):** `[Check Update]` (disabled) and `[Cancel]` (enabled — dismisses the modal and invalidates the in-flight check generation so late responses never reopen the modal).
  - **`Updating`:** progress card with no dismiss buttons; before calling `spawn_detached_self()`, `app.rs` calls `tray.shutdown()` so the restarted `v0.6.0+` binary cleanly claims `io.github.mriza.AsusFanSwitcher`.

### 4.6 Uninstaller Cleanup (`uninstall.sh`)
- In `uninstall.sh`, add `"${TARGET_HOME}/.config/autostart/asusfangui.desktop"` to the user artifact `rm -f` list.
- Update `crates/asus-fan-core/tests/packaging_tests.rs` to seed and assert removal of `.config/autostart/asusfangui.desktop`.

---

## 5. Verification Strategy

Follow TDD and `100x` verification gates with local `rustfmt 1.11.0` and `clippy 0.1.100`:

1. **Unit & Integration Tests:**
   - `tray_model` tests: tooltip formatting (normal, sleeping dGPU, warn/error badge, uninitialized), menu item generation (active checkmark, disabled when uninitialized/busy, all 7 modes + utility items + Quit), `decode_png_to_argb32` (RGBA pixel byte order `[A,R,G,B]`, invalid PNG rejection), `should_minimize_on_close` truth table.
   - `autostart` tests: rendered `.desktop` contents (`Exec=... --minimized`, `Icon=...`), atomic write (`0o644`) + remove + idempotent remove when missing.
   - `settings_store` tests: loading legacy `v0.5.0` JSON lacking `minimize_to_tray` / `start_minimized` defaults cleanly to `(true, false)`; round-trip preserves explicit `(false, true)`.
   - `update_modal` tests: opening only dispatches `CheckLatest`; `Available` allows re-check (`OpenAndCheck` → `Checking`), `ConfirmUpdate` → `Updating`; `UpToDate`/`Ahead`/`Error` ignore `ConfirmUpdate` and allow re-check.
   - `packaging_tests`: `uninstall.sh` removes `${TARGET_HOME}/.config/autostart/asusfangui.desktop`.
2. **Mutation & Property Verification:**
   - Update `crates/asus-fan-core/examples/mutate.rs`: bump `TEMP_WORKSPACE_CARGO_TOML` to `"0.6.0"`, add `crates/asusfangui/src/tray_model.rs`, `crates/asusfangui/src/tray.rs`, and `crates/asusfangui/src/autostart.rs` to `GUI_WAIVER_FILES`, regenerate `verify/ledger.tsv`, prove `survived=0`.
   - Run `check_properties`.
3. **Full Local Gate:**
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
   - `cargo run --release -p asus-fan-core --example check_properties`
   - `cargo run --release -p asus-fan-core --example mutate`
   - `cargo build --release --workspace`
   - Confirm `ldd target/release/asusfanctl` has zero GUI, graphics, D-Bus, or OpenSSL linkage.
   - `bash -n install.sh uninstall.sh`
4. **Manual Verification (before tagging `v0.6.0`):**
   - Test KDE Plasma tray left-click toggle, tooltip, right-click quick mode switch, close-to-tray, `Quit`, single-instance re-open, `--minimized`, autostart toggle, and 3-button Check for Updates modal.
   - After publishing `v0.6.0`, test in-app `v0.5.0 → v0.6.0` update directly from the running `v0.5.0` app as planned by the user.

---

## 6. What Is Left to the Builder

The builder may decide freely without changing this design:
- Exact visual styling/ordering of the two toggle rows inside `Settings → General` → `"System Tray & Startup"`.
- Whether `tray.rs` sends `TrayCommand` via `std::sync::mpsc::Sender` or an async channel polled by `FanSwitcherApp`.
- Exact `IconPixmap` size handling (128×128 embedded PNG directly, or reusing `~/.local/share/icons/hicolor/128x128/apps/asusfangui.png` via `load_app_icon_bytes()`).
- Exact `zbus 5.19.0` interface macro details (`#[zbus::interface]` + `SignalEmitter`) and `DBusMenu` property serialization types, as long as KDE Plasma (`plasmashell`) and GNOME AppIndicator render and invoke every item cleanly.
- Workspace version bump (`0.5.0` → `0.6.0`), `README.md`, and `CHANGELOG.md` updates in the final implementation task.

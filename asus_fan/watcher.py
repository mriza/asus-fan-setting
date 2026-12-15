"""Event-driven Power Mode and kernel hwmon drift watcher."""

from __future__ import annotations

import shutil
import signal
import subprocess
import sys
import threading
import time
from typing import Callable, Iterable, Sequence

from . import AsusFanError
from .controller import FanController
from .hwmon import read_enable
from .power_mode import resolve_target_profile

_DEFAULT_DBUS_COMMANDS: tuple[list[str], ...] = (
    [
        "gdbus",
        "monitor",
        "--system",
        "--dest",
        "org.freedesktop.UPower.PowerProfiles",
        "--object-path",
        "/org/freedesktop/UPower/PowerProfiles",
    ],
    [
        "gdbus",
        "monitor",
        "--system",
        "--dest",
        "net.hadess.PowerProfiles",
        "--object-path",
        "/net/hadess/PowerProfiles",
    ],
)


class FanWatcher:
    """Monitors D-Bus PowerProfiles signals and sysfs platform-profile/hwmon drift."""

    def __init__(
        self,
        controller: FanController,
        debounce_sec: float = 0.5,
        poll_interval_sec: float = 2.0,
        dbus_cmd_factory: Callable[[], Sequence[str] | None] | None = None,
    ) -> None:
        self.controller = controller
        self.debounce_sec = max(0.0, float(debounce_sec))
        self.poll_interval_sec = max(0.05, float(poll_interval_sec))
        self.dbus_cmd_factory = dbus_cmd_factory

    def check_and_sync_if_needed(
        self, last_power_mode: str | None
    ) -> tuple[str, bool]:
        """Check for system power mode change or pwm*_enable drift and sync if needed."""
        cur_mode, _ = self.controller.power_mode_reader()
        with self.controller.state_store.locked():
            if not self.controller.state_store.is_initialized():
                return cur_mode, False
            cfg = self.controller.state_store.load_config()
        target = resolve_target_profile(cfg["mode"], cur_mode)
        expected_enable = 2 if target == "factory" else 1

        needs_sync = last_power_mode is not None and cur_mode != last_power_mode
        if not needs_sync:
            device = self.controller.hwmon_discoverer()
            if (
                read_enable(device, "pwm1") != expected_enable
                or read_enable(device, "pwm2") != expected_enable
            ):
                needs_sync = True

        if needs_sync:
            self.controller.sync()
            return cur_mode, True
        return cur_mode, False

    def run_debounced_events(
        self,
        event_stream: Iterable[str],
        stop_event: threading.Event | None = None,
    ) -> int:
        """Consume an event line stream and coalesce bursts within debounce_sec into one sync."""
        event_flag = threading.Event()
        stream_done = threading.Event()

        def _pump() -> None:
            try:
                for line in event_stream:
                    if stop_event is not None and stop_event.is_set():
                        break
                    if line and line.strip():
                        event_flag.set()
            finally:
                stream_done.set()

        pump = threading.Thread(target=_pump, daemon=True)
        pump.start()

        sync_count = 0
        while not (stop_event is not None and stop_event.is_set()):
            if event_flag.is_set():
                event_flag.clear()
                # Wait out debounce window; any additional events clear & reset the window
                while True:
                    time.sleep(self.debounce_sec)
                    if not event_flag.is_set():
                        break
                    event_flag.clear()
                self.controller.sync()
                sync_count += 1
            elif stream_done.is_set():
                break
            else:
                time.sleep(0.01)
        return sync_count

    def _select_dbus_command(self) -> list[str] | None:
        if self.dbus_cmd_factory is not None:
            cmd = self.dbus_cmd_factory()
            return list(cmd) if cmd else None
        if shutil.which("gdbus") is None:
            return None
        return list(_DEFAULT_DBUS_COMMANDS[0])

    def run(self, stop_event: threading.Event | None = None) -> None:
        """Run initial sync, monitor D-Bus + poll sysfs until stopped."""
        stop = stop_event or threading.Event()

        if threading.current_thread() is threading.main_thread():
            def _handle_sig(_signum, _frame) -> None:
                stop.set()

            signal.signal(signal.SIGTERM, _handle_sig)
            signal.signal(signal.SIGINT, _handle_sig)

        try:
            self.controller.sync()
        except (AsusFanError, OSError) as exc:
            print(f"WARN: initial watcher sync failed: {exc}", file=sys.stderr)

        last_mode, _ = self.controller.power_mode_reader()
        wakeup = threading.Event()
        pending_event = threading.Event()
        proc_holder: list[subprocess.Popen[str]] = []

        def _dbus_listener() -> None:
            cmds: list[list[str]] = []
            custom_cmd = self._select_dbus_command()
            if custom_cmd is None:
                return
            cmds.append(custom_cmd)
            if self.dbus_cmd_factory is None:
                cmds.append(list(_DEFAULT_DBUS_COMMANDS[1]))

            for cmd in cmds:
                if stop.is_set():
                    return
                try:
                    proc = subprocess.Popen(
                        cmd,
                        stdout=subprocess.PIPE,
                        stderr=subprocess.DEVNULL,
                        text=True,
                    )
                    proc_holder.append(proc)
                    assert proc.stdout is not None
                    for line in proc.stdout:
                        if stop.is_set():
                            break
                        if line.strip():
                            pending_event.set()
                            wakeup.set()
                    proc.wait(timeout=1)
                except (OSError, subprocess.SubprocessError):
                    continue
                finally:
                    for p in list(proc_holder):
                        if p.poll() is None:
                            p.terminate()
                    proc_holder.clear()

        listener = threading.Thread(target=_dbus_listener, daemon=True)
        listener.start()

        try:
            while not stop.is_set():
                wakeup.wait(timeout=self.poll_interval_sec)
                wakeup.clear()
                if stop.is_set():
                    break
                if pending_event.is_set():
                    while pending_event.is_set() and not stop.is_set():
                        pending_event.clear()
                        stop.wait(timeout=self.debounce_sec)
                if stop.is_set():
                    break
                try:
                    last_mode, _ = self.check_and_sync_if_needed(last_mode)
                except (AsusFanError, OSError) as exc:
                    print(f"WARN: watcher sync failed: {exc}", file=sys.stderr)
        finally:
            stop.set()
            for proc in list(proc_holder):
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=1)
                    except subprocess.TimeoutExpired:
                        proc.kill()
            listener.join(timeout=1)

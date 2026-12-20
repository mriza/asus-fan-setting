"""PySide6 desktop GUI (asus-fan-switcher) for ASUS Fan Curve Switcher."""

from __future__ import annotations

import json
import os
import shlex
import subprocess
import sys
from pathlib import Path
from typing import Callable, Sequence

from PySide6.QtCore import Qt, QTimer
from PySide6.QtGui import QCloseEvent, QIcon, QKeySequence, QShortcut
from PySide6.QtWidgets import (
    QApplication,
    QButtonGroup,
    QFrame,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QMenu,
    QMenuBar,
    QMessageBox,
    QPushButton,
    QRadioButton,
    QTableWidget,
    QTableWidgetItem,
    QVBoxLayout,
    QWidget,
)

from .power_mode import display_power_mode_label, resolve_target_profile

DEFAULT_CTL_BIN = "/usr/local/bin/asus-fan-ctl"
INSTALLED_ICON_PATH = Path("/opt/asus-fan-ctl/assets/asus-rog.png")


def _load_app_icon() -> QIcon:
    """Load bundled 128x128 PNG icon from repo/opt, falling back to system theme."""
    local_icon = Path(__file__).resolve().parent.parent / "assets" / "asus-rog.png"
    for candidate in (local_icon, INSTALLED_ICON_PATH):
        if candidate.is_file():
            icon = QIcon(str(candidate))
            if not icon.isNull():
                return icon
    return QIcon.fromTheme("sensors-fan-symbolic")


def default_cmd_runner(args: Sequence[str], use_sudo: bool = False) -> tuple[int, str, str]:
    """Run asus-fan-ctl directly (or via sudo -n for privileged mutations)."""
    override = os.environ.get("ASUS_FAN_CTL_CMD", "").strip()
    base_cmd = shlex.split(override) if override else [DEFAULT_CTL_BIN]

    if use_sudo:
        cmd = ["sudo", "-n", *base_cmd, *args]
    else:
        cmd = [*base_cmd, *args]

    res = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if res.returncode != 0 and not use_sudo:
        # Fallback via sudo -n if direct status read hits permissions
        res_sudo = subprocess.run(
            ["sudo", "-n", *base_cmd, *args],
            capture_output=True,
            text=True,
            check=False,
        )
        if res_sudo.returncode == 0:
            return res_sudo.returncode, res_sudo.stdout, res_sudo.stderr
    return res.returncode, res.stdout, res.stderr


def default_confirm(parent: QWidget, title: str, text: str) -> bool:
    reply = QMessageBox.question(
        parent,
        title,
        text,
        QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
        QMessageBox.StandardButton.No,
    )
    return reply == QMessageBox.StandardButton.Yes


class FanSwitcherWindow(QWidget):
    """Lightweight window to setup, inspect, switch, and reset ASUS fan curves."""

    def __init__(
        self,
        cmd_runner: Callable[[list[str], bool], tuple[int, str, str]] | None = None,
        confirm_fn: Callable[[QWidget, str, str], bool] | None = None,
        poll_interval_ms: int = 2000,
    ) -> None:
        super().__init__()
        self._run_cmd = cmd_runner or default_cmd_runner
        self._confirm = confirm_fn or default_confirm
        self._status_data: dict = {}

        self.setWindowTitle("ASUS Fan Curve Switcher")
        self.setWindowIcon(_load_app_icon())
        self.setFixedWidth(500)

        self._build_menu()
        self._build_ui()

        QShortcut(QKeySequence(Qt.Key.Key_Escape), self, self.close)
        self.refresh_status()

        self._telemetry_timer = QTimer(self)
        self._telemetry_timer.timeout.connect(self.refresh_telemetry)
        if poll_interval_ms > 0:
            self._telemetry_timer.start(poll_interval_ms)

    def _build_menu(self) -> None:
        self._menubar = QMenuBar(self)
        tools_menu = QMenu("Tools", self)
        self.action_refresh = tools_menu.addAction("Refresh Status")
        self.action_refresh.triggered.connect(self.refresh_status)
        self.action_reset = tools_menu.addAction("Reset to Factory Default")
        self.action_reset.triggered.connect(self.reset_to_factory)
        self._menubar.addMenu(tools_menu)

    def _build_ui(self) -> None:
        layout = QVBoxLayout(self)
        layout.setSpacing(10)
        layout.setContentsMargins(16, 16, 16, 16)
        layout.setMenuBar(self._menubar)

        self.lbl_hwmon = QLabel("hwmon: detecting...")
        self.lbl_hwmon.setStyleSheet("color: palette(mid); font-size: 11px;")
        self.lbl_hwmon.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        layout.addWidget(self.lbl_hwmon)

        self.lbl_power_mode = QLabel("Power Mode: - (system, read-only)")
        self.lbl_power_mode.setStyleSheet("font-size: 12px;")
        layout.addWidget(self.lbl_power_mode)

        self.lbl_active_info = QLabel("Active Curve: -")
        self.lbl_active_info.setStyleSheet("font-size: 12px; font-weight: 600;")
        layout.addWidget(self.lbl_active_info)

        self.lbl_cpu_telemetry = QLabel("CPU: N/A  |  - RPM")
        self.lbl_cpu_telemetry.setStyleSheet("font-size: 12px;")
        layout.addWidget(self.lbl_cpu_telemetry)

        self.lbl_gpu_telemetry = QLabel("GPU: N/A  |  - RPM")
        self.lbl_gpu_telemetry.setStyleSheet("font-size: 12px;")
        layout.addWidget(self.lbl_gpu_telemetry)

        line = QFrame()
        line.setFrameShape(QFrame.Shape.HLine)
        line.setFrameShadow(QFrame.Shadow.Sunken)
        layout.addWidget(line)

        self.lbl_hint = QLabel("")
        self.lbl_hint.setWordWrap(True)
        self.lbl_hint.setStyleSheet("color: palette(mid); font-size: 12px;")
        layout.addWidget(self.lbl_hint)

        self.btn_setup = QPushButton("Setup Fan Profiles")
        self.btn_setup.setToolTip(
            "Detect hwmon, save the current factory curve as Factory Default, "
            "and generate Quiet, Balanced, and Performance profiles."
        )
        self.btn_setup.clicked.connect(self.do_setup)
        layout.addWidget(self.btn_setup)

        self.rb_factory = QRadioButton("Factory Default — Original hardware fan curve")
        self.rb_auto = QRadioButton(
            "Auto — Follow system Power Mode (Power Save → Quiet)"
        )
        self.rb_quiet = QRadioButton("Quiet — Manual lock (low noise)")
        self.rb_balanced = QRadioButton("Balanced — Manual lock (cool && smooth)")
        self.rb_performance = QRadioButton(
            "Performance — Manual lock (maximum cooling)"
        )

        self._mode_buttons: dict[str, QRadioButton] = {
            "factory": self.rb_factory,
            "auto": self.rb_auto,
            "quiet": self.rb_quiet,
            "balanced": self.rb_balanced,
            "performance": self.rb_performance,
        }
        self.mode_group = QButtonGroup(self)
        for mode, btn in self._mode_buttons.items():
            self.mode_group.addButton(btn)
            btn.toggled.connect(self._on_mode_radio_toggled)
            layout.addWidget(btn)

        self.lbl_preview_title = QLabel("Curve Preview (CPU / GPU):")
        self.lbl_preview_title.setStyleSheet("font-size: 12px; font-weight: 600;")
        layout.addWidget(self.lbl_preview_title)

        self.tbl_curve = QTableWidget(8, 3, self)
        self.tbl_curve.setHorizontalHeaderLabels(["Temp", "CPU (pwm1)", "GPU (pwm2)"])
        self.tbl_curve.verticalHeader().setVisible(False)
        self.tbl_curve.setEditTriggers(QTableWidget.EditTrigger.NoEditTriggers)
        self.tbl_curve.setSelectionMode(QTableWidget.SelectionMode.NoSelection)
        self.tbl_curve.horizontalHeader().setSectionResizeMode(
            QHeaderView.ResizeMode.Stretch
        )
        self.tbl_curve.setFixedHeight(210)
        layout.addWidget(self.tbl_curve)

        self.lbl_status = QLabel("")
        self.lbl_status.setWordWrap(True)
        layout.addWidget(self.lbl_status)

        btn_row = QHBoxLayout()
        btn_row.addStretch()

        self.btn_apply = QPushButton("Apply")
        self.btn_apply.setDefault(True)
        self.btn_apply.clicked.connect(self.apply_choice)

        self.btn_close = QPushButton("Close")
        self.btn_close.clicked.connect(self.close)

        btn_row.addWidget(self.btn_apply)
        btn_row.addWidget(self.btn_close)
        layout.addLayout(btn_row)

    def _selected_user_mode(self) -> str:
        for mode, btn in self._mode_buttons.items():
            if btn.isChecked():
                return mode
        return "factory"

    def refresh_status(self) -> None:
        """Query backend status (re-detecting hwmon) and update entire UI."""
        rc, out, err = self._run_cmd(["status", "--with-curves"], False)
        if rc != 0:
            self._status_data = {}
            self.lbl_hwmon.setText("hwmon: failed to read status")
            self.lbl_status.setText(f"Failed to read status: {err.strip() or out.strip()}")
            self._apply_ui_visibility(initialized=False)
            return

        try:
            data = json.loads(out.strip())
        except json.JSONDecodeError as exc:
            self._status_data = {}
            self.lbl_status.setText(f"Invalid status JSON: {exc}")
            self._apply_ui_visibility(initialized=False)
            return

        self._status_data = data
        self._update_live_labels(data)

        initialized = bool(data.get("initialized"))
        self._apply_ui_visibility(initialized=initialized)

        if initialized:
            self.lbl_hint.setText("Choose a fan profile and click Apply:")
            user_mode = data.get("user_mode") or "factory"
            target_btn = self._mode_buttons.get(user_mode, self.rb_factory)
            for btn in self._mode_buttons.values():
                btn.blockSignals(True)
            target_btn.setChecked(True)
            for btn in self._mode_buttons.values():
                btn.blockSignals(False)
            self._update_curve_table()
        else:
            self.lbl_hint.setText(
                "Fan profiles are not set up yet. Click 'Setup Fan Profiles' to capture factory "
                "values and generate Quiet, Balanced, and Performance curves."
            )

        self.adjustSize()

    @staticmethod
    def _format_gpu_temp(temps: dict) -> str:
        dgpu_c = temps.get("dgpu_c")
        igpu_c = temps.get("igpu_c")
        dgpu_state = temps.get("dgpu_state")

        if dgpu_c is not None and igpu_c is not None:
            return f"{dgpu_c:.1f}°C (dGPU) · iGPU {igpu_c:.1f}°C"
        if dgpu_c is not None:
            return f"{dgpu_c:.1f}°C (dGPU)"
        if dgpu_state == "suspended" and igpu_c is not None:
            return f"Sleeping (iGPU {igpu_c:.1f}°C)"
        if dgpu_state == "suspended":
            return "Sleeping"
        if igpu_c is not None:
            return f"{igpu_c:.1f}°C (iGPU)"
        return "N/A"

    def _update_live_labels(self, data: dict) -> None:
        hwmon_path = data.get("hwmon_path") or f"not detected ({data.get('hwmon_error', '')})"
        self.lbl_hwmon.setText(f"hwmon: {hwmon_path}")

        sys_mode = data.get("system_power_mode", "balanced")
        self.lbl_power_mode.setText(
            f"Power Mode: {display_power_mode_label(sys_mode)} (system, read-only)"
        )

        eff = data.get("effective_profile") or "-"
        self.lbl_active_info.setText(f"Active Curve: {eff}")

        rpm = data.get("fan_rpm") or {}
        cpu_rpm = f"{rpm['cpu']} RPM" if rpm.get("cpu") is not None else "- RPM"
        gpu_rpm = f"{rpm['gpu']} RPM" if rpm.get("gpu") is not None else "- RPM"

        temps = data.get("temperatures") or {}
        cpu_temp = f"{temps['cpu_c']:.1f}°C" if temps.get("cpu_c") is not None else "N/A"
        gpu_temp = self._format_gpu_temp(temps)

        self.lbl_cpu_telemetry.setText(f"CPU: {cpu_temp}  |  {cpu_rpm}")
        mid_rpm = rpm.get("mid")
        gpu_line = f"GPU: {gpu_temp}  |  {gpu_rpm}"
        if mid_rpm is not None:
            gpu_line += f"  |  Mid: {mid_rpm} RPM"
        self.lbl_gpu_telemetry.setText(gpu_line)

    def refresh_telemetry(self) -> None:
        """Refresh live CPU/GPU temperatures, RPM, and status labels without resetting selections."""
        rc, out, _ = self._run_cmd(["status"], False)
        if rc != 0:
            return
        try:
            data = json.loads(out.strip())
        except json.JSONDecodeError:
            return
        self._update_live_labels(data)

    def closeEvent(self, event: QCloseEvent) -> None:
        if hasattr(self, "_telemetry_timer"):
            self._telemetry_timer.stop()
        super().closeEvent(event)

    def _apply_ui_visibility(self, initialized: bool) -> None:
        self.btn_setup.setVisible(not initialized)
        for btn in self._mode_buttons.values():
            btn.setVisible(initialized)
        self.lbl_preview_title.setVisible(initialized)
        self.tbl_curve.setVisible(initialized)
        self.btn_apply.setVisible(initialized)
        self.action_reset.setEnabled(initialized)

    def _on_mode_radio_toggled(self, checked: bool) -> None:
        if checked:
            self._update_curve_table()

    @staticmethod
    def _channel_header(channel: str) -> str:
        labels = {"pwm1": "CPU", "pwm2": "GPU", "pwm3": "Mid"}
        name = labels.get(channel, channel.upper())
        return f"{name} ({channel})"

    def _update_curve_table(self) -> None:
        curves = self._status_data.get("curves")
        if not isinstance(curves, dict):
            return
        selected = self._selected_user_mode()
        sys_mode = self._status_data.get("system_power_mode", "balanced")
        profile_name = resolve_target_profile(selected, sys_mode)

        profile_curves = curves.get(profile_name) or {}
        channels = list(self._status_data.get("channels") or [])
        if not channels:
            channels = list(profile_curves.keys())
        if not channels:
            return

        label_summary = " / ".join(
            {"pwm1": "CPU", "pwm2": "GPU", "pwm3": "Mid"}.get(ch, ch.upper())
            for ch in channels
        )
        self.lbl_preview_title.setText(f"Curve Preview — {profile_name} ({label_summary}):")

        headers = ["Temp", *(self._channel_header(ch) for ch in channels)]
        self.tbl_curve.setColumnCount(len(headers))
        self.tbl_curve.setHorizontalHeaderLabels(headers)

        channel_lists = [profile_curves.get(ch) or [] for ch in channels]
        rows = min(*(len(lst) for lst in channel_lists), 8)
        self.tbl_curve.setRowCount(rows)
        for r in range(rows):
            t_item = QTableWidgetItem(f"{channel_lists[0][r]['temp_c']}°C")
            t_item.setTextAlignment(Qt.AlignmentFlag.AlignCenter)
            self.tbl_curve.setItem(r, 0, t_item)
            for col_idx, lst in enumerate(channel_lists, start=1):
                item = QTableWidgetItem(f"{lst[r]['pct']}%")
                item.setTextAlignment(Qt.AlignmentFlag.AlignCenter)
                self.tbl_curve.setItem(r, col_idx, item)

    def do_setup(self) -> None:
        self.btn_setup.setEnabled(False)
        self.lbl_status.setText("Setting up profiles...")
        QApplication.processEvents()
        try:
            rc, out, err = self._run_cmd(["setup"], True)
            if rc != 0:
                self.lbl_status.setText(f"Setup failed: {err.strip() or out.strip()}")
                return
            self.lbl_status.setText("Setup complete. Factory Default and custom profiles are ready.")
            self.refresh_status()
        finally:
            self.btn_setup.setEnabled(True)

    def apply_choice(self) -> None:
        mode = self._selected_user_mode()
        self.btn_apply.setEnabled(False)
        self.lbl_status.setText(f"Applying mode '{mode}'...")
        QApplication.processEvents()
        try:
            rc, out, err = self._run_cmd(["set-mode", mode], True)
            if rc != 0:
                self.lbl_status.setText(f"Apply failed: {err.strip() or out.strip()}")
                return
            self.lbl_status.setText(f"Mode '{mode}' applied successfully.")
            self.refresh_status()
        finally:
            self.btn_apply.setEnabled(True)

    def reset_to_factory(self) -> None:
        confirmed = self._confirm(
            self,
            "Confirm Reset",
            "Restore fan curves to Factory Default and remove active configuration?\n"
            "You will need to run Setup again before applying custom profiles.",
        )
        if not confirmed:
            return

        self.btn_apply.setEnabled(False)
        self.lbl_status.setText("Resetting to Factory Default...")
        QApplication.processEvents()
        try:
            rc, out, err = self._run_cmd(["reset"], True)
            if rc != 0:
                self.lbl_status.setText(f"Reset failed: {err.strip() or out.strip()}")
                return
            self.lbl_status.setText("Reset complete. Fan curves restored to Factory Default.")
            self.refresh_status()
        finally:
            self.btn_apply.setEnabled(True)


def main() -> int:
    app = QApplication(sys.argv)
    app.setWindowIcon(_load_app_icon())
    win = FanSwitcherWindow()
    win.show()
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())

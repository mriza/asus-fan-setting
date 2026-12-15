"""PySide6 desktop GUI (rog-fan-switcher) for ASUS Fan Curve Switcher."""

from __future__ import annotations

import json
import os
import shlex
import subprocess
import sys
from pathlib import Path
from typing import Callable, Sequence

from PySide6.QtCore import Qt
from PySide6.QtGui import QIcon, QKeySequence, QShortcut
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
    """Load bundled 128x128 ROG PNG icon from repo/opt, falling back to system theme."""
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

    def _build_menu(self) -> None:
        self._menubar = QMenuBar(self)
        tools_menu = QMenu("Tools", self)
        self.action_refresh = tools_menu.addAction("Refresh Status")
        self.action_refresh.triggered.connect(self.refresh_status)
        self.action_reset = tools_menu.addAction("Reset ke Factory Default")
        self.action_reset.triggered.connect(self.reset_to_factory)
        self._menubar.addMenu(tools_menu)

    def _build_ui(self) -> None:
        layout = QVBoxLayout(self)
        layout.setSpacing(10)
        layout.setContentsMargins(16, 16, 16, 16)
        layout.setMenuBar(self._menubar)

        self.lbl_hwmon = QLabel("hwmon: mendeteksi...")
        self.lbl_hwmon.setStyleSheet("color: palette(mid); font-size: 11px;")
        self.lbl_hwmon.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        layout.addWidget(self.lbl_hwmon)

        self.lbl_power_mode = QLabel("Power Mode: - (sistem, read-only)")
        self.lbl_power_mode.setStyleSheet("font-size: 12px;")
        layout.addWidget(self.lbl_power_mode)

        self.lbl_active_info = QLabel("Kurva Aktif: -")
        self.lbl_active_info.setStyleSheet("font-size: 12px; font-weight: 600;")
        layout.addWidget(self.lbl_active_info)

        line = QFrame()
        line.setFrameShape(QFrame.Shape.HLine)
        line.setFrameShadow(QFrame.Shadow.Sunken)
        layout.addWidget(line)

        self.lbl_hint = QLabel("")
        self.lbl_hint.setWordWrap(True)
        self.lbl_hint.setStyleSheet("color: palette(mid); font-size: 12px;")
        layout.addWidget(self.lbl_hint)

        self.btn_setup = QPushButton("Setup Profil Kipas")
        self.btn_setup.setToolTip(
            "Deteksi hwmon, simpan kurva pabrik saat ini sebagai Factory Default, "
            "dan buat profil Quiet, Balanced, dan Performance."
        )
        self.btn_setup.clicked.connect(self.do_setup)
        layout.addWidget(self.btn_setup)

        self.rb_factory = QRadioButton("Factory Default — Kurva bawaan pabrik")
        self.rb_auto = QRadioButton(
            "Otomatis — Ikuti Power Mode sistem (Power Save → Quiet)"
        )
        self.rb_quiet = QRadioButton("Quiet — Kunci manual (senyap)")
        self.rb_balanced = QRadioButton("Balanced — Kunci manual (agresif dingin, halus)")
        self.rb_performance = QRadioButton(
            "Performance — Kunci manual (pendinginan maksimal)"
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

        self.lbl_preview_title = QLabel("Pratinjau Kurva (CPU / GPU):")
        self.lbl_preview_title.setStyleSheet("font-size: 12px; font-weight: 600;")
        layout.addWidget(self.lbl_preview_title)

        self.tbl_curve = QTableWidget(8, 3, self)
        self.tbl_curve.setHorizontalHeaderLabels(["Suhu", "CPU (pwm1)", "GPU (pwm2)"])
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

        self.btn_apply = QPushButton("Terapkan")
        self.btn_apply.setDefault(True)
        self.btn_apply.clicked.connect(self.apply_choice)

        self.btn_close = QPushButton("Tutup")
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
            self.lbl_hwmon.setText("hwmon: gagal membaca status")
            self.lbl_status.setText(f"Gagal membaca status: {err.strip() or out.strip()}")
            self._apply_ui_visibility(initialized=False)
            return

        try:
            data = json.loads(out.strip())
        except json.JSONDecodeError as exc:
            self._status_data = {}
            self.lbl_status.setText(f"Format status tidak valid: {exc}")
            self._apply_ui_visibility(initialized=False)
            return

        self._status_data = data
        hwmon_path = data.get("hwmon_path") or f"tidak terdeteksi ({data.get('hwmon_error', '')})"
        self.lbl_hwmon.setText(f"hwmon: {hwmon_path}")

        sys_mode = data.get("system_power_mode", "balanced")
        self.lbl_power_mode.setText(
            f"Power Mode: {display_power_mode_label(sys_mode)} (sistem, read-only)"
        )

        rpm = data.get("fan_rpm") or {}
        cpu_rpm = f"{rpm['cpu']} RPM" if rpm.get("cpu") is not None else "- RPM"
        gpu_rpm = f"{rpm['gpu']} RPM" if rpm.get("gpu") is not None else "- RPM"

        initialized = bool(data.get("initialized"))
        eff = data.get("effective_profile") or "-"
        self.lbl_active_info.setText(
            f"Kurva Aktif: {eff}  |  CPU: {cpu_rpm} · GPU: {gpu_rpm}"
        )

        self._apply_ui_visibility(initialized=initialized)

        if initialized:
            self.lbl_hint.setText("Pilih profil kipas lalu klik Terapkan:")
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
                "Belum ada profil kipas. Klik 'Setup Profil Kipas' untuk mengambil nilai pabrik "
                "dan membuat profil Quiet, Balanced, dan Performance."
            )

        self.adjustSize()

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

    def _update_curve_table(self) -> None:
        curves = self._status_data.get("curves")
        if not isinstance(curves, dict):
            return
        selected = self._selected_user_mode()
        sys_mode = self._status_data.get("system_power_mode", "balanced")
        profile_name = resolve_target_profile(selected, sys_mode)
        self.lbl_preview_title.setText(f"Pratinjau Kurva — {profile_name} (CPU / GPU):")

        profile_curves = curves.get(profile_name) or {}
        pwm1 = profile_curves.get("pwm1") or []
        pwm2 = profile_curves.get("pwm2") or []
        rows = min(len(pwm1), len(pwm2), 8)
        self.tbl_curve.setRowCount(rows)
        for r in range(rows):
            t_item = QTableWidgetItem(f"{pwm1[r]['temp_c']}°C")
            c_item = QTableWidgetItem(f"{pwm1[r]['pct']}%")
            g_item = QTableWidgetItem(f"{pwm2[r]['pct']}%")
            for item in (t_item, c_item, g_item):
                item.setTextAlignment(Qt.AlignmentFlag.AlignCenter)
            self.tbl_curve.setItem(r, 0, t_item)
            self.tbl_curve.setItem(r, 1, c_item)
            self.tbl_curve.setItem(r, 2, g_item)

    def do_setup(self) -> None:
        self.btn_setup.setEnabled(False)
        self.lbl_status.setText("Menyiapkan profil...")
        QApplication.processEvents()
        try:
            rc, out, err = self._run_cmd(["setup"], True)
            if rc != 0:
                self.lbl_status.setText(f"Gagal setup: {err.strip() or out.strip()}")
                return
            self.lbl_status.setText("Setup selesai. Profil Factory Default & custom siap.")
            self.refresh_status()
        finally:
            self.btn_setup.setEnabled(True)

    def apply_choice(self) -> None:
        mode = self._selected_user_mode()
        self.btn_apply.setEnabled(False)
        self.lbl_status.setText(f"Menerapkan mode '{mode}'...")
        QApplication.processEvents()
        try:
            rc, out, err = self._run_cmd(["set-mode", mode], True)
            if rc != 0:
                self.lbl_status.setText(f"Gagal menerapkan: {err.strip() or out.strip()}")
                return
            self.lbl_status.setText(f"Mode '{mode}' berhasil diterapkan.")
            self.refresh_status()
        finally:
            self.btn_apply.setEnabled(True)

    def reset_to_factory(self) -> None:
        confirmed = self._confirm(
            self,
            "Konfirmasi Reset",
            "Kembalikan kurva kipas ke Factory Default dan hapus konfigurasi aktif?\n"
            "Anda perlu menjalankan Setup lagi sebelum mengganti profil custom.",
        )
        if not confirmed:
            return

        self.btn_apply.setEnabled(False)
        self.lbl_status.setText("Meriset ke Factory Default...")
        QApplication.processEvents()
        try:
            rc, out, err = self._run_cmd(["reset"], True)
            if rc != 0:
                self.lbl_status.setText(f"Gagal reset: {err.strip() or out.strip()}")
                return
            self.lbl_status.setText("Reset selesai. Kurva dikembalikan ke Factory Default.")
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

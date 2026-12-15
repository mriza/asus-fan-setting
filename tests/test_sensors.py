import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from asus_fan.sensors import (
    detect_nvidia_gpu_runtime_status,
    read_cpu_temp_c,
    read_dgpu_temp_c,
    read_igpu_temp_c,
    read_temperatures,
)


class TestSensors(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.hwmon_root = self.root / "hwmon"
        self.pci_root = self.root / "pci"
        self.hwmon_root.mkdir()
        self.pci_root.mkdir()

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_read_cpu_temp_prefers_k10temp_tctl_and_fallbacks(self) -> None:
        acpitz = self.hwmon_root / "hwmon1"
        acpitz.mkdir()
        (acpitz / "name").write_text("acpitz\n", encoding="utf-8")
        (acpitz / "temp1_input").write_text("52000\n", encoding="utf-8")

        # Without k10temp, falls back to acpitz
        self.assertEqual(read_cpu_temp_c(self.hwmon_root), 52.0)

        # With k10temp, prefers Tctl label
        k10 = self.hwmon_root / "hwmon6"
        k10.mkdir()
        (k10 / "name").write_text("k10temp\n", encoding="utf-8")
        (k10 / "temp1_label").write_text("Tccd1\n", encoding="utf-8")
        (k10 / "temp1_input").write_text("49000\n", encoding="utf-8")
        (k10 / "temp2_label").write_text("Tctl\n", encoding="utf-8")
        (k10 / "temp2_input").write_text("54875\n", encoding="utf-8")

        self.assertEqual(read_cpu_temp_c(self.hwmon_root), 54.9)

    def test_read_igpu_temp_reads_amdgpu_edge(self) -> None:
        amdgpu = self.hwmon_root / "hwmon5"
        amdgpu.mkdir()
        (amdgpu / "name").write_text("amdgpu\n", encoding="utf-8")
        (amdgpu / "temp1_label").write_text("edge\n", encoding="utf-8")
        (amdgpu / "temp1_input").write_text("46125\n", encoding="utf-8")

        self.assertEqual(read_igpu_temp_c(self.hwmon_root), 46.1)

    def test_dgpu_suspended_does_not_invoke_nvidia_smi(self) -> None:
        gpu_dev = self.pci_root / "0000:01:00.0"
        (gpu_dev / "power").mkdir(parents=True)
        (gpu_dev / "vendor").write_text("0x10de\n", encoding="utf-8")
        (gpu_dev / "class").write_text("0x030000\n", encoding="utf-8")
        (gpu_dev / "power" / "runtime_status").write_text("suspended\n", encoding="utf-8")

        # Audio child function should be ignored (class 0x040300)
        audio_dev = self.pci_root / "0000:01:00.1"
        (audio_dev / "power").mkdir(parents=True)
        (audio_dev / "vendor").write_text("0x10de\n", encoding="utf-8")
        (audio_dev / "class").write_text("0x040300\n", encoding="utf-8")
        (audio_dev / "power" / "runtime_status").write_text("active\n", encoding="utf-8")

        self.assertEqual(detect_nvidia_gpu_runtime_status(self.pci_root), "suspended")

        spy_runner = mock.Mock()
        temp, state = read_dgpu_temp_c(
            self.pci_root,
            runner=spy_runner,
            which=lambda _: "/usr/bin/nvidia-smi",
        )
        self.assertIsNone(temp)
        self.assertEqual(state, "suspended")
        spy_runner.assert_not_called()

    def test_dgpu_active_parses_nvidia_smi_float_temp(self) -> None:
        gpu_dev = self.pci_root / "0000:01:00.0"
        (gpu_dev / "power").mkdir(parents=True)
        (gpu_dev / "vendor").write_text("0x10de\n", encoding="utf-8")
        (gpu_dev / "class").write_text("0x030200\n", encoding="utf-8")
        (gpu_dev / "power" / "runtime_status").write_text("active\n", encoding="utf-8")

        fake_proc = subprocess.CompletedProcess(
            args=["nvidia-smi"],
            returncode=0,
            stdout="43.53\n",
            stderr="",
        )
        temp, state = read_dgpu_temp_c(
            self.pci_root,
            runner=lambda *a, **kw: fake_proc,
            which=lambda _: "/usr/bin/nvidia-smi",
        )
        self.assertEqual(temp, 43.5)
        self.assertEqual(state, "active")

    def test_dgpu_unavailable_when_no_nvidia_pci_device(self) -> None:
        temp, state = read_dgpu_temp_c(self.pci_root)
        self.assertIsNone(temp)
        self.assertEqual(state, "unavailable")

        # Also test aggregate read_temperatures with env overrides
        temps = read_temperatures(
            env={
                "ASUS_FAN_SENSOR_HWMON_ROOT": str(self.hwmon_root),
                "ASUS_FAN_PCI_ROOT": str(self.pci_root),
            }
        )
        self.assertEqual(
            temps,
            {"cpu_c": None, "igpu_c": None, "dgpu_c": None, "dgpu_state": "unavailable"},
        )


if __name__ == "__main__":
    unittest.main()

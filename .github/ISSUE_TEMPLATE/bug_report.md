---
name: Bug report
about: Report hardware detection, fan curve, GUI, installer, or updater bugs
title: "[Bug]: "
labels: bug
---

## Summary
A clear and concise description of the problem.

## Environment
- **Laptop model** (`cat /sys/class/dmi/id/product_name`):
- **Linux distro & desktop environment** (e.g., Fedora 45 / KDE Plasma Wayland):
- **Kernel version** (`uname -r`):
- **`asusfanctl` version** (`asusfanctl --version`):
- **Install method:** `install.sh` (`curl | bash` / manual) / local build

## Diagnostics
Please paste the output of `asusfanctl status` (no secrets are included):

```json
```

## Steps to Reproduce
1.
2.
3.

## Expected vs. Actual Behavior
- **Expected:**
- **Actual:**

## Additional Context
Add logs (e.g., `journalctl -u asus-fan-watch.service -n 50`) or screenshots if helpful.

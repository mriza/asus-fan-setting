"""CLI entry point for asus-fan-ctl."""

from __future__ import annotations

import argparse
import json
import os
import sys
from typing import Sequence

from . import AsusFanError
from .controller import FanController
from .power_mode import USER_MODES
from .state import DEFAULT_STATE_DIR, StateStore


def build_controller(dry_run: bool = False) -> FanController:
    state_dir = os.environ.get("ASUS_FAN_STATE_DIR", "").strip() or str(DEFAULT_STATE_DIR)
    env_dry = os.environ.get("ASUS_FAN_DRY_RUN", "0").strip() == "1"
    return FanController(
        state_store=StateStore(state_dir),
        dry_run=bool(dry_run or env_dry),
    )


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="asus-fan-ctl",
        description="ASUS laptop custom fan curve controller (asus-nb-wmi / asus_custom_fan_curve)",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Do not write to hwmon sysfs or state files",
    )

    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("setup", help="Capture factory curves and generate Quiet/Balanced/Performance profiles")

    p_mode = sub.add_parser("set-mode", help="Save user mode and apply the resolved curve to hwmon")
    p_mode.add_argument("mode", choices=USER_MODES)

    sub.add_parser("sync", help="Re-detect hwmon and reapply the saved mode")

    p_status = sub.add_parser("status", help="Print current status as JSON")
    p_status.add_argument(
        "--with-curves",
        action="store_true",
        help="Include full 4-profile curve tables in JSON output",
    )

    sub.add_parser("reset", help="Restore factory curves and remove active custom config")

    p_watch = sub.add_parser("watch", help="Watch Power Mode changes and hwmon drift")
    p_watch.add_argument("--debounce", type=float, default=0.5)
    p_watch.add_argument("--poll-interval", type=float, default=2.0)

    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(list(argv) if argv is not None else None)
    controller = build_controller(dry_run=args.dry_run)

    try:
        if args.command == "setup":
            print(json.dumps(controller.setup()))
            return 0
        if args.command == "set-mode":
            print(json.dumps(controller.set_mode(args.mode)))
            return 0
        if args.command == "sync":
            print(json.dumps(controller.sync()))
            return 0
        if args.command == "status":
            print(json.dumps(controller.status(with_curves=args.with_curves)))
            return 0
        if args.command == "reset":
            print(json.dumps(controller.reset()))
            return 0
        if args.command == "watch":
            from .watcher import FanWatcher

            watcher = FanWatcher(
                controller=controller,
                debounce_sec=args.debounce,
                poll_interval_sec=args.poll_interval,
            )
            watcher.run()
            return 0
    except AsusFanError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2
    except OSError as exc:
        print(f"ERROR: System I/O failure: {exc}", file=sys.stderr)
        return 3

    return 1


if __name__ == "__main__":
    raise SystemExit(main())

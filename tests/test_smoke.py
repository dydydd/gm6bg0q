"""Exercise the live check's failure and rollback paths without any hardware access."""
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("smoke", Path(__file__).with_name("curve_smoke.py"))
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


class SmokeTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.module = self.root / "module"
        self.version = self.module / "srcversion"
        self.module.mkdir()
        self.version.write_text("old")
        self.flags = {key: "N" for key in smoke.PARAMS}
        self.flags["enable_writes"] = self.flags["enable_hotkeys"] = "Y"
        self.ops = []
        self.fail_load = False
        self.wait_error = None
        self.lock = self.root / "lock"
        self.enterContext(patch.multiple(
            smoke, MODULE=self.module, parameters=lambda: self.flags, devices=lambda: [self.root],
            device=lambda: self.root, idle=lambda _: "16", call=self.call, command=self.command,
            wait_idle=self.wait, sensors=lambda _: (3200, 3100), requests=lambda _: (100,80)))
        self.enterContext(patch.object(smoke.os, "geteuid", return_value=0))
        self.enterContext(patch.object(smoke.signal, "signal"))
        (self.root / "ap_status").write_text("1")

    def command(self, *args):
        if args[0] == "systemctl":
            return "active"
        if args[2] == "srcversion":
            return "new" if args[3] == smoke.KO else "old"
        if args[2] == "vermagic":
            return smoke.os.uname().release
        if args[2] == "parmtype":
            return "enable_curve:bool"
        self.fail(str(args))

    def call(self, *args):
        self.ops.append(args)
        if args[0] == "rmmod":
            self.version.unlink()
            (self.module / "parameters/enable_curve").unlink(missing_ok=True)
            if (self.module / "parameters").exists():
                (self.module / "parameters").rmdir()
            self.module.rmdir()
        if args[0] == "insmod":
            if self.fail_load:
                raise RuntimeError("load")
            self.module.mkdir()
            self.version.write_text("new")
            (self.module / "parameters").mkdir()
            (self.module / "parameters/enable_curve").touch()
        if args[0] == "modprobe":
            self.assertEqual(set(args[2:]), {f"{k}={v}" for k, v in self.flags.items()})
            self.module.mkdir()
            self.version.write_text("old")

    def wait(self, _):
        if self.wait_error:
            raise self.wait_error

    def test_watchdog_requires_kernel_expiry_even_after_long_cleanup(self):
        for value in ("0", "2999", "6000", "3000", "3200"):
            (self.root / "curve_timeout_ms").write_text(value)
            if value in ("3000", "3200"):
                self.assertEqual(smoke.verify_expiry(self.root), int(value))
            else:
                with self.assertRaisesRegex(RuntimeError, "未确认"):
                    smoke.verify_expiry(self.root)

    def test_watchdog_io_error_preserves_original_errno(self):
        node = self.root / "curve_target"
        node.touch()
        (self.root / "manual_active").write_text("0")
        with patch.object(smoke, "pwm", return_value=(100, 100)), \
             patch.object(Path, "open", side_effect=OSError(5, "I/O")), \
             patch.object(smoke, "read", return_value="0"), \
             self.assertRaisesRegex(RuntimeError, "150/150.*Errno 5"):
            smoke.watchdog(self.root)

    def test_pending_pair_needs_two_exact_request_samples(self):
        (self.root / "manual_active").write_text("1")
        (self.root / "fan_control_raw").write_text(str(0x8004))
        sent = []
        with patch.object(smoke, "pwm", return_value=(144,149)), \
             patch.object(smoke, "requests", side_effect=[(100,80),(150,150),(150,80),(150,150),(150,150)]), \
             patch.object(smoke.time, "sleep"):
            smoke.confirm_pair(self.root, sent.append, 150, 150, True)
        self.assertEqual(sent, [0x19696] + [0x9696]*4)

    def test_preserve_hotkey_gate_during_candidate_load(self):
        with patch.object(smoke, "exercise"):
            smoke.live("16")
        self.assertIn(("insmod", smoke.KO, "enable_writes=1", "enable_curve=1", "enable_hotkeys=Y"), self.ops)

    def test_restore_after_load_failure(self):
        self.fail_load = True
        with self.assertRaisesRegex(RuntimeError, "load"):
            smoke.live("16")
        self.assertEqual(self.version.read_text(), "old")
        self.assertIn(("systemctl", "start", smoke.SERVICE), self.ops)

    def test_restore_after_interruption(self):
        with patch.object(smoke, "exercise", side_effect=KeyboardInterrupt), self.assertRaises(KeyboardInterrupt):
            smoke.live("16")
        self.assertEqual(self.version.read_text(), "old")
        self.assertIn(("systemctl", "start", smoke.SERVICE), self.ops)

    def test_never_unload_while_cleanup_unconfirmed(self):
        self.wait_error = RuntimeError("busy")
        with patch.object(smoke, "exercise"), self.assertRaisesRegex(RuntimeError, "busy"):
            smoke.live("16")
        self.assertEqual(self.version.read_text(), "new")
        self.assertEqual(self.ops.count(("rmmod", "gm6bg0q")), 1)

    def test_require_both_rpms_to_rise(self):
        with patch.object(smoke, "open", return_value=self.lock.open("a"), create=True), \
             patch.object(smoke, "watchdog"), patch.object(smoke, "pwm", return_value=(100,100)), \
             patch.object(smoke, "command") as run:
            run.return_value = "实控目标 0 CPU 76°C 4400 RPM -> raw 180  GPU 34°C 3100 RPM -> raw 180\n" * 9
            with self.assertRaisesRegex(RuntimeError, "风扇 2"):
                smoke.exercise(self.root, "16")

    def test_success(self):
        with patch.object(smoke, "open", return_value=self.lock.open("a"), create=True), \
             patch.object(smoke, "watchdog"), patch.object(smoke, "pwm", return_value=(100,100)), \
             patch.object(smoke, "command", return_value="实控目标 0 CPU 76°C 4400 RPM -> raw 180  GPU 34°C 4300 RPM -> raw 180\n" * 9):
            smoke.exercise(self.root, "16")


if __name__ == "__main__":
    unittest.main()

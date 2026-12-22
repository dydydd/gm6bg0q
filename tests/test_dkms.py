import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

EXPECTED_VERSION = "rustc 1.100.1 (20ddd0171 2026-11-25) (Arch Linux rust 1:1.100.1-2)"
WRONG_VERSION = "rustc 1.99.1 (000000000 2025-01-01) (Arch Linux rust 1:1.99.1-1)"
SCRIPT = Path(__file__).resolve().parents[1] / "build-dkms"


class DkmsBuildTest(unittest.TestCase):
    def make_fixture(
        self,
        *,
        rust_config=True,
        cmd_edition="2024",
        vermagic="6.12.1-test SMP preempt mod_unload",
        nm_output="U _RNvNtCs1234_5alloc3fmt",
        modinfo_fail=False,
    ):
        root = Path(tempfile.mkdtemp(prefix="gm6-dkms-test-"))
        self.addCleanup(shutil.rmtree, root)

        kernel = root / "kernel"
        (kernel / "include" / "config").mkdir(parents=True)
        (kernel / ".config").write_text(
            f"CONFIG_RUST={'y' if rust_config else 'n'}\n"
            f'CONFIG_RUSTC_VERSION_TEXT="{EXPECTED_VERSION}"\n'
            "CONFIG_LOCALVERSION=\"\"\n",
            encoding="utf-8",
        )
        (kernel / "include" / "config" / "kernel.release").write_text(
            "6.12.1-test\n", encoding="utf-8"
        )

        build = root / "build"
        build.mkdir()
        (build / "Kbuild").write_text("obj-m += gm6bg0q.o\n", encoding="utf-8")

        tools = root / "tools"
        tools.mkdir()
        log = root / "make.log"
        fake_make = tools / "make"
        fake_make.write_text(
            """#!/bin/sh
set -eu
printf '%s\\n' "$*" > "$FAKE_LOG"
out=""
for arg in "$@"; do
  case "$arg" in
    M=*) out="${arg#M=}" ;;
  esac
done
[ -n "$out" ]
printf 'cmd: --edition=%s\\n' "$FAKE_EDITION" > "$out/.gm6_logic.o.cmd"
printf 'vermagic=%s\\n' "$FAKE_VERMAGIC" > "$out/gm6bg0q.ko"
: > "$out/gm6_logic.o"
""",
            encoding="utf-8",
        )
        fake_make.chmod(0o755)

        fake_modinfo = tools / "modinfo"
        fake_modinfo.write_text(
            """#!/bin/sh
if [ "${FAKE_MODINFO_FAIL:-0}" = 1 ]; then
  exit 1
fi
for last in "$@"; do :; done
sed -n 's/^vermagic=//p' "$last"
""",
            encoding="utf-8",
        )
        fake_modinfo.chmod(0o755)

        fake_nm = tools / "nm"
        fake_nm.write_text(
            """#!/bin/sh
if [ "${FAKE_NM_FAIL:-0}" = 1 ]; then
  exit 1
fi
printf '%s\\n' "$FAKE_NM_OUTPUT"
""",
            encoding="utf-8",
        )
        fake_nm.chmod(0o755)

        compilers = root / "compilers"
        compilers.mkdir()
        good = compilers / "rustc-good"
        good.write_text(f"#!/bin/sh\nprintf '%s\\n' '{EXPECTED_VERSION}'\n", encoding="utf-8")
        good.chmod(0o755)
        bad = compilers / "rustc-bad"
        bad.write_text(f"#!/bin/sh\nprintf '%s\\n' '{WRONG_VERSION}'\n", encoding="utf-8")
        bad.chmod(0o755)

        env = os.environ.copy()
        env.pop("KERNELRELEASE", None)
        env.pop("KERNEL_RUSTC", None)
        env.pop("KERNEL_SOURCE_DIR", None)
        env.pop("kernel_source_dir", None)
        env["PATH"] = f"{tools}:{env.get('PATH', '')}"
        env["FAKE_LOG"] = str(log)
        env["FAKE_EDITION"] = cmd_edition
        env["FAKE_VERMAGIC"] = vermagic
        env["FAKE_MODINFO_FAIL"] = "1" if modinfo_fail else "0"
        env["FAKE_NM_OUTPUT"] = nm_output
        env["FAKE_NM_FAIL"] = "0"
        return kernel, build, good, bad, log, env

    def run_script(self, kernel, build, rustc, env, extra_args=()):
        run_env = env.copy()
        if rustc is not None:
            run_env["KERNEL_RUSTC"] = str(rustc)
        return subprocess.run(
            ["sh", str(SCRIPT), str(kernel), *extra_args],
            cwd=build,
            env=run_env,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )

    def test_success_with_appended_kernelrelease(self):
        kernel, build, good, _, log, env = self.make_fixture()
        result = self.run_script(
            kernel, build, good, env, ["KERNELRELEASE=6.12.1-test"]
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        args = log.read_text(encoding="utf-8")
        self.assertIn(f"-C {kernel}", args)
        self.assertIn(f"M={build}", args)
        self.assertIn(f"RUSTC={good}", args)
        self.assertIn("KERNELRELEASE=6.12.1-test", args)
        self.assertTrue(args.rstrip().endswith("modules"))

    def test_appended_kernelrelease_mismatch_is_rejected_without_build(self):
        kernel, build, good, _, log, env = self.make_fixture()
        result = self.run_script(
            kernel, build, good, env, ["KERNELRELEASE=6.12.1-other"]
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(log.exists())

    def test_compiler_mismatch_is_rejected_without_build(self):
        kernel, build, _, bad, log, env = self.make_fixture()
        result = self.run_script(
            kernel, build, bad, env, ["KERNELRELEASE=6.12.1-test"]
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(log.exists())

    def test_relative_compiler_override_is_rejected(self):
        kernel, build, _, _, log, env = self.make_fixture()
        result = self.run_script(
            kernel, build, Path("rustc-good"), env, ["KERNELRELEASE=6.12.1-test"]
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(log.exists())

    def test_rust_disabled_is_rejected(self):
        kernel, build, good, _, log, env = self.make_fixture(rust_config=False)
        result = self.run_script(
            kernel, build, good, env, ["KERNELRELEASE=6.12.1-test"]
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(log.exists())

    def test_wrong_edition_is_rejected(self):
        kernel, build, good, _, _, env = self.make_fixture(cmd_edition="2021")
        result = self.run_script(
            kernel, build, good, env, ["KERNELRELEASE=6.12.1-test"]
        )
        self.assertNotEqual(result.returncode, 0)

    def test_wrong_vermagic_is_rejected(self):
        kernel, build, good, _, _, env = self.make_fixture(
            vermagic="6.18.0-other SMP preempt"
        )
        result = self.run_script(
            kernel, build, good, env, ["KERNELRELEASE=6.12.1-test"]
        )
        self.assertNotEqual(result.returncode, 0)

    def test_modinfo_failure_is_not_ignored(self):
        kernel, build, good, _, _, env = self.make_fixture(modinfo_fail=True)
        result = self.run_script(
            kernel, build, good, env, ["KERNELRELEASE=6.12.1-test"]
        )
        self.assertNotEqual(result.returncode, 0)

    def test_panic_symbols_are_rejected(self):
        kernel, build, good, _, _, env = self.make_fixture(
            nm_output="U _RNvNtCs1234_5alloc9panicking5panic"
        )
        result = self.run_script(
            kernel, build, good, env, ["KERNELRELEASE=6.12.1-test"]
        )
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()

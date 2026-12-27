"""Run the actual Linux curve state machine against Rust and an in-memory EC."""
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
source = (ROOT / "linux.c").read_text()


def extract(start, end):
    first = source.index(start)
    return source[first:source.index(end, first)]


with tempfile.TemporaryDirectory() as tmp:
    code = Path(tmp) / "curve.c"
    binary = Path(tmp) / "curve"
    code.write_text((ROOT / "tests/curve.c").read_text().replace(
        "/* DRIVER */",
        extract("static void gm6_forget_curve", "static ssize_t curve_target_store")
        + extract("static int gm6_release_manual_locked", "static int gm6_release_limits_locked")
        + extract("static void gm6_manual_work", "static void gm6_teardown"),
    ))
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", str(code),
                    str(ROOT / "target/libgm6_check.a"), "-o", str(binary)], check=True)
    subprocess.run([str(binary)], check=True)

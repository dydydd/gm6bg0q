"""One-shot GM6BG0Q hardware check. No changes without explicit --live."""
import argparse
import errno
import fcntl
import os
import re
from pathlib import Path
import signal
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / "target/release/gm6bg0q"
KO = ROOT / "target/kmod/gm6bg0q.ko"
MODULE = Path("/sys/module/gm6bg0q")
SERVICE = "gm6bg0q-hotkey.service"
ARGS = ("0:90,83/80:100", "0:90,65/60:100")
PARAMS = {"enable_writes", "enable_f21", "enable_manual", "enable_limits", "enable_hotkeys"}


def require(ok, what):
    if not ok:
        raise RuntimeError(what)


def read(path):
    return path.read_text().strip()


def command(*args):
    return subprocess.check_output(args, text=True).strip()


def call(*args):
    subprocess.run(args, check=True)


def devices():
    return list(Path("/sys/bus/wmi/devices").glob("ABBC0F72-8EA1-11D1-00A0-C90629100000*/gm6bg0q"))


def device():
    found = devices()
    require(len(found) == 1, "未找到唯一的 GM6BG0Q 设备")
    return found[0]


def parameters():
    return {p.name: read(p) for p in (MODULE / "parameters").iterdir()}


def idle(dev):
    for key in ("manual_active", "boost", "pl1", "pl2", "pl4"):
        require(read(dev / key) == "0", f"{key} 非零，中止")
    if (dev / "curve_target").exists():
        require(read(dev / "fan_control_raw") == "0", "EC 手动控制字节未清零")
    for _ in range(2):
        require(bytes.fromhex(read(dev / "fan_table")) == bytes(96), "风扇表非空或长度异常")
    return read(dev / "mode_byte")


def sensors(dev):
    hw, = (dev.parent / "hwmon").glob("hwmon*")
    require(read(hw / "name") == "gm6bg0q", "hwmon 身份异常")
    rpm = tuple(int(read(hw / f"fan{i}_input")) for i in (1, 2))
    require(all(1699 <= value <= 5445 for value in rpm), f"转速超出实测范围 {rpm}")
    return rpm


def pwm(dev):
    return tuple(int(read(dev / f"{name}_fan_raw")) for name in ("cpu", "gpu"))


def requests(dev):
    pair = int(read(dev / "fan_request_raw"))
    return pair >> 8, pair & 255


def wait_idle(dev):
    until = time.monotonic() + 9
    while read(dev / "manual_active") != "0":
        require(time.monotonic() < until, "清理未确认，保留模块继续重试，请立即检查内核日志和转速")
        time.sleep(0.2)


def verify_expiry(dev):
    # The EC disable and table cleanup share gm6_lock with manual_active.
    # Measure the driver's timeout decision, not time spent behind that lock.
    wait_idle(dev)
    elapsed = int(read(dev / "curve_timeout_ms"))
    require(3000 <= elapsed < 6000, f"未确认三秒心跳超时，内核记录 {elapsed} ms")
    return elapsed


def confirm_pair(dev, send, cpu, gpu, start):
    pair = cpu << 8 | gpu
    consecutive = 0
    started = time.monotonic()
    activated = None
    while True:
        try:
            send(pair | (0x10000 if activated is None and start else 0))
        except OSError as error:
            raise RuntimeError(f"请求 {cpu}/{gpu} 失败，耗时 {time.monotonic()-started:.2f}s，{error}") from error
        if activated is None:
            activated = time.monotonic()
        require(read(dev / "manual_active") == "1", "手动模式已退出")
        require(int(read(dev / "fan_control_raw")) == 0x8004, "EC 手动控制字节与预期不符")
        actual = requests(dev)
        rpm = sensors(dev)
        elapsed = time.monotonic() - activated
        print(f"+{elapsed:.1f}s 目标 {cpu}/{gpu}  EC 请求 {actual}  PWM {pwm(dev)}  RPM {rpm}", flush=True)
        consecutive = consecutive + 1 if actual == (cpu, gpu) else 0
        if consecutive >= 2:
            return
        require(elapsed < 12, "两路请求没有连续两次匹配")
        time.sleep(0.6)


def watchdog(dev):
    node = dev / "curve_target"

    def send(value):
        data = f"{value}\n".encode()
        with node.open("wb", buffering=0) as out:
            require(out.write(data) == len(data), "sysfs 短写")

    require(max(pwm(dev)) <= 150, "初始请求超过 150，跳过分路升速")
    try:
        for index, (cpu, gpu) in enumerate(((150, 150), (180, 150), (180, 180))):
            if not index:
                print("正在暂存和核对风扇表，首次请求可能需要约 30 秒", flush=True)
            confirm_pair(dev, send, cpu, gpu, index == 0)
        # No more heartbeats. Early thermal/sensor exits must not pass as a timeout.
        started = time.monotonic()
        print("停止续期，等待内核退出和清表，清表可能需要约 25 秒", flush=True)
        elapsed = verify_expiry(dev)
        try:
            send(0xb4b4)
        except OSError as error:
            if error.errno != errno.ESTALE:
                raise
        else:
            raise RuntimeError("已过期的请求被接受")
        print(f"内核心跳超时 {elapsed} ms，含清表共 {time.monotonic()-started:.2f}s，过期更新已拒绝", flush=True)
    finally:
        if read(dev / "manual_active") != "0":
            try:
                send(0)
            except OSError as error:
                if error.errno not in (errno.ESTALE, errno.ENODATA):
                    raise
            wait_idle(dev)


def exercise(dev, mode):
    require(idle(dev) == mode, "加载后模式变化")
    print("接管前 EC 请求", requests(dev), "PWM", pwm(dev), "RPM", sensors(dev), flush=True)
    with open("/run/gm6bg0q.lock", "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        watchdog(dev)
    require(idle(dev) == mode, "超时后模式变化")
    for _ in range(12):
        if max(pwm(dev)) <= 150:
            break
        time.sleep(1)
    require(max(pwm(dev)) <= 150, "自动调速请求仍高，跳过第二轮")
    baseline = [sensors(dev) for _ in range(3)]
    print("固件自动调速 RPM", baseline, flush=True)
    print("第二轮含暂存、9 秒实控和清表，请等待约一分钟", flush=True)
    result = command(CLI, "curve-run", *ARGS, "9")
    print(result, flush=True)
    rows = [re.findall(r"(\d+) RPM", line) for line in result.splitlines() if line.startswith("实控目标 ")]
    require(len(rows) == 9 and all(len(row) == 2 for row in rows), "采样不足")
    for channel in range(2):
        require(min(int(row[channel]) for row in rows[-2:]) > max(r[channel] for r in baseline),
                f"风扇 {channel + 1} 未观察到持续升速")
    require(idle(dev) == mode, "正常结束后模式变化")
    print("两路 RPM 均升高，已退出手动控制，两遍风扇表均为零", flush=True)


def restore(previous, version, candidate, active, mode):
    if MODULE.exists() and read(MODULE / "srcversion") != version:
        require(read(MODULE / "srcversion") == candidate, "模块被外部替换，停止自动卸载")
        if (MODULE / "parameters/enable_curve").exists():
            # A failed probe did not expose a device to write. Never unload
            # an active owner just to make the service appear healthy.
            if devices():
                wait_idle(device())
        call("rmmod", "gm6bg0q")
    if not MODULE.exists():
        call("modprobe", "gm6bg0q", *(f"{k}={v}" for k, v in previous.items()))
    require(read(MODULE / "srcversion") == version and parameters() == previous, "原模块或参数未恢复")
    if active:
        call("systemctl", "start", SERVICE)
        call("systemctl", "is-active", "--quiet", SERVICE)
    dev = device()
    require(idle(dev) == mode, "恢复后模式异常")
    if active:
        require(read(dev / "ap_status") in ("1", "5", "129"), "热键 AP 未恢复")
    print("已核对原模块、参数、服务和自动模式，RPM", sensors(dev), flush=True)


def live(mode):
    require(os.geteuid() == 0, "--live 需要 root")
    previous = parameters()
    require(previous.keys() == PARAMS and previous["enable_f21"] == "N",
            "仅支持未启用 F21 的已知旧模块")
    version = read(MODULE / "srcversion")
    require(command("modinfo", "-F", "srcversion", "gm6bg0q") == version and version,
            "磁盘与运行中的旧模块不一致")
    candidate = command("modinfo", "-F", "srcversion", KO)
    require(candidate and candidate != version, "候选模块与原模块版本无法区分")
    require(command("modinfo", "-F", "vermagic", KO).split()[0] == os.uname().release,
            "候选模块内核版本不匹配")
    require("enable_curve:bool" in command("modinfo", "-F", "parmtype", KO).splitlines(),
            "候选模块缺少曲线支持")
    svc = command("systemctl", "show", "-p", "ActiveState", "--value", SERVICE)
    require(svc in ("active", "inactive"), "热键服务状态异常")
    active = svc == "active"
    ap = read(device() / "ap_status")
    print("原模块", version, previous, "热键服务", svc, "AP", ap, flush=True)

    def interrupt(*_):
        raise KeyboardInterrupt

    signals = (signal.SIGTERM, signal.SIGINT, signal.SIGHUP)
    for sig in signals:
        signal.signal(sig, interrupt)
    try:
        if active:
            call("systemctl", "stop", SERVICE)
        require(idle(device()) == mode, "切换前状态变化")
        call("rmmod", "gm6bg0q")
        call("insmod", KO, "enable_writes=1", "enable_curve=1",
             f"enable_hotkeys={previous['enable_hotkeys']}")
        require(read(MODULE / "srcversion") == candidate, "加载的候选模块版本不符")
        candidate_ap = read(device() / "ap_status")
        print("候选模块", candidate, "AP", candidate_ap, flush=True)
        require(ap == candidate_ap, "候选模块 AP 与测试前不一致")
        exercise(device(), mode)
    finally:
        for sig in signals:
            signal.signal(sig, signal.SIG_IGN)
        restore(previous, version, candidate, active, mode)


def main():
    os.environ["PATH"] = "/usr/bin"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true", help="临时替换模块并实际升速，结束恢复旧模块")
    args = parser.parse_args()
    call(CLI, "curve-check", *ARGS, "1")
    mode = idle(device())
    print("初检通过，模式字节", mode, "两遍风扇表均为零", flush=True)
    if args.live:
        since = int(time.time())
        try:
            live(mode)
        except (RuntimeError, OSError, subprocess.CalledProcessError) as error:
            if isinstance(error, subprocess.CalledProcessError) and error.stdout:
                print(error.stdout, flush=True)
            raise SystemExit(f"短测失败，{error}") from error
        finally:
            print("本次内核风扇诊断", flush=True)
            try:
                subprocess.run(["journalctl", "-k", "-b", "--no-pager", "--since", f"@{since}",
                                "--grep", "gm6bg0q: (fan |ECRR )|curve (start|refresh|guard|cleanup|heartbeat|request|AP)|failed to release manual fan",
                                "-n", "24", "-o", "short-precise"], check=False, timeout=5)
            except (OSError, subprocess.TimeoutExpired) as log_error:
                print("无法读取日志", log_error)


if __name__ == "__main__":
    main()

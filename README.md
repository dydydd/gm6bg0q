# 蛟龙 16K · GM6BG0Q

[![CI](https://github.com/dydydd/gm6bg0q/actions/workflows/ci.yml/badge.svg)](https://github.com/dydydd/gm6bg0q/actions/workflows/ci.yml)

机械革命蛟龙 16K 的实验性 Linux 驱动、命令行工具和图形控制中心。仅对 **GM6BG0Q / BIOS N.1.19MRO15** 开发和验证。驱动默认只读，写入功能需要单独开启。

![GPUI 控制中心实机读数](docs/overview.png)

- [GPUI 控制台](desktop-gpui/README.md) 支持性能档位、强冷、键盘背光与单区动态 RGB、充电策略、Fn 锁和电源选项。自定义风扇曲线支持本地编辑、预览和确认后限时试运行，性能页支持实时功耗、受限 CPU 功耗覆盖与临时启停 Dynamic Boost 服务。
- [Arch 用户仓库候选包](packaging/aur/README.md) 提供固定源归档的 DKMS 和 GPUI 构建配方，可本地构建，尚未发布到 AUR。
- [实机验证范围](docs/hardware.md) 记录了模式键、BIOS 档位、显卡路由和未验收的功能。
- [构建与检查](#构建与检查) · [验收和回退](#分阶段验收和回退) · [开源协议与上游来源](NOTICE.md)

**旧版迁移提醒**

社区旧控制台 r1628 和候选 r1635 使用了错误的 UEFI 性能档偏移。请保持旧热键服务禁用，不要用旧版切档。

Rust Edition 2024 同时用于用户态、内核逻辑和测试。内核部分通过 Kbuild 注入
`no_std`。Linux 的 WMI、ACPI、输入、hwmon 和 sysfs 注册仍由
[linux.c](linux.c) 提供。Rust 实现请求编码、校验、传感器解码、寄存器事务、
快捷键识别和命令行。无需 tccd。模块不提供 `/dev/tuxedo_io` 兼容接口。

## 构建与检查

在本目录运行。命令行和内核核心无第三方 Cargo 依赖，使用支持 Edition 2024、let chains 和
`File::try_lock` 的工具链。本机用户态使用 rustc 1.99.1。内核构建用
`CONFIG_RUST=y` 的 7.3.9-arch1-1 头文件和与其配置完全匹配的 Arch rustc 1.101.0。

```sh
make check
make cli
make module KERNEL_RUSTC=/path/to/matching/rustc
```

`make check` 运行格式检查、Rust 测试、Clippy 和 C 模拟总线。模拟总线使用同一份
`gm6_logic.rs` 在用户态重新编译，无法验证内核回调的实际时序。模块构建检查
编译器版本、实际 Edition 参数和 Rust 对象的 panic 引用。模块位于
`target/kmod/gm6bg0q.ko`，命令行位于 `target/release/gm6bg0q`。这些目标不安装或加载模块。

包含在 `make check` 中的 `tests/test_ap.py` 提取内核中的热键标志处理函数，用模拟总线验证回读和失败恢复。

已有三档的完整 efivarfs 备份时，可离线回放九种转换。样本包含固件私有字段，留在仓库之外。

```sh
cargo run --offline --locked --example check_profiles -- office.efivar balance.efivar turbo.efivar
```

### Arch Linux 实验包

在 `packaging/` 目录选择一种构建方式。两种包提供相同的 `/usr/bin/gm6bg0q` 和
服务单元。滚动更新的系统优先选择 **DKMS**。两者互斥，均提供带版本号的
`gm6bg0q-cli`，可满足新版 GPUI 控制台的依赖。安装时不会加载模块或启用服务。

- `makepkg -p PKGBUILD.kernel` 构建固定内核版本的预编译包，要求
  `linux=7.3.9.arch1-1` 和对应头文件。构建时可用 `KERNEL_RUSTC` 指向匹配的编译器。
  包的精确版本依赖会阻止升级到其他内核，不能只去掉依赖或强行跳过检查。
- `makepkg` 构建 DKMS 源码包。DKMS 在安装和升级时使用的 rustc 必须匹配目标内核。
  本机默认 rustup 的 1.99.1 会触发 E0514，隔离构建已使用 Arch 1.101.0。
  单独把路径设置给 makepkg 不会改变随后系统 DKMS 钩子的执行环境。

DKMS 的 `build-dkms` 会读取目标头文件的 `.config` 和 `include/config/kernel.release`。
编译器的完整版本字符串必须一致。按顺序查找
`/opt/gm6bg0q/rust/<版本>/usr/bin/rustc`、`/opt/gm6bg0q/rust/usr/bin/rustc`
和非 rustup 代理的普通文件 `/usr/bin/rustc`。拒绝不匹配的版本，检查 Edition、panic
符号及模块目标内核。调试构建可显式传入可信的绝对路径 `KERNEL_RUSTC`。
系统 DKMS 使用的工具链必须由 root 管理，不要指向用户目录。

本机内核使用 Arch 的 rust 1:1.101.0-1。可将该官方包放在临时配方目录，
命名为 `rust.zst`，用 `makepkg -p PKGBUILD.rust` 校验哈希并生成独立编译器包。
它不会替换 rustup。内核升级前还需核对新头文件需要的编译器和内核接口。
版本变化时须准备匹配的工具链，保留可用的旧内核和包。构建不会自动下载编译器。

#### 从固定内核包迁移到 DKMS

先保存当前的内核、头文件、预编译驱动包和启动配置。核对当前内核与目标内核的
`CONFIG_RUSTC_VERSION_TEXT`。如果两者都使用上面的 Arch 编译器，且系统使用
rustup，可将独立编译器包与 DKMS 包放在同一目录一次安装。以下示例适用于
旧包 `gm6bg0q-experimental-linux` 与两份包文件都已核对的情况。

```sh
sudo pacman -U ./gm6bg0q-rust-1.101.0-1-x86_64.pkg.tar.zst ./gm6bg0q-experimental-0.3.1-2-x86_64.pkg.tar.zst
dkms status -m gm6bg0q -k "$(uname -r)"
modinfo -k "$(uname -r)" -n gm6bg0q
```

允许 pacman 在同一事务中替换旧驱动包，无需事先卸载或热切换。确认当前内核
显示 `installed`，且模块路径在 `updates/dkms` 下，再执行 `sudo pacman -Syu`。
若 pacman 列出了其他意外移除项，请取消事务。若已安装依赖固定驱动包的旧 GPUI 包，
还需在同一事务中升级该控制台的打包版本。

升级完成后，从 `/usr/lib/modules/*/pkgbase` 中找到内容为 `linux` 的目录。
使用该目录名作为目标版本，运行 `dkms status` 和 `modinfo -k 目标版本 -F vermagic gm6bg0q`。
此时 `uname -r` 仍为运行中的旧内核。检查目标版本的 DKMS 安装状态、模块版本、
显卡驱动以及启动镜像生成日志。若任一环节失败，先修复或恢复匹配的旧包，再重启。

### 图形控制中心

优先使用 [GPUI 版本](desktop-gpui/README.md)。在仓库根目录运行以下命令可离线演示界面，首次下载依赖需要网络。演示模式的更改只保存在内存中。

```sh
GM6BG0Q_MOCK=1 cargo run --locked --manifest-path desktop-gpui/Cargo.toml
```

实机模式下，先准备匹配的驱动和 CLI 0.3.1。GUI 以普通用户运行，请勿以 root 身份启动。确认写入后，Polkit 只调用已安装的 `/usr/bin/gm6bg0q`。Arch 打包配方为 `packaging/PKGBUILD.center-gpui`，需预先运行 `cargo fetch --locked --manifest-path desktop-gpui/Cargo.toml`。

`desktop/` 是单独的 Rust 2024 和 GTK4 项目。准备 GTK4 开发文件及 Cargo.lock
列出的依赖缓存后，在 `packaging/` 运行 `makepkg -p PKGBUILD.center`。
它可配合本机 0.1.0-4 及0.2.1 版命令行使用。普通用户运行 `gm6bg0q-center`。
每三秒通过 `/usr/bin/gm6bg0q` 读取状态，普通硬件写入在点击后才请求 pkexec 授权。
档位切换仅修改 EC。颜色标签记录本次选择，充电选项表示固件档位。
图中温度和转速条使用固定显示刻度，不能用来判断硬件上限。

### KDE 触摸板与合盖睡眠

`gm6bg0q touchpad status` 只反映内核开关。KDE 可以独立关闭触摸板。
0.2.1 控制中心会检查 KWin 会话中触摸板的名称、事件节点、厂商和产品编号。
内核与 KDE 都打开时才显示已开启。关闭仅切换 KWin 的设备属性，KDE 会记住更改。
开启时如果内核已禁用，先请求授权解除内核禁用并回读，再按需打开 KWin。
未连接到预期的 KDE 服务、匹配到多个设备或读取失败时停用触摸板按钮。
非 KDE 且没有 KWin 时沿用原来的内核开关。

合盖事件由桌面电源管理处理。外接屏使用时，PowerDevil 可能会按当前配置忽略合盖。
`gm6bg0q lid` 分别显示当前动作、屏幕及上盖状态、内核挂起统计和本次开机已有记录。
旧的拦截日志可能在改动设置之后仍然可见。命令不更改设置，不会触发睡眠。

### 只读验收命令

| 命令 | 范围 |
| --- | --- |
| `gm6bg0q check` | 核对 WMI 绑定、冲突模块、热键服务、AP 标志、EC 档位、固件布局和传感器。临时档位可与 BIOS 不同 |
| `gm6bg0q policy` | 查看 EC 覆盖、CPU0 调速和独立服务配置，调用 nvidia-smi 读取显卡数据。可能唤醒独显，缺失字段显示 unknown |
| `gm6bg0q check-keys` | 按提示间隔两秒短按三次实体模式键。现有热键服务切换 EC，程序只检查计数、档位、非模式位、PL 和整份固件变量。失败后检查当前档位，不自动回写 |
| `gm6bg0q watch-resume 180` | 等待用户手动挂起。内核成功计数增加才比较档位、强冷、充电、Fn 锁、亮度、PL、AP 就绪、热键服务与完整固件变量。恢复宽限五秒，温度与转速只报告 |

本机 0.1.0-4 已经重启自动接管，用户通过 0.2.0 控制中心确认背光亮度、单色灯效、Fn 锁和强冷正常。
修正 KDE 设置后，用户已确认触摸板与外接屏合盖睡眠正常。0.1.0-3 的三次实体键记录
需与新版验收分开看。这些诊断命令都不写入设置。系统服务和配置不能证明实时 SMU 上限。

### 0.3.1 诊断命令

本次只更改命令行。以下示例使用本地预览文件 `./gm6bg0q`，同名的旧安装版不能识别这些新命令。

| 命令 | 观察内容 |
| --- | --- |
| `./gm6bg0q boost 10` | 每约两秒读取交流电、Dynamic Boost 支持、服务状态、实际功率、当前上限、默认值、最大值、利用率与温度。可能唤醒独显，不启动负载 |
| `./gm6bg0q mux` | 读取 BIOS 保存的图形模式，比对内屏连接的显卡，另列内屏是否启用。未知值不套用映射 |
| `./gm6bg0q mux compare A B A2` | 比对同一 BIOS 的三份原始 efivarfs 文件。文件必须独立、含前四字节属性，A2 须逐字节恢复 A，B 只允许文件 0x66 在 0 与 1 之间变化。离线文件不带 DMI 证明，只报告差异 |
| `./gm6bg0q curve '0:30,55/50:45,75/70:80,85/80:100' '0:30,50/45:50,70/65:80,80/75:100' 10` | 每秒按实测温度模拟 CPU 和 GPU 各自的档位，同时列出实测 RPM。省略秒数时仅检查并列出两条曲线 |
| `./gm6bg0q charge-watch 7200` | 每 15 秒采样当前充电档、交流电、状态、容量及电流。省略秒数只采一次，可在自然充电期间保存输出 |
| `./gm6bg0q charge-ec` | 可选的特权只读请求。需要 acpi_call 的访问权限，通过 /proc/acpi/call 请求固定的 ECRR 读方法。双读不一致、项目号或充电档不符即拒绝 |
| `./gm6bg0q lid` 和 `./gm6bg0q lid-events` | 查看挂起成功、失败计数和最近错误，再比对本次开机可见的合盖、开盖、KDE、内核 PM 记录和警告。进入和退出记录只计尝试 |

**功耗监测。** `gm6bg0q boost` 使用 NVIDIA 的 `enforced.power.limit` 读取执行上限。此机 580.196.11 的 `power.limit` 返回 N/A，执行上限与详细报告均为 115 W。默认 115 W、最大 140 W 不代表可以手动调节。本机 NVML 功耗管理模式和软件上限查询均不支持。没有开放 GPU 固定功率写入。

`sudo gm6bg0q cpu-power` 每两秒报告一次 package-0 的平均瓦数，最多 1800 次。GPUI 可按需单独授权此命令，不改变 sysfs 权限。CPU 覆盖与启动 Dynamic Boost 互斥。CPU 覆盖需要交流电和已停止的 nvidia-powerd，释放时无此限制。GPUI 使用 35–80 W 的 PL1、PL2 和固定 100 W 的 PL4。桌面操作与恢复方法见 [功耗管理](desktop-gpui/README.md#功耗管理)。

**服务控制单独触发。** `boost start` 和 `boost stop` 会请求 systemd 临时启动或停止 nvidia-powerd，不设置开机自启。启动要求唯一一块 NVIDIA 卡明确报告支持、交流电在线、服务已加载且未被屏蔽。服务成功运行也需要结合负载和 CPU 策略判断效果。没有写入 nvidia-smi 功率上限。该命令不同于风扇强冷 `fan boost`。参见 [NVIDIA 580 系列说明](https://download.nvidia.com/XFree86/Linux-x86_64/580.196.11/README/dynamicboost.html)。

**图形模式已通过本机 BIOS 对照。** 仅针对 GM6BG0Q / N.1.19MRO15。三次独立启动选择独显直连、MSHybrid、独显直连，UniWillVariable 只有数据 0x62（文件 0x66）变化，依次为 1、0、1。内屏 eDP 的已连接端和内核主控制台均依次归属 NVIDIA、AMD、NVIDIA。复原样本与初始样本 184 字节完全一致。三次内屏均未启用，实际点亮输出待验。查询不写固件。另有[实验性图形模式切换](docs/mux-switch.md)，需本机三份受保护的对照文件，Linux 写入未实机验收。详见[本机记录](docs/hardware.md#独显直连)。

**曲线预览。** `curve` 保留原有只读语义。首档为 `0:占空比`，后续各档为
`升档温度/降档温度:占空比`，温度单位 °C。达到升档温度时加档，降至降档温度时减档。
每路 2 至 16 档，阈值和占空比不递减，末档 100%。GPUI 默认只编辑和预览，可单独确认试运行。

本机原厂 Turbo 记录能比对 76 个写入位置。两个保留位置不计入写入，另有 18 个位置缺少证据。
Linux 三档的 96 字节表均为零，自动调速仍在工作。`fan_table` 只读，手动控制期间返回忙。
不补写原厂表。下面的只读演练使用实控算法和实测温度，不检查 EC 写入能力。

```sh
target/release/gm6bg0q curve-check '0:50,70/65:75,83/80:100' '0:50,50/45:75,65/60:100' 5
```

**充电读数分开解释。** 充电档由 0x7A6 的位 5:4 给出。原厂 ECSpec 指向的 0x7B9 低七位在本机 DSDT 称为 CGLM，1 到 99 时 _BST 将状态位 0x08 置位。_BST 和 ECBE 在 ISDB=1 且周期计数小于 50 时会换算电量与满充容量。full_design_permille 只表示满充容量与设计容量的千分比。仅在同档、持续接电、电量先确实上升，再转为 Full 或 Not charging，电量低于 100%、没有正电流读数，电量和百分比稳定至少 120 秒时标出候选值。该观察不能排除温控等其他原因。换档、断电、采样中断会使证据失效。独立重复充电验证前不公布各档阈值。未使用与 DBD1 冲突的 0x7D0。

**上盖日志。** [Linux 7.3 ACPI 按钮驱动](https://github.com/torvalds/linux/blob/v7.3/drivers/acpi/button.c#L220-L240) 对超过报告间隔的重复状态使用 pr_warn_once。同机 DSDT 的 _Q16、_Q19 和 _WAK 均可能更新缓存并通知，_LID 返回缓存。日志无法定位具体方法。诊断不更改内核参数，不屏蔽警告。

### 可选触摸板恢复

触摸板恢复单元需要 `/etc/gm6bg0q/touchpad-restore` 标记文件。
udev 仅在标记存在时请求恢复。开机和睡眠恢复还需启用
`gm6bg0q-touchpad-restore.service`。两者都要求新驱动绑定并允许写入。
验收前不要启用。测试包未签名，未验证强制模块签名的内核。

## 使用边界

- `gm6bg0q firmware` 读取固件保存档位。`gm6bg0q touchpad status` 读取内置
  UNIW0001:00 093A:0255 的内核 inhibited 属性。这两条无需新模块。
- `gm6bg0q gpu` 无需加载模块，读取 eDP 连接、输出启用状态、显卡 vendor、
  交流电和 NVIDIA 驱动报告的 Dynamic Boost 支持。只有已连接且已启用的
  内屏才显示当前输出归属。服务进程可见性和功能支持都不能证明动态功耗已生效。
- 其余功能要求新模块绑定事件设备 ABBC0F72。它与原版 `uniwill_wmi` 竞争同一设备。
  无自动加载别名。加载成功后仍须检查绑定，单凭 lsmod 无法确认工作状态。
- `gm6bg0q status` 读取 EC 当前档位、PL 覆盖、强冷、充电、Fn 锁、背光、通电开机、
  USB 供电和按键计数。分项读取可能跨越一次按键，`cpu_fan_raw` 和 `gpu_fan_raw`
  是原始刻度。用 `gm6bg0q sensors` 查看温度和双风扇 RPM。
- 默认 `enable_writes=0`。实验写入需要模块加载时显式启用，内核 sysfs 写入还要求
  CAP_SYS_ADMIN。命令行写入通过 /run 下的锁串行化。通用 WMI 写入不向用户开放。
- 实体模式键需要显式加载参数 `enable_writes=1 enable_hotkeys=1`。本机诊断时，
  将 EC `0x0741` 的最低位置为 1 后，两次都收到了 `0xB0` 按键事件。
  驱动通过 ECRR 和 WMI 核对原值，只接受 0、1、4、5、128、129。
  本机另一次预检读到 4。驱动只改最低位，4 会变为 5，保留其余位。
  若加载前最低位已置位，驱动不接管该位。挂起和退出时只释放自己设置并核验过的最低位。
  本机曾在启用后从 5 变为 1，变化原因未确定。初值为 0 或 4 时，若除最低位外仅
  bit 2 发生变化，驱动通过 ECRR 和 WMI 再次核对，读数稳定才按当前值释放最低位，
  保留 bit 2 的最新状态。初次设置失败时仍按完整目标值判断能否回滚。
  唤醒后重新检查。只读模式下可查看 `mode_key`，固件可能不发送按键事件。
- `mode office|balance|turbo|cycle` 只改 EC 档位，保留强冷状态。gaming 是 Balance
  的兼容名称。`mode … --persist` 才保存到固件。只接受属性 7、项目号 16、
  含属性共 184 字节的已知布局，数据偏移 0x2F 对应文件 0x33，依次为 0、1、2。
  不迁移 0x52。写前比较全量内容，单次写入并回读，使用 lsattr 和 chattr 恢复原有
  immutable 标记。外部写入与断电无法靠进程锁完全防止。出现未确认结果应暂停操作并复核。
- `restore` 将已知固件档位恢复到 EC，不写固件。`listen` 监听模式键计数并做
  350 ms 防抖。启动监听需要上述两个参数均为 Y 且 `ap_status` 为 1、5 或 129。
  默认只切换 EC。只有显式 `listen --persist` 才尝试保存每次切档。
  [源码模板](gm6bg0q-hotkey.service) 使用 `/usr/local/bin/gm6bg0q`，
  安装包改为 `/usr/bin/gm6bg0q`。服务默认禁用，启动后固件目录只读。
- `fan boost|auto` 只置清强冷位。`reset-tdp` 只清除完整的 35/35/215、80/80/215、
  95/95/215 旧覆盖，无法辨别手动设成同值的情况。全零无操作，其他组合拒绝。
  这些覆盖与独立的 CPU SMU 策略不同。
- `charge high-capacity|balanced|stationary` 选择充电策略，停充百分比未知。
  `fn-lock`、`ac-auto-boot`、`usb-powershare` 接受 on 或 off。
  `brightness 0..4` 和 `rgb RRGGBB` 提交异步请求，颜色量化后全零会被拒绝。
  USB 供电和 RGB 应用位共用寄存器，应用期间拒绝更改供电。
- `touchpad on|off|toggle` 只改变当前内核状态。追加 `--persist` 才会保存
  到 root 专用的 `/var/lib/gm6bg0q/touchpad`；`touchpad restore` 读取该偏好，
  缺失时跳过。临时命令不清除已保存的偏好。
  `enable_f21=1` 单独启用 i8042 组合键到 F21 的转换。默认关闭，转换后由桌面接收，
  不会自行切换触摸板。Fn、亮度、飞行模式等按键会发送 input 事件。
- 睡眠唤醒只尝试恢复本次绑定后明确设置成功的充电、Fn 锁、亮度和 RGB。
  电源插拔只恢复充电和灯光。不会利用这些事件改写固件、模式、强冷位或重新启用手动风扇。
- 尚未移植跨机型 ABI 和风扇表写入编辑器。新诊断位于命令行，未增加显卡寄存器或固定 GPU 功耗上限写入。

## 独立受控的实验选项

以下操作对散热和稳定性有影响，不能用来验证原厂功耗上限。以下选项默认关闭，
均需同时开启 `enable_writes`。测试前记下原有寄存器和温度，备好恢复路径。

| 命令 | 额外模块参数 | 约束和退出方式 |
| --- | --- | --- |
| `fan manual CPU GPU` | `enable_manual=1` | 两路各 50–200 原始刻度，拒绝强冷和非空表。用 `fan release` 退出 |
| `curve-run CPU GPU seconds` | `enable_curve=1` | 曲线限时运行，正常退出主动释放，失联由内核超时处理 |
| `tdp PL1 PL2 PL4` | `enable_limits=1` | PL1 为 35–95，PL2 为 PL1–95，PL4 为 100–215。用 `tdp release` 退出 |

手动风扇依照旧驱动的双区格式暂存 96 字节表，逐项核对后才启用。
内核计划在 10 秒后退出手动控制，工作队列延迟、总线故障或系统挂起都可能影响实际耗时。
退出先核对自动模式，再清理由本次操作写入的内容。出现回滚未确认时暂停其他写入并检查
`manual_active`、风扇转速和温度。这个选项不会推算或导入 Windows 曲线。

功耗限制只从全零开始，已有覆盖时拒绝。释放只针对本模块本次管理的值。
输入范围来自旧实现，实际热验证范围见[本机记录](docs/hardware.md)。
不要将参数边界当作持续负载建议。单次手动风扇与 TDP 覆盖仍未在新模块上进行实机写入验收。

### 限时风扇曲线（实验功能）

[GM6BG0Q 单机短测](docs/gm6bg0q-curve-smoke.md)已验证临时模块分路升速、三秒失联退出和清表。
GPUI 在风扇页提供单独的九秒试运行，要求已安装支持此协议的 CLI 和已开启曲线入口的模块。
用户反馈 GPUI 九秒试运行正常。持续负载和真实过热保护仍待验证。

`curve-run CPU GPU seconds` 使用与 `curve-check` 相同的参数。要求 1–3600 秒，不能持久化。
两路最低 50%，按百分比乘 2 转换为原始请求值。命令行在本次运行中保留启动前各自的请求值下限。
CPU 要在 87°C 前、GPU 要在 70°C 前达到 100%。这两个退出点取自本机 Turbo 记录的满速档，
属于软件策略。两路转速必须在本机旧驱动采样范围 1699–5445 RPM 内。超出采样范围的健康风扇也会触发退出。

首次启动要求无强冷、功耗覆盖或其他手动控制，且表和控制字节均为零。先按旧驱动 universal
手动格式暂存整张表，启用前再次检查温度和转速。后续只更新变动的通道，分别核对表项和请求值。
RPM 独立测量。`fan_control_raw` 通过 ECRR 回读 0x07c5 和 0x07c6，前者为高字节。
短测要求控制中为 0x8004，释放后清零。内核 `curve_target` 仅对启用写入和曲线的管理员开放，十进制值的低两字节
依次为 GPU、CPU，位 16 标记新会话。只有启动进程能续期和写 0 退出。CLI 持有控制锁期间
热键服务跳过切档。不要同时运行其他 EC 写入程序。

本机写入 150/150 后，WMI 窗口 0x1804 和 0x1809 先读到 149/149，约 1.4 秒后
CPU 窗口读到 144。此时 ECRR 的请求读数仍为 100/80。因而窗口只做范围检查。
表项与控制位必须始终精确匹配。只读 `fan_request_raw` 的高低字节分别取
ECRR 0x0461 和 0x0469。旧驱动本机实测在 9–10 秒后核对这两处与实际 RPM。
当前按 10 秒设置单独的确认期限。续期不延长期限，到期仍不匹配、已确认的通道偏离、
确认前请求换档或提前结束时，驱动退出并返回错误。单机短测已确认升速，十秒不匹配退出由模拟测试覆盖。

内核约每秒独立检查一次。温度越界、采样失败、转速异常、目标不一致、写入失败或三秒未续期时
停止手动控制。正常结束主动释放，进程被杀由内核超时处理。挂起前释放，唤醒后不自动接管。
总线故障或工作队列延迟会影响时序。清理失败时驱动保持占用并重试，保留无法确认归属的字节。
若 `manual_active` 持续为 1，请停止负载，查看温度、RPM 和内核日志，勿强卸载正在重试的模块。

**本机短测。** 仅用于已安装含只读 `fan_table` 的旧模块、未启用 F21 且可回载同版磁盘模块的环境。
先运行 `make check cli` 和匹配当前内核的 `make module`。在空闲状态、可用本地终端和恢复材料齐备时执行。
第一条命令仅读取。第二条会临时停止热键服务，卸载旧模块并加载构建目录中的候选模块，
分路升速检查回读，停止续期后检查释放，再运行九秒实控并比较两路 RPM。
本机 WMI 每次读取约 55 ms，暂存核对约需半分钟，清表还需二十多秒。心跳从接管成功时起算。
续期仍须在旧期限内完成。手动模式下部分已知地址使用 ECRR 读取，写入继续走 WMI。
候选模块沿用之前的 `enable_hotkeys`，核对 AP 状态，热键服务在测试期间保持停止。
读写报错不重试写入。每档要连续两次读到正确的 EC 请求，才进入下一档。
短测检查内核记录的 `curve_timeout_ms`，该值只在心跳超时触发时记录，排除清表耗时。
失败时脚本提取本次内核诊断，包含失败地址、预期值和实际值或传输错误。
正常结束或可恢复的异常退出时回载旧模块、参数和原服务状态，复核自动模式和空表。
若清理无法确认，将保留候选模块重试。测试不会安装软件包、修改引导或开机配置。

```sh
python3 -I tests/curve_smoke.py
sudo python3 -I tests/curve_smoke.py --live
```

## 分阶段验收和回退

1. 保留能启动旧内核和旧驱动的引导项、原安装包及固件备份。不要在当前图形会话内
   热卸载输入驱动。准备单次测试引导，确保原驱动未占用目标设备，避免其他 EC 写入者。
2. 先用默认只读参数测试，核对实际 WMI 绑定、启动日志、`status`、`sensors`、模式键计数。
   只读时计数为 0 仍需在启用热键后单独验证。不要同时运行两套热键服务。
3. 只读结果一致后再分开验证写入。先选临时档位再恢复，逐次核对模式掩码、强冷位和三项 PL。
   不为测试功耗恢复而人为制造高功耗覆盖。单独验收背光、触摸板、F21 和休眠。
4. 保存档位放在最后，先备份并核对 immutable。保存后比较整份变量、重启核对 BIOS
   和 EC，最后恢复初始选择。原始非目标字段若有差异，停止测试并保留证据。
5. 异常时回到原引导项及已核验的驱动，停用试验服务。旧控制台修复前继续通过 BIOS 切档。
   不根据旧代码的 0x52 数值写回整份 NVRAM。

## 单区动态灯效

控制台「键盘灯效」可选择呼吸、双色渐变、循环变色，基色与静态色板独立。仅预览在屏幕上模拟全亮度，不需要授权。实控须先开背光、退出手动风扇并启用驱动写入。确认后运行 24 秒，可点「停止灯效」。一轮 12 秒，整块键盘同步变色。实体颜色无法回读，需目视验收。

```sh
gm6bg0q rgb-preview fade 22d3ee fb7185 24
# 下列命令会实际写键盘颜色
sudo gm6bg0q rgb-effect breathe 22d3ee fb7185 12
sudo gm6bg0q rgb-effect fade 22d3ee fb7185 24
sudo gm6bg0q rgb-effect cycle 22d3ee fb7185 12
```

两个颜色都使用六位十六进制，第二色仅用于渐变。限时 5–120 秒，每次提交后至少间隔 500 毫秒，慢响应会跳帧。正常到时或控制台管道关闭时尝试提交基色，亮度不变。写入失败、设备忙或强制终止时可能停在中间色，可待状态正常后手动重新设置静态色。实机动态效果待验证。

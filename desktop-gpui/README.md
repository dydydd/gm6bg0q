# GM6BG0Q GPUI 控制中心 0.2.0

Rust Edition 2024 + `gpui-kit` 0.13 的蛟龙 16K（GM6BG0Q）桌面控制中心。包含概览、性能、风扇曲线、键盘灯效、电源与接口、只读诊断六个页面。界面使用暗色炭灰蓝底、青色/薄荷/薰衣草强调色，图标来自 `gpui-kit-assets` 完整图标集，并使用可滚动响应式布局。

> 这是控制台本身，不会安装、修改或替换 GTK 主题；GTK 应用保持原样。

## 仓库布局

```text
desktop-gpui/                 # 本目录：Cargo 工程
  Cargo.toml
  Cargo.lock
  README.md
  src/
  fixtures/
packaging/                    # 与 desktop-gpui/ 平级
  PKGBUILD.center-gpui
  io.github.gm6bg0q.Center.GPUI.desktop
```

`packaging/PKGBUILD.center-gpui` 默认从 `$startdir/../desktop-gpui` 构建；如果打包系统把文件平铺到同一目录，则回退到 `$startdir`。打包时尊重外部设置的 `CARGO_TARGET_DIR`。

## 构建

使用 Rust 1.101.0，Linux 需要 XKB、XCB、Wayland、FreeType、Fontconfig 和 Vulkan 的开发文件。完整依赖见 [CI](../.github/workflows/ci.yml)。首次构建需下载 Cargo.lock 中锁定的依赖。以下命令从仓库根目录开始。

```sh
cd desktop-gpui
export RUSTFLAGS="-C link-arg=-fuse-ld=bfd"
cargo fetch --locked
cargo fmt --all --check
cargo test --offline --locked
cargo build --release --offline --locked
```

运行时使用 `gm6bg0q` 0.3.1 或更新版本读取完整面板。在未安装驱动的开发机上使用 `GM6BG0Q_MOCK=1` 预览。以下示例均从仓库根目录开始。

## 运行

```sh
cd desktop-gpui
cargo run --release --offline --locked
# 或
./target/release/gm6bg0q-center-gpui
```

只读冒烟检查（不打开窗口、不写入、不调用 Polkit）：

```sh
cd desktop-gpui
GM6BG0Q_MOCK=1 ./target/release/gm6bg0q-center-gpui --check
./target/release/gm6bg0q-center-gpui --check
```

`--check` 会打印解析后的 EC/UEFI 档位、CPU/GPU 温度与转速、GPU 功耗、Dynamic Boost、nvidia-powerd 状态、曲线档位数和 CPU 封装功耗。读取失败时以非零状态退出，并把旧版 CLI 错误压缩为一行可操作提示。

## CLI 版本与路径

读取按以下顺序解析 CLI：

1. `GM6BG0Q_CLI`（开发/打包预览时指向随包 CLI）
2. 当前 GPUI 可执行文件同目录下的 `gm6bg0q`（预构建预览需要这个 sibling）
3. `/usr/bin/gm6bg0q`

后台还会检查曲线接口文件是否存在。读取命令只调用 `status`、`sensors`、`gpu`、`boost` 和离线 `curve` 预览。预构建预览建议在 GPUI 二进制旁放置 `gm6bg0q` 0.3.1；试运行需要已安装的 0.3.1-6 或兼容新版。输出经过严格解析：未知、重复、缺字段或不一致的行都会变成可见的“CLI 不可用 / 输出不兼容”状态，不会用假数据顶替真实错误。

## 写入安全

所有实机写入都必须经过**确认面板**，且只执行固定的一对可信程序：

```text
/usr/bin/pkexec /usr/bin/gm6bg0q <validated Action.arguments()>
```

写入**永远**不读取 `GM6BG0Q_CLI`，也不使用 sibling、`PATH`、`sudo`、`sh -c` 或任何环境变量拼接。内建动作只有：

```text
mode office|balance|turbo
fan boost|auto
curve-run CPU GPU 9
brightness 0..4
rgb RRGGBB
charge high-capacity|balanced|stationary
fn-lock on|off
ac-auto-boot on|off
usb-powershare on|off
reset-tdp
```

不会从 UI 调用 `fan manual`、任意风扇表、任意 TDP 值、`nvidia-smi -pl` 或 `nvidia-powerd start/stop`。控制台也绝不会自动启用 `nvidia-powerd`。

- 必须先有一次**成功**的初始读取；刷新失败后旧快照会被标记为陈旧，并阻止新的写入。
- 每次写入都是独立的显式确认，不会自动重试。
- 命令返回成功后立即重新读取状态并核对目标值。刷新失败显示“结果未验证”，绝不显示成功；回读不一致显示期望值与设备实际值，并更新界面中的真实读数。
- 档位核对只使用 `ec_mode`；风扇核对 `boost/auto`；亮度、充电、Fn 锁、AC 自动开机、USB 关机供电逐项核对；`reset-tdp` 要求 PL1/PL2/PL4 全部为 0。
- RGB 是只写通道，没有可靠设备回读。成功后只记录“上次成功提交”的颜色，绝不把设备状态字段当作真实颜色。
- `reset-tdp` 是唯一标记为破坏性的动作：默认取消，确认文案明确说明会清除 TDP 持久化配置，且不会自动恢复。
- 写入串行化，等待确认或执行期间其他控件禁用。

`GM6BG0Q_MOCK=1` 时使用确定性的内存 mock 后端：读取和写入都只改内存状态，不启动进程、不写硬件、不调用 Polkit。界面会明确标记“演示模式 · 不写硬件”。只有精确值 `1` 才启用 mock。

## 图表与风扇曲线

- 概览的温度和显卡功耗图表横轴使用真实样本序号，不再伪称固定 `-60s`；样本不足或刷新失败时会明确显示空状态、单样本提示或断线。
- CPU 封装功耗趋势只在内核允许采样时绘制；不可用时显示真实原因，不伪造曲线。
- 同图显示 CPU（青色）和 GPU（紫色）各四档升温曲线。横轴是温度，纵轴是风扇控制百分比（占空比）。实际转速看 RPM，百分比与 RPM 未做线性换算。
- 直接拖任一圆点就能选中并修改对应通道。圆点重合时先点上方的 CPU 或 GPU 按钮，实心点优先。拖动时图例旁会显示通道、档位、温度和百分比。
- 左右拖动调升温阈值，降温阈值会尽量保留原温差。上下拖动调百分比。首档固定 0°C，末档固定 100%。相邻温度不能交叉，占空比不能递减，拖到边界会停住。下方的数字按钮可分别微调升温、降温和占空比。
- 拖动只修改当前草稿。确认写入或运行期间不能拖动。两路分别编辑，试运行时一起生效。
- 可保存/载入到 `$XDG_CONFIG_HOME/gm6bg0q-center/fan-curve.txt`（无 `XDG_CONFIG_HOME` 时用 `$HOME/.config/gm6bg0q-center/fan-curve.txt`）。
- 预览、载入和保存只修改本地数据。点击“载入测试曲线”会替换编辑区的两路草稿，起步 90%，原文件保持不变。
- “试运行 9 秒”要求两路最低 50%，且在 CPU 87°C、GPU 70°C 之前达到满速。需要模块启用 `enable_writes=1 enable_curve=1` 并提供 `fan_request_raw`。旧驱动保留编辑与预览。
- 确认面板展示固定参数。经 Polkit 授权后，CLI 负责实控，GPUI 暂停刷新。准备与恢复合计约 55 秒，关闭窗口不能保证中断。返回后核对九次采样、控制字节清零信息和新快照的自动模式。
- 已验证 CLI 单机短测。用户反馈安装 0.3.1-6 后 GPUI 九秒试运行正常，随后只读检查确认手动控制已退出。

## CPU 封装功耗

如果内核允许，控制台读取 `/sys/class/powercap/intel-rapl:0/energy_uj` 的两次采样差值来计算 CPU 封装功耗。本机该文件仅 root 可读；控制台不会为读数提权，而是显示“不可用”及真实原因。在 `--check` 和诊断页都能看到这一状态。

## 回滚

- 风扇：在性能页选择“自动 Auto”。
- 性能档位：选择“办公”或“均衡”。
- 键盘灯：把亮度调回 0，或提交已知颜色（RGB 无可靠回读）。
- 充电/USB/AC/Fn：在电源与接口页切回原状态。
- `reset-tdp`：不可自动回滚；需要按发行版文档手动恢复 TDP 持久化配置。控制台不会保存或重放旧 TDP 值。

## 当前限制

- 实机写入依赖已安装的 `gm6bg0q` 0.1.0-4 或更新版本以及 Polkit 授权对话框；预构建只读预览建议使用 sibling `gm6bg0q` 0.3.1。
- 真实 RGB 没有可靠回读，界面只显示“上次成功提交”的值，不伪造当前颜色。
- CPU 封装功耗在非 root 下通常不可用，这是有意的安全限制。
- 不提供手动风扇表、任意功耗上限或 `nvidia-powerd` 服务控制。
- 测试和 `--check` 不会写入真实硬件，也不会启动 GUI；测试使用 mock、临时文件和 fixtures。

## 测试

```sh
cd desktop-gpui
cargo test --offline --locked
```

覆盖 CLI 路径优先级、严格 argv 允许列表、固定 pkexec 写入对、fixtures 真实输出解析、曲线编辑/保存/载入、回差预览、写入状态机、回读成功/失败/不一致/陈旧快照、mock 后端和 CPU 功耗差分。

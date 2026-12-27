# 实机验证范围

实机为 MECHREVO Jiaolong16K Series GM6BG0Q，主板 GM6BG0Q，BIOS N.1.19MRO15，Ryzen 7 7735H 和 RTX 4060 Laptop。验证使用 Arch Linux 7.3.9-arch1-1。其他型号与 BIOS 未验证。

## 性能模式

禁用旧服务后分别在 BIOS 选择 Turbo、Balance、Turbo、Office。四次启动中，UniWillVariable 数据区仅偏移 `0x2F` 发生变化。efivarfs 在变量数据前增加 4 字节属性，文件内位置是 `0x33`。旧偏移 `0x52` 在这些样本中一直是 2。

| BIOS | 数据区值 | EC 模式位 |
| --- | ---: | ---: |
| Office | 0 | 0xA0 |
| Balance | 1 | 0x00 |
| Turbo | 2 | 0x10 |

真实按键曾完成 Office → Balance → Turbo → Office，三次事件均回读了对应模式，PL1、PL2、PL4 覆盖值保持为零，固件变量未变。零表示没有 EC 覆盖，CPU 仍可能受其他服务限制。强冷、键盘背光、单色 RGB、Fn 锁和触摸板已有本机操作反馈。不同版本的验证结果不可直接外推到每个新构建。

## 独显直连

在 BIOS 手动切换独显直连 → MSHybrid → 独显直连，三次独立启动中只有数据区 `0x62` 变化，值分别为 1、0、1，恢复后整个变量与首份样本相同。内屏 eDP 报告的连接端依次为 NVIDIA、AMD、NVIDIA。采样时使用外屏，内屏实际点亮输出待验。[软件切换](mux-switch.md)尚未进行 Linux 实机写入，当前仅模拟写入并验证对照与恢复。

## 当前边界

- NVIDIA 报告支持 Dynamic Boost，采样时服务停用。报告的默认和最大功率上限为 115 W 和 140 W，持续负载行为未核验。
- Linux 三档采样中自定义风扇表均为零。[0.3.1-6 临时模块实测](gm6bg0q-curve-smoke.md)已完成双风扇独立升速、停止续期和自动恢复。GPUI 的试运行需要单独确认。内核的手动风扇和临时 TDP 实验路径未做本机写入验证。
- 未确认充电档位的真实停充百分比。键盘颜色只记录最近一次提交，无法回读真实 RGB。
- GPUI 的实机数据读取、窗口布局已检查。写入的确认、取消、授权失败、回读失败和数值不符由隔离测试覆盖，真实 Polkit 写入仍需单独验收。
- GitHub Actions 验证编译和离线行为，不加载内核模块，不切换档位，不调用真实授权写入。

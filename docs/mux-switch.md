# GM6BG0Q 图形模式切换（实验功能）

仅支持已识别的 GM6BG0Q 和 BIOS N.1.19MRO15。先确认能通过 BIOS 菜单恢复显示模式。Linux 写入后能否完成路由切换尚未实机验证，有黑屏风险。程序不会重启、禁用显卡或触碰其他显卡寄存器。

## 可核对的证据

在同一台机器上，从 BIOS 依次选择独显直连、MSHybrid、独显直连。每次启动独立保存 UniWillVariable 的完整 efivarfs 文件和内屏连接记录。对照中 A、A2 完全一致，B 只有文件 0x66 从 1 变成 0。文件前四个字节为属性，数据偏移为 0x62。使用 `gm6bg0q mux compare A.efivar B.efivar A2.efivar` 离线复核。命令可以核对字节，无法证明采集来源。只使用本机独立启动获取的原始样本，勿跨机复制。

## 准备与恢复

1. `gm6bg0q mux` 查看保存值、内屏连接和是否启用。仅连接时无法判定实际点亮输出。保存模式和当前内屏连接可能不同。
2. 写入通道默认没有对照文件。管理员核实上述三次 BIOS 对照后，把文件以原名 `A.efivar`、`B.efivar`、`A2.efivar` 保存在 root 独占的 `/var/lib/gm6bg0q-mux/`，目录权限 0700，三个独立普通文件均 0600。不要把文件上传到版本库。
3. 保持交流电在线，停止 nvidia-powerd，释放 CPU 功耗覆盖和手动风扇控制。用 `sudo gm6bg0q mux plan hybrid` 或 `sudo gm6bg0q mux plan discrete` 只读核对。检查完整 184 字节、保护标记和对照。任一无关字段不同都中止，不能通过改样本放行。
4. 确认有可用的 BIOS 恢复路径后，才在控制中心“电源与接口”高风险确认，也可以显式调用 `sudo gm6bg0q mux set hybrid --confirm` 或 `sudo gm6bg0q mux set discrete --confirm`。原件会单独保存为 `before-*.efivar`，刷盘并核对。写入缓冲区来自当前变量，只改变 0x66。程序复核全部字节和 immutable 标记。禁止在写入期间强行结束进程。
5. 若输出报错、保护未恢复或回读不匹配，不要反复写入或直接重启。保留原件和日志，先检查 `gm6bg0q mux`、`lsattr /sys/firmware/efi/efivars/UniWillVariable-*` 及对照差异。不要删除 UEFI 文件或整份覆盖其他固件设置。
6. 退出前可用相反目标恢复原模式，仍须通过同一组完整检查。成功后手动重启，再核对 BIOS 选项、内屏实际点亮、外屏、亮度和睡眠恢复。若系统启动后变量其他字段变化，请使用 BIOS 恢复。

本机测试只做过 BIOS 手动往返、Linux 状态读取，以及基于真实三份样本的内存写入和故障回放。受保护目录中的样本仅供比对，不作为写入源。

# Arch 用户仓库候选包

这里保存两份可独立构建的配方，尚未在 AUR 发布。源码来自公开提交，归档使用固定 SHA-256。无需把工作区、硬件转储、工具链包或编译产物推到 AUR。

在装有 base-devel 和 Arch Rust 的 x86_64 Arch Linux 上，先审阅两个 PKGBUILD。以普通用户从本目录运行以下命令。第一步只验证元数据与下载，后两步会通过 pacman 安装依赖和软件包。

```sh
./verify.sh --download
(cd gm6bg0q-experimental && makepkg -si)
(cd gm6bg0q-center-gpui && makepkg -si)
```

- 驱动包包含 DKMS 源码和 CLI，默认不启用写入、服务或开机加载。内核需启用 Rust，安装匹配的 linux-headers。用 dkms status 和 modinfo gm6bg0q 确认实际构建结果。
- DKMS 只自动选择与内核记录完全匹配的系统编译器或管理员配置的版本目录。rustup 代理不能直接供 DKMS 使用。GPUI 需要 Rust 1.100.1 或更新版本。构建桌面包时先在 prepare 阶段获取锁定依赖，再离线编译和测试。
- 图形包依赖配套的 gm6bg0q-cli，支持由不同驱动包提供。升级后应一并更新两个包，重新打开控制中心。先用 GM6BG0Q_MOCK=1 gm6bg0q-center-gpui --check 做无硬件检查。
- 更新配方时先核验上游提交与源码，再同步两个归档地址、摘要、版本及最低 CLI 依赖。每个目录分别执行 makepkg --printsrcinfo > .SRCINFO，运行验证脚本，再用干净的 Arch 构建环境验证。若归档校验不通过，先核实内容，禁止跳过校验。
- 正式发布前由维护者填写 AUR 署名。每个 AUR 仓库只跟踪对应的 PKGBUILD 和 .SRCINFO。此目录不包含发布凭据或自动推送步骤。

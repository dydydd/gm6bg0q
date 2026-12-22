# Licensing and attribution

The kernel module, Rust CLI, GTK frontend and project files are distributed under [GPL-2.0-only](LICENSE), unless a more specific notice applies. The separately built GPUI application under `desktop-gpui/` is licensed under [GPL-3.0-only](desktop-gpui/LICENSE). It communicates with the CLI as a separate process.

- The GM6BG0Q implementation builds on hardware research and interface definitions from [mechrevo-drivers](https://github.com/LIghtJUNction/mechrevo-drivers) and [tuxedo-drivers](https://gitlab.com/tuxedocomputers/development/packages/tuxedo-drivers). Upstream TUXEDO work is Copyright 2018–2026 TUXEDO Computers GmbH <tux@tuxedocomputers.com>, GPL-2.0-or-later. Original rights and notices remain in effect.
- GPUI Kit and GPUI dependencies have their own licenses, including Apache-2.0. See the [Lucide icon notices](desktop-gpui/LICENSE-LUCIDE) for icons included by the asset library. Check the resolved dependency licenses before redistributing linked binaries.
- The optional `packaging/PKGBUILD.rust` recipe references a separately obtained Arch Linux Rust compiler package. Rust is distributed under Apache-2.0 OR MIT. Compiler binaries are not part of this repository.

This is an independent community project. No vendor control-center installer, firmware image or raw firmware-variable backup is included.

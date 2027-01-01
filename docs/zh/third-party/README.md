# 第三方组件

[English](../../../third-party/README.md) · [Русский](../../ru/third-party/README.md)

这些组件按各自的条款分发。[Revers 许可证](../../../LICENSE)适用于 Revers 原创材料中作者拥有权利的部分。
第三方组件适用各自的许可证。

## ghidra-decompiler

仓库包含 Rust 移植实现 ghidra-decompiler 2.1.0 的本地副本，源自修订 268c3a4。包内 NOTICE 将内嵌 SLEIGH
语言文件的来源标为 Ghidra 修订 d6192cb3f9。
[2.1.0 软件包](https://crates.io/crates/ghidra-decompiler/2.1.0) ·
[移植版本的修订](https://github.com/koute/ghidra-decompiler/tree/268c3a406d8d964bc00ae2ead4d3e1e1373aaa27)。

此包按 Apache License 2.0 分发。分发本地副本时，请保留其中的 LICENSE 和 NOTICE。NOTICE 记录了 NSA 的贡献和内嵌材料的来源。
[LICENSE](../../../third-party/ghidra-decompiler/LICENSE) · [NOTICE](../../../third-party/ghidra-decompiler/NOTICE)。

`languages/` 中包含该版本提供的 `.cspec`、`.ldefs`、`.pspec` 规范和编译后的 SLEIGH `.sla` 文件。
`src/embedded_languages.rs` 在构建时嵌入这些文件。分发移植代码时，请一并提供语言目录、LICENSE 和 NOTICE。
[原修订的 Ghidra 许可证](https://github.com/NationalSecurityAgency/ghidra/blob/d6192cb3f900f74152a4eeec1aa6758b6143b093/LICENSE)。

源码中的 `Revers` 注释标识本地修改。下表列出了涉及的文件。

| `ghidra-decompiler/src` 中的模块 | 本地修改 |
|---|---|
| `loadimage.rs`、`object_arch.rs`、`program.rs` | Program 和 ObjectLoadImage 通过 ImageSource 使用工作快照。对象元数据单独读取。原有构造函数仍可使用。 |
| `context.rs`、`sleigh.rs`、`slghpattern.rs`、`translate.rs` | 预读限制在可执行数据的可用前缀。选择构造函数时检查上下文和有效字节。无法确定各操作地址时，将标记与延迟槽共享的 P-code。 |
| `sleigh_arch.rs` | 精确匹配明确选择的编译器，并检查内嵌规范是否存在，无需复制其内容。 |
| `architecture.rs`、`flow.rs`、`funcdata/mod.rs`、`op.rs` | 翻译机器指令时，将已确认的地址关联到操作。来源未经确认的合成操作不带地址。 |
| `prettyprint.rs`、`prettyprint/source_trace.rs`、`program.rs`、`program/pseudocode.rs` | 在最终伪代码中记录标记并将其解析为地址。文本和结构化输出共用同一打印器。 |

## 资源和依赖

Catppuccin Blur、FantastIcons、IBM Plex Sans、MesloLGL Nerd Font Mono 和 IntoneMono Nerd Font 的许可证与
[桌面资源](../assets/README.md)一同保存。

Cargo 根据 `Cargo.lock` 从注册表获取 GPUI Kit 1.2.0 和相关包。GPUI Kit 和 GPUI 采用 Apache License 2.0。
`gpui-kit-assets` 中的 `LICENSE-LUCIDE` 包含 Lucide 的 ISC 条款及文件中列出的 Feather 衍生图标所使用的 MIT 条款。
分发构建后的应用时，请遵循所包含依赖的条款并提供相应声明。[GPUI Kit](https://github.com/longbridge/gpui-kit#license)

Git Changes 使用 `git2` 0.22.0 和 `libgit2-sys` 0.19.0+2.0.0，这些封装采用 MIT 或 Apache-2.0。
注册表中的 `libgit2-sys` 构建 libgit2 2.0.0，该库使用带特殊链接例外的 GNU GPL v2。
libgit2 内嵌的组件各有许可证文本。Revers 源码树不包含 Cargo 注册表副本或预构建的可执行文件。
[git2](https://docs.rs/crate/git2/0.22.0) · [libgit2 许可证](https://github.com/libgit2/libgit2/blob/v2.0.0/COPYING)。

Windows Process Security Environment 使用 `mxc-sdk` 1.3.0（MIT）。设置和键位映射使用 `jsonc-parser` 0.34.0（MIT），
手动下载键位映射使用 `reqwest` 0.12.28（MIT 或 Apache-2.0）。
Zed 键位映射根据用户操作单独下载，不随 Revers 源码分发。
[mxc-sdk](https://docs.rs/crate/mxc-sdk/1.3.0) · [jsonc-parser](https://docs.rs/crate/jsonc-parser/0.34.0) ·
[reqwest](https://docs.rs/crate/reqwest/0.12.28) ·
[Zed 键位映射源许可证](https://github.com/zed-industries/zed/blob/3b41dc26161f439597e42a189131869c46775d8c/LICENSE-GPL)。

Windows 便携 Bash 运行环境使用 GNU Bash、GNU 工具和 MSYS2 Windows 运行时，并遵循各自的许可证。
[MSYS2 软件包清单](../../../scripts/release/msys2-x64.json)列出精确的二进制和源码包。
命令包包括 `bash`、`coreutils`、`grep`、`sed`、`findutils` 和 `gawk`。运行时和库软件包包括
`msys2-runtime`、`libintl`、`libiconv`、`libpcre2_8`、`gcc-libs`、`gmp`、`mpfr`、`libreadline` 和
`ncurses`。清单还列出源码包名称，例如 `libintl` 对应 `gettext`，`libpcre2_8` 对应 `pcre2`，
`gcc-libs` 对应 `gcc`，`libreadline` 对应 `readline`。
已发布的 Windows 压缩包中，`licenses/msys2/COMPONENTS.md` 列出各随附文件对应的许可文本和源码包。
请使用同一发行版本的 `revers-v<VERSION>-gnu-source.zip` 和 `SHA256SUMS`。

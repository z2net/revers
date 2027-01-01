# Third-party components

[Русский](../docs/ru/third-party/README.md) · [简体中文](../docs/zh/third-party/README.md)

These components are distributed under their own terms. The [Revers license](../LICENSE) applies to original
Revers material to the extent of its authors' rights. Third-party license terms apply to their own components.

## ghidra-decompiler

The repository includes a local copy of the Rust port ghidra-decompiler 2.1.0 from revision 268c3a4.
The package's NOTICE credits Ghidra revision d6192cb3f9 for the embedded SLEIGH language files.
[Version 2.1.0 package](https://crates.io/crates/ghidra-decompiler/2.1.0) ·
[Port revision](https://github.com/koute/ghidra-decompiler/tree/268c3a406d8d964bc00ae2ead4d3e1e1373aaa27).

The package is distributed under Apache License 2.0. Retain its LICENSE and NOTICE when distributing the local copy.
The NOTICE documents the NSA contribution and the origin of the embedded material.
[LICENSE](ghidra-decompiler/LICENSE) · [NOTICE](ghidra-decompiler/NOTICE).

`languages/` contains the supplied `.cspec`, `.ldefs`, and `.pspec` specifications and compiled SLEIGH `.sla` files.
`src/embedded_languages.rs` embeds them at build time, so distribute the language directory, LICENSE, and NOTICE
with the port.
[Ghidra license at the original revision](https://github.com/NationalSecurityAgency/ghidra/blob/d6192cb3f900f74152a4eeec1aa6758b6143b093/LICENSE).

Comments marked `Revers` identify local changes. The table lists the affected source files.

| Modules in `ghidra-decompiler/src` | Local changes |
|---|---|
| `loadimage.rs`, `object_arch.rs`, `program.rs` | Program and ObjectLoadImage use the working snapshot through ImageSource. Object metadata is read separately. Existing constructors are available. |
| `context.rs`, `sleigh.rs`, `slghpattern.rs`, `translate.rs` | The initial read is limited to the available executable prefix. Constructor selection checks context and significant bytes. P-code shared with a delay slot is marked when individual operation addresses cannot be determined. |
| `sleigh_arch.rs` | Exact matching of an explicitly selected compiler and a check for an embedded specification without copying its contents. |
| `architecture.rs`, `flow.rs`, `funcdata/mod.rs`, `op.rs` | Confirmed addresses are associated with operations while translating machine instructions. Synthetic operations without a confirmed source have no address. |
| `prettyprint.rs`, `prettyprint/source_trace.rs`, `program.rs`, `program/pseudocode.rs` | Markers are captured in the final pseudocode and resolved to addresses. Text and structured output share one printer. |

## Assets and dependencies

The Catppuccin Blur, FantastIcons, IBM Plex Sans, MesloLGL Nerd Font Mono, and IntoneMono Nerd Font
licenses are stored with the [desktop assets](../crates/desktop/assets/README.md).

Cargo obtains GPUI Kit 1.2.0 and related packages from the registry following `Cargo.lock`.
GPUI Kit and GPUI use Apache License 2.0. `LICENSE-LUCIDE` in `gpui-kit-assets` includes the ISC
terms for Lucide and MIT terms for the listed Feather-derived icons. Include applicable terms and
notices when distributing the built application. [GPUI Kit](https://github.com/longbridge/gpui-kit#license)

Git Changes uses `git2` 0.22.0 and `libgit2-sys` 0.19.0+2.0.0. The wrappers use MIT or Apache-2.0.
The registry package `libgit2-sys` builds libgit2 2.0.0, which is GNU GPL v2 with a special linking
exception. Bundled libgit2 components have their own license texts. The Revers source tree does not
include a copy of the Cargo registry or prebuilt executables.
[git2](https://docs.rs/crate/git2/0.22.0) · [libgit2 license](https://github.com/libgit2/libgit2/blob/v2.0.0/COPYING).

Windows Process Security Environment uses `mxc-sdk` 1.3.0 (MIT). Settings and keymaps use
`jsonc-parser` 0.34.0 (MIT), and explicit keymap downloads use `reqwest` 0.12.28 (MIT or Apache-2.0).
Zed keymaps are fetched separately at the user's request and are excluded from the distributed source tree.
[mxc-sdk](https://docs.rs/crate/mxc-sdk/1.3.0) · [jsonc-parser](https://docs.rs/crate/jsonc-parser/0.34.0) ·
[reqwest](https://docs.rs/crate/reqwest/0.12.28) ·
[Zed keymap source license](https://github.com/zed-industries/zed/blob/3b41dc26161f439597e42a189131869c46775d8c/LICENSE-GPL).

The portable Windows Bash payload uses GNU Bash, GNU utilities, and the MSYS2 Windows runtime under their
respective licenses. The [MSYS2 package manifest](../scripts/release/msys2-x64.json) identifies the exact
binary and source packages. The command packages are `bash`, `coreutils`, `grep`, `sed`, `findutils` and
`gawk`. The runtime and library packages are `msys2-runtime`, `libintl`, `libiconv`, `libpcre2_8`,
`gcc-libs`, `gmp`, `mpfr`, `libreadline` and `ncurses`. The manifest identifies source-package
names such as `gettext` for `libintl`, `pcre2` for `libpcre2_8`, `gcc` for `gcc-libs` and
`readline` for `libreadline`. In a published Windows archive, `licenses/msys2/COMPONENTS.md`
maps the included files to their license texts and source packages. Use the matching
`revers-v<VERSION>-gnu-source.zip` and `SHA256SUMS` from the same release.

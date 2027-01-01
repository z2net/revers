# Revers

[English](../../README.md) · [Русский](../ru/README.md) · [文档索引](index.md)

Revers 是用于源码编辑和二进制分析的桌面工作台。你可在同一工作区使用基于 SLEIGH 的静态分析、Hex、
自有程序调试、GNU Bash 和本地 ACP 进程。外部 MCP 客户端可通过 stdio 访问已保存的分析快照。

## 构建与运行

在 Windows x64 上构建前，请使用 [rustup](https://rustup.rs/) 安装目标为 `x86_64-pc-windows-msvc` 的 Rust，
并安装带 Windows SDK 的 MSVC C++ 构建工具。在新检出的仓库根目录中通过 PowerShell 运行以下命令。

```powershell
rustup toolchain install 1.101.0-x86_64-pc-windows-msvc --profile minimal
cargo +1.101.0-x86_64-pc-windows-msvc build -p revers -p revers-environments --locked
& '.\target\debug\revers.exe'
```

`rust-toolchain.toml` 固定 Rust 1.101.0。首次构建时，Cargo 获取 `Cargo.lock` 固定的依赖。
构建还会在 `revers.exe` 同目录生成用于 Windows Sandbox 的 `revers-wsb-launcher.exe`。
内嵌分析代码和语言规范见[第三方组件](third-party/README.md)。
启动时当前目录为工作区根目录。点击窗口标题栏中的目录名，或选择 **Workspace menu → File → Open Folder** 更换目录。

## 启动和设置

Revers 默认打开 **Welcome**。首次启动时，点击 **Continue to Editor** 会将焦点移至已有的 **untitled** 标签页。
示例使用当前焦点所在面板的 Revers 默认快捷键，启用的键位配置可能会改变这些快捷键。在 **Welcome** 中也可新建文件
（**New File**，`Ctrl+N`）、打开文本文件（**Open File…**，`Ctrl+O`）、打开文件夹（**Open Folder…**）、
打开映像（**Open Binary…**）或打开代理面板（**Open Agent Panel**）。使用 **Open Command Palette**
（`Ctrl+Shift+P`）打开命令面板。若希望下次启动时直接进入编辑器，请取消勾选 **Show Welcome on startup**，
或选择 **Settings → On startup → Editor** 并点击 **Apply**。

可通过 **Workspace menu → View** 或页面上的标签访问 **Welcome**、**Settings** 和 **Extensions**。
**Open Settings** 的快捷键为 `Ctrl+,`，**Explore Extensions** 为 `Ctrl+Shift+X`。点击 **Back to Workspace**
或按 `Esc` 返回工作区。macOS 上以 `⌘` 代替 `Ctrl`。

在 **Settings** 中可修改字体大小、制表符宽度、换行和行号显示。**Apply** 保存并应用设置，**Cancel** 放弃
尚未保存的表单修改。**Reset editor defaults** 将编辑器默认值填入表单，点击 **Apply** 保存重置结果。

设置文件路径因操作系统而异。

- Windows — `%LOCALAPPDATA%\Revers\settings.json`。
- macOS — `~/Library/Application Support/Revers/settings.json`。
- 其他系统 — `$XDG_CONFIG_HOME/revers/settings.json`；当 `XDG_CONFIG_HOME` 缺失或并非绝对路径时，
  使用 `~/.config/revers/settings.json`。

若启动时无法读取设置，**Welcome** 会使用默认设置打开，编辑器仍然可用。在文件可以成功读取前，不能写入设置和键位映射。
解决问题后，在 **Settings** 中选择 **Reload settings**。若写入失败，继续使用上次成功加载的设置。

### 从 Zed 导入

在 **Settings → Import from Zed** 中选择 `settings.json`，审阅字体大小、制表符宽度、换行和行号显示。
**Use in Settings** 将所选值复制到表单，**Apply** 将其保存到 Revers。

在 **Settings → Keyboard Shortcuts → Manage…** 中选择 **Get Zed 1.33.0 Keymaps** 或选择本地键位映射目录。
分别选择用户的 `settings.json` 和 `keymap.json`。选择平台、基础键位方案和编辑器模式。
找到快捷键并打开对应行可以查看其来源上下文和动作是否可用。预览其他平台时，当前配置保持启用。
**Apply Profile** 在确认后启用受支持的动作。导入的动作作为 Revers 命令在应用内执行。
**Restore Previous** 和 **Restore Revers Defaults** 可恢复上一个配置或默认配置。
Zed 文件保留在原位置，只有显式下载才会把官方映射存入 Revers 的本地缓存。

在 **Source** 中，以默认参数导入的向前删词命令在线首只删除前一个换行符。CRLF 会作为整体删除，上一行的词会保留。
连续两个或更多空格会单独删除。紧邻光标的标点每次删除一个字素，右侧配对的闭合符号会保留。
预览会指出不可用的 Zed 选项和服务。

Revers 专用命令 `revers_keymap::HexFind` 和 `revers_keymap::HexGoToOffset` 在 `Hex` 上下文中可用。
`HexEditInput` 中的 `revers_keymap::HexPreviewBytes` 会预览编辑，实际应用仍需通过审阅界面确认。
`Workbench` 中的 `revers_keymap::ReviewDebugLaunch` 会打开启动审阅。可在用户 `keymap.json` 中添加如下配置：

```jsonc
[
  { "context": "Hex", "bindings": { "alt-f": "revers_keymap::HexFind", "alt-g": "revers_keymap::HexGoToOffset" } }
]
```

### 语言扩展

使用 **Search Extensions** 按名称、文件名或后缀查找语言和绑定。可使用 **All**、**Installed** 和 **Not Installed**
筛选结果。通过 **Disable** 或 **Enable** 禁用或启用内置语言。禁用后，其文件以纯文本形式显示。
对于已安装的绑定，**Details** 显示规则，**Enable** 和 **Disable** 更改状态，**Remove** 打开删除确认。

选择 **C++ Headers** 的 **Install** 可预览 `.hh` 和 `.hxx` 到 C++ 的绑定。要添加自定义绑定，请保存声明式
`.json` 清单并选择 **Install from File…**。在 **Review Extension** 页面核对规则后选择 **Install** 或 **Cancel**。

```json
{
  "schema_version": 1,
  "id": "example.lint-rules",
  "name": "Lint rules as JSON",
  "bindings": [
    { "kind": "filename", "value": "lint-rules.data", "language": "json" }
  ]
}
```

`filename` 匹配完整文件名。`suffix` 不带点。`language` 接受 `rust`、`c`、`cpp`、`bash`、`python`、
`json`、`toml`、`typescript` 或 `javascript`。绑定可为新文件名或后缀增加高亮，内置后缀仍保留。

若要使用外部 LSP，请打开已保存的源码并选择 **Connect Language Server…**。选择语言、已安装的服务器和工作目录，
确认 **Trust and Start**。启动后可以使用服务器支持的命令，包括 **Go to Definition**、**Find References**
和 **Language Server Diagnostics**。通过 **Stop Language Server** 结束会话。

## 源码与静态分析

1. 在 **untitled** 标签页开始输入，或在 **Files** 树中打开文本文件。使用 **+** 新建缓冲区。源码与已打开的映像共用
   标签栏，点击标签或使用 **Previous tab** 和 **Next tab** 切换。可用空间缩小时，当前标签仍完整可见。
   代码上方的 **File actions** 提供 **Open File…**、**Save** 和 **Save As…**。右键点击源码标签可使用 **Save**、
   **Save As…** 和 **Close Tab**。`Ctrl+S` 保存文件，若为 **untitled** 则会询问路径。
   发生冲突时，**Use disk version** 接受磁盘版本，**Replace shown version** 用你的修改覆盖当前显示的版本。
2. 通过 **Workspace menu → File → Open Binary** 打开映像。Universal Mach-O 需要先选切片。若要将无容器的文件
   作为原始映像打开，请选择 **Analysis actions → Configure Raw**，按处理器或变体搜索 SLEIGH 语言，
   显式选择 **Compiler / ABI**，输入十六进制基址，再选择 **Open Raw Binary**。完整 ID 显示在字段下方。
   正常重新打开已保存的文件时，参数来自其项目。
3. 在 **Files** 中右键点击文件并选择 **Open in Hex** 即可打开 Hex。无法按 UTF-8 打开文件时，编辑器也会提供该按钮。
   已保存项目和已识别的容器保持原有打开方式，包括切片选择。非空的未知格式文件按从零开始的文件偏移显示字节，
   无需选择处理器。未指定地址并再次使用 **Open in Hex** 打开同一映像时，会保留页面起点和选中的字节。
4. 在 Hex 中点击十六进制值或对应的 ASCII 字符以选中字节。表格下方的 **Selected** 显示该字节的地址、十六进制值和十进制值。
   窄面板中，行地址位于两组八字节及其 ASCII 文本上方。使用方向键移动，`Home` 和 `End` 跳到行首和行尾，
   `Page Up` 和 `Page Down` 翻页。报告菜单中提供 **Working Bytes** 和 **Original Bytes**。
5. 在报告上方输入地址（例如 `File:0x0` 或 `VA:0x1000`），再选择 **Go to Address**。
   **Workspace menu → View → Show Navigation** 打开 **Navigate**，使用 **Back** 和 **Forward** 返回先前的位置和报告。
   **Analysis** 也提供字符串、搜索、指令、P-code、调用和引用。若伪代码中的选区具有已确认的地址，可使用 **Go to Instruction**。
6. 通过 **Workspace menu → View → Show Binary Changes** 打开 **Changes**。添加备注或选择 **Preview Patch**，
   然后点击 **Apply Patch**。地址或修订变化后请重新预览。**Undo**、**Redo** 和 **Save** 作用于分析标注。

点击状态栏的 **IDE** 或 **ADE** 切换模式。两种模式共用工作目录、源码和已打开的分析。
状态栏可展开或收起侧栏及底部面板。通过 **Workspace menu** 或命令面板（`Ctrl+Shift+P`）打开单独的面板。

**Search Project** 搜索工作区中的源码。**Find in Source** 和 **Replace in Source** 对当前缓冲区生效。
**Go to Line or Column** 打开指定位置。跳转到搜索结果时，Revers 会检查匹配的文本是否仍然有效。

在 **Show Git Changes** 中选择文件以查看 **Staged** 或 **Unstaged** 更改。同一路径可能同时存在两种差异。
如果工作文件仍然可用，**Open Source** 将打开该文件，并保留已打开且未保存的缓冲区。
面板读取状态和差异，不写入 Git 索引。

**Changes** 下的 **Save** 在二进制文件旁写入 `<binary-name>.revers.json`，保存打开参数、注释和字节改动。
原始二进制文件保持不变。若保存发生冲突，请重新打开项目并查看最新的标注。
如需单独的文件，请在 **Analysis** 下打开 **Export** 并选择未使用的路径。可导出原始或工作副本、
当前选定报告页的 JSON，或用户观察结果的 SARIF。工作副本包含已应用的修改。

### 在 Hex 中搜索和编辑

- **Find**（`Ctrl+F`）在当前地址空间和选中的字节层内搜索。在 **Hex** 模式输入字节对，例如 `4D ?? 90`，
  其中 `??` 匹配任意字节。**Text** 搜索 UTF-8 字符串。按 `Enter` 或 `F3` 查看下一个匹配，
  `Shift+Enter` 或 `Shift+F3` 查看上一个，也可使用 **Next match** 和 **Previous match**。
- **Go to offset**（`Ctrl+G`）接受 `File` 地址空间中的绝对偏移，支持十进制或 `0x` 前缀。
  若当前字节具有文件偏移，可用 `+` 或 `-` 相对移动，例如 `+0x10`。点击 **Go** 或按 `Enter`。
  例如，在每行 16 字节的布局中，匹配或跳转至 `File:0x21` 会选中 `0x20` 行的 `01` 列。
  **Back** 和 **Forward** 会恢复到精确的字节选区。
- 在 **Working Bytes** 中选择有文件偏移的字节。通过按钮、`F2` 或双击字节打开 **Edit**，输入从该地址起替换的十六进制字节对。
  范围长度保持不变。通过 **Preview** 核对旧字节和新字节，再点击 **Apply**。**Undo** 和 **Redo** 用于工作副本中的编辑历史。
  关闭表单会保留草稿，可回到该字节或使用 **Clear** 清除。**Export working bytes** 创建包含已应用修改的单独副本。
  **Changes** 下的 **Save** 保存项目。

### 符号和源码行

报告菜单中的 **File Symbols** 显示目标文件数据，**Debug Symbols** 显示调试信息。对于自有 PE 文件，
通过 **Analysis actions → Select PDB** 选择匹配的 PDB。应用会验证 PDB 与构建是否一致。
PDB 关联作用于当前打开的文档。**Source Lines → Open Source** 在工作区根目录内打开已确认的源码行。
**Sections**、**Relocations** 和类型报告按相应的地址及标识显示数据。

## GNU Bash

在状态栏选择 **Show Bash**，然后选择 **Start Bash**。也可通过 **Workspace menu → Run → Show Bash** 打开。
对于附带便携运行时的 Windows 软件包，请完整解压并打开 `revers.exe`，保留 `bash/usr/bin/bash.exe` 相对于它的路径。
请将 `revers-wsb-launcher.exe` 与应用放在一起，以便使用可选的 Windows Sandbox。控制台使用随附的运行时，
启动时无需下载，也不依赖 Git for Windows 或 WSL。源码构建生成应用的可执行文件；
如需在本地 Debug 构建旁准备便携运行时，请确保 PowerShell 7 的 PATH 包含 MSVC 工具，并从仓库根目录运行以下命令。

```powershell
& './scripts/release/stage-bash.ps1' -Destination (Join-Path $PWD 'target/debug/bash') `
    -Dumpbin (Get-Command dumpbin.exe -CommandType Application).Source
```

若要显式选择另一套 GNU Bash，请使用 **Bash options → Choose Bash…**，或在启动 Revers 之前将 `REVERS_BASH`
设为可执行文件的绝对路径。

```powershell
$env:REVERS_BASH = 'C:\path\to\bash.exe'
& '.\target\debug\revers.exe'
```

在 Unix 上，Revers 从 `/bin/bash` 和 `/usr/bin/bash` 查找系统原生 Bash。交互式终端和 ACP 请求使用不同的进程。
没有 Bash 时，编辑器、分析以及不执行 shell 任务的 ACP 功能仍可使用。

代码上方的 **Run** 使用 GNU Bash 从脚本目录运行已保存的 `.sh` 或 `.bash` 文件。请先保存修改。下方 **Run**
标签页显示输出和状态。**Stop Run** 停止该次运行，交互式 **Bash** 终端继续运行。通过
**Workspace menu → Run → Show Run Output** 可重新打开输出。

若要运行 `.zed/tasks.json` 的任务，请选择 **Workspace menu → Run → Run Project Task…** 并按名称选择任务。
在确认前检查命令、参数、工作目录、环境变量和目标环境。**Repeat Last Project Task…** 会重新打开审阅。
**Local** 使用 GNU Bash 执行任务。Docker 和 Windows Process Security Environment 的条件见
[运行与调试环境](environments.md)。

## 调试自有程序

使用状态栏中的 **Show Debug** 或 **Workspace menu → Run → Show Debug** 打开 **Debug**。
设置启动时，工作目录显示在状态旁边。请单独安装 `lldb-dap`。

| 字段 | 值 |
|---|---|
| **Adapter** | Windows 下 `lldb-dap.exe` 或其他系统上 `lldb-dap` 的绝对路径。先前的 Windows 验证使用 LLVM 22.1.8。 |
| **Runtime** | 如果适配器的构建需要依赖，填写其所在目录。在 Windows 上可以是兼容 Python 库所在目录，例如已验证配置中的 `python311.dll`。 |
| **Program** | 自有程序构建产物的绝对路径。若要在源码行停止，请编译时包含调试信息。 |
| **Arguments** | JSON 数组格式的目标程序参数，例如无参数时填写 `[]`。 |

如需在启动 Revers 前指定 **Runtime**，请将 `REVERS_DAP_RUNTIME` 设为适配器依赖目录的绝对路径。
在 Windows 上，该目录会加入子进程的 PATH。

在 **Breakpoints** 中使用 **Source** 选择文件，输入行号，选择 **Add Breakpoint**，然后显式点击 **Launch**。
可通过 **Workspace menu → Run → Use Analysis Program in Debug** 将当前打开的映像路径填入 **Program**。
在 **Analysis** 中正常打开二进制文件只进行静态分析。将停止位置映射到虚拟地址时，请使用匹配的静态构建。
可从历史记录选择已保存的停止点，或选择 **Live** 返回当前会话。执行命令作用于当前会话。
**Disconnect** 关闭会话。

### 浏览和搜索进程内存

使用 **Launch** 启动自有程序后，在 **Debug** 中打开 **Live Memory**。通过 DAP `readMemory` 读取时必须停止所有线程。
在 **Runtime address** 中输入带 `0x` 前缀的十六进制进程地址，或选择 **Use Current PC**。设置 **Length in bytes**
并选择 **Browse**。使用 **Previous** 和 **Next** 在范围内翻页。无数据的位置显示 `??`，不可访问和未返回的字节数分别统计。

首次搜索时，选择 **Hex**、**UTF-8**、**U8**、**U16 LE**、**U32 LE** 或 **U64 LE**，输入值并选择 **Find**。
搜索仅在指定范围内进行。选择 **Continue** 后，同一程序再次完全停止时，可选择 **Equal to Value**、**Changed**
或 **Unchanged**，再选择 **Refine**。即便更改了上方的地址字段，比较也会在原始搜索范围中检查上一批结果的地址。
**Equal to Value** 要求输入相同格式和长度的值。不可用的值会被跳过并计数。点击结果可浏览该地址的字节。
长度超过 16 字节时，**Value Bytes** 显示上一次和当前停止时的字节。

**Cancel** 中断操作。结果存放在临时文件中，因此大量匹配需要磁盘空间。**Live Memory** 只读取当前调试会话中
通过 **Launch** 启动的程序的内存。

### 保存进程内存

通过 **Launch** 使用上文的 LLDB 适配器启动自有程序。所有线程停止后，在 **Live** 中选中一个栈帧。若适配器支持 DAP
`readMemory`，**Read PC Memory** 旁会提供 **Memory Dump**。在 **Runtime address** 中输入带 `0x` 前缀的
十六进制进程地址，或选择 **Use Current PC** 填入所选栈帧的程序计数器。设置十进制 **Byte offset**，必要时加符号，
并设置正整数 **Length in bytes**。读取从应用偏移后的地址开始。

选择 **Save Memory Dump…**，并使用尚未占用的文件名，例如 `memory.bin`。**Cancel Dump** 可中断读取。
如果当前停止点变化、读取被取消或未完成，不会生成最终文件，已有文件也不会被覆盖。
转储包含进程内存的原始字节。**Analysis** 的导出作用于当前打开的静态映像。

## ACP 和外部 MCP

通过 **Workspace menu → View → Show Agent** 打开代理面板并选择 **Add Harness**。在 **Harness profile** 中填写
**Harness name**，在 **Executable** 中填写已安装的 ACP v1 stdio 可执行文件的绝对路径，例如
`C:\path\to\acp-adapter.exe`。在 **Arguments** 的 JSON 数组中，将每个参数写成单独的字符串。
适配器不需要参数时填 `[]`，需要参数时请按其文档填写。

在 **Environment overrides** 和 **Session budgets** 中保留 `{}` 即可使用默认值。选择 **Save Harness**，
选择配置并选择 **New Thread**，再点击 **Start** 确认。配置保存在窗口内存中，直到窗口关闭。
每个线程有独立进程，启动时从项目取得工作目录。协议已使用本地实现进行验证。

通过 **Workspace menu → View → Show Threads** 打开列表。线程按工作目录分组。**Search threads** 按线程标题和
目录路径搜索。宽窗口中，搜索和新建线程按钮在标题栏；窄窗口中，两者仍在 **Threads** 面板。
使用 **Harness profiles** 选择或添加配置。选择线程可在 **Agent** 中打开。

在编辑器选择文本，然后使用代码上方的 **Attach selection to Agent**，或工作区菜单中的 **File → Attach Selection**。
**Analysis** 报告下方的 **Attach** 将报告加入草稿。点击 **Send** 前请审阅草稿。若允许请求启动 GNU Bash，
请在配置中启用 **Allow the harness to request GNU Bash -c**。权限请求及命令会显示在线程中，请拒绝你不希望执行的请求。
仅连接可信程序。子进程使用你的账户权限。ACP 的批准机制约束通过客户端协议发出的请求；
进程仍可在其主机权限范围内独立访问文件、联网和启动程序。使用 **Thread options → Disconnect** 断开连接。

外部 MCP 客户端通过 stdio 单独启动 `revers.exe --mcp <path-to-binary>`，请将文件路径作为一个参数传入。
对于原始映像，先保存包含所选 SLEIGH 语言、编译器和基址的项目。服务器在启动时读取所保存的快照，
如需看到新保存的标注，请重启服务器。

对于使用 `mcpServers` 配置的客户端，请将示例路径替换为文件的绝对路径。

```json
{
  "mcpServers": {
    "revers": {
      "command": "C:\\path\\to\\revers.exe",
      "args": ["--mcp", "C:\\path\\to\\example binary.exe"]
    }
  }
}
```

`analysis_snapshot` 返回打开的映像详情，`analysis_report` 读取报告，`analysis_bytes` 读取原始或工作字节的范围。
服务器一次接受一个计算请求。单条输入消息或计算结果上限为 16 MiB，其中包含 JSON 编码。
读取大报告时，请请求更少的行或更短的范围。

## 验证范围

- 自有 PE32+ 及 ELF64 样本，包括 ELF64 中内嵌的未压缩 DWARF 5 节，以及已验证 PE/PDB 对的 RSDS/C13。
  独立 DWARF 文件、压缩节和 C11 不在已验证范围内。
- 作为所选切片的薄 Mach-O，以及自有的 Universal Mach-O fat32/fat64 容器。
- x86、ARM、Thumb、AArch64、MIPS 和 AVR8 的特定原始映像组合。列出的组合无法保证能解码所有映像。
  ARM LEBE 支持字节和映射，不能按该混合字节序分析。当前代码块视图面向 x86 和 x86-64。
- 在先前一次部分原生 Windows 验证中，打开了文件名包含西里尔字母和空格的源码，将选区附加到 ADE 草稿而未发送，
  返回 IDE 后恢复了同一选区。GNU Bash 5.3.20 在模式切换时保留了提示符。Debug 显示了 LLDB 和 Runtime 路径。
  Bash 命令输入、PTY 调整大小和 LLDB 会话在 GPUI TestAppContext 里使用真实进程验证。MCP 使用构建后的应用通过 stdio 验证。

## 许可与贡献

Revers 原创材料采用 [Revers No Claude License 1.0](../../LICENSE)。许可证允许在你的项目中将 Revers 与 Claude 一起使用。
许可证限制将 Revers 源码提交给 Claude 分析、修改和训练，也限制使用涵盖的材料为 Anthropic 训练或微调 Claude 或其他模型。

第三方组件各有条款。参阅[代码与依赖](third-party/README.md)和[主题、图标及字体](assets/README.md)。

有关如何提出建议和提交更改，请参见 [CONTRIBUTING](CONTRIBUTING.md)。如需私下报告漏洞，请参见 [SECURITY](SECURITY.md)。

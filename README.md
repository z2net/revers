# Revers

[Русский](docs/ru/README.md) · [简体中文](docs/zh/README.md) · [Documentation](docs/README.md)

Revers is a desktop workbench for source editing and binary analysis. Use SLEIGH-based static analysis,
Hex, debugging for your own programs, GNU Bash, and local ACP processes in one workspace. External
MCP clients can access a saved analysis snapshot over stdio.

## Build and run

For a Windows x64 build, install Rust through [rustup](https://rustup.rs/) with the
`x86_64-pc-windows-msvc` target and install the MSVC C++ build tools with the Windows SDK.
Run the following from the root of a fresh checkout in PowerShell.

```powershell
rustup toolchain install 1.101.0-x86_64-pc-windows-msvc --profile minimal
cargo +1.101.0-x86_64-pc-windows-msvc build -p revers -p revers-environments --locked
& '.\target\debug\revers.exe'
```

`rust-toolchain.toml` pins Rust 1.101.0. Cargo fetches the dependencies pinned in `Cargo.lock` on the
first build. The build also places `revers-wsb-launcher.exe` for Windows Sandbox alongside `revers.exe`.
See [third-party components](third-party/README.md) for bundled analysis code and language specifications.
Revers opens with the current directory as the workspace root. Select the folder name in the window
header or choose **Workspace menu → File → Open Folder** to change it.

## Startup and settings

By default, Revers opens **Welcome**. On first launch, **Continue to Editor** focuses the existing
**untitled** tab. The shortcut examples use Revers defaults for the focused panel. Your active keyboard
profile can change them. From **Welcome**,
you can also create a file (**New File**, `Ctrl+N`), open a text file (**Open File…**, `Ctrl+O`), open
a folder (**Open Folder…**) or image (**Open Binary…**), or open the agent panel (**Open Agent Panel**).
Use **Open Command Palette** (`Ctrl+Shift+P`) to open the palette. To start in the editor next time,
clear **Show Welcome on startup**, or choose **Settings → On startup → Editor** and select **Apply**.

Find **Welcome**, **Settings**, and **Extensions** under **Workspace menu → View** or on their page tabs.
**Open Settings** uses `Ctrl+,` and **Explore Extensions** uses `Ctrl+Shift+X`. Use **Back to Workspace**
or `Esc` to return to work. On macOS use `⌘` in place of `Ctrl`.

In **Settings**, change font size, tab width, line wrapping, and line numbers. **Apply** saves and
applies the values. **Cancel** discards unsaved form changes. **Reset editor defaults** fills the form
with the default values. Select **Apply** to save the reset.

The settings path depends on the operating system.

- Windows — `%LOCALAPPDATA%\Revers\settings.json`.
- macOS — `~/Library/Application Support/Revers/settings.json`.
- Other systems — `$XDG_CONFIG_HOME/revers/settings.json`, or `~/.config/revers/settings.json` if
  `XDG_CONFIG_HOME` is absent or not absolute.

If Revers cannot read settings at startup, **Welcome** opens with defaults. You can still use the editor.
Settings and keymap writes are blocked until the file can be read. After addressing the cause, select
**Reload settings** in **Settings**. If a write fails, the last loaded settings remain active.

### Import from Zed

In **Settings → Import from Zed**, select `settings.json`. Review font size, tab width, line wrapping,
and line-number visibility. **Use in Settings** copies selected values into the form. **Apply** saves
them in Revers.

In **Settings → Keyboard Shortcuts → Manage…**, select **Get Zed 1.33.0 Keymaps** or a local keymap
folder. Select user `settings.json` and `keymap.json` separately. Choose a platform, base, and editor mode.
Find a shortcut and open its row to see the source context and action availability. Previewing another
platform leaves the current profile active. **Apply Profile** enables supported actions after confirmation.
Imported actions run as Revers commands in the application. **Restore Previous** and **Restore Revers Defaults**
return to the previous or default profile. The Zed files stay at their source, and Revers caches the official
set after an explicit download.

In **Source**, the imported previous-word delete with default options removes only the preceding
line ending at the start of a line, keeping CRLF together and leaving the previous word intact.
It removes a run of two or more spaces separately and deletes adjacent punctuation one grapheme at
a time, leaving a closing partner to the right intact. Preview shows unavailable Zed options and services.

For Revers-specific shortcuts, use `revers_keymap::HexFind` and `revers_keymap::HexGoToOffset` in
`Hex`. `revers_keymap::HexPreviewBytes` in `HexEditInput` previews an edit and leaves applying it to
the review UI. `revers_keymap::ReviewDebugLaunch` in `Workbench` opens the launch review.
For example, add this section to your user `keymap.json`:

```jsonc
[
  { "context": "Hex", "bindings": { "alt-f": "revers_keymap::HexFind", "alt-g": "revers_keymap::HexGoToOffset" } }
]
```

### Language extensions

Use **Search Extensions** to find a language or binding by name, filename, or suffix. Filter with **All**,
**Installed**, or **Not Installed**. Select **Disable** or **Enable** for a built-in language. Files for a
disabled language open as plain text. For an installed binding, **Details** shows its rules, **Enable** and
**Disable** change its status, and **Remove** asks for confirmation.

Select **Install** for **C++ Headers** to review the C++ mappings for `.hh` and `.hxx`. For a custom binding,
save a declarative `.json` manifest and choose **Install from File…**. Under **Review Extension**, check the
rules and select **Install** or **Cancel**.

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

`filename` matches the entire filename. Use `suffix` without the dot. The `language` field accepts
`rust`, `c`, `cpp`, `bash`, `python`, `json`, `toml`, `typescript`, or `javascript`. A binding extends
highlighting to new names and suffixes. Built-in suffixes are reserved.

For an external LSP server, open a saved source file and select **Connect Language Server…**. Choose the
language, installed server, and working directory. Confirm **Trust and Start**. Commands supported by the
server then become available, including **Go to Definition**, **Find References**, and **Language Server Diagnostics**.
**Stop Language Server** ends the session.

## Source and static analysis

1. Start writing in **untitled** or open a text file in **Files**. Use **+** for a new buffer. Source files
   and the open image share a tab strip. Switch by clicking a tab or using **Previous tab** and **Next tab**.
   The active tab stays visible as the area narrows. **File actions** above the code offers **Open File…**,
   **Save**, and **Save As…**. The source tab's right-click menu offers **Save**, **Save As…**, and
   **Close Tab**. `Ctrl+S` saves a file or asks for a path for **untitled**. On a conflict, **Use disk version**
   accepts the disk version and **Replace shown version** saves your edits over the version on display.
2. Open an image through **Workspace menu → File → Open Binary**. For Universal Mach-O, choose the slice first.
   To open a file with no container as a Raw image, choose **Analysis actions → Configure Raw**. Search by
   processor or variant for a SLEIGH language, choose **Compiler / ABI**, enter a hexadecimal base, and
   select **Open Raw Binary**. The fields show the full ID below them. When you reopen a saved file normally,
   the project supplies its settings.
3. For Hex, right-click a file in **Files** and choose **Open in Hex**. The editor offers the same choice if
   a file cannot open as UTF-8. Saved projects and recognized containers keep their open behavior, including slice
   selection. A nonempty file in an unknown format opens as bytes with file offsets starting at zero and without
   processor selection. Using **Open in Hex** on the same image again without an address preserves the start of the
   page and the selected byte.
4. In Hex, select a byte by clicking its hexadecimal value or corresponding ASCII character. **Selected** below
   the table displays its address, hexadecimal value, and decimal value. In a narrow panel, the row address stays
   above two groups of eight bytes and their ASCII text. Use arrow keys to move, `Home` and `End` to reach row
   edges, and `Page Up` and `Page Down` to change page. The report menu offers **Working Bytes** and **Original Bytes**.
5. Enter an address in the field above the report, such as `File:0x0` or `VA:0x1000`, and select **Go to Address**.
   **Workspace menu → View → Show Navigation** opens **Navigate**, where **Back** and **Forward** restore the
   position and report. **Analysis** also offers strings, search, instructions, P-code, calls, and references.
   In pseudocode, select text and use **Go to Instruction** when the selection has a confirmed address.
6. Open **Changes** through **Workspace menu → View → Show Binary Changes**. Add a note or use
   **Preview Patch**, then choose **Apply Patch**. Request a new preview if the address or revision changes.
   **Undo**, **Redo**, and **Save** apply to analysis markup.

Select **IDE** or **ADE** in the status bar to switch modes. Both share the workspace, source files, and
open analysis. The status bar shows and hides the side and bottom panels. Open individual panels from the
**Workspace menu** or the command palette (`Ctrl+Shift+P`).

**Search Project** searches source files in the workspace. **Find in Source** and **Replace in Source** act
on the current buffer. **Go to Line or Column** opens a position in the file. Revers checks that matched text
is still current when navigating to a search result.

In **Show Git Changes**, select a file to view **Staged** or **Unstaged** changes. A path can have both diffs.
**Open Source** opens the working file if still available and preserves an already open unsaved buffer.
The panel reads status and diffs without writing to the index.

**Save** in **Changes** writes `<binary-name>.revers.json` next to the binary, storing open options, annotations,
and byte edits. The original binary stays intact. On a save conflict, reopen the project and review the latest
markup. To create a separate file, open **Export** below **Analysis** and choose an unused path. Export original
or working bytes, the current accepted report page as JSON, or user observations as SARIF. A working-copy export
includes applied edits.

### Search and edit bytes in Hex

- **Find** (`Ctrl+F`) searches the active address space and selected byte layer. In **Hex**, enter pairs such as
  `4D ?? 90`, where `??` matches any byte. **Text** searches UTF-8. Use `Enter` or `F3` for the next match and
  `Shift+Enter` or `Shift+F3` for the previous match. **Next match** and **Previous match** are also available.
- **Go to offset** (`Ctrl+G`) takes an absolute offset in the `File` space, in decimal or with a `0x` prefix.
  To move relative to a selected byte with a file offset, use `+` or `-`, such as `+0x10`. Select **Go** or press
  `Enter`. For example, a search match or jump to `File:0x21` selects row `0x20`, column `01` in the 16-byte layout.
  **Back** and **Forward** restore the exact selected byte.
- In **Working Bytes**, select a byte with a file offset. Open **Edit** with the button, `F2`, or by
  double-clicking a byte. Enter Hex pairs to replace bytes at that address without changing the range length.
  Review the old and new bytes with **Preview**, then select **Apply**. **Undo** and **Redo** act on working
  edits. Closing the form retains the draft. Return to its byte or discard the draft with **Clear**.
  **Export working bytes** creates a separate copy with applied edits. **Save** in **Changes** saves the project.

### Symbols and source lines

**File Symbols** in the report menu shows object file information. **Debug Symbols** shows debug information.
For your own PE file, choose a matching PDB through **Analysis actions → Select PDB**. Revers checks that it
matches the build. The PDB association applies to the open document. **Source Lines → Open Source** opens
a confirmed line in a file inside the workspace root. **Sections**, **Relocations**, and the type report show
data for their corresponding addresses and identifiers.

## GNU Bash

Select **Show Bash** in the status bar, then **Start Bash**. You can also open it through
**Workspace menu → Run → Show Bash**. For a Windows package with the portable runtime, extract the entire
archive, open `revers.exe`, and keep `bash/usr/bin/bash.exe` at that path relative to it. Keep
`revers-wsb-launcher.exe` alongside the application for optional Windows Sandbox use. The console uses
the bundled runtime without a startup download, Git for Windows, or WSL. A source
build creates the application executables. To assemble the runtime next to a local Debug build, run
this command from the repository root in PowerShell 7 with the MSVC tools on PATH.

```powershell
& './scripts/release/stage-bash.ps1' -Destination (Join-Path $PWD 'target/debug/bash') `
    -Dumpbin (Get-Command dumpbin.exe -CommandType Application).Source
```

To explicitly choose another GNU Bash, use **Bash options → Choose Bash…** or set `REVERS_BASH` to an absolute
executable path before starting Revers.

```powershell
$env:REVERS_BASH = 'C:\path\to\bash.exe'
& '.\target\debug\revers.exe'
```

On Unix, Revers searches `/bin/bash` and `/usr/bin/bash` for native Bash. The interactive terminal and requests
from ACP use separate processes. The editor, analysis, and ACP features that do not run shell tasks are available
without Bash.

**Run** above the code runs a saved `.sh` or `.bash` file through GNU Bash from the script directory.
Save any changes first. The lower **Run** tab shows output and status. **Stop Run** stops that run and leaves
the interactive **Bash** terminal running. Reopen output with **Workspace menu → Run → Show Run Output**.

For a task in `.zed/tasks.json`, choose **Workspace menu → Run → Run Project Task…** and select it by name.
Review the command, arguments, directory, environment, and destination before confirming.
**Repeat Last Project Task…** opens the review again. **Local** runs tasks through GNU Bash. See
[Run and Debug environments](docs/environments.md) for Docker and Windows Process Security Environment.

## Debug your own program

Open **Debug** with **Show Debug** in the status bar or **Workspace menu → Run → Show Debug**. The working
directory is shown beside the status during launch setup. Install `lldb-dap` separately.

| Field | Value |
|---|---|
| **Adapter** | Absolute path to `lldb-dap.exe` on Windows or `lldb-dap` on another system. The previous Windows verification used LLVM 22.1.8. |
| **Runtime** | Adapter dependencies directory, if your adapter build needs it. On Windows it may be the directory containing a compatible Python library, such as `python311.dll` for the tested configuration. |
| **Program** | Absolute path to your own build. Compile it with debug information to stop at source lines. |
| **Arguments** | Target arguments as a JSON array, such as `[]` for no arguments. |

To set **Runtime** before starting Revers, set `REVERS_DAP_RUNTIME` to the absolute path of the adapter's
dependencies directory. On Windows, that directory is added to the child process's PATH.

Under **Breakpoints**, use **Source** to choose a file, enter a line number, and select **Add Breakpoint**.
Then explicitly select **Launch**. To copy the path of the open image into **Program**, choose
**Workspace menu → Run → Use Analysis Program in Debug**. Opening a binary in **Analysis** performs static
analysis only. Use the matching static build to map debug stops to a virtual address. Select a saved stop from
history, or select **Live** to return to the current session. Execution commands apply to the live session.
**Disconnect** closes the session.

### Browse and search process memory

After using **Launch** on your own program, open **Live Memory** in **Debug**. DAP `readMemory` requires all
threads to be stopped. Enter a hexadecimal **Runtime address** with a `0x` prefix or select **Use Current PC**,
set **Length in bytes**, and select **Browse**. **Previous** and **Next** page through that range. `??` marks
missing data. The panel counts inaccessible and unreturned bytes separately.

For an initial search, choose **Hex**, **UTF-8**, **U8**, **U16 LE**, **U32 LE**, or **U64 LE**, enter a value,
and select **Find**. The search covers the specified range. After **Continue** and another complete stop of
the same program, select **Equal to Value**, **Changed**, or **Unchanged**, then **Refine**. Refinement checks
the addresses from the preceding results in the initial search range, even if you changed the address in the
top field. For **Equal to Value**, enter a value of the same format and length. Unavailable values are skipped
and counted. Select a result to view its bytes. For values longer than 16 bytes, **Value Bytes** shows the bytes
from the previous and current stops.

**Cancel** interrupts the operation. The application writes results to temporary files, so many matches require
disk space. **Live Memory** reads memory only from the program started through **Launch** in the current debug
session.

### Save process memory

Start your own program with **Launch** and the LLDB adapter above. When all threads have stopped, select a frame in
**Live**. If the adapter supports DAP `readMemory`, **Memory Dump** is available by **Read PC Memory**.
Enter a hexadecimal **Runtime address** with a `0x` prefix or select **Use Current PC** for the selected frame's
program counter. Set a decimal **Byte offset**, with a sign if needed, and a positive **Length in bytes**.
Reading starts at the address adjusted by the offset.

Select **Save Memory Dump…** and choose an unused filename, such as `memory.bin`. **Cancel Dump** interrupts
the read. A change in the current stop, cancellation, or an incomplete read leaves no final file. Existing
files are preserved. A dump contains raw process memory. Export from **Analysis** works on the open static image.

## ACP and external MCP

Choose **Workspace menu → View → Show Agent** and select **Add Harness**. In **Harness profile**, specify
**Harness name** and enter the absolute path to an installed ACP v1 stdio executable under **Executable**,
for example `C:\path\to\acp-adapter.exe`. In **Arguments**, enter each argument as a separate string in a
JSON array. Use `[]` if your adapter takes no arguments, or supply the arguments it documents.

Leave `{}` in **Environment overrides** and **Session budgets** to retain the defaults.
Select **Save Harness**, choose the profile, select **New Thread**, and confirm with **Start**.
Profiles are kept in the window's memory until it closes. Each thread has its own process. The project
provides the working directory when the process starts. The protocol has been checked with local implementations.

Open **Workspace menu → View → Show Threads** for the list. Threads are grouped by working directory.
**Search threads** matches thread titles and directory paths. In a wide window, the header contains search and
the new-thread button. In a narrow window, both stay in **Threads**. Use **Harness profiles** to select
or add a profile. Select a thread to open it in **Agent**.

Select text in the editor and choose **Attach selection to Agent** above the code, or **File → Attach Selection**
in the workspace menu. In **Analysis**, **Attach** below the report adds it to the draft. Review the draft before
**Send**. To allow requests to start GNU Bash, enable **Allow the harness to request GNU Bash -c** in the profile.
Permission requests and commands appear in the thread. Decline requests you do not want to execute. Connect only
programs you trust. The child process runs with your account's permissions. ACP approvals gate requests through
the client protocol. The process can independently access files, use the network, and start programs within its
host permissions. Select **Thread options → Disconnect** to terminate the connection.

An external MCP client starts `revers.exe --mcp <path-to-binary>` over stdio. Pass the path as one argument.
For Raw, first save the project with the selected SLEIGH language, compiler, and base address.
The server opens the saved snapshot at startup. Restart it to read newly saved markup.

For a client using `mcpServers`, replace the example paths with absolute paths to your files.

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

`analysis_snapshot` returns details about the open image. `analysis_report` reads a report and
`analysis_bytes` reads a range of original or working bytes. The server accepts one computation request at a time.
An input message or computation result is limited to 16 MiB including JSON encoding. For large reports,
request fewer rows or a smaller range.

## Verification scope

- Owned PE32+ and ELF64 samples, including uncompressed DWARF 5 sections embedded in ELF64 and RSDS/C13
  in the verified PE/PDB pair. Separate DWARF files, compressed sections, and C11 were outside the tested scope.
- Thin Mach-O as a selected slice and owned Universal Mach-O fat32/fat64 containers.
- Specific Raw pairs for x86, ARM, Thumb, AArch64, MIPS, and AVR8. Listing a pair does not guarantee
  decoding for every image. ARM LEBE supports bytes and mapping. Analysis for that mixed byte order is unavailable.
  The current block view targets x86 and x86-64.
- In an earlier partial native Windows run, a source file with Cyrillic characters and spaces opened, its
  selection was attached to an ADE draft without sending, and the IDE selection was restored on return.
  GNU Bash 5.3.20 kept its prompt across the mode switch. Debug showed the LLDB and Runtime paths.
  Bash command input, PTY resizing, and an LLDB session were verified in GPUI TestAppContext with real
  processes. MCP was verified over stdio with the built application.

## License and contributing

Original Revers materials are available under the [Revers No Claude License 1.0](LICENSE).
The license allows use of Revers together with Claude for your own projects. It restricts submitting
Revers source code to Claude for analysis, edits, and training, and using covered material to train
or fine-tune Claude or other models for Anthropic.

Third-party components have their own terms. See [code and dependencies](third-party/README.md) and
[theme, icons, and fonts](crates/desktop/assets/README.md).

See [CONTRIBUTING](CONTRIBUTING.md) to propose changes. Use [SECURITY](SECURITY.md) to report a vulnerability privately.

# Changelog

[Русский](docs/ru/CHANGELOG.md) · [简体中文](docs/zh/CHANGELOG.md)

## [Unreleased]

### Added

- **Source** adds find and replace in the open file, go to line and column, line commands, and tab switching. **Go to File** searches by path, and project search includes unsaved text from open tabs.

- **Settings** imports font size, tab width, line wrapping, and line-number visibility from a selected Zed file. Preview shows the supported values before you transfer and save them with **Apply**.

- **Settings → Keyboard Shortcuts** previews Zed keymap profiles and shows which bindings Revers can apply. Supported bindings include editor commands in Vim, Helix, and Emacs modes and commands for workbench panels such as Git, Run, Debug, the terminal, and Hex. Previewing another platform leaves the current profile active.

- Command palette and workspace menu hints show the active shortcuts for the current focus. The recent source switcher lists open tabs in activation order.

- When the active profile binds **F9** to breakpoint toggling, the key toggles a breakpoint on the current line of the focused, saved source file.

- **Git Changes** shows staged and unstaged changes, new files, and text diffs. Navigate to **Source** from a changed line.

- **Source** can connect to an explicitly approved local language server for diagnostics, definitions, references, hover information, and completion. Rename previews edits before applying them to open buffers.

- **Run Project Task…** reads tasks from `.zed/tasks.json` and previews the command, working folder, and destination. Repeating a task opens the review for confirmation again.

- **Extensions → Environments** previews and imports installed environment profiles, confirms trust, and selects **Run** and **Debug** destinations independently. **Run** shows the selected inputs and settings before confirmation.

- **Extensions → Environments** adds built-in **Windows PSE** with explicit enablement and an availability check. On a compatible Windows host, it runs console Win32 `.exe` files with read-only inputs and a separate results directory.

- Added a [Run and Debug environments guide](docs/environments.md) for Docker, Windows Sandbox, Windows PSE, and third-party Bridge v1 providers.

- Added the Revers license terms, contribution guidance, and two GitHub forms for bugs and proposals. The security policy describes private vulnerability reporting.

- **Welcome** opens the editor, files, folders, images, and the agent panel. **Settings** sets the startup page and saves editor preferences in the user profile.

- **Extensions** searches and disables built-in languages and installs declarative language mappings from local JSON. The catalog includes a **C++ Headers** example for `.hh` and `.hxx`.

- **Memory Dump** in **Debug** saves a memory range from your own program to a separate file without overwriting an existing one while the debugger has stopped the program.

- **Live Memory** in **Debug** reads and searches the selected memory range of your own program when it is fully stopped. **Refine** compares found addresses at the next stop.

- Hex adds masked byte and UTF-8 text search, jumps by file offset, and working-byte edits with preview, undo, redo, and working-copy export. Search and jumps preserve row alignment.

- **Run** launches saved `.sh` and `.bash` files through GNU Bash from the script directory. The separate **Run** tab shows output and provides Stop. The interactive terminal remains running.

- **Open in Hex** is available from the file tree and after a file cannot open as UTF-8. The table connects the address, byte and ASCII, reflows rows on narrow panels, and supports keyboard navigation. Reopening the same image without an address preserves the page start and selected byte.

- IDE and ADE share a workspace folder, file tree, source tabs, and analysis and navigation panels. The editor shows conflicts with changed file versions.

- Universal Mach-O slice selection saves the slice identifier and limits reads and edits to its range.

- Raw images support searchable selection of a built-in SLEIGH language and ABI, validation of the pair, and persistence when reopening a project.

- Navigate from pseudocode to confirmed instructions and back to the previous selection. The references report lists calls, branches, and confirmed data references.

- Added reports for file and debug symbols, types, sections, and relocations, selection of a verified PDB, and navigation to source lines from DWARF and PDB.

- Address-space views show original or working bytes, mapping transformations, and unavailable ranges separately from virtual memory.

- Export original and working copies, the current analysis page as JSON, and user observations as SARIF.

- The DAP panel launches an explicitly selected program and shows stops, breakpoints, frames, registers, and accessible memory bytes.

- Interactive GNU Bash and independent ACP threads support drafts, attachments, permissions, cancellation, and separate Bash tasks.

- External MCP clients can read a saved project snapshot over stdio through `revers --mcp <path>`.

- A shared API ties reports to a document revision, searches bytes and strings, and reports x86 calls and blocks.

- The project stores names, types, comments, bookmarks, and byte edits separately from the original and detects external changes.

- Documented the shared IDE and ADE navigation on GPUI Kit, integration with the core and debugger, and agent connections through ACP, Bash, and MCP.

- Analysis includes instructions, P-code, function discovery, call relationships, names, and Rust decompilation.

- Load ELF, PE, Mach-O, or raw images at a specified base and read the memory map with zero-filled regions.

- Loaders, address spaces, and decoders have independent Rust interfaces.

- The core keeps document revisions, rejects conflicting edits, and supports undo and redo.

### Changed

- **Open in Hex** opens nonempty files of unknown format as file bytes. Saved projects, recognized containers, and slice selection retain their behavior.

- The workspace styling uses Espresso (Blur), FantastIcons, and bundled IBM Plex Sans, MesloLGL Nerd Font Mono, and IntoneMono Nerd Font. The guide reflects the current interface.

- The window header offers folder selection and the workspace menu. The status bar includes modes and panel buttons. Source files and the open image share a tab strip with arrows, and the active tab stays fully visible as space narrows. The editor starts with **untitled**, with save commands in the source tab menu.

- Thread search and creation appear in the header on wide windows when **Threads** is open. In narrow windows, they are available in the panel. Threads group by working directory, with session settings and disconnect under **Thread options**.

- Analysis puts the address and report picker above the content and export and attach below it. **Debug** shows the target and commands in a compact panel, with scrollable stop data and memory.

- Working memory uses an original snapshot and a sparse edit layer. Analysis providers read the open revision without a full working copy of the file.

- Saving markup is coordinated across processes. When the original changes or newer saved markup is present, the application rejects the conflicting write.

- The decompiler reads data and instructions through the project map. A truncated instruction reports an error.

- For GPUI Kit compatibility, the project now uses Rust 1.101.0 and a local version of the processor module.

- On Windows, the built-in Bash console resolves the app-local GNU Bash runtime. The Windows bundle layout keeps Bash and its command-line tools alongside Revers so the console, scripts, and tasks can use the same runtime.

- Public documentation is available in English, Russian, and Simplified Chinese, with a shared index for guides, contribution rules, and credits.

### Fixed

- Imported editor keys work in Source according to focus and mode. Search and rename retain their own input, and plain Backspace and Enter leave the source unchanged in Vim and Helix command modes.

- **Enter** opens the selected result in **Go to File**. An invalid entry in **Go to Line or Column** now shows an error and keeps the dialog open.

- Imported Zed move and selection commands for line beginnings and ends respect soft-wrap and indentation options.

- Imported previous-word deletion in **Source** keeps the preceding word intact at LF or CRLF boundaries and removes runs of two or more spaces separately. It removes one adjacent punctuation grapheme at a time and leaves a closing partner to the right intact. Nondefault deletion options remain unavailable.

- Imported shortcuts in **Files** open the selected file in a regular Source tab, expand or collapse the selected directory, or show the menu for the selected entry.

- **Arguments (JSON array)** is accessible in a compact **Run** panel. After **Cancel** in a project task review opened from **Source**, focus returns to the source tab and selection is preserved.

- **Stop** cancels an approved **Run** or **Debug** while inputs are still being checked. **Docker** checks for built-in seccomp and can confirm removal of a stopped container after a lost reply.

- Analysis report rows and Universal Mach-O slice rows have separate accessibility IDs.

- In the narrow Analysis panel, the full call address and target address, line information, and source navigation remain available.

- Returning to the editor after Attach in ADE restores selection and focus.

- During analysis export, the window stays open until the write finishes.

- Short Thumb instructions decode at the edge of the available range. Truncated required instruction bytes or an executable MIPS delay slot produce an error.

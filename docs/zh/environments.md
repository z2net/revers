# 运行与调试环境

[English](../environments.md) · [Русский](../ru/environments.md)

打开 **Extensions → Environments**，分别选择 **Run destination** 和 **Debug destination**。
两者默认使用 **Local (host)**，程序以你的账户权限运行。隔离配置仅向来宾提供启动审阅中列出的文件和一个独立的结果目录。

| 目标环境 | Run | Debug |
| --- | --- | --- |
| **Windows PSE** | 在同一 Windows 主机运行 Win32 控制台 `.exe` | — |
| **Docker** | 运行无窗口的 Linux 程序。若运行 `.sh` 或 `.zed/tasks.json` 中的任务，镜像需要 GNU Bash | 同一 Linux 镜像中的 `lldb-dap` |
| **Windows Sandbox** | 在来宾 Windows 窗口中运行 Win32 程序 | — |
| **Bridge v1** | 在所选提供程序的能力范围内运行 Windows 或 Linux 程序 | 如果提供程序声明支持，则通过 stdio 使用 DAP |

不可用的配置仍保持选中并显示错误。如果要在本机运行，请手动将目标环境切换到 **Local (host)**。
**Run** 和 **Debug** 的配置不影响交互式 **Bash** 终端。

## Windows PSE

1. 在 **Windows PSE** 卡片上选择 **Check availability**。**Available for console Run** 表示
   Windows 接受控制台进程所需的策略。Revers 会在 **Review Launch** 时检查目标程序，并在启动时再次检查。
2. 选择 **Enable…**，查看限制，确认 **Enable Windows PSE**，再在 **Run destination** 中选择 **Windows PSE**。
   此内置配置无需导入 JSON，也无需安装 Docker 或 WSL。
3. 打开 **Workspace menu → Run → Show Run Output**，选择 **Choose Program…**，从当前工作区文件夹选择已保存的
   控制台 `.exe`。按下方步骤审阅并确认启动。

PSE 不提供 IP 网络、访问用户剪贴板的权限或来宾应用窗口。输入文件为只读，程序将结果写入本次运行的独立目录。
来宾不继承主机环境。Revers 传入系统 `SystemRoot`，将 `LOCALAPPDATA`、`TMP` 和 `TEMP` 指向本次运行专用的
临时路径，并设置 `REVERS_INPUT` 和 `REVERS_OUTPUT`。Windows 可能在容器中重定向临时路径。
如果程序依赖已存在的临时子目录，可能需要在自己的临时目录中创建该子目录。

**Disable** 阻止通过此配置发起新运行。若配置不可用，请在卡片上查看原因。
Windows PSE 不支持 Bash、Bash 项目任务、DAP 或带可见窗口的程序。

## 已安装的配置

在 **Extensions → Environments** 中选择 **Add Profile…**，再选择 JSON 定义。审阅已安装工具的路径、策略和目标环境，
然后选择 **Trust Profile**。通过 **Replace and Trust** 替换已保存的定义。通过 **Review…** 查看已保存的配置，
通过 **Remove…** 从 Revers 中移除。更改可执行文件或其内容后，需要重新确认信任。

配置中的本机可执行文件必须已安装，且其绝对路径位于工作区之外。请仅批准你信任的工具和依赖。
提供程序在主机上运行，目标程序在所选来宾环境中运行。

### Docker

在 Windows 上启动 Docker Desktop 的本地 Linux Engine，并启用内置 seccomp。提前安装镜像，
使用 `docker image inspect` 显示的完整本地 `sha256:…` 标识。Revers 使用指定的本地命名管道检查镜像，
以 `--network=none` 启动。请在镜像中准备所需工具，提供 Linux 来宾中 Bash 和 DAP 适配器的绝对路径。
镜像未提供的能力填 `null`。请将以下示例中的路径和镜像标识替换为实际值。

```json
{
  "schema": 1,
  "name": "Docker Linux",
  "isolation": "strict_offline",
  "policy": {
    "startup_timeout_ms": 30000,
    "stop_timeout_ms": 30000,
    "run_timeout_ms": null,
    "bridge_max_frame_bytes": null
  },
  "backend": {
    "kind": "docker",
    "executable": "C:\\Program Files\\Docker\\Docker\\resources\\bin\\docker.exe",
    "local_endpoint": "npipe:////./pipe/dockerDesktopLinuxEngine",
    "image_id": "sha256:<full local image identifier>",
    "guest_bash": "/bin/bash",
    "guest_dap": "/usr/bin/lldb-dap"
  }
}
```

`policy` 中的超时以毫秒为单位。设置 `run_timeout_ms: null` 后，程序会运行至自行退出或由你停止。
Revers 使用已安装的镜像。[Docker none 网络驱动](https://docs.docker.com/engine/network/drivers/none/)

### Windows Sandbox

启用 Windows Sandbox，并使用可返回机器可读会话列表的 `wsb.exe` CLI 版本。
指定与 Revers 属于同一构建的已安装 `revers-wsb-launcher.exe`，启动器将在来宾中运行。
沿用上一节的 JSON 结构，改用另一个 `name`，将整个 `backend` 对象替换为下列对象并填写实际安装路径。

```json
{
  "kind": "windows_sandbox",
  "executable": "C:\\Windows\\System32\\wsb.exe",
  "guest_launcher": "C:\\Program Files\\Revers\\revers-wsb-launcher.exe"
}
```

Run 打开单独的 Windows Sandbox 窗口。输入位于 `C:\ReversInput`，来宾可以写入 `C:\ReversOutput`。
网络、剪贴板、打印机、麦克风、摄像头和虚拟 GPU 均已禁用。Run 通过来宾启动报告显示结果。
Windows Sandbox CLI 不提供控制台输出流。
[Windows Sandbox CLI](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-cli) ·
[Windows Sandbox 配置](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-configure-using-wsb-file)

### 第三方 Bridge v1

使用已安装的 Windows 提供程序及其约定的目标标识。在同一 JSON 中替换 `name` 和 `backend`，
将 `bridge_max_frame_bytes` 设为不大于 `4294967295` 的正整数。限制包括末尾的 LF，并适用于控制行。

```json
{
  "kind": "bridge",
  "executable": "C:\\Tools\\MyVmBridge\\vm-bridge.exe",
  "protocol": 1,
  "target_id": "workbench-win",
  "guest": "windows"
}
```

Linux 来宾使用 `"guest": "linux"`。提供程序必须落实来宾隔离边界，禁用网络和主机秘密信息传输，
提供只读输入，并将写入限制在结果目录。握手声明的 `strict_offline` 必须符合实际策略。
Revers 不替提供程序安装虚拟机监控程序或服务。

#### Bridge 控制协议

Revers 仅调用 `--revers-environment-stdio control` 和 `--revers-environment-stdio attach`。
请求从 stdin 传入，为一行 UTF-8 JSON，以 LF 结尾。每个响应回传 `protocol: 1`、`operation`、
`target_id`，并包含 `ok`。`control` 在 stdout 写入一行响应后必须关闭输出流。诊断信息发往 stderr。
拒绝时返回 `ok: false`、`code` 和 `message`，并包含已知的运行尝试和资源标识。

| 操作 | 请求 | 成功响应 |
| --- | --- | --- |
| `hello` | `isolation: "strict_offline"` | `guest`、`isolation`、`capabilities`，其中包含布尔值 `run`、`run_gui`、`dap_stdio`、`dap_gui`。只查询能力，不启动目标。 |
| `prepare` | `attempt_id`、`isolation`、`kind`（`run` 或 `debug`）、`gui`、`target`（包含 `mode`，值为 `program` 或 `bash_script`，以及 `path`）、`cwd`、`argv`、`input_dir`、`output_dir`、`manifest`、`snapshot_digest` | `attempt_id`、`resource_id`、`ownership_proof`、`state: "prepared"`。预留资源，不启动目标。 |
| `inspect` | `attempt_id`，若已知再提供 `resource_id` 和 `ownership_proof` | 本次尝试的标识与状态。退出时返回 `state: "exited"`、`exit_code`（32 位有符号整数或 `null`）和 `cleanup.state`（`confirmed`、`failed` 或 `unconfirmed`）。 |
| `stop` | `attempt_id`、`resource_id`、`ownership_proof` | 标识和 `state: "stopping"`，或者最终报告。必须可安全地重复 Stop。 |

在产生副作用之前，将尝试和资源关联起来，以便响应丢失后 `inspect` 可恢复所有权信息。
`unknown_attempt` 表示资源确实不存在，只有在确认不存在时才使用。对同一请求重复执行 `prepare` 时
应返回同一标识。若相同 `attempt_id` 的请求内容变化，则应拒绝。`stop` 只应作用于 `ownership_proof` 经验证的资源。

`manifest` 包含形如 `[{"relative":"…","digest":"…"}]` 的条目。`relative` 是 `input_dir` 内规范化后的相对路径，
`digest` 是已暂存文件内容的 BLAKE3 十六进制摘要。`snapshot_digest` 是按列表顺序将条目序列化为紧凑 JSON 数组后，
对其 UTF-8 字节计算的 BLAKE3 十六进制摘要。每条记录先写 `relative`，再写 `digest`，不包含原始的主机绝对路径。
Revers 暂存时会规范化相对路径，拒绝超出根目录的路径和来宾路径冲突。

`attach` 时，Revers 发送 `prepare` 返回的标识和所有权证明。只有第一次有效的 `attach` 可以启动目标。
stdout 的第一行必须返回 `state: "ready"`、`kind`、`gui` 和标识。对于 Run，还需添加布尔值 `output_streams`。
Revers 在发出请求后关闭 stdin。若提供程序声明有输出流，Ready 之后 stdout 直接传输程序输出。
对于 Debug，还需提供来宾绝对路径 `program` 和 `cwd`，以及将同一批已暂存相对文件名映射为来宾绝对路径的
`paths` 对象。Linux 使用 `/…`，Windows 使用带盘符和反斜杠的路径。路径组件不得包含 `.`、`..` 或控制字符。
Ready 后，stdin 和 stdout 直接传输 DAP。attach 成功时，stderr 由目标或适配器使用。
attach 的 EOF 表示流已关闭。Revers 通过 `inspect` 确认退出和清理。

## 审阅与停止

- **Run。** 保存 `.sh` 或 `.bash` 文件，选择代码上方的 **Run**。使用隔离配置时，还可打开 **Show Run Output**
  并选择 **Choose Program…**。通过 **Add files…** 添加所需文件。参数采用 JSON 字符串数组格式，可以包含空字符串。
  选择 **Review Launch**，核对输入文件和目标环境，再确认 **Run in …**。**Stop Run** 停止选中的会话。
- **Project tasks。** 打开 **Run Project Task…**，选择任务，核对命令、参数、工作目录和目标环境。
  使用 Docker 时，确认 **Review Staging** 和文件列表。**Repeat Last Project Task…** 会在运行前再次显示审阅。
- **Debug。** 打开 **Show Debug**，选择已保存且含调试信息的程序。通过 **Add files to snapshot…** 添加所需源码，
  核对 **Working directory** 和参数。选择 **Launch**，审阅快照并确认 **Debug in …**。隔离会话使用配置中的来宾适配器。
  **Disconnect** 结束调试。

启动审阅列出工作目录、程序、参数、环境设置和快照文件。快照不包括整个目录、指向工作区之外的链接和未保存的修改。
如果审阅后待暂存的原文件或配置发生变化，请重新审阅。**Results** 包含本次运行的输出。
如果无法确认清理，Revers 会显示错误，并可能保留 **Partial results** 供查看。

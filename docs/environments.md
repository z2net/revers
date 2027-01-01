# Run and Debug environments

[Русский](ru/environments.md) · [简体中文](zh/environments.md)

Open **Extensions → Environments** to choose **Run destination** and **Debug destination** independently.
Both default to **Local (host)**, which runs a program with your account's permissions. An isolated profile
gives the guest only the files listed in the launch review and a separate results directory.

| Destination | Run | Debug |
| --- | --- | --- |
| **Windows PSE** | Console Win32 `.exe` files on the same Windows host | — |
| **Docker** | Linux programs without a window. The image needs GNU Bash for a `.sh` script or a task from `.zed/tasks.json` | `lldb-dap` in the same Linux image |
| **Windows Sandbox** | Win32 program in a guest Windows window | — |
| **Bridge v1** | Windows or Linux within the chosen provider's capabilities | DAP over stdio if the provider advertises it |

An unavailable profile stays selected and displays an error. To run locally, explicitly switch the destination
to **Local (host)**. The **Run** and **Debug** profiles do not change the interactive **Bash** terminal.

## Windows PSE

1. On the **Windows PSE** card, select **Check availability**. **Available for console Run** means
   Windows accepts the required policy for a console process. Revers checks the specific program at
   **Review Launch** and again when you start it.
2. Select **Enable…**, review the restrictions, and confirm **Enable Windows PSE**. Choose **Windows PSE**
   under **Run destination**. This built-in profile requires no imported JSON, Docker installation, or WSL.
3. Open **Workspace menu → Run → Show Run Output**. Select **Choose Program…** and choose a saved
   console `.exe` from the open workspace folder. Review and confirm the launch as described below.

PSE provides no IP network, access to the user's clipboard, or guest application window.
Inputs are read-only and the program writes results to a separate attempt directory.
Revers passes the system `SystemRoot`, assigns a private temporary path to `LOCALAPPDATA`, `TMP`, and `TEMP`,
and sets `REVERS_INPUT` and `REVERS_OUTPUT`. The guest does not inherit the host environment.
Windows can redirect the temporary path within the container. A program that expects an existing temporary
subdirectory may need to create it within its own temporary directory.

**Disable** prevents new launches with the profile. If the profile is unavailable, read the reason on the card.
Windows PSE does not support Bash, Bash project tasks, DAP, or programs with a visible window.

## Installed profiles

In **Extensions → Environments**, select **Add Profile…** and choose a JSON definition. Review the installed
tool path, policy, and destination, then select **Trust Profile**. Use **Replace and Trust** to replace a saved
definition. **Review…** shows the saved profile and **Remove…** removes it from Revers. Changing the executable
or its contents requires you to confirm trust again.

A profile specifies an absolute path to an installed local executable outside the workspace folder.
Approve only tools and dependencies you trust. The provider executable runs on the host. Your target runs
in the selected guest environment.

### Docker

Start Docker Desktop with the local Linux Engine on Windows and built-in seccomp enabled. Install the
image in advance and specify the full local `sha256:…` identifier shown by `docker image inspect`.
Revers uses the specified local named pipe, checks the image, and launches it with `--network=none`.
Install the tools inside the image. Provide absolute paths in the Linux guest for Bash and the DAP adapter,
or use `null` for a capability the image lacks. Replace the example paths and image identifier below.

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

Timeouts in `policy` are in milliseconds. `run_timeout_ms: null` lets the program continue until it exits or
you stop it. Revers uses the already installed image. [Docker none network driver](https://docs.docker.com/engine/network/drivers/none/)

### Windows Sandbox

Enable Windows Sandbox and use a `wsb.exe` CLI version that returns a machine-readable session list.
Specify the installed `revers-wsb-launcher.exe` from the same Revers build. It runs inside the guest.
Use the JSON structure from the preceding section with a different `name` and replace the entire `backend`
object as shown below. Supply the actual installation paths.

```json
{
  "kind": "windows_sandbox",
  "executable": "C:\\Windows\\System32\\wsb.exe",
  "guest_launcher": "C:\\Program Files\\Revers\\revers-wsb-launcher.exe"
}
```

Run opens a separate Windows Sandbox window. Inputs appear in `C:\ReversInput` and the guest can write to
`C:\ReversOutput`. Networking, clipboard, printers, microphone, camera, and virtual GPU are disabled.
Run shows the result from the guest launch report. The Windows Sandbox CLI provides no console stream.
[Windows Sandbox CLI](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-cli) ·
[Windows Sandbox configuration](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-configure-using-wsb-file)

### Third-party Bridge v1

Use an installed Windows provider executable and its agreed target identifier.
In the same JSON, replace `name` and `backend`, and set `bridge_max_frame_bytes` to a positive integer
up to `4294967295`. The limit includes the final LF and applies to control lines.

```json
{
  "kind": "bridge",
  "executable": "C:\\Tools\\MyVmBridge\\vm-bridge.exe",
  "protocol": 1,
  "target_id": "workbench-win",
  "guest": "windows"
}
```

For a Linux guest use `"guest": "linux"`. The provider must enforce the guest boundary, disable networking
and transfers of host secrets, provide read-only inputs, and restrict writes to the results directory.
A `strict_offline` handshake must reflect the actual policy. Revers does not install a hypervisor
or service for the provider.

#### Bridge control protocol

Revers invokes exactly two commands: `--revers-environment-stdio control` and
`--revers-environment-stdio attach`. The request is a single UTF-8 JSON line ending with LF on stdin.
Every reply echoes `protocol: 1`, `operation`, and `target_id` and includes `ok`.
For `control`, stdout must reach EOF after one reply line. Send diagnostics to stderr.
On refusal, reply with `ok: false`, `code`, and `message`. Include known attempt and resource identifiers.

| Operation | Request | Successful reply |
| --- | --- | --- |
| `hello` | `isolation: "strict_offline"` | `guest`, `isolation`, `capabilities` with booleans `run`, `run_gui`, `dap_stdio`, `dap_gui`. Queries capabilities without starting the target. |
| `prepare` | `attempt_id`, `isolation`, `kind` (`run` or `debug`), `gui`, `target` with `mode` (`program` or `bash_script`) and `path`, plus `cwd`, `argv`, `input_dir`, `output_dir`, `manifest`, `snapshot_digest` | `attempt_id`, `resource_id`, `ownership_proof`, `state: "prepared"`. Reserve a resource without starting the target. |
| `inspect` | `attempt_id`, and `resource_id` and `ownership_proof` if known | Identifiers and state of this attempt. On exit, return `state: "exited"`, `exit_code` (signed 32-bit integer or `null`), and `cleanup.state` (`confirmed`, `failed`, or `unconfirmed`). |
| `stop` | `attempt_id`, `resource_id`, `ownership_proof` | Identifiers and `state: "stopping"` or a terminal report. Repeated Stop must be safe. |

Associate the attempt with the resource before causing side effects so `inspect` can recover ownership
after a lost reply. `unknown_attempt` asserts that the resource is absent. Use it only when you have confirmed
absence. A repeated `prepare` for the same request returns the same identity. Refuse a modified request with the
same `attempt_id`. `stop` affects only a resource with verified `ownership_proof`.

`manifest` contains records of the form `[{"relative":"…","digest":"…"}]`. `relative` is a normalized
path within `input_dir`. `digest` is the BLAKE3 content digest of the staged file in hex.
`snapshot_digest` is the BLAKE3 digest in hex of the UTF-8 bytes of the compact JSON array of records in
list order. Each record serializes `relative` followed by `digest` and omits original absolute host paths.
Revers normalizes relative names during staging and rejects paths outside the root and guest path collisions.

For `attach`, Revers sends the identifiers and proof from `prepare`. Only the first valid `attach` can
start the target. The first stdout line must return `state: "ready"`, `kind`, `gui`, and the identifiers.
For Run, include the boolean `output_streams`. Revers closes stdin after the request and expects raw program stdout
after Ready if streams were requested. For Debug, include the absolute guest `program` and `cwd` and a `paths`
object mapping the same relative staged filenames to absolute guest paths. Use `/…` in Linux and a drive-letter
path with backslashes in Windows. Path components `.` and `..` and control characters are invalid.
After Ready, stdin and stdout carry raw DAP traffic. On successful attach, stderr belongs to the target or adapter.
EOF on attach means the stream has closed. Revers uses `inspect` to confirm exit and cleanup.

## Review and stop

- **Run.** Save a `.sh` or `.bash` file and select **Run** above the code. For an isolated profile you can open
  **Show Run Output** and select **Choose Program…**. Include any required files with **Add files…**.
  Enter arguments as a JSON string array, including empty strings. Select **Review Launch**, check the inputs and
  destination, then confirm **Run in …**. **Stop Run** stops the selected session.
- **Project tasks.** Open **Run Project Task…**, choose a task, and review its command, arguments, working
  directory, and destination. For Docker, confirm **Review Staging** and the file list.
  **Repeat Last Project Task…** shows the review again before running the task.
- **Debug.** Open **Show Debug** and select a saved program with debug information. Add the required source files
  with **Add files to snapshot…**. Review **Working directory** and the arguments. Select **Launch**,
  review the snapshot, and confirm **Debug in …**. An isolated session uses the guest adapter from the profile.
  **Disconnect** ends debugging.

The launch review lists the working directory, program, arguments, environment settings, and snapshot files.
The snapshot excludes whole directories, links outside the workspace, and unsaved changes. Request a fresh review
if a staged original or the profile changes after review. **Results** contains the attempt's output.
If cleanup is unconfirmed, Revers shows an error and may retain **Partial results** for inspection.

# vTUI: VMware vSphere inventory in the terminal

[![Built With Ratatui](https://ratatui.rs/built-with-ratatui/badge.svg)](https://ratatui.rs/)
[![Rust 1.91+](https://img.shields.io/badge/rust-1.91%2B-f74c00?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Release](https://img.shields.io/github/v/release/noclue/vtui)](https://github.com/noclue/vtui/releases)

vTUI is a terminal UI for browsing VMware vSphere inventory from vCenter and standalone ESXi hosts.
It uses `vim_rs` and the vSphere PropertyCollector API to render live inventory data in a Ratatui
interface.

![vTUI browsing a vSphere inventory](https://github.com/noclue/vtui/releases/download/v0.2.11/vtui.gif)

## Install

### Homebrew

```bash
brew install noclue/tap/vtui
```

### winget

```powershell
winget install noclue.vtui
```

### Chocolatey

```powershell
choco install vtui
```

See the [Chocolatey package page](https://community.chocolatey.org/packages/vtui) for details.

### Command line

macOS and Linux:

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/noclue/vtui/releases/download/v0.2.11/vtui-installer.sh | sh
```

Windows PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/noclue/vtui/releases/download/v0.2.11/vtui-installer.ps1 | iex"
```

## Supported Platforms

- macOS: Apple Silicon (`aarch64`) and Intel (`x86_64`)
- Windows: ARM64 (`aarch64`) and x64 (`x86_64`)
- Linux: ARM64 (`aarch64`) and x64 (`x86_64`)

## Features

- Browse vCenter and standalone ESXi inventory directly in your terminal
- Real-time inventory updates using the PropertyCollector API
- Full-text search with `/`
- Sort columns by pressing the column index key (`0`-`9`)
- Drill into child collections with shortcuts: `v` VMs, `h` Hosts, `n` Networks, `d` Datastores, `t` Tasks, `e` Events (where shown in the footer)
- **Events** (`e`): live recent-events table; **Enter** opens a read-only JSON tree for the selected event payload (not a managed-object property view). History and **Backspace** work across resource, live property, and static event-detail panes.
- **VM and Host tables**: CPU and memory **sparklines** (PerformanceManager samples), refreshed about every 20 seconds and when the visible set changes (e.g. search)
- **Performance overview** (`p` on a Virtual Machine or Host row): a full-body realtime view of CPU, memory, network, and disk for that object over about the last 30 minutes. See **Performance overview** under Usage. Press `z` to hide the five-row application header for the rest of the session (except while a search filter is being typed)
- **Responsive VM table**: the Virtual Machine list keeps the **Name** column visible in narrow terminals (split panes, SSH jump hosts); Status, Power, ID, OS, and metric columns appear progressively as width grows
- Connection/about line shows **API version** and transport (**JSON** or **SOAP**)
- **VM power actions** (`x` on the Virtual Machine list): open a menu of power operations gated by the server’s `disabledMethod` list. Inventory path is resolved (govmomi-style) before the menu opens. All actions except **Power On / Start** require a confirmation showing VM name, path, and action. The UI only **starts** each operation (no task-wait or success banner); the live grid reflects state, and `t` still opens tasks for the selected VM. API failures show an error dialog (dismiss with `Esc` or `Enter`).
- **VM Summary** (`s` on the Virtual Machine list): opens a scrollable popup with a single-screen overview—IPs, status, power and uptime, OS, CPU and memory, VMware Tools, host, disk usage, vSphere tags, and per-NIC and per-disk detail (see **VM Summary** under Usage). The footer shows `s summary` when a VM row is selected. Fetching runs in the background so the rest of the UI keeps working while data loads.
- **Host Summary** (`s` on the Host list): same modal pattern as VM summary—hardware and quick stats, vSphere tags, physical NICs, disks, optional memory tiering and graphics sections, and a capped table of resident VMs (up to 300 rows with a total count when truncated). See **Host Summary** under Usage. Perf polling pauses while either VM or Host summary is open.
- Inspect raw vSphere properties for any object
- Export object properties to a timestamped JSON file with `j`
- Navigate backward through browsing history with `Backspace`
- Keeps working through network outages, and logs in again when the session is lost. If something hangs, the caption in the top left corner of the view offers `Ctrl-R` to reconnect
- Switch resource types with `r`
- File logging under the platform state directory (see **Logging** below): separate **application** and **wire** logs with rotation and retention

## Local testing with govcsim (vcsim)

[govmomi](https://github.com/vmware/govmomi) ships **`vcsim`**, a vSphere API simulator that listens on **HTTPS** (default **127.0.0.1:8989**). It is useful for development and CI. The API is not identical to production vCenter or ESXi—some properties are omitted or surfaced differently—so vTUI includes compatibility handling for common simulator quirks; expect occasional empty cells, sparse property trees on facade objects, or differences versus a real lab.

**1. Start the simulator** (credentials are whatever you pass to `vcsim`; this example uses `root` / `root`):

```bash
vcsim -username root -password root
```

**2. Point govc at the same endpoint** (optional, for `govc` CLI alongside vTUI):

```bash
export GOVC_URL='https://root:root@127.0.0.1:8989/sdk'
# If vcsim printed a PID (or you track it yourself):
export GOVC_SIM_PID=41911
```

**3. Configure vTUI** with TLS verification off—the listener uses a generated certificate. Host/port should match the simulator (hostname or IP is fine; `localhost:8989` matches the default bind):

```toml
[environments.vcsim]
server = "localhost:8989"
username = "root"
password = "root"
insecure = true
```

Run **`vtui vcsim`** (or set `default_env = "vcsim"` and run plain **`vtui`**). The same values work as environment variables: `VIM_SERVER`, `VIM_USERNAME`, `VIM_PASSWORD`, and `VIM_INSECURE=true`.

## Configuration

vTUI connects to vCenter or standalone ESXi. You can configure it in two ways:

1. **Environment variables** (and an optional `.env` file in the current or a parent directory)—good for a single connection or CI.
2. **A TOML config file** under your user config directory—good when you switch between labs, production, or several vCenters.

Both can be used together: **anything set in the process environment overrides the config file** for that run.

`VIM_PROTOCOL` defaults to `auto`, so vTUI picks a sensible transport for the endpoint.

### Config file (multiple connections)

**Locations**


| Platform      | Path                                                                          |
| ------------- | ----------------------------------------------------------------------------- |
| macOS / Linux | `~/.config/vtui/config.toml`, or `$XDG_CONFIG_HOME/vtui/config.toml` if set   |
| Windows       | `%APPDATA%\vtui\config.toml` (usually `...\AppData\Roaming\vtui\config.toml`) |


**What goes in the file**

- Optional top-level `**default_env`**: profile name used when you run plain `vtui` (no extra arguments).
- One `**[environments.<name>]**` table per profile. Each profile needs at least `**server**` and `**username**`.


| Field          | Required | Meaning                                                                                                                                                 |
| -------------- | -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `server`       | yes      | vCenter or ESXi hostname or IP                                                                                                                          |
| `username`     | yes      | Login (e.g. `administrator@vsphere.local` or `root`)                                                                                                    |
| `password`     | no       | Plain password (avoid in shared systems; on Unix, use `chmod 600` on the file if you use this)                                                          |
| `password_cmd` | no       | Shell command whose **standard output** (first line, trailing newline stripped) is the password                                                         |
| `insecure`     | no       | If `true`, TLS certificate verification is skipped (default `false`)                                                                                    |
| `protocol`     | no       | `auto`, `json`, or `soap` (default `auto`)                                                                                                              |
| `log_level`    | no       | **Deprecated:** use global `[logging].level` instead (see **Logging**). Still read for one release as a migration aid when `[logging].level` is absent. |


**Commands**

- `vtui` — use `default_env` from the file, **or** fall back to environment variables only (same as before) if there is no config or no `default_env`.
- `vtui <name>` — use the `[environments.<name>]` block (the config file must exist).
- `vtui --list` (or `-l`) — print defined profiles and exit.
- `vtui --help` (or `-h`) — usage and variable list.

**Passwords without putting them in the file**

If you do not set `password` or `password_cmd`, vTUI can **prompt for a password** in the terminal before the UI starts (when `server` and `username` are known).

`**password_cmd` in practice**

vTUI runs the string with your system shell (`sh -c` on Unix, `cmd /C` on Windows). It inherits your terminal for stdin/stderr (so tools can prompt or use the macOS keychain) and reads **only stdout** as the password. Examples:

- **envchain** (macOS Keychain-backed env vars): store secrets under a namespace, then expose one variable to stdout:
  ```toml
  default_env = "vc"

  [environments.vc]
  server = "vc.home"
  username = "peter@vsphere.local"
  password_cmd = "envchain VIM printenv VC8"
  log_level = "debug"
  ```
  Here `envchain VIM` unlocks the `VIM` namespace; `printenv VC8` prints the password variable you stored (e.g. after `envchain --set VIM VC8`).
- **1Password CLI**: e.g. `password_cmd = "op read op://Vault/item/password"`.
- **Bitwarden CLI**: e.g. `bw get password <id>` (ensure the CLI is logged in).
- **Get-Secret** (Windows PowerShell SecretManagement):

Install Microsoft.PowerShell.SecretManagement and Microsoft.PowerShell.SecretStore modules. From Administrator's powershell console run:

```pwsh
Install-Module -Name Microsoft.PowerShell.SecretManagement
Install-Module -Name Microsoft.PowerShell.SecretStore
```

Setup local secret store

```pwsh
Register-SecretVault -Name "MyLocalVault" -ModuleName Microsoft.PowerShell.SecretStore -DefaultVault
Set-SecretStoreConfiguration -Authentication None -Confirm:$false
```

The last command disables constant nagging to re-enter current account authentication.

Below is a sample config for Windows (Note that using quotes or curly braces does not seem play well with Windows. File vtui a ticket if you feel this should be better handled)

```toml
default_env="vc"

[environments.vc]
server="vc.home"
username="peter@vsphere.local"
password_cmd = "powershell -NoProfile -Command Get-Secret 'vtui-vc' -AsPlainText"
log_level="debug"
```

For a **one-off** session without editing the file, set `**VIM_PWD_CMD`** to the same kind of command; it overrides `password_cmd` from the file unless `VIM_PASSWORD` is set.

### `.env` file (single connection or overrides)

Create a `.env` file in your working directory (or a parent). Variables here behave like normal environment variables after load; real environment variables still win.

```bash
VIM_SERVER=vcsa.example.com
VIM_USERNAME=administrator@vsphere.local
VIM_PASSWORD=your-password
VIM_INSECURE=true
VIM_PROTOCOL=auto
LOG_LEVEL=info
```

### Environment variables

These apply whether or not you use a config file. When both are set, **environment variables override the selected profile** in the file.

- `VIM_SERVER` — Address of the vCenter or ESXi host
- `VIM_USERNAME` — Username for authentication
- `VIM_PASSWORD` — Password (optional if `VIM_PWD_CMD`, `password_cmd`, or interactive prompt applies)
- `VIM_PWD_CMD` — Shell command whose stdout is the password (same idea as `password_cmd` in TOML)
- `VIM_INSECURE` — If set, only the literal value `false` enables TLS verification; any other value skips verification. If **unset**, the profile’s `insecure` from the file is used, or in env-only mode verification is enabled by default.
- `VIM_PROTOCOL` — `auto`, `json`, or `soap` (default `auto`)
- `LOG_LEVEL` — `trace`, `debug`, `info`, `warn`, `error`, or `off` — **application log verbosity only** (default `info`). Invalid or empty values are ignored with a warning; resolution then follows `config.toml` and defaults. Wire capture is **not** controlled by `LOG_LEVEL`; use `[logging.wire]` in `config.toml` (see **Logging**).
  - With `LOG_LEVEL=debug` (or a `[logging]` / legacy profile level of `debug`), VM action prefetch logs under targets `**vm_actions`** (steps: `name()`, `disabled_method()`, `resolve_inventory_path`) and `**inventory_path**` (PropertyCollector retrieve + path build). The error popup also includes `anyhow` context naming the failing step.
  - Dedicated **wire** logs (`vim_rs::wire::json` / `vim_rs::wire::soap`) use `[logging.wire] mode = summary|detailed` and land in `vtui-wire.log`. At `detailed`, full bodies may appear for non-session traffic; `SessionManager` remains summary-only. SOAP payloads may contain NUL bytes; they are written as the two-character escape `\0` in log files.

### Logging

Logs are written under a **per-user state directory** (not the process current working directory):


| Platform      | Directory                                                                                                   |
| ------------- | ----------------------------------------------------------------------------------------------------------- |
| macOS / Linux | `$XDG_STATE_HOME/vtui/logs/` if `XDG_STATE_HOME` is set and absolute, otherwise `~/.local/state/vtui/logs/` |
| Windows       | `%LOCALAPPDATA%\vtui\logs\`                                                                                 |


On disk, the active files use flexi_logger’s rotation naming, for example `**vtui-app_rCURRENT.log`** and `**vtui-wire_rCURRENT.log**`: the `**r**` is part of the library’s `**rCURRENT**` infix (the file currently receiving writes). Older rotated files get different infixes (e.g. numbered or timestamped). Logs **append** across restarts; rotation, retention, and optional **gzip** of rotated files follow your `[logging.app]` / `[logging.wire]` settings.

Configure in `**config.toml`** (global, not per profile):

```toml
[logging]
level = "info"  # application level; omit to default to info (after LOG_LEVEL / legacy migration)

[logging.app]
rotate_daily = true
max_size_mib = 10
keep_files = 21
compress = true

[logging.wire]
mode = "off"    # off | summary | detailed — maps to vim_rs::WireLoggingMode for the client
rotate_daily = true
max_size_mib = 1024
keep_files = 2
compress = true

# Optional: raise verbosity for specific log targets (app sink only; prefix match, longest prefix wins)
[[logging.filters]]
target = "vim_rs::core"
level = "debug"
```

**Precedence:** `LOG_LEVEL` (env) overrides `[logging].level` for the app only. Legacy per-environment `log_level` in a profile is used only when the global `[logging].level` key is absent and `LOG_LEVEL` is unset; a deprecation message is printed.

**Note:** `RUST_LOG` is **not** used for vTUI logger configuration; if set, a startup note explains that explicit vTUI settings apply instead.

## Usage

After installing a release build:

```bash
vtui              # default profile from config, or env / .env only
vtui prod         # profile [environments.prod] from config
vtui --list       # show profile names
```

### Performance overview

From the **Virtual Machine** or **Host** table, select a row and press `p`. The inventory is replaced by a realtime view of that object: CPU, consumed memory, network throughput, and disk throughput for about the last 30 minutes, sampled about every 20 seconds. The title names the object and shows the time of the newest sample. On a wide terminal each resource is a chart. As the terminal gets shorter or narrower, charts become badges and a sparkline for the focused resource, and a very short terminal shares one clipped line.

Tab and Shift-Tab move focus among the four resources. `1` CPU, `2` memory, `3` network, and `4` disk jump straight there. The focused resource gets the largest slot. Esc or Backspace returns to the same inventory row. `q` quits the application. `r`, `s`, and `/` do nothing while the overview is open.

`z` hides or shows the application header. The choice lasts for the session, including after you leave the overview, so a short side monitor can give those rows to the charts. While a search filter is being typed, `z` goes into the filter instead.

A missing sample breaks the line. If a refresh fails, the last graphs stay and the title shows `ERR` with a short message. The small CPU and memory sparklines on the inventory table pause while the overview is open and resume when you go back.

### VM Summary

From the **Virtual Machine** table (after navigating with `v` from a parent, or switching resource type with `r`), select a VM and press `**s`**. vTUI requests summary data from vCenter or ESXi in the background; you may see a short loading message, then a popup titled **VM summary** with the VM’s display name.

The top section is a compact header: VM name and id, IP address(es), overall status and power (with uptime when the guest is running), guest OS, vCPU count, current CPU usage in MHz, VMware Tools status line, memory in use versus configured size, which **host** the VM runs on, and total **disk** usage where the API provides it. Below that, **Tags** lists the vSphere tags by category (see below). **Networking** lists each virtual NIC with a friendly label, the **network** name when vTUI can derive it from the virtual device backing (standard switch, distributed port group, NSX opaque network, or SR-IOV), MAC address, and IP addresses reported by VMware Tools when the guest is up. **Disks** lists virtual disks with backing information and datastore names when available.

Close the popup with `**Esc`** or `**q**`. While it is open, other keys are ignored except scrolling: `**↑**` `**↓**`, `**j**` `**k**`, **Page Up** / **Page Down**, **Home** / **End**, `**g`** (top) / `**G**` (bottom), and **Ctrl+B** / **Ctrl+F** (page up/down). If the server cannot return summary data, an error dialog appears; dismiss it with `**Esc`** or `**Enter**` (same as other error popups).

#### Tags

Both summaries show the category in color, followed by its tags. They load in the background and appear a moment after the rest. vTUI remembers the names for five minutes, so a renamed tag can take that long to show.

- Tags need vCenter 7.0 U2 or newer. ESXi has none, so the section isn't there.
- With SOAP, and before vCenter 8.0 U3, tags need a second session on the server. vTUI opens it with the same user for the first summary, and closes it when you quit.
- `(not available)` means that the tags could not be loaded. The reason is in the log.

### Host Summary

From the **Host** table (after navigating with `h` from a parent, or switching resource type with `r`), select a host and press `**s`**. vTUI requests summary data from vCenter or ESXi in the background; you may see a short loading message, then a popup titled **Host summary** with the host’s display name.

The top section is a compact header: host name, vendor and model, CPU and RAM totals, overall status, connection and power state (with uptime when applicable), and current CPU and memory usage. **Tags** lists the vSphere tags by category. **Physical NICs** lists each adapter with device, driver, MAC, link speed, and PCI details when available. **Disks** lists storage devices with device, vendor, model, capacity, and SSD/local indicators where the API provides them. Optional **memory tiering** and **graphics** sections appear only when data is available. **Resident VMs** shows a table of VMs on the host (up to 300 rows, with a total count when the host has more).

Close the popup with `**Esc`** or `**q**`. While it is open, other keys are ignored except scrolling: `**↑**` `**↓**`, `**j**` `**k**`, **Page Up** / **Page Down**, **Home** / **End**, `**g`** (top) / `**G**` (bottom), and **Ctrl+B** / **Ctrl+F** (page up/down). If the server cannot return summary data, an error dialog appears; dismiss it with `**Esc`** or `**Enter**` (same as other error popups).

To build and run from source, ensure Rust `1.91` or newer is installed and run:

```bash
cargo run --bin vtui
```

## Contributing

Contributions are welcome. Please fork the repository and submit a pull request with your
improvements.

New features and bug fixes should include focused tests for the behavior they change. Before
submitting, run:

```bash
cargo fmt --check
cargo clippy
cargo test
```

For UI changes, verify that input and redraw remain responsive while background work is pending,
that terminal resizing behaves correctly, and that dark-theme contrast remains readable.
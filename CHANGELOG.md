# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.11] - 2026-12-30

### Added

- **Tags** in the VM and host summary (`s`), grouped by category. They load in the background, so the summary opens as fast as before. This needs vCenter 7.0 U2 or newer; ESXi has no tags. With SOAP, and before vCenter 8.0 U3, vTUI opens a second session for them and closes it when you quit.

### Changed

- **`vim_rs` 0.8:** inventory, events, tasks, and properties now come from its update hub. Views open at once and fill in the background (`opening…`, `loading…` in the top left corner), so a slow or silent server no longer blocks keys or drawing.
- **Outages:** the table stays usable and shows `offline, retrying`. vTUI keeps trying (`Ctrl-R` tries at once), and brings the table up to date when the server is back.
- **Lost sessions:** vTUI logs in again by itself, once, and returns to the same row. If that fails, it waits for `Ctrl-R`. For this the password stays in memory while vTUI runs.
- **Large tables:** only the rows on the screen are built when drawing.
- **Quit** restores the terminal first, and then takes at most five seconds, also when the server is silent.
- **Third-party dependencies:** refreshed `Cargo.lock` to the newest releases allowed by the manifest, including `rustls` 0.23.49 and `tokio` 1.55.1.

### Fixed

- Going back to a row far down in a large table finds it again when the rows arrive in several batches.
- A key for a sub-collection that the selected row doesn't have no longer adds a useless entry to the history.
- Keys typed or pasted quickly after one that opens a pop-up, such as `/` and a search text, go to the pop-up instead of working as shortcuts in the table.
- An error when opening a view shows a pop-up instead of ending the application.

## [0.2.10] - 2026-11-25

### Changed

- **`flexi_logger` 0.32:** logging now runs on `jiff` instead of `chrono`. Log lines keep the same UTC timestamp format (`2026-11-25T13:14:15.678Z`).
- **`chrono` replaced by `jiff` 1.0:** task and event times, task durations, the performance overview sample time, and property-dump file names now use `jiff`. What you see is unchanged: local `Nov 25 13:14:15` in the tables and `…_20261125T131415+0200.json` dump names. `chrono` is no longer a dependency.
- **Rust 1.91:** source builds now need Rust 1.91 or newer, because `flexi_logger` 0.32 requires it.
- **Third-party dependencies:** refreshed `Cargo.lock` to the newest releases allowed by the manifest, including `rustls-webpki` 0.103.17 and `webpki-root-certs` 1.0.12.
- **Release builds:** Apple Silicon macOS binaries are built on the `macos-15` runner, because GitHub is retiring `macos-14`. Windows ARM64 binaries are now built natively on the `windows-11-arm` runner instead of being cross-compiled in the `cargo-xwin` container.

### Added

- **`deny.toml`:** `cargo deny check` vets dependencies for advisories, yanked crates, wildcard versions, non-crates.io sources, and licenses. Only permissive licenses compatible with Apache-2.0 are allowed.

## [0.2.9] - 2026-10-31

### Added

- **Performance overview** (`p` on a Virtual Machine or Host row): replaces the inventory with a full-body realtime view of that one object. CPU, consumed memory, network throughput, and disk throughput cover about the last 30 minutes at a 20-second sample. A wide terminal shows four charts; shorter and narrower ones step down through a chart plus badges to four badge lines and a sparkline for the focused domain. Tab, Shift-Tab, and `1`–`4` move focus (CPU, memory, network, disk). Esc or Backspace returns to the same inventory row. `q` still quits. A gap breaks the line. A failed refresh keeps the last graphs and shows `ERR` in the title. The inventory sparklines pause while the overview is open.
- **Hide the application header** with `z` from any view except an active search. The choice lasts for the session, including after leaving the overview, and gives those five rows to the current view.

### Changed

- **`vim_rs` 0.7.0:** the crate now comes from crates.io instead of a path checkout. Performance queries use `vim_rs::perf` (Cargo feature `perf`). Bindings stay on vSphere API 9.1. Shutdown still calls `Client::close`.
- **Third-party dependencies:** refreshed `Cargo.lock` to the newest releases allowed by the manifest and Rust 1.89, including `tokio` 1.54.1.

### Security

- **`rustls-webpki` 0.103.16** rejects certificate paths that use the distrusted emSign intermediates (RUSTSEC-2026-0382).
- **`webpki-root-certs` 1.0.11** drops those emSign roots (RUSTSEC-2026-0383, RUSTSEC-2026-0381).
- `cargo audit` reports no remaining advisories.

## [0.2.8] - 2026-10-17

### Changed

- **`vim_rs` 0.6.1:** bumped from 0.5 (vSphere API 9.1). Event filters leave the new `auditable` / `audit_id` fields unset, and transit-gateway events show up in the event table’s object column. Shutdown calls `Client::close` so the session logs out without relying on destructor logout.
- **Third-party dependencies:** refreshed `Cargo.lock` to the newest releases allowed by the manifest (`ratatui` 0.30.2, `tokio` 1.53, `reqwest` 0.13.5, `flexi_logger` 0.31.10, and the rest of the tree). Source builds now need Rust 1.89.

## [0.2.7] - 2026-06-07

### Added

- **Host Summary** (`s` on the **Host** inventory table): opens a scrollable popup with the same interaction model as VM summary—**Esc** / **q** to close; **↑**/**↓**, **j**/**k**, Page Up/Down, **Home**/**End**, **g**/**G**, and **Ctrl+B**/**Ctrl+F** to scroll. While open you briefly see **Loading host summary…**; vSphere work runs in the background so the rest of the UI stays responsive. The header shows name, vendor/model, CPU and RAM totals, overall status, connection and power state (with uptime when applicable), and current CPU and memory usage. **Physical NICs** list device, driver, MAC, link speed, and PCI details when available. **Disks** list SCSI LUNs (including NVMe volumes presented as SCSI) with device, vendor, model, capacity, SSD, and local indicators—without duplicating the same drive from `nvme_topology`. Optional **memory tiering** and **graphics** sections appear only when the API returns data. A **Resident VMs** table (up to 300 rows, with a total count when truncated) reuses familiar VM columns: ID, status, power, name, guest OS, used space, CPU, and memory. Perf polling pauses while either VM or Host summary is open.
- **Responsive VM table columns:** the Virtual Machine resource browser adapts to terminal width. **Name** always stays visible (minimum 20 character cells; it absorbs leftover width at full size). As width grows, columns appear in order: **Status** and **Power** together (before ID), then **ID**, **Guest OS**, **Used Space**, **Memory**, and finally **CPU** (sparkline + capacity). At full layout the VM **ID** column is six characters narrower than before (12 cells). Sorting, filtering, and selection continue to work when columns are hidden; search still matches ID and OS even when those columns are not shown.

### Changed

- **`vim_rs` 0.5:** bumped from 0.4.x. `ClientBuilder` now uses an explicit `reqwest` client so cookie handling and `insecure` TLS options stay under vTUI’s control.
- **Third-party dependencies:** upgraded direct deps (`tokio` 1.52, `indexmap` 2.14, `thiserror` 2.0.18, `toml` 1.x) and refreshed `Cargo.lock` for transitive updates including `ratatui`, `chrono`, and `reqwest`.

### Fixed

- **Summary and action popups on very narrow terminals:** VM summary, Host summary, and VM action dialogs no longer panic when the frame is narrower than the previous 20-column minimum; popup width and height clamp to the available area instead of writing past the buffer edge.

## [0.2.6] - 2026-04-18

### Fixed

- **Cluster inventory table:** `summary_ex.effective_cpu`, `effective_memory`, and `num_hosts` are now optional in the PropertyCollector cache. vcsim sometimes omits these fields even though the API marks them required; previously the whole cluster row disappeared from the table. Missing values render as empty cells instead of dropping the row.
- **Managed-object property browser:** when the server sends an `Enter`/`Modify` with no property values (empty or missing `change_set`), the body no longer renders as a blank black area. You see either **Loading properties…** while waiting for the first update, or a centered explanation when the server truly returned no properties (common with vcsim facade objects such as `EnvironmentBrowser`, or heavily permission-stripped objects). WARN-level logs explain the empty-data case; empty `change_set` after data already arrived is logged at INFO without clearing the tree.
- Exit without error when no configuration is specified to ease WinGet testing pipelines.

## [0.2.5] - 2026-04-12

### Added

- **VM Summary** (`s` on the **Virtual Machine** inventory table): opens a centered popup with a consolidated view of the selected VM—name and MO id, primary IP(s), overall status, power state and uptime, guest OS, vCPU count and CPU usage (MHz), a one-line **VMware Tools** summary, host memory in use versus configured size, resolved **host** name, provisioned **disk** usage, plus scrollable **Networking** and **Disks** tables. Networking lists each NIC (label, network name when it can be resolved from the backing, MAC, guest IPs); disks list virtual disks with path/backing and datastore names when available. The vSphere work runs **asynchronously** so typing, search, and redraws stay responsive; you briefly see “Loading VM summary…” until data arrives. **Esc** or **q** closes the popup; while it is open, **↑**/**↓**, **j**/**k**, **Page Up**/**Page Down**, **Home**/**End**, **g**/**G**, and **Ctrl+B**/**Ctrl+F** scroll the content.
- **VM Summary networking labels** include standard port groups, distributed port groups (with a clear placeholder when the port group name is not yet resolved), NSX-style **opaque** networks (type and opaque network id), and **SR-IOV** (physical or virtual function device name, or a PCI-style id when the name is empty). If the backing cannot be interpreted, the network cell may show **-** as before.

### Changed

- **Demand-driven PropertyCollector and performance polling:** terminal input and PropertyCollector `WaitForUpdatesEx` long-polls no longer share one `tokio::select!`, so keystrokes no longer cancel and restart in-flight waits (which previously amplified server load during UI activity). A `watch` channel gates when long-polls run: **on** for the resource inventory table and the managed-object property browser, **off** for the static/event JSON property browser and during shutdown. Long-polls use a **60-second** server-side wait window instead of a short timeout loop. Performance (`QueryPerf`) requests are **explicitly cleared** when perf should stop (property browsers, **VM summary** popup open, or other pauses) so the background worker does not keep polling with a stale visible-row set. `refresh_polling_demand()` centralizes these rules; `polling_policy` unit tests document PropertyCollector vs perf demand.
- **Suppress redundant ad-hoc perf refreshes:** changing the selected row within the same visible VM/Host window no longer re-arms the background `PerformanceManager` worker. vTUI now only sends an immediate perf refresh when the effective observed entity set, pause/running state, or perf generation actually changes.
- **Logging (breaking operational change):** vTUI no longer writes `logs/vtui.log` under the current working directory. Application and wire diagnostics use **flexi_logger** with append, rotation, retention, and optional compression under the platform state directory: on Unix-like systems `$XDG_STATE_HOME/vtui/logs/` (or `~/.local/state/vtui/logs/` when `XDG_STATE_HOME` is unset or not absolute), and on Windows `%LOCALAPPDATA%\vtui\logs\`. Filenames follow flexi_logger conventions (e.g. current `vtui-app` / `vtui-wire` logs plus rotated siblings). Timestamps are **UTC** with millisecond precision and a `Z` suffix. Configure verbosity and rotation in a global `[logging]` section of `config.toml`; `LOG_LEVEL` remains supported and applies application logging only. Wire capture is configured with `[logging.wire] mode` (`off`, `summary`, `detailed`) and is passed to `vim_rs::WireLoggingMode` on `ClientBuilder::wire_logging`; targets `vim_rs::wire::json` and `vim_rs::wire::soap` are routed to `vtui-wire.log` without flooding `vtui-app.log`. Per-target overrides use `[[logging.filters]]`. Legacy `[environments.*].log_level` is still read for one release when no global `[logging].level` and no `LOG_LEVEL` apply, with a deprecation warning. **`RUST_LOG`** is intentionally ignored for vTUI’s own logger setup (a note is printed if set). If file logging cannot be initialized, vTUI warns and falls back to stderr-only logging instead of aborting.
- **Background VM action prefetch and execution off the UI loop:** introduce an async operations facility under `src/ops` so vSphere work for the VM power-action flow no longer blocks the main event loop (terminal input, property updates, redraws).

### Fixed

- Preserve Unicode in pretty-printed JSON dumps (previously corrupted non-ASCII content).

## [0.2.4] - 2026-04-05

### Added

- **Non-blocking sparkline UI**: comprehensive architecture for moving all vSphere network operations off the main UI loop into background workers.

Previously, a slow or hung vCenter response could freeze the entire UI — keystrokes would queue up and even quitting could stall. This is especially problematic during the exact infrastructure stress scenarios where operators need vtui most. Performance sparkline queries now run in a dedicated background worker instead of blocking the main event loop. Scrolling, filtering, searching, and periodic refreshes all remain responsive regardless of network latency. Sparklines populate within roughly 500ms of navigating to a new view, and stale results from a previous view are automatically discarded. This is the first phase of a broader effort to move all network operations off the UI thread.

- **Saved connection profiles**: you can keep several vSphere connections in one config file instead of juggling environment variables. Pick a profile with `vtui <profile-name>`, set a default for plain `vtui`, or list profiles with `vtui --list`. Passwords can come from a small shell command (for example 1Password CLI, Bitwarden, or envchain) so secrets stay out of the file and off the command line; if you omit a password, vTUI asks for it when you start. Your existing `.env` / variable setup still works unchanged.
- **Windows password integration**: documented and improved support for Windows PowerShell SecretManagement (`Get-Secret`) as a `password_cmd`, including setup steps for `Microsoft.PowerShell.SecretStore` and a working sample config.

## [0.2.3] - 2026-03-29

### Added

- **Events** resource view: open from supported parents with `e` (hosts, datastores, VMs; shown in the footer when available). Live table backed by `EventHistoryCollector` and PropertyCollector; **Enter** opens a **static property browser** for the event data object (JSON tree, not a managed-object PropertyCollector view), with history and **Backspace** integration.
- **CPU and memory performance sparklines** on Virtual Machine and Host inventory tables: samples from PerformanceManager (`cpu.usage`, `mem.usage`), six points per visible row, 0–10000 (hundredths-of-percent) scale; capacity columns show vCPU count / configured memory (MiB) for VMs and hardware totals for hosts. Refreshes on a ~20s timer and when search or resource context changes.
- About / connection line shows the active wire format next to the API version: **JSON** or **SOAP**.

### Changed

- Host table layout and version label alignment in resource and property browsers (footer spacing, left-aligned version strip).
- Clippy and rustfmt cleanups.

## [0.2.2] - 2026-03-23

### Added

- VM power actions from the Virtual Machine resource view: press `x` to open actions (Power On, Shutdown Guest, Hard Power Off, Guest Reboot, Hard Reset, Suspend). Actions are hidden when listed in `VirtualMachine.disabledMethod`.
- Confirmation dialog for destructive/guest operations, showing VM name and govmomi-style inventory path (batched PropertyCollector ancestry + `parentVApp` handling).
- Error popup for prefetch or action RPC failures (`Esc` / `Enter` to dismiss).
- Debug logging for VM action prefetch (`vm_actions`, `inventory_path` log targets) and clearer error context when a prefetch step fails (SOAP/XML vs inventory path).

### Changed

- Tasks now show the description id if a description string is not found.
- Fixed a critical bug with tasks by moving to vim_Rs 0.4.2. Tasks were not working in the prior release.
- moved the verison to bottom left of the screen
- changed dialogs to consistent scheme (bg: DarkGray, border: Yellow, fg: White)
- revised column widths to better utilize screen estate

### Notes (roadmap)

- **Milestone 2 (planned):** object-scoped **events** view (e.g. `EventManager::query_events` filtered by entity) is not implemented in this release.

## [0.2.1] - 2026-03-21

### Added

- Homebrew and winget distribution for published releases
- `VIM_PROTOCOL` configuration with `auto`, `json`, and `soap` transport modes

### Changed

- Bumped `vim_rs` to `0.4.1` with XML support
- Added documentation for Homebrew, winget, and command-line installation
- Added documentation for standalone ESXi connectivity with `VIM_PROTOCOL=auto`

## [0.2.0] - 2026-03-05

### Added

- Initial public release
- Browse VMware vCenter inventory (VMs, Hosts, Clusters, Datastores, Networks, Tasks)
- Real-time updates via the vSphere PropertyCollector API
- Full-text search (`/`) across any resource list
- Sort columns by pressing the column index key (0–9)
- Drill into child collections (`v` VMs, `h` Hosts, `n` Networks, `d` Datastores, `t` Tasks)
- Property browser: inspect all raw vSphere properties of any object
- JSON dump (`j`) exports object properties to a timestamped file
- Back navigation (`Backspace`) through browsing history
- Resource type switcher (`r`)
- Configurable via environment variables or `.env` file (`VIM_SERVER`, `VIM_USERNAME`, `VIM_PASSWORD`, `VIM_INSECURE`, `LOG_LEVEL`)
- File logging to `logs/vtui.log`
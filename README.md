# Auto-Brightness (Home Assistant ↔ Windows / Linux DDC/CI)

一个极轻量的 **Rust 跨平台智能护眼亮度联动工具**，把 **Home Assistant 光照/灯光/人体传感器** 与 **Windows / Linux 显示器硬件背光（DDC/CI & sysfs）** 打通，实现**人在回路自适应学习 + 屏幕与吸顶灯双向护眼闭环**。

> 后台守护进程单文件 **< 700 KB**，常驻独占内存约 **~2 MB**，CPU 接近 0%。  
> Windows 版配套 **原生 Win11 设置风格界面（WPF-UI / Fluent Design）**，支持**鼠标直接拖动亮度曲线**，按需打开、关闭即释放内存。

---

## 🤖 交给 AI Agent 一键自动安装（推荐小白用户）

如果你不想自己折腾环境，直接把下面这段话发给任意本地 AI Agent（如 **Claude Code、Codex、Cursor、Windsurf、Antigravity、OpenClaw** 等）即可全自动完成下载、安装、探测显示器与绑定 Home Assistant：

```text
请帮我自动安装并配置这个开源项目：https://github.com/huantuoshen-prog/auto-brightness-ha
请阅读仓库 README 中的 "AI Agent 自动化安装指南" 按步骤执行：
1. 根据我当前系统自动下载最新 Release 并安装；
2. 检查显示器 DDC/CI 调光是否可用；
3. 帮我连接我的 Home Assistant 并自动探测光照传感器、吸顶灯和人体存在传感器（需要我提供 HA 地址或长期访问令牌时再向我询问）；
4. 启动程序并帮我配置开机自启动。
```

<details>
<summary><strong>📖 AI Agent 自动化安装指南（For AI Agents — 供 Agent 直接执行的标准流程）</strong></summary>

> **Instructions for AI Agents**: Follow the steps below to install, configure, and verify `auto-brightness` on the user's machine. Never hardcode or commit user tokens/IPs into any repository.

### 1. Download Latest Release (or Build from Source)
- **GitHub Releases API**: `https://api.github.com/repos/huantuoshen-prog/auto-brightness-ha/releases/latest`
- **Windows (`x86_64`)**:
  1. Download `auto-brightness-windows-x86_64.zip` and extract to a persistent directory, e.g. `%LOCALAPPDATA%\Programs\AutoBrightness\` (contains `auto-brightness.exe` and `AutoBrightnessUI.exe`).
  2. Check if `.NET 10 Desktop Runtime` is installed (`dotnet --list-runtimes` contains `Microsoft.WindowsDesktop.App 10.`).
     - If missing, install silently via `winget install --id Microsoft.DotNet.DesktopRuntime.10 -e --accept-source-agreements --accept-package-agreements` (or note that `auto-brightness.exe` still falls back to built-in Edge/browser Web UI automatically).
  3. **Important for background/service Agents on Windows**: If running from a non-interactive session, launch `auto-brightness.exe` into the user's interactive desktop session using a one-shot scheduled task with `/IT`, otherwise the system tray icon and GUI window will not be visible on the desktop:
     ```powershell
     schtasks /Create /TN "AutoBrightness_Start" /TR "`"$env:LOCALAPPDATA\Programs\AutoBrightness\auto-brightness.exe`"" /SC ONCE /ST 23:59 /IT /F
     schtasks /Run /TN "AutoBrightness_Start"
     Start-Sleep -Seconds 2
     schtasks /Delete /TN "AutoBrightness_Start" /F
     ```
  4. Optional autostart: add `HKCU:\Software\Microsoft\Windows\CurrentVersion\Run` value `AutoBrightness` pointing to `"%LOCALAPPDATA%\Programs\AutoBrightness\auto-brightness.exe"` (or let the user toggle it in the tray right-click menu).
- **Linux (`x86_64`)**:
  1. Download `auto-brightness-linux-x86_64` to `~/.local/bin/auto-brightness` and `chmod +x`.
  2. For external monitors, ensure `ddcutil` is installed and the user is in the `i2c` group (`sudo usermod -aG i2c $USER`). Laptops use `/sys/class/backlight/*` automatically.
  3. Create a `systemd --user` service (`~/.config/systemd/user/auto-brightness.service`) and enable/start it.

### 2. Verify Daemon & Display Control
- Once `auto-brightness` is running, query its local HTTP control plane:
  ```bash
  curl -s http://127.0.0.1:18123/api/status
  ```
- Confirm `"display"` reports a working monitor (`ddc_ok: true` or Linux sysfs backlight). If DDC/CI fails on an external monitor, ask the user to enable **DDC/CI** in the monitor's physical OSD menu.

### 3. Connect Home Assistant & Auto-Discover Entities
- Config file path:
  - Windows: `%APPDATA%\AutoBrightness\config.json`
  - Linux: `~/.config/auto-brightness/config.json`
- Ask the user for:
  1. Home Assistant URL (e.g. `ws://homeassistant.local:8123/api/websocket` or `http://<ha-ip>:8123` — convert `http(s)://` to `ws(s)://.../api/websocket`)
  2. Home Assistant Long-Lived Access Token (created in HA → Profile → Security → Long-Lived Access Tokens)
- Probe available sensors/lights automatically via the daemon's discovery API:
  ```bash
  curl -s -X POST http://127.0.0.1:18123/api/probe-ha \
    -H "Content-Type: application/json" \
    -d '{"ha_url":"ws://<HA_HOST>:8123/api/websocket","ha_token":"<TOKEN>"}'
  ```
- Present discovered `lux_sensors`, `lights`, and `occupancy_sensors` to the user to confirm (or auto-select if unambiguous), then save via `POST http://127.0.0.1:18123/api/config` (merges into `config.json` and hot-reloads immediately).

### 4. Final Verification
- Poll `GET http://127.0.0.1:18123/api/status` and confirm:
  - `"ha_connected": true`
  - `"lux"` is a valid number
  - `"screen_brightness"` is readable
- Open the native settings window (`AutoBrightnessUI.exe --port 18123` on Windows, or `http://127.0.0.1:18123` on Linux) so the user can visually verify the live curve and drag nodes if desired.

</details>

---

## 核心特性

- **原生 Win11 设置界面 + 可拖动亮度曲线**
  - Windows 下配套基于 **`WPF-UI` (Fluent Design)** 打造的原生设置窗口，开启系统级 ClearType 锐利字体渲染，跟随系统深/浅色主题与强调色。
  - **鼠标直接拖动曲线节点**（左键拖动调整、双击空白新增节点、右键删除节点），松手即刻热生效。
  - **开箱即用，无需手抄实体 ID**：填入 HA 地址与长期访问令牌，点 **「测试连接并自动发现设备」** 自动识别光照传感器、吸顶灯与人体存在传感器。
- **人在回路自适应对数曲线（Human-in-the-Loop）**
  - 在 `ln(lux + 1)` 空间做分段线性插值，符合人眼 Weber-Fechner 感知规律，平滑渐变无跳变。
  - 无论通过 **显示器按键**、**MyDockFinder（DDC/CI）**、**Twinkle Tray**、**Monitorian** 还是本工具滑块手动调光，小幅调整（`≤ 15%`）停手 3 秒后自动学进个人曲线，并强制单调递增。
- **屏幕 ↔ 吸顶灯双向护眼联动 + 防振荡闭环**
  - 大幅拉高或拉低屏幕亮度（`> 15%`）且吸顶灯开启时，通过曲线反查舒适照度，自动调用 HA 同步补光或柔和降暗吸顶灯（最低保底 15%，默认不主动开灯）。
  - 内置 `12s` 防正反馈振荡静默冷却窗口，绝不循环推高。
- **离座自动降亮度**
  - 结合人体存在传感器，离座超时自动平滑降至省电亮度，归来瞬间恢复。
- **双平台原生适配**
  - **Windows 11 / 10**：原生 Win32 `Dxva2.dll` DDC/CI + 原生 32×32 高分屏 Teal 托盘图标（左键打开 Win11 设置窗口，右键快捷菜单）+ `TaskbarCreated` 自动恢复 + 单实例互斥锁 + 注册表一键开机自启。
  - **Linux**：自动支持外接显示器 `ddcutil`（DDC/CI）与笔记本 `/sys/class/backlight/*`，支持 `--ui` 打开内置 Fluent Web 面板。

---

## 手动安装（无需编译）

直接前往 [Releases](https://github.com/huantuoshen-prog/auto-brightness-ha/releases) 下载对应平台压缩包/二进制：

### Windows
1. 下载 `auto-brightness-windows-x86_64.zip` 解压到任意固定目录（内含 `auto-brightness.exe` 与原生设置面板 `AutoBrightnessUI.exe`）。
   - 如需原生 Win11 窗口，请确保已安装 [.NET 10 Desktop Runtime](https://dotnet.microsoft.com/download/dotnet/10.0)（未安装时会自动降级使用内置 Edge Web 窗口，不影响核心调光功能）。
2. 双击运行 `auto-brightness.exe`，首次运行会自动打开设置向导：
   - 在 Home Assistant 左下角 **个人资料 → 安全 → 长期访问令牌** 创建一个令牌粘贴进去；
   - 点击 **测试连接并自动发现设备**，在下拉框选择光照传感器、吸顶灯和人体传感器 → 点击 **保存并重连** 即可。
3. 右键右下角 Teal 小太阳图标可勾选 **开机自启动**；左键点击随时打开设置窗口并拖动亮度曲线。

### Linux
1. 外接显示器需安装 `ddcutil` 并确保当前用户在 `i2c` 组（笔记本内屏自动走 `/sys/class/backlight`，无需 `ddcutil`）：
   ```bash
   sudo apt install ddcutil   # 或 pacman -S ddcutil / dnf install ddcutil
   sudo usermod -aG i2c $USER
   ```
2. 下载 `auto-brightness-linux-x86_64`，赋予执行权限并运行（加 `--ui` 打开设置面板）：
   ```bash
   chmod +x auto-brightness-linux-x86_64
   ./auto-brightness-linux-x86_64 --ui
   ```
3. 配置文件位于 `~/.config/auto-brightness/config.json`，可配合 `systemd --user` 开机自启。

---

## 从源码编译

```bash
# 1. 编译 Rust 后台守护进程（Windows MSVC 或 Linux）
cargo build --release

# Windows 如未安装 VS C++ Build Tools，可使用 GNU 工具链：
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
cargo +stable-x86_64-pc-windows-gnu build --release

# 2. 编译 Windows 11 原生设置窗口（需 .NET 10 SDK）
dotnet publish ui-win/AutoBrightnessUI.csproj -c Release -r win-x64 -o target/release
```

## License

[MIT](LICENSE)

# Auto-Brightness (Home Assistant ↔ Windows / Linux DDC/CI)

一个极轻量的 **Rust 跨平台智能护眼亮度联动工具**，把 **Home Assistant 光照/灯光/人体传感器** 与 **Windows / Linux 显示器硬件背光（DDC/CI & sysfs）** 打通，实现**人在回路自适应学习 + 屏幕与吸顶灯双向护眼闭环**。

> **Rust 2 MB 常驻后台 + 原生 Win11 WPF Fluent 设置窗口按需拉起**：  
> `auto-brightness.exe` 仅 **~668 KB**（常驻独占内存 ~2 MB），`AutoBrightnessUI.exe` 仅 **~213 KB**（真正的 .NET 10 WPF Win11 Fluent 主题 + 系统 Mica 磨砂玻璃 + Teal 强调色 + 原生动效，关窗即释放内存）。

## 核心特性

- **真正原生 Windows 11 组件，告别网页套壳**
  - Windows 端使用微软官方 **.NET 10 WPF Win11 Fluent 主题（`ThemeMode="System"`）+ 系统 DWM Mica 材质 + 原生标题栏与动效**；左键点击托盘 Teal 小太阳即开，关窗即退出不占常驻内存。
  - Linux 端或未携带 `AutoBrightnessUI.exe` 时，自动无缝回退到内置的零依赖本地 Fluent 设置页。
- **人在回路自适应对数曲线（Human-in-the-Loop）**
  - 在 `ln(lux + 1)` 空间做分段线性插值，符合人眼 Weber-Fechner 感知规律，平滑渐变无跳变。
  - 无论通过 **显示器按键**、**MyDockFinder（DDC/CI）**、**Twinkle Tray**、**Monitorian** 还是本工具滑块手动调光，小幅调整（`≤ 15%`）停手 3 秒后自动学进个人曲线，并强制单调递增。
- **屏幕 ↔ 吸顶灯双向护眼联动 + 防振荡闭环**
  - 大幅拉高或拉低屏幕亮度（`> 15%`）且吸顶灯开启时，通过曲线反查舒适照度，自动调用 HA 同步补光或柔和降暗吸顶灯（最低保底 15%，默认不主动开灯）。
  - 内置 `12s` 防正反馈振荡静默冷却窗口，绝不循环推高。
- **离座自动降亮度**
  - 结合人体存在传感器，离座超时自动平滑降至低亮度，归来瞬间恢复。
- **双平台原生适配**
  - **Windows 11 / 10**：原生 Win32 `Dxva2.dll` DDC/CI + 原生 32×32 高分屏 Teal 托盘图标（左键打开 Fluent 面板，右键快捷菜单）+ `TaskbarCreated` 自动恢复 + 单实例互斥锁 + 注册表一键开机自启。
  - **Linux**：自动支持外接显示器 `ddcutil`（DDC/CI）与笔记本 `/sys/class/backlight/*`，支持 `--ui` 打开 Fluent 设置面板。

---

## 快速安装（普通用户，无需编译）

直接前往 [Releases](https://github.com/huantuoshen-prog/auto-brightness-ha/releases) 下载对应平台的可执行文件：

### Windows
1. 下载 `auto-brightness-windows-x86_64.exe`，放到任意固定目录并双击运行。
2. 首次运行会自动打开 **Win11 Fluent 设置向导**：
   - 在 Home Assistant 左下角 **个人资料 → 安全 → 长期访问令牌** 创建一个令牌粘贴进去；
   - 点击 **测试连接并自动发现设备**，在下拉框选择光照传感器、吸顶灯和人体传感器 → 点击保存即可。
3. 右键右下角 Teal 小太阳图标可勾选 **开机自启动**；左键点击随时打开实时曲线面板。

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
# Windows (MSVC) 或 Linux
cargo build --release

# Windows 使用 GNU 工具链（无需安装 VS C++ Build Tools）
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
cargo +stable-x86_64-pc-windows-gnu build --release
```

## License

[MIT](LICENSE)

# Auto-Brightness (Home Assistant ↔ Windows / Linux DDC/CI)

一个极轻量的 **Rust 跨平台智能护眼亮度联动工具**，把 **Home Assistant 光照/灯光/人体传感器** 与 **Windows / Linux 显示器硬件背光（DDC/CI & sysfs）** 打通，实现**人在回路自适应学习 + 屏幕与吸顶灯双向护眼闭环**。

> 单文件 **< 700 KB**，零外部运行时依赖，常驻独占内存约 **~2 MB**，CPU 接近 0%。  
> 内置 **Win11 Fluent Design (Teal)** 可视化设置与实时曲线面板，按需打开、不占常驻内存。

## 核心特性

- **开箱即用，无需手抄实体 ID**
  - 首次启动自动弹出 **Win11 Fluent Teal 设置向导**（Windows 下优先通过系统自带 Edge `--app` 以无地址栏独立小窗口呈现）。
  - 填入 HA 地址与长期访问令牌，点击 **「测试连接并自动发现设备」**，自动将光照传感器、房间灯和人体传感器列成下拉菜单，点三下即可生效。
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

# Auto-Brightness (HA ↔ Windows DDC/CI)

一个极轻量的 **Rust 原生 Win32 托盘工具**，把 **Home Assistant 智能家居光照/灯光/人在传感器** 与 **Windows 外接显示器（DDC/CI）** 打通，实现**人在回路自适应学习 + 屏幕与吸顶灯双向护眼联动**。

> 单文件 ~600 KB，零运行时依赖，常驻独占内存约 **~2 MB**，CPU 接近 0%。

## 为什么做这个？

大多数桌面自动亮度工具只能靠静态 `lux → 亮度` 映射表做**单向**调光：
1. 手调映射表很麻烦，且每个人眼睛、显示器面板、传感器安装位置都不同；
2. 当你在较暗的房间里临时把屏幕拉很亮时，单纯调屏会导致暗室高亮屏极其刺眼。

本工具把**显示器背光**与**房间主灯**当成一个耦合的护眼系统：

### 核心机制

1. **对数空间曲线插值（Weber-Fechner）**
   - 在 `ln(lux + 1)` 空间做分段线性插值，符合人眼对光强的对数感知。
   - 平滑渐变调光（步进 2% / 45ms），避免屏幕跳变刺眼。

2. **人在回路自动学习（Human-in-the-Loop）**
   - 无论你用 **显示器物理按键**、**Twinkle Tray**、**Monitorian** 还是 **MyDockFinder（DDC/CI 模式）** 手动调光，程序每 1.5s 轮询硬件背光自动感知。
   - 当你的调整幅度较小（`|手动值 - 预测值| <= 15%`，可配）且停手稳定 3 秒后，自动将 `(当前 lux → 偏好亮度)` 融合进曲线，并执行**单调性约束**，确保高照度永远不会比低照度更暗。

3. **屏幕 ↔ 吸顶灯双向联动 + 防振荡闭环**
   - 当你**大幅拉高或拉低屏幕亮度**（幅度 `> 15%`）且房间吸顶灯已开启时，程序通过学习曲线**反查舒适环境照度**，通过 HA WebSocket 调用 `light.turn_on` 同步补光或柔和降暗吸顶灯（最低保底 15%，默认不主动开灯以防夜间惊扰）。
   - **防正反馈振荡**：每次主动调节吸顶灯后，立即进入 `12s` 静默冷却窗口，屏蔽吸顶灯变化带来的 `lux` 波动，绝不循环推高。

4. **离座自动降亮度**
   - 接入人体存在传感器后，无人持续超过 `away_delay_secs`（默认 120 秒）自动平滑降至低亮度（默认 10%），回到座位瞬间平滑恢复。

5. **原生 Win32 工程细节**
   - 纯 Win32 API（`Dxva2.dll` + `Shell_NotifyIconW` + `CreateDIBSection` 32×32 高分屏托盘图标），不引入重型 GUI 框架。
   - 单实例互斥锁，防止误双击多开互抢 DDC/CI。
   - 监听 `TaskbarCreated` 消息，资源管理器重启后托盘图标自动恢复。
   - 托盘右键支持：一键暂停/恢复、人在回路学习开关、双向联动开关、离座降亮度开关、立即记住当前亮度、开机自启动、打开配置与日志目录、重置曲线。

---

## 快速开始

### 1. 编译

需要 Rust 工具链（MSVC 或 GNU 均可）：

```powershell
# 使用默认 MSVC 工具链
cargo build --release

# 或使用 GNU 工具链（无需安装 VS C++ Build Tools）
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
cargo +stable-x86_64-pc-windows-gnu build --release
```

编译产物位于 `target/release/auto-brightness.exe`。

### 2. 配置

首次运行会自动在 `%APPDATA%\AutoBrightness\config.json` 生成配置模板（也可参考仓库中的 `config.example.json`）：

```json
{
  "ha_url": "ws://homeassistant.local:8123/api/websocket",
  "ha_token": "YOUR_HOME_ASSISTANT_LONG_LIVED_ACCESS_TOKEN",
  "lux_entity": "sensor.your_illuminance_sensor",
  "light_entity": "light.your_ceiling_light",
  "occupancy_entity": "binary_sensor.your_occupancy_sensor"
}
```

- 在 Home Assistant 左下角 **个人资料 → 安全 → 长期访问令牌** 创建一个令牌填入 `ha_token`。
- 将三个实体 ID 替换为你的光照传感器、房间灯（可选）和人体存在传感器（可选），保存后重启即可。

### 3. 前置条件

- 外接显示器需在显示器 OSD 菜单中开启 **DDC/CI**（多数现代显示器默认开启）。
- Home Assistant 与电脑在同一局域网（支持 `ws://` 直连，断线自动指数退避重连）。

## License

[MIT](LICENSE)

# android-rdps

基于 Rust 自研的 Android 系统级高性能标准 RDP Server（`rdpsd`），面向已获取 root 权限（Magisk / KernelSU / APatch）的 **Android 11–16+** 设备，支持 Windows 10/11 原生 `mstsc.exe` 与 FreeRDP 直接连接。

> 当前进度：**M0（跨 ROM 自适应探测原型）、M1（`ironrdp-*` + `sspi` 标准 TLS/NLA 协议栈 + 守护进程热重载与三大金刚快捷键）与 M2（`SurfaceFlinger -> MediaCodec Surface -> RDPGFX V10.7 AVC420` GPU 零拷贝 H.264 视频管线 + Android 13/16 双系统实测）已完成**，下一步进入 M3（Kotlin + Jetpack Compose 伴生管理 App `rdps-manager.apk` 与可刷入 Root 模块 `.zip` 打包）。

## 核心特性

- **标准 RDP 互操作**：基于纯 Rust `ironrdp-*` + `sspi` 实现 `TLS 1.2+`（自动持久化 RSA 2048 自签证书 + SHA-256/SHA-1 双指纹）与 `CredSSP / NLA (NTLMv2)`（仅落盘 `0600` `nt_hash`、自动兼容 Windows `DOMAIN\user` 域前缀），Windows 原生 `mstsc.exe` 直接弹窗认证，无需改注册表或降级 NLA。
- **GPU 直写零拷贝 H.264 管线与无感旋转**：双路径自适应 GPU 直写（Android 14–16+ `DisplayManager` / Android 11–13 `SurfaceControl`），由 `SurfaceFlinger` 直接将硬件 `GraphicBuffer / DMA-BUF` 合成进 `MediaCodec.createInputSurface()`（零 CPU 像素回读），输出低延迟无 B 帧 Annex-B H.264 码流并通过 **`RDPGFX V10.7 AVC420`** 推送至客户端硬解；内置 GOP 完整性背压控制与 `Ctrl+Alt+Shift+R` 零断线无缝横/竖屏切换（并为不支持 EGFX 的旧客户端自动提供 RGBA 回退）。
- **精准交互与“三大金刚”自定义快捷键**：优先 `InputManager` / `InputManagerGlobal`（`SOURCE_MOUSE` 精确绝对坐标、悬停/滚轮/右键/侧键返回），支持自定义绑定 **返回 / 主页 / 多任务（三大金刚）** PC 快捷键（默认 `Esc`、`Win|Ctrl+Alt+H`、`Menu|Ctrl+Alt+Tab`），下发 `SYSPTR_NULL` 消除双光标并在触发快捷键或断线时自动释放全部粘滞修饰键。
- **独立后台守护、热重载与多 ROM 兼容**：支持 `--daemon` 独立后台常驻、`--boot-start` 开机自启控制、`--reload`（`SIGHUP`）零断线热重载凭据与快捷键、`--stop` 与 `--status --json`；`rdps-helper` 仅在 NLA 认证通过后按需降权 `UID 2000 (shell)` 拉起并通过私有匿名管道通信（SELinux Enforcing 原生免策略）。

## 架构概览

```mermaid
flowchart LR
    PC["Windows 10/11 mstsc / FreeRDP"] <-->|"TLS + NLA / RDPGFX V10.7 AVC420 / FastPath Input"| RDPSD["rdpsd (Rust, root --daemon)"]
    RDPSD <-->|"私有匿名管道 IPC (SELinux Enforcing 原生免策略)"| HELPER["rdps-helper (Java/ART, UID 2000 shell)"]
    SF["Android SurfaceFlinger / GPU"] -->|"DMA-BUF InputSurface 直写 (零 CPU 像素回读)"| HELPER
    HELPER -->|"InputManager 注入"| SF
    APP["Kotlin 伴生设置 App & action.sh"] -->|"--daemon / --reload / --status / stdin 设密"| RDPSD
```

## 快速构建、模拟器性能基准与 `mstsc.exe` 实测体验

前置环境：JDK 21、Android Command-line Tools（`platforms;android-36`、`build-tools;36.1.0`、`ndk` r29）、Rust stable + `cargo-ndk` + `aarch64-linux-android` / `x86_64-linux-android` 目标。

```powershell
# 1. 运行宿主侧全部单元测试 + NLA + RDPGFX V10.7 AVC420 无缝旋转端到端集成测试
cargo test --workspace

# 2. 编译 rdps-helper.dex + 双架构 Android 二进制 (build/android/{arm64-v8a,x86_64}/rdpsd)
pwsh -NoProfile -File scripts\build-android.ps1

# 3. 在 Android 13 / Android 16 无头模拟器上自动实测 GPU -> Surface -> MediaCodec -> RDPGFX AVC420 基准
pwsh -NoProfile -File scripts\verify-m2-emulator.ps1 -AvdName rdps-api36
pwsh -NoProfile -File scripts\verify-m2-emulator.ps1 -AvdName rdps-api33

# 4. 一键拉起模拟器并直接弹出本机 Windows mstsc.exe 交互体验 Mode 1 实时 H.264 画面！
pwsh -NoProfile -File scripts\run-emulator-for-mstsc.ps1 -LaunchMstsc
```

## 文档

- [需求文档](docs/requirements.md)
- [设计方案](docs/design.md)

# android-rdps

基于 Rust 自研的 Android 系统级高性能标准 RDP Server（`rdpsd`），面向已获取 root 权限（Magisk / KernelSU / APatch）的 **Android 11–16+** 设备，支持 Windows 10/11 原生 `mstsc` 与 FreeRDP 直接连接。

> 当前进度：**M0（跨 ROM 自适应探测原型）与 M1（`ironrdp-*` + `sspi` 标准 TLS/NLA 协议栈 + 按需 `rdps-helper` 实时画面与输入闭环 + Android 16 实测）已完成**，下一步进入 M2（`RDPGFX AVC420` 硬件 H.264 零拷贝流式管线与 GOP 背压接入）。

## 核心特性

- **标准 RDP 互操作**：基于纯 Rust `ironrdp-*` + `sspi` 实现 `TLS 1.2+`（自动持久化 RSA 2048 自签证书 + SHA-256/SHA-1 双指纹）与 `CredSSP / NLA (NTLMv2)`（仅落盘 `0600` `nt_hash`、自动兼容 Windows `DOMAIN\user` 域前缀），Windows 原生 `mstsc` 直接弹窗认证，无需禁用 NLA。
- **零拷贝硬件编码与无感旋转**：双路径自适应镜像（`DisplayManager` / `SurfaceControl`）直通 `MediaCodec` 硬件 H.264 编码（M1 已打通居中 16 像素对齐实时画面通道，M2 切换至 `RDPGFX AVC420`）；支持 PC 端 `Ctrl+Alt+Shift+R` 零断线无缝切换横/竖屏。
- **精准交互**：优先 `InputManager` / `InputManagerGlobal`（`SOURCE_MOUSE` 精确绝对坐标、悬停/滚轮/右键/侧键返回/`Esc`/`Win`/`Menu` 导航键/Unicode 输入），自动互补 `/dev/uinput` 回退，下发 `SYSPTR_NULL` 消除双光标并防止快捷键或断线粘键。
- **广适配多 ROM & 原生伴生管理 App**：纯 `/data/adb` 部署、零 `/system`/`/vendor` 修改，兼容 Magisk / KernelSU / APatch；`rdps-helper` 仅在 NLA 认证通过后按需拉起并默认降权 `UID 2000 (shell)`（SELinux Enforcing 原生兼容）；规划 **Kotlin + Jetpack Compose 伴生配置 App（`rdps-manager.apk`）**、`action.sh` 与一键 ROM 诊断命令 `rdpsd --probe`。

## 架构概览

```mermaid
flowchart LR
    PC["Windows 10/11 mstsc / FreeRDP"] <-->|"TLS + NLA / RDPGFX AVC420 / FastPath Input"| RDPSD["rdpsd (Rust, root)"]
    RDPSD <-->|"私有匿名管道 IPC (SELinux Enforcing 原生免策略)"| HELPER["rdps-helper (Java/ART, UID 2000 shell)"]
    HELPER <-->|"VirtualDisplay + MediaCodec + InputManager"| SF["Android SurfaceFlinger / System"]
    APP["Kotlin 伴生设置 App & action.sh"] -->|"su 白名单 CLI / stdin 设密"| RDPSD
```

## 快速构建与模拟器端到端验证（M0 + M1）

前置环境：JDK 21、Android Command-line Tools（`platforms;android-36`、`build-tools;36.1.0`、`ndk` r29）、Rust stable + `cargo-ndk` + `aarch64-linux-android` / `x86_64-linux-android` 目标。

```powershell
# 1. 运行宿主侧全部单元测试 + 端到端 TLS/NLA/FastPath 协议集成测试
cargo test --workspace

# 2. 编译 rdps-helper.dex + 双架构 Android 二进制 (build/android/{arm64-v8a,x86_64}/rdpsd)
pwsh -NoProfile -File scripts\build-android.ps1

# 3. 在 Android 13 / Android 16 无头模拟器上实机验证 M0 跨 ROM 自检 (--probe)
pwsh -NoProfile -File scripts\probe-emulator.ps1 -AvdName rdps-api33
pwsh -NoProfile -File scripts\probe-emulator.ps1 -AvdName rdps-api36

# 4. 在 Android 16 无头模拟器上端到端验证 M1 标准 RDP (TLS + NLA + 实时画面捕获 + 输入注入)
pwsh -NoProfile -File scripts\verify-m1-emulator.ps1 -AvdName rdps-api36
```

## 文档

- [需求文档](docs/requirements.md)
- [设计方案](docs/design.md)

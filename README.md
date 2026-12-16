# android-rdps

基于 Rust 自研的 Android 系统级高性能标准 RDP Server（`rdpsd`），面向已获取 root 权限（Magisk / KernelSU / APatch）的 **Android 11–16+** 设备，支持 Windows 10/11 原生 `mstsc` 与 FreeRDP 直接连接。

> 当前状态：需求与架构设计已定稿（v2），即将进入 M0 实现阶段。

## 核心特性（规划）

- **标准 RDP 互操作**：基于纯 Rust `ironrdp-*` + `sspi` 实现 `TLS 1.2+` + `CredSSP / NLA (NTLMv2)` 与 `RDPGFX (H.264 AVC420)`，Windows 原生 `mstsc` 直接弹窗认证并硬件解码，无需修改 `.rdp` 禁用 NLA。
- **零拷贝硬件编码与无感旋转**：双路径自适应镜像（`DisplayManager` / `SurfaceControl`）直通 `MediaCodec` 硬件 H.264 编码；画布不变 + `MapSurfaceToOutput` 居中映射，16 像素对齐，支持 PC 端快捷键零断线无缝切换横/竖屏。
- **精准交互**：优先 `InputManager.injectInputEvent`（`SOURCE_MOUSE` 精确绝对坐标、悬停/滚轮/右键/导航键/Unicode 输入），自动互补 `/dev/uinput` 回退，消除双光标并防止快捷键粘键。
- **广适配多 ROM & 通用 Root 模块**：纯 `/data/adb` 部署、零 `/system`/`/vendor` 修改，兼容 Magisk / KernelSU / APatch；`helper` 按需拉起并默认降权 `UID 2000 (shell)`；内置模块 **WebUI（`webroot/`）**、`action.sh` 与一键 ROM 诊断命令 `rdpsd --probe`。

## 架构概览

```mermaid
flowchart LR
    PC["Windows 10/11 mstsc / FreeRDP"] <-->|"TLS + NLA / RDPGFX AVC420 / FastPath Input"| RDPSD["rdpsd (Rust, root)"]
    RDPSD <-->|"Unix Socket (SO_PEERCRED)"| HELPER["rdps-helper (Java/ART, UID 2000 shell)"]
    HELPER <-->|"VirtualDisplay + MediaCodec + InputManager"| SF["Android SurfaceFlinger / System"]
    MOD["模块 WebUI & action.sh"] -->|"白名单 CLI / stdin 设密"| RDPSD
```

## 文档

- [需求文档](docs/requirements.md)
- [设计方案](docs/design.md)

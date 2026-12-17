# android-rdps 需求文档

- 日期：2026-12-16
- 状态：已评审定稿（v2）
- 关联：[设计方案](design.md)

## 1. 背景与目标

在已获得 root 权限（Magisk / KernelSU / APatch）的 Android 设备上（保持 Android 原生框架与 Zygote/SystemUI 不变），用 Rust 自研一个**高性能、广兼容的标准 RDP Server（`rdpsd`）**，以系统级守护进程运行并对外提供标准 RDP 服务（TCP 3389）。Windows 10/11 原生 `mstsc`（及 FreeRDP）直接连接即可：

- 看到当前 Android display 0 的完整合成画面（SystemUI + Launcher + 所有 App）
- 用鼠标、键盘完成低延迟、零漂移的桌面式交互，并支持横/竖屏无缝切换
- 不依赖物理屏幕点亮、不依赖 adb/USB、不经过 VNC/scrcpy
- 架构上不绑定单一机型或单一 ROM，尽可能广泛适配 **Android 11–16+** 的主流类原生与 OEM ROM

## 2. 术语

| 术语 | 含义 |
|---|---|
| rdpsd | Rust 系统级守护进程（root），负责 RDP 服务、TLS/NLA 认证、会话管理、输入转发与可选 uinput 注入 |
| helper | Android 侧最小 Java/ART 胶水进程（`rdps-helper`，`app_process` 按需启动，默认降权至 `shell`/UID 2000）：虚拟显示、MediaCodec 硬编、`InputManager` 注入与旋转控制 |
| 客户端 | Windows 10/11 原生 `mstsc`（主）、FreeRDP `xfreerdp`（开发/测试） |
| NLA / CredSSP | Windows RDP 标准网络级认证（TLS + NTLMv2），`mstsc` 原生弹凭据框 |
| RDPGFX | `[MS-RDPEGFX]` 动态虚拟通道图形协议，承载 H.264 AVC420 硬解视频流 |
| WebUI / Action | Root 模块标准设置入口：`webroot/`（KernelSU / APatch / WebUI-X / MMRL 原生图形配置页）与 `action.sh`（Magisk/KSU/APatch 模块快捷操作） |

## 3. 使用场景

```mermaid
flowchart LR
    PC["Windows mstsc / FreeRDP"] -->|"TCP 3389 (TLS + NLA)"| RDPSD["rdpsd (root 守护进程)"]
    WEBUI["模块 WebUI / action.sh"] -->|"配置 / 密码 / --probe / 启停"| RDPSD
    RDPSD <-->|"Unix Socket"| HELPER["rdps-helper (按需拉起)"]
    HELPER <-->|"镜像捕获 / 输入 / 旋转 / 熄背光"| ANDROID["Android Display 0 (SystemUI + Apps)"]
```

- **S1 无屏/息屏远程桌面**：手机物理屏损坏或息屏，开机联网（Wi-Fi / USB 网卡 / EasyTier）后，Windows 用 `mstsc` 直接连接 `手机IP:3389`，弹窗认证通过后看到 Android 画面并操作。
- **S2 有屏镜像与熄背光**：物理屏正常显示时远程同步镜像；可选在会话期间熄灭物理背光（`turn_screen_off`）以省电防烧屏。
- **S3 模块内配置与诊断**：用户在 Root 管理器中打开模块 WebUI（或点击 Action），无需手动改 TOML 即可设置密码、调整帧率/码率/端口、查看 TLS 指纹与一键运行 ROM 适配自检。
- **S4 独立运维通道**：用户可另配独立 root sshd（不属于本项目）；`rdpsd` 不依赖它。

## 4. 功能需求

### FR-1 服务、部署与多 ROM 通用性

- **FR-1.1 通用 Root 模块**：提供统一模块包，同时兼容 **Magisk / KernelSU / APatch**；全部文件与数据位于 `/data/adb`，**零 `/system` / `/vendor` 挂载修改**；开机完成（`sys.boot_completed=1`）后自动启动，无 adb 依赖、无前台通知、不弹窗。
- **FR-1.2 多 ROM / 多版本适配**：
  - 支持 **Android 11–16+（API 30+）**，覆盖 AOSP / LineageOS / PixelOS / OxygenOS / ColorOS / MIUI / HyperOS / OneUI 等主流 ROM，严禁硬编码机型分辨率、编码器名或单一 Android 版本隐藏 API。
  - 主目标 ABI 为 `aarch64-linux-android`；同时支持 `x86_64`（用于 Android Emulator 多 API 版本自动化回归测试与 Linux 模拟帧源协议测试）。
  - 验证分级：Tier 1（主验证真机如一加 8 Pro + 多版本 Android 模拟器 API 30/33/35/36）；Tier 2（各类第三方 OEM ROM，通过自动探测与诊断工具适配）。
- **FR-1.3 监听与单实例**：监听地址与端口可配（默认 `0.0.0.0:3389`，不因开机网卡未就绪退出）；supervisor 退避自动拉起；保证单实例（flock/pidfile）；异常重启时清理残留子进程（防孤儿 `helper`）。
- **FR-1.4 配置与持久化**：配置位于 `/data/adb/rdpsd/rdpsd.toml`，升级模块时 `customize.sh` 保留已有配置与 TLS 证书；未配置认证凭据时拒绝对外提供服务（但允许通过 CLI/WebUI 初始化配置）。
- **FR-1.5 日志**：写入 logcat 与 `/data/adb/rdpsd/rdpsd.log`（滚动），级别可配。

### FR-2 显示采集、画面几何与方向控制

- **FR-2.1 双路径自适应镜像**：采集 display 0 的合成画面（SystemUI + Launcher + 所有 App），不写内核/HWC 驱动；`helper` 自动探测可用路径（优先 `DisplayManager.createVirtualDisplay`，回退 `SurfaceControl.createDisplay`），动态查询 display 0 当前逻辑宽高与旋转角度。
- **FR-2.2 无屏与熄屏支持**：
  - 物理面板存在但息屏/损坏时，会话激活自动逻辑唤醒设备并持续输出合成帧；支持可选 `turn_screen_off`（会话期间尝试关闭物理背光，不支持的 ROM 自动降级为最低亮度保活）。
  - 物理面板排线完全拔除能否启动 SurfaceFlinger 取决于具体机型内核/HWC，列为硬件前提并在自检工具中反馈，不承诺所有机型无面板硬件启动。
- **FR-2.3 `FLAG_SECURE` 与锁屏边界**：不绕过 `FLAG_SECURE`/DRM（受保护内容远程为黑屏）。针对 OxygenOS/ColorOS/MIUI 等锁屏 PIN 界面启用 `FLAG_SECURE` 的 ROM，无屏专用机推荐关闭系统锁屏（由 RDP NLA 把守访问安全）；若保留数字 PIN 锁屏，支持通过键盘输入通道盲输 PIN + 回车解锁。
- **FR-2.4 画布不变 + 居中比例缩放（16 像素对齐）**：
  - 保持 Android display 0 原生逻辑分辨率/DPI 不变，缩放仅发生在捕获侧。
  - 服务端接受客户端请求的任意桌面画布尺寸 `(desktopW, desktopH)`（如 PC 1080p/2K 全屏或自定义竖屏 `.rdp` 窗口），在画布与 `max_long_edge`（默认 1920）约束内，按手机当前方向原生宽高比计算最大 **16 的倍数**（且满足编码器硬件对齐要求）的视频尺寸 `(W_vid, H_vid)`，通过 `RDPGFX MapSurfaceToOutput` 居中映射显示。客户端窗口与手机同比例时零黑边。
- **FR-2.5 PC 端无感横/竖屏切换（P0）**：
  - 客户端可通过快捷键（服务端拦截，默认 `Ctrl+Alt+Shift+R`，可配）切换方向（0°/90°/180°/270°），内部调用系统旋转锁定（优先反射 `IWindowManager`，回退 `wm user-rotation lock` + 关闭自动旋转）。
  - 旋转后 `helper` 防抖（~300ms）并按新方向重建虚拟屏与编码器；服务端**不断开 RDP 会话**，在原画布尺寸上发送 `ResetGraphics` 清屏 + 重建新尺寸 surface + 居中映射 + 发送 IDR，实现无感横竖屏切换，设备画面比例始终保持手机原生比例。
- **FR-2.6 旋转恢复**：会话真正结束或 daemon 退出时，恢复会话前保存的 `accelerometer_rotation` 与 `user_rotation` 原值（`restore_rotation = true`）。

### FR-3 视频编码与传输

- **FR-3.1 硬件 H.264 零拷贝编码与跨 SoC 降级**：使用 `MediaCodec`（`video/avc`，`COLOR_FormatSurface` 零拷贝输入）；枚举并优先硬件编码器（跨高通 / 联发科 / Exynos / Tensor），对可选参数（低延迟、CBR/VBR、对齐步长）执行渐进降级初始化，避免单参数不兼容导致崩溃。帧率、码率、长边上限可配（默认 30fps、8 Mbps、`max_long_edge = 1920`）。
- **FR-3.2 静止画面首帧与 SPS/PPS 保障**：配置 `KEY_REPEAT_PREVIOUS_FRAME_AFTER` 确保静止桌面也能快速出帧（局域网首帧 ≤2s）；`helper` 缓存 `csd-0`（SPS/PPS）并在代码层手动拼在每个 IDR 前，不依赖厂商编码器自动前置。
- **FR-3.3 标准 RDPGFX + H.264 AVC420**：基于 `drdynvc` + `RDP_SEGMENTED_DATA` 封装 + `WireToSurface1(AVC420)`，以 Windows 10/11 `mstsc` 实测作为 M2 go/no-go 门槛；若目标 `mstsc` 不接受 AVC420 则暂停并评估 AVC444v2 / ClearCodec，v1 不承诺 CPU 软件编码兜底。
- **FR-3.4 GOP 完整背压与断线恢复**：监听 `FrameAcknowledge`，未确认帧超上限或写阻塞时暂停发送后续 P 帧并立即请求新 IDR（绝不丢弃 GOP 中间 P 帧后继续发残缺 P 帧导致花屏）；断开/重连无需重启 daemon，重连后捕获与编码状态干净重建。

### FR-4 输入与交互

- **FR-4.1 互补双输入后端（自动探测 + 可配）**：
  - **主后端（`input_manager`）**：`helper` 侧调用 `InputManager.injectInputEvent`，直接注入 `MotionEvent(SOURCE_MOUSE)`（精确绝对坐标、零指针加速漂移、支持悬停/左中右键/滚轮/拖选，旋转后天然对齐）与 `KeyEvent`。
  - **回退后端（`uinput`）**：`rdpsd`（root）侧通过 `/dev/uinput` 注入（适配 MIUI/HyperOS 等关闭安全调试限制 `injectInputEvent` 的 ROM），使用 `EV_KEY` 键盘 + `INPUT_PROP_DIRECT` 绝对触控（含旋转坐标变换）+ 独立 `REL_WHEEL` 滚轮设备。
- **FR-4.2 键盘、“三大金刚”自定义快捷键绑定与中文输入**：
  - 支持 RDP FastPath Set 1 扫描码（含 E0 扩展键）及修饰键组合。
  - **可自定义“三大金刚”导航快捷键**：支持在配置文件与伴生 App 中自由绑定 PC 键盘快捷键（支持单键、修饰键组合及 `|` 多键别名，也可设为 `none` 放行原始 `Esc` 给终端/编辑器应用）到 Android 三大系统导航键：
    - **返回（Back → `KEYCODE_BACK`）**：`shortcut_back`（默认 `Esc`，同时支持鼠标侧键 X1 返回）
    - **主页（Home → `KEYCODE_HOME`）**：`shortcut_home`（默认 `Win|Ctrl+Alt+H`，兼顾全屏与窗口化 `mstsc`）
    - **多任务（Recents → `KEYCODE_APP_SWITCH`）**：`shortcut_recents`（默认 `Menu|Ctrl+Alt+Tab`）
  - 命中任意导航快捷键或旋转快捷键（`rotation_shortcut`）时，自动先向 Android 补发所有当前按住修饰键的 `KEY_UP`，彻底杜绝粘键。
  - 支持接收 `FASTPATH_INPUT_EVENT_UNICODE` 转发文本/中文字符（`input_manager` 后端支持；`uinput` 回退模式下文档明确限定为物理键码）。
- **FR-4.3 坐标映射、双光标消除与防粘键**：
  - 客户端鼠标坐标减去居中偏移 `(ox, oy)` 后线性映射到当前 display 0 逻辑分辨率（区域外点击忽略）。
  - Android 渲染系统指针时由服务端下发 FastPath `SYSPTR_NULL` 隐藏 Windows 本地光标；直触模式下恢复本地光标，消除双光标。
  - 命中服务端拦截快捷键或会话断开前，自动补发所有已按下按键的 `KEY_UP`，防止修饰键粘连。
- **FR-4.4 性能与清理**：局域网输入延迟目标 <50ms；会话结束/退出时销毁 uinput 虚拟设备，无残留。多指触摸 PDU（`MS-RDPEI`）列为 P2。

### FR-5 安全与认证

- **FR-5.1 传输安全与双指纹核对**：TLS 1.2+（`rustls`），首次启动自动生成 RSA 2048 自签证书（含 `serverAuth` EKU）并持久化于 `/data/adb/rdpsd/tls/`；日志、WebUI 与 `action.sh` **同时展示 SHA-256 与 SHA-1 指纹**（兼顾 Windows `mstsc` 证书弹窗默认显示 SHA-1 与 FreeRDP 使用 SHA-256）；提供 `.rdp` 模板（`authentication level:i:1`）及导出 `.cer` 导入受信任根证书指引。
- **FR-5.2 标准 NLA / CredSSP 认证与未配置待机**：
  - 仅保留一条标准强认证路径：**TLS 1.2+ + CredSSP/NLA（NTLMv2）**，Windows 10/11 `mstsc` 原生弹窗输入凭据（`xfreerdp` 默认 `/sec:nla` 同样兼容），绝不降级至明文 `PROTOCOL_RDP` 或无认证模式。
  - 配置文件仅存 `username` 与 `nt_hash`（`0600` 权限，不落盘明文密码）；未配置凭据时保持**待配置待机态（不监听 3389 端口）**。
  - 用户名匹配默认剥离 Windows 域前缀（`DOMAIN\user` → `user`）及 UPN 后缀（`user@domain` → `user`）后大小写不敏感比对（可选严格域校验），避免用户忘记输入 `.\` 导致误拒。
  - 已知边界：极少数通过企业 GPO 全局禁用客户端出站 NTLM（`RestrictNTLM`）的域控 Windows 主机无法连接非域手机。
- **FR-5.3 认证前强隔离、防爆破与网段白名单**：
  - 在 CredSSP 认证通过（`SEC_E_OK`）之前，绝不拉起 `helper`、不分配捕获/输入资源、不抢占已有合法会话。
  - 握手总超时 10s；全局握手并发限流信号量 + 按源 IP 有界 LRU 连续失败指数退避（如连续失败 5 次封禁 30s，最高 5 分钟）；支持可选 `allowed_cidrs` 网段白名单（如仅放行内网与 EasyTier/Tailscale 网段）。
  - 密码设置严格通过 **`stdin` 管道**传入 `rdpsd`，严禁命令行参数传明文；日志与输出严禁回显明文密码、私钥或 `nt_hash`。
- **FR-5.4 本机 IPC 隔离**：`/data/adb/rdpsd/` 目录 `0700`，Unix socket `0600`，且通过 `SO_PEERCRED` 校验连接方 UID 必须匹配当前拉起的 `helper`。
- **FR-5.5 单客户端策略**：默认单客户端且采用 **认证后抢占模式（`preempt`）**——新连接完成 NLA 认证通过后，再优雅断开旧会话并启动新会话（避免弱网半开僵尸连接锁死自身，且未认证连接无法干扰现有会话）；可配置为 `reject`（拒绝新连接）。P2 再考虑多客户端。

### FR-6 模块设置入口与配置管理（Kotlin 原生伴生 App + 模块入口）

- **FR-6.1 原生伴生管理 App（`rdps-manager.apk`，Kotlin + Jetpack Compose Material 3）**：面向 Magisk / KernelSU / APatch 全生态提供开箱即用的桌面管理入口（纯 CLI Gradle 构建，随模块内置安装或通过模块卡片 `action.sh` 一键拉起，不依赖第三方 WebUI 启动器）：
  - 服务状态（含未配置待机引导）、本机各网卡 IP/端口、TLS 证书 **SHA-256 与 SHA-1 双指纹**展示与一键复制
  - **独立后台守护、热重载（Reload）与开机自启动开关**：
    - 支持一键将 `rdpsd` 脱离前台进程独立切入后台常驻运行（`--daemon` / `setsid` + PID 管理，划掉 App 不影响后台服务）或一键停止（`--stop`）；
    - 支持修改配置/密码/快捷键后一键 **`Reload` 热重载**（`--reload` / `SIGHUP`：不中断当前已连上的 RDP 会话即可实时生效新密码与快捷键；若首次配密走出待机态或更改了监听端口则自动平滑重绑）；
    - 提供独立的 **“开机自启动”（`autostart`）** 开关，`service.sh` 开机后按该开关决定是否自动后台拉起 `rdpsd`。
  - 设置用户名与密码（支持**一键生成 16 位强随机密码**与复制；严格通过 `stdin` 管道调用 `rdpsd --set-password` 计算并原子写入 `nt_hash`，不回显明文、不走 CLI 参数）
  - **可视化绑定“三大金刚”与旋转快捷键**：在 App 内直接绑定/修改 PC 端触发 **返回（Back）、主页（Home）、多任务（Recents）** 及 **横竖屏旋转** 的快捷键组合，保存并 Reload 即刻生效
  - 图形化修改常用配置并校验生效（监听端口、网段白名单 `allowed_cidrs`、帧率、码率、`max_long_edge`、输入后端、息屏熄背光、单客户端策略、旋转恢复开关、日志级别）
  - 一键执行 ROM 适配自检（`rdpsd --probe --json`）并结构化展示各子项结果
  - 查看滚动日志、一键导出 `.rdp` 配置与 `.cer` 证书并调用 Android 系统分享菜单发送至 PC
- **FR-6.2 模块 Action 入口（`action.sh`）与可选 `webroot/`**：适配 Magisk / KernelSU / APatch 模块卡片操作按钮：若已安装伴生 App 则直接 `am start` 拉起配置界面，同时在终端输出当前运行状态、监听地址与双指纹，支持无界面一键启停切换（可选保留轻量 `webroot/` 兼容 KSU/APatch 内置 WebUI）。
- **FR-6.3 CLI 与配置项（最小集）**：
  - CLI 子命令/参数：`--version`、`--daemon`（独立后台常驻）、`--boot-start`（按 `autostart` 决定开机是否拉起）、`--reload`（热重载配置/凭据）、`--stop`、`--status [--json]`、`--check-config`、`--hash-password`（stdin 读取）、`--set-password --user <name>`（stdin 读取）、`--fingerprint [--json]`、`--probe [--json]`、`--export-rdp`、`--export-cert`。
  - 配置项：`autostart`（默认 true）、`bind_addr`、`port`、`allowed_cidrs`、`username`、`nt_hash`、`strict_domain`（可选）、`tls_cert`、`tls_key`、`fps`、`bitrate_kbps`、`max_long_edge`（默认 1920）、`keyframe_interval_s`、`input_backend`（`auto|input_manager|uinput`）、`helper_uid`（`auto|shell|root`）、`turn_screen_off`（默认 false）、`default_orientation`、`shortcut_back`（默认 `Esc`）、`shortcut_home`（默认 `Win|Ctrl+Alt+H`）、`shortcut_recents`（默认 `Menu|Ctrl+Alt+Tab`）、`rotation_shortcut`（默认 `Ctrl+Alt+Shift+R`）、`restore_rotation`（默认 true）、`single_client_policy`（`preempt|reject`）、`log_level`。

## 5. 非功能需求

- **NFR-1 性能**：1080p@30 持续硬件编码；局域网/EasyTier 端到端延迟目标 P50 <100ms、P95 <200ms；严格帧确认背压，无界堆积视为失败。
- **NFR-2 资源**：空闲无会话时仅常驻 `rdpsd`（RSS 目标 <30MB），`helper` 按需拉起；活跃会话整体内存目标 <200MB；会话结束立即释放虚拟屏、编码器、helper 进程与 uinput 资源，无泄漏。
- **NFR-3 稳定性**：开机自启、崩溃自动恢复、父死子亡（无孤儿 helper）；停止或卸载模块后不残留任何系统修改或常驻进程，不干扰手机日常使用与物理屏显示。
- **NFR-4 安全**：TLS + NLA 强认证；release 无调试后门；不要求 SELinux 全局 permissive（优先通过 `helper` 降权 `shell` 域最小化对 `sepolicy.rule` 的依赖）。
- **NFR-5 可维护**：Rust stable，协议栈复用成熟纯 Rust `ironrdp-*` crate，业务层与 Android 胶水清晰解耦；提供 `cargo fmt` / `clippy` 与协议单测；支持 Linux 模拟帧源与多版本 Android 模拟器回归测试。
- **NFR-6 可观测**：`tracing` 结构化日志；会话指标（帧率、码率、关键帧数、未确认帧数、丢帧/等待 IDR 次数、输入事件数）可输出。

## 6. 非目标 / 反目标

**非目标（v1 不做）**
- 不改造成 systemd 系统、不替换 Zygote/Android init、不修改 `/system` 或 `/vendor`、不写内核/HWC 驱动。
- 不做依赖厂商 Vendor HAL 的重力传感器伪造（与多 ROM 通用目标冲突，如有需求另作独立实验插件）。
- 不基于 scrcpy/VNC 转发，不依赖 adb。
- 不做音频、剪贴板、文件传输、多客户端、多显示器、多指触摸 PDU（P2 以后）。
- 不绕过 `FLAG_SECURE`/DRM；不支持非 root 设备。

**反目标（出现即视为失败）**
- 必须每帧 CPU 拷贝/软件编码才能跑；或常规使用依赖 adb/USB。
- 硬编码单一机型分辨率/API 导致更换 ROM 即崩溃。
- 必须全局 SELinux permissive 才能工作。
- 认证缺失或可匿名连接。
- 旋转触发断线或导致恢复旋转死循环；丢 P 帧后继续发残缺帧导致花屏。

## 7. 验收标准

- **AC-1 无屏冷启动直连**：设备冷启动联网后无需 adb，Windows 10/11 原生 `mstsc` 输入 `手机IP:3389` 弹出标准凭据框，认证通过后 ≤2s 内看到 Android 画面（静止桌面同样达标）。
- **AC-2 交互与流畅度**：指针悬停、点按、拖拽、滚轮、右键、导航键及文字输入均准确无漂移、无双光标；非 DRM 动画/视频在 1080p@30 下流畅可操作（记录实测帧率与延迟）。
- **AC-3 镜像与熄背光**：有物理屏时两端同步；息屏或开启 `turn_screen_off`（在支持机型上）不影响远程画面。
- **AC-4 无感横竖屏切换**：PC 端按快捷键切换竖屏 ↔ 横屏，在**不中断 RDP 会话**的前提下画面正确居中重排并保持手机原生比例、鼠标坐标精准映射；真正断开会话后恢复原旋转设置。
- **AC-5 健壮性与恢复**：客户端断开重连、新客户端抢占旧会话、`rdpsd` 被 `SIGKILL` 后自动拉起且无孤儿 `helper`、手机重启自启均正常。
- **AC-6 安全**：错误密码被拒且触发限速；无凭据时拒绝服务；TLS 指纹在日志/WebUI/`action.sh` 与客户端弹窗一致；日志无敏感信息。
- **AC-7 多端与多 ROM 验证**：通过 Windows 10/11 `mstsc` 与 `xfreerdp` 双端验证；通过至少一台真机 + 覆盖 Android 11/13/15+（API 30/33/35+）的多版本模拟器或不同 ROM 的 `rdpsd --probe` 与端到端连接验证；模块 WebUI 与 `action.sh` 可正常完成密码修改、配置调整与启停。

## 8. 开放项

- 开源许可证选择（Rust 生态建议 MIT / Apache-2.0 双许可）。

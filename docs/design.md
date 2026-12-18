# android-rdps 设计方案

- 日期：2026-12-16
- 状态：已评审定稿（v2）
- 关联：[需求文档](requirements.md)

## 1. 概述与核心架构决策

`android-rdps` 在保留 Android 原生框架（Zygote/SystemUI 不变）的 root 设备上运行，由纯 `/data/adb` 通用模块部署（兼容 **Magisk / KernelSU / APatch**），不修改 `/system` 或 `/vendor`，面向 **Android 11–16+ 多 ROM 广泛适配**。

核心架构决策：

1. **标准 RDP 协议栈复用 `ironrdp-*`**：基于纯 Rust 的 `ironrdp-acceptor`、`ironrdp-pdu`、`ironrdp-dvc`、`ironrdp-egfx`、`ironrdp-server` 与 `sspi` 构建，避免手写 T.125 PER / MCS / GCC / Connection Finalization / ZGFX 分段与 CredSSP，直接兼容原版 Windows 10/11 `mstsc` 与 `xfreerdp`。
2. **标准 NLA / CredSSP 安全认证**：TLS 1.2+（`rustls` + 自动生成 RSA 2048 自签证书）叠加 CredSSP（NTLMv2），`mstsc` 原生弹凭据框无需关闭 NLA；配置仅存 `username` + `nt_hash`（`0600`）。
3. **画布不变 + `MapSurfaceToOutput` 居中映射 + 16 像素对齐**：服务端接受客户端请求的任意画布 `(desktopW, desktopH)`，在画布内按手机当前方向原生比例计算最大 **16 的倍数** 捕获尺寸 `(W_vid, H_vid)` 并居中映射。横竖屏切换时通过同尺寸 `ResetGraphics` 清屏 + 重建 surface 实现 **P0 无感旋转（零断线）**，同时彻底解决竖屏超 1080p 屏幕高度与 H.264 宏块对齐问题。
4. **双进程 + 特权分离 + 按需启动**：
   - `rdpsd`（Rust，`root` UID 0）常驻监听（空闲内存 <30MB），负责 RDP 协议、安全管控、supervisor 与可选 `uinput` 注入；
   - `rdps-helper`（Java/ART，`app_process`）仅在会话激活时**按需拉起**，**默认降权至 `UID 2000 (shell)` / `u:r:shell:s0`**（全 ROM 通用豁免域，失败自动回退 `root`），负责双路径虚拟显示、跨 SoC 硬编、`InputManager` 注入与旋转控制；退出或父进程死亡时立即销毁。
5. **双捕获后端 + 渐进降级 MediaCodec**：捕获自动探测 `DisplayManager.createVirtualDisplay`（Android 14–16+）与 `SurfaceControl.createDisplay`（Android 11–13）；硬编逐级探测参数并手动前置 SPS/PPS，配 `KEY_REPEAT_PREVIOUS_FRAME_AFTER` 保障静止画面首帧。
6. **互补双输入后端**：优先 `helper` 侧 `InputManager.injectInputEvent`（`SOURCE_MOUSE` 精确绝对坐标、悬停/右键/滚轮、导航键与 Unicode 文本，旋转天然对齐），回退 `rdpsd` 侧 `/dev/uinput`（`EV_KEY` + `INPUT_PROP_DIRECT` 绝对触控含旋转变换 + 独立 `REL_WHEEL`），配合 `SYSPTR_NULL` 消除双光标。
7. **原生伴生管理 App + 模块快捷入口**：提供 **Kotlin + Jetpack Compose（Material 3）** 编写的轻量伴生设置 App（`rdps-manager.apk`，纯 CLI Gradle 构建，不依赖第三方 WebUI 宿主，Magisk / KSU / APatch 通用），辅以 `action.sh`（点击模块操作按钮直接拉起 App 或输出状态/双指纹）与可选 `webroot/`，底层统一调用 `rdpsd` CLI 子命令（密码严格走 `stdin` 管道），附带 `rdpsd --probe` 一键 ROM 适配诊断。

## 2. 总体架构

```mermaid
flowchart TB
    subgraph Android["Android 11-16+ Root 设备 (Magisk / KernelSU / APatch)"]
        FW["Android 原生框架 (Zygote / SystemUI / Launcher / Apps)"]

        subgraph SF["SurfaceFlinger (display 0 合成)"]
            HWC["物理面板 / HWC (可选 setDisplayPowerMode OFF)"]
            VD["VirtualDisplay (DisplayManager / SurfaceControl 双路径)"]
        end

        subgraph Helper["rdps-helper (Java/ART, 按需拉起, 默认 UID 2000 shell)"]
            CAP["DisplayCapture + DisplayListener (300ms 防抖)"]
            ENC["MediaCodec H.264 硬编 (渐进降级 + 手动拼 SPS/PPS)"]
            INJ["InputManager.injectInputEvent (SOURCE_MOUSE / KeyEvent / Unicode)"]
            ROT["RotationController & PowerController"]
        end

        subgraph Daemon["rdpsd (Rust 守护进程, UID 0, 空闲 < 30MB)"]
            SESS["会话管理 & 单客户端抢占 & CLI (--probe)"]
            PROTO["RDP 协议栈 (ironrdp-* + sspi + rustls)"]
            GFX["RDPGFX (AVC420 + 居中映射 + GOP 背压 + SYSPTR_NULL)"]
            INP["输入路由 (坐标映射 / 快捷键拦截 / 防粘键 / uinput 回退)"]
        end

        MGR["管理入口: Kotlin 伴生 App (rdps-manager.apk) / action.sh"]
    end

    CLIENT["Windows 10/11 原生 mstsc / FreeRDP"]

    FW -->|"窗口 Surface"| SF
    SF --> HWC
    SF --> VD
    VD -->|"零拷贝 Surface (16 像素对齐)"| ENC
    CAP -.->|"控制与监听"| VD
    ENC -->|"Annex-B AU 帧流 + 事件 (私有继承管道 IPC)"| GFX
    INP -->|"输入命令 (首选 InputManager)"| INJ
    SESS -->|"启停 / 旋转 / 重配置命令"| ROT
    SESS -->|"按需拉起 + PR_SET_PDEATHSIG"| Helper
    MGR -->|"su 白名单 CLI (密码仅走 stdin)"| SESS
    PROTO <--> GFX
    PROTO <--> INP
    PROTO <--> SESS
    PROTO <-->|"TCP 3389 (TLS 1.2+ / CredSSP NLA / RDPGFX AVC420)"| CLIENT
```

## 3. 代码结构（Rust Workspace + Android 模块）

```
android-rdps/
├─ Cargo.toml                 # workspace
├─ crates/
│  ├─ rdps-common/            # TOML 配置、错误类型、NT hash 工具、tracing、指标
│  ├─ rdps-server/            # 基于 ironrdp-* + sspi + rustls 的监听、NLA 认证、会话状态机
│  ├─ rdps-gfx/               # 基于 ironrdp-egfx 的画布几何计算、MapSurfaceToOutput、AVC420 封包与 GOP 背压
│  ├─ rdps-input/             # FastPath 输入解析、居中坐标映射、导航键/快捷键拦截、防粘键、InputBackend trait & uinput
│  └─ rdps-video/             # helper 生命周期管理（降权/PDEATHSIG）、IPC 协议、AU 解析、模拟帧源
├─ bin/rdpsd/                 # 主程序：daemon 模式 + CLI（--probe/--check-config/--hash-password/--set-password/--export-*）
├─ android/
│  ├─ helper/                 # Java 源码（minSdk 30，d8 编译为 rdps-helper.dex）
│  ├─ app/                    # Kotlin + Jetpack Compose 伴生设置 App（CLI Gradle 构建 rdps-manager.apk）
│  └─ module/                 # 通用 Root 模块（Magisk / KernelSU / APatch）
│     ├─ module.prop
│     ├─ customize.sh         # 安装/升级脚本（初始化目录、安装伴生 APK、保留已有配置与证书）
│     ├─ service.sh           # 等 sys.boot_completed=1 + flock + 退避拉起 rdpsd
│     ├─ action.sh            # 模块卡片快捷操作：拉起伴生 App 或输出状态/指纹、启停切换
│     ├─ sepolicy.rule        # 最小规则（默认尽量为空）
│     └─ app/rdps-manager.apk # 随模块打包的 Kotlin 伴生配置 App
├─ docs/
└─ tests/                     # 协议集成测试、模拟帧源测试、多 API 模拟器回归脚本
```

## 4. Android 侧设计（多 ROM 适配核心）

### 4.1 `rdps-helper`（Java/ART，`app_process` 按需启动）

1. **特权分离与生命周期**：
   - 空闲无客户端时**不运行** `rdps-helper`，仅当 RDP 会话通过认证进入 Active 阶段由 `rdpsd` 拉起。
   - `rdpsd` 拉起子进程时默认通过 `setgid(2000)/setuid(2000)` 并尝试切换 SELinux context 至 `u:r:shell:s0`（可由 `helper_uid = auto|shell|root` 控制）；若 `shell` 域初始化失败且配置为 `auto`，自动回退 `root` 并记录诊断日志。
   - 子进程 `pre_exec` 设置 `prctl(PR_SET_PDEATHSIG, SIGKILL)`，并在启动前清理残留 PID 文件，确保 `rdpsd` 被 `SIGKILL` 后无孤儿 `helper`。
   - Java `main()` 入口第一时间执行 Hidden API 豁免（反射 `VMRuntime.setHiddenApiExemptions(new String[]{"L"})` 或传入 ART 启动参数），保障 Android 11–16 反射访问系统类。

2. **双路径自适应 GPU 直写显示管线（`DisplayCapture`，支持 Mode 1 镜像与 Mode 2 虚拟桌面演进）**：
   - **全程零 CPU 像素回读**：无论何种模式，`rdps-helper` 仅向 `MediaCodec.createInputSurface()` 申请硬件 `GraphicBuffer / DMA-BUF` 消费者 `Surface` 并交给 `SurfaceFlinger`；GPU 合成器直接将帧写入编码器输入队列，CPU/Java 层不触碰任何 RGBA 像素。
   - **Mode 1（M2 已落地默认，`mirror` 主屏 GPU 直写镜像）**：动态查询 display 0 当前逻辑尺寸 `(logicalW, logicalH)`、密度 `dpi` 与旋转角 `rotation (0..3)`，绝不硬编码设备分辨率：
     - **Path A（Android 14–16+ 优先）**：通过 `DisplayManagerGlobal` / `DisplayManager.createVirtualDisplay`（按 API 级别动态探测方法签名，带 `VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR` 标志）将 display 0 在 GPU 侧直接合成至编码器 `Surface`。
     - **Path B（Android 11–13 及回退）**：反射 `SurfaceControl.createDisplay(name, secure=false)`，配合 `setDisplaySurface`、`setDisplayLayerStack(token, 0)`、`setDisplayProjection(token, 0, display0Rect, targetVideoRect)` 直写至编码器 `Surface`。
   - **Mode 2（M4 规划演进，`desktop` 独立 PC 分辨率虚拟桌面）**：复用同一条 `MediaCodec.createInputSurface() -> RDPGFX V10.7 AVC420` 硬件 H.264 管线与 `InputEvent.setDisplayId(virtualDisplayId)` 定向输入通道，改为创建 `OWN_CONTENT_ONLY | PUBLIC | TRUSTED | SUPPORTS_TOUCH` 的 PC 原生横屏分辨率（如 `1920x1080`）独立 `VirtualDisplay`，直接承载 Android Desktop Mode / Secondary Home Launcher，消除手机竖屏长宽比黑边。
   - 启动时或 `--probe` 时按顺序探测并缓存本机可用路径；捕获尺寸由 Rust 侧根据画布与 16 像素对齐规则下发。

3. **跨 SoC MediaCodec 硬件编码（渐进降级）**：
   - 遍历 `MediaCodecList(REGULAR_CODECS)`，筛选 `video/avc` 编码器并排除软件实现（`c2.android.*`、`OMX.google.*`、`isSoftwareOnly()`）。
   - 读取选中编码器的 `VideoCapabilities.getWidthAlignment()` / `getHeightAlignment()`，与 `16` 取最小公倍数（保底 16 像素对齐）上报给 Rust 侧计算最终 `(W_vid, H_vid)`。
   - **配置渐进降级**（依次尝试 `configure()` 直到成功）：
     1. 完整参数：`COLOR_FormatSurface`、`KEY_BIT_RATE`、`KEY_FRAME_RATE`、`KEY_I_FRAME_INTERVAL`、`KEY_REPEAT_PREVIOUS_FRAME_AFTER = 100_000`、`KEY_BITRATE_MODE = CBR`、`KEY_LOW_LATENCY = 1`、`KEY_MAX_B_FRAMES = 0`、`KEY_PRIORITY = 0`；
     2. 移除厂商常报错的可选键（`KEY_LOW_LATENCY`、`KEY_PRIORITY`）；
     3. 码率模式由 `CBR` 回退至 `VBR`；
     4. 切换至下一个候选硬件编码器。
   - **SPS/PPS 保障**：从 `BUFFER_FLAG_CODEC_CONFIG` 输出包中提取并缓存 `csd-0`（Annex-B SPS/PPS），在每次输出 `BUFFER_FLAG_KEY_FRAME`（IDR）时由代码层检查并手动拼在 IDR 前，不依赖 `KEY_PREPEND_HEADER_TO_SYNC_FRAMES`。
   - **静止画面首帧**：依托 `KEY_REPEAT_PREVIOUS_FRAME_AFTER = 100_000`（100ms），保证静止桌面也能在建连后迅速吐出首个 IDR。

4. **旋转与电源控制**：
   - `RotationController`：读取并保存 `Settings.System.ACCELEROMETER_ROTATION` 与 `USER_ROTATION`；切换方向时优先通过 `IWindowManager.freezeRotation(rot)` / `thawRotation()` + 关闭自动旋转，反射不可用时回退 `wm user-rotation lock <0..3>`。通过 `DisplayManager.registerDisplayListener` 监听变化并做 **300ms 防抖**，上报 `DisplayChanged{logicalW, logicalH, rotation}`。
   - `PowerController`：会话激活时通过 `PowerManager` 逻辑唤醒设备（必要时注入 `KEYCODE_WAKEUP`）；若 `turn_screen_off = true`，按版本反射 `DisplayControl.getPhysicalDisplayToken` / `SurfaceControl.getInternalDisplayToken` + `setDisplayPowerMode(OFF)` 熄灭物理背光，失败时优雅降级为保持最低亮度并记录告警。

5. **安全 IPC 与 SELinux Enforcing 适配协议**：
   - 由于 `/data/adb` 为 `0700 root:root`，`rdpsd` 运行期将 `rdps-helper.dex` 暂存至 `/data/local/tmp/rdpsd/`（目录 `0750 root:shell`，配合 `restorecon` 确保 `u:r:shell:s0` 可加载 DEX）；会话 IPC 直接通过父子进程**私有匿名管道（`--session --stdio`，启动即重定向 `System.out -> System.err` 隔离框架日志）**双向传输（辅以本地 Unix socket `SO_PEERCRED` 校验能力），天然杜绝本机其他进程（含同 UID 2000 进程）越权接入，且在 Android 11–16+ SELinux Enforcing 下无需任何额外 `sepolicy.rule` 放行 `sock_file`/`connectto`。
   - 帧协议：`{magic: u32, version: u16, msg_type: u16, pts_us: u64, flags: u32, payload_len: u32} + payload`（24 字节小端头）。控制/输入消息走 JSON 小包，视频帧走独立二进制消息类型；写入阻塞时丢弃旧帧并联动 Rust 侧 GOP 状态机。

### 4.2 通用 Root 模块与 Kotlin 伴生设置 App（Magisk / KernelSU / APatch）

```
/data/adb/modules/rdpsd/
├─ module.prop
├─ customize.sh        # 首次安装初始化 /data/adb/rdpsd/（0700）并 pm install 伴生 APK；升级绝不覆盖已有配置与证书
├─ service.sh          # MODDIR=${0%/*}；等 sys.boot_completed=1；flock 防重；退避循环拉起 rdpsd
├─ action.sh           # 模块“操作”按钮：优先 am start 拉起伴生 App，同时输出状态/IP/端口/TLS 双指纹
├─ sepolicy.rule       # 仅保留必需的最小规则（实测 Enforcing 下默认为空即可运行）
├─ app/
│  └─ rdps-manager.apk # Kotlin + Jetpack Compose (Material 3) 伴生设置 App
└─ bin/
   ├─ rdpsd            # Rust 守护进程二进制（arm64-v8a / x86_64）
   └─ rdps-helper.dex  # Java helper dex

/data/adb/rdpsd/       # 权限 0700（模块卸载或升级时持久化）
├─ rdpsd.toml          # 权限 0600（含 autostart、凭据哈希、三大金刚快捷键绑定等）
├─ rdpsd.pid           # 后台守护 PID 文件（校验 /proc/<pid>/comm 防误杀）
├─ tls/{cert.pem,key.pem} # 权限 0600
└─ rdpsd.log           # 后台守护滚动日志
```

- **独立后台守护、开机自启与热重载（Reload）机制**：
  - **自己后台运行（`--daemon`）**：调用 `setsid()` 脱离控制终端与父进程会话，将标准输出重定向至 `/data/adb/rdpsd/rdpsd.log` 并记录 `/data/adb/rdpsd/rdpsd.pid`（启动前通过 `/proc/<pid>/comm` 核验防重复拉起），App 退出或被系统回收后 `rdpsd` 仍在后台独立常驻。
  - **开机自启开关（`autostart` + `--boot-start`）**：`service.sh` 在 `sys.boot_completed=1` 后执行 `rdpsd --boot-start`；若用户在 App 中关闭了 `autostart`，则直接安静退出不驻留后台；若开启则自动切入 `--daemon` 后台守护。
  - **平滑热重载（`--reload` + `SIGHUP`）**：App 保存配置后调用 `rdpsd --reload`。先做完整 TOML 与快捷键语法校验；若监听地址/端口未变且守护进程在线，向其发送 `SIGHUP` 在线热更新 NLA 凭据、“三大金刚”/旋转快捷键及会话参数（**不断开当前活跃 RDP 连接**）；若此前处于未配密待机态或修改了监听端口，则自动唤醒监听或平滑重启守护进程。
- **Kotlin 伴生设置 App 安全设计**：采用纯 Kotlin + Jetpack Compose（Material 3）编写，纯命令行 Gradle Wrapper 即可编译打包，在纯 Magisk（无内置 WebUI 宿主）、KernelSU 与 APatch 上均提供一致的原生桌面图标与模块卡片入口。App 通过 root shell（`libsu` / `su -c`）调用 `rdpsd` 结构化 CLI（`--status --json`、`--daemon`、`--reload`、`--stop`、`--check-config`、`--fingerprint --json`、`--probe --json`、`--set-password --user <name>`、`--export-cert`）；设置密码**严格通过 `stdin` 管道传入**，内置“一键生成 16 位强随机密码”、**“三大金刚”（返回/主页/多任务）可视化快捷键录制与绑定**、开机自启开关、双指纹复制及 `.rdp`/`.cer` 系统分享导出。
- **`action.sh` 双模兜底**：点击模块卡片 Action 按钮时，若伴生 App 已安装则自动 `am start` 打开图形设置页，同时在控制台打印运行状态、监听 IP/端口与 TLS 双指纹（SHA-256 与 SHA-1）。

## 5. Rust 侧设计

### 5.1 协议栈与安全认证（`rdps-server`）

- 基于 `tokio` + `rustls` + `ironrdp-acceptor` / `ironrdp-server` / `ironrdp-pdu` / `ironrdp-dvc` + `sspi::CredSspServer`，只维护一条标准强认证路径：
  1. **未配置待机与网段白名单**：启动检查 `username` / `nt_hash`，若为空则进入待配置待机态（**不监听 3389 端口**，仅等待 WebUI/CLI 写入凭据后重载监听）。TCP `accept()` 后若配置了 `allowed_cidrs`，首先校验对端源 IP，不在白名单内直接关闭。
  2. **握手限流与超时**：整个 `X.224 + TLS + CredSSP` 握手施加 **10s 总超时**；全局使用 `Semaphore(2)` 限制并发握手数（防并发 TLS 握手打爆 CPU/内存）；按源 IP 维护有界 LRU 失败计数表（上限 256 条，连续失败 5 次封禁 30s，指数退避最高 5 分钟，认证成功清零）。
  3. **X.224 协商**：强制仅接受 `PROTOCOL_HYBRID`（TLS + CredSSP/NLA），拒绝明文 `PROTOCOL_RDP` 及无认证降级。
  4. **TLS 1.2+ 与双指纹**：`rustls`（`ring` 后端，无系统 `libssl.so` 依赖）；首次启动用 `rcgen` 自动生成 RSA 2048 自签证书（`CN=android-rdps`，含 `serverAuth` EKU，有效期 10 年）持久化至 `/data/adb/rdpsd/tls/`，日志/WebUI/`action.sh` 同时输出 **SHA-256 与 SHA-1** 指纹（Windows `mstsc` 证书弹窗默认展示 SHA-1）。
  5. **CredSSP / NLA（NTLMv2）与域前缀兼容**：由 `sspi::CredSspServer` 完成 NTLMv2 握手与 `pubKeyAuth` TLS 公钥通道绑定；匹配用户名时默认剥离 `DOMAIN\` 前缀与 `@domain` 后缀（兼容 Windows 默认附加的机器名/微软账号域）并大小写不敏感比对，使用配置的 `nt_hash` 校验。
  6. **严格认证前置与单客户端抢占**：在 `CredSspServer` 返回 `SEC_E_OK` 之前，**绝不拉起 `rdps-helper`、不创建虚拟屏/输入设备、也不影响当前活跃会话**。认证通过后，若策略为 `preempt`（默认）且已有活跃会话，先向旧会话发优雅取消信号并等待资源释放完毕，再激活新会话；若为 `reject` 则拒绝新连接。
  7. **MCS / GCC / Licensing / Capability / Connection Finalization**：由 `ironrdp-acceptor` 标准状态机完成（含 `Demand Active` → `Confirm Active` → `Synchronize` / `Control` / `Font Map` 完整收尾，以及 `drdynvc` 静态通道绑定）。

```mermaid
flowchart LR
    ACCEPT["TCP accept"] --> CIDR{"allowed_cidrs 校验"}
    CIDR -->|"拒绝"| DROP["关闭连接"]
    CIDR -->|"放行"| LIMIT{"LRU 封禁 & Semaphore(2) & 10s 超时"}
    LIMIT -->|"受限/超时"| DROP
    LIMIT -->|"通过"| X224["X.224 仅接受 PROTOCOL_HYBRID"]
    X224 --> TLS["TLS 1.2+ (自签 RSA 2048)"]
    TLS --> NLA["CredSSP / NTLMv2 (剥离域前缀 + nt_hash)"]
    NLA -->|"失败: LRU 计次退避"| DROP
    NLA -->|"SEC_E_OK"| POLICY{"已有活跃会话?"}
    POLICY -->|"preempt"| PREEMPT["优雅关闭旧会话并释放 helper"]
    POLICY -->|"reject"| DROP
    POLICY -->|"无"| ACTIVE["拉起 rdps-helper 并进入 Active 会话"]
    PREEMPT --> ACTIVE
```

### 5.2 画布几何、无感旋转与 RDPGFX（`rdps-gfx`）

1. **居中几何计算**：
   - 客户端建连时在 `TS_UD_CS_CORE` 声明画布尺寸 `(desktopW, desktopH)`。
   - 服务端向 `helper` 获取 display 0 当前逻辑宽高 `(logicalW, logicalH)` 和硬编对齐步长 `align`（`lcm(encoderAlign, 16)`）。
   - 计算最大缩放尺寸：
     - 目标包围盒 `boxW = min(desktopW, max_long_edge)`、`boxH = min(desktopH, max_long_edge)`；
     - 按 `logicalW / logicalH` 等比内接于 `(boxW, boxH)`，宽高向下取 `align` 的倍数得到 `(W_vid, H_vid)`；
     - 居中偏移 `ox = (desktopW - W_vid) / 2`、`oy = (desktopH - H_vid) / 2`。
   - 示例：
     - PC `1920×1080` 画布 + 手机 `1440×3168`（2.2:1）：竖屏 `W_vid×H_vid = 496×1072` 居中 `(712, 4)`；旋转横屏后 `1920×864` 居中 `(0, 108)`。
     - 自定义 `.rdp`（`desktopwidth:i:496`、`desktopheight:i:1072` 或 `864×1920` 配 `smart sizing:i:1`）：`ox = 0, oy = 0`，全窗口铺满无黑边。

2. **可配置画布模式（`canvas_mode`）与无重叠多 Surface DXVA 直通合成管线**：
   - **`canvas_mode = "client"`（默认，客户端全屏/窗口画布居中）**：采纳客户端请求的 `(desktopW, desktopH)`（如 `2560×1440`），并接入 `MS-RDPEDISP` `DisplayControlMonitorLayout`（客户端拖动调整窗口大小时采用 **280ms 尾部稳定防抖**，拖动期间不销毁重建 `ResetGraphics`/`MediaCodec` 彻底杜绝频繁闪烁；停稳后自动更新视口偏移并同步鼠标坐标，若视频流尺寸未变则直接重放 IDR 零中断刷新）。由于 Windows `mstscax.dll` 的 DXVA H.264 硬解直接渲染至已映射 `Surface` 的 DirectComposition 硬件交换链（不回写 2D `SurfaceToSurface` 位图平面），且单个小于显示器尺寸的已映射 `Surface` 会被拉伸铺满整个显示器，服务端按 `MS-RDPEGFX 3.3.5.15` 采用**无重叠分块多 Surface 直通拓扑**：
     - 将黑边区域切分为最多 4 块互不重叠的边缘 `Surface`（左右竖边 / 上下横边）映射至对应输出坐标并执行一次 `SolidFill(BLACK)`；
     - 将 `(W_vid, H_vid)` 的 `video_surface` **直接映射**至居中输出坐标 `MapSurfaceToOutput(ox, oy)` 并直接投递 `WireToSurface1(AVC420)`，既保留客户端 DXVA 硬件零拷贝直显，又确保 1:1 原始比例绝不拉伸；
   - **`canvas_mode = "device"`（贴合手机原始比例零黑边窗口）**：开启 `MS-RDPEDISP`（`Microsoft::Windows::RDS::DisplayControl`）动态显示控制通道，按手机当前方向与对齐步长通过 `ResetGraphics(W_vid, H_vid)` + `GraphicsResize` 将远程桌面直接调整为手机比例（单层 `video_surface` 1:1 映射于 `(0, 0)`，旋转时无缝动态切换远程桌面宽高）。
   - **独立 EGFX 帧确认窗口**：禁用 `TS_FRAME_ACKNOWLEDGE_CAPABILITYSET`（`SurfaceCommands` 旧能力集中 `mstsc.exe` 固定上报 `1`）对 EGFX 的限流，严格使用 `MS-RDPEGFX` 自身的 `RDPGFX_FRAME_ACKNOWLEDGE_PDU` 队列深度控制多帧并发流水线。
   - **P0 全局强制无感旋转（含桌面竖屏锁突破与退出还原）**：
     1. 收到 `Ctrl+Alt+Shift+R`（或外部全屏视频/游戏触发屏幕旋转）→ `rdps-helper` 同时开启 `IWindowManager.setFixedToUserRotation(DEFAULT_DISPLAY, ENABLED)` 与 `setIgnoreOrientationRequest(true)` 并调用 `freezeDisplayRotation` 在竖屏（`ROTATION_0`）与横屏（`ROTATION_90`）间切换，突破 `Launcher3` 等竖屏锁 App 限制；
     2. 轮询确认 `DisplayInfo` 逻辑宽高切换完成后上报 `DisplayChanged{logicalW, logicalH, rotation}`；
     3. Rust 重算 `(W_vid', H_vid', ox', oy')`，重建 `MediaCodec` + 双层/单层 `RDPGFX Surface` 并请求新 IDR；会话断开时 `finally` 自动还原原系统旋转锁定状态。

3. **GOP 安全背压状态机**：
   - 维护 `in_flight`（已发未收到 `FrameAcknowledge` 的帧数，上限默认 5）与状态 `Streaming` / `WaitingForIdr`。
   - 正常处于 `Streaming`：收到帧即发；若 `in_flight >= max_in_flight` 或下行通道满，立刻切到 `WaitingForIdr`，**静默丢弃后续所有非 IDR 帧**并向 `helper` 发送 `RequestKeyframe`。
   - 处于 `WaitingForIdr`：直到收到带 SPS/PPS 的新 IDR 且 `in_flight < max_in_flight` 才发送并切回 `Streaming`。绝不发送缺参考帧的残缺 P 帧。

```mermaid
stateDiagram-v2
    state "等待关键帧 (WaitingForIdr)" as WaitIDR
    state "正常流式发送 (Streaming)" as Stream

    [*] --> WaitIDR: 会话建立 / 旋转重建
    WaitIDR --> WaitIDR: 收到 P 帧，静默丢弃
    WaitIDR --> Stream: 收到 IDR(带 SPS/PPS) 且未确认帧未满，发送
    Stream --> Stream: 收到帧且未确认帧未满，发送
    Stream --> WaitIDR: 未确认帧达上限或写阻塞，丢弃并 RequestKeyframe
    Stream --> WaitIDR: DisplayChanged 旋转重建
```

### 5.3 输入与光标管理（`rdps-input`）

1. **坐标映射与边界处理**：
   - 收到 FastPath 指针坐标 `(mx, my)`：若落在 `[ox, ox + W_vid) × [oy, oy + H_vid)` 外部（黑边区），移动事件钳制到边缘，点击事件忽略；
   - 有效区内按 `ax = (mx - ox) * logicalW / W_vid`、`ay = (my - oy) * logicalH / H_vid` 换算为 display 0 当前逻辑坐标。

2. **统一 `InputBackend` 抽象**：
   - **主实现 `InputManagerBackend`（经 IPC 发给 `helper`）**：
     - 指针：左键按下/按住拖拽采用 `SOURCE_TOUCHSCREEN`（`TOOL_TYPE_FINGER`，`ACTION_DOWN/MOVE/UP`）100% 兼容桌面翻页、下拉状态栏与全部触控 App；悬停与滚轮采用 `SOURCE_MOUSE`（`ACTION_HOVER_ENTER/MOVE/EXIT` 与 `ACTION_SCROLL`），右键/中键严格遵循 Android 13~16 `InputDispatcher` 校验规范仅在 `ACTION_BUTTON_PRESS/RELEASE` 携带 `actionButton`；
     - 键盘与可配置“三大金刚”快捷键：RDP Set 1 扫描码 → Android `KeyEvent` keycode；内置通用快捷键解析器（`HotkeySet`，支持 `Ctrl`/`Alt`/`Shift`/`Win` 任意组合与 `|` 多别名，如 `shortcut_back = "Esc"`、`shortcut_home = "Win|Ctrl+Alt+H"`、`shortcut_recents = "Menu|Ctrl+Alt+Tab"`、`rotation_shortcut = "Ctrl+Alt+Shift+R"`，设为 `none` 时放行原始按键如 `KEYCODE_ESCAPE`），支持通过 `SIGHUP` / `--reload` 在线热更新；
     - 文本：支持 `FASTPATH_INPUT_EVENT_UNICODE` 注入字符/中文文本。
   - **回退实现 `UinputBackend`（`rdpsd` 直接操作 `/dev/uinput`）**：
     - 创建三类能力：标准 `EV_KEY` 键盘 + `INPUT_PROP_DIRECT` 绝对触控设备（`ABS_X: 0..physW`, `ABS_Y: 0..physH`, `BTN_TOUCH`，旋转时按 `rotation` 将逻辑坐标逆变换回物理竖屏轴向）+ 独立 `EV_REL(REL_WHEEL)` 滚轮设备。
     - 当 `input_backend = auto` 时，先探活 `InputManager.injectInputEvent`（在部分 MIUI/HyperOS 上可能抛 `SecurityException`），失败则自动降级至 `uinput`。

3. **可配置双端光标（`client_cursor` + `android_cursor`）与防粘键**：
   - 支持独立配置客户端本机 0ms 硬件光标（`client_cursor = true|false` → `DefaultPointer` / `HidePointer`）与 Android 屏幕内 SurfaceFlinger GPU 合成原生箭头光标图层（`android_cursor = true|false` → `CursorOverlay` `TYPE_SECURE_SYSTEM_OVERLAY` + `PRIVATE_FLAG_TRUSTED_OVERLAY` + `LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS`，精准锚定于实际注入坐标 `(ax, ay)` 并在按住拖拽时显示触控光环），可通过 `--set-android-cursor` / `--set-client-cursor` + `--reload` 在线热切换。
   - 维护 `pressed_keys: HashSet<Scancode>`；命中服务端快捷键拦截（如 `Ctrl+Alt+Shift+R` / 三大金刚）或会话退出时，立即遍历补发全部 `KEY_UP`，彻底杜绝粘键。

## 6. 关键流程时序

### 6.1 连接建立（NLA + RDPGFX AVC420）

```mermaid
sequenceDiagram
    participant C as mstsc / FreeRDP
    participant S as rdpsd (Rust, root)
    participant H as rdps-helper (Java, UID 2000)

    C->>S: TCP 连接 3389 (allowed_cidrs + 并发限流 + 10s 超时)
    C->>S: X.224 Connection Request (PROTOCOL_HYBRID)
    S-->>C: X.224 Connection Confirm (HYBRID)
    C->>S: TLS 1.2+ ClientHello
    S-->>C: 自签证书 (SHA-256 / SHA-1 指纹核对) & TLS Finished
    C->>S: CredSSP / NTLMv2 认证 (pubKeyAuth + username/nt_hash)
    S-->>C: CredSSP 认证通过 (SEC_E_OK)

    Note over S: 认证通过后再抢占旧会话并按需拉起 helper
    S->>H: 拉起 rdps-helper (降权 shell + PR_SET_PDEATHSIG)
    H-->>S: Unix Socket 连接 (SO_PEERCRED 校验) + DisplayInfo & 对齐步长

    C->>S: MCS Connect Initial (desktopW, desktopH, drdynvc)
    S-->>C: MCS Connect Response + Erect / Attach / Channel Join
    C->>S: ClientInfo PDU
    S-->>C: Licensing(VALID_CLIENT) + Demand Active
    C->>S: Confirm Active + Synchronize / Control / Font List
    S-->>C: Synchronize / Control / Font Map
    S-->>C: FastPath Pointer (DefaultPointer 启用本机 0ms 硬件光标)

    S-->>C: drdynvc Create (DisplayControl + Microsoft::Windows::RDS::Graphics)
    C->>S: RDPGFX CapsAdvertise
    S-->>C: RDPGFX CapsConfirm (AVC420)
    S-->>C: ResetGraphics(desktopW, desktopH) + 无重叠黑边 Surface(SolidFill) + MapSurfaceToOutput(video, ox, oy)
    S->>H: Start(W_vid, H_vid, fps, bitrate)

    loop 持续帧流 (GOP 安全背压)
        H-->>S: H.264 Annex-B AU (首帧 IDR 含 SPS/PPS)
        S-->>C: StartFrame / WireToSurface1(AVC420) / EndFrame
        C->>S: FrameAcknowledge
    end
```

### 6.2 无感旋转时序

```mermaid
sequenceDiagram
    participant C as mstsc / FreeRDP
    participant S as rdpsd (Rust, root)
    participant H as rdps-helper (Java, UID 2000)
    participant A as Android Display / WM

    C->>S: FastPath Key (Ctrl+Alt+Shift+R)
    Note over S: 拦截快捷键并向 Android 补发所有已按修饰键 KEY_UP
    S->>H: Rotate(next)
    H->>A: IWindowManager.freezeRotation / wm user-rotation lock
    A-->>H: DisplayListener 变更回调 (300ms 防抖合并)
    H-->>S: DisplayChanged(newLogicalW, newLogicalH, rotation)

    Note over S: 重算 16 对齐 (W_vid', H_vid', ox', oy'), 更新输入映射, 切 WaitingForIdr
    S->>H: Reconfigure(W_vid', H_vid')
    Note over H: 重建 VirtualDisplay + MediaCodec (重新获取 csd-0)
    S-->>C: ResetGraphics(原 desktopW, 原 desktopH) 清屏
    S-->>C: CreateSurface(newId, W_vid', H_vid') + MapSurfaceToOutput(ox', oy')
    H-->>S: 新 IDR (带 SPS/PPS)
    S-->>C: StartFrame / WireToSurface1(AVC420) / EndFrame
```

## 7. 诊断与测试验证策略

- **`rdpsd --probe`（一键跨 ROM 自检）**：依次检测并报告（支持文本与 `--json` 给 WebUI 消费）：
  1. 当前 Root 环境（Magisk/KSU/APatch）、SELinux 状态、`shell` 降权是否成功；
  2. Display 0 分辨率/DPI/旋转、`DisplayManager` 与 `SurfaceControl` 捕获探测结果；
  3. 可用硬件 H.264 编码器列表、对齐要求与实际成功降级级别；
  4. `InputManager.injectInputEvent` 与 `/dev/uinput` 可用性；
  5. 旋转控制 API 与 `setDisplayPowerMode(OFF)` 支持情况。
- **单元测试**：居中几何与 16 对齐算法、坐标映射与旋转逆变换、GOP 背压状态机、扫描码/导航键映射与粘键释放、NT hash 与限速器、配置解析与脱敏。
- **多端与多 ROM 回归**：
  - Linux 模拟帧源（预置 H.264 测试流）在 PC 上直接跑 `xfreerdp` 与 Windows `mstsc` 协议集成测试；
  - 利用 `x86_64` 构建产物在 **Android Studio Emulator（API 30 / 33 / 35 / 36）** 跑多版本 API 捕获/编码/输入冒烟测试；
  - 真机验证（Tier 1 优先一加 8 Pro，后续多 ROM 社区/实机覆盖）并记录 1080p@30 帧率、延迟、内存与背压指标。

## 8. 里程碑

- **M0 多 ROM 探测与真机可行性（已完成）**：产出最小 `rdps-helper` 原型 + `rdpsd --probe`，在多版本 Android 模拟器（API 33 / API 36，SELinux Enforcing）上验证：`shell` 降权、双路径捕获（`SurfaceControl` & `DisplayManager`）、MediaCodec 渐进降级编码、`InputManager` 绝对鼠标注入与 `uinput` 回退。
- **M1 协议地基（基于 `ironrdp-*` + `sspi`，已完成）**：完成 TLS 1.2+（RSA 2048 自签 + 双指纹）+ NLA/CredSSP（NTLMv2 + 域前缀剥离）、MCS/GCC/Finalization、FastPath 输入、守护进程生命周期（`--daemon`/`--boot-start`/`--reload`/`--stop`/`--status`）与自定义“三大金刚”导航快捷键绑定。
- **M2 高性能 GPU 直写视频（已完成）**：打通 `drdynvc` + `ironrdp-egfx`（`RDPGFX V10.7 AVC420` + ZGFX 分片封装）+ `SurfaceFlinger -> MediaCodec.createInputSurface()` GPU 零拷贝直写 H.264 管线 + 16px 对齐居中视口映射 + GOP 安全背压与丢帧自动 `request_keyframe` + 无缝横竖屏旋转（`Ctrl+Alt+Shift+R`）+ 非 EGFX 客户端自动 RGBA 回退；已在 Android 13 与 Android 16 实测通过。
- **M3 交互完善、Kotlin 伴生设置 App 与模块服务化（已完成）**：完成屏幕物理息屏控制（`setDisplayPowerMode`）、Unicode 文本输入、`/dev/uinput` 兜底输入后端实装、**Kotlin + Jetpack Compose 伴生配置 App（`rdps-manager.apk`）**、通用 Root 模块（`customize.sh`/`service.sh`/`action.sh`/`uninstall.sh`）打包 `android-rdps-module.zip` 与 `.rdp`/`.cer` 导出。
- **M4 演进（可选 P2）**：**Mode 2 独立 PC 分辨率虚拟桌面模式（`display_mode = "desktop"`）**、动态窗口自适应（`MS-RDPEDISP`）、自适应码率、多指触摸（`MS-RDPEI`）、音频/剪贴板。

## 9. 风险与缓解

| 风险 | 影响 | 缓解 |
|---|---|---|
| `mstsc` 对 AVC420 H.264 码流格式/SPS 标志敏感 | 无法硬解或花屏 | 强制 16 像素对齐、禁 B 帧、手动拼 SPS/PPS、M2 早期直接上真实 Win10/11 `mstsc` 实测（go/no-go） |
| `ironrdp-*` / `sspi` 交叉编译 Android 细节差异 | 构建受阻 | M1 启动即配置 `cargo-ndk` / `aarch64-linux-android` CI 验证，只选用纯 Rust feature（禁用 OpenH264/C 绑定） |
| 部分 OEM ROM（MIUI/HyperOS/ColorOS）魔改隐藏 API 或拦 `injectInputEvent` | 捕获或输入失败 | 双捕获路径 + 双输入后端（`InputManager` ↔ `uinput`）自动降级 + `rdpsd --probe` 快速定位并补齐签名表 |
| 不同 SoC（高通/MTK/Exynos）MediaCodec 参数兼容差异 | 编码器初始化失败 | 渐进降级配置 + 候选硬件编码器轮询 + 强制 16 对齐 |
| `shell` 降权在个别 Magisk/KSU 策略下无法访问 socket 或服务 | helper 启动失败 | `helper_uid = auto` 自动回退 `root`，并在 `--probe` 中明确提示 |
| 物理面板拆线设备内核 HWC 拒绝启动 SurfaceFlinger | 无法出帧 | 需求与文档明确区分“息屏/屏坏”与“拆面板”，列为硬件前提并由 `--probe` 探测反馈 |
| WebUI 后端命令存在命令注入风险 | 提权安全隐患 | WebUI 仅调用 `rdpsd` 固定 CLI 子命令与严格参数校验，密码仅走 `stdin` 管道，不拼接自由 shell 字符串 |
| 企业域控 Windows 策略禁用出站 NTLM（`RestrictNTLM`） | 无法用 NTLMv2 连接非域手机 | 列为已知企业策略边界；个人 Win10/11 与 FreeRDP 无影响，文档明确说明 |

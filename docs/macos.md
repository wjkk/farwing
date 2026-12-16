# Farwing macOS 客户端指南

Farwing 的 macOS 客户端采用与 Windows 端同源的协议栈与原生系统多媒体管线，同时支持 **被控端（Host）** 与 **主控端（Viewer / Controller）**，可与 Windows 客户端、Farwing Server 以及浏览器端互通。

## 架构概览

| 模块 | macOS 原生实现 | 说明 |
| --- | --- | --- |
| 屏幕与桌面音频采集 | `ScreenCaptureKit` (`SCStream`) | 零拷贝 NV12 `CVPixelBuffer` 视频 + 48 kHz 立体声桌面音频 |
| 硬件视频编码 | `VideoToolbox` (`VTCompressionSession`) | 硬件 H.264 / HEVC（低延迟实时配置 + 动态码率 + IDR 强制关键帧） |
| 硬件视频解码 | `VideoToolbox` (`VTDecompressionSession`) | Annex-B H.264 / HEVC -> IOSurface NV12 `CVPixelBuffer`，分辨率/参数集切换自动重建 |
| 视频渲染与 HUD | `Metal` (`CAMetalLayer` + `CVMetalTextureCache`) + `egui` | NV12 Y/CbCr 零拷贝 BT.709 Shader 渲染 + 同渲染通道叠绘状态栏 |
| 远程输入注入 | `CoreGraphics` (`CGEventPost` / `kCGHIDEventTap`) | 鼠标移动、点击、滚轮、HID 键码与修饰键、Consumer 媒体键 |
| 剪贴板同步 | `NSPasteboard` | 接入 Farwing `CLIPBOARD v2`（`CF_UNICODETEXT` UTF-16LE 双向转换） |
| 凭据与设备密钥 | 本机安全保险库（`0700/0600`） | 按 `--profile` 隔离存储在 `~/Library/Application Support/Farwing/vault/`，避免 ad-hoc 重编触发钥匙串弹窗 |
| 后台常驻服务 | `launchd` Per-User LaunchAgent | `~/Library/LaunchAgents/io.farwing.host.plist`（Aqua GUI 会话 + `Interactive` 进程优先级） |

## 系统与构建要求

- **运行环境**：macOS 13.0 (Ventura) 及以上（Apple Silicon 与 Intel 均可；Apple Silicon 上硬件编解码由 Apple Media Engine 加速）。
- **构建依赖**：
  - Xcode Command Line Tools（提供 `clang++`、Apple SDK、`codesign`、`sips`、`iconutil`、`hdiutil`、`plutil`）
  - Rust stable 工具链（`edition = "2024"`）

```sh
# 调试构建与硬件自检
cargo build --bin Farwing
./target/debug/Farwing probe

# 单元测试（包含 VideoToolbox 编解码回环、HID 键位映射、launchd plist 校验）
cargo test --lib

# 自动化回归测试（完整用例规范见 docs/acceptance-test-plan.md）
./scripts/regression.sh --mode quick
./scripts/regression.sh --mode full
```

## 命令行用法

所有命令均支持全局 `--profile <NAME>` 参数，用于隔离不同测试或生产环境的设备身份、配置与 Keychain 凭据。

### 1. 环境自检与设备身份

```sh
Farwing probe                      # 检查硬件信息、显示器、TCC 权限、NetEq 与 VideoToolbox H.264/H.265 编解码
Farwing id                         # 查看本机设备 ID、Ed25519 公钥与信任命令
Farwing lan --seconds 3            # 发现局域网内的 Farwing 被控端
```

### 2. 连接 Farwing Server（可选）

```sh
Farwing server probe farwing.example.com:8443
Farwing server set farwing.example.com:8443 --pin <SHA-256 指纹>
Farwing login --username alice
Farwing devices
```

### 3. 作为 macOS 被控端运行（Host）

```sh
# 无服务器纯直连模式，启动时自动允许被控
Farwing host --serverless --allow

# 指定直连 TLS 端口，并触发 macOS 权限弹窗
Farwing host --serverless --allow --port 28890 --request-tcc

# 管理直连信任列表（主控端可凭 Ed25519 公钥免人工确认直连）
Farwing trusted add <DEVICE_ID> --key <PUBLIC_KEY> --name "My-Win-PC"
Farwing trusted list
Farwing trusted remove <DEVICE_ID>
```

### 4. 作为 macOS 主控端连接（Viewer）

```sh
# 局域网 / Tailscale / 公网地址直连（自动走 DTLS-SRTP WebRTC + VideoToolbox 硬解 + Metal 零拷贝渲染）
Farwing connect --direct 192.168.1.10:28890
Farwing connect --direct 192.168.1.10:28890 --code 123456
Farwing connect --direct 192.168.1.10:28890 --ask

# 通过已登录的 Farwing Server 按设备 ID 或别名连接
Farwing connect <DEVICE_ID_OR_ALIAS>
```

快捷键：
- 窗口顶部状态栏显示当前传输链路、编码格式、分辨率、硬件解码状态与实时帧率；
- 支持 `Ctrl+Cmd+F` 或双击标题栏全屏，拖动窗口自动按比例 letterbox/pillarbox 映射远端坐标。

### 5. 后台常驻被控服务（launchd LaunchAgent）

由于 macOS 的 ScreenCaptureKit、CGEvent 注入与 TCC 授权均绑定在当前登录用户的 **Aqua GUI 会话**（`gui/<uid>`），Farwing 使用每用户 LaunchAgent（而非 root LaunchDaemon）提供开机/登录后台驻留：

```sh
# 安装并启动（默认使用当前可执行文件；生产环境请先安装 Farwing.app 再执行）
/Applications/Farwing.app/Contents/MacOS/Farwing service install --serverless

# 查看状态、启动、停止、卸载
/Applications/Farwing.app/Contents/MacOS/Farwing service status
/Applications/Farwing.app/Contents/MacOS/Farwing service stop
/Applications/Farwing.app/Contents/MacOS/Farwing service start
/Applications/Farwing.app/Contents/MacOS/Farwing service uninstall
```

Plist 位置：`~/Library/LaunchAgents/io.farwing.host.plist`（非默认 profile 为 `io.farwing.host.<profile>.plist`）；日志位于 `~/Library/Logs/Farwing/`。

## 打包 `.app` 与 `.dmg`（及 Keychain 签名说明）

仓库内置了一键打包脚本 [`packaging/macos/package.sh`](../packaging/macos/package.sh)：

```sh
# 快速优化构建 + 组装 Farwing.app + 代码签名 + 生成 .dmg 与 .sha256
./packaging/macos/package.sh --profile fast

# 正式发布构建（使用 Cargo release profile）
./packaging/macos/package.sh --profile release
```

输出产物位于 `target/dist/`：
- `target/dist/Farwing.app`
- `target/dist/Farwing-v<version>-macos-<arch>.dmg`
- `target/dist/Farwing-v<version>-macos-<arch>.dmg.sha256`

### 避免重新编译后反复弹出 Keychain / TCC 授权框

未签名或 ad-hoc 签名（`--sign -`）的二进制文件每次重新编译都会改变代码哈希，导致 macOS 钥匙串（Keychain ACL）和隐私权限（录屏/辅助功能）将其视为新程序并再次弹窗。

自部署或长期开发时，建议在「钥匙串访问」中创建一个本地代码签名证书（或使用 Apple Developer ID Application 证书），然后通过环境变量签名：

```sh
export FARWING_CODESIGN_IDENTITY="Apple Development: Your Name (TEAMID)"
./packaging/macos/package.sh --profile fast
```

## macOS 权限（TCC）说明

作为被控端使用时，请在「**系统设置 → 隐私与安全性**」中为 `Farwing.app`（或在终端直接运行时为对应终端应用）授予：
1. **录屏与系统录音（Screen & System Audio Recording）**：用于 ScreenCaptureKit 采集画面与桌面音频。
2. **辅助功能（Accessibility）**：用于 CGEvent 注入远端键鼠事件。
3. **本地网络（Local Network，macOS 15+）**：用于局域网 UDP 发现与直连。

若仅作为主控端（`Farwing connect`）连接其他电脑，则不需要录屏或辅助功能权限。

## 与 Windows 端的功能对齐状态

| 能力 | 状态 | 备注 |
| --- | --- | --- |
| 账号登录 / 设备列表 / 局域网发现 / 直连信任 | 已支持 | 与 Windows / Server 协议完全一致 |
| 被控端视频采集 + 硬件 H.264/HEVC 编码 | 已支持 | ScreenCaptureKit + VideoToolbox |
| 被控端桌面音频采集 + Opus 串流 | 已支持 | ScreenCaptureKit 48 kHz Loopback |
| 被控端远程键鼠输入 + 剪贴板 + 文件传输 | 已支持 | CGEvent + NSPasteboard + FileTransfer |
| 主控端窗口 + 硬件 H.264/HEVC 解码 + 零拷贝渲染 | 已支持 | VideoToolbox + Metal + egui HUD |
| 后台开机驻留服务 | 已支持 | `Farwing service` (`launchd` LaunchAgent) |
| `.app` / `.dmg` 安装包 | 已支持 | `packaging/macos/package.sh` |
| 原生图形主界面（双击启动） | 已支持 | 远程连接 / 本机被控 / 后台服务 / 服务器与硬件自检（`Farwing.app` 默认入口或 `Farwing gui`） |
| 虚拟显示器 / 虚拟音频设备 | 后续规划 | 当前使用实体显示器与 ScreenCaptureKit 桌面音频 |

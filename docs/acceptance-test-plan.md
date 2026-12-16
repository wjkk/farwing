# Farwing 版本验收与自动回归测试用例规范

> 适用范围：Farwing `feat/macos-support` 长期演进分支（macOS 全功能主控/被控 + Windows 自定义补丁 + 每次同步上游 `origin/next` 后的大版本回归）。
>
> 配套自动执行脚本：[`scripts/regression.sh`](../scripts/regression.sh)

---

## 1. 测试分层与发布准出门槛

为了在每次**大版本更新 / 同步上游 `origin/next` / 发布前**都能快速、客观、可重复地完成回归，本规范将验收用例划分为 5 个层级（**L0–L4**）：

| 层级 | 名称 | 执行方式 | 覆盖目标 | 大版本准出门槛 |
| --- | --- | --- | --- | --- |
| **L0** | 构建、静态门禁、自定义补丁不变量与打包校验 | 全自动（`regression.sh`） | macOS Release 0-warning、Feature 矩阵、Windows `xwin` 交叉检查、上游合并防回退不变量、`.app`/`.dmg` 签名与版本一致性 | **100% PASS（0 失败）** |
| **L1** | 全仓库单元与协议/核心/服务端集成测试 | 全自动（`regression.sh`） | `farwing`、`farwing-protocol`、`farwing-client-core`、`farwing-net`、`farwing-rtc-wire`、`farwing-server` | **100% PASS（0 失败，0 弱断言）** |
| **L2** | 本机真机 CLI、硬件编解码与后台服务生命周期 | 全自动（`regression.sh`，隔离 `--profile`） | `--version`、`probe`（VideoToolbox/NetEq/Display）、`id` + `0600` 保险库、`trusted` CRUD 与负向安全校验、`host` 监听与退出、`launchd` 安装/卸载、`.app` Finder 参数容错、可选本机回环串流 | **全部必跑项 100% PASS** |
| **L3** | 跨平台实机联调自动回归（macOS ↔ Windows/Server） | 参数化自动（`regression.sh --remote-direct ...`） | 公网/局域网直连 Windows 宿主（含无 GPU 云主机）、实时帧率/解码/渲染/丢包强断言、跨版本互通、可选 Server 兼容性探测 | **核心直连流 100% PASS** |
| **L4** | 人工交互、GUI、多端硬件与安全专项验收 | 人工抽检 / 发布前全检 | 控制中心 GUI 5 页签、托盘、HUD 抽屉、键鼠/锁屏解锁/SAS、音频/虚拟声卡、文件/剪贴板/端口、批注/白板、10-bit/4:4:4/HDR、断网重连、安全边界 | **P0/P1 项 100% PASS** |

### 1.1 常用自动回归命令

```bash
# 1. 日常开发 / 小改动快速回归（L0 基础不变量 + L1 核心 crates + L2 本机 CLI/硬件/服务）
./scripts/regression.sh --mode quick

# 2. 大版本更新 / 同步上游后完整自动回归（含 Release 0-warning、Feature 矩阵、Windows xwin、Server 集成测试、.app/.dmg 打包验收）
./scripts/regression.sh --mode full

# 3. 完整自动回归 + 实机跨平台公网 Windows 直连拉流回归（L0 + L1 + L2 + L3）
./scripts/regression.sh --mode full --remote-direct 154.40.43.66:28890

# 4. 启用本机 macOS Host ↔ Viewer 回环串流（需当前终端已授予 macOS 录屏权限）
./scripts/regression.sh --mode quick --with-loopback
```

每次运行结束后，脚本会自动在 `target/regression/report-v<version>-<timestamp>.md` 生成带耗时、用例编号、通过计数与失败日志摘要的 Markdown 验收报告，并严格以退出码 `0`（全通过）或非 `0`（存在失败）收尾。

---

## 2. L0 — 构建、静态门禁、自定义补丁不变量与打包校验（全自动）

| 用例编号 | 级别 | 检查项 | 自动命令 / 校验逻辑 | 严格通过标准 |
| --- | --- | --- | --- | --- |
| **TC-L0-01** | P0 | `crates/client-core` 无 `unsafe` 且自定义最小补丁保留 | 检查 `crates/client-core/src/lib.rs` 存在 `#![forbid(unsafe_code)]`；`media/encoding/mod.rs` & `plan.rs` 保留 `Backend::VideoToolbox`；`protocol/host_event.rs` 保留 `SESSION_LOCKED`；`session/signal/failure.rs` 保留 `MEDIA_FAILED` 透传 | 全部符号精确命中，防止同步上游时静默丢失自定义能力 |
| **TC-L0-02** | P0 | Windows 无 GPU 回退与 macOS 锁屏/签名不变量 | 检查 `src/platform/windows/capture.rs` 保留 `D3D_DRIVER_TYPE_WARP` 回退；`src/platform/macos/unlock.rs` 保留 `0x0007_0000` HID 键盘页；`packaging/macos/package.sh` 中 ad-hoc 签名分支（`SIGN_IDENTITY == "-"`）**不传** `--entitlements` | 全部不变量成立；避免重现 `0x887A0004` 无 GPU 崩溃、锁屏无法输入密码、以及 AMFI SIGKILL |
| **TC-L0-03** | P0 | macOS Release 构建与 `src/platform/macos/` 零警告门禁 | `cargo check --release --locked`（捕获编译 stderr） | 退出码 `0`，且 stderr 中**不得出现**任何指向 `src/platform/macos/` 的 `warning:` |
| **TC-L0-04** | P1 | Cargo Feature 矩阵编译回归 | 依次 `cargo check --locked --no-default-features --features <f>`（`host`、`controller`、`desktop`） | 3 个组合均退出码 `0`，防止条件编译门控被破坏 |
| **TC-L0-05** | P0 | Windows `x86_64-pc-windows-msvc` 交叉编译检查 | `CL="/clang:-msse4.1" cargo xwin check --target x86_64-pc-windows-msvc --locked` | 退出码 `0`，确保 macOS 改动与上游合并对 Windows 零编译回归 |
| **TC-L0-06** | P0 | macOS `.app` 与 `.dmg` 一键打包、签名与镜像校验 | `./packaging/macos/package.sh --profile release` | 退出码 `0`；生成 `Farwing.app`、`Farwing-v<ver>-macos-<arch>.dmg` 及 `.sha256`；`plutil -lint`、`codesign --verify --deep --strict`、`hdiutil verify`、`shasum -a 256 -c` 全部通过 |
| **TC-L0-07** | P0 | 版本号全链路一致性核对 | 比对 `Cargo.toml`、`Farwing.app/Contents/Info.plist`（`CFBundleShortVersionString` & `CFBundleVersion`）、`Farwing.app/Contents/MacOS/Farwing --version` | 三处版本号完全一致（如 `0.2.1`） |

---

## 3. L1 — 全仓库单元与集成测试回归（全自动）

| 用例编号 | 级别 | 测试套件 | 执行命令 | 严格通过标准 |
| --- | --- | --- | --- | --- |
| **TC-L1-01** | P0 | Root `farwing` 单元测试（macOS Phase 1–9 + 共享模块） | `cargo test --lib --locked -- --test-threads=8` | 退出码 `0`，`failed == 0`，通过用例数 `>= 140`（覆盖 VideoToolbox、Metal、输入映射、锁屏解锁 `0x0007` 与中性态确认、控制权竞态、剪贴板、文件传输、端口转发、批注、WoL、LaunchAgent、0600 保险库、诊断脱敏） |
| **TC-L1-02** | P0 | `farwing-protocol` 协议与加密单元测试 | `cargo test -p farwing-protocol --locked` | 退出码 `0`，`failed == 0`，通过用例数 `>= 17`（Ed25519、DeviceId、直连鉴权、Peer/Realtime/Chat/Wallpaper） |
| **TC-L1-03** | P0 | `farwing-client-core` 跨平台核心全特性单测 | `cargo test --manifest-path crates/client-core/Cargo.toml -p farwing-client-core --all-features --lib --locked --target-dir target` | 退出码 `0`，`failed == 0`，通过用例数 `>= 175`（服务端兼容性检查、编码策略、主机事件、信令错误、参与者光标、文件/剪贴板/端口状态机） |
| **TC-L1-04** | P0 | `farwing-net` 传输/NAT/FEC/拥塞/RTC 单测 | `cargo test --manifest-path crates/net/Cargo.toml --target-dir target --locked` | 退出码 `0`，`failed == 0`，通过用例数 `>= 90`（NAT 探测、STUN、UPnP/NAT-PMP、RS-FEC、拥塞控制、弱网恢复） |
| **TC-L1-05** | P1 | `farwing-rtc-wire` 线协议单测 | `cargo test -p farwing-rtc-wire --locked` | 退出码 `0`，`failed == 0`，通过用例数 `>= 1` |
| **TC-L1-06** | P1 | `farwing-server` 单元测试与 17 个端到端集成测试 | `cargo test --manifest-path server/Cargo.toml --target-dir target --locked -- --test-threads=4` | 退出码 `0`，`failed == 0`，通过用例数 `>= 180`（含 `api`、`realtime`、`friends`、`sfu`、`turn`、`nat_discovery`、`power`、`records`、`egress`、`edge`、`web` 等） |

---

## 4. L2 — 本机真机 CLI、硬件管线与服务生命周期验收（全自动）

所有 L2 用例均强制使用临时隔离配置档 `--profile reg-<role>-<pid>`，并在脚本 `trap cleanup EXIT` 中彻底清理配置目录与测试 plist，**绝不污染用户默认生产配置或已安装的 LaunchAgent**。

| 用例编号 | 级别 | 用例名称 | 执行步骤 | 严格通过标准 |
| --- | --- | --- | --- | --- |
| **TC-L2-01** | P0 | 二进制版本输出校验 | 运行 `Farwing --version` | 退出码 `0`，输出包含 `Cargo.toml` 中的精确版本号 |
| **TC-L2-02** | P0 | 硬件与多媒体管线自检（`probe`） | 运行 `Farwing --profile <p> probe` | 退出码 `0`；输出必须同时满足：`host` / `os` / `cpu` / `display` 非空；`neteq_ok  : output_samples=` 存在；`vt_h264` 含 `hw=true keyframe=true` 且 `parsed=true dec_720p=true`；`vt_h265` 含 `hw=true keyframe=true` 且 `parsed=true dec_720p=true` |
| **TC-L2-03** | P0 | 隔离身份幂等性与 `0700/0600` 安全保险库校验 | 连续两次运行 `Farwing --profile <p> id`，并检查 `~/Library/Application Support/Farwing/profiles/<p>/vault` 权限 | 两次输出的设备 ID 与 Ed25519 公钥完全一致且非空；`vault` 目录权限精确为 `700`，内部 `.bin` 文件权限全部精确为 `600`（无 group/other 权限泄露） |
| **TC-L2-04** | P0 | 直连信任列表 CRUD 与密钥校验负向测试 | 1) 用**不匹配的** `device_id` + `public_key` 执行 `trusted add`；2) 用合法 `id`/`key` 执行 `trusted add --grant view,control`；3) `trusted list`；4) `trusted remove`；5) 再次 `trusted list` | 1) 负向用例**必须返回非 0 退出码**且拒绝写入；2) 合法添加返回 `0`；3) 列表包含目标 `device_id` 与 `view,control`；4) 移除返回 `0`；5) 再次列表不再包含该设备 |
| **TC-L2-05** | P0 | macOS Host 无服务器直连启动、端口监听与优雅退出 | 在隔离 profile 下运行 `Farwing --profile <p> host --serverless --allow --port <随机端口> --seconds 6` | 1) 5 秒内 `127.0.0.1:<随机端口>` TCP 探测连通；2) stdout 包含 `编码能力已就绪` 且含 `VideoToolbox`；3) 到时自动优雅退出（退出码 `0`），日志无 `panicked at` |
| **TC-L2-06** | P0 | `launchd` LaunchAgent 安装/校验/卸载生命周期 | 在隔离 profile 下依次执行：`service install --serverless --no-start` → `plutil -lint <plist>` → `service status` → `service uninstall` → `service status` | 1) 安装后生成 `io.farwing.host.<p>.plist` 且 `plutil -lint` 通过；2) plist 含 `FARWING_PROFILE` 与 `--serverless`；3) `status` 显示 `installed : true`；4) 卸载后 plist 被删除且 `status` 显示 `installed : false` |
| **TC-L2-07** | P1 | 本机 macOS Host ↔ Viewer 回环 P2P 串流冒烟（`--with-loopback`） | 检查 `probe` 中 `screen_recording=true`（若为 `false` 则显式标记 `SKIP`）。双隔离 profile：将 `ctrl` 公钥写入 `host` 信任列表 → 启动 `host --serverless --allow --port <P> --seconds 20` → 启动 `connect --direct 127.0.0.1:<P>` 持续 10 秒 | 捕获 `RUST_LOG="info,farwing::transport::rtc::statistics=debug"` 日志：存在 `media pipeline snapshot`、`actual_frames > 0`、`receive_fps > 0`、`decode_fps > 0`、`render_fps > 0`、无 `panicked at` |
| **TC-L2-08** | P0 | 打包产物 `Farwing.app` 二进制与 Finder `-psn_` 参数容错 | 仅 `--mode full`：执行 `Farwing.app/Contents/MacOS/Farwing --version`、`Farwing.app/Contents/MacOS/Farwing -psn_0_123456 --version` 与 `probe` | `-psn_` 启动参数不导致 clap 解析报错，版本号与 `probe` 硬件编解码断言全部通过 |

---

## 5. L3 — 跨平台实机联调自动回归（参数化自动）

通过 `--remote-direct <HOST:PORT>`（如 `154.40.43.66:28890`）与可选 `--remote-code <CODE>`、`--server-url <URL>` 触发。

| 用例编号 | 级别 | 用例名称 | 执行方式与日志级别 | 严格通过标准 |
| --- | --- | --- | --- | --- |
| **TC-L3-01** | P0 | 公网/局域网直连 Windows 宿主实流回归 | 先检测 TCP 连通性，再以 `RUST_LOG="info,farwing::transport::rtc::statistics=debug"` 运行 `Farwing connect --direct <HOST:PORT>` 持续 12 秒（可配 `--remote-seconds`）后发送 `SIGTERM` | 1) 日志出现 `media pipeline snapshot`；2) `actual_frames > 0`；3) `receive_fps > 0`、`decode_fps > 0`、`render_fps > 0`；4) `loss_percent < 5.0`；5) 零 `panicked at`、零 `VideoToolbox decode error` 崩溃、零 `0x887A0004` 远端采集错误 |
| **TC-L3-02** | P0 | 跨版本协议兼容回归 | 用新版本 macOS 客户端连接旧版/同版 Windows 宿主（如 `0.2.x` → `0.1.11` 或 `0.2.x`） | 正常完成直连握手与特性协商，不因协议字段新增导致断连或黑屏 |
| **TC-L3-03** | P1 | Farwing Server 兼容性探测（可选 `--server-url`） | 执行 `Farwing server probe <URL>` | 返回有效 SHA-256 证书指纹与协议版本范围 `v..=v`；无 panic |

---

## 6. L4 — 人工交互、GUI、多端硬件与安全专项验收矩阵

以下用例涉及真实窗口视觉渲染、系统交互授权、多显示器/HDR 物理硬件或 Windows 驱动状态，在每次**大版本发布前**按表逐项打勾验收（建议优先覆盖全部 **P0** 项）。

### 6.1 控制中心 GUI、系统托盘与安装体验

| 用例编号 | 级别 | 场景与操作步骤 | 验收标准 |
| --- | --- | --- | --- |
| **TC-L4-01** | P0 | 双击 `/Applications/Farwing.app` 启动 | 直接弹出 macOS 原生控制中心主窗口（5 页签：远程连接 / 本机被控 / 后台服务 / 设备与记录 / 设置与诊断），无终端黑框，中文字体渲染清晰无方块乱码 |
| **TC-L4-02** | P0 | 升级替换 `/Applications/Farwing.app` 后重启 | 使用本地 `0600` 保险库，**不弹出**反复要求输入 macOS 钥匙串密码的弹窗；本机设备 ID 与已保存信任设备、最近连接记录保持不变 |
| **TC-L4-03** | P1 | 菜单栏托盘（`NSStatusItem`）交互 | 顶部菜单栏显示 `FW` 图标；点击可打开/前置控制中心、查看被控开关状态、退出应用 |
| **TC-L4-04** | P1 | 设置页中英文实时切换（i18n） | 在「设置」页切换中文/English，控制中心与新开观看窗口文案立即生效，重启后保持配置 |

### 6.2 观看窗口 HUD、画质、多屏与小窗

| 用例编号 | 级别 | 场景与操作步骤 | 验收标准 |
| --- | --- | --- | --- |
| **TC-L4-05** | P0 | 分辨率、DPI 与画质档位切换 | 在观看窗口「显示/画质」抽屉切换远端分辨率/缩放/FollowLocal 及画质档位，画面清晰无花屏，窗口比例自适应且鼠标落点与画面 1:1 对齐 |
| **TC-L4-06** | P0 | 空闲状态 CPU 占用回归 | 远端桌面静止 30 秒，在活动监视器查看 `Farwing` CPU 占用 | 画面无变化时不再高频空重绘，空闲 CPU 明显回落（不持续满载单核） |
| **TC-L4-07** | P1 | 多显示器切换与独立副窗（Popout） | 连接多屏宿主时，HUD 可切换主/副屏，并可弹出第二块屏幕独立观看窗口，关闭副窗不影响主窗 |
| **TC-L4-08** | P1 | `480×300` 置顶小窗（Mini Mode） | 切换小窗模式：窗口缩至置顶迷你窗，键鼠控制自动释放防止误触；退出小窗恢复原尺寸与位置 |
| **TC-L4-09** | P1 | 性能监控浮层（Performance HUD） | 开启性能浮层，实时显示编解码器、分辨率、FPS、解码耗时、RTT 与丢包率，数据动态刷新无遮挡重叠 |

### 6.3 键鼠控制、指针可见性、Windows 锁屏自动解锁与 SAS

| 用例编号 | 级别 | 场景与操作步骤 | 验收标准 |
| --- | --- | --- | --- |
| **TC-L4-10** | P0 | 正常桌面键鼠操作与 `Cmd↔Ctrl` 映射 | 左/右/中键点击、拖拽、滚轮、快捷键复制粘贴（`Cmd+C`/`Cmd+V` 映射 `Ctrl+C`/`Ctrl+V`）全部正常，切出窗口或松开按键后**无粘键** |
| **TC-L4-11** | P0 | 远端光标形状同步与所有者指针点击圈（v0.2.1） | 悬停文本/链接/缩放边框时光标形状同步变化；开启「向其他人显示我的指针」时，本端窗口与被控端均可见带昵称标签及左蓝/右橙点击圈，静止约 5 秒淡出 |
| **TC-L4-12** | P0 | Windows 锁屏态识别、`Ctrl+Alt+Del`（SAS）与一键/自动解锁 | 远端 Windows 处于锁屏界面（触发 `SESSION_LOCKED`）：1) 点击「Ctrl+Alt+Del」成功唤醒密码框，不再出现「键鼠控制未开启或按键未松开」；2) 点击「一键解锁」或启用自动解锁，使用 `0x0007` HID 键码正确输入保存的锁屏密码并进入桌面；3) 解锁后收到 `SESSION_UNLOCKED` 不重复触发 |
| **TC-L4-13** | P0 | 控制权获取与切换无竞态 | 连接建立后自动/手动开启键鼠控制立即生效；开关「仅观看」与「键鼠控制」多次切换不卡死 |

### 6.4 音频、麦克风与 Windows 虚拟声卡（方案 2）

| 用例编号 | 级别 | 场景与操作步骤 | 验收标准 |
| --- | --- | --- | --- |
| **TC-L4-14** | P0 | 远端桌面声音播放与音频抽屉控制 | 远端（macOS 宿主或已装虚拟声卡/声卡的 Windows 宿主）播放音视频：macOS 主控端清晰听到声音且音画同步；音频抽屉调节音量、静音、切换本机输出设备、音频画质与电平表均实时生效 |
| **TC-L4-15** | P1 | 麦克风透传（macOS 主控 → 远端） | 在音频抽屉开启麦克风说话，远端录音设备能清晰录到声音且无明显爆音/回声啸叫 |
| **TC-L4-16** | P1 | 无声卡云主机 Windows 方案 2 驱动验收 | 在开启 `bcdedit /set testsigning on` 并安装 `drivers/audio`（`ROOT\FARWING_AUDIO`）的 Windows 服务器上，系统默认播放设备切为 Farwing 虚拟音频后，macOS 主控端听到声音且音频诊断显示正常活跃流 |

### 6.5 文件传输、富剪贴板与端口转发

| 用例编号 | 级别 | 场景与操作步骤 | 验收标准 |
| --- | --- | --- | --- |
| **TC-L4-17** | P0 | 文件传输双栏抽屉上传/下载 + Finder 拖拽上传 | 在文件传输抽屉完成文件上传、下载、新建目录、进度显示与取消；直接从 Finder 拖拽文件到观看窗口自动触发上传，校验传输后文件 SHA-256 一致 |
| **TC-L4-18** | P0 | 富剪贴板双向同步（文本 / 图片 / 文件） | 1) 中英文文本双向复制粘贴；2) 截图图片在 macOS（PNG）与 Windows（`CF_DIB`/`CF_DIBV5`）之间双向粘贴图像完整不倒置不偏色；3) 文件列表剪贴板查看与手动拉取正常 |
| **TC-L4-19** | P1 | TCP / UDP 端口转发抽屉 | 新增本地端口 → 远端端口映射规则（如转发远端 HTTP/SSH 服务），本地访问映射端口连通；删除规则或断开会话后本地监听端口立即释放 |

### 6.6 屏幕批注、高色深 HDR 与 macOS Host 原生深度（Phase 7 & 9）

| 用例编号 | 级别 | 场景与操作步骤 | 验收标准 |
| --- | --- | --- | --- |
| **TC-L4-20** | P1 | 屏幕批注与白板（含 macOS Host 透明点击穿透层） | 主控端在批注抽屉绘制多笔线条/箭头/文字、撤销、重做、清空；若被控端为 macOS，被控端屏幕叠加透明点击穿透 `NSWindow` 同步显示笔迹，且不影响被控端底层窗口点击操作，断开后批注层自动清除 |
| **TC-L4-21** | P1 | 10-bit / 4:4:4 与 Metal EDR HDR 渲染 | 开启 10-bit/4:4:4 或连接 HDR 宿主时，Metal 自动切至 `RGBA16Float` / P010 管线正常出画不发灰不紫屏；不支持硬件 10-bit/4:4:4 时自动无感回退 NV12 |
| **TC-L4-22** | P1 | macOS Host 显示模式切换与断连自动恢复 | 主控端修改 macOS 被控端分辨率/刷新率生效；断开会话或 Host 退出后，macOS 被控端物理显示器自动恢复原分辨率模式 |
| **TC-L4-23** | P2 | macOS Host 摄像头采集（`AVFoundation`） | 授予摄像头权限后，主控端可发现并拉取 macOS 被控端摄像头画面 |
| **TC-L4-24** | P1 | macOS Host 网络切换感知（`SCDynamicStore`） | 串流进行中切换 Wi-Fi / 有线网卡，Host 自动感知主路由变化并触发 ICE 重启，2–5 秒内自动恢复画面不中断会话 |

### 6.7 连接恢复、设备管理、远程电源与 WoL

| 用例编号 | 级别 | 场景与操作步骤 | 验收标准 |
| --- | --- | --- | --- |
| **TC-L4-25** | P0 | 5 次可取消自动重连 | 观看中途断开网络 10 秒再恢复：观看窗口显示自动重连倒计时（1/2/3/5/5s）与「取消」按钮；网络恢复后自动重连出画；点击取消立即停止重试 |
| **TC-L4-26** | P1 | 最近连接、置顶、备注与 200 条历史记录 | 连接成功后自动记录到「最近连接」，支持置顶、修改备注与查看设备详情；超过 200 条时按 FIFO 淘汰且**绝不保存明文访问码** |
| **TC-L4-27** | P1 | 远程电源控制与 macOS UDP Wake-on-LAN | 远程重启/关机前弹出明确二次确认框；对局域网支持 WoL 的目标 MAC 发送唤醒包，抓包或目标机验证收到标准 102 字节 UDP 魔术包 |

### 6.8 安全、隐私与故障诊断边界

| 用例编号 | 级别 | 场景与操作步骤 | 验收标准 |
| --- | --- | --- | --- |
| **TC-L4-28** | P0 | 诊断包导出与敏感信息脱敏 | 在控制中心导出诊断 ZIP：压缩包完整可解压，包含运行日志与环境快照，检索其中**不含**账号 token、设备私钥、访问码、锁屏密码 |
| **TC-L4-29** | P0 | 错误访问码限流保护 | 1 分钟内连续提交 11 次错误访问码 | 前 10 次返回访问码错误，触发限流后暂停接受新尝试 5 分钟，日志记录锁定事件 |
| **TC-L4-30** | P0 | 会话中撤销信任/权限实时生效 | 会话进行中在被控端移除该主控信任或撤销键鼠权限 | 被移除后 1 秒内会话立即断开；撤销键鼠权限时立即切换为仅观看并释放远端已按住的按键 |
| **TC-L4-31** | P0 | 无 GPU Windows 云主机回归 | 连接无独立显卡/硬件编码器的 Windows 云服务器 | 宿主自动从 D3D11 VIDEO_SUPPORT 回退至 BGRA/WARP 采集，不报 `0x887A0004`，画面持续稳定输出 |
| **TC-L4-32** | P1 | LaunchAgent 开机自启与常驻稳定性 | 执行 `/Applications/Farwing.app/Contents/MacOS/Farwing service install --serverless`，注销重登 macOS | `Farwing service status` 显示 `loaded: true` 且有运行 PID，直连端口已就绪 |

---

## 7. 大版本更新标准回归流程（SOP）

每次拉取并合并上游 `origin/next`（例如升级至 `v0.2.2` / `v0.3.0`）或准备发布重要版本时，按以下 4 步执行：

1. **合并与冲突审计**：完成 `git merge origin/next` 后，核对 `crates/net`、`crates/client-core` 与 `src/platform/windows` 的差异范围，确保最小侵入。
2. **执行全自动回归（L0 + L1 + L2 + L3）**：
   ```bash
   ./scripts/regression.sh --mode full --remote-direct 154.40.43.66:28890
   ```
   检查终端汇总表及生成的 `target/regression/report-*.md`，**所有非 SKIP 项必须 100% PASS**。
3. **安装新包并执行 L4 P0 人工回归**：
   ```bash
   ditto target/dist/Farwing.app /Applications/Farwing.app
   ```
   按第 6 节抽检全部 **P0** 人工项（重点：GUI 启动、钥匙串无弹窗、直连 Windows 锁屏一键解锁、音频、剪贴板/文件、空闲 CPU、诊断脱敏）。
4. **Windows 端同步升级（如涉及宿主/协议改动）**：
   ```bash
   CL="/clang:-msse4.1" cargo xwin build --release --target x86_64-pc-windows-msvc --locked
   ```
   将 `target/x86_64-pc-windows-msvc/release/Farwing.exe` 部署到测试 Windows 主机后重跑一次 L3 回归确认双端同版互通。

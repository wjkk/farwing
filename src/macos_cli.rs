//! macOS Phase 1A command-line operations: probe, device identity, server
//! settings, account login/logout, device listing, and LAN discovery.
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::account::api::{DeviceInfo, ServerApi};
use crate::account::client::AuthenticatedClient;
use crate::account::server::{ProfileServer as _, ServerConfig};

pub fn probe() -> Result<()> {
    let hw = crate::platform::macos::device_profile::Hardware::read()?;
    let ips = crate::platform::macos::device_profile::lan_ipv4_addresses();
    let route = crate::platform::macos::route::fingerprint();
    let data_dir = crate::product::local_data_dir()?;
    let perms = crate::platform::macos::tcc::preflight();
    let screens = crate::platform::macos::display::active_screens().unwrap_or_default();
    let mut rx = crate::media::audio::neteq::Receiver::new()?;
    let mut pcm = [0.0f32; 480 * 2];
    let mut stats = crate::media::audio::neteq::Statistics::default();
    rx.block(&mut pcm, &mut stats)?;
    println!(
        "Farwing {} ({})",
        env!("CARGO_PKG_VERSION"),
        crate::product::current_platform().as_str()
    );
    println!("  host      : {}", hw.name);
    println!("  os        : {}", hw.os);
    println!("  model     : {}", hw.base_board);
    println!("  cpu       : {}", hw.cpu);
    println!("  memory    : {} MiB", hw.memory);
    println!("  screen    : {}", hw.screen);
    println!("  mac       : {}", hw.mac);
    println!("  lan_ipv4  : {:?}", ips);
    println!("  route     : {:?}", route);
    println!("  data_dir  : {}", data_dir.display());
    println!(
        "  tcc       : screen_recording={} accessibility={}",
        perms.screen_recording, perms.accessibility
    );
    for s in &screens {
        println!(
            "  display   : [{}] {} ({}) {}x{}@{}Hz scale={:?}% origin=({}, {}) primary={}",
            s.id,
            s.display_name,
            s.device_name,
            s.width,
            s.height,
            s.fps,
            s.dpi_scale,
            s.left,
            s.top,
            s.primary
        );
    }
    println!("  neteq_ok  : output_samples={}", stats.output_samples);
    #[cfg(all(feature = "publish", feature = "controller"))]
    {
        let bgra = vec![0x80u8; 1280 * 720 * 4];
        for (codec, dec_codec) in [
            (crate::media::encoding::Codec::H264, crate::media::VideoCodec::H264),
            (crate::media::encoding::Codec::H265, crate::media::VideoCodec::H265),
        ] {
            let started = std::time::Instant::now();
            match crate::platform::macos::encoder::VideoToolboxEncoder::new(
                1280, 720, codec, 60, 4_000_000,
            )
            .and_then(|mut enc| {
                let hw_flag = enc.is_hardware();
                let frame = enc.encode_bgra(&bgra, 1280 * 4, 0, true)?;
                Ok((hw_flag, frame))
            }) {
                Ok((hw_flag, Some(frame))) => {
                    let parsed =
                        crate::media::video_format::parse_stream_format(codec.media(), &frame.data);
                    let dec_ok = crate::platform::macos::decoder::VideoToolboxDecoder::new(dec_codec)
                        .and_then(|mut dec| dec.decode_annex_b(&frame.data, 0))
                        .ok()
                        .flatten()
                        .is_some_and(|pb| (pb.width, pb.height) == (1280, 720));
                    println!(
                        "  vt_{:<4}   : hw={} keyframe={} bytes={} parsed={} dec_720p={} ({:.1} ms)",
                        format!("{codec:?}").to_ascii_lowercase(),
                        hw_flag,
                        frame.keyframe,
                        frame.data.len(),
                        parsed.is_some(),
                        dec_ok,
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
                Ok((hw_flag, None)) => {
                    println!("  vt_{:?}   : hw={} no output", codec, hw_flag);
                }
                Err(err) => {
                    println!("  vt_{:?}   : error={err:#}", codec);
                }
            }
        }
    }
    Ok(())
}

pub fn id() -> Result<()> {
    let device = crate::transport::direct::local_device()?;
    println!("设备名称：{}", device.name);
    println!("设备 ID：{}", device.identity.device_id);
    println!("设备公钥：{}", device.identity.public_key());
    println!(
        "对方信任本机：Farwing trusted add {} --key {} --name \"{}\"",
        device.identity.device_id,
        device.identity.public_key(),
        device.name
    );
    Ok(())
}

pub async fn server_set(address: &str, pin: Option<&str>, ca_file: Option<&Path>) -> Result<()> {
    let ca = ca_file
        .map(|path| {
            std::fs::read_to_string(path)
                .with_context(|| format!("读取 CA 文件 {}", path.display()))
        })
        .transpose()?;
    let config = ServerConfig::new(address, pin, ca)?;
    if let Some(warning) = crate::account::server::save_checked(&config).await? {
        println!("{warning}");
    }
    println!("服务器已设置为 {}", config.origin());
    if let Some(pin) = config.pinned_fingerprint() {
        println!("已固定证书指纹 {pin}");
    }
    Ok(())
}

pub fn server_show() -> Result<()> {
    match ServerConfig::load()? {
        Some(config) => {
            println!("服务器：{}", config.origin());
            println!(
                "证书：{}{}",
                config
                    .pinned_fingerprint()
                    .map(|pin| format!("固定指纹 {pin}"))
                    .unwrap_or_else(|| "系统信任".into()),
                if config.has_custom_ca() {
                    "（含自定义 CA）"
                } else {
                    ""
                }
            );
        }
        None => println!("尚未设置服务器"),
    }
    Ok(())
}

pub async fn server_probe(address: &str) -> Result<()> {
    let probe = crate::account::server::probe_certificate(address).await?;
    println!("证书 SHA-256：{}", probe.sha256);
    println!(
        "系统信任：{}",
        if probe.trusted_by_system {
            "是"
        } else {
            "否（如确认无误，可用 --pin 固定此指纹）"
        }
    );
    let config = ServerConfig::new(address, Some(&probe.sha256), None)?;
    let api = ServerApi::new(&config)?;
    let info = api.server_info().await?;
    println!(
        "服务器：{} {}（协议 {} v{}..=v{}）",
        info.server.name,
        info.server.version,
        info.protocol.name,
        info.protocol.min,
        info.protocol.max
    );
    if !info.server.instance_name.is_empty() {
        println!("实例：{}", info.server.instance_name);
    }
    Ok(())
}

pub async fn login(server: Option<&str>, username: Option<String>, password_stdin: bool) -> Result<()> {
    match crate::account::login::interactive_login(
        server.map(str::to_owned),
        username,
        password_stdin,
    )
    .await?
    {
        crate::account::login::LoginOutcome::Restored => println!("已恢复保存的登录态"),
        crate::account::login::LoginOutcome::New => println!("登录成功"),
    }
    Ok(())
}

pub async fn logout() -> Result<()> {
    let client = AuthenticatedClient::from_saved_session()?;
    let outcome = client.logout().await;
    if let Some(error) = outcome.local_error {
        anyhow::bail!("本地凭据删除失败：{error}");
    }
    match outcome.remote_error {
        Some(error) => println!("已清除本地登录；服务器退出未确认：{error}"),
        None => println!("已退出登录"),
    }
    Ok(())
}

pub async fn devices() -> Result<()> {
    let client = AuthenticatedClient::from_saved_session()?;
    let devices = client.list_devices().await;
    client.close().await;
    let devices = devices?;

    println!("本机设备：");
    print_device(None, &devices.current_device);
    println!("\n我的设备：");
    for (index, device) in devices.devices.iter().enumerate() {
        print_device(Some(index + 1), device);
    }
    if devices.devices.is_empty() {
        println!("  （无）");
    }
    if !devices.shared.is_empty() {
        println!("\n好友设备：");
        for (index, device) in devices.shared.iter().enumerate() {
            print_device(Some(index + 1), device);
            println!(
                "      所有者 {}，授权 {}",
                device
                    .owner
                    .as_ref()
                    .map_or("未知", |owner| owner.display_name()),
                if device.granted.is_empty() {
                    "（无）".to_owned()
                } else {
                    device.granted.join(",")
                }
            );
        }
    }
    Ok(())
}

fn print_device(index: Option<usize>, device: &DeviceInfo) {
    let prefix = index.map_or_else(|| "  ".to_owned(), |value| format!("  [{value}] "));
    println!(
        "{prefix}{} [{}] — {}，{}，可控 {}，会话参与者 {}",
        device.alias,
        device.device_id,
        device.status_label(),
        device.platform_label(),
        if device.controlled_support && device.controllable {
            "是"
        } else {
            "否"
        },
        device.participant_count()
    );
}

#[cfg(feature = "controller")]
pub async fn lan(seconds: u64) -> Result<()> {
    let found =
        crate::transport::direct::lan::discover(Duration::from_secs(seconds.clamp(1, 30))).await?;
    if found.is_empty() {
        println!("局域网中没有发现 Farwing 设备");
        return Ok(());
    }
    for host in found {
        println!(
            "  {} [{}] — {}:{} ({}, methods: {})",
            host.announce.name,
            host.announce.device_id,
            host.address.ip(),
            host.announce.port,
            host.announce.platform.as_str(),
            host.announce.methods.join(",")
        );
    }
    Ok(())
}

#[cfg(feature = "host")]
pub fn trusted_list() -> Result<()> {
    let list = crate::transport::direct::store::trusted();
    if list.is_empty() {
        println!("当前没有已信任的主控设备");
        return Ok(());
    }
    for d in list {
        println!(
            "  {} [{}] grants=[{}] paired={}",
            d.name,
            d.device_id,
            d.grants.join(","),
            d.paired
        );
    }
    Ok(())
}

#[cfg(feature = "host")]
pub fn trusted_add(
    device_id: &str,
    public_key: &str,
    name: Option<&str>,
    grants: Vec<String>,
) -> Result<()> {
    let expected = crate::transport::direct::store::device_id_of(public_key)
        .context("无效的设备公钥（应为 base64 编码的 32 字节 Ed25519 公钥）")?;
    anyhow::ensure!(
        expected == device_id,
        "设备 ID 与公钥不匹配（公钥对应 {expected}）"
    );
    let now = chrono::Utc::now().timestamp();
    let grants = if grants.is_empty() {
        vec!["view".into(), "control".into(), "clipboard".into()]
    } else {
        crate::transport::direct::store::with_view(&grants)
    };
    crate::transport::direct::store::save_trusted(crate::transport::direct::store::TrustedDevice {
        device_id: device_id.to_owned(),
        public_key: public_key.to_owned(),
        name: name.unwrap_or(device_id).to_owned(),
        grants: grants.clone(),
        trusted_at: now,
        last_seen: 0,
        paired: false,
    })?;
    println!("已信任设备 {device_id}，权限：[{}]", grants.join(","));
    Ok(())
}

#[cfg(feature = "host")]
pub fn trusted_remove(device_id: &str) -> Result<()> {
    let removed = crate::transport::direct::store::remove_trusted(device_id)?;
    if removed == 0 {
        println!("未找到已信任设备 {device_id}");
    } else {
        println!("已移除信任设备 {device_id}");
    }
    Ok(())
}

#[cfg(feature = "host")]
pub async fn host(
    serverless: bool,
    allow: bool,
    port: Option<u16>,
    request_tcc: bool,
    seconds: Option<u64>,
) -> Result<()> {
    use crate::session::{
        host_client::HostClient,
        presence::{ActivePresence, PresenceEvent, PresenceMode, PresenceState},
    };

    if request_tcc {
        let _ = crate::platform::macos::tcc::request_screen_recording();
        let _ = crate::platform::macos::tcc::request_accessibility();
    }
    let perms = crate::platform::macos::tcc::preflight();
    if !perms.screen_recording || !perms.accessibility {
        eprintln!(
            "提示：macOS 权限尚未完全授予（screen_recording={} accessibility={}）。\n\
             请在「系统设置 → 隐私与安全性 → 录屏与系统录音 / 辅助功能」中授权当前终端或 Farwing。",
            perms.screen_recording, perms.accessibility
        );
    }

    if let Some(port) = port {
        let mut nat = crate::transport::nat::settings::current();
        nat.direct = true;
        nat.direct_port = port;
        crate::transport::nat::settings::save(nat)?;
    }

    let client = if serverless {
        HostClient::local()?
    } else {
        match AuthenticatedClient::from_saved_session() {
            Ok(account) => HostClient::signed_in(std::sync::Arc::new(account)),
            Err(_) => {
                println!("未检测到已登录服务器账号，自动以无服务器直连模式启动。");
                HostClient::local()?
            }
        }
    };

    if allow {
        client.host.set_allowed(true);
        client.host.persist_settings().await;
    }

    let startup_cancel = tokio_util::sync::CancellationToken::new();
    match client.host.prepare_startup(startup_cancel).await {
        Ok(()) => {
            if let Some(caps) = client.host.capabilities() {
                let names: Vec<String> = caps
                    .codecs
                    .iter()
                    .map(|c| format!("{:?}/{:?}", c.backend, c.format.codec))
                    .collect();
                println!("编码能力已就绪：[{}]", names.join(", "));
            }
        }
        Err(error) => {
            eprintln!("警告：编码能力预检失败（将在连接时重试）：{error:#}");
        }
    }

    let device = client.direct_device()?;
    let ips = crate::platform::macos::device_profile::lan_ipv4_addresses();
    let presence = ActivePresence::start_host(client.clone(), PresenceMode::current());

    // Wait briefly for the direct TLS endpoint to bind its port.
    let mut direct_port = None;
    for _ in 0..30 {
        if let Some(p) = crate::transport::direct::host::listening_port() {
            direct_port = Some(p);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    println!(
        "Farwing macOS Host 已启动 ({})",
        if client.offline() {
            "无服务器直连模式"
        } else {
            "服务器 + 直连双通道模式"
        }
    );
    println!("  设备名称  : {}", device.name);
    println!("  设备 ID   : {}", device.identity.device_id);
    println!("  设备公钥  : {}", device.identity.public_key());
    println!(
        "  直连端口  : {}",
        direct_port.map_or_else(|| "未开启".to_owned(), |p| p.to_string())
    );
    println!("  局域网 IP : {:?}", ips);
    println!("  允许被控  : {}", client.host.host_settings().allow_control);
    println!(
        "  已信任端  : {} 台（可用 `Farwing trusted add` 添加主控端）",
        crate::transport::direct::store::trusted().len()
    );
    println!("按 Ctrl+C 停止主机。");

    let stop = tokio_util::sync::CancellationToken::new();
    let stop_ctrl_c = stop.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            stop_ctrl_c.cancel();
        }
    });
    let stop_term = stop.clone();
    tokio::spawn(async move {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            if sigterm.recv().await.is_some() {
                stop_term.cancel();
            }
        }
    });
    if let Some(secs) = seconds {
        let stop_timer = stop.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(secs)).await;
            stop_timer.cancel();
        });
    }

    // The CLI and LaunchAgent run this future on the main thread via block_on.
    // Service Cocoa's queue here since these hosts have no GUI event loop.
    unsafe extern "C" {
        fn fw_macos_host_pump() -> bool;
    }
    loop {
        let drawing = unsafe { fw_macos_host_pump() };
        let delay = Duration::from_millis(if drawing { 16 } else { 200 });
        tokio::select! {
            _ = stop.cancelled() => break,
            _ = tokio::time::sleep(delay) => {
                while let Ok(ev) = presence.events.try_recv() {
                    match ev {
                        PresenceEvent::State(PresenceState::Online) => println!("[presence] 已连接服务器在线"),
                        PresenceEvent::State(PresenceState::Reconnecting) => println!("[presence] 正在重连服务器…"),
                        PresenceEvent::State(PresenceState::Offline) => println!("[presence] 仅直连模式运行中"),
                        PresenceEvent::State(PresenceState::Connecting) => {}
                        PresenceEvent::Warning(w) => eprintln!("[warning] {w}"),
                        PresenceEvent::AccountEnded => {
                            eprintln!("[presence] 账号会话已结束");
                            stop.cancel();
                        }
                        PresenceEvent::DeviceChanged(_) | PresenceEvent::DevicesResync => {}
                    }
                }
            }
        }
    }

    println!("正在停止 Farwing macOS Host…");
    presence.close().await;
    unsafe { fw_macos_host_pump() };
    Ok(())
}

#[cfg(feature = "desktop")]
pub fn gui() -> Result<()> {
    crate::platform::macos::gui::run_gui_window()
}

#[cfg(feature = "controller")]
pub fn connect(
    target: Option<String>,
    direct: Option<String>,
    code: Option<String>,
    ask: bool,
) -> Result<()> {
    use crate::platform::macos::viewer::{ConnectTarget, run_viewer_window};

    let connect_target = if let Some(address) = direct {
        ConnectTarget::Direct {
            address,
            code,
            ask,
            expected: None,
        }
    } else if let Some(device_query) = target {
        ConnectTarget::Server { device_query }
    } else {
        anyhow::bail!("请指定目标设备 ID/别名，或使用 --direct <host[:port]> 直连");
    };
    run_viewer_window(connect_target)
}

#[cfg(feature = "host")]
pub fn service_install(
    serverless: bool,
    port: Option<u16>,
    binary: Option<&Path>,
    no_start: bool,
) -> Result<()> {
    use crate::platform::macos::service;

    let resolved = service::resolve_binary(binary)?;
    if !service::is_app_bundle_binary(&resolved) {
        eprintln!(
            "提示：当前可执行文件不在 .app 应用包内（{}）。\n\
             生产环境建议使用打包签名后的 /Applications/Farwing.app/Contents/MacOS/Farwing，\
             以避免重新编译后触发 macOS 钥匙串/录屏重新授权。",
            resolved.display()
        );
    }
    let opts = service::InstallOptions {
        binary: resolved.clone(),
        profile: crate::product::profile().to_owned(),
        serverless,
        port,
        no_start,
    };
    let st = service::install(&opts)?;
    println!("已安装 macOS LaunchAgent：{}", st.label);
    println!("  plist    : {}", st.plist_path.display());
    println!("  binary   : {}", resolved.display());
    println!("  loaded   : {}", st.loaded);
    if let Some(pid) = st.pid {
        println!("  pid      : {pid}");
    }
    println!("  logs     : {}", st.stdout_log.display());
    Ok(())
}

#[cfg(feature = "host")]
pub fn service_uninstall() -> Result<()> {
    let removed = crate::platform::macos::service::uninstall()?;
    if removed {
        println!(
            "已停止并卸载 macOS LaunchAgent：{}",
            crate::platform::macos::service::label()
        );
    } else {
        println!(
            "未检测到已安装的 LaunchAgent：{}",
            crate::platform::macos::service::label()
        );
    }
    Ok(())
}

#[cfg(feature = "host")]
pub fn service_start() -> Result<()> {
    let st = crate::platform::macos::service::start()?;
    println!(
        "已启动 LaunchAgent {}（state={}, pid={}）",
        st.label,
        st.state.as_deref().unwrap_or("unknown"),
        st.pid.map_or_else(|| "-".to_owned(), |p| p.to_string())
    );
    Ok(())
}

#[cfg(feature = "host")]
pub fn service_stop() -> Result<()> {
    let stopped = crate::platform::macos::service::stop()?;
    if stopped {
        println!(
            "已停止 LaunchAgent：{}",
            crate::platform::macos::service::label()
        );
    } else {
        println!(
            "LaunchAgent 当前未运行：{}",
            crate::platform::macos::service::label()
        );
    }
    Ok(())
}

#[cfg(feature = "host")]
pub fn service_status() -> Result<()> {
    let st = crate::platform::macos::service::status()?;
    println!("LaunchAgent : {}", st.label);
    println!("  installed : {}", st.installed);
    println!("  loaded    : {}", st.loaded);
    println!("  state     : {}", st.state.as_deref().unwrap_or("stopped"));
    println!(
        "  pid       : {}",
        st.pid.map_or_else(|| "-".to_owned(), |p| p.to_string())
    );
    if let Some(code) = &st.last_exit_code {
        println!("  last_exit : {code}");
    }
    println!("  plist     : {}", st.plist_path.display());
    println!("  stdout    : {}", st.stdout_log.display());
    println!("  stderr    : {}", st.stderr_log.display());
    Ok(())
}

#[cfg(all(test, feature = "host"))]
mod tests {
    use crate::media::encoding::{Backend, Codec};
    use crate::platform::macos::{capture, encoder};

    #[test]
    fn macos_host_encoder_probe_discovers_videotoolbox_h264_and_hevc() {
        let screens = capture::screens().expect("active macOS screens");
        assert!(!screens.is_empty());
        let mut desktop =
            capture::Desktop::open_selected(&screens[0]).expect("open selected screen");
        let caps = encoder::probe(&mut desktop, || true).expect("VideoToolbox probe");
        assert!(
            caps.iter().any(|c| c.format.codec == Codec::H264),
            "expected H.264 capability, got {caps:?}"
        );
        assert!(
            caps.iter().any(|c| c.format.codec == Codec::H265),
            "expected H.265 capability, got {caps:?}"
        );
        assert!(
            caps.iter().any(|c| c.backend == Backend::VideoToolbox),
            "expected hardware VideoToolbox backend, got {caps:?}"
        );
    }
}

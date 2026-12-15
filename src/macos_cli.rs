//! macOS Phase 1A command-line operations: probe, device identity, server
//! settings, account login/logout, device listing, and LAN discovery.
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::account::api::{DeviceInfo, ServerApi};
use crate::account::client::AuthenticatedClient;
use crate::account::server::ServerConfig;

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
    let bgra = vec![0x80u8; 1280 * 720 * 4];
    for codec in [
        crate::media::encoding::Codec::H264,
        crate::media::encoding::Codec::H265,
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
                println!(
                    "  vt_{:<4}   : hw={} keyframe={} bytes={} parsed={} ({:.1} ms)",
                    format!("{codec:?}").to_ascii_lowercase(),
                    hw_flag,
                    frame.keyframe,
                    frame.data.len(),
                    parsed.is_some(),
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

pub fn server_set(address: &str, pin: Option<&str>, ca_file: Option<&Path>) -> Result<()> {
    let ca = ca_file
        .map(|path| {
            std::fs::read_to_string(path)
                .with_context(|| format!("读取 CA 文件 {}", path.display()))
        })
        .transpose()?;
    let config = ServerConfig::new(address, pin, ca)?;
    config.save()?;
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
            host.address,
            host.announce.port,
            host.announce.platform.as_str(),
            host.announce.methods.join(",")
        );
    }
    Ok(())
}

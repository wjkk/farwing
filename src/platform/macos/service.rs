//! macOS per-user `launchd` LaunchAgent management for unattended `Farwing host`.
//!
//! ScreenCaptureKit, CGEvent injection, and TCC grants only operate inside the
//! logged-in user's Aqua GUI session (`gui/<uid>`), so background hosting uses a
//! per-user LaunchAgent in `~/Library/LaunchAgents/` rather than a root daemon.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

use crate::product;

const LABEL_PREFIX: &str = "io.farwing.host";

/// Configuration for installing or rendering the macOS LaunchAgent plist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallOptions {
    /// Executable path written to `ProgramArguments[0]`.
    pub binary: PathBuf,
    /// Profile name (`default` or a validated profile identifier).
    pub profile: String,
    /// Force direct-only serverless mode even if signed into a server.
    pub serverless: bool,
    /// Optional fixed direct TLS listening port.
    pub port: Option<u16>,
    /// Write the plist without loading/starting it immediately.
    pub no_start: bool,
}

/// Snapshot of the LaunchAgent installation and live `launchd` state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceStatus {
    pub label: String,
    pub plist_path: PathBuf,
    pub installed: bool,
    pub loaded: bool,
    pub state: Option<String>,
    pub pid: Option<u32>,
    pub last_exit_code: Option<String>,
    pub stdout_log: PathBuf,
    pub stderr_log: PathBuf,
}

/// Reverse-DNS `launchd` label for the given profile.
pub fn label_for_profile(profile: &str) -> String {
    if profile == product::DEFAULT_PROFILE {
        LABEL_PREFIX.to_owned()
    } else {
        format!("{LABEL_PREFIX}.{profile}")
    }
}

/// Reverse-DNS `launchd` label for the active process profile.
pub fn label() -> String {
    label_for_profile(product::profile())
}

fn home_dir() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .context("无法确定用户主目录（HOME 未设置或不是绝对路径）")
}

/// Path to `~/Library/LaunchAgents/<label>.plist` rooted at `home`.
pub fn plist_path_in(home: &Path, profile: &str) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{}.plist", label_for_profile(profile)))
}

/// Per-profile log directory under `~/Library/Logs/Farwing`.
pub fn log_dir_in(home: &Path, profile: &str) -> PathBuf {
    let base = home.join("Library").join("Logs").join(product::PRODUCT_NAME);
    if profile == product::DEFAULT_PROFILE {
        base
    } else {
        base.join("profiles").join(profile)
    }
}

/// Resolve the host executable path: explicit override or current binary.
pub fn resolve_binary(explicit: Option<&Path>) -> Result<PathBuf> {
    let raw = match explicit {
        Some(path) => path.to_path_buf(),
        None => std::env::current_exe().context("无法获取当前 Farwing 可执行文件路径")?,
    };
    let canonical = raw
        .canonicalize()
        .with_context(|| format!("可执行文件不存在或无法解析：{}", raw.display()))?;
    ensure!(
        canonical.is_file(),
        "指定的路径不是可执行文件：{}",
        canonical.display()
    );
    Ok(canonical)
}

/// Returns true when the executable resides inside a `.app` bundle's `Contents/MacOS/`.
pub fn is_app_bundle_binary(path: &Path) -> bool {
    let mut ancestors = path.ancestors();
    let _exe = ancestors.next();
    let macos_dir = ancestors.next().and_then(Path::file_name);
    let contents_dir = ancestors.next().and_then(Path::file_name);
    let app_dir = ancestors.next().and_then(Path::extension);
    macos_dir == Some(std::ffi::OsStr::new("MacOS"))
        && contents_dir == Some(std::ffi::OsStr::new("Contents"))
        && app_dir == Some(std::ffi::OsStr::new("app"))
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Render a well-formed Apple XML property list for the LaunchAgent.
pub fn render_plist(options: &InstallOptions, log_dir: &Path) -> Result<String> {
    ensure!(
        product::valid_profile(&options.profile),
        "无效的配置档名称：{}",
        options.profile
    );
    let binary = options
        .binary
        .to_str()
        .context("可执行文件路径包含无效 UTF-8 字符")?;
    let log_dir_str = log_dir
        .to_str()
        .context("日志目录路径包含无效 UTF-8 字符")?;
    let stdout_log = log_dir.join("host.stdout.log");
    let stderr_log = log_dir.join("host.stderr.log");
    let stdout_str = stdout_log
        .to_str()
        .context("标准输出日志路径包含无效 UTF-8 字符")?;
    let stderr_str = stderr_log
        .to_str()
        .context("标准错误日志路径包含无效 UTF-8 字符")?;

    let label = label_for_profile(&options.profile);
    let mut args = vec![binary.to_owned()];
    if options.profile != product::DEFAULT_PROFILE {
        args.push(product::PROFILE_ARG.to_owned());
        args.push(options.profile.clone());
    }
    args.push("host".to_owned());
    args.push("--allow".to_owned());
    if options.serverless {
        args.push("--serverless".to_owned());
    }
    if let Some(port) = options.port {
        args.push("--port".to_owned());
        args.push(port.to_string());
    }

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
    );
    xml.push_str("<plist version=\"1.0\">\n");
    xml.push_str("<dict>\n");
    xml.push_str(&format!(
        "    <key>Label</key>\n    <string>{}</string>\n",
        xml_escape(&label)
    ));
    xml.push_str("    <key>ProgramArguments</key>\n    <array>\n");
    for arg in &args {
        xml.push_str(&format!("        <string>{}</string>\n", xml_escape(arg)));
    }
    xml.push_str("    </array>\n");

    if options.profile != product::DEFAULT_PROFILE {
        xml.push_str("    <key>EnvironmentVariables</key>\n    <dict>\n");
        xml.push_str(&format!(
            "        <key>{}</key>\n        <string>{}</string>\n",
            xml_escape(product::PROFILE_ENV),
            xml_escape(&options.profile)
        ));
        xml.push_str("    </dict>\n");
    }

    xml.push_str("    <key>LimitLoadToSessionType</key>\n    <string>Aqua</string>\n");
    xml.push_str("    <key>ProcessType</key>\n    <string>Interactive</string>\n");
    xml.push_str("    <key>RunAtLoad</key>\n    <true/>\n");
    xml.push_str("    <key>KeepAlive</key>\n    <dict>\n");
    xml.push_str("        <key>SuccessfulExit</key>\n        <false/>\n");
    xml.push_str("    </dict>\n");
    xml.push_str("    <key>ThrottleInterval</key>\n    <integer>5</integer>\n");
    xml.push_str(&format!(
        "    <key>WorkingDirectory</key>\n    <string>{}</string>\n",
        xml_escape(log_dir_str)
    ));
    xml.push_str(&format!(
        "    <key>StandardOutPath</key>\n    <string>{}</string>\n",
        xml_escape(stdout_str)
    ));
    xml.push_str(&format!(
        "    <key>StandardErrorPath</key>\n    <string>{}</string>\n",
        xml_escape(stderr_str)
    ));
    xml.push_str("</dict>\n");
    xml.push_str("</plist>\n");
    Ok(xml)
}

fn gui_domain() -> String {
    // SAFETY: `geteuid` is an infallible POSIX syscall.
    let uid = unsafe { libc::geteuid() };
    format!("gui/{uid}")
}

fn service_target(label: &str) -> String {
    format!("{}/{label}", gui_domain())
}

fn run_launchctl(args: &[&str]) -> Result<std::process::Output> {
    Command::new("/bin/launchctl")
        .args(args)
        .output()
        .with_context(|| format!("执行 launchctl {:?} 失败", args))
}

fn format_output_error(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    match (stderr.is_empty(), stdout.is_empty()) {
        (false, _) => stderr,
        (true, false) => stdout,
        (true, true) => format!("exit status {}", output.status),
    }
}

/// Write the LaunchAgent plist and optionally bootstrap it into the current GUI session.
pub fn install(options: &InstallOptions) -> Result<ServiceStatus> {
    let home = home_dir()?;
    let plist_path = plist_path_in(&home, &options.profile);
    let log_dir = log_dir_in(&home, &options.profile);
    if let Some(parent) = plist_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建 LaunchAgents 目录失败：{}", parent.display()))?;
    }
    fs::create_dir_all(&log_dir)
        .with_context(|| format!("创建日志目录失败：{}", log_dir.display()))?;

    let xml = render_plist(options, &log_dir)?;
    let tmp_path = plist_path.with_extension("plist.tmp");
    fs::write(&tmp_path, xml.as_bytes())
        .with_context(|| format!("写入临时 plist 失败：{}", tmp_path.display()))?;
    fs::rename(&tmp_path, &plist_path)
        .with_context(|| format!("安装 plist 失败：{}", plist_path.display()))?;

    let label = label_for_profile(&options.profile);
    let target = service_target(&label);
    // Unload any previous instance before bootstrapping the updated plist.
    let _ = run_launchctl(&["bootout", &target]);

    if !options.no_start {
        let domain = gui_domain();
        let plist_str = plist_path
            .to_str()
            .context("plist 路径包含无效 UTF-8 字符")?;
        let out = run_launchctl(&["bootstrap", &domain, plist_str])?;
        if !out.status.success() {
            // If launchd still considers the service loaded (e.g. teardown race),
            // attempt to kickstart it before reporting an error.
            let kick = run_launchctl(&["kickstart", "-k", &target])?;
            if !kick.status.success() {
                bail!(
                    "launchctl bootstrap 失败：{}",
                    format_output_error(&out)
                );
            }
        }
    }

    status_for_profile(&options.profile)
}

/// Unload and delete the LaunchAgent plist for the active profile.
pub fn uninstall() -> Result<bool> {
    let home = home_dir()?;
    let profile = product::profile();
    let label = label_for_profile(profile);
    let plist_path = plist_path_in(&home, profile);
    let target = service_target(&label);
    let _ = run_launchctl(&["bootout", &target]);
    if plist_path.exists() {
        fs::remove_file(&plist_path)
            .with_context(|| format!("删除 plist 失败：{}", plist_path.display()))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Start (or restart) an already-installed LaunchAgent.
pub fn start() -> Result<ServiceStatus> {
    let home = home_dir()?;
    let profile = product::profile();
    let label = label_for_profile(profile);
    let plist_path = plist_path_in(&home, profile);
    ensure!(
        plist_path.is_file(),
        "未找到已安装的 LaunchAgent：{}（请先运行 `Farwing service install`）",
        plist_path.display()
    );
    let target = service_target(&label);
    let probe = run_launchctl(&["print", &target])?;
    if probe.status.success() {
        let kick = run_launchctl(&["kickstart", "-k", &target])?;
        if !kick.status.success() {
            bail!("launchctl kickstart 失败：{}", format_output_error(&kick));
        }
    } else {
        let domain = gui_domain();
        let plist_str = plist_path
            .to_str()
            .context("plist 路径包含无效 UTF-8 字符")?;
        let out = run_launchctl(&["bootstrap", &domain, plist_str])?;
        if !out.status.success() {
            bail!("launchctl bootstrap 失败：{}", format_output_error(&out));
        }
    }
    status_for_profile(profile)
}

/// Stop (bootout) the LaunchAgent without removing its plist.
pub fn stop() -> Result<bool> {
    let profile = product::profile();
    let label = label_for_profile(profile);
    let target = service_target(&label);
    let out = run_launchctl(&["bootout", &target])?;
    Ok(out.status.success())
}

/// Query LaunchAgent installation and live `launchd` runtime state.
pub fn status() -> Result<ServiceStatus> {
    status_for_profile(product::profile())
}

fn status_for_profile(profile: &str) -> Result<ServiceStatus> {
    let home = home_dir()?;
    let label = label_for_profile(profile);
    let plist_path = plist_path_in(&home, profile);
    let log_dir = log_dir_in(&home, profile);
    let installed = plist_path.is_file();
    let target = service_target(&label);
    let out = run_launchctl(&["print", &target])?;
    let loaded = out.status.success();
    let (state, pid, last_exit_code) = if loaded {
        parse_launchctl_print(&String::from_utf8_lossy(&out.stdout))
    } else {
        (None, None, None)
    };
    Ok(ServiceStatus {
        label,
        plist_path,
        installed,
        loaded,
        state,
        pid,
        last_exit_code,
        stdout_log: log_dir.join("host.stdout.log"),
        stderr_log: log_dir.join("host.stderr.log"),
    })
}

fn parse_launchctl_print(output: &str) -> (Option<String>, Option<u32>, Option<String>) {
    let mut state = None;
    let mut pid = None;
    let mut last_exit_code = None;
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if let Some(value) = line.strip_prefix("state = ") {
            state = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("pid = ") {
            pid = value.trim().parse::<u32>().ok();
        } else if let Some(value) = line.strip_prefix("last exit code = ") {
            last_exit_code = Some(value.trim().to_owned());
        }
    }
    (state, pid, last_exit_code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_and_paths_follow_profile_rules() {
        let home = Path::new("/Users/tester");
        assert_eq!(label_for_profile("default"), "io.farwing.host");
        assert_eq!(label_for_profile("dev-smoke"), "io.farwing.host.dev-smoke");
        assert_eq!(
            plist_path_in(home, "default"),
            PathBuf::from("/Users/tester/Library/LaunchAgents/io.farwing.host.plist")
        );
        assert_eq!(
            plist_path_in(home, "dev-smoke"),
            PathBuf::from("/Users/tester/Library/LaunchAgents/io.farwing.host.dev-smoke.plist")
        );
        assert_eq!(
            log_dir_in(home, "default"),
            PathBuf::from("/Users/tester/Library/Logs/Farwing")
        );
        assert_eq!(
            log_dir_in(home, "dev-smoke"),
            PathBuf::from("/Users/tester/Library/Logs/Farwing/profiles/dev-smoke")
        );
    }

    #[test]
    fn app_bundle_detection_distinguishes_packaged_and_dev_binaries() {
        assert!(is_app_bundle_binary(Path::new(
            "/Applications/Farwing.app/Contents/MacOS/Farwing"
        )));
        assert!(!is_app_bundle_binary(Path::new(
            "/Users/tester/farwing/target/debug/Farwing"
        )));
    }

    #[test]
    fn rendered_plist_escapes_xml_and_passes_plutil_lint() {
        let opts = InstallOptions {
            binary: PathBuf::from("/Applications/Farwing & Co.app/Contents/MacOS/Farwing"),
            profile: "dev-1".to_owned(),
            serverless: true,
            port: Some(28890),
            no_start: true,
        };
        let log_dir = Path::new("/Users/tester/Library/Logs/Farwing/profiles/dev-1");
        let xml = render_plist(&opts, log_dir).expect("render plist");

        assert!(xml.contains("<string>io.farwing.host.dev-1</string>"));
        assert!(xml.contains(
            "<string>/Applications/Farwing &amp; Co.app/Contents/MacOS/Farwing</string>"
        ));
        assert!(xml.contains("<string>--profile</string>"));
        assert!(xml.contains("<string>dev-1</string>"));
        assert!(xml.contains("<string>host</string>"));
        assert!(xml.contains("<string>--allow</string>"));
        assert!(xml.contains("<string>--serverless</string>"));
        assert!(xml.contains("<string>--port</string>"));
        assert!(xml.contains("<string>28890</string>"));
        assert!(xml.contains("<key>FARWING_PROFILE</key>"));
        assert!(xml.contains("<key>LimitLoadToSessionType</key>\n    <string>Aqua</string>"));
        assert!(xml.contains("<key>ProcessType</key>\n    <string>Interactive</string>"));
        assert!(xml.contains("<key>SuccessfulExit</key>\n        <false/>"));

        let tmp = std::env::temp_dir().join(format!(
            "farwing-plist-test-{}.plist",
            std::process::id()
        ));
        fs::write(&tmp, xml.as_bytes()).expect("write temp plist");
        let status = Command::new("/usr/bin/plutil")
            .args(["-lint", "-s"])
            .arg(&tmp)
            .status()
            .expect("invoke plutil");
        let _ = fs::remove_file(&tmp);
        assert!(status.success(), "plutil -lint rejected generated plist");
    }

    #[test]
    fn parse_launchctl_print_extracts_runtime_fields() {
        let sample = "\
gui/501/io.farwing.host = {
    active count = 1
    state = running
    pid = 42195
    last exit code = (never exited)
}
";
        let (state, pid, last_exit) = parse_launchctl_print(sample);
        assert_eq!(state.as_deref(), Some("running"));
        assert_eq!(pid, Some(42195));
        assert_eq!(last_exit.as_deref(), Some("(never exited)"));
    }
}

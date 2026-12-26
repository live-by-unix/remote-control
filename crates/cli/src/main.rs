//! `remote-control` command-line interface.
//!
//! Subcommands: serve, install, start, stop, restart, status, doctor,
//! update, uninstall.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use common::ServerConfig;
use std::path::PathBuf;
use std::process::Stdio;

#[derive(Parser)]
#[command(
    name = "remote-control",
    version,
    about = "Self-hosted dashboard for managing Devin CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the server in the foreground (used by services).
    Serve {
        /// Override bind host.
        #[arg(long)]
        host: Option<String>,
        /// Override port.
        #[arg(long)]
        port: Option<u16>,
    },
    /// Install Remote-Control: detect Devin CLI, init database, install service.
    Install {
        /// Skip service installation.
        #[arg(long)]
        no_service: bool,
    },
    /// Start the background server.
    Start,
    /// Stop the background server.
    Stop,
    /// Restart the background server.
    Restart,
    /// Show server status.
    Status,
    /// Diagnose the installation.
    Doctor,
    /// Show update instructions / check for newer release.
    Update,
    /// Uninstall. Keeps data unless --purge is passed.
    Uninstall {
        /// Also delete all Remote-Control data (database, config, sessions).
        #[arg(long)]
        purge: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "remote_control=info".into()),
        )
        .init();

    let cli = Cli::parse();
    let cmd = cli.command.unwrap_or(Commands::Status);
    match cmd {
        Commands::Serve { host, port } => serve(host, port).await,
        Commands::Install { no_service } => install(no_service).await,
        Commands::Start => start(),
        Commands::Stop => stop(),
        Commands::Restart => {
            stop()?;
            start()
        }
        Commands::Status => status().await,
        Commands::Doctor => doctor().await,
        Commands::Update => update(),
        Commands::Uninstall { purge } => uninstall(purge).await,
    }
}

fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("remote-control"))
}

async fn serve(host: Option<String>, port: Option<u16>) -> Result<()> {
    let mut config = ServerConfig::load();
    if let Some(h) = host {
        config.host = h;
    }
    if let Some(p) = port {
        config.port = p;
    }
    config.save().ok();

    std::fs::create_dir_all(common::data_dir())?;
    std::fs::create_dir_all(common::logs_dir())?;

    let db_path = common::database_path();
    let db = database::Db::connect(&db_path).await?;

    let devin = common::find_devin_binary(&config.devin_binary)
        .ok_or_else(|| anyhow::anyhow!(
            "Devin CLI not found. Install it from https://docs.devin.ai/cli or set devin_binary in {}",
            common::config_path().display()
        ))?;
    tracing::info!("using devin binary: {}", devin.display());

    let adapter = std::sync::Arc::new(devin_adapter::DevinAdapter::new(
        db.clone(),
        devin,
        config.devin_args.clone(),
    ));
    let app = server::build_app(db, adapter, config.clone()).await;

    let addr: std::net::SocketAddr = config.bind_addr().parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(
        "remote-control {} listening on http://{}",
        common::VERSION,
        config.bind_addr()
    );

    // Write pidfile.
    let pid_path = common::pid_path();
    let _ = std::fs::write(&pid_path, std::process::id().to_string());

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    let _ = std::fs::remove_file(&pid_path);
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = terminate => {} }
}

async fn install(no_service: bool) -> Result<()> {
    println!("Remote-Control installer v{}", common::VERSION);
    println!("Data directory: {}", common::data_dir().display());

    // 1. Detect OS/arch.
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    println!("Platform: {os} {arch}");
    match (os, arch) {
        ("macos", "aarch64")
        | ("macos", "x86_64")
        | ("linux", "x86_64")
        | ("linux", "aarch64")
        | ("windows", "x86_64") => {}
        _ => println!("  ! warning: untested platform combination {os}/{arch}"),
    }

    // 2. Locate Devin CLI.
    let config = ServerConfig::load();
    match common::find_devin_binary(&config.devin_binary) {
        Some(p) => println!("Devin CLI found: {}", p.display()),
        None => println!("  ! Devin CLI not found on PATH. Install it first (https://docs.devin.ai/cli), then re-run install."),
    }

    // 3. Initialize database.
    let db = database::Db::connect(&common::database_path()).await?;
    println!(
        "Database initialized: {}",
        common::database_path().display()
    );

    // Auto-register the current directory's parents? No — user adds workspaces via UI.
    // Register home dir as a sensible default workspace.
    if let Some(home) = dirs::home_dir() {
        let home_s = home.display().to_string();
        let exists = db.get_workspace_by_path(&home_s).await?;
        if exists.is_none() {
            db.add_workspace("Home", &home_s).await?;
            println!("Registered default workspace: {home_s}");
        }
    }
    drop(db);

    // 4. Save config.
    config.save()?;

    if no_service {
        println!("Service installation skipped (--no-service).");
    } else {
        install_service()?;
    }

    println!("\nNext steps:");
    println!("  remote-control start      # start the server");
    println!("  remote-control status     # check status");
    println!(
        "  open http://127.0.0.1:{}  # complete first-run setup in the browser",
        config.port
    );
    Ok(())
}

fn service_paths() -> (PathBuf, String) {
    #[cfg(target_os = "macos")]
    {
        let home = dirs::home_dir().unwrap_or_default();
        (
            home.join("Library/LaunchAgents/com.remote-control.server.plist"),
            format!("gui/{}", user_id()),
        )
    }
    #[cfg(target_os = "linux")]
    {
        let cfg = dirs::config_dir().unwrap_or_default();
        (
            cfg.join("systemd/user/remote-control.service"),
            String::new(),
        )
    }
    #[cfg(windows)]
    {
        let appdata = dirs::config_dir().unwrap_or_default();
        (
            appdata.join("remote-control").join("remote-control.bat"),
            String::new(),
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        (PathBuf::from("remote-control.service"), String::new())
    }
}

#[cfg(target_os = "macos")]
fn user_id() -> u32 {
    // Avoid a libc dep: read from env is unreliable; use `id -u` fallback below.
    // We implement via std::process instead.
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(0)
}

fn install_service() -> Result<()> {
    let exe = exe_path();
    let (path, domain) = service_paths();
    #[cfg(target_os = "macos")]
    {
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.remote-control.server</string>
  <key>ProgramArguments</key>
  <array><string>{}</string><string>serve</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>{}</string>
  <key>StandardErrorPath</key><string>{}</string>
</dict>
</plist>"#,
            exe.display(),
            common::logs_dir().join("launchd.out.log").display(),
            common::logs_dir().join("launchd.err.log").display(),
        );
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, plist)?;
        let uid = user_id();
        let status = std::process::Command::new("launchctl")
            .args([
                "bootstrap",
                &format!("gui/{uid}"),
                &path.display().to_string(),
            ])
            .status()?;
        if !status.success() {
            println!(
                "  ! launchctl bootstrap failed; try: launchctl load {}",
                path.display()
            );
        } else {
            println!("Installed LaunchAgent: {}", path.display());
        }
    }
    #[cfg(target_os = "linux")]
    {
        let unit = format!(
            "[Unit]\nDescription=Remote-Control server\nAfter=network.target\n\n[Service]\nExecStart={} serve\nRestart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n",
            exe.display()
        );
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, unit)?;
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "enable", "--now", "remote-control.service"])
            .status();
        println!("Installed systemd user service: {}", path.display());
        println!("  (enable lingering for boot persistence: loginctl enable-linger $USER)");
    }
    #[cfg(windows)]
    {
        // No privileged service: write a startup batch and register via schtasks.
        let bat = format!("@echo off\r\nstart \"\" \"{}\" serve\r\n", exe.display());
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, bat)?;
        let _ = std::process::Command::new("schtasks")
            .args([
                "/Create",
                "/TN",
                "RemoteControl",
                "/TR",
                &path.display().to_string(),
                "/SC",
                "ONLOGON",
                "/F",
            ])
            .status();
        println!(
            "Registered logon task 'RemoteControl' -> {}",
            path.display()
        );
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        println!(
            "  ! No service integration for this platform; use `remote-control serve` or `start`."
        );
    }
    let _ = domain;
    Ok(())
}

/// Returns true when a platform service unit was installed by `install`.
fn service_installed() -> bool {
    let (path, _) = service_paths();
    path.exists()
}

/// Start via the platform service manager when installed; otherwise fall
/// back to spawning `serve` directly.
fn start() -> Result<()> {
    let pid_path = common::pid_path();
    if let Ok(pid) = std::fs::read_to_string(&pid_path) {
        if let Ok(pid) = pid.trim().parse::<u32>() {
            if pid_alive(pid) {
                println!("Already running (pid {pid}).");
                return Ok(());
            }
        }
    }
    #[cfg(target_os = "macos")]
    if service_installed() {
        let (_, domain) = service_paths();
        let label = "com.remote-control.server";
        // kickstart works whether the job is loaded-and-stopped or running;
        // bootstrap covers the not-yet-loaded case.
        let kick = std::process::Command::new("launchctl")
            .args(["kickstart", "-k", &format!("{domain}/{label}")])
            .status();
        if matches!(kick, Ok(s) if s.success()) {
            println!("Started remote-control service ({domain}/{label}).");
            println!("Dashboard: http://127.0.0.1:{}", ServerConfig::load().port);
            return Ok(());
        }
        let (plist, _) = service_paths();
        let boot = std::process::Command::new("launchctl")
            .args(["bootstrap", &domain, &plist.display().to_string()])
            .status();
        if matches!(boot, Ok(s) if s.success()) {
            println!("Bootstrapped remote-control service.");
            println!("Dashboard: http://127.0.0.1:{}", ServerConfig::load().port);
            return Ok(());
        }
        println!("  ! launchctl failed; falling back to foreground spawn.");
    }
    #[cfg(target_os = "linux")]
    if service_installed() {
        let st = std::process::Command::new("systemctl")
            .args(["--user", "start", "remote-control.service"])
            .status();
        if matches!(st, Ok(s) if s.success()) {
            println!("Started remote-control.service (systemd user).");
            println!("Dashboard: http://127.0.0.1:{}", ServerConfig::load().port);
            return Ok(());
        }
        println!("  ! systemctl start failed; falling back to foreground spawn.");
    }
    let exe = exe_path();
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(common::logs_dir().join("server.log"))?;
    let log_err = log.try_clone()?;
    std::fs::create_dir_all(common::logs_dir())?;
    let child = std::process::Command::new(exe)
        .arg("serve")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .spawn()
        .context("failed to spawn remote-control serve")?;
    std::fs::write(&pid_path, child.id().to_string())?;
    println!("Started remote-control (pid {}).", child.id());
    println!("Dashboard: http://127.0.0.1:{}", ServerConfig::load().port);
    Ok(())
}

fn stop() -> Result<()> {
    // Prefer the service manager: launchd KeepAlive would respawn a plain
    // SIGTERM, and systemd Restart=on-failure would too.
    #[cfg(target_os = "macos")]
    if service_installed() {
        let (_, domain) = service_paths();
        let _ = std::process::Command::new("launchctl")
            .args(["bootout", &format!("{domain}/com.remote-control.server")])
            .status();
        let pid_path = common::pid_path();
        let _ = std::fs::remove_file(&pid_path);
        println!("Stopped remote-control service.");
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if service_installed() {
        let st = std::process::Command::new("systemctl")
            .args(["--user", "stop", "remote-control.service"])
            .status();
        if matches!(st, Ok(s) if s.success()) {
            let _ = std::fs::remove_file(common::pid_path());
            println!("Stopped remote-control.service.");
            return Ok(());
        }
    }
    let pid_path = common::pid_path();
    let Ok(pid_s) = std::fs::read_to_string(&pid_path) else {
        println!("Not running (no pidfile).");
        return Ok(());
    };
    let pid: u32 = pid_s.trim().parse()?;
    if !pid_alive(pid) {
        let _ = std::fs::remove_file(&pid_path);
        println!("Not running (stale pidfile removed).");
        return Ok(());
    }
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .arg(pid.to_string())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T"])
            .status();
    }
    // Wait briefly for exit.
    for _ in 0..50 {
        if !pid_alive(pid) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = std::fs::remove_file(&pid_path);
    println!("Stopped remote-control.");
    Ok(())
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}")])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

async fn status() -> Result<()> {
    let config = ServerConfig::load();
    let pid_path = common::pid_path();
    let running_pid = std::fs::read_to_string(&pid_path)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|p| pid_alive(*p));
    let addr = config.bind_addr();
    let tcp_ok = tokio::net::TcpStream::connect(&addr).await.is_ok();
    println!("Remote-Control v{}", common::VERSION);
    println!("  bind:      {addr}");
    println!(
        "  pid:       {}",
        running_pid
            .map(|p| p.to_string())
            .unwrap_or_else(|| "-".into())
    );
    println!("  port open: {tcp_ok}");
    println!("  data dir:  {}", common::data_dir().display());
    if tcp_ok {
        // Try a real HTTP health check.
        if let Ok(mut s) = tokio::net::TcpStream::connect(&addr).await {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let req =
                format!("GET /api/health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
            let _ = s.write_all(req.as_bytes()).await;
            let mut buf = vec![0u8; 4096];
            if let Ok(n) = s.read(&mut buf).await {
                let text = String::from_utf8_lossy(&buf[..n]);
                if let Some(body) = text.split("\r\n\r\n").nth(1) {
                    println!("  health:    {}", body.trim());
                }
            }
        }
    }
    match common::find_devin_binary(&config.devin_binary) {
        Some(p) => println!("  devin cli: {}", p.display()),
        None => println!("  devin cli: NOT FOUND"),
    }
    Ok(())
}

async fn doctor() -> Result<()> {
    println!("Remote-Control doctor v{}", common::VERSION);
    let mut ok = true;
    let mut check = |name: &str, good: bool, detail: String| {
        println!(
            "  [{}] {} — {}",
            if good { "ok" } else { "FAIL" },
            name,
            detail
        );
        if !good {
            ok = false;
        }
    };

    check(
        "platform",
        cfg!(any(target_os = "macos", target_os = "linux", windows)),
        format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
    );

    let config = ServerConfig::load();
    let devin = common::find_devin_binary(&config.devin_binary);
    check(
        "devin cli",
        devin.is_some(),
        devin
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "not found on PATH".into()),
    );
    if let Some(d) = &devin {
        let out = tokio::process::Command::new(d)
            .arg("--version")
            .output()
            .await;
        match out {
            Ok(o) => check(
                "devin version",
                o.status.success(),
                String::from_utf8_lossy(&o.stdout).trim().to_string(),
            ),
            Err(e) => check("devin version", false, e.to_string()),
        }
    }

    let db_path = common::database_path();
    match database::Db::connect(&db_path).await {
        Ok(db) => {
            let users = db.user_count().await.unwrap_or(0);
            check(
                "database",
                true,
                format!("{} ({} user(s))", db_path.display(), users),
            );
        }
        Err(e) => check("database", false, format!("{}: {}", db_path.display(), e)),
    }

    let addr = config.bind_addr();
    let port_free = tokio::net::TcpListener::bind(&addr).await.is_ok();
    if port_free {
        println!("  [ok] port {addr} available");
    } else {
        // Could be our own server — distinguish via pidfile.
        let ours = std::fs::read_to_string(common::pid_path())
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(pid_alive)
            .unwrap_or(false);
        check(
            "port",
            ours,
            format!(
                "{addr} in use{}",
                if ours { " (by remote-control)" } else { "" }
            ),
        );
    }

    let data_dir = common::data_dir();
    check(
        "data dir",
        data_dir.is_dir() || std::fs::create_dir_all(&data_dir).is_ok(),
        data_dir.display().to_string(),
    );

    if !ok {
        bail!("doctor found problems");
    }
    println!("All checks passed.");
    Ok(())
}

fn update() -> Result<()> {
    println!("Remote-Control v{}", common::VERSION);
    println!("Update channels:");
    println!("  - Prebuilt binaries: https://github.com/live-by-unix/remote-control/releases");
    println!("  - From source:       cargo install --git https://github.com/live-by-unix/remote-control remote-control");
    println!("  - Check latest:      curl -s https://api.github.com/repos/live-by-unix/remote-control/releases/latest");
    println!("\nTo update: stop the server, replace the binary (or reinstall), then `remote-control start`.");
    println!(
        "The database schema is forward-compatible; backups are automatic before config writes."
    );
    Ok(())
}

async fn uninstall(purge: bool) -> Result<()> {
    stop()?;
    // Remove service registration.
    let (path, _) = service_paths();
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("launchctl")
            .args([
                "bootout",
                &format!("gui/{}/com.remote-control.server", user_id()),
            ])
            .status();
        let _ = std::fs::remove_file(&path);
        println!("Removed LaunchAgent.");
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "disable", "--now", "remote-control.service"])
            .status();
        let _ = std::fs::remove_file(&path);
        println!("Removed systemd user service.");
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("schtasks")
            .args(["/Delete", "/TN", "RemoteControl", "/F"])
            .status();
        let _ = std::fs::remove_file(&path);
        println!("Removed logon task.");
    }
    if purge {
        let dir = common::data_dir();
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
            println!("Removed data directory: {}", dir.display());
        }
    } else {
        println!(
            "Data kept at {} (use --purge to delete).",
            common::data_dir().display()
        );
    }
    println!("Uninstall complete.");
    Ok(())
}

#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
#![deny(unsafe_code)]

mod tray;

use std::net::SocketAddr;

use anyhow::Context;
use gestao_comercial_core::infrastructure::config::AppConfig;
use gestao_comercial_core::infrastructure::logging;
use gestao_comercial_server::{serve, ServerConfig};

fn main() -> anyhow::Result<()> {
    let app_config = AppConfig::local_default();
    let _log_guard =
        logging::init(&app_config.log_dir).context("falha ao iniciar logs do servidor")?;
    std::panic::set_hook(Box::new(|info| {
        tracing::error!(panic = %info, "pânico no servidor");
    }));

    let bind_raw =
        std::env::var("GESTAO_SERVER_BIND").unwrap_or_else(|_| "0.0.0.0:8080".to_owned());
    let bind_addr: SocketAddr = bind_raw
        .parse()
        .with_context(|| format!("endereço de bind inválido: {bind_raw}"))?;

    let config = ServerConfig {
        bind_addr,
        backup_dir: app_config.backup_dir(),
        database_path: app_config.database_path,
        log_dir: app_config.log_dir,
        bootstrap_admin_user: std::env::var("GESTAO_ADMIN_USER")
            .unwrap_or_else(|_| "admin".to_owned()),
        bootstrap_admin_password: std::env::var("GESTAO_ADMIN_PASSWORD")
            .unwrap_or_else(|_| "admin123".to_owned()),
    };

    let headless = std::env::args().any(|arg| arg == "--headless")
        || std::env::var("GESTAO_SERVER_HEADLESS")
            .map(|value| matches!(value.trim(), "1" | "true" | "TRUE"))
            .unwrap_or(false);

    if headless {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .context("falha ao iniciar runtime assíncrono")?;
        return runtime.block_on(serve(config));
    }

    tray::run_with_tray(config)
}

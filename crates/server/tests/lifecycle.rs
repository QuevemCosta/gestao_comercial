use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use gestao_comercial_server::{create_offline_backup, RunningServer, ServerConfig};

fn temp_config(port: u16) -> (std::path::PathBuf, ServerConfig) {
    let base = std::env::temp_dir().join(format!("gestao_lifecycle_{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&base).unwrap();
    let config = ServerConfig {
        bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
        database_path: base.join("gestao.db"),
        backup_dir: base.join("backups"),
        log_dir: base.join("logs"),
        bootstrap_admin_user: "admin".to_owned(),
        bootstrap_admin_password: "admin123".to_owned(),
    };
    (base, config)
}

#[tokio::test]
async fn start_backup_stop_and_restart_on_same_port() {
    let (base, config) = temp_config(0);

    // 1. Inicia o servidor
    let running = RunningServer::start(config.clone()).await.unwrap();
    let addr = running.bind_addr();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let health = client
        .get(format!("http://{addr}/api/v1/health"))
        .send()
        .await
        .unwrap();
    assert!(health.status().is_success());

    // 2. Realiza backup com o servidor ativo
    let bkp1 = running.create_backup().await.unwrap();
    assert!(bkp1.exists());

    // 3. Para o servidor graciosamente
    running.stop().await.unwrap();

    // Confirma que a porta não aceita mais conexões
    let after_stop = client.get(format!("http://{addr}/api/v1/health")).send().await;
    assert!(after_stop.is_err());

    // 4. Backup offline (com servidor parado) — espera 1s para não colidir timestamp
    tokio::time::sleep(Duration::from_secs(1)).await;
    let bkp2 = create_offline_backup(&config).await.unwrap();
    assert!(bkp2.exists());
    assert_ne!(bkp1, bkp2);

    // 5. Reinicia na mesma porta
    let mut restart_config = config;
    restart_config.bind_addr = addr;
    let restarted = RunningServer::start(restart_config).await.unwrap();
    assert_eq!(restarted.bind_addr(), addr);

    let health_after = client
        .get(format!("http://{addr}/api/v1/health"))
        .send()
        .await
        .unwrap();
    assert!(health_after.status().is_success());

    restarted.stop().await.unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

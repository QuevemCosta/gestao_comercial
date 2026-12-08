#![deny(unsafe_code)]

pub mod auth;
pub mod error;
pub mod idempotency;
pub mod rate_limit;
pub mod routes;
pub mod routes_extended;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, Request};
use axum::Router;
use chrono::Local;
use gestao_comercial_core::application::error::AppError;
use gestao_comercial_core::infrastructure::auth_store;
use gestao_comercial_core::infrastructure::backup;
use gestao_comercial_core::infrastructure::database::SqlitePool;
use gestao_comercial_protocol::ServerEvent;
use tokio::sync::{broadcast, watch};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;

use crate::rate_limit::LoginRateLimiter;

const SSE_CHANNEL_CAPACITY: usize = 256;
const GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(3600);
const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024; // 1 MiB

/// Estado compartilhado pelo servidor Axum.
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub backup_dir: PathBuf,
    pub events: broadcast::Sender<ServerEvent>,
    pub shutdown: watch::Sender<bool>,
    pub login_limiter: LoginRateLimiter,
}

impl AppState {
    pub fn new(pool: SqlitePool, backup_dir: PathBuf) -> Self {
        let (shutdown, _) = watch::channel(false);
        Self::with_shutdown(pool, backup_dir, shutdown)
    }

    pub fn with_shutdown(
        pool: SqlitePool,
        backup_dir: PathBuf,
        shutdown: watch::Sender<bool>,
    ) -> Self {
        let (events, _) = broadcast::channel(SSE_CHANNEL_CAPACITY);
        Self {
            pool,
            backup_dir,
            events,
            shutdown,
            login_limiter: LoginRateLimiter::default(),
        }
    }
}

/// Configuração de inicialização do servidor da loja.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub database_path: PathBuf,
    pub backup_dir: PathBuf,
    pub log_dir: PathBuf,
    pub bootstrap_admin_user: String,
    pub bootstrap_admin_password: String,
}

/// Instância ativa do servidor HTTP com controle de parada graciosa e backup manual.
pub struct RunningServer {
    bind_addr: SocketAddr,
    pool: SqlitePool,
    backup_dir: PathBuf,
    shutdown_tx: watch::Sender<bool>,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl RunningServer {
    /// Inicializa banco, restauração pendente, admin inicial, backup diário e inicia o servidor HTTP em segundo plano.
    pub async fn start(config: ServerConfig) -> anyhow::Result<Self> {
        let now = Local::now().naive_local();
        if let Ok(Some(previous)) = backup::apply_pending_restore(&config.database_path, now) {
            tracing::info!(
                previous = %previous.display(),
                "backup restaurado na inicialização do servidor"
            );
        }

        let pool = SqlitePool::open(&config.database_path).with_context(|| {
            format!(
                "falha ao abrir pool SQLite em {}",
                config.database_path.display()
            )
        })?;

        // Garante usuário administrador inicial se o banco ainda não tiver usuários.
        let admin_user = config.bootstrap_admin_user.clone();
        let admin_pass = config.bootstrap_admin_password.clone();
        pool.write(|db| {
            if let Some(created) = auth_store::ensure_bootstrap_admin(
                db.connection_mut(),
                &admin_user,
                "Administrador",
                &admin_pass,
                now,
            )? {
                tracing::warn!(
                    username = %created.username(),
                    "usuário administrador inicial criado — altere a senha padrão após o primeiro acesso"
                );
            }
            Ok(())
        })
        .map_err(|err| anyhow::anyhow!("falha no bootstrap do administrador: {err}"))?;

        // Backup diário automático e limpeza inicial de sessões/idempotência vencidas.
        let backup_dir = config.backup_dir.clone();
        if let Err(err) = pool.write(|db| {
            backup::ensure_daily_backup(db.connection(), &backup_dir, now)
                .map_err(|e| AppError::Storage(e.to_string()))?;
            let (sessions, keys) = auth_store::purge_expired_records(db.connection(), now)?;
            if sessions > 0 || keys > 0 {
                tracing::info!(
                    sessoes = sessions,
                    chaves_idempotencia = keys,
                    "limpeza inicial de registros expirados concluída"
                );
            }
            Ok(())
        }) {
            tracing::error!(%err, "falha na manutenção inicial do servidor");
        }

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let state = AppState::with_shutdown(
            pool.clone(),
            config.backup_dir.clone(),
            shutdown_tx.clone(),
        );
        let app = build_router(state);

        let listener = tokio::net::TcpListener::bind(config.bind_addr)
            .await
            .with_context(|| format!("falha ao escutar em {}", config.bind_addr))?;
        let bound_addr = listener.local_addr().unwrap_or(config.bind_addr);
        tracing::info!(addr = %bound_addr, "gestao_servidor escutando na rede");

        // Tarefa periódica de manutenção (backup na virada do dia + limpeza de registros vencidos).
        let maint_pool = pool.clone();
        let maint_backup_dir = config.backup_dir.clone();
        let mut maint_shutdown = shutdown_rx.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(MAINTENANCE_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await; // consome tick imediato (já executado no boot)
            loop {
                tokio::select! {
                    changed = maint_shutdown.changed() => {
                        if changed.is_err() || *maint_shutdown.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        let pool = maint_pool.clone();
                        let dir = maint_backup_dir.clone();
                        let now = Local::now().naive_local();
                        let _ = tokio::task::spawn_blocking(move || {
                            if let Err(err) = pool.write(|db| {
                                if let Some(created) = backup::ensure_daily_backup(db.connection(), &dir, now)
                                    .map_err(|e| AppError::Storage(e.to_string()))?
                                {
                                    tracing::info!(
                                        arquivo = %created.display(),
                                        "backup diário automático criado em segundo plano"
                                    );
                                }
                                let (sessions, keys) =
                                    auth_store::purge_expired_records(db.connection(), now)?;
                                if sessions > 0 || keys > 0 {
                                    tracing::info!(
                                        sessoes = sessions,
                                        chaves_idempotencia = keys,
                                        "limpeza periódica de registros expirados concluída"
                                    );
                                }
                                Ok(())
                            }) {
                                tracing::error!(%err, "falha na manutenção periódica do servidor");
                            }
                        })
                        .await;
                    }
                }
            }
        });

        let mut shutdown_wait = shutdown_rx;
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    if *shutdown_wait.borrow() {
                        return;
                    }
                    while shutdown_wait.changed().await.is_ok() {
                        if *shutdown_wait.borrow() {
                            break;
                        }
                    }
                })
                .await
                .context("falha no loop HTTP do servidor")?;
            Ok(())
        });

        Ok(Self {
            bind_addr: bound_addr,
            pool,
            backup_dir: config.backup_dir,
            shutdown_tx,
            task,
        })
    }

    pub fn bind_addr(&self) -> SocketAddr {
        self.bind_addr
    }

    /// Executa um backup manual consistente usando o pool ativo do servidor.
    pub async fn create_backup(&self) -> anyhow::Result<PathBuf> {
        let pool = self.pool.clone();
        let dir = self.backup_dir.clone();
        let now = Local::now().naive_local();

        tokio::task::spawn_blocking(move || {
            pool.write(|db| {
                backup::create_backup(db.connection(), &dir, now)
                    .map_err(|err| AppError::Storage(err.to_string()))
            })
            .map_err(|err| anyhow::anyhow!("falha ao criar backup: {err}"))
        })
        .await
        .context("falha interna ao aguardar tarefa de backup")?
    }

    /// Aguarda o encerramento do servidor.
    pub async fn wait(self) -> anyhow::Result<()> {
        self.task
            .await
            .context("falha ao aguardar encerramento do servidor")?
    }

    /// Encerra o servidor graciosamente, fechando conexões SSE e liberando a porta.
    pub async fn stop(mut self) -> anyhow::Result<()> {
        tracing::info!(addr = %self.bind_addr, "encerrando gestao_servidor");
        let _ = self.shutdown_tx.send(true);

        match tokio::time::timeout(GRACEFUL_SHUTDOWN_TIMEOUT, &mut self.task).await {
            Ok(joined) => {
                let res = joined.context("falha ao aguardar parada do servidor")?;
                res?;
            }
            Err(_) => {
                tracing::warn!(
                    "tempo limite de parada graciosa excedido; forçando encerramento de conexões pendentes"
                );
                self.task.abort();
                let _ = self.task.await;
            }
        }
        tracing::info!("gestao_servidor parado");
        Ok(())
    }
}

/// Realiza um backup manual mesmo quando o servidor HTTP está parado.
pub async fn create_offline_backup(config: &ServerConfig) -> anyhow::Result<PathBuf> {
    let db_path = config.database_path.clone();
    let dir = config.backup_dir.clone();
    let now = Local::now().naive_local();

    tokio::task::spawn_blocking(move || {
        let pool = SqlitePool::open(&db_path)
            .with_context(|| format!("falha ao abrir banco em {}", db_path.display()))?;
        pool.write(|db| {
            backup::create_backup(db.connection(), &dir, now)
                .map_err(|err| AppError::Storage(err.to_string()))
        })
        .map_err(|err| anyhow::anyhow!("falha ao criar backup: {err}"))
    })
    .await
    .context("falha interna ao aguardar tarefa de backup")?
}

/// Monta o `Router` completo com CORS restritivo, limite de corpo, tracing sanitizado e rotas v1.
pub fn build_router(state: AppState) -> Router {
    // Tracing sanitizado: registra apenas método e path (nunca query string, evitando vazar `?token=`).
    let trace_layer = TraceLayer::new_for_http().make_span_with(|request: &Request<_>| {
        tracing::info_span!(
            "http_request",
            method = %request.method(),
            path = %request.uri().path(),
        )
    });

    let mut router = routes::api_router()
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(trace_layer);

    // CORS só é habilitado para origens explicitamente autorizadas via `GESTAO_CORS_ORIGIN`.
    if let Ok(raw_origins) = std::env::var("GESTAO_CORS_ORIGIN") {
        let origins: Vec<HeaderValue> = raw_origins
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .filter_map(|s| HeaderValue::from_str(s).ok())
            .collect();
        if !origins.is_empty() {
            let cors = CorsLayer::new()
                .allow_origin(AllowOrigin::list(origins))
                .allow_methods([
                    axum::http::Method::GET,
                    axum::http::Method::POST,
                    axum::http::Method::PUT,
                    axum::http::Method::PATCH,
                    axum::http::Method::DELETE,
                ])
                .allow_headers([
                    axum::http::header::AUTHORIZATION,
                    axum::http::header::CONTENT_TYPE,
                    axum::http::HeaderName::from_static("idempotency-key"),
                ]);
            router = router.layer(cors);
        }
    }

    router.with_state(state)
}

/// Inicializa banco, restauração pendente, admin inicial, backup diário e inicia o servidor HTTP.
pub async fn serve(config: ServerConfig) -> anyhow::Result<()> {
    let running = RunningServer::start(config).await?;
    running.wait().await
}

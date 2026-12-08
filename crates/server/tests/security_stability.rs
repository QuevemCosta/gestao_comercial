use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Local};
use gestao_comercial_core::infrastructure::{auth_store, database::Database};
use gestao_comercial_protocol::{
    ChangePasswordRequest, LoginRequest, LoginResponse, StockMovementRequest, UpsertProductRequest,
};
use gestao_comercial_server::{RunningServer, ServerConfig};
use reqwest::StatusCode;
use uuid::Uuid;

fn temp_config() -> (std::path::PathBuf, ServerConfig) {
    let base = std::env::temp_dir().join(format!("gestao_sec_{}", Uuid::now_v7()));
    std::fs::create_dir_all(&base).unwrap();
    let config = ServerConfig {
        bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        database_path: base.join("gestao.db"),
        backup_dir: base.join("backups"),
        log_dir: base.join("logs"),
        bootstrap_admin_user: "admin".to_owned(),
        bootstrap_admin_password: "admin123".to_owned(),
    };
    (base, config)
}

#[tokio::test]
async fn change_password_revokes_other_sessions_but_keeps_current() {
    let (base, config) = temp_config();
    let server = RunningServer::start(config).await.unwrap();
    let base_url = format!("http://{}", server.bind_addr());
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();

    // Terminal A e Terminal B fazem login com o mesmo usuário
    let login_a: LoginResponse = http
        .post(format!("{base_url}/api/v1/auth/login"))
        .json(&LoginRequest {
            username: "admin".to_owned(),
            password: "admin123".to_owned(),
            client_name: "Terminal-A".to_owned(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let login_b: LoginResponse = http
        .post(format!("{base_url}/api/v1/auth/login"))
        .json(&LoginRequest {
            username: "admin".to_owned(),
            password: "admin123".to_owned(),
            client_name: "Terminal-B".to_owned(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Terminal A altera a senha
    let change_resp = http
        .post(format!("{base_url}/api/v1/auth/change-password"))
        .bearer_auth(&login_a.token)
        .json(&ChangePasswordRequest {
            current_password: "admin123".to_owned(),
            new_password: "novaSenha123".to_owned(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(change_resp.status(), StatusCode::NO_CONTENT);

    // Terminal A continua autenticado (/me usa find_user_by_id)
    let me_a = http
        .get(format!("{base_url}/api/v1/auth/me"))
        .bearer_auth(&login_a.token)
        .send()
        .await
        .unwrap();
    assert_eq!(me_a.status(), StatusCode::OK);

    // Terminal B foi revogado imediatamente
    let me_b = http
        .get(format!("{base_url}/api/v1/auth/me"))
        .bearer_auth(&login_b.token)
        .send()
        .await
        .unwrap();
    assert_eq!(me_b.status(), StatusCode::UNAUTHORIZED);

    server.stop().await.unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn login_rate_limiter_blocks_after_five_failed_attempts() {
    let (base, config) = temp_config();
    let server = RunningServer::start(config).await.unwrap();
    let base_url = format!("http://{}", server.bind_addr());
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();

    for _ in 0..5 {
        let resp = http
            .post(format!("{base_url}/api/v1/auth/login"))
            .json(&LoginRequest {
                username: "admin".to_owned(),
                password: "errada".to_owned(),
                client_name: "attacker".to_owned(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    // 6ª tentativa deve ser bloqueada com 429 Too Many Requests
    let blocked = http
        .post(format!("{base_url}/api/v1/auth/login"))
        .json(&LoginRequest {
            username: "admin".to_owned(),
            password: "admin123".to_owned(),
            client_name: "attacker".to_owned(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);

    server.stop().await.unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn idempotency_key_conflict_and_created_by_populated() {
    let (base, config) = temp_config();
    let db_path = config.database_path.clone();
    let server = RunningServer::start(config).await.unwrap();
    let base_url = format!("http://{}", server.bind_addr());
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();

    let login: LoginResponse = http
        .post(format!("{base_url}/api/v1/auth/login"))
        .json(&LoginRequest {
            username: "admin".to_owned(),
            password: "admin123".to_owned(),
            client_name: "Caixa-1".to_owned(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Cria produto
    let product: serde_json::Value = http
        .post(format!("{base_url}/api/v1/products"))
        .bearer_auth(&login.token)
        .json(&UpsertProductRequest {
            sku: "SEC-001".to_owned(),
            name: "Produto Teste Segurança".to_owned(),
            description: String::new(),
            category_id: None,
            purchase_price_cents: 1000,
            sale_price_cents: 2500,
            min_stock: 1,
            unit: "un".to_owned(),
            expected_version: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let product_id = Uuid::parse_str(product["id"].as_str().unwrap()).unwrap();

    // Registra entrada de estoque com Idempotency-Key
    let idem_key = Uuid::now_v7().to_string();
    let mov_resp = http
        .post(format!("{base_url}/api/v1/stock/movements"))
        .bearer_auth(&login.token)
        .header("idempotency-key", &idem_key)
        .json(&StockMovementRequest {
            product_id,
            kind: "entry".to_owned(),
            quantity: 5,
            reason: "entrada inicial".to_owned(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(mov_resp.status(), StatusCode::CREATED);

    // Reutilizar a MESMA chave de idempotência em OUTRO endpoint deve retornar 409 Conflict
    let conflict_resp = http
        .post(format!("{base_url}/api/v1/cash/income"))
        .bearer_auth(&login.token)
        .header("idempotency-key", &idem_key)
        .json(&serde_json::json!({
            "account_id": Uuid::now_v7(),
            "category_id": Uuid::now_v7(),
            "amount_cents": 100,
            "description": "teste"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);

    server.stop().await.unwrap();

    // Verifica que `created_by` foi gravado automaticamente em stock_movements
    let db = Database::open(&db_path).unwrap();
    let created_by: Option<String> = db
        .connection()
        .query_row(
            "SELECT created_by FROM stock_movements WHERE product_id = ?1 LIMIT 1",
            [product_id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(created_by.as_deref(), Some(login.user.id.to_string().as_str()));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn purge_expired_records_removes_only_expired_items() {
    let mut db = Database::open_in_memory().unwrap();
    let now = Local::now().naive_local();
    let old = now - ChronoDuration::days(10);

    let admin = auth_store::create_user(
        db.connection_mut(),
        "admin",
        "Administrador",
        "admin123",
        gestao_comercial_protocol::Role::Admin,
        old,
    )
    .unwrap();

    // Sessão antiga (expirada há ~9.5 dias) + sessão ativa agora
    let (_u1, old_token) = auth_store::login(db.connection_mut(), "admin", "admin123", "old", old).unwrap();
    let (_u2, active_token) = auth_store::login(db.connection_mut(), "admin", "admin123", "new", now).unwrap();

    // Chave de idempotência vencida + chave ativa
    auth_store::save_idempotency_response(
        db.connection(),
        "expired-key",
        admin.id(),
        "POST /test",
        201,
        "{}",
        old,
    )
    .unwrap();
    auth_store::save_idempotency_response(
        db.connection(),
        "active-key",
        admin.id(),
        "POST /test",
        201,
        "{}",
        now,
    )
    .unwrap();

    let (purged_sessions, purged_keys) =
        auth_store::purge_expired_records(db.connection(), now).unwrap();
    assert_eq!(purged_sessions, 1);
    assert_eq!(purged_keys, 1);

    // Sessão ativa e chave ativa permanecem intactas
    assert!(auth_store::authenticate_token(db.connection(), &active_token, now)
        .unwrap()
        .is_some());
    assert!(auth_store::authenticate_token(db.connection(), &old_token, now)
        .unwrap()
        .is_none());
    assert!(matches!(
        auth_store::lookup_idempotency_response(
            db.connection(),
            "active-key",
            admin.id(),
            "POST /test",
            now
        )
        .unwrap(),
        auth_store::IdempotencyLookup::Found { .. }
    ));
}

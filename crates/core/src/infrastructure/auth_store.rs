//! Armazenamento e serviço de autenticação (Argon2id + sessões revogáveis),
//! idempotência de requisições e verificação de versão otimista (Optimistic Locking).

use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use chrono::{Duration, NaiveDateTime};
use gestao_comercial_protocol::Role;
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::application::error::AppError;
use crate::domain::user::{Actor, User};

use super::sqlite_helpers::{format_dt, invalid_value, map_error, parse_dt, parse_uuid};

const MIN_PASSWORD_LEN: usize = 6;
const DEFAULT_SESSION_TTL_HOURS: i64 = 12;
const DEFAULT_IDEMPOTENCY_TTL_HOURS: i64 = 24;

/// Gera o hash Argon2id seguro para uma senha em texto puro.
pub fn hash_password(password: &str) -> Result<String, AppError> {
    if password.len() < MIN_PASSWORD_LEN {
        return Err(AppError::Conflict(format!(
            "a senha precisa ter pelo menos {MIN_PASSWORD_LEN} caracteres"
        )));
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| AppError::Storage(format!("falha ao gerar hash da senha: {err}")))
}

/// Verifica se a senha corresponde ao hash Argon2id armazenado.
pub fn verify_password(password: &str, stored_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Gera token aleatório de 256 bits em hexadecimal e devolve `(token_puro, sha256_hex)`.
fn generate_session_token() -> (String, String) {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let raw = hex_encode(&bytes);
    let hash = hash_token(&raw);
    (raw, hash)
}

pub fn hash_token(raw_token: &str) -> String {
    let digest = Sha256::digest(raw_token.as_bytes());
    hex_encode(&digest)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Cria o administrador inicial caso ainda não exista nenhum usuário no banco.
pub fn ensure_bootstrap_admin(
    conn: &mut Connection,
    username: &str,
    full_name: &str,
    password: &str,
    now: NaiveDateTime,
) -> Result<Option<User>, AppError> {
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))
        .map_err(map_error)?;
    if count > 0 {
        return Ok(None);
    }
    let user = create_user(conn, username, full_name, password, Role::Admin, now)?;
    Ok(Some(user))
}

/// Cadastra um novo usuário com senha hasheada em Argon2id.
pub fn create_user(
    conn: &mut Connection,
    username: &str,
    full_name: &str,
    password: &str,
    role: Role,
    now: NaiveDateTime,
) -> Result<User, AppError> {
    let user = User::create(Uuid::now_v7(), username, full_name, role, now)?;
    let password_hash = hash_password(password)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(map_error)?;
    tx.execute(
        "INSERT INTO users (id, username, full_name, password_hash, role, active, version, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, 1, 1, ?6, ?7)",
        params![
            user.id().to_string(),
            user.username(),
            user.full_name(),
            password_hash,
            user.role().as_str(),
            format_dt(user.created_at()),
            format_dt(user.updated_at()),
        ],
    )
    .map_err(map_error)?;
    tx.commit().map_err(map_error)?;
    Ok(user)
}

pub fn list_users(conn: &Connection) -> Result<Vec<User>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, username, full_name, role, active, version, created_at, updated_at \
             FROM users ORDER BY username COLLATE NOCASE",
        )
        .map_err(map_error)?;
    let rows = stmt.query_map([], row_to_user).map_err(map_error)?;
    let users = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_error)?;
    Ok(users)
}

pub fn set_user_active(
    conn: &mut Connection,
    user_id: Uuid,
    active: bool,
    expected_version: Option<i64>,
    now: NaiveDateTime,
) -> Result<User, AppError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(map_error)?;
    if let Some(expected) = expected_version {
        ensure_version(&tx, "users", user_id, expected)?;
    }
    let changed = tx
        .execute(
            "UPDATE users SET active = ?2, version = version + 1, updated_at = ?3 WHERE id = ?1",
            params![user_id.to_string(), active, format_dt(now)],
        )
        .map_err(map_error)?;
    if changed != 1 {
        return Err(AppError::NotFound("usuário"));
    }
    if !active {
        // Revoga sessões ativas do usuário desativado imediatamente.
        tx.execute(
            "UPDATE sessions SET revoked_at = ?2 WHERE user_id = ?1 AND revoked_at IS NULL",
            params![user_id.to_string(), format_dt(now)],
        )
        .map_err(map_error)?;
    }
    let user = tx
        .query_row(
            "SELECT id, username, full_name, role, active, version, created_at, updated_at \
             FROM users WHERE id = ?1",
            params![user_id.to_string()],
            row_to_user,
        )
        .map_err(map_error)?;
    tx.commit().map_err(map_error)?;
    Ok(user)
}

pub fn change_password(
    conn: &mut Connection,
    user_id: Uuid,
    current_password: &str,
    new_password: &str,
    now: NaiveDateTime,
) -> Result<(), AppError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(map_error)?;
    let stored_hash: String = tx
        .query_row(
            "SELECT password_hash FROM users WHERE id = ?1",
            params![user_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(map_error)?
        .ok_or(AppError::NotFound("usuário"))?;

    if !verify_password(current_password, &stored_hash) {
        return Err(AppError::Conflict("senha atual incorreta".to_owned()));
    }

    let new_hash = hash_password(new_password)?;
    tx.execute(
        "UPDATE users SET password_hash = ?2, version = version + 1, updated_at = ?3 WHERE id = ?1",
        params![user_id.to_string(), new_hash, format_dt(now)],
    )
    .map_err(map_error)?;
    tx.commit().map_err(map_error)?;
    Ok(())
}

/// Autentica usuário/senha e cria uma sessão revogável no banco.
pub fn login(
    conn: &mut Connection,
    username: &str,
    password: &str,
    client_name: &str,
    now: NaiveDateTime,
) -> Result<(User, String), AppError> {
    let normalized = username.trim().to_lowercase();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(map_error)?;

    let row: Option<(User, String)> = tx
        .query_row(
            "SELECT id, username, full_name, role, active, version, created_at, updated_at, password_hash \
             FROM users WHERE username = ?1 COLLATE NOCASE",
            params![normalized],
            |row| Ok((row_to_user(row)?, row.get::<_, String>("password_hash")?)),
        )
        .optional()
        .map_err(map_error)?;

    let Some((user, stored_hash)) = row else {
        return Err(AppError::Conflict("usuário ou senha inválidos".to_owned()));
    };
    if !user.is_active() || !verify_password(password, &stored_hash) {
        return Err(AppError::Conflict("usuário ou senha inválidos".to_owned()));
    }

    let (raw_token, token_hash) = generate_session_token();
    let session_id = Uuid::now_v7();
    let expires_at = now + Duration::hours(DEFAULT_SESSION_TTL_HOURS);

    tx.execute(
        "INSERT INTO sessions (id, user_id, token_hash, client_name, created_at, expires_at, revoked_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
        params![
            session_id.to_string(),
            user.id().to_string(),
            token_hash,
            client_name.trim(),
            format_dt(now),
            format_dt(expires_at),
        ],
    )
    .map_err(map_error)?;
    tx.commit().map_err(map_error)?;
    Ok((user, raw_token))
}

/// Valida um Bearer token em conexão somente leitura ou escrita e devolve o `Actor`.
pub fn authenticate_token(
    conn: &Connection,
    raw_token: &str,
    now: NaiveDateTime,
) -> Result<Option<Actor>, AppError> {
    let token_hash = hash_token(raw_token);
    let now_str = format_dt(now);
    let actor = conn
        .query_row(
            "SELECT u.id, u.username, u.role \
             FROM sessions s \
             JOIN users u ON u.id = s.user_id \
             WHERE s.token_hash = ?1 \
               AND s.revoked_at IS NULL \
               AND s.expires_at > ?2 \
               AND u.active = 1",
            params![token_hash, now_str],
            |row| {
                let role_raw: String = row.get("role")?;
                let role = Role::parse(&role_raw)
                    .ok_or_else(|| invalid_value("role", &role_raw))?;
                Ok(Actor {
                    user_id: parse_uuid(&row.get::<_, String>("id")?)?,
                    username: row.get("username")?,
                    role,
                })
            },
        )
        .optional()
        .map_err(map_error)?;
    Ok(actor)
}

pub fn logout(conn: &mut Connection, raw_token: &str, now: NaiveDateTime) -> Result<(), AppError> {
    let token_hash = hash_token(raw_token);
    conn.execute(
        "UPDATE sessions SET revoked_at = ?2 WHERE token_hash = ?1 AND revoked_at IS NULL",
        params![token_hash, format_dt(now)],
    )
    .map_err(map_error)?;
    Ok(())
}

// ---------- Idempotência ----------

/// Consulta resposta já gravada para `(key, user_id, endpoint)` dentro do prazo de validade.
pub fn find_idempotency_response(
    conn: &Connection,
    key: &str,
    user_id: Uuid,
    endpoint: &str,
    now: NaiveDateTime,
) -> Result<Option<(u16, String)>, AppError> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT status_code, response_body FROM idempotency_keys \
             WHERE key = ?1 AND user_id = ?2 AND endpoint = ?3 AND expires_at > ?4",
            params![key, user_id.to_string(), endpoint, format_dt(now)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(map_error)?;
    Ok(row.map(|(code, body)| (code as u16, body)))
}

/// Persiste o resultado de uma operação idempotente para responder replays sem reexecutar.
pub fn save_idempotency_response(
    conn: &Connection,
    key: &str,
    user_id: Uuid,
    endpoint: &str,
    status_code: u16,
    response_body: &str,
    now: NaiveDateTime,
) -> Result<(), AppError> {
    let expires_at = now + Duration::hours(DEFAULT_IDEMPOTENCY_TTL_HOURS);
    conn.execute(
        "INSERT OR REPLACE INTO idempotency_keys \
         (key, user_id, endpoint, status_code, response_body, created_at, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            key,
            user_id.to_string(),
            endpoint,
            i64::from(status_code),
            response_body,
            format_dt(now),
            format_dt(expires_at),
        ],
    )
    .map_err(map_error)?;
    Ok(())
}

// ---------- Optimistic Locking & Auditoria ----------

/// Garante que o registro em `table` ainda está na `expected_version`.
/// Deve ser chamado dentro da transação de escrita antes de aplicar o `UPDATE`.
pub fn ensure_version(
    conn: &Connection,
    table: &str,
    id: Uuid,
    expected_version: i64,
) -> Result<(), AppError> {
    let sql = match table {
        "users" => "SELECT version FROM users WHERE id = ?1",
        "categories" => "SELECT version FROM categories WHERE id = ?1",
        "products" => "SELECT version FROM products WHERE id = ?1",
        "customers" => "SELECT version FROM customers WHERE id = ?1",
        "orders" => "SELECT version FROM orders WHERE id = ?1",
        "sales" => "SELECT version FROM sales WHERE id = ?1",
        "rental_items" => "SELECT version FROM rental_items WHERE id = ?1",
        "rentals" => "SELECT version FROM rentals WHERE id = ?1",
        "deliverers" => "SELECT version FROM deliverers WHERE id = ?1",
        "deliveries" => "SELECT version FROM deliveries WHERE id = ?1",
        "cash_accounts" => "SELECT version FROM cash_accounts WHERE id = ?1",
        "cash_categories" => "SELECT version FROM cash_categories WHERE id = ?1",
        _ => {
            return Err(AppError::Storage(format!(
                "tabela sem suporte a controle de versão: {table}"
            )))
        }
    };
    let current: Option<i64> = conn
        .query_row(sql, params![id.to_string()], |row| row.get(0))
        .optional()
        .map_err(map_error)?;
    let Some(current) = current else {
        return Err(AppError::NotFound("registro"));
    };
    if current != expected_version {
        return Err(AppError::Conflict(
            "este registro foi alterado por outro usuário; recarregue antes de salvar".to_owned(),
        ));
    }
    Ok(())
}

/// Lê a versão atual de uma entidade para retornar nos DTOs da API.
pub fn current_version_of(conn: &Connection, table: &str, id: Uuid) -> Result<i64, AppError> {
    let sql = match table {
        "users" => "SELECT version FROM users WHERE id = ?1",
        "categories" => "SELECT version FROM categories WHERE id = ?1",
        "products" => "SELECT version FROM products WHERE id = ?1",
        "customers" => "SELECT version FROM customers WHERE id = ?1",
        "orders" => "SELECT version FROM orders WHERE id = ?1",
        "sales" => "SELECT version FROM sales WHERE id = ?1",
        "rental_items" => "SELECT version FROM rental_items WHERE id = ?1",
        "rentals" => "SELECT version FROM rentals WHERE id = ?1",
        "deliverers" => "SELECT version FROM deliverers WHERE id = ?1",
        "deliveries" => "SELECT version FROM deliveries WHERE id = ?1",
        "cash_accounts" => "SELECT version FROM cash_accounts WHERE id = ?1",
        "cash_categories" => "SELECT version FROM cash_categories WHERE id = ?1",
        _ => return Ok(1),
    };
    let version: i64 = conn
        .query_row(sql, params![id.to_string()], |row| row.get(0))
        .optional()
        .map_err(map_error)?
        .unwrap_or(1);
    Ok(version)
}

/// Grava auditoria com `user_id` e `entity_uuid` (para rastreabilidade multi-usuário).
pub fn record_user_audit(
    conn: &Connection,
    user_id: Uuid,
    action: &str,
    entity: &str,
    entity_uuid: Option<Uuid>,
    details: &str,
    occurred_at: NaiveDateTime,
) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO audit_log (occurred_at, action, entity, entity_id, details, user_id, entity_uuid) \
         VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6)",
        params![
            format_dt(occurred_at),
            action,
            entity,
            details,
            user_id.to_string(),
            entity_uuid.map(|id| id.to_string()),
        ],
    )
    .map_err(map_error)?;
    Ok(())
}

fn row_to_user(row: &Row) -> rusqlite::Result<User> {
    let role_raw: String = row.get("role")?;
    let role = Role::parse(&role_raw).ok_or_else(|| invalid_value("role", &role_raw))?;
    Ok(User::restore(
        parse_uuid(&row.get::<_, String>("id")?)?,
        row.get("username")?,
        row.get("full_name")?,
        role,
        row.get("active")?,
        row.get("version")?,
        parse_dt(&row.get::<_, String>("created_at")?)?,
        parse_dt(&row.get::<_, String>("updated_at")?)?,
    ))
}

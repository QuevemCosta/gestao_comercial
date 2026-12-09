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
use crate::domain::validation::required_text;

use super::sqlite_helpers::{format_dt, invalid_value, map_error, parse_dt, parse_uuid};

const MIN_PASSWORD_LEN: usize = 6;
const DEFAULT_SESSION_TTL_HOURS: i64 = 12;
const DEFAULT_IDEMPOTENCY_TTL_HOURS: i64 = 24;
const SESSION_RETENTION_DAYS: i64 = 7;

/// Hash Argon2id fictício usado quando o usuário não existe no login,
/// evitando oracle de tempo para enumeração de nomes de usuário.
const DUMMY_ARGON2_HASH: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0c2FsdA$K4g7v6T8z1s3n5q7w9e1r3t5y7u9i1o3p5a7s9d1f3g";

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

/// Busca um usuário específico pela chave primária.
pub fn find_user_by_id(conn: &Connection, user_id: Uuid) -> Result<Option<User>, AppError> {
    let user = conn
        .query_row(
            "SELECT id, username, full_name, role, active, version, created_at, updated_at \
             FROM users WHERE id = ?1",
            params![user_id.to_string()],
            row_to_user,
        )
        .optional()
        .map_err(map_error)?;
    Ok(user)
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

/// Atualiza nome completo, perfil e opcionalmente a senha do usuário (revogando sessões quando a senha muda).
#[allow(clippy::too_many_arguments)]
pub fn update_user(
    conn: &mut Connection,
    user_id: Uuid,
    full_name: &str,
    role: Role,
    new_password: Option<&str>,
    keep_raw_token: Option<&str>,
    expected_version: Option<i64>,
    now: NaiveDateTime,
) -> Result<User, AppError> {
    let full_name = required_text("nome completo", full_name)?;
    let password_hash = match new_password.map(str::trim).filter(|pw| !pw.is_empty()) {
        Some(pw) => Some(hash_password(pw)?),
        None => None,
    };

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(map_error)?;
    if let Some(expected) = expected_version {
        ensure_version(&tx, "users", user_id, expected)?;
    }
    let now_str = format_dt(now);
    let changed = tx
        .execute(
            "UPDATE users SET full_name = ?2, role = ?3, version = version + 1, updated_at = ?4 WHERE id = ?1",
            params![user_id.to_string(), full_name, role.as_str(), now_str],
        )
        .map_err(map_error)?;
    if changed != 1 {
        return Err(AppError::NotFound("usuário"));
    }

    if let Some(new_hash) = password_hash {
        tx.execute(
            "UPDATE users SET password_hash = ?2 WHERE id = ?1",
            params![user_id.to_string(), new_hash],
        )
        .map_err(map_error)?;
        match keep_raw_token {
            Some(raw) => {
                let keep_hash = hash_token(raw);
                tx.execute(
                    "UPDATE sessions SET revoked_at = ?2 \
                     WHERE user_id = ?1 AND revoked_at IS NULL AND token_hash <> ?3",
                    params![user_id.to_string(), now_str, keep_hash],
                )
                .map_err(map_error)?;
            }
            None => {
                tx.execute(
                    "UPDATE sessions SET revoked_at = ?2 \
                     WHERE user_id = ?1 AND revoked_at IS NULL",
                    params![user_id.to_string(), now_str],
                )
                .map_err(map_error)?;
            }
        }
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
    change_password_keep_session(conn, user_id, current_password, new_password, None, now)
}

/// Atualiza a senha do usuário e revoga todas as sessões ativas (opcionalmente preservando a sessão atual).
pub fn change_password_keep_session(
    conn: &mut Connection,
    user_id: Uuid,
    current_password: &str,
    new_password: &str,
    keep_raw_token: Option<&str>,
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
    let now_str = format_dt(now);
    tx.execute(
        "UPDATE users SET password_hash = ?2, version = version + 1, updated_at = ?3 WHERE id = ?1",
        params![user_id.to_string(), new_hash, now_str],
    )
    .map_err(map_error)?;

    match keep_raw_token {
        Some(raw) => {
            let keep_hash = hash_token(raw);
            tx.execute(
                "UPDATE sessions SET revoked_at = ?2 \
                 WHERE user_id = ?1 AND revoked_at IS NULL AND token_hash <> ?3",
                params![user_id.to_string(), now_str, keep_hash],
            )
            .map_err(map_error)?;
        }
        None => {
            tx.execute(
                "UPDATE sessions SET revoked_at = ?2 \
                 WHERE user_id = ?1 AND revoked_at IS NULL",
                params![user_id.to_string(), now_str],
            )
            .map_err(map_error)?;
        }
    }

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
        let _ = verify_password(password, DUMMY_ARGON2_HASH);
        return Err(AppError::Conflict("usuário ou senha inválidos".to_owned()));
    };
    let password_ok = verify_password(password, &stored_hash);
    if !user.is_active() || !password_ok {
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

// ---------- Idempotência e Limpeza ----------

/// Resultado da consulta a uma chave de idempotência.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyLookup {
    /// Nenhuma chave ativa encontrada: operação pode ser executada.
    NotFound,
    /// Chave encontrada para o mesmo usuário e endpoint: devolver resposta em cache.
    Found { status_code: u16, body: String },
    /// Chave já usada por outro usuário ou em outro endpoint dentro do prazo de validade.
    Conflict,
}

/// Consulta resposta já gravada para `key`, validando que pertence ao mesmo `(user_id, endpoint)`.
pub fn lookup_idempotency_response(
    conn: &Connection,
    key: &str,
    user_id: Uuid,
    endpoint: &str,
    now: NaiveDateTime,
) -> Result<IdempotencyLookup, AppError> {
    let row: Option<(String, String, i64, String, String)> = conn
        .query_row(
            "SELECT user_id, endpoint, status_code, response_body, expires_at \
             FROM idempotency_keys WHERE key = ?1",
            params![key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()
        .map_err(map_error)?;

    let Some((stored_user, stored_endpoint, code, body, expires_at)) = row else {
        return Ok(IdempotencyLookup::NotFound);
    };
    if expires_at <= format_dt(now) {
        return Ok(IdempotencyLookup::NotFound);
    }
    if stored_user != user_id.to_string() || stored_endpoint != endpoint {
        return Ok(IdempotencyLookup::Conflict);
    }
    Ok(IdempotencyLookup::Found {
        status_code: code as u16,
        body,
    })
}

/// Consulta resposta já gravada para `(key, user_id, endpoint)` dentro do prazo de validade.
pub fn find_idempotency_response(
    conn: &Connection,
    key: &str,
    user_id: Uuid,
    endpoint: &str,
    now: NaiveDateTime,
) -> Result<Option<(u16, String)>, AppError> {
    match lookup_idempotency_response(conn, key, user_id, endpoint, now)? {
        IdempotencyLookup::Found { status_code, body } => Ok(Some((status_code, body))),
        IdempotencyLookup::NotFound | IdempotencyLookup::Conflict => Ok(None),
    }
}

/// Persiste o resultado de uma operação idempotente para responder replays sem reexecutar.
/// Remove apenas chaves já vencidas antes de inserir; nunca sobrescreve uma chave ativa de outro escopo.
pub fn save_idempotency_response(
    conn: &Connection,
    key: &str,
    user_id: Uuid,
    endpoint: &str,
    status_code: u16,
    response_body: &str,
    now: NaiveDateTime,
) -> Result<(), AppError> {
    let now_str = format_dt(now);
    let expires_at = now + Duration::hours(DEFAULT_IDEMPOTENCY_TTL_HOURS);
    conn.execute(
        "DELETE FROM idempotency_keys WHERE key = ?1 AND expires_at <= ?2",
        params![key, now_str],
    )
    .map_err(map_error)?;
    conn.execute(
        "INSERT INTO idempotency_keys \
         (key, user_id, endpoint, status_code, response_body, created_at, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            key,
            user_id.to_string(),
            endpoint,
            i64::from(status_code),
            response_body,
            now_str,
            format_dt(expires_at),
        ],
    )
    .map_err(map_error)?;
    Ok(())
}

/// Remove chaves de idempotência vencidas e sessões expiradas/revogadas há mais de 7 dias.
/// Devolve `(sessoes_removidas, chaves_idempotencia_removidas)`.
pub fn purge_expired_records(
    conn: &Connection,
    now: NaiveDateTime,
) -> Result<(usize, usize), AppError> {
    let now_str = format_dt(now);
    let session_cutoff = format_dt(now - Duration::days(SESSION_RETENTION_DAYS));

    let purged_idempotency = conn
        .execute(
            "DELETE FROM idempotency_keys WHERE expires_at <= ?1",
            params![now_str],
        )
        .map_err(map_error)?;

    let purged_sessions = conn
        .execute(
            "DELETE FROM sessions \
             WHERE expires_at <= ?1 OR (revoked_at IS NOT NULL AND revoked_at <= ?1)",
            params![session_cutoff],
        )
        .map_err(map_error)?;

    Ok((purged_sessions, purged_idempotency))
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

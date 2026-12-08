-- Migração 008: suporte multi-usuário (usuários, sessões, idempotência,
-- controle de concorrência otimista com `version` e auditoria com `user_id`).

CREATE TABLE users (
    id            TEXT    PRIMARY KEY,
    username      TEXT    NOT NULL UNIQUE COLLATE NOCASE CHECK (length(trim(username)) > 0),
    full_name     TEXT    NOT NULL CHECK (length(trim(full_name)) > 0),
    password_hash TEXT    NOT NULL CHECK (length(password_hash) > 0),
    role          TEXT    NOT NULL CHECK (role IN ('admin', 'manager', 'operator')),
    active        INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    version       INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    created_at    TEXT    NOT NULL,
    updated_at    TEXT    NOT NULL
) STRICT;

CREATE TABLE sessions (
    id          TEXT PRIMARY KEY,
    user_id     TEXT NOT NULL REFERENCES users (id),
    token_hash  TEXT NOT NULL UNIQUE CHECK (length(token_hash) > 0),
    client_name TEXT NOT NULL DEFAULT '',
    created_at  TEXT NOT NULL,
    expires_at  TEXT NOT NULL,
    revoked_at  TEXT
) STRICT;

CREATE INDEX idx_sessions_user ON sessions (user_id);
CREATE INDEX idx_sessions_expires ON sessions (expires_at);

CREATE TABLE idempotency_keys (
    key           TEXT    PRIMARY KEY CHECK (length(trim(key)) > 0),
    user_id       TEXT    NOT NULL REFERENCES users (id),
    endpoint      TEXT    NOT NULL CHECK (length(trim(endpoint)) > 0),
    status_code   INTEGER NOT NULL CHECK (status_code BETWEEN 100 AND 599),
    response_body TEXT    NOT NULL,
    created_at    TEXT    NOT NULL,
    expires_at    TEXT    NOT NULL
) STRICT;

CREATE INDEX idx_idempotency_expires ON idempotency_keys (expires_at);

-- Optimistic Locking: versão por entidade editável para impedir Lost Update.
ALTER TABLE categories     ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE products       ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE customers      ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE orders         ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE sales          ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE rental_items   ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE rentals        ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE deliverers     ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE deliveries     ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE cash_accounts  ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);
ALTER TABLE cash_categories ADD COLUMN version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1);

-- Auditoria multi-usuário: quem executou e UUID da entidade afetada.
ALTER TABLE audit_log ADD COLUMN user_id     TEXT REFERENCES users (id);
ALTER TABLE audit_log ADD COLUMN entity_uuid TEXT;
CREATE INDEX idx_audit_log_user ON audit_log (user_id, occurred_at);
CREATE INDEX idx_audit_log_entity ON audit_log (entity, entity_uuid);

-- Rastreabilidade de autoria em registros transacionais.
ALTER TABLE sales           ADD COLUMN created_by TEXT REFERENCES users (id);
ALTER TABLE stock_movements ADD COLUMN created_by TEXT REFERENCES users (id);
ALTER TABLE payments        ADD COLUMN created_by TEXT REFERENCES users (id);
ALTER TABLE rentals         ADD COLUMN created_by TEXT REFERENCES users (id);
ALTER TABLE cash_movements  ADD COLUMN created_by TEXT REFERENCES users (id);

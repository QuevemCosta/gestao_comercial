-- Migração 007: módulo de fluxo de caixa (contas, categorias e movimentações imutáveis).

CREATE TABLE cash_accounts (
    id                    TEXT    PRIMARY KEY,
    name                  TEXT    NOT NULL UNIQUE COLLATE NOCASE CHECK (length(trim(name)) > 0),
    kind                  TEXT    NOT NULL CHECK (kind IN ('cash', 'bank', 'pix')),
    initial_balance_cents INTEGER NOT NULL DEFAULT 0 CHECK (initial_balance_cents >= 0),
    active                INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    notes                 TEXT    NOT NULL DEFAULT '',
    created_at            TEXT    NOT NULL,
    updated_at            TEXT    NOT NULL
) STRICT;

CREATE TABLE cash_categories (
    id          TEXT    PRIMARY KEY,
    name        TEXT    NOT NULL CHECK (length(trim(name)) > 0),
    kind        TEXT    NOT NULL CHECK (kind IN ('income', 'expense')),
    active      INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    created_at  TEXT    NOT NULL,
    UNIQUE (kind, name COLLATE NOCASE)
) STRICT;

-- Movimentações de caixa são imutáveis após gravadas (espelhando stock_movements e payments).
-- Transferências geram dois registros vinculados pelo mesmo `transfer_group_id`:
-- um com direction = 'out' na conta de origem e outro com direction = 'in' na conta de destino.
CREATE TABLE cash_movements (
    id                 TEXT    PRIMARY KEY,
    account_id         TEXT    NOT NULL REFERENCES cash_accounts (id),
    category_id        TEXT    REFERENCES cash_categories (id),
    kind               TEXT    NOT NULL CHECK (kind IN ('income', 'expense', 'transfer')),
    direction          TEXT    NOT NULL CHECK (direction IN ('in', 'out')),
    amount_cents       INTEGER NOT NULL CHECK (amount_cents > 0),
    occurred_at        TEXT    NOT NULL,
    description        TEXT    NOT NULL CHECK (length(trim(description)) > 0),
    origin             TEXT    NOT NULL CHECK (origin IN ('manual', 'sale_payment', 'rental_payment')),
    origin_id          TEXT    REFERENCES payments (id),
    transfer_group_id  TEXT,
    CHECK (
        (kind = 'income' AND direction = 'in')
        OR (kind = 'expense' AND direction = 'out')
        OR (kind = 'transfer')
    ),
    CHECK ((kind = 'transfer') = (category_id IS NULL)),
    CHECK ((kind = 'transfer') = (transfer_group_id IS NOT NULL)),
    CHECK ((origin = 'manual') = (origin_id IS NULL)),
    CHECK (origin = 'manual' OR kind = 'income')
) STRICT;

CREATE INDEX idx_cash_movements_account ON cash_movements (account_id, occurred_at);
CREATE INDEX idx_cash_movements_occurred ON cash_movements (occurred_at, id);
CREATE INDEX idx_cash_movements_category ON cash_movements (category_id);

-- Um pagamento só pode gerar um lançamento de fluxo de caixa.
CREATE UNIQUE INDEX ux_cash_movements_origin
    ON cash_movements (origin, origin_id)
    WHERE origin_id IS NOT NULL;

-- Cada transferência possui exatamente uma ponta de saída e uma ponta de entrada.
CREATE UNIQUE INDEX ux_cash_movements_transfer_pair
    ON cash_movements (transfer_group_id, direction)
    WHERE transfer_group_id IS NOT NULL;

CREATE TRIGGER cash_movements_no_update
BEFORE UPDATE ON cash_movements
BEGIN
    SELECT RAISE(ABORT, 'movimentações de caixa são imutáveis');
END;

CREATE TRIGGER cash_movements_no_delete
BEFORE DELETE ON cash_movements
BEGIN
    SELECT RAISE(ABORT, 'movimentações de caixa não podem ser apagadas');
END;

-- Contas iniciais padrão (usadas também na integração automática de pagamentos).
INSERT INTO cash_accounts (id, name, kind, initial_balance_cents, active, notes, created_at, updated_at) VALUES
    ('01900000-0000-7000-8000-000000000001', 'Caixa',           'cash', 0, 1, 'Caixa físico padrão',       '2026-01-01T00:00:00', '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000002', 'Banco Principal', 'bank', 0, 1, 'Conta bancária padrão',     '2026-01-01T00:00:00', '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000003', 'PIX',             'pix',  0, 1, 'Recebimentos e envios PIX', '2026-01-01T00:00:00', '2026-01-01T00:00:00');

-- Categorias úteis pré-cadastradas.
INSERT INTO cash_categories (id, name, kind, active, created_at) VALUES
    ('01900000-0000-7000-8000-000000000101', 'Vendas',          'income',  1, '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000102', 'Locações',        'income',  1, '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000103', 'Outras receitas', 'income',  1, '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000201', 'Fornecedores',    'expense', 1, '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000202', 'Aluguel',         'expense', 1, '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000203', 'Salários',        'expense', 1, '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000204', 'Impostos',        'expense', 1, '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000205', 'Energia e água',  'expense', 1, '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000206', 'Manutenção',      'expense', 1, '2026-01-01T00:00:00'),
    ('01900000-0000-7000-8000-000000000207', 'Outras despesas', 'expense', 1, '2026-01-01T00:00:00');

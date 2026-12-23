-- 009_issuer.sql
-- Cadastro do emitente (empresa ou pessoa física emissora de documentos no sistema).

CREATE TABLE issuer (
    id TEXT PRIMARY KEY NOT NULL,
    person_type TEXT NOT NULL CHECK (person_type IN ('individual', 'company')),
    legal_name TEXT NOT NULL,
    trade_name TEXT NOT NULL DEFAULT '',
    document TEXT NOT NULL,
    state_registration TEXT NOT NULL DEFAULT '',
    municipal_registration TEXT NOT NULL DEFAULT '',
    street TEXT NOT NULL DEFAULT '',
    complement TEXT NOT NULL DEFAULT '',
    neighborhood TEXT NOT NULL DEFAULT '',
    city TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL DEFAULT '',
    postal_code TEXT NOT NULL DEFAULT '',
    phone TEXT,
    whatsapp TEXT,
    email TEXT NOT NULL DEFAULT '',
    website TEXT NOT NULL DEFAULT '',
    logo_path TEXT,
    contact_person TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT '',
    tax_regime TEXT NOT NULL DEFAULT 'unspecified'
        CHECK (tax_regime IN ('unspecified', 'mei', 'simples_nacional', 'lucro_presumido', 'lucro_real', 'exempt')),
    main_cnae TEXT NOT NULL DEFAULT '',
    certificate_path TEXT,
    nfce_csc_id TEXT NOT NULL DEFAULT '',
    nfce_csc TEXT NOT NULL DEFAULT '',
    version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

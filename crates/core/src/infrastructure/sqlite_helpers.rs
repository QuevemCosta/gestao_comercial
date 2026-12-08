//! Utilitários compartilhados entre os repositórios SQLite.

use chrono::NaiveDateTime;
use rusqlite::types::Type;
use rusqlite::Row;
use uuid::Uuid;

use crate::domain::errors::RepositoryError;
use crate::domain::payment::{Payment, PaymentMethod, PaymentTarget};
use crate::domain::stock::{MovementKind, PlannedMovement, StockMovement};
use crate::domain::value_objects::Money;

pub const DATE_FORMAT: &str = "%Y-%m-%dT%H:%M:%S";

pub fn parse_uuid(raw: &str) -> rusqlite::Result<Uuid> {
    Uuid::parse_str(raw)
        .map_err(|err| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(err)))
}

pub fn parse_dt(raw: &str) -> rusqlite::Result<NaiveDateTime> {
    NaiveDateTime::parse_from_str(raw, DATE_FORMAT)
        .map_err(|err| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(err)))
}

pub fn format_dt(value: NaiveDateTime) -> String {
    value.format(DATE_FORMAT).to_string()
}

pub fn invalid_value(column: &str, value: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        Type::Text,
        format!("valor inválido em {column}: {value}").into(),
    )
}

pub fn require_one_row(changed: usize) -> Result<(), RepositoryError> {
    if changed == 1 {
        Ok(())
    } else {
        Err(RepositoryError::NotFound)
    }
}

/// Escapa os caracteres especiais do LIKE para que sejam tratados como texto comum.
pub fn escape_like(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Converte erros do SQLite em erros de repositório.
/// Violações de unicidade e mensagens de `RAISE` (triggers) viram `Conflict`
/// com texto compreensível para a interface.
pub fn map_error(err: rusqlite::Error) -> RepositoryError {
    match err {
        rusqlite::Error::QueryReturnedNoRows => RepositoryError::NotFound,
        rusqlite::Error::SqliteFailure(failure, Some(message))
            if failure.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            if message.starts_with("UNIQUE constraint failed") {
                RepositoryError::Conflict(conflict_message(&message))
            } else if message.starts_with("CHECK constraint failed")
                || message.starts_with("NOT NULL constraint failed")
                || message.starts_with("FOREIGN KEY constraint failed")
            {
                RepositoryError::Storage(message)
            } else {
                RepositoryError::Conflict(message)
            }
        }
        other => RepositoryError::Storage(other.to_string()),
    }
}

fn conflict_message(message: &str) -> String {
    if message.contains("products.sku") {
        "já existe um produto com este SKU".to_owned()
    } else if message.contains("categories.name") {
        "já existe uma categoria com este nome".to_owned()
    } else if message.contains("customers.document") {
        "já existe um cliente com este CPF/CNPJ".to_owned()
    } else if message.contains("sales.order_id") {
        "este pedido já foi convertido em venda".to_owned()
    } else if message.contains("sales.number") {
        "já existe uma venda com este número".to_owned()
    } else if message.contains("rentals.number") {
        "já existe uma locação com este número".to_owned()
    } else if message.contains("deliveries.order_id") {
        "este pedido já possui uma entrega".to_owned()
    } else if message.contains("deliverers.document") {
        "já existe um entregador com este CPF".to_owned()
    } else if message.contains("delivery_assignments") {
        "a entrega já possui um entregador ativo".to_owned()
    } else if message.contains("cash_accounts.name") {
        "já existe uma conta financeira com este nome".to_owned()
    } else if message.contains("cash_categories") {
        "já existe uma categoria financeira com este nome e tipo".to_owned()
    } else if message.contains("cash_movements") {
        "este pagamento já foi lançado no fluxo de caixa".to_owned()
    } else {
        "registro duplicado".to_owned()
    }
}

pub fn row_to_movement(row: &Row) -> rusqlite::Result<StockMovement> {
    let kind_raw: String = row.get("kind")?;
    let kind = MovementKind::parse(&kind_raw).ok_or_else(|| invalid_value("kind", &kind_raw))?;
    let reverses: Option<String> = row.get("reverses_movement_id")?;

    Ok(StockMovement::restore(
        parse_uuid(&row.get::<_, String>("id")?)?,
        parse_uuid(&row.get::<_, String>("product_id")?)?,
        PlannedMovement {
            kind,
            delta: row.get("quantity_delta")?,
            balance_after: row.get("balance_after")?,
        },
        row.get("reason")?,
        reverses.as_deref().map(parse_uuid).transpose()?,
        parse_dt(&row.get::<_, String>("occurred_at")?)?,
    ))
}

pub fn row_to_payment(row: &Row) -> rusqlite::Result<Payment> {
    let method_raw: String = row.get("method")?;
    let method = PaymentMethod::parse(&method_raw)
        .ok_or_else(|| invalid_value("method", &method_raw))?;

    let sale: Option<String> = row.get("sale_id")?;
    let rental: Option<String> = row.get("rental_id")?;
    let target = match (sale, rental) {
        (Some(sale), None) => PaymentTarget::Sale(parse_uuid(&sale)?),
        (None, Some(rental)) => PaymentTarget::Rental(parse_uuid(&rental)?),
        _ => return Err(invalid_value("sale_id/rental_id", "referência inválida")),
    };

    Ok(Payment::restore(
        parse_uuid(&row.get::<_, String>("id")?)?,
        target,
        method,
        Money::from_cents(row.get("amount_cents")?),
        parse_dt(&row.get::<_, String>("paid_at")?)?,
        row.get("notes")?,
    ))
}

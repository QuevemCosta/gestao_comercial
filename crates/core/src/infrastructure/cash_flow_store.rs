use rusqlite::{params, OptionalExtension, Row};
use uuid::Uuid;

use crate::domain::cash_flow::{
    AccountKind, CashAccount, CashAccountData, CashCategory, CashCategoryKind, CashDirection,
    CashMovement, CashMovementKind, CashOrigin,
};
use crate::domain::errors::RepositoryError;
use crate::domain::repositories::{
    AccountMovementTotals, CashAccountRepository, CashCategoryRepository, CashMovementFilter,
    CashMovementRepository,
};
use crate::domain::value_objects::Money;

use super::database::SqliteUnitOfWork;
use super::sqlite_helpers::{
    format_dt, invalid_value, map_error, parse_dt, parse_uuid, require_one_row,
};

const SELECT_ACCOUNT: &str = "SELECT id, name, kind, initial_balance_cents, active, notes, \
    created_at, updated_at FROM cash_accounts";

const SELECT_CATEGORY: &str = "SELECT id, name, kind, active, created_at FROM cash_categories";

const SELECT_MOVEMENT: &str = "SELECT id, account_id, category_id, kind, direction, amount_cents, \
    occurred_at, description, origin, origin_id, transfer_group_id FROM cash_movements";

impl CashAccountRepository for SqliteUnitOfWork<'_> {
    fn insert_cash_account(&mut self, account: &CashAccount) -> Result<(), RepositoryError> {
        let data = account.data();
        self.conn()
            .execute(
                "INSERT INTO cash_accounts (id, name, kind, initial_balance_cents, active, notes, \
                 created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    account.id().to_string(),
                    data.name,
                    data.kind.as_str(),
                    account.initial_balance().cents(),
                    account.is_active(),
                    data.notes,
                    format_dt(account.created_at()),
                    format_dt(account.updated_at()),
                ],
            )
            .map_err(map_error)?;
        Ok(())
    }

    fn update_cash_account(&mut self, account: &CashAccount) -> Result<(), RepositoryError> {
        let data = account.data();
        // initial_balance_cents não é atualizado: o saldo muda apenas por movimentações.
        let changed = self
            .conn()
            .execute(
                "UPDATE cash_accounts SET name = ?2, kind = ?3, active = ?4, notes = ?5, \
                 updated_at = ?6, version = version + 1 WHERE id = ?1",
                params![
                    account.id().to_string(),
                    data.name,
                    data.kind.as_str(),
                    account.is_active(),
                    data.notes,
                    format_dt(account.updated_at()),
                ],
            )
            .map_err(map_error)?;
        require_one_row(changed)
    }

    fn find_cash_account(&self, id: Uuid) -> Result<Option<CashAccount>, RepositoryError> {
        self.conn()
            .query_row(
                &format!("{SELECT_ACCOUNT} WHERE id = ?1"),
                params![id.to_string()],
                row_to_account,
            )
            .optional()
            .map_err(map_error)
    }

    fn list_cash_accounts(&self, only_active: bool) -> Result<Vec<CashAccount>, RepositoryError> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(&format!(
                "{SELECT_ACCOUNT} WHERE (?1 = 0 OR active = 1) ORDER BY name COLLATE NOCASE"
            ))
            .map_err(map_error)?;
        let rows = stmt
            .query_map(params![only_active], row_to_account)
            .map_err(map_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_error)
    }
}

impl CashCategoryRepository for SqliteUnitOfWork<'_> {
    fn insert_cash_category(&mut self, category: &CashCategory) -> Result<(), RepositoryError> {
        self.conn()
            .execute(
                "INSERT INTO cash_categories (id, name, kind, active, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    category.id().to_string(),
                    category.name(),
                    category.kind().as_str(),
                    category.is_active(),
                    format_dt(category.created_at()),
                ],
            )
            .map_err(map_error)?;
        Ok(())
    }

    fn update_cash_category(&mut self, category: &CashCategory) -> Result<(), RepositoryError> {
        let changed = self
            .conn()
            .execute(
                "UPDATE cash_categories SET name = ?2, active = ?3, version = version + 1 WHERE id = ?1",
                params![
                    category.id().to_string(),
                    category.name(),
                    category.is_active(),
                ],
            )
            .map_err(map_error)?;
        require_one_row(changed)
    }

    fn find_cash_category(&self, id: Uuid) -> Result<Option<CashCategory>, RepositoryError> {
        self.conn()
            .query_row(
                &format!("{SELECT_CATEGORY} WHERE id = ?1"),
                params![id.to_string()],
                row_to_category,
            )
            .optional()
            .map_err(map_error)
    }

    fn list_cash_categories(
        &self,
        kind: Option<CashCategoryKind>,
        only_active: bool,
    ) -> Result<Vec<CashCategory>, RepositoryError> {
        let kind_text = kind.map(|k| k.as_str().to_owned());
        let conn = self.conn();
        let mut stmt = conn
            .prepare(&format!(
                "{SELECT_CATEGORY} \
                 WHERE (?1 IS NULL OR kind = ?1) \
                   AND (?2 = 0 OR active = 1) \
                 ORDER BY kind, name COLLATE NOCASE"
            ))
            .map_err(map_error)?;
        let rows = stmt
            .query_map(params![kind_text, only_active], row_to_category)
            .map_err(map_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_error)
    }
}

impl CashMovementRepository for SqliteUnitOfWork<'_> {
    fn insert_cash_movement(&mut self, movement: &CashMovement) -> Result<(), RepositoryError> {
        self.conn()
            .execute(
                "INSERT INTO cash_movements (id, account_id, category_id, kind, direction, \
                 amount_cents, occurred_at, description, origin, origin_id, transfer_group_id, created_by) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    movement.id().to_string(),
                    movement.account_id().to_string(),
                    movement.category_id().map(|id| id.to_string()),
                    movement.kind().as_str(),
                    movement.direction().as_str(),
                    movement.amount().cents(),
                    format_dt(movement.occurred_at()),
                    movement.description(),
                    movement.origin().as_str(),
                    movement.origin().origin_id().map(|id| id.to_string()),
                    movement.transfer_group_id().map(|id| id.to_string()),
                    self.actor_id_string(),
                ],
            )
            .map_err(map_error)?;
        Ok(())
    }

    fn search_cash_movements(
        &self,
        filter: &CashMovementFilter,
    ) -> Result<Vec<CashMovement>, RepositoryError> {
        let from = filter.from.map(format_dt);
        let to = filter.to.map(format_dt);
        let account = filter.account_id.map(|id| id.to_string());
        let category = filter.category_id.map(|id| id.to_string());
        let kind = filter.kind.map(|k| k.as_str().to_owned());

        let sql = format!(
            "{SELECT_MOVEMENT} \
             WHERE (?1 IS NULL OR occurred_at >= ?1) \
               AND (?2 IS NULL OR occurred_at < ?2) \
               AND (?3 IS NULL OR account_id = ?3) \
               AND (?4 IS NULL OR category_id = ?4) \
               AND (?5 IS NULL OR kind = ?5) \
             ORDER BY occurred_at DESC, id DESC"
        );

        let conn = self.conn();
        let mut stmt = conn.prepare(&sql).map_err(map_error)?;
        let rows = stmt
            .query_map(params![from, to, account, category, kind], row_to_movement)
            .map_err(map_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_error)
    }

    fn account_movement_totals(&self) -> Result<Vec<AccountMovementTotals>, RepositoryError> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT account_id, \
                        COALESCE(SUM(CASE WHEN direction = 'in' THEN amount_cents ELSE 0 END), 0) AS total_in, \
                        COALESCE(SUM(CASE WHEN direction = 'out' THEN amount_cents ELSE 0 END), 0) AS total_out \
                 FROM cash_movements \
                 GROUP BY account_id",
            )
            .map_err(map_error)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AccountMovementTotals {
                    account_id: parse_uuid(&row.get::<_, String>("account_id")?)?,
                    total_in: Money::from_cents(row.get("total_in")?),
                    total_out: Money::from_cents(row.get("total_out")?),
                })
            })
            .map_err(map_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_error)
    }
}

fn row_to_account(row: &Row) -> rusqlite::Result<CashAccount> {
    let kind_raw: String = row.get("kind")?;
    let kind = AccountKind::parse(&kind_raw).ok_or_else(|| invalid_value("kind", &kind_raw))?;
    let data = CashAccountData {
        name: row.get("name")?,
        kind,
        notes: row.get("notes")?,
    };
    Ok(CashAccount::restore(
        parse_uuid(&row.get::<_, String>("id")?)?,
        data,
        Money::from_cents(row.get("initial_balance_cents")?),
        row.get("active")?,
        parse_dt(&row.get::<_, String>("created_at")?)?,
        parse_dt(&row.get::<_, String>("updated_at")?)?,
    ))
}

fn row_to_category(row: &Row) -> rusqlite::Result<CashCategory> {
    let kind_raw: String = row.get("kind")?;
    let kind =
        CashCategoryKind::parse(&kind_raw).ok_or_else(|| invalid_value("kind", &kind_raw))?;
    Ok(CashCategory::restore(
        parse_uuid(&row.get::<_, String>("id")?)?,
        row.get("name")?,
        kind,
        row.get("active")?,
        parse_dt(&row.get::<_, String>("created_at")?)?,
    ))
}

fn row_to_movement(row: &Row) -> rusqlite::Result<CashMovement> {
    let kind_raw: String = row.get("kind")?;
    let kind =
        CashMovementKind::parse(&kind_raw).ok_or_else(|| invalid_value("kind", &kind_raw))?;

    let dir_raw: String = row.get("direction")?;
    let direction =
        CashDirection::parse(&dir_raw).ok_or_else(|| invalid_value("direction", &dir_raw))?;

    let origin_raw: String = row.get("origin")?;
    let origin_id_raw: Option<String> = row.get("origin_id")?;
    let origin_id = origin_id_raw.as_deref().map(parse_uuid).transpose()?;
    let origin = CashOrigin::parse(&origin_raw, origin_id)
        .ok_or_else(|| invalid_value("origin", &origin_raw))?;

    let category_raw: Option<String> = row.get("category_id")?;
    let transfer_raw: Option<String> = row.get("transfer_group_id")?;

    Ok(CashMovement::restore(
        parse_uuid(&row.get::<_, String>("id")?)?,
        parse_uuid(&row.get::<_, String>("account_id")?)?,
        category_raw.as_deref().map(parse_uuid).transpose()?,
        kind,
        direction,
        Money::from_cents(row.get("amount_cents")?),
        parse_dt(&row.get::<_, String>("occurred_at")?)?,
        row.get("description")?,
        origin,
        transfer_raw.as_deref().map(parse_uuid).transpose()?,
    ))
}

use chrono::NaiveDateTime;
use rusqlite::params;

use crate::domain::errors::RepositoryError;
use crate::domain::payment::Payment;
use crate::domain::report_repository::ReportRepository;
use crate::domain::stock::StockMovement;

use super::database::SqliteUnitOfWork;
use super::sqlite_helpers::{format_dt, map_error, row_to_movement, row_to_payment};

impl ReportRepository for SqliteUnitOfWork<'_> {
    fn payments_between(
        &self,
        from: NaiveDateTime,
        to: NaiveDateTime,
    ) -> Result<Vec<Payment>, RepositoryError> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT id, sale_id, rental_id, method, amount_cents, paid_at, notes \
                 FROM payments WHERE paid_at >= ?1 AND paid_at < ?2 ORDER BY paid_at, id",
            )
            .map_err(map_error)?;
        let rows = stmt
            .query_map(params![format_dt(from), format_dt(to)], row_to_payment)
            .map_err(map_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_error)
    }

    fn stock_movements_between(
        &self,
        from: NaiveDateTime,
        to: NaiveDateTime,
    ) -> Result<Vec<StockMovement>, RepositoryError> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT id, product_id, kind, quantity_delta, balance_after, reason, \
                 reverses_movement_id, occurred_at \
                 FROM stock_movements \
                 WHERE occurred_at >= ?1 AND occurred_at < ?2 \
                 ORDER BY occurred_at DESC, id DESC",
            )
            .map_err(map_error)?;
        let rows = stmt
            .query_map(params![format_dt(from), format_dt(to)], row_to_movement)
            .map_err(map_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_error)
    }
}

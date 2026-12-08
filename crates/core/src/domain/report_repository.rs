use chrono::NaiveDateTime;

use super::errors::RepositoryError;
use super::payment::Payment;
use super::stock::StockMovement;

/// Consultas necessárias apenas aos relatórios. Não alteram dados.
pub trait ReportRepository {
    /// Pagamentos de vendas e locações com data de recebimento em `[from, to)`.
    fn payments_between(
        &self,
        from: NaiveDateTime,
        to: NaiveDateTime,
    ) -> Result<Vec<Payment>, RepositoryError>;

    /// Movimentações de estoque com data em `[from, to)`, das mais recentes para as mais antigas.
    fn stock_movements_between(
        &self,
        from: NaiveDateTime,
        to: NaiveDateTime,
    ) -> Result<Vec<StockMovement>, RepositoryError>;
}
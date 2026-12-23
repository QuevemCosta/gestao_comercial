use crate::domain::report_repository::ReportRepository;
use crate::domain::repositories::{
    AuditRepository, CashAccountRepository, CashCategoryRepository, CashMovementRepository,
    CategoryRepository, CustomerRepository, DelivererRepository, DeliveryRepository,
    IssuerRepository, OrderRepository, PaymentRepository, ProductRepository, RentalItemRepository,
    RentalRepository, SaleRepository, SequenceRepository, StockRepository,
};

use super::error::AppError;

/// Unidade de trabalho: as escritas feitas por ela só são persistidas em `commit`.
/// Se a unidade for descartada sem commit (inclusive em caso de erro), nada é gravado.
pub trait UnitOfWork:
    CategoryRepository
    + ProductRepository
    + StockRepository
    + CustomerRepository
    + OrderRepository
    + SaleRepository
    + PaymentRepository
    + SequenceRepository
    + RentalItemRepository
    + RentalRepository
    + AuditRepository
    + DelivererRepository
    + DeliveryRepository
    + ReportRepository
    + CashAccountRepository
    + CashCategoryRepository
    + CashMovementRepository
    + IssuerRepository
{
    fn commit(self: Box<Self>) -> Result<(), AppError>;
}

/// Porta que abre unidades de trabalho. A implementação concreta fica na infraestrutura.
pub trait Transactor {
    /// Abre uma unidade de trabalho de escrita (bloqueio imediato no SQLite).
    fn begin(&mut self) -> Result<Box<dyn UnitOfWork + '_>, AppError>;

    /// Abre uma unidade de trabalho somente leitura (sem bloqueio exclusivo de escrita).
    fn begin_read(&mut self) -> Result<Box<dyn UnitOfWork + '_>, AppError> {
        self.begin()
    }
}
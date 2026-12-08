use std::collections::{BTreeMap, HashMap};

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime};
use uuid::Uuid;

use crate::domain::cash_flow::{
    AccountKind, CashAccount, CashAccountData, CashCategory, CashCategoryKind, CashMovement,
    CashMovementKind, CashOrigin,
};
use crate::domain::errors::DomainError;
use crate::domain::payment::{Payment, PaymentTarget};
use crate::domain::rental::RentalStatus;
use crate::domain::repositories::{CashMovementFilter, RentalFilter, SaleFilter};
use crate::domain::sale::SaleStatus;
use crate::domain::text::search_key;
use crate::domain::value_objects::Money;

use super::clock::Clock;
use super::error::AppError;
use super::unit_of_work::{Transactor, UnitOfWork};

/// Saldo consolidado de uma conta financeira.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountBalance {
    pub account: CashAccount,
    pub total_in: Money,
    pub total_out: Money,
    pub current_balance: Money,
}

/// Agrupamento temporal do resumo de fluxo de caixa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryGranularity {
    Daily,
    Weekly,
    Monthly,
}

impl SummaryGranularity {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => SummaryGranularity::Weekly,
            2 => SummaryGranularity::Monthly,
            _ => SummaryGranularity::Daily,
        }
    }
}

/// Linha agrupada (dia, semana ou mês) do resumo de fluxo de caixa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodBucket {
    pub label: String,
    pub income: Money,
    pub expense: Money,
    pub net: Money,
}

/// Visão resumida de fluxo de caixa em um período, com saldos e projeção simples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CashFlowSummary {
    pub income: Money,
    pub expense: Money,
    pub net: Money,
    pub consolidated_balance: Money,
    /// Valores pendentes de vendas e locações não canceladas (somente leitura).
    pub pending_receivables: Money,
    /// Saldo consolidado atual + valores pendentes a receber.
    pub projected_balance: Money,
    pub buckets: Vec<PeriodBucket>,
}

/// Casos de uso do módulo de fluxo de caixa: contas, categorias, movimentações e resumos.
pub struct CashFlow<'a, S> {
    store: &'a mut S,
    clock: &'a dyn Clock,
}

impl<'a, S> CashFlow<'a, S> {
    pub fn new(store: &'a mut S, clock: &'a dyn Clock) -> Self {
        Self { store, clock }
    }
}

impl<S: Transactor> CashFlow<'_, S> {
    // ---------- Contas ----------

    pub fn create_account(
        &mut self,
        data: CashAccountData,
        initial_balance: Money,
    ) -> Result<CashAccount, AppError> {
        let now = self.clock.now();
        let account = CashAccount::create(Uuid::now_v7(), data, initial_balance, now)?;
        let mut uow = self.store.begin()?;
        uow.insert_cash_account(&account)?;
        uow.commit()?;
        Ok(account)
    }

    pub fn update_account(
        &mut self,
        id: Uuid,
        data: CashAccountData,
    ) -> Result<CashAccount, AppError> {
        let now = self.clock.now();
        let mut uow = self.store.begin()?;
        let mut account = require_account(&*uow, id)?;
        account.update(data, now)?;
        uow.update_cash_account(&account)?;
        uow.commit()?;
        Ok(account)
    }

    pub fn set_account_active(&mut self, id: Uuid, active: bool) -> Result<CashAccount, AppError> {
        let now = self.clock.now();
        let mut uow = self.store.begin()?;
        let mut account = require_account(&*uow, id)?;
        account.set_active(active, now);
        uow.update_cash_account(&account)?;
        uow.commit()?;
        Ok(account)
    }

    pub fn get_account(&mut self, id: Uuid) -> Result<CashAccount, AppError> {
        let uow = self.store.begin_read()?;
        let account = require_account(&*uow, id)?;
        uow.commit()?;
        Ok(account)
    }

    pub fn list_accounts(&mut self, only_active: bool) -> Result<Vec<CashAccount>, AppError> {
        let uow = self.store.begin_read()?;
        let accounts = uow.list_cash_accounts(only_active)?;
        uow.commit()?;
        Ok(accounts)
    }

    /// Saldo atual de cada conta, calculado em uma única unidade de trabalho.
    pub fn account_balances(&mut self, only_active: bool) -> Result<Vec<AccountBalance>, AppError> {
        let uow = self.store.begin_read()?;
        let balances = compute_balances(&*uow, only_active)?;
        uow.commit()?;
        Ok(balances)
    }

    /// Saldo consolidado somando todas as contas (inclusive inativas com saldo remanescente).
    pub fn consolidated_balance(&mut self) -> Result<Money, AppError> {
        let uow = self.store.begin_read()?;
        let balances = compute_balances(&*uow, false)?;
        uow.commit()?;
        sum_money(balances.iter().map(|entry| entry.current_balance))
    }

    // ---------- Categorias ----------

    pub fn create_category(
        &mut self,
        name: &str,
        kind: CashCategoryKind,
    ) -> Result<CashCategory, AppError> {
        let category = CashCategory::create(Uuid::now_v7(), name, kind, self.clock.now())?;
        let mut uow = self.store.begin()?;
        uow.insert_cash_category(&category)?;
        uow.commit()?;
        Ok(category)
    }

    pub fn rename_category(&mut self, id: Uuid, name: &str) -> Result<CashCategory, AppError> {
        let mut uow = self.store.begin()?;
        let mut category = require_category(&*uow, id)?;
        category.rename(name)?;
        uow.update_cash_category(&category)?;
        uow.commit()?;
        Ok(category)
    }

    pub fn set_category_active(&mut self, id: Uuid, active: bool) -> Result<CashCategory, AppError> {
        let mut uow = self.store.begin()?;
        let mut category = require_category(&*uow, id)?;
        category.set_active(active);
        uow.update_cash_category(&category)?;
        uow.commit()?;
        Ok(category)
    }

    pub fn list_categories(
        &mut self,
        kind: Option<CashCategoryKind>,
        only_active: bool,
    ) -> Result<Vec<CashCategory>, AppError> {
        let uow = self.store.begin_read()?;
        let categories = uow.list_cash_categories(kind, only_active)?;
        uow.commit()?;
        Ok(categories)
    }

    // ---------- Movimentações ----------

    pub fn record_income(
        &mut self,
        account_id: Uuid,
        category_id: Uuid,
        amount: Money,
        occurred_at: Option<NaiveDateTime>,
        description: &str,
    ) -> Result<CashMovement, AppError> {
        let when = occurred_at.unwrap_or_else(|| self.clock.now());
        let mut uow = self.store.begin()?;
        ensure_active_account(&*uow, account_id)?;
        ensure_active_category(&*uow, category_id, CashCategoryKind::Income)?;

        let movement = CashMovement::income(
            Uuid::now_v7(),
            account_id,
            category_id,
            amount,
            when,
            description,
            CashOrigin::Manual,
        )?;
        uow.insert_cash_movement(&movement)?;
        uow.commit()?;
        Ok(movement)
    }

    pub fn record_expense(
        &mut self,
        account_id: Uuid,
        category_id: Uuid,
        amount: Money,
        occurred_at: Option<NaiveDateTime>,
        description: &str,
    ) -> Result<CashMovement, AppError> {
        let when = occurred_at.unwrap_or_else(|| self.clock.now());
        let mut uow = self.store.begin()?;
        ensure_active_account(&*uow, account_id)?;
        ensure_active_category(&*uow, category_id, CashCategoryKind::Expense)?;

        let movement = CashMovement::expense(
            Uuid::now_v7(),
            account_id,
            category_id,
            amount,
            when,
            description,
        )?;
        uow.insert_cash_movement(&movement)?;
        uow.commit()?;
        Ok(movement)
    }

    /// Registra uma transferência entre contas ativas distintas como dois movimentos vinculados.
    pub fn record_transfer(
        &mut self,
        from_account_id: Uuid,
        to_account_id: Uuid,
        amount: Money,
        occurred_at: Option<NaiveDateTime>,
        description: &str,
    ) -> Result<(CashMovement, CashMovement), AppError> {
        let when = occurred_at.unwrap_or_else(|| self.clock.now());
        let mut uow = self.store.begin()?;
        ensure_active_account(&*uow, from_account_id)?;
        ensure_active_account(&*uow, to_account_id)?;

        let (outgoing, incoming) = CashMovement::transfer_pair(
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            from_account_id,
            to_account_id,
            amount,
            when,
            description,
        )?;
        uow.insert_cash_movement(&outgoing)?;
        uow.insert_cash_movement(&incoming)?;
        uow.commit()?;
        Ok((outgoing, incoming))
    }

    pub fn list_movements(
        &mut self,
        filter: &CashMovementFilter,
    ) -> Result<Vec<CashMovement>, AppError> {
        let uow = self.store.begin_read()?;
        let movements = uow.search_cash_movements(filter)?;
        uow.commit()?;
        Ok(movements)
    }

    /// Resumo operacional do período (entradas × saídas × resultado), desconsiderando transferências
    /// internas, somado ao saldo consolidado atual e aos valores pendentes a receber.
    pub fn summary(
        &mut self,
        from: NaiveDate,
        to: NaiveDate,
        granularity: SummaryGranularity,
    ) -> Result<CashFlowSummary, AppError> {
        if to < from {
            return Err(AppError::Conflict(
                "a data final não pode ser anterior à inicial".to_owned(),
            ));
        }

        let start = from.and_time(NaiveTime::MIN);
        let end = to.and_time(NaiveTime::MIN) + Duration::days(1);

        let uow = self.store.begin_read()?;
        let movements = uow.search_cash_movements(&CashMovementFilter {
            from: Some(start),
            to: Some(end),
            ..CashMovementFilter::default()
        })?;
        let balances = compute_balances(&*uow, false)?;
        let pending_receivables = compute_pending_receivables(&*uow)?;
        uow.commit()?;

        let mut total_income = Money::ZERO;
        let mut total_expense = Money::ZERO;
        let mut grouped: BTreeMap<NaiveDate, (String, Money, Money)> = BTreeMap::new();

        for movement in &movements {
            // Transferências entre contas próprias não alteram receita nem despesa consolidada.
            if movement.kind() == CashMovementKind::Transfer {
                continue;
            }
            let (bucket_key, label) = bucket_key_and_label(movement.occurred_at().date(), granularity);
            let entry = grouped
                .entry(bucket_key)
                .or_insert_with(|| (label, Money::ZERO, Money::ZERO));

            match movement.kind() {
                CashMovementKind::Income => {
                    total_income = total_income.checked_add(movement.amount())?;
                    entry.1 = entry.1.checked_add(movement.amount())?;
                }
                CashMovementKind::Expense => {
                    total_expense = total_expense.checked_add(movement.amount())?;
                    entry.2 = entry.2.checked_add(movement.amount())?;
                }
                CashMovementKind::Transfer => {}
            }
        }

        let mut buckets = Vec::with_capacity(grouped.len());
        for (_, (label, income, expense)) in grouped {
            buckets.push(PeriodBucket {
                label,
                income,
                expense,
                net: income.checked_sub(expense)?,
            });
        }

        let consolidated_balance = sum_money(balances.iter().map(|entry| entry.current_balance))?;
        let net = total_income.checked_sub(total_expense)?;
        let projected_balance = consolidated_balance.checked_add(pending_receivables)?;

        Ok(CashFlowSummary {
            income: total_income,
            expense: total_expense,
            net,
            consolidated_balance,
            pending_receivables,
            projected_balance,
            buckets,
        })
    }
}

/// Integração automática: registra a entrada no fluxo de caixa dentro da mesma unidade de trabalho
/// em que um pagamento de venda ou locação é gravado.
pub fn record_payment_inflow(
    uow: &mut dyn UnitOfWork,
    payment: &Payment,
    account_id: Option<Uuid>,
    description: &str,
) -> Result<CashMovement, AppError> {
    let target_account_id = match account_id {
        Some(id) => {
            ensure_active_account(uow, id)?;
            id
        }
        None => resolve_default_account(uow, AccountKind::for_payment_method(payment.method()))?,
    };

    let (origin, preferred_category) = match payment.target() {
        PaymentTarget::Sale(_) => (CashOrigin::SalePayment(payment.id()), "vendas"),
        PaymentTarget::Rental(_) => (CashOrigin::RentalPayment(payment.id()), "locacoes"),
    };

    let category_id = resolve_income_category(uow, preferred_category)?;
    let movement = CashMovement::income(
        Uuid::now_v7(),
        target_account_id,
        category_id,
        payment.amount(),
        payment.paid_at(),
        description,
        origin,
    )?;
    uow.insert_cash_movement(&movement)?;
    Ok(movement)
}

// ---------- Funções auxiliares ----------

fn require_account(uow: &dyn UnitOfWork, id: Uuid) -> Result<CashAccount, AppError> {
    uow.find_cash_account(id)?
        .ok_or(AppError::NotFound("conta financeira"))
}

fn require_category(uow: &dyn UnitOfWork, id: Uuid) -> Result<CashCategory, AppError> {
    uow.find_cash_category(id)?
        .ok_or(AppError::NotFound("categoria financeira"))
}

fn ensure_active_account(uow: &dyn UnitOfWork, id: Uuid) -> Result<CashAccount, AppError> {
    let account = require_account(uow, id)?;
    if !account.is_active() {
        return Err(DomainError::CashAccountInactive.into());
    }
    Ok(account)
}

fn ensure_active_category(
    uow: &dyn UnitOfWork,
    id: Uuid,
    expected: CashCategoryKind,
) -> Result<CashCategory, AppError> {
    let category = require_category(uow, id)?;
    if !category.is_active() {
        return Err(DomainError::CashCategoryInactive.into());
    }
    if category.kind() != expected {
        return Err(DomainError::CashCategoryKindMismatch.into());
    }
    Ok(category)
}

fn resolve_default_account(uow: &dyn UnitOfWork, preferred: AccountKind) -> Result<Uuid, AppError> {
    let active = uow.list_cash_accounts(true)?;
    active
        .iter()
        .find(|account| account.data().kind == preferred)
        .or_else(|| active.first())
        .map(CashAccount::id)
        .ok_or_else(|| DomainError::NoActiveCashAccount.into())
}

fn resolve_income_category(uow: &dyn UnitOfWork, preferred_key: &str) -> Result<Uuid, AppError> {
    let active = uow.list_cash_categories(Some(CashCategoryKind::Income), true)?;
    active
        .iter()
        .find(|category| search_key(category.name()) == preferred_key)
        .or_else(|| active.first())
        .map(CashCategory::id)
        .ok_or_else(|| DomainError::NoActiveIncomeCategory.into())
}

fn compute_balances(
    uow: &dyn UnitOfWork,
    only_active: bool,
) -> Result<Vec<AccountBalance>, AppError> {
    let accounts = uow.list_cash_accounts(only_active)?;
    let totals: HashMap<Uuid, (Money, Money)> = uow
        .account_movement_totals()?
        .into_iter()
        .map(|entry| (entry.account_id, (entry.total_in, entry.total_out)))
        .collect();

    let mut balances = Vec::with_capacity(accounts.len());
    for account in accounts {
        let (total_in, total_out) = totals
            .get(&account.id())
            .copied()
            .unwrap_or((Money::ZERO, Money::ZERO));
        let current_balance = account
            .initial_balance()
            .checked_add(total_in)?
            .checked_sub(total_out)?;
        balances.push(AccountBalance {
            account,
            total_in,
            total_out,
            current_balance,
        });
    }
    Ok(balances)
}

/// Soma os saldos pendentes de vendas e locações não canceladas para projeção simples.
fn compute_pending_receivables(uow: &dyn UnitOfWork) -> Result<Money, AppError> {
    let mut pending = Money::ZERO;

    for sale in uow.search_sales(&SaleFilter::default())? {
        if sale.status() == SaleStatus::Cancelled {
            continue;
        }
        let payments = uow.payments_for_sale(sale.id())?;
        let received = sum_money(payments.iter().map(Payment::amount))?;
        let balance = sale.total()?.checked_sub(received)?;
        if balance > Money::ZERO {
            pending = pending.checked_add(balance)?;
        }
    }

    for rental in uow.search_rentals(&RentalFilter::default())? {
        if rental.status() == RentalStatus::Cancelled {
            continue;
        }
        let payments = uow.payments_for_rental(rental.id())?;
        let received = sum_money(payments.iter().map(Payment::amount))?;
        let balance = rental.total()?.checked_sub(received)?;
        if balance > Money::ZERO {
            pending = pending.checked_add(balance)?;
        }
    }

    Ok(pending)
}

fn bucket_key_and_label(day: NaiveDate, granularity: SummaryGranularity) -> (NaiveDate, String) {
    match granularity {
        SummaryGranularity::Daily => (day, day.format("%d/%m/%Y").to_string()),
        SummaryGranularity::Weekly => {
            let offset = i64::from(day.weekday().num_days_from_monday());
            let monday = day - Duration::days(offset);
            let sunday = monday + Duration::days(6);
            (
                monday,
                format!("{} – {}", monday.format("%d/%m/%Y"), sunday.format("%d/%m/%Y")),
            )
        }
        SummaryGranularity::Monthly => {
            let first = day.with_day(1).unwrap_or(day);
            (first, first.format("%m/%Y").to_string())
        }
    }
}

fn sum_money(mut values: impl Iterator<Item = Money>) -> Result<Money, AppError> {
    values
        .try_fold(Money::ZERO, |acc, value| acc.checked_add(value))
        .map_err(AppError::from)
}

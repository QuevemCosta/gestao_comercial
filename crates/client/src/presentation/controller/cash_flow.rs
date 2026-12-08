//! Telas do módulo de fluxo de caixa: painel/resumo, extrato com exportação CSV,
//! lançamento de movimentações, contas financeiras e categorias financeiras.

use std::collections::HashMap;
use std::fs;

use chrono::{Datelike, Duration, NaiveDate, NaiveTime};
use slint::SharedString;
use uuid::Uuid;

use crate::application::cash_flow::{AccountBalance, CashFlow, SummaryGranularity};
use crate::application::reports::ReportTable;
use crate::domain::cash_flow::{
    AccountKind, CashAccount, CashAccountData, CashCategory, CashCategoryKind, CashDirection,
    CashMovement, CashMovementKind,
};
use crate::domain::repositories::CashMovementFilter;
use crate::domain::value_objects::Money;
use crate::presentation::format::{parse_money, plain_money};
use crate::presentation::{
    CashAccountRow, CashBucketRow, CashCategoryRow, CashMovementRow, DashCard,
};

use super::logistics::parse_datetime;
use super::reports::to_csv;
use super::settings::storage_paths;
use super::{card, msg, parse_id, Controller};

// ---------- Formulários e visões ----------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CashAccountForm {
    pub id: String,
    pub name: String,
    /// 0 = Caixa, 1 = Banco, 2 = PIX.
    pub kind_index: i32,
    /// Usado somente no cadastro; em edição é ignorado.
    pub initial_balance: String,
    pub notes: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CashCategoryForm {
    pub id: String,
    pub name: String,
    /// 0 = Receita, 1 = Despesa. Usado somente no cadastro.
    pub kind_index: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CashMovementFilterForm {
    pub from: String,
    pub to: String,
    /// 0 = Todas as contas; 1..N = índice na lista de todas as contas.
    pub account_index: i32,
    /// 0 = Todas as categorias; 1..N = índice na lista de todas as categorias.
    pub category_index: i32,
    /// 0 = Todos, 1 = Entradas, 2 = Saídas, 3 = Transferências.
    pub kind_index: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewCashMovementForm {
    /// 0 = Entrada, 1 = Saída, 2 = Transferência.
    pub kind_index: i32,
    /// Índice entre as contas ativas.
    pub account_index: i32,
    /// Índice entre as contas ativas (somente transferência).
    pub to_account_index: i32,
    /// Índice entre as categorias ativas do tipo selecionado (entrada ou saída).
    pub category_index: i32,
    pub amount: String,
    /// Vazio significa data/hora atual.
    pub occurred_at: String,
    pub description: String,
}

pub struct CashFlowDashboardView {
    pub cards: Vec<DashCard>,
    pub account_cards: Vec<DashCard>,
    pub buckets: Vec<CashBucketRow>,
    pub projected_text: String,
}

struct FilteredMovements {
    movements: Vec<CashMovement>,
    accounts: HashMap<Uuid, String>,
    categories: HashMap<Uuid, String>,
}

// ---------- Ações do controlador ----------

impl Controller {
    // ----- Contas financeiras -----

    pub fn cash_account_rows(&mut self) -> Result<Vec<CashAccountRow>, String> {
        let balances = CashFlow::new(&mut self.db, &self.clock)
            .account_balances(false)
            .map_err(msg)?;
        Ok(balances.iter().map(account_row).collect())
    }

    /// Contas ativas para formulários de lançamento.
    pub fn cash_account_options(&mut self) -> Result<Vec<SharedString>, String> {
        let active = CashFlow::new(&mut self.db, &self.clock)
            .list_accounts(true)
            .map_err(msg)?;
        Ok(active
            .iter()
            .map(|account| SharedString::from(account.data().name.as_str()))
            .collect())
    }

    /// Opções de conta para filtro do extrato (índice 0 = "Todas as contas").
    pub fn cash_account_filter_options(&mut self) -> Result<Vec<SharedString>, String> {
        let all = CashFlow::new(&mut self.db, &self.clock)
            .list_accounts(false)
            .map_err(msg)?;
        Ok(std::iter::once(SharedString::from("Todas as contas"))
            .chain(all.iter().map(|account| {
                if account.is_active() {
                    SharedString::from(account.data().name.as_str())
                } else {
                    SharedString::from(format!("{} (inativa)", account.data().name))
                }
            }))
            .collect())
    }

    /// Opções de conta para telas de pagamento (índice 0 = conta automática pela forma de pagamento).
    pub fn payment_account_options(&mut self) -> Result<Vec<SharedString>, String> {
        let active = self.cash_account_options()?;
        Ok(std::iter::once(SharedString::from("Conta padrão (automática)"))
            .chain(active)
            .collect())
    }

    /// Resolve o índice de conta escolhido na tela de pagamento (`0` = automático -> `None`).
    pub(super) fn payment_account_id(&mut self, index: i32) -> Result<Option<Uuid>, String> {
        if index <= 0 {
            return Ok(None);
        }
        let active = CashFlow::new(&mut self.db, &self.clock)
            .list_accounts(true)
            .map_err(msg)?;
        let pos = usize::try_from(index - 1).map_err(|_| "conta inválida".to_owned())?;
        active
            .get(pos)
            .map(|account| Some(account.id()))
            .ok_or_else(|| "selecione uma conta financeira válida".to_owned())
    }

    pub fn load_cash_account(&mut self, account_id: &str) -> Result<CashAccountForm, String> {
        let id = parse_id(account_id)?;
        let account = CashFlow::new(&mut self.db, &self.clock)
            .get_account(id)
            .map_err(msg)?;
        let data = account.data();
        Ok(CashAccountForm {
            id: account.id().to_string(),
            name: data.name.clone(),
            kind_index: account_kind_index(data.kind),
            initial_balance: plain_money(account.initial_balance()),
            notes: data.notes.clone(),
        })
    }

    pub fn save_cash_account(&mut self, form: CashAccountForm) -> Result<String, String> {
        let data = CashAccountData {
            name: form.name,
            kind: account_kind_from_index(form.kind_index),
            notes: form.notes,
        };
        if form.id.trim().is_empty() {
            let initial = match form.initial_balance.trim() {
                "" => Money::ZERO,
                raw => parse_money("saldo inicial", raw)?,
            };
            CashFlow::new(&mut self.db, &self.clock)
                .create_account(data, initial)
                .map_err(msg)?;
            Ok("Conta financeira cadastrada.".to_owned())
        } else {
            let id = parse_id(&form.id)?;
            CashFlow::new(&mut self.db, &self.clock)
                .update_account(id, data)
                .map_err(msg)?;
            Ok("Conta financeira atualizada.".to_owned())
        }
    }

    pub fn toggle_cash_account(&mut self, account_id: &str) -> Result<String, String> {
        let id = parse_id(account_id)?;
        let mut cf = CashFlow::new(&mut self.db, &self.clock);
        let current = cf.get_account(id).map_err(msg)?;
        let active = !current.is_active();
        cf.set_account_active(id, active).map_err(msg)?;
        Ok(if active {
            "Conta ativada.".to_owned()
        } else {
            "Conta desativada.".to_owned()
        })
    }

    // ----- Categorias financeiras -----

    pub fn cash_category_rows(&mut self) -> Result<Vec<CashCategoryRow>, String> {
        let categories = CashFlow::new(&mut self.db, &self.clock)
            .list_categories(None, false)
            .map_err(msg)?;
        Ok(categories.iter().map(category_row).collect())
    }

    /// Categorias ativas para lançamento conforme o tipo (`0` = Receita, `1` = Despesa).
    pub fn cash_category_options(&mut self, movement_kind_index: i32) -> Result<Vec<SharedString>, String> {
        let kind = match movement_kind_index {
            0 => Some(CashCategoryKind::Income),
            1 => Some(CashCategoryKind::Expense),
            _ => return Ok(Vec::new()),
        };
        let categories = CashFlow::new(&mut self.db, &self.clock)
            .list_categories(kind, true)
            .map_err(msg)?;
        Ok(categories
            .iter()
            .map(|cat| SharedString::from(cat.name()))
            .collect())
    }

    /// Opções de categoria para filtro do extrato (índice 0 = "Todas as categorias").
    pub fn cash_category_filter_options(&mut self) -> Result<Vec<SharedString>, String> {
        let all = CashFlow::new(&mut self.db, &self.clock)
            .list_categories(None, false)
            .map_err(msg)?;
        Ok(std::iter::once(SharedString::from("Todas as categorias"))
            .chain(all.iter().map(|cat| {
                SharedString::from(format!("{} ({})", cat.name(), cat.kind().label()))
            }))
            .collect())
    }

    pub fn load_cash_category(&mut self, category_id: &str) -> Result<CashCategoryForm, String> {
        let id = parse_id(category_id)?;
        let all = CashFlow::new(&mut self.db, &self.clock)
            .list_categories(None, false)
            .map_err(msg)?;
        let cat = all
            .into_iter()
            .find(|c| c.id() == id)
            .ok_or_else(|| "categoria financeira não encontrada".to_owned())?;
        Ok(CashCategoryForm {
            id: cat.id().to_string(),
            name: cat.name().to_owned(),
            kind_index: category_kind_index(cat.kind()),
        })
    }

    pub fn save_cash_category(&mut self, form: CashCategoryForm) -> Result<String, String> {
        if form.id.trim().is_empty() {
            let kind = category_kind_from_index(form.kind_index);
            CashFlow::new(&mut self.db, &self.clock)
                .create_category(&form.name, kind)
                .map_err(msg)?;
            Ok("Categoria financeira criada.".to_owned())
        } else {
            let id = parse_id(&form.id)?;
            CashFlow::new(&mut self.db, &self.clock)
                .rename_category(id, &form.name)
                .map_err(msg)?;
            Ok("Categoria financeira atualizada.".to_owned())
        }
    }

    pub fn toggle_cash_category(&mut self, category_id: &str) -> Result<String, String> {
        let id = parse_id(category_id)?;
        let mut cf = CashFlow::new(&mut self.db, &self.clock);
        let all = cf.list_categories(None, false).map_err(msg)?;
        let current = all
            .into_iter()
            .find(|c| c.id() == id)
            .ok_or_else(|| "categoria financeira não encontrada".to_owned())?;
        let active = !current.is_active();
        cf.set_category_active(id, active).map_err(msg)?;
        Ok(if active {
            "Categoria financeira ativada.".to_owned()
        } else {
            "Categoria financeira desativada.".to_owned()
        })
    }

    // ----- Movimentações, extrato e exportação -----

    pub fn record_cash_movement(&mut self, form: NewCashMovementForm) -> Result<String, String> {
        let amount = parse_money("valor", &form.amount)?;
        let occurred_at = match form.occurred_at.trim() {
            "" => None,
            raw => Some(parse_datetime("data e hora", raw)?),
        };

        let active_accounts = CashFlow::new(&mut self.db, &self.clock)
            .list_accounts(true)
            .map_err(msg)?;
        let account_id = account_at(&active_accounts, form.account_index)
            .ok_or_else(|| "selecione a conta financeira".to_owned())?;

        match form.kind_index {
            0 => {
                let cats = CashFlow::new(&mut self.db, &self.clock)
                    .list_categories(Some(CashCategoryKind::Income), true)
                    .map_err(msg)?;
                let category_id = category_at(&cats, form.category_index)
                    .ok_or_else(|| "selecione a categoria de receita".to_owned())?;
                CashFlow::new(&mut self.db, &self.clock)
                    .record_income(account_id, category_id, amount, occurred_at, &form.description)
                    .map_err(msg)?;
                Ok("Entrada registrada no fluxo de caixa.".to_owned())
            }
            1 => {
                let cats = CashFlow::new(&mut self.db, &self.clock)
                    .list_categories(Some(CashCategoryKind::Expense), true)
                    .map_err(msg)?;
                let category_id = category_at(&cats, form.category_index)
                    .ok_or_else(|| "selecione a categoria de despesa".to_owned())?;
                CashFlow::new(&mut self.db, &self.clock)
                    .record_expense(account_id, category_id, amount, occurred_at, &form.description)
                    .map_err(msg)?;
                Ok("Saída registrada no fluxo de caixa.".to_owned())
            }
            2 => {
                let to_account_id = account_at(&active_accounts, form.to_account_index)
                    .ok_or_else(|| "selecione a conta de destino".to_owned())?;
                CashFlow::new(&mut self.db, &self.clock)
                    .record_transfer(
                        account_id,
                        to_account_id,
                        amount,
                        occurred_at,
                        &form.description,
                    )
                    .map_err(msg)?;
                Ok("Transferência registrada entre as contas.".to_owned())
            }
            _ => Err("tipo de movimentação inválido".to_owned()),
        }
    }

    pub fn cash_movement_rows(
        &mut self,
        form: &CashMovementFilterForm,
    ) -> Result<Vec<CashMovementRow>, String> {
        let filtered = self.filtered_movements(form)?;
        Ok(filtered
            .movements
            .iter()
            .map(|movement| movement_row(movement, &filtered.accounts, &filtered.categories))
            .collect())
    }

    pub fn export_cash_movements(
        &mut self,
        form: &CashMovementFilterForm,
    ) -> Result<String, String> {
        let rows = self.cash_movement_rows(form)?;
        let table = ReportTable {
            title: "Extrato de Fluxo de Caixa".to_owned(),
            headers: vec![
                "Data".to_owned(),
                "Conta".to_owned(),
                "Categoria".to_owned(),
                "Tipo".to_owned(),
                "Origem".to_owned(),
                "Descrição".to_owned(),
                "Valor".to_owned(),
            ],
            rows: rows
                .into_iter()
                .map(|r| {
                    vec![
                        r.occurred.to_string(),
                        r.account.to_string(),
                        r.category.to_string(),
                        r.kind.to_string(),
                        r.origin.to_string(),
                        r.description.to_string(),
                        r.amount.to_string(),
                    ]
                })
                .collect(),
            summary: String::new(),
        };

        let dir = storage_paths(&self.config).exports;
        fs::create_dir_all(&dir).map_err(msg)?;
        let stamp = self.now().format("%Y%m%d-%H%M%S").to_string();
        let path = dir.join(format!("fluxo-caixa-{stamp}.csv"));
        fs::write(&path, to_csv(&table)).map_err(msg)?;
        Ok(format!("Extrato exportado para {}", path.display()))
    }

    // ----- Dashboard e resumo por período -----

    pub fn cash_flow_dashboard(
        &mut self,
        from: &str,
        to: &str,
        granularity_index: i32,
    ) -> Result<CashFlowDashboardView, String> {
        let (from_day, to_day) = self.resolve_period(from, to)?;
        let granularity = SummaryGranularity::from_index(granularity_index);

        let summary = CashFlow::new(&mut self.db, &self.clock)
            .summary(from_day, to_day, granularity)
            .map_err(msg)?;
        let balances = CashFlow::new(&mut self.db, &self.clock)
            .account_balances(true)
            .map_err(msg)?;

        let cards = vec![
            card("Saldo consolidado", summary.consolidated_balance),
            card("Entradas no período", summary.income),
            card("Saídas no período", summary.expense),
            card("Resultado do período", summary.net),
            card("A receber (vendas e locações)", summary.pending_receivables),
        ];

        let account_cards = balances
            .iter()
            .map(|entry| {
                card(
                    &format!(
                        "{} ({})",
                        entry.account.data().name,
                        entry.account.data().kind.label()
                    ),
                    entry.current_balance,
                )
            })
            .collect();

        let buckets = summary
            .buckets
            .into_iter()
            .map(|bucket| CashBucketRow {
                period: bucket.label.into(),
                income: bucket.income.to_string().into(),
                expense: bucket.expense.to_string().into(),
                net: bucket.net.to_string().into(),
            })
            .collect();

        let projected_text = format!(
            "Período de {} a {} · Projeção simples (saldo + a receber): {}",
            from_day.format("%d/%m/%Y"),
            to_day.format("%d/%m/%Y"),
            summary.projected_balance,
        );

        Ok(CashFlowDashboardView {
            cards,
            account_cards,
            buckets,
            projected_text,
        })
    }

    // ----- Auxiliares internos -----

    fn filtered_movements(
        &mut self,
        form: &CashMovementFilterForm,
    ) -> Result<FilteredMovements, String> {
        let (from_day, to_day) = self.resolve_period(&form.from, &form.to)?;
        if to_day < from_day {
            return Err("a data final não pode ser anterior à inicial".to_owned());
        }

        let all_accounts = CashFlow::new(&mut self.db, &self.clock)
            .list_accounts(false)
            .map_err(msg)?;
        let all_categories = CashFlow::new(&mut self.db, &self.clock)
            .list_categories(None, false)
            .map_err(msg)?;

        let account_id = if form.account_index > 0 {
            account_at(&all_accounts, form.account_index - 1)
        } else {
            None
        };
        let category_id = if form.category_index > 0 {
            category_at(&all_categories, form.category_index - 1)
        } else {
            None
        };
        let kind = match form.kind_index {
            1 => Some(CashMovementKind::Income),
            2 => Some(CashMovementKind::Expense),
            3 => Some(CashMovementKind::Transfer),
            _ => None,
        };

        let filter = CashMovementFilter {
            from: Some(from_day.and_time(NaiveTime::MIN)),
            to: Some(to_day.and_time(NaiveTime::MIN) + Duration::days(1)),
            account_id,
            category_id,
            kind,
        };

        let movements = CashFlow::new(&mut self.db, &self.clock)
            .list_movements(&filter)
            .map_err(msg)?;

        let accounts = all_accounts
            .into_iter()
            .map(|account| (account.id(), account.data().name.clone()))
            .collect();
        let categories = all_categories
            .into_iter()
            .map(|cat| (cat.id(), cat.name().to_owned()))
            .collect();

        Ok(FilteredMovements {
            movements,
            accounts,
            categories,
        })
    }

    fn resolve_period(&self, from: &str, to: &str) -> Result<(NaiveDate, NaiveDate), String> {
        let today = self.now().date();
        let first_day = today.with_day(1).unwrap_or(today);
        let from_day = match from.trim() {
            "" => first_day,
            raw => parse_day("data inicial", raw)?,
        };
        let to_day = match to.trim() {
            "" => today,
            raw => parse_day("data final", raw)?,
        };
        Ok((from_day, to_day))
    }
}

// ---------- Conversões ----------

fn account_row(entry: &AccountBalance) -> CashAccountRow {
    let data = entry.account.data();
    CashAccountRow {
        id: entry.account.id().to_string().into(),
        name: data.name.as_str().into(),
        kind: data.kind.label().into(),
        initial_balance: entry.account.initial_balance().to_string().into(),
        current_balance: entry.current_balance.to_string().into(),
        status: if entry.account.is_active() { "Ativa" } else { "Inativa" }.into(),
    }
}

fn category_row(cat: &CashCategory) -> CashCategoryRow {
    CashCategoryRow {
        id: cat.id().to_string().into(),
        name: cat.name().into(),
        kind: cat.kind().label().into(),
        status: if cat.is_active() { "Ativa" } else { "Inativa" }.into(),
    }
}

fn movement_row(
    movement: &CashMovement,
    accounts: &HashMap<Uuid, String>,
    categories: &HashMap<Uuid, String>,
) -> CashMovementRow {
    let account = accounts
        .get(&movement.account_id())
        .cloned()
        .unwrap_or_else(|| "—".to_owned());
    let category = match movement.category_id() {
        Some(id) => categories.get(&id).cloned().unwrap_or_else(|| "—".to_owned()),
        None => "Transferência".to_owned(),
    };
    let kind_label = match (movement.kind(), movement.direction()) {
        (CashMovementKind::Transfer, CashDirection::Out) => "Transferência (saída)",
        (CashMovementKind::Transfer, CashDirection::In) => "Transferência (entrada)",
        (kind, _) => kind.label(),
    };
    let signed = match movement.direction() {
        CashDirection::In => format!("+{}", movement.amount()),
        CashDirection::Out => format!("-{}", movement.amount()),
    };

    CashMovementRow {
        occurred: movement.occurred_at().format("%d/%m/%Y %H:%M").to_string().into(),
        account: account.into(),
        category: category.into(),
        kind: kind_label.into(),
        amount: signed.into(),
        origin: movement.origin().label().into(),
        description: movement.description().into(),
    }
}

fn account_kind_index(kind: AccountKind) -> i32 {
    match kind {
        AccountKind::Cash => 0,
        AccountKind::Bank => 1,
        AccountKind::Pix => 2,
    }
}

fn account_kind_from_index(index: i32) -> AccountKind {
    match index {
        1 => AccountKind::Bank,
        2 => AccountKind::Pix,
        _ => AccountKind::Cash,
    }
}

fn category_kind_index(kind: CashCategoryKind) -> i32 {
    match kind {
        CashCategoryKind::Income => 0,
        CashCategoryKind::Expense => 1,
    }
}

fn category_kind_from_index(index: i32) -> CashCategoryKind {
    match index {
        1 => CashCategoryKind::Expense,
        _ => CashCategoryKind::Income,
    }
}

fn account_at(accounts: &[CashAccount], index: i32) -> Option<Uuid> {
    usize::try_from(index)
        .ok()
        .and_then(|pos| accounts.get(pos))
        .map(CashAccount::id)
}

fn category_at(categories: &[CashCategory], index: i32) -> Option<Uuid> {
    usize::try_from(index)
        .ok()
        .and_then(|pos| categories.get(pos))
        .map(CashCategory::id)
}

fn parse_day(field: &str, raw: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(raw.trim(), "%d/%m/%Y")
        .map_err(|_| format!("informe '{field}' no formato dd/mm/aaaa"))
}

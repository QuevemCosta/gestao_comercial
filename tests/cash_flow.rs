use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{NaiveDate, NaiveDateTime};
use uuid::Uuid;

use gestao_comercial::application::cash_flow::{CashFlow, SummaryGranularity};
use gestao_comercial::application::catalog::Catalog;
use gestao_comercial::application::clock::Clock;
use gestao_comercial::application::customers::Customers;
use gestao_comercial::application::error::AppError;
use gestao_comercial::application::orders::{OrderItemInput, Orders};
use gestao_comercial::application::rentals::{RentalLineInput, Rentals};
use gestao_comercial::application::sales::Sales;
use gestao_comercial::application::stock::StockControl;
use gestao_comercial::domain::cash_flow::{
    AccountKind, CashAccountData, CashCategoryKind, CashDirection, CashMovementKind, CashOrigin,
};
use gestao_comercial::domain::customer::{CustomerData, PersonType};
use gestao_comercial::domain::errors::DomainError;
use gestao_comercial::domain::order::{OrderOrigin, ReceiveMode};
use gestao_comercial::domain::payment::PaymentMethod;
use gestao_comercial::domain::product::ProductData;
use gestao_comercial::domain::rental_item::RentalItemData;
use gestao_comercial::domain::repositories::CashMovementFilter;
use gestao_comercial::domain::value_objects::Money;
use gestao_comercial::infrastructure::config::AppConfig;
use gestao_comercial::infrastructure::database::Database;
use gestao_comercial::presentation::controller::cash_flow::{
    CashAccountForm, CashMovementFilterForm, NewCashMovementForm,
};
use gestao_comercial::presentation::controller::Controller;

type TestResult = Result<(), Box<dyn Error>>;

struct FixedClock(NaiveDateTime);

impl Clock for FixedClock {
    fn now(&self) -> NaiveDateTime {
        self.0
    }
}

fn at(year: i32, month: u32, day: u32, hour: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, 0, 0))
        .expect("data de teste válida")
}

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("data de teste válida")
}

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("gc_cf_{name}_{}_{nanos}", std::process::id()))
}

fn find_account_by_kind(
    db: &mut Database,
    clock: &FixedClock,
    kind: AccountKind,
) -> Result<Uuid, Box<dyn Error>> {
    let accounts = CashFlow::new(db, clock).list_accounts(true)?;
    Ok(accounts
        .into_iter()
        .find(|a| a.data().kind == kind)
        .ok_or("conta padrão não encontrada")?
        .id())
}

fn find_category(
    db: &mut Database,
    clock: &FixedClock,
    kind: CashCategoryKind,
    name: &str,
) -> Result<Uuid, Box<dyn Error>> {
    let cats = CashFlow::new(db, clock).list_categories(Some(kind), true)?;
    Ok(cats
        .into_iter()
        .find(|c| c.name() == name)
        .ok_or("categoria não encontrada")?
        .id())
}

#[test]
fn default_accounts_and_categories_are_seeded_by_migration() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = FixedClock(at(2026, 11, 20, 9));

    let accounts = CashFlow::new(&mut db, &clock).list_accounts(true)?;
    assert_eq!(accounts.len(), 3);
    assert!(accounts.iter().any(|a| a.data().kind == AccountKind::Cash));
    assert!(accounts.iter().any(|a| a.data().kind == AccountKind::Bank));
    assert!(accounts.iter().any(|a| a.data().kind == AccountKind::Pix));

    let incomes = CashFlow::new(&mut db, &clock)
        .list_categories(Some(CashCategoryKind::Income), true)?;
    let expenses = CashFlow::new(&mut db, &clock)
        .list_categories(Some(CashCategoryKind::Expense), true)?;
    assert!(incomes.iter().any(|c| c.name() == "Vendas"));
    assert!(incomes.iter().any(|c| c.name() == "Locações"));
    assert!(expenses.iter().any(|c| c.name() == "Fornecedores"));
    assert!(expenses.iter().any(|c| c.name() == "Aluguel"));
    Ok(())
}

#[test]
fn account_initial_balance_is_preserved_and_duplicate_names_rejected() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = FixedClock(at(2026, 11, 20, 9));

    let created = CashFlow::new(&mut db, &clock).create_account(
        CashAccountData {
            name: "Reserva".to_owned(),
            kind: AccountKind::Bank,
            notes: "conta poupança".to_owned(),
        },
        Money::from_cents(50_000),
    )?;

    let dup = CashFlow::new(&mut db, &clock)
        .create_account(
            CashAccountData {
                name: "reserva".to_owned(),
                kind: AccountKind::Cash,
                notes: String::new(),
            },
            Money::ZERO,
        )
        .unwrap_err();
    assert!(matches!(dup, AppError::Conflict(_)));

    CashFlow::new(&mut db, &clock).update_account(
        created.id(),
        CashAccountData {
            name: "Reserva Emergência".to_owned(),
            kind: AccountKind::Bank,
            notes: "atualizada".to_owned(),
        },
    )?;

    let balances = CashFlow::new(&mut db, &clock).account_balances(false)?;
    let entry = balances
        .iter()
        .find(|b| b.account.id() == created.id())
        .ok_or("conta não encontrada")?;
    assert_eq!(entry.account.initial_balance(), Money::from_cents(50_000));
    assert_eq!(entry.current_balance, Money::from_cents(50_000));
    Ok(())
}

#[test]
fn manual_income_and_expense_update_balances_and_validate_rules() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = FixedClock(at(2026, 11, 20, 9));
    let caixa = find_account_by_kind(&mut db, &clock, AccountKind::Cash)?;
    let income_cat = find_category(&mut db, &clock, CashCategoryKind::Income, "Outras receitas")?;
    let expense_cat = find_category(&mut db, &clock, CashCategoryKind::Expense, "Aluguel")?;

    // Categoria de despesa não pode ser usada em entrada.
    let mismatch = CashFlow::new(&mut db, &clock)
        .record_income(caixa, expense_cat, Money::from_cents(1000), None, "erro")
        .unwrap_err();
    assert!(matches!(
        mismatch,
        AppError::Validation(DomainError::CashCategoryKindMismatch)
    ));

    CashFlow::new(&mut db, &clock).record_income(
        caixa,
        income_cat,
        Money::from_cents(20_000),
        None,
        "Aporte inicial",
    )?;
    CashFlow::new(&mut db, &clock).record_expense(
        caixa,
        expense_cat,
        Money::from_cents(7_500),
        None,
        "Aluguel novembro",
    )?;

    assert_eq!(
        CashFlow::new(&mut db, &clock).consolidated_balance()?,
        Money::from_cents(12_500)
    );

    // Conta inativa não pode receber movimentações.
    CashFlow::new(&mut db, &clock).set_account_active(caixa, false)?;
    let inactive = CashFlow::new(&mut db, &clock)
        .record_expense(caixa, expense_cat, Money::from_cents(500), None, "bloqueado")
        .unwrap_err();
    assert!(matches!(
        inactive,
        AppError::Validation(DomainError::CashAccountInactive)
    ));
    Ok(())
}

#[test]
fn transfer_creates_two_linked_movements_and_keeps_consolidated_balance() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = FixedClock(at(2026, 11, 20, 10));
    let caixa = find_account_by_kind(&mut db, &clock, AccountKind::Cash)?;
    let banco = find_account_by_kind(&mut db, &clock, AccountKind::Bank)?;
    let income_cat = find_category(&mut db, &clock, CashCategoryKind::Income, "Outras receitas")?;

    CashFlow::new(&mut db, &clock).record_income(
        caixa,
        income_cat,
        Money::from_cents(10_000),
        None,
        "Saldo operacional",
    )?;

    let (out_mov, in_mov) = CashFlow::new(&mut db, &clock).record_transfer(
        caixa,
        banco,
        Money::from_cents(4_000),
        None,
        "Depósito no banco",
    )?;

    assert_eq!(out_mov.kind(), CashMovementKind::Transfer);
    assert_eq!(out_mov.direction(), CashDirection::Out);
    assert_eq!(in_mov.kind(), CashMovementKind::Transfer);
    assert_eq!(in_mov.direction(), CashDirection::In);
    assert_eq!(out_mov.transfer_group_id(), in_mov.transfer_group_id());
    assert!(out_mov.transfer_group_id().is_some());

    let balances = CashFlow::new(&mut db, &clock).account_balances(true)?;
    let bal_caixa = balances.iter().find(|b| b.account.id() == caixa).unwrap().current_balance;
    let bal_banco = balances.iter().find(|b| b.account.id() == banco).unwrap().current_balance;
    assert_eq!(bal_caixa, Money::from_cents(6_000));
    assert_eq!(bal_banco, Money::from_cents(4_000));
    assert_eq!(
        CashFlow::new(&mut db, &clock).consolidated_balance()?,
        Money::from_cents(10_000)
    );

    // Resumo operacional desconsidera transferências internas.
    let summary = CashFlow::new(&mut db, &clock).summary(
        day(2026, 11, 1),
        day(2026, 11, 30),
        SummaryGranularity::Daily,
    )?;
    assert_eq!(summary.income, Money::from_cents(10_000));
    assert_eq!(summary.expense, Money::ZERO);
    assert_eq!(summary.net, Money::from_cents(10_000));
    Ok(())
}

#[test]
fn cash_movements_are_immutable_in_the_database() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = FixedClock(at(2026, 11, 20, 10));
    let caixa = find_account_by_kind(&mut db, &clock, AccountKind::Cash)?;
    let income_cat = find_category(&mut db, &clock, CashCategoryKind::Income, "Outras receitas")?;

    CashFlow::new(&mut db, &clock).record_income(
        caixa,
        income_cat,
        Money::from_cents(5_000),
        None,
        "Entrada teste",
    )?;

    assert!(db
        .connection()
        .execute("UPDATE cash_movements SET amount_cents = 1", [])
        .is_err());
    assert!(db
        .connection()
        .execute("DELETE FROM cash_movements", [])
        .is_err());
    Ok(())
}

#[test]
fn sale_payment_automatically_creates_cash_movement_in_matching_or_chosen_account() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = FixedClock(at(2026, 11, 20, 11));

    let customer = Customers::new(&mut db, &clock).register(CustomerData {
        person_type: PersonType::Individual,
        name: "Ana Paula".to_owned(),
        document: None,
        phone: Some("85999998888".to_owned()),
        whatsapp: None,
        address: None,
        notes: String::new(),
    })?;
    let product = Catalog::new(&mut db, &clock).create_product(ProductData {
        sku: "MES-01".to_owned(),
        name: "Mesa".to_owned(),
        description: String::new(),
        category_id: None,
        purchase_price: Money::from_cents(5_000),
        sale_price: Money::from_cents(10_000),
        min_stock: 0,
        unit: "un".to_owned(),
    })?;
    StockControl::new(&mut db, &clock).register_entry(product.id(), 5, "carga inicial")?;

    let order = Orders::new(&mut db, &clock).create(
        customer.id(),
        OrderOrigin::Whatsapp,
        ReceiveMode::Pickup,
        None,
    )?;
    Orders::new(&mut db, &clock).set_items(
        order.id(),
        vec![OrderItemInput {
            product_id: product.id(),
            quantity: 3,
            unit_price: Money::from_cents(10_000),
            discount: Money::ZERO,
        }],
    )?;
    let sale = Sales::new(&mut db, &clock).confirm_order(order.id())?;

    // Pagamento 1: Dinheiro (conta automática -> Caixa).
    let p_cash = Sales::new(&mut db, &clock).register_payment(
        sale.id(),
        PaymentMethod::Cash,
        Money::from_cents(10_000),
        "sinal",
    )?;
    // Pagamento 2: PIX (conta automática -> PIX).
    let p_pix = Sales::new(&mut db, &clock).register_payment(
        sale.id(),
        PaymentMethod::Pix,
        Money::from_cents(12_000),
        "",
    )?;
    // Pagamento 3: Dinheiro direcionado explicitamente para Banco Principal.
    let banco = find_account_by_kind(&mut db, &clock, AccountKind::Bank)?;
    let p_bank = Sales::new(&mut db, &clock).register_payment_in_account(
        sale.id(),
        PaymentMethod::Cash,
        Money::from_cents(8_000),
        "depósito direto",
        Some(banco),
    )?;

    let movements = CashFlow::new(&mut db, &clock).list_movements(&CashMovementFilter::default())?;
    assert_eq!(movements.len(), 3);
    assert!(movements.iter().any(|m| m.origin() == CashOrigin::SalePayment(p_cash.id())));
    assert!(movements.iter().any(|m| m.origin() == CashOrigin::SalePayment(p_pix.id())));
    assert!(movements.iter().any(|m| m.origin() == CashOrigin::SalePayment(p_bank.id()) && m.account_id() == banco));

    let caixa = find_account_by_kind(&mut db, &clock, AccountKind::Cash)?;
    let pix = find_account_by_kind(&mut db, &clock, AccountKind::Pix)?;
    let balances = CashFlow::new(&mut db, &clock).account_balances(true)?;
    assert_eq!(
        balances.iter().find(|b| b.account.id() == caixa).unwrap().current_balance,
        Money::from_cents(10_000)
    );
    assert_eq!(
        balances.iter().find(|b| b.account.id() == pix).unwrap().current_balance,
        Money::from_cents(12_000)
    );
    assert_eq!(
        balances.iter().find(|b| b.account.id() == banco).unwrap().current_balance,
        Money::from_cents(8_000)
    );
    Ok(())
}

#[test]
fn rental_payment_creates_cash_movement_and_summary_reflects_pending_receivables() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = FixedClock(at(2026, 11, 20, 14));

    let customer = Customers::new(&mut db, &clock).register(CustomerData {
        person_type: PersonType::Individual,
        name: "Carlos".to_owned(),
        document: None,
        phone: Some("85988887777".to_owned()),
        whatsapp: None,
        address: None,
        notes: String::new(),
    })?;
    let chair = Rentals::new(&mut db, &clock).register_item(
        RentalItemData {
            name: "Cadeira".to_owned(),
            description: String::new(),
            category: "Mobiliário".to_owned(),
            rental_price: Money::from_cents(1_000),
            notes: String::new(),
        },
        20,
    )?;
    let rental = Rentals::new(&mut db, &clock).create(
        customer.id(),
        at(2026, 11, 21, 8),
        at(2026, 11, 21, 20),
        Money::ZERO,
        vec![RentalLineInput {
            rental_item_id: chair.id(),
            quantity: 10,
            unit_price: Money::from_cents(1_000),
        }],
    )?;

    // Total da locação = R$ 100,00; paga R$ 40,00 no PIX -> R$ 60,00 pendente.
    let payment = Rentals::new(&mut db, &clock).register_payment(
        rental.id(),
        PaymentMethod::Pix,
        Money::from_cents(4_000),
        "sinal locação",
    )?;

    let movements = CashFlow::new(&mut db, &clock).list_movements(&CashMovementFilter::default())?;
    assert_eq!(movements.len(), 1);
    assert_eq!(movements[0].origin(), CashOrigin::RentalPayment(payment.id()));
    assert_eq!(movements[0].amount(), Money::from_cents(4_000));

    let summary = CashFlow::new(&mut db, &clock).summary(
        day(2026, 11, 1),
        day(2026, 11, 30),
        SummaryGranularity::Monthly,
    )?;
    assert_eq!(summary.consolidated_balance, Money::from_cents(4_000));
    assert_eq!(summary.pending_receivables, Money::from_cents(6_000));
    assert_eq!(summary.projected_balance, Money::from_cents(10_000));
    assert_eq!(summary.buckets.len(), 1);
    assert_eq!(summary.buckets[0].label, "11/2026");
    Ok(())
}

#[test]
fn summary_groups_by_day_week_and_month() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = FixedClock(at(2026, 11, 25, 10));
    let caixa = find_account_by_kind(&mut db, &clock, AccountKind::Cash)?;
    let inc = find_category(&mut db, &clock, CashCategoryKind::Income, "Outras receitas")?;
    let exp = find_category(&mut db, &clock, CashCategoryKind::Expense, "Impostos")?;

    // Semana 1 (seg 09/11 a dom 15/11): dois dias diferentes
    CashFlow::new(&mut db, &clock).record_income(
        caixa,
        inc,
        Money::from_cents(10_000),
        Some(at(2026, 11, 10, 9)),
        "Dia 10",
    )?;
    CashFlow::new(&mut db, &clock).record_expense(
        caixa,
        exp,
        Money::from_cents(3_000),
        Some(at(2026, 11, 12, 15)),
        "Dia 12",
    )?;
    // Semana 2 (seg 16/11 a dom 22/11)
    CashFlow::new(&mut db, &clock).record_income(
        caixa,
        inc,
        Money::from_cents(5_000),
        Some(at(2026, 11, 18, 11)),
        "Dia 18",
    )?;

    let daily = CashFlow::new(&mut db, &clock).summary(
        day(2026, 11, 1),
        day(2026, 11, 30),
        SummaryGranularity::Daily,
    )?;
    assert_eq!(daily.buckets.len(), 3);

    let weekly = CashFlow::new(&mut db, &clock).summary(
        day(2026, 11, 1),
        day(2026, 11, 30),
        SummaryGranularity::Weekly,
    )?;
    assert_eq!(weekly.buckets.len(), 2);
    assert_eq!(weekly.buckets[0].net, Money::from_cents(7_000));
    assert_eq!(weekly.buckets[1].net, Money::from_cents(5_000));

    let monthly = CashFlow::new(&mut db, &clock).summary(
        day(2026, 11, 1),
        day(2026, 11, 30),
        SummaryGranularity::Monthly,
    )?;
    assert_eq!(monthly.buckets.len(), 1);
    assert_eq!(monthly.buckets[0].income, Money::from_cents(15_000));
    assert_eq!(monthly.buckets[0].expense, Money::from_cents(3_000));
    assert_eq!(monthly.buckets[0].net, Money::from_cents(12_000));
    Ok(())
}

#[test]
fn controller_records_filters_and_exports_cash_flow_csv() -> TestResult {
    let dir = temp_dir("controller_export");
    let config = AppConfig {
        database_path: dir.join("gestao.db"),
        log_dir: dir.join("logs"),
    };
    let mut c = Controller::with_config(Database::open_in_memory()?, config);

    c.save_cash_account(CashAccountForm {
        name: "Cofre".to_owned(),
        kind_index: 0,
        initial_balance: "100,00".to_owned(),
        notes: String::new(),
        ..CashAccountForm::default()
    })?;

    c.record_cash_movement(NewCashMovementForm {
        kind_index: 0, // Entrada
        account_index: 0,
        category_index: 0,
        amount: "50,00".to_owned(),
        description: "Recebimento avulso".to_owned(),
        ..NewCashMovementForm::default()
    })?;

    c.record_cash_movement(NewCashMovementForm {
        kind_index: 1, // Saída
        account_index: 0,
        category_index: 0,
        amount: "20,00".to_owned(),
        description: "Compra material".to_owned(),
        ..NewCashMovementForm::default()
    })?;

    let all_rows = c.cash_movement_rows(&CashMovementFilterForm::default())?;
    assert_eq!(all_rows.len(), 2);

    let only_expenses = c.cash_movement_rows(&CashMovementFilterForm {
        kind_index: 2, // Saídas
        ..CashMovementFilterForm::default()
    })?;
    assert_eq!(only_expenses.len(), 1);
    assert_eq!(only_expenses[0].description.as_str(), "Compra material");

    let dash = c.cash_flow_dashboard("", "", 0)?;
    assert_eq!(dash.cards.len(), 5);
    assert_eq!(dash.cards[0].value.as_str(), "R$ 130,00"); // 100 + 50 - 20

    let export_msg = c.export_cash_movements(&CashMovementFilterForm::default())?;
    let exports_dir = dir.join("exportacoes");
    assert!(export_msg.contains(&exports_dir.display().to_string()));
    let mut files = fs::read_dir(&exports_dir)?;
    let csv_path = files.next().ok_or("CSV não encontrado")??.path();
    let csv_content = fs::read_to_string(&csv_path)?;
    assert!(csv_content.starts_with('\u{feff}'));
    assert!(csv_content.contains("Data;Conta;Categoria;Tipo;Origem;Descrição;Valor"));
    assert!(csv_content.contains("Recebimento avulso"));

    fs::remove_dir_all(&dir)?;
    Ok(())
}

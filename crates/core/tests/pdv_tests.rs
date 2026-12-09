use std::error::Error;

use chrono::{NaiveDate, NaiveDateTime};
use uuid::Uuid;

use gestao_comercial_core::application::catalog::Catalog;
use gestao_comercial_core::application::clock::Clock;
use gestao_comercial_core::application::error::AppError;
use gestao_comercial_core::application::pdv::{
    Pdv, PdvCheckoutInput, PdvItemInput, PdvPaymentInput, WALK_IN_CUSTOMER_NAME,
};
use gestao_comercial_core::application::stock::StockControl;
use gestao_comercial_core::domain::errors::DomainError;
use gestao_comercial_core::domain::payment::PaymentMethod;
use gestao_comercial_core::domain::product::ProductData;
use gestao_comercial_core::domain::sale::SaleStatus;
use gestao_comercial_core::domain::value_objects::Money;
use gestao_comercial_core::infrastructure::database::Database;

type TestResult = Result<(), Box<dyn Error>>;

struct FixedClock(NaiveDateTime);

impl Clock for FixedClock {
    fn now(&self) -> NaiveDateTime {
        self.0
    }
}

fn clock_on(year: i32, month: u32, day: u32) -> FixedClock {
    let date = NaiveDate::from_ymd_opt(year, month, day).expect("data válida");
    FixedClock(date.and_hms_opt(10, 30, 0).expect("horário válido"))
}

fn seed_product(
    db: &mut Database,
    clock: &FixedClock,
    sku: &str,
    name: &str,
    price_cents: i64,
    stock: i64,
) -> Result<Uuid, Box<dyn Error>> {
    let product = Catalog::new(&mut *db, clock).create_product(ProductData {
        category_id: None,
        sku: sku.to_owned(),
        name: name.to_owned(),
        description: String::new(),
        purchase_price: Money::from_cents(price_cents / 2),
        sale_price: Money::from_cents(price_cents),
        min_stock: 1,
        unit: "un".to_owned(),
    })?;
    StockControl::new(&mut *db, clock).register_entry(product.id(), stock, "carga inicial")?;
    Ok(product.id())
}

#[test]
fn pdv_checkout_calculates_change_and_creates_walk_in_customer() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = clock_on(2026, 12, 9);
    let product_id = seed_product(&mut db, &clock, "PDV-001", "Mouse Sem Fio", 5000, 10)?;

    let result = Pdv::new(&mut db, &clock).checkout(PdvCheckoutInput {
        customer_id: None,
        items: vec![PdvItemInput {
            product_id,
            quantity: 2,
            unit_price: Money::from_cents(5000),
            discount: Money::ZERO,
        }],
        order_discount: Money::from_cents(1000),
        payments: vec![PdvPaymentInput {
            method: PaymentMethod::Cash,
            amount_tendered: Money::from_cents(10000),
            account_id: None,
        }],
        notes: "Balcão".to_owned(),
    })?;

    assert_eq!(result.customer_name, WALK_IN_CUSTOMER_NAME);
    assert_eq!(result.subtotal, Money::from_cents(10000));
    assert_eq!(result.discount, Money::from_cents(1000));
    assert_eq!(result.total, Money::from_cents(9000));
    assert_eq!(result.amount_paid, Money::from_cents(9000));
    assert_eq!(result.change_due, Money::from_cents(1000));
    assert!(result.completed);

    let product = Catalog::new(&mut db, &clock).get_product(product_id)?;
    assert_eq!(product.stock(), 8);

    let receipt = Pdv::new(&mut db, &clock).receipt_data(
        result.sale_id,
        Some(result.amount_tendered),
        Some(result.change_due),
    )?;
    assert_eq!(receipt.status, SaleStatus::Completed);
    assert_eq!(receipt.items.len(), 1);
    assert_eq!(receipt.items[0].product_name, "Mouse Sem Fio");
    assert_eq!(receipt.total_paid, Money::from_cents(9000));
    assert_eq!(receipt.balance, Money::ZERO);
    assert_eq!(receipt.change_due, Some(Money::from_cents(1000)));
    Ok(())
}

#[test]
fn pdv_rejects_overpayment_for_non_cash_methods() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = clock_on(2026, 12, 9);
    let product_id = seed_product(&mut db, &clock, "PDV-002", "Teclado", 8000, 5)?;

    let err = Pdv::new(&mut db, &clock)
        .checkout(PdvCheckoutInput {
            customer_id: None,
            items: vec![PdvItemInput {
                product_id,
                quantity: 1,
                unit_price: Money::from_cents(8000),
                discount: Money::ZERO,
            }],
            order_discount: Money::ZERO,
            payments: vec![PdvPaymentInput {
                method: PaymentMethod::Pix,
                amount_tendered: Money::from_cents(10000),
                account_id: None,
            }],
            notes: String::new(),
        })
        .expect_err("Pix acima do total deve falhar");

    assert_eq!(
        err,
        AppError::Validation(DomainError::PaymentExceedsBalance {
            balance: Money::from_cents(8000)
        })
    );

    // Estoque não pode ter sido baixado após erro
    let product = Catalog::new(&mut db, &clock).get_product(product_id)?;
    assert_eq!(product.stock(), 5);
    Ok(())
}

#[test]
fn pdv_checkout_supports_split_payments_with_cash_change() -> TestResult {
    let mut db = Database::open_in_memory()?;
    let clock = clock_on(2026, 12, 9);
    let product_id = seed_product(&mut db, &clock, "PDV-003", "Fone Bluetooth", 4500, 10)?;

    let result = Pdv::new(&mut db, &clock).checkout(PdvCheckoutInput {
        customer_id: None,
        items: vec![PdvItemInput {
            product_id,
            quantity: 2,
            unit_price: Money::from_cents(4500),
            discount: Money::ZERO,
        }],
        order_discount: Money::ZERO,
        payments: vec![
            PdvPaymentInput {
                method: PaymentMethod::Pix,
                amount_tendered: Money::from_cents(4000),
                account_id: None,
            },
            PdvPaymentInput {
                method: PaymentMethod::Cash,
                amount_tendered: Money::from_cents(6000),
                account_id: None,
            },
        ],
        notes: "Pagamento misto".to_owned(),
    })?;

    assert_eq!(result.total, Money::from_cents(9000));
    assert_eq!(result.amount_paid, Money::from_cents(9000));
    assert_eq!(result.amount_tendered, Money::from_cents(10000));
    assert_eq!(result.change_due, Money::from_cents(1000));
    assert!(result.completed);

    let receipt = Pdv::new(&mut db, &clock).receipt_data(
        result.sale_id,
        Some(result.amount_tendered),
        Some(result.change_due),
    )?;
    assert_eq!(receipt.payments.len(), 2);
    assert_eq!(receipt.payments[0].method, PaymentMethod::Pix);
    assert_eq!(receipt.payments[0].amount, Money::from_cents(4000));
    assert_eq!(receipt.payments[1].method, PaymentMethod::Cash);
    assert_eq!(receipt.payments[1].amount, Money::from_cents(5000));
    Ok(())
}

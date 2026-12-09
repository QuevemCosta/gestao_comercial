use std::error::Error;
use std::fs;

use gestao_comercial::infrastructure::database::Database;
use gestao_comercial::presentation::controller::pdv::PdvCartLine;
use gestao_comercial::presentation::controller::{Controller, ProductForm, StockAction};
use gestao_comercial::presentation::receipt;

type TestResult = Result<(), Box<dyn Error>>;

fn seeded_controller() -> Result<(Controller, PdvCartLine), Box<dyn Error>> {
    let mut c = Controller::new(Database::open_in_memory()?);
    c.save_product(ProductForm {
        sku: "CAF-01".into(),
        name: "Café Especial 500g".into(),
        purchase: "18,00".into(),
        sale: "32,50".into(),
        min_stock: "2".into(),
        unit: "un".into(),
        ..ProductForm::default()
    })?;
    let rows = c.product_rows("")?;
    let product_id = rows[0].id.as_str().to_owned();
    c.stock_operation(&product_id, StockAction::Entry, "15", "estoque inicial")?;
    let line = c.pdv_cart_line_for_product(&product_id)?;
    Ok((c, line))
}

#[test]
fn pdv_controller_checkout_calculates_totals_and_formats_receipt() -> TestResult {
    let (mut c, mut line) = seeded_controller()?;
    line.quantity = 2; // 2 x 32,50 = 65,00

    let totals = c.pdv_totals(&[line.clone()], "5,00", &[], "100,00", 0);
    assert_eq!(totals.subtotal_text, "R$ 65,00");
    assert_eq!(totals.discount_text, "R$ 5,00");
    assert_eq!(totals.total_text, "R$ 60,00");
    assert_eq!(totals.change_text, "R$ 40,00");
    assert_eq!(totals.item_count, 2);

    // Testa pagamento misto: Pix R$ 25,00 + Dinheiro R$ 50,00 (troco R$ 15,00)
    let pix_line = c.pdv_build_payment_line(1, 0, "Caixa padrão", "25,00", totals.remaining_cents)?;
    let totals_after_pix = c.pdv_totals(&[line.clone()], "5,00", &[pix_line.clone()], "50,00", 0);
    assert_eq!(totals_after_pix.paid_text, "R$ 25,00");
    assert_eq!(totals_after_pix.remaining_text, "R$ 35,00");
    assert_eq!(totals_after_pix.change_text, "R$ 15,00");

    let cash_line = c.pdv_build_payment_line(0, 0, "Caixa padrão", "50,00", totals_after_pix.remaining_cents)?;
    let feedback = c.pdv_checkout(0, &[line], "5,00", &[pix_line, cash_line], 0, "", 0, "Troco ok")?;
    assert!(feedback.receipt_text.contains("Café Especial 500g"));
    assert!(feedback.receipt_text.contains("Consumidor Final"));
    assert!(feedback.receipt_text.contains("Pix"));
    assert!(feedback.receipt_text.contains("Dinheiro"));
    assert!(feedback.receipt_text.contains("R$ 60,00"));
    assert!(feedback.receipt_text.contains("R$ 15,00"));

    // Gera arquivo HTML do recibo em pasta temporária
    let temp_dir = std::env::temp_dir().join(format!("gc_recibo_test_{}", uuid::Uuid::now_v7()));
    let receipt_data = c.receipt_data(
        &feedback.sale_id,
        Some(feedback.amount_tendered_cents),
        Some(feedback.change_due_cents),
    )?;
    let html_path = receipt::save_receipt_html(&receipt_data, &temp_dir, "Loja Teste")?;
    let html = fs::read_to_string(&html_path)?;
    assert!(html.contains("Loja Teste"));
    assert!(html.contains(&feedback.sale_number));
    assert!(html.contains("window.print()"));
    let _ = fs::remove_dir_all(&temp_dir);
    Ok(())
}

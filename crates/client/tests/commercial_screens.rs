use std::error::Error;

use gestao_comercial::infrastructure::database::Database;
use gestao_comercial::presentation::controller::{
    compose_street, split_street_parts, Controller, CustomerForm, ItemForm, OrderForm, ProductForm,
    StockAction,
};

type TestResult = Result<(), Box<dyn Error>>;

fn controller() -> Result<Controller, Box<dyn Error>> {
    Ok(Controller::new(Database::open_in_memory()?))
}

/// Cadastra um cliente e um produto (preço 25,00) com o estoque informado.
fn seed(c: &mut Controller, stock: &str) -> Result<(), Box<dyn Error>> {
    c.save_customer(CustomerForm {
        name: "Ana Paula Lima".into(),
        phone: "(85) 99999-8888".into(),
        ..CustomerForm::default()
    })?;
    c.save_product(ProductForm {
        sku: "cad-01".into(),
        name: "Cadeira".into(),
        purchase: "10,00".into(),
        sale: "25,00".into(),
        min_stock: "0".into(),
        unit: "un".into(),
        ..ProductForm::default()
    })?;
    let rows = c.product_rows("")?;
    let product_id = rows[0].id.as_str().to_owned();
    c.stock_operation(&product_id, StockAction::Entry, stock, "carga inicial")?;
    c.load_lookups()?;
    Ok(())
}

fn pickup_order(c: &mut Controller) -> Result<String, Box<dyn Error>> {
    Ok(c.save_order(OrderForm {
        customer_index: 0,
        mode_index: 1,
        discount: "0,00".into(),
        ..OrderForm::default()
    })?)
}

fn add_two_chairs(c: &mut Controller, order_id: &str) -> Result<(), Box<dyn Error>> {
    c.add_order_item(
        order_id,
        ItemForm {
            product_index: 0,
            quantity: "2".into(),
            ..ItemForm::default()
        },
    )?;
    Ok(())
}

#[test]
fn order_is_built_confirmed_and_consumes_stock() -> TestResult {
    let mut c = controller()?;
    seed(&mut c, "5")?;

    let order_id = pickup_order(&mut c)?;
    add_two_chairs(&mut c, &order_id)?;

    let view = c.load_order(&order_id)?;
    assert!(view.editable);
    assert_eq!(view.items.len(), 1);
    assert_eq!(view.items[0].total.as_str(), "R$ 50,00");

    let message = c.confirm_order(&order_id)?;
    assert!(message.contains("V-"));

    let rows = c.product_rows("")?;
    assert_eq!(rows[0].stock.as_str(), "3");
    assert!(!c.load_order(&order_id)?.editable);
    Ok(())
}

#[test]
fn discount_is_rejected_on_new_order() -> TestResult {
    let mut c = controller()?;
    seed(&mut c, "5")?;

    let err = c
        .save_order(OrderForm {
            customer_index: 0,
            mode_index: 1,
            discount: "1,00".into(),
            ..OrderForm::default()
        })
        .unwrap_err();
    assert!(err.contains("itens"));
    Ok(())
}

#[test]
fn removing_an_item_keeps_the_order_editable() -> TestResult {
    let mut c = controller()?;
    seed(&mut c, "5")?;

    let order_id = pickup_order(&mut c)?;
    add_two_chairs(&mut c, &order_id)?;
    c.remove_order_item(&order_id, 0)?;

    let view = c.load_order(&order_id)?;
    assert!(view.items.is_empty());
    assert!(view.editable);
    Ok(())
}

#[test]
fn partial_then_full_payment_clears_the_balance_list() -> TestResult {
    let mut c = controller()?;
    seed(&mut c, "5")?;

    let order_id = pickup_order(&mut c)?;
    add_two_chairs(&mut c, &order_id)?;
    c.confirm_order(&order_id)?;

    let sales = c.sale_rows("")?;
    let sale_id = sales[0].id.as_str().to_owned();
    assert_eq!(c.balance_rows()?.len(), 1);

    // Método 1 = PIX.
    c.register_payment(&sale_id, 1, "20,00", "sinal")?;
    let partial = c.load_payment_view(&sale_id)?;
    assert!(partial.summary.contains("Parcial"));

    // Método 0 = dinheiro.
    c.register_payment(&sale_id, 0, "30,00", "")?;
    assert!(c.balance_rows()?.is_empty());
    Ok(())
}

#[test]
fn cancelling_a_sale_with_received_money_asks_for_manual_handling() -> TestResult {
    let mut c = controller()?;
    seed(&mut c, "5")?;

    let order_id = pickup_order(&mut c)?;
    add_two_chairs(&mut c, &order_id)?;
    c.confirm_order(&order_id)?;

    let sales = c.sale_rows("")?;
    let sale_id = sales[0].id.as_str().to_owned();
    c.register_payment(&sale_id, 0, "10,00", "")?;

    let message = c.cancel_sale(&sale_id, "cliente desistiu")?;
    assert!(message.contains("tratamento manual"));

    let rows = c.product_rows("")?;
    assert_eq!(rows[0].stock.as_str(), "5");
    Ok(())
}

#[test]
fn order_customer_search_matches_name_and_phone() -> TestResult {
    let mut c = controller()?;
    c.save_customer(CustomerForm {
        name: "José da Silva".into(),
        phone: "(85) 98888-1111".into(),
        ..CustomerForm::default()
    })?;
    c.save_customer(CustomerForm {
        name: "Maria Oliveira".into(),
        phone: "(85) 97777-2222".into(),
        ..CustomerForm::default()
    })?;
    c.load_lookups()?;

    let by_name = c.search_order_customers("jose");
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name[0].name.as_str(), "José da Silva");
    assert_eq!(by_name[0].phone.as_str(), "(85) 98888-1111");

    let by_phone = c.search_order_customers("97777-2222");
    assert_eq!(by_phone.len(), 1);
    assert_eq!(by_phone[0].name.as_str(), "Maria Oliveira");

    let all = c.search_order_customers("");
    assert_eq!(all.len(), 2);
    Ok(())
}

#[test]
fn customer_address_autofills_and_order_edit_does_not_change_customer() -> TestResult {
    let mut c = controller()?;
    c.save_customer(CustomerForm {
        name: "Carlos Eduardo".into(),
        phone: "(85) 99999-0000".into(),
        street: "Rua das Flores, 123 - Apto 402".into(),
        neighborhood: "Centro".into(),
        city: "Fortaleza".into(),
        ..CustomerForm::default()
    })?;
    c.load_lookups()?;

    let (name, phone, addr) = c
        .customer_order_info(0)
        .expect("cliente recém-cadastrado deve existir");
    assert_eq!(name, "Carlos Eduardo");
    assert_eq!(phone, "(85) 99999-0000");
    let addr = addr.expect("endereço deve estar preenchido");
    assert_eq!(addr.street, "Rua das Flores");
    assert_eq!(addr.number, "123");
    assert_eq!(addr.complement, "Apto 402");
    assert_eq!(addr.neighborhood, "Centro");
    assert_eq!(addr.city, "Fortaleza");

    // Edita o endereço somente no pedido.
    let order_id = c.save_order(OrderForm {
        customer_index: 0,
        mode_index: 0,
        street: compose_street("Av. Beira Mar", "500", "Bloco B"),
        neighborhood: "Meireles".into(),
        city: "Fortaleza".into(),
        notes: "Entregar na portaria".into(),
        ..OrderForm::default()
    })?;

    let order_view = c.load_order(&order_id)?;
    assert_eq!(order_view.form.street, "Av. Beira Mar, 500 - Bloco B");
    assert_eq!(order_view.form.neighborhood, "Meireles");
    assert_eq!(order_view.form.notes, "Entregar na portaria");

    // Cadastro original do cliente permanece inalterado.
    let (_, _, original_addr) = c.customer_order_info(0).expect("cliente deve existir");
    let original_addr = original_addr.expect("endereço original deve permanecer");
    assert_eq!(original_addr.street, "Rua das Flores");
    assert_eq!(original_addr.number, "123");
    assert_eq!(original_addr.complement, "Apto 402");
    assert_eq!(original_addr.neighborhood, "Centro");
    Ok(())
}

#[test]
fn pickup_order_ignores_preserved_draft_address_fields() -> TestResult {
    let mut c = controller()?;
    seed(&mut c, "5")?;

    // Simula usuário que digitou parcialmente o logradouro e depois trocou para Retirada.
    let order_id = c.save_order(OrderForm {
        customer_index: 0,
        mode_index: 1,
        street: "Rua Parcial".into(),
        neighborhood: String::new(),
        city: String::new(),
        discount: "0,00".into(),
        ..OrderForm::default()
    })?;

    let view = c.load_order(&order_id)?;
    assert_eq!(view.form.mode_index, 1);
    assert!(view.form.street.is_empty());
    Ok(())
}

#[test]
fn quick_customer_registration_returns_selectable_index_and_address() -> TestResult {
    let mut c = controller()?;
    let (index, message) = c.save_quick_customer(CustomerForm {
        name: "Fernanda Costa".into(),
        phone: "(85) 98123-4567".into(),
        street: "Rua Central, 45".into(),
        neighborhood: "Aldeota".into(),
        city: "Fortaleza".into(),
        ..CustomerForm::default()
    })?;
    assert_eq!(index, 0);
    assert!(message.contains("Cliente cadastrado"));

    let (name, phone, addr) = c.customer_order_info(index).expect("cliente deve existir");
    assert_eq!(name, "Fernanda Costa");
    assert_eq!(phone, "(85) 98123-4567");
    let addr = addr.expect("endereço deve estar disponível");
    assert_eq!(addr.street, "Rua Central");
    assert_eq!(addr.number, "45");
    assert_eq!(addr.neighborhood, "Aldeota");
    Ok(())
}

#[test]
fn compose_and_split_street_parts_round_trip() {
    let full = compose_street("Rua A", "123", "Apto 4");
    assert_eq!(full, "Rua A, 123 - Apto 4");
    assert_eq!(
        split_street_parts(&full),
        ("Rua A".to_owned(), "123".to_owned(), "Apto 4".to_owned())
    );

    let no_comp = compose_street("Av. Central", "s/n", "");
    assert_eq!(no_comp, "Av. Central, s/n");
    assert_eq!(
        split_street_parts(&no_comp),
        ("Av. Central".to_owned(), "s/n".to_owned(), String::new())
    );

    let only_street = compose_street("Rua Sem Número", "", "");
    assert_eq!(only_street, "Rua Sem Número");
    assert_eq!(
        split_street_parts(&only_street),
        ("Rua Sem Número".to_owned(), String::new(), String::new())
    );
}
//! Controlador do módulo de PDV (Ponto de Venda) e impressão de recibos.

use std::path::PathBuf;

use crate::application::catalog::Catalog;
use crate::application::issuer::IssuerService;
use crate::application::pdv::{Pdv, PdvCheckoutInput, PdvItemInput, PdvPaymentInput, ReceiptData};
use crate::domain::payment::PaymentMethod;
use crate::domain::repositories::ProductFilter;
use crate::domain::text::search_key;
use crate::domain::value_objects::Money;
use crate::presentation::format::{parse_money, plain_money};
use crate::presentation::receipt;
use crate::presentation::{OrderCustomerOption, ProductRow};

use super::{format_phone_display, msg, parse_id, payment_method_from_index, Controller};

/// Item em memória no carrinho do PDV antes do fechamento.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdvCartLine {
    pub product_id: String,
    pub sku: String,
    pub name: String,
    pub quantity: i64,
    pub unit_price_cents: i64,
    pub discount_cents: i64,
    pub max_stock: i64,
}

impl PdvCartLine {
    pub fn line_total_cents(&self) -> i64 {
        let gross = (self.unit_price_cents).saturating_mul(self.quantity);
        gross.saturating_sub(self.discount_cents).max(0)
    }
}

/// Parcela/forma de pagamento adicionada na fila de fechamento do PDV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdvPaymentLine {
    pub method_index: i32,
    pub method_label: String,
    pub account_index: i32,
    pub account_label: String,
    pub amount_cents: i64,
}

/// Totais calculados ao vivo para o rodapé do carrinho do PDV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdvTotals {
    pub subtotal_text: String,
    pub discount_text: String,
    pub total_text: String,
    pub total_cents: i64,
    pub paid_text: String,
    pub remaining_text: String,
    pub remaining_cents: i64,
    pub change_text: String,
    pub item_count: i32,
}

/// Resultado retornado à UI após concluir uma venda no PDV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdvCheckoutFeedback {
    pub sale_id: String,
    pub sale_number: String,
    pub message: String,
    pub receipt_text: String,
    pub amount_tendered_cents: i64,
    pub change_due_cents: i64,
    pub change_text: String,
}

impl Controller {
    /// Lista produtos ativos para o catálogo rápido do PDV.
    pub fn pdv_product_rows(&mut self, search: &str) -> Result<Vec<ProductRow>, String> {
        self.pdv_product_rows_filtered(search, 0)
    }

    /// Lista produtos ativos filtrados por busca e categoria (`0` = Todas).
    pub fn pdv_product_rows_filtered(
        &mut self,
        search: &str,
        category_index: i32,
    ) -> Result<Vec<ProductRow>, String> {
        self.load_lookups()?;
        let filter = ProductFilter {
            text: super::non_empty(search),
            category_id: self.category_at(category_index),
            include_inactive: false,
            ..ProductFilter::default()
        };
        let products = Catalog::new(&mut self.db, &self.clock)
            .search_products(&filter)
            .map_err(msg)?;
        Ok(products.iter().map(|product| self.product_row(product)).collect())
    }

    /// Lista opções de categorias para as abas de filtro do PDV ("Todos" na posição 0).
    pub fn pdv_category_options(&mut self) -> Result<Vec<slint::SharedString>, String> {
        self.load_lookups()?;
        let mut options = Vec::with_capacity(self.categories.len() + 1);
        options.push(slint::SharedString::from("Todos"));
        for cat in &self.categories {
            options.push(slint::SharedString::from(cat.name()));
        }
        Ok(options)
    }

    /// Calcula subtotal, desconto, total, pago, restante e troco estimado para o PDV.
    pub fn pdv_totals(
        &self,
        cart: &[PdvCartLine],
        order_discount_str: &str,
        payment_lines: &[PdvPaymentLine],
        amount_tendered_str: &str,
        payment_method_index: i32,
    ) -> PdvTotals {
        let subtotal_cents: i64 = cart.iter().map(PdvCartLine::line_total_cents).sum();
        let discount_cents = if order_discount_str.trim().is_empty() {
            0
        } else {
            parse_money("desconto", order_discount_str)
                .map(Money::cents)
                .unwrap_or(0)
                .max(0)
        };
        let total_cents = subtotal_cents.saturating_sub(discount_cents).max(0);
        let item_count: i32 = cart.iter().map(|c| c.quantity as i32).sum();

        let queued_cents: i64 = payment_lines.iter().map(|p| p.amount_cents).sum();
        let has_queued_cash = payment_lines.iter().any(|p| p.method_index == 0);
        let paid_cents = queued_cents.min(total_cents);
        let remaining_cents = total_cents.saturating_sub(queued_cents);

        let typed_cents = if amount_tendered_str.trim().is_empty() {
            0
        } else {
            parse_money("valor recebido", amount_tendered_str)
                .map(Money::cents)
                .unwrap_or(0)
                .max(0)
        };

        let change_cents = if queued_cents > total_cents && has_queued_cash {
            queued_cents - total_cents
        } else if payment_method_index == 0 && typed_cents > remaining_cents && total_cents > 0 {
            typed_cents - remaining_cents
        } else {
            0
        };

        PdvTotals {
            subtotal_text: Money::from_cents(subtotal_cents).to_string(),
            discount_text: Money::from_cents(discount_cents).to_string(),
            total_text: Money::from_cents(total_cents).to_string(),
            total_cents,
            paid_text: Money::from_cents(paid_cents).to_string(),
            remaining_text: Money::from_cents(remaining_cents).to_string(),
            remaining_cents,
            change_text: Money::from_cents(change_cents).to_string(),
            item_count,
        }
    }

    /// Monta uma entrada de pagamento para a lista de múltiplas formas do PDV.
    pub fn pdv_build_payment_line(
        &mut self,
        method_index: i32,
        account_index: i32,
        account_label: &str,
        amount_str: &str,
        remaining_cents: i64,
    ) -> Result<PdvPaymentLine, String> {
        let amount = if amount_str.trim().is_empty() {
            if remaining_cents <= 0 {
                return Err("O total da venda já foi atingido pelos pagamentos adicionados.".to_owned());
            }
            Money::from_cents(remaining_cents)
        } else {
            parse_money("valor do pagamento", amount_str)?
        };
        if amount <= Money::ZERO {
            return Err("Informe um valor maior que zero para adicionar o pagamento.".to_owned());
        }
        let method = payment_method_from_index(method_index);
        if method != PaymentMethod::Cash && amount.cents() > remaining_cents {
            return Err(format!(
                "O valor informado excede o saldo restante de {}.",
                Money::from_cents(remaining_cents)
            ));
        }
        Ok(PdvPaymentLine {
            method_index,
            method_label: pdv_method_label(method).to_owned(),
            account_index,
            account_label: account_label.to_owned(),
            amount_cents: amount.cents(),
        })
    }

    /// Executa o fechamento rápido de balcão no PDV (com uma ou múltiplas formas de pagamento)
    /// e devolve o resumo + texto do recibo.
    #[allow(clippy::too_many_arguments)]
    pub fn pdv_checkout(
        &mut self,
        customer_index: i32,
        cart: &[PdvCartLine],
        order_discount_str: &str,
        payment_lines: &[PdvPaymentLine],
        payment_method_index: i32,
        amount_tendered_str: &str,
        account_index: i32,
        notes: &str,
    ) -> Result<PdvCheckoutFeedback, String> {
        if cart.is_empty() {
            return Err("Adicione pelo menos um produto ao carrinho antes de finalizar.".to_owned());
        }
        self.load_lookups()?;

        let customer_id = if customer_index <= 0 {
            None
        } else {
            let idx = (customer_index - 1) as usize;
            let customer = self
                .customers
                .get(idx)
                .ok_or_else(|| "Cliente selecionado não encontrado.".to_owned())?;
            Some(customer.id())
        };

        let mut items = Vec::with_capacity(cart.len());
        let mut subtotal_cents: i64 = 0;
        for line in cart {
            let product_id = parse_id(&line.product_id)?;
            subtotal_cents = subtotal_cents.saturating_add(line.line_total_cents());
            items.push(PdvItemInput {
                product_id,
                quantity: line.quantity,
                unit_price: Money::from_cents(line.unit_price_cents),
                discount: Money::from_cents(line.discount_cents),
            });
        }

        let order_discount = if order_discount_str.trim().is_empty() {
            Money::ZERO
        } else {
            parse_money("desconto", order_discount_str)?
        };
        let total_cents = subtotal_cents.saturating_sub(order_discount.cents()).max(0);

        let mut payments = Vec::new();
        if payment_lines.is_empty() {
            let amount_tendered = if amount_tendered_str.trim().is_empty() {
                Money::from_cents(total_cents)
            } else {
                parse_money("valor recebido", amount_tendered_str)?
            };
            if amount_tendered > Money::ZERO {
                let method = payment_method_from_index(payment_method_index);
                let account_id = self.payment_account_id(account_index)?;
                payments.push(PdvPaymentInput {
                    method,
                    amount_tendered,
                    account_id,
                });
            }
        } else {
            let mut queued_total: i64 = 0;
            for line in payment_lines {
                queued_total = queued_total.saturating_add(line.amount_cents);
                let method = payment_method_from_index(line.method_index);
                let account_id = self.payment_account_id(line.account_index)?;
                payments.push(PdvPaymentInput {
                    method,
                    amount_tendered: Money::from_cents(line.amount_cents),
                    account_id,
                });
            }
            // Se o usuário digitou um valor restante no campo e não clicou "+ Adicionar",
            // inclui automaticamente como última parcela.
            if !amount_tendered_str.trim().is_empty() {
                let extra = parse_money("valor recebido", amount_tendered_str)?;
                if extra > Money::ZERO {
                    let method = payment_method_from_index(payment_method_index);
                    let account_id = self.payment_account_id(account_index)?;
                    payments.push(PdvPaymentInput {
                        method,
                        amount_tendered: extra,
                        account_id,
                    });
                }
            } else if queued_total == 0 {
                return Err("Adicione pelo menos um pagamento válido.".to_owned());
            }
        }

        let result = Pdv::new(&mut self.db, &self.clock)
            .checkout(PdvCheckoutInput {
                customer_id,
                items,
                order_discount,
                payments,
                notes: notes.to_owned(),
            })
            .map_err(msg)?;

        let receipt_data = Pdv::new(&mut self.db, &self.clock)
            .receipt_data(
                result.sale_id,
                Some(result.amount_tendered),
                Some(result.change_due),
            )
            .map_err(msg)?;

        let receipt_text = receipt::format_receipt_text(&receipt_data, "Gestão Comercial");
        let change_text = result.change_due.to_string();
        let message = if result.change_due > Money::ZERO {
            format!(
                "Venda {} concluída! Troco: {}.",
                result.sale_number, change_text
            )
        } else if result.completed {
            format!("Venda {} concluída e quitada!", result.sale_number)
        } else {
            format!(
                "Venda {} registrada com saldo em aberto.",
                result.sale_number
            )
        };

        Ok(PdvCheckoutFeedback {
            sale_id: result.sale_id.to_string(),
            sale_number: result.sale_number,
            message,
            receipt_text,
            amount_tendered_cents: result.amount_tendered.cents(),
            change_due_cents: result.change_due.cents(),
            change_text,
        })
    }

    /// Busca os dados estruturados de recibo para uma venda.
    pub fn receipt_data(
        &mut self,
        sale_id: &str,
        amount_tendered_cents: Option<i64>,
        change_due_cents: Option<i64>,
    ) -> Result<ReceiptData, String> {
        let id = parse_id(sale_id)?;
        Pdv::new(&mut self.db, &self.clock)
            .receipt_data(
                id,
                amount_tendered_cents.map(Money::from_cents),
                change_due_cents.map(Money::from_cents),
            )
            .map_err(msg)
    }

    /// Retorna o texto formatado do recibo de uma venda para pré-visualização.
    pub fn sale_receipt_text(
        &mut self,
        sale_id: &str,
        amount_tendered_cents: Option<i64>,
        change_due_cents: Option<i64>,
    ) -> Result<String, String> {
        let data = self.receipt_data(sale_id, amount_tendered_cents, change_due_cents)?;
        Ok(receipt::format_receipt_text(&data, "Gestão Comercial"))
    }

    /// Gera o recibo HTML da venda e abre no navegador/visualizador padrão para impressão.
    pub fn print_sale_receipt(
        &mut self,
        sale_id: &str,
        amount_tendered_cents: Option<i64>,
        change_due_cents: Option<i64>,
    ) -> Result<String, String> {
        let data = self.receipt_data(sale_id, amount_tendered_cents, change_due_cents)?;
        let base_dir = self
            .config
            .database_path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let issuer = IssuerService::new(&mut self.db, &self.clock)
            .get()
            .map_err(msg)?;
        let issuer_info = receipt::IssuerPrintInfo::from_issuer(issuer.as_ref());
        let path = receipt::print_receipt_with_issuer_in_browser(&data, &base_dir, &issuer_info)?;
        Ok(format!("Recibo {} aberto para impressão ({}).", data.sale_number, path.display()))
    }

    /// Filtra clientes ativos para o PDV por nome ou telefone/WhatsApp.
    /// O índice retornado (`idx + 1`) corresponde ao esperado por `pdv_checkout`.
    pub fn search_pdv_customers(&self, query: &str) -> Vec<OrderCustomerOption> {
        if !query.chars().any(|ch| ch.is_alphanumeric()) {
            return Vec::new();
        }
        let key = search_key(query);
        let digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
        let mut results = Vec::new();
        if !key.is_empty() && "consumidor final avulso".contains(&key) {
            results.push(OrderCustomerOption {
                id: "".into(),
                index: 0,
                name: "Consumidor Final (Avulso)".into(),
                phone: "".into(),
                address_hint: "".into(),
            });
        }
        for (idx, customer) in self.customers.iter().enumerate() {
            if !customer.is_active() {
                continue;
            }
            let data = customer.data();
            let name_matches = !key.is_empty() && search_key(&data.name).contains(&key);
            let phone_matches = !digits.is_empty()
                && (data
                    .phone
                    .as_deref()
                    .is_some_and(|p| p.contains(&digits))
                    || data
                        .whatsapp
                        .as_deref()
                        .is_some_and(|w| w.contains(&digits)));
            if name_matches || phone_matches {
                let raw_phone = data
                    .phone
                    .as_deref()
                    .or(data.whatsapp.as_deref())
                    .unwrap_or("");
                results.push(OrderCustomerOption {
                    id: customer.id().to_string().into(),
                    index: (idx + 1) as i32,
                    name: data.name.as_str().into(),
                    phone: format_phone_display(raw_phone).into(),
                    address_hint: "".into(),
                });
            }
        }
        results
    }

    /// Retorna nome e telefone formatado do cliente do PDV pelo índice (`<= 0` é Consumidor Final).
    pub fn pdv_customer_info(&self, customer_index: i32) -> (String, String) {
        if customer_index <= 0 {
            return ("Consumidor Final (Avulso)".to_owned(), String::new());
        }
        let Some(customer) = self.customers.get((customer_index - 1) as usize) else {
            return ("Consumidor Final (Avulso)".to_owned(), String::new());
        };
        let data = customer.data();
        let raw_phone = data
            .phone
            .as_deref()
            .or(data.whatsapp.as_deref())
            .unwrap_or("");
        (data.name.clone(), format_phone_display(raw_phone))
    }

    /// Formata o total atual em edição (`1234,56`) para preencher rapidamente o valor recebido.
    pub fn pdv_plain_total(&self, total_cents: i64) -> String {
        plain_money(Money::from_cents(total_cents))
    }

    /// Monta um `PdvCartLine` a partir do ID do produto ativo selecionado no catálogo.
    pub fn pdv_cart_line_for_product(&mut self, product_id: &str) -> Result<PdvCartLine, String> {
        self.load_lookups()?;
        let id = parse_id(product_id)?;
        let product = self
            .products
            .iter()
            .find(|p| p.id() == id)
            .ok_or_else(|| "Produto não encontrado ou inativo.".to_owned())?;
        if product.stock() <= 0 {
            return Err(format!("Produto \"{}\" está sem estoque disponível.", product.data().name));
        }
        Ok(PdvCartLine {
            product_id: product.id().to_string(),
            sku: product.data().sku.clone(),
            name: product.data().name.clone(),
            quantity: 1,
            unit_price_cents: product.data().sale_price.cents(),
            discount_cents: 0,
            max_stock: product.stock(),
        })
    }
}

fn pdv_method_label(method: PaymentMethod) -> &'static str {
    match method {
        PaymentMethod::Cash => "Dinheiro",
        PaymentMethod::Pix => "Pix",
        PaymentMethod::CreditCard => "Cartão Crédito",
        PaymentMethod::DebitCard => "Cartão Débito",
    }
}

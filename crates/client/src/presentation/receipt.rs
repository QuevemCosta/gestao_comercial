//! Formatação, salvamento e abertura para impressão de recibos (térmico 80mm / A4).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::application::pdv::ReceiptData;
use crate::domain::payment::PaymentMethod;
use crate::domain::sale::SaleStatus;
use crate::domain::value_objects::Money;

/// Gera uma representação em texto (42 colunas) ideal para pré-visualização no PDV
/// ou envio para impressoras térmicas de texto.
pub fn format_receipt_text(receipt: &ReceiptData, store_name: &str) -> String {
    let sep = "------------------------------------------";
    let mut out = String::new();

    let title = if store_name.trim().is_empty() {
        "GESTÃO COMERCIAL"
    } else {
        store_name.trim()
    };
    out.push_str(&format!("{title}\n"));
    out.push_str(&format!("COMPROVANTE DE VENDA {}\n", receipt.sale_number));
    out.push_str(&format!("{sep}\n"));
    out.push_str(&format!(
        "Data: {}   Situação: {}\n",
        receipt.issued_at.format("%d/%m/%Y %H:%M"),
        sale_status_label(receipt.status)
    ));
    out.push_str(&format!("Cliente: {}\n", receipt.customer_name));
    if let Some(doc) = &receipt.customer_document {
        if !doc.is_empty() {
            out.push_str(&format!("Doc.: {doc}\n"));
        }
    }
    if let Some(phone) = &receipt.customer_phone {
        if !phone.is_empty() {
            out.push_str(&format!("Tel.: {phone}\n"));
        }
    }
    out.push_str(&format!("{sep}\n"));
    out.push_str("ITEM                    QTDxUNIT     TOTAL\n");
    out.push_str(&format!("{sep}\n"));

    for item in &receipt.items {
        out.push_str(&format!("{}\n", item.product_name));
        let qty_unit = format!("{} x {}", item.quantity, item.unit_price.to_string());
        let total = item.line_total.to_string();
        out.push_str(&format!("  {qty_unit:<26} {total:>13}\n"));
        if item.discount > Money::ZERO {
            out.push_str(&format!(
                "  Desconto item: -{:<25}\n",
                item.discount.to_string()
            ));
        }
    }

    out.push_str(&format!("{sep}\n"));
    out.push_str(&format!(
        "{:<26} {:>15}\n",
        "Subtotal:",
        receipt.subtotal.to_string()
    ));
    if receipt.order_discount > Money::ZERO {
        out.push_str(&format!(
            "{:<26} {:>15}\n",
            "Desconto:",
            format!("-{}", receipt.order_discount.to_string())
        ));
    }
    out.push_str(&format!(
        "{:<26} {:>15}\n",
        "TOTAL:",
        receipt.total.to_string()
    ));

    if !receipt.payments.is_empty() {
        out.push_str(&format!("{sep}\n"));
        out.push_str("PAGAMENTOS:\n");
        for p in &receipt.payments {
            out.push_str(&format!(
                "  {:<24} {:>15}\n",
                payment_method_label(p.method),
                p.amount.to_string()
            ));
        }
    }

    if let Some(tendered) = receipt.amount_tendered {
        if tendered > Money::ZERO {
            out.push_str(&format!(
                "{:<26} {:>15}\n",
                "Valor recebido:",
                tendered.to_string()
            ));
        }
    }
    if let Some(change) = receipt.change_due {
        if change > Money::ZERO {
            out.push_str(&format!(
                "{:<26} {:>15}\n",
                "Troco:",
                change.to_string()
            ));
        }
    }
    if receipt.balance > Money::ZERO {
        out.push_str(&format!(
            "{:<26} {:>15}\n",
            "Saldo em aberto:",
            receipt.balance.to_string()
        ));
    }

    if !receipt.notes.trim().is_empty() {
        out.push_str(&format!("{sep}\n"));
        out.push_str(&format!("Obs.: {}\n", receipt.notes.trim()));
    }

    out.push_str(&format!("{sep}\n"));
    out.push_str("Documento sem valor fiscal.\n");
    out.push_str("Obrigado pela preferência!\n");
    out
}

/// Gera HTML formatado para impressão em bobina térmica 80mm ou folha A4.
pub fn format_receipt_html(receipt: &ReceiptData, store_name: &str) -> String {
    let title = if store_name.trim().is_empty() {
        "Gestão Comercial"
    } else {
        store_name.trim()
    };

    let mut items_html = String::new();
    for item in &receipt.items {
        items_html.push_str(&format!(
            "<tr><td colspan=\"3\" class=\"item-name\">{}</td></tr>\
             <tr><td>{} x {}</td><td class=\"num\">{}</td><td class=\"num\"><strong>{}</strong></td></tr>",
            escape_html(&item.product_name),
            item.quantity,
            escape_html(&item.unit_price.to_string()),
            if item.discount > Money::ZERO {
                format!("-{}", escape_html(&item.discount.to_string()))
            } else {
                String::new()
            },
            escape_html(&item.line_total.to_string())
        ));
    }

    let mut payments_html = String::new();
    for p in &receipt.payments {
        payments_html.push_str(&format!(
            "<div class=\"row\"><span>{} ({})</span><span>{}</span></div>",
            escape_html(payment_method_label(p.method)),
            p.occurred_at.format("%d/%m %H:%M"),
            escape_html(&p.amount.to_string())
        ));
    }

    let doc_line = receipt
        .customer_document
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|d| format!("<div>Doc.: {}</div>", escape_html(d)))
        .unwrap_or_default();
    let phone_line = receipt
        .customer_phone
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|p| format!("<div>Tel.: {}</div>", escape_html(p)))
        .unwrap_or_default();
    let discount_row = if receipt.order_discount > Money::ZERO {
        format!(
            "<div class=\"row\"><span>Desconto</span><span>-{}</span></div>",
            escape_html(&receipt.order_discount.to_string())
        )
    } else {
        String::new()
    };
    let tendered_row = receipt
        .amount_tendered
        .filter(|v| *v > Money::ZERO)
        .map(|v| {
            format!(
                "<div class=\"row\"><span>Valor recebido</span><span>{}</span></div>",
                escape_html(&v.to_string())
            )
        })
        .unwrap_or_default();
    let change_row = receipt
        .change_due
        .filter(|v| *v > Money::ZERO)
        .map(|v| {
            format!(
                "<div class=\"row\"><span>Troco</span><span>{}</span></div>",
                escape_html(&v.to_string())
            )
        })
        .unwrap_or_default();
    let balance_row = if receipt.balance > Money::ZERO {
        format!(
            "<div class=\"row\"><span>Saldo a receber</span><span>{}</span></div>",
            escape_html(&receipt.balance.to_string())
        )
    } else {
        String::new()
    };
    let notes_block = if receipt.notes.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<hr><div class=\"muted\">Obs.: {}</div>",
            escape_html(receipt.notes.trim())
        )
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="pt-BR">
<head>
<meta charset="utf-8">
<title>Recibo {sale_number}</title>
<style>
  @page {{ size: 80mm auto; margin: 4mm; }}
  * {{ box-sizing: border-box; }}
  body {{
    font-family: 'Segoe UI', Tahoma, Arial, sans-serif;
    font-size: 12px;
    color: #111827;
    margin: 0;
    padding: 16px;
    background: #f3f4f6;
  }}
  .toolbar {{
    max-width: 300px;
    margin: 0 auto 12px auto;
    display: flex;
    gap: 8px;
    justify-content: center;
  }}
  .btn {{
    background: #2563eb;
    color: #fff;
    border: none;
    border-radius: 6px;
    padding: 8px 16px;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
  }}
  .receipt {{
    width: 100%;
    max-width: 300px;
    margin: 0 auto;
    background: #fff;
    padding: 14px;
    border: 1px solid #e5e7eb;
    border-radius: 6px;
  }}
  .center {{ text-align: center; }}
  h1 {{ font-size: 15px; margin: 0 0 2px 0; }}
  .muted {{ color: #4b5563; font-size: 11px; }}
  hr {{ border: none; border-top: 1px dashed #9ca3af; margin: 8px 0; }}
  table {{ width: 100%; border-collapse: collapse; font-size: 11.5px; }}
  td {{ padding: 2px 0; vertical-align: top; }}
  .item-name {{ font-weight: 600; padding-top: 4px; }}
  .num {{ text-align: right; white-space: nowrap; }}
  .row {{ display: flex; justify-content: space-between; margin: 2px 0; }}
  .total {{ font-size: 14px; font-weight: 700; margin-top: 4px; }}
  @media print {{
    body {{ background: #fff; padding: 0; }}
    .toolbar {{ display: none; }}
    .receipt {{ border: none; max-width: none; padding: 0; border-radius: 0; }}
  }}
</style>
</head>
<body>
  <div class="toolbar">
    <button class="btn" onclick="window.print()">Imprimir Recibo</button>
  </div>
  <div class="receipt">
    <div class="center">
      <h1>{title}</h1>
      <div class="muted">Comprovante de Venda <strong>{sale_number}</strong></div>
      <div class="muted">{issued_at} • {status}</div>
    </div>
    <hr>
    <div><strong>Cliente:</strong> {customer_name}</div>
    {doc_line}
    {phone_line}
    <hr>
    <table>
      <tbody>
        {items_html}
      </tbody>
    </table>
    <hr>
    <div class="row"><span>Subtotal</span><span>{subtotal}</span></div>
    {discount_row}
    <div class="row total"><span>TOTAL</span><span>{total}</span></div>
    <hr>
    {payments_html}
    {tendered_row}
    {change_row}
    {balance_row}
    {notes_block}
    <hr>
    <div class="center muted">Documento sem valor fiscal.<br>Obrigado pela preferência!</div>
  </div>
</body>
</html>
"#,
        sale_number = escape_html(&receipt.sale_number),
        title = escape_html(title),
        issued_at = receipt.issued_at.format("%d/%m/%Y %H:%M"),
        status = escape_html(sale_status_label(receipt.status)),
        customer_name = escape_html(&receipt.customer_name),
        doc_line = doc_line,
        phone_line = phone_line,
        items_html = items_html,
        subtotal = escape_html(&receipt.subtotal.to_string()),
        discount_row = discount_row,
        total = escape_html(&receipt.total.to_string()),
        payments_html = payments_html,
        tendered_row = tendered_row,
        change_row = change_row,
        balance_row = balance_row,
        notes_block = notes_block,
    )
}

/// Salva o recibo em `<base_dir>/recibos/recibo_<numero>.html` e retorna o caminho gerado.
pub fn save_receipt_html(
    receipt: &ReceiptData,
    base_dir: &Path,
    store_name: &str,
) -> Result<PathBuf, String> {
    let dir = base_dir.join("recibos");
    fs::create_dir_all(&dir).map_err(|err| format!("falha ao criar pasta de recibos: {err}"))?;
    let safe_number: String = receipt
        .sale_number
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    let path = dir.join(format!("recibo_{safe_number}.html"));
    let html = format_receipt_html(receipt, store_name);
    fs::write(&path, html).map_err(|err| format!("falha ao gravar recibo: {err}"))?;
    Ok(path)
}

/// Salva o recibo em HTML e abre no navegador/visualizador padrão do sistema para impressão.
pub fn print_receipt_in_browser(
    receipt: &ReceiptData,
    base_dir: &Path,
    store_name: &str,
) -> Result<PathBuf, String> {
    let path = save_receipt_html(receipt, base_dir, store_name)?;
    open_path_in_os(&path)?;
    Ok(path)
}

pub(crate) fn open_path_in_os(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let target = path.to_string_lossy().to_string();
        Command::new("cmd")
            .args(["/C", "start", "", &target])
            .spawn()
            .map_err(|err| format!("não foi possível abrir o recibo para impressão: {err}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|err| format!("não foi possível abrir o recibo para impressão: {err}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|err| format!("não foi possível abrir o recibo para impressão: {err}"))?;
    }
    Ok(())
}

fn payment_method_label(method: PaymentMethod) -> &'static str {
    match method {
        PaymentMethod::Cash => "Dinheiro",
        PaymentMethod::Pix => "Pix",
        PaymentMethod::DebitCard => "Cartão de débito",
        PaymentMethod::CreditCard => "Cartão de crédito",
    }
}

fn sale_status_label(status: SaleStatus) -> &'static str {
    match status {
        SaleStatus::Confirmed => "Confirmada",
        SaleStatus::Completed => "Concluída",
        SaleStatus::Cancelled => "Cancelada",
    }
}

pub(crate) fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

//! Formatação, salvamento e abertura para impressão de recibos (térmico 80mm / A4).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::application::pdv::ReceiptData;
use crate::domain::customer::PersonType;
use crate::domain::issuer::Issuer;
use crate::domain::payment::PaymentMethod;
use crate::domain::sale::SaleStatus;
use crate::domain::value_objects::Money;

/// Dados do emitente formatados para exibição em recibos e termos.
#[derive(Debug, Clone, Default)]
pub struct IssuerPrintInfo {
    pub display_name: String,
    pub legal_name: String,
    pub document_line: String,
    pub ie_im_line: String,
    pub address: String,
    pub contact_line: String,
    pub contact_person: String,
    pub logo_data_uri: Option<String>,
}

impl IssuerPrintInfo {
    pub fn with_name(store_name: &str) -> Self {
        let name = if store_name.trim().is_empty() {
            "Gestão Comercial".to_owned()
        } else {
            store_name.trim().to_owned()
        };
        Self {
            display_name: name,
            ..Self::default()
        }
    }

    pub fn from_issuer(issuer: Option<&Issuer>) -> Self {
        let Some(issuer) = issuer else {
            return Self::with_name("Gestão Comercial");
        };
        let d = issuer.data();
        let display_name = issuer.display_name().to_owned();
        let legal_name = if d.legal_name != display_name {
            d.legal_name.clone()
        } else {
            String::new()
        };
        let doc_formatted = super::rental_term::format_tax_id(&d.document);
        let doc_prefix = match d.person_type {
            PersonType::Individual => "CPF",
            PersonType::Company => "CNPJ",
        };
        let document_line = if doc_formatted.is_empty() {
            String::new()
        } else {
            format!("{doc_prefix}: {doc_formatted}")
        };

        let mut ie_im = Vec::new();
        if !d.state_registration.is_empty() {
            ie_im.push(format!("IE: {}", d.state_registration));
        }
        if !d.municipal_registration.is_empty() {
            ie_im.push(format!("IM: {}", d.municipal_registration));
        }

        let mut contacts = Vec::new();
        if let Some(p) = d.phone.as_deref().filter(|s| !s.is_empty()) {
            contacts.push(format!("Tel.: {p}"));
        }
        if let Some(w) = d.whatsapp.as_deref().filter(|s| !s.is_empty()) {
            contacts.push(format!("WhatsApp: {w}"));
        }
        if !d.email.is_empty() {
            contacts.push(d.email.clone());
        }
        if !d.website.is_empty() {
            contacts.push(d.website.clone());
        }

        let logo_data_uri = d
            .logo_path
            .as_deref()
            .and_then(|p| load_image_data_uri(Path::new(p)));

        Self {
            display_name,
            legal_name,
            document_line,
            ie_im_line: ie_im.join(" • "),
            address: issuer.formatted_address().unwrap_or_default(),
            contact_line: contacts.join(" • "),
            contact_person: d.contact_person.clone(),
            logo_data_uri,
        }
    }
}

fn load_image_data_uri(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
        return None;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        _ => return None,
    };
    Some(format!("data:{mime};base64,{}", encode_base64(&bytes)))
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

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
    let issuer = IssuerPrintInfo::with_name(store_name);
    format_receipt_html_with_issuer(receipt, &issuer)
}

/// Gera HTML formatado para impressão usando os dados completos do emitente.
pub fn format_receipt_html_with_issuer(
    receipt: &ReceiptData,
    issuer: &IssuerPrintInfo,
) -> String {
    let title = if issuer.display_name.trim().is_empty() {
        "Gestão Comercial"
    } else {
        issuer.display_name.trim()
    };
    let logo_html = issuer
        .logo_data_uri
        .as_deref()
        .map(|uri| format!("<img src=\"{uri}\" alt=\"Logo\" style=\"max-width:120px;max-height:56px;margin-bottom:6px;\">"))
        .unwrap_or_default();
    let issuer_meta = [
        issuer.legal_name.as_str(),
        issuer.document_line.as_str(),
        issuer.ie_im_line.as_str(),
        issuer.address.as_str(),
        issuer.contact_line.as_str(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .map(|s| format!("<div class=\"muted\">{}</div>", escape_html(s)))
    .collect::<Vec<_>>()
    .join("");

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
      {logo_html}
      <h1>{title}</h1>
      {issuer_meta}
      <div class="muted" style="margin-top:4px;">Comprovante de Venda <strong>{sale_number}</strong></div>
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
        logo_html = logo_html,
        issuer_meta = issuer_meta,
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
    let issuer = IssuerPrintInfo::with_name(store_name);
    save_receipt_html_with_issuer(receipt, base_dir, &issuer)
}

/// Salva o recibo em `<base_dir>/recibos/recibo_<numero>.html` usando os dados do emitente.
pub fn save_receipt_html_with_issuer(
    receipt: &ReceiptData,
    base_dir: &Path,
    issuer: &IssuerPrintInfo,
) -> Result<PathBuf, String> {
    let dir = base_dir.join("recibos");
    fs::create_dir_all(&dir).map_err(|err| format!("falha ao criar pasta de recibos: {err}"))?;
    let safe_number: String = receipt
        .sale_number
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    let path = dir.join(format!("recibo_{safe_number}.html"));
    let html = format_receipt_html_with_issuer(receipt, issuer);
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

/// Salva o recibo com dados do emitente e abre no navegador para impressão.
pub fn print_receipt_with_issuer_in_browser(
    receipt: &ReceiptData,
    base_dir: &Path,
    issuer: &IssuerPrintInfo,
) -> Result<PathBuf, String> {
    let path = save_receipt_html_with_issuer(receipt, base_dir, issuer)?;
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

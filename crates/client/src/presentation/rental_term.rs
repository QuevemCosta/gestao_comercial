//! Formatação, salvamento e abertura para impressão do Termo de Responsabilidade de Locação (A4).

use std::fs;
use std::path::{Path, PathBuf};

use chrono::NaiveDateTime;

use crate::domain::value_objects::Money;

use super::receipt::{escape_html, open_path_in_os, IssuerPrintInfo};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RentalTermItem {
    pub name: String,
    pub description: String,
    pub quantity: i64,
    pub unit_price: Money,
    pub line_total: Money,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RentalTermData {
    pub rental_number: String,
    pub status_label: String,
    pub issued_at: NaiveDateTime,
    pub period_start: NaiveDateTime,
    pub period_end: NaiveDateTime,
    pub picked_up_at: Option<NaiveDateTime>,
    pub customer_name: String,
    pub customer_document: Option<String>,
    pub customer_phone: Option<String>,
    pub customer_address: Option<String>,
    pub items: Vec<RentalTermItem>,
    pub subtotal: Money,
    pub discount: Money,
    pub total: Money,
    pub paid: Money,
    pub balance: Money,
}

/// Formata CPF (11 dígitos) ou CNPJ (14 dígitos) para exibição legível.
pub fn format_tax_id(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    match digits.len() {
        11 => format!(
            "{}.{}.{}-{}",
            &digits[0..3],
            &digits[3..6],
            &digits[6..9],
            &digits[9..11]
        ),
        14 => format!(
            "{}.{}.{}/{}-{}",
            &digits[0..2],
            &digits[2..5],
            &digits[5..8],
            &digits[8..12],
            &digits[12..14]
        ),
        _ => raw.trim().to_owned(),
    }
}

/// Gera o documento HTML em formato A4 do Termo de Responsabilidade de Locação para assinatura do cliente.
pub fn format_rental_term_html(term: &RentalTermData, store_name: &str) -> String {
    let issuer = IssuerPrintInfo::with_name(store_name);
    format_rental_term_html_with_issuer(term, &issuer)
}

/// Gera o Termo de Responsabilidade em formato A4 usando os dados completos do emitente.
pub fn format_rental_term_html_with_issuer(
    term: &RentalTermData,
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
        .map(|uri| format!("<img src=\"{uri}\" alt=\"Logo\" style=\"max-width:130px;max-height:58px;margin-right:12px;\">"))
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
    .map(|s| format!("<div class=\"issuer-meta\">{}</div>", escape_html(s)))
    .collect::<Vec<_>>()
    .join("");
    let issuer_sig_sub = if issuer.contact_person.trim().is_empty() {
        "LOCADORA — Responsável pelo Atendimento".to_owned()
    } else {
        format!("LOCADORA — Resp.: {}", issuer.contact_person.trim())
    };

    let doc_text = term
        .customer_document
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(format_tax_id)
        .unwrap_or_else(|| "Não informado".to_owned());

    let phone_text = term
        .customer_phone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Não informado");

    let address_text = term
        .customer_address
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Não informado");

    let picked_up_line = term
        .picked_up_at
        .map(|dt| {
            format!(
                "<div><strong>Retirada efetiva:</strong> {}</div>",
                dt.format("%d/%m/%Y %H:%M")
            )
        })
        .unwrap_or_default();

    let mut items_html = String::new();
    for (idx, item) in term.items.iter().enumerate() {
        let desc_html = if item.description.trim().is_empty() {
            String::new()
        } else {
            format!(
                "<div class=\"item-desc\">{}</div>",
                escape_html(item.description.trim())
            )
        };
        items_html.push_str(&format!(
            "<tr>\
               <td class=\"center\">{index}</td>\
               <td><strong>{name}</strong>{desc}</td>\
               <td class=\"num\">{qty}</td>\
               <td class=\"num\">{unit}</td>\
               <td class=\"num\"><strong>{total}</strong></td>\
             </tr>",
            index = idx + 1,
            name = escape_html(&item.name),
            desc = desc_html,
            qty = item.quantity,
            unit = escape_html(&item.unit_price.to_string()),
            total = escape_html(&item.line_total.to_string()),
        ));
    }

    let discount_row = if term.discount > Money::ZERO {
        format!(
            "<tr><td>Subtotal:</td><td class=\"num\">{}</td></tr>\
             <tr><td>Desconto:</td><td class=\"num\">-{}</td></tr>",
            escape_html(&term.subtotal.to_string()),
            escape_html(&term.discount.to_string()),
        )
    } else {
        String::new()
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="pt-BR">
<head>
<meta charset="utf-8">
<title>Termo de Responsabilidade - {rental_number}</title>
<style>
  @page {{ size: A4; margin: 14mm; }}
  * {{ box-sizing: border-box; }}
  body {{
    font-family: 'Segoe UI', Tahoma, Arial, sans-serif;
    font-size: 12px;
    line-height: 1.45;
    color: #111827;
    margin: 0;
    padding: 20px;
    background: #f3f4f6;
  }}
  .toolbar {{
    max-width: 794px;
    margin: 0 auto 14px auto;
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }}
  .btn {{
    background: #2563eb;
    color: #fff;
    border: none;
    border-radius: 6px;
    padding: 9px 18px;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
  }}
  .btn:hover {{ background: #1d4ed8; }}
  .sheet {{
    max-width: 794px;
    margin: 0 auto;
    background: #fff;
    padding: 28px 32px;
    border: 1px solid #e5e7eb;
    border-radius: 6px;
  }}
  .header {{
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    border-bottom: 2px solid #111827;
    padding-bottom: 12px;
    margin-bottom: 16px;
  }}
  .header h1 {{
    font-size: 17px;
    margin: 0 0 2px 0;
    text-transform: uppercase;
    letter-spacing: 0.4px;
  }}
  .header .subtitle {{
    font-size: 13px;
    font-weight: 700;
    color: #1f2937;
  }}
  .issuer-brand {{
    display: flex;
    align-items: center;
  }}
  .issuer-meta {{
    font-size: 11px;
    color: #4b5563;
  }}
  .header .meta {{
    text-align: right;
    font-size: 11.5px;
    color: #374151;
  }}
  .section-title {{
    font-size: 12px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.5px;
    color: #1f2937;
    background: #f3f4f6;
    padding: 5px 10px;
    border-left: 3px solid #111827;
    margin: 14px 0 8px 0;
  }}
  .grid-2 {{
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px 18px;
    font-size: 12px;
    padding: 0 4px;
  }}
  .full-row {{ grid-column: 1 / -1; }}
  table.items {{
    width: 100%;
    border-collapse: collapse;
    margin-top: 6px;
    font-size: 12px;
  }}
  table.items th {{
    background: #f9fafb;
    border: 1px solid #d1d5db;
    padding: 6px 8px;
    text-align: left;
    font-weight: 700;
    font-size: 11.5px;
  }}
  table.items td {{
    border: 1px solid #d1d5db;
    padding: 6px 8px;
    vertical-align: top;
  }}
  table.items th.center, table.items td.center {{ text-align: center; width: 38px; }}
  table.items th.num, table.items td.num {{ text-align: right; white-space: nowrap; }}
  .item-desc {{ font-size: 11px; color: #4b5563; margin-top: 2px; }}
  .totals-wrap {{
    display: flex;
    justify-content: flex-end;
    margin-top: 10px;
  }}
  table.totals {{
    width: 260px;
    border-collapse: collapse;
    font-size: 12px;
  }}
  table.totals td {{ padding: 3px 6px; }}
  table.totals td.num {{ text-align: right; white-space: nowrap; }}
  table.totals tr.grand td {{
    border-top: 1.5px solid #111827;
    font-size: 13.5px;
    font-weight: 700;
    padding-top: 5px;
  }}
  .clauses {{
    border: 1px solid #d1d5db;
    border-radius: 4px;
    padding: 12px 14px;
    background: #fafafa;
    font-size: 11.5px;
    text-align: justify;
  }}
  .clauses p {{
    margin: 0 0 8px 0;
  }}
  .clauses p:last-child {{ margin-bottom: 0; }}
  .date-line {{
    margin-top: 22px;
    text-align: right;
    font-size: 12px;
  }}
  .signatures {{
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 36px;
    margin-top: 48px;
  }}
  .sig-box {{
    text-align: center;
    font-size: 11.5px;
  }}
  .sig-line {{
    border-top: 1px solid #111827;
    padding-top: 5px;
    font-weight: 700;
  }}
  .sig-sub {{
    color: #4b5563;
    font-size: 11px;
    margin-top: 2px;
  }}
  @media print {{
    body {{ background: #fff; padding: 0; }}
    .toolbar {{ display: none; }}
    .sheet {{ border: none; max-width: none; padding: 0; border-radius: 0; }}
  }}
</style>
</head>
<body>
  <div class="toolbar">
    <button class="btn" onclick="window.print()">Imprimir Termo</button>
  </div>
  <div class="sheet">
    <div class="header">
      <div class="issuer-brand">
        {logo_html}
        <div>
          <h1>{title}</h1>
          <div class="subtitle">TERMO DE RESPONSABILIDADE DE LOCAÇÃO</div>
          {issuer_meta}
        </div>
      </div>
      <div class="meta">
        <div><strong>Locação Nº:</strong> {rental_number}</div>
        <div><strong>Situação:</strong> {status_label}</div>
        <div><strong>Emissão:</strong> {issued_at}</div>
      </div>
    </div>

    <div class="section-title">1. Identificação do Locatário (Cliente)</div>
    <div class="grid-2">
      <div><strong>Nome / Razão Social:</strong> {customer_name}</div>
      <div><strong>CPF / CNPJ:</strong> {doc_text}</div>
      <div><strong>Telefone:</strong> {phone_text}</div>
      <div><strong>Endereço:</strong> {address_text}</div>
    </div>

    <div class="section-title">2. Detalhes e Período da Locação</div>
    <div class="grid-2">
      <div><strong>Retirada prevista:</strong> {period_start}</div>
      <div><strong>Devolução prevista:</strong> {period_end}</div>
      {picked_up_line}
    </div>

    <div class="section-title">3. Relação dos Itens Locados</div>
    <table class="items">
      <thead>
        <tr>
          <th class="center">#</th>
          <th>Descrição do Item</th>
          <th class="num">Qtd.</th>
          <th class="num">Valor Unit.</th>
          <th class="num">Subtotal</th>
        </tr>
      </thead>
      <tbody>
        {items_html}
      </tbody>
    </table>

    <div class="totals-wrap">
      <table class="totals">
        <tbody>
          {discount_row}
          <tr class="grand"><td>Total da Locação:</td><td class="num">{total}</td></tr>
          <tr><td>Valor Pago:</td><td class="num">{paid}</td></tr>
          <tr><td>Saldo a Receber:</td><td class="num">{balance}</td></tr>
        </tbody>
      </table>
    </div>

    <div class="section-title">4. Termo de Responsabilidade e Ciência</div>
    <div class="clauses">
      <p><strong>1. Recebimento e Conservação:</strong> O(A) LOCATÁRIO(A) acima identificado(a) declara ter recebido os itens descritos neste termo em perfeitas condições de uso, limpeza, conservação e funcionamento, comprometendo-se a utilizá-los de forma adequada e a devolvê-los nas mesmas condições em que os recebeu, até a data e o horário previstos para devolução.</p>
      <p><strong>2. Guarda e Responsabilidade:</strong> O(A) LOCATÁRIO(A) assume integral responsabilidade pela guarda, posse e integridade dos bens locados durante todo o período em que permanecerem sob sua responsabilidade, desde a retirada até a efetiva devolução e conferência pela LOCADORA.</p>
      <p><strong>3. Ressarcimento por Danos ou Extravio:</strong> O(A) LOCATÁRIO(A) declara-se plenamente ciente e de acordo que, em caso de danos, avarias, quebra, inutilização, perda ou extravio de quaisquer itens durante o período em que estiverem sob sua responsabilidade, deverá ressarcir integralmente à LOCADORA o valor correspondente ao reparo ou à reposição dos itens danificados ou extraviados.</p>
      <p><strong>4. Atraso na Devolução:</strong> A não devolução dos itens na data e horário acordados sujeitará o(a) LOCATÁRIO(A) à cobrança de diárias adicionais proporcionais ao período de atraso, conforme valores praticados pela LOCADORA.</p>
    </div>

    <div class="date-line">
      Local e data: ________________________________________, ______ de ____________________ de __________.
    </div>

    <div class="signatures">
      <div class="sig-box">
        <div class="sig-line">{customer_name}</div>
        <div class="sig-sub">LOCATÁRIO(A) — CPF/CNPJ: {doc_text}</div>
      </div>
      <div class="sig-box">
        <div class="sig-line">{title}</div>
        <div class="sig-sub">{issuer_sig_sub}</div>
      </div>
    </div>
  </div>
</body>
</html>
"#,
        title = escape_html(title),
        logo_html = logo_html,
        issuer_meta = issuer_meta,
        issuer_sig_sub = escape_html(&issuer_sig_sub),
        rental_number = escape_html(&term.rental_number),
        status_label = escape_html(&term.status_label),
        issued_at = term.issued_at.format("%d/%m/%Y %H:%M"),
        customer_name = escape_html(&term.customer_name),
        doc_text = escape_html(&doc_text),
        phone_text = escape_html(phone_text),
        address_text = escape_html(address_text),
        period_start = term.period_start.format("%d/%m/%Y %H:%M"),
        period_end = term.period_end.format("%d/%m/%Y %H:%M"),
        picked_up_line = picked_up_line,
        items_html = items_html,
        discount_row = discount_row,
        total = escape_html(&term.total.to_string()),
        paid = escape_html(&term.paid.to_string()),
        balance = escape_html(&term.balance.to_string()),
    )
}

/// Salva o termo em `<base_dir>/termos/termo_<numero>.html` e retorna o caminho gerado.
pub fn save_rental_term_html(
    term: &RentalTermData,
    base_dir: &Path,
    store_name: &str,
) -> Result<PathBuf, String> {
    let issuer = IssuerPrintInfo::with_name(store_name);
    save_rental_term_html_with_issuer(term, base_dir, &issuer)
}

/// Salva o termo em `<base_dir>/termos/termo_<numero>.html` usando os dados do emitente.
pub fn save_rental_term_html_with_issuer(
    term: &RentalTermData,
    base_dir: &Path,
    issuer: &IssuerPrintInfo,
) -> Result<PathBuf, String> {
    let dir = base_dir.join("termos");
    fs::create_dir_all(&dir).map_err(|err| format!("falha ao criar pasta de termos: {err}"))?;
    let safe_number: String = term
        .rental_number
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    let path = dir.join(format!("termo_{safe_number}.html"));
    let html = format_rental_term_html_with_issuer(term, issuer);
    fs::write(&path, html).map_err(|err| format!("falha ao gravar termo de responsabilidade: {err}"))?;
    Ok(path)
}

/// Salva o termo de responsabilidade em HTML e abre no navegador padrão para impressão.
pub fn print_rental_term_in_browser(
    term: &RentalTermData,
    base_dir: &Path,
    store_name: &str,
) -> Result<PathBuf, String> {
    let path = save_rental_term_html(term, base_dir, store_name)?;
    open_path_in_os(&path)?;
    Ok(path)
}

/// Salva o termo com dados do emitente e abre no navegador padrão para impressão.
pub fn print_rental_term_with_issuer_in_browser(
    term: &RentalTermData,
    base_dir: &Path,
    issuer: &IssuerPrintInfo,
) -> Result<PathBuf, String> {
    let path = save_rental_term_html_with_issuer(term, base_dir, issuer)?;
    open_path_in_os(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;

    fn sample_term() -> RentalTermData {
        let dt = |d, h| {
            NaiveDate::from_ymd_opt(2026, 12, d)
                .and_then(|date| date.and_hms_opt(h, 0, 0))
                .expect("data válida")
        };
        RentalTermData {
            rental_number: "L-2026-0001".to_owned(),
            status_label: "Reservada".to_owned(),
            issued_at: dt(23, 10),
            period_start: dt(23, 14),
            period_end: dt(25, 18),
            picked_up_at: None,
            customer_name: "Maria Silva".to_owned(),
            customer_document: Some("52998224725".to_owned()),
            customer_phone: Some("11999998888".to_owned()),
            customer_address: Some("Rua das Flores, 123, Centro — São Paulo".to_owned()),
            items: vec![RentalTermItem {
                name: "Cadeira Branca".to_owned(),
                description: "Plástico reforçado".to_owned(),
                quantity: 20,
                unit_price: Money::from_cents(500),
                line_total: Money::from_cents(10_000),
            }],
            subtotal: Money::from_cents(10_000),
            discount: Money::from_cents(1_000),
            total: Money::from_cents(9_000),
            paid: Money::from_cents(4_500),
            balance: Money::from_cents(4_500),
        }
    }

    #[test]
    fn formats_cpf_and_cnpj() {
        assert_eq!(format_tax_id("52998224725"), "529.982.247-25");
        assert_eq!(format_tax_id("11222333000181"), "11.222.333/0001-81");
    }

    #[test]
    fn term_html_contains_rental_details_and_clauses() {
        let html = format_rental_term_html(&sample_term(), "Locadora Exemplo");
        assert!(html.contains("TERMO DE RESPONSABILIDADE DE LOCAÇÃO"));
        assert!(html.contains("L-2026-0001"));
        assert!(html.contains("Maria Silva"));
        assert!(html.contains("529.982.247-25"));
        assert!(html.contains("Cadeira Branca"));
        assert!(html.contains("devolvê-los nas mesmas condições em que os recebeu"));
        assert!(html.contains("ressarcir integralmente"));
        assert!(html.contains("window.print()"));
    }

    #[test]
    fn saves_term_html_to_disk() {
        let temp = std::env::temp_dir().join("gestao_comercial_term_test");
        let _ = fs::remove_dir_all(&temp);
        let path = save_rental_term_html(&sample_term(), &temp, "Locadora Exemplo")
            .expect("deve salvar arquivo HTML");
        assert!(path.exists());
        assert!(path.ends_with("termo_L-2026-0001.html"));
        let _ = fs::remove_dir_all(&temp);
    }
}

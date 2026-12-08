//! Agregação somente leitura para o Painel (Dashboard) redesenhado.
//!
//! Consome exclusivamente os casos de uso existentes (`Sales`, `Rentals`, `StockControl`,
//! `Catalog`, `Deliveries`) sem alterar nenhuma regra de negócio.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike, Weekday};

use crate::application::catalog::Catalog;
use crate::application::deliveries::Deliveries;
use crate::application::rentals::{RentalSummary, Rentals};
use crate::application::sales::{SaleSummary, Sales};
use crate::application::stock::StockControl;
use crate::domain::rental::RentalStatus;
use crate::domain::repositories::{ProductFilter, RentalFilter, SaleFilter, StockAlert};
use crate::domain::sale::SaleStatus;
use crate::domain::value_objects::Money;

use super::super::{ChartPoint, DashboardAlert};
use super::{msg, Controller};

/// Série pronta para o componente `LineAreaChart` em Slint.
#[derive(Debug, Clone, Default)]
pub struct ChartSeries {
    pub title: String,
    pub line_path: String,
    pub area_path: String,
    pub y_label_3: String,
    pub y_label_2: String,
    pub y_label_1: String,
    pub points: Vec<ChartPoint>,
}

/// Visão completa do Painel principal (KPIs, filtros, gráficos, pendências e visão geral).
#[derive(Debug, Clone, Default)]
pub struct DashboardOverview {
    pub updated_at: String,
    pub period_options: Vec<String>,

    // KPI 1: Vendido / Faturado
    pub sold_label: String,
    pub sold_value: String,
    pub sold_badge: String,

    // KPI 2: Recebido
    pub received_label: String,
    pub received_value: String,
    pub received_badge: String,
    pub received_badge_positive: bool,

    // KPI 3: A receber
    pub receivable_value: String,
    pub receivable_subtitle: String,

    // KPI 4: Locações ativas
    pub active_rentals_value: String,
    pub active_rentals_subtitle: String,

    // Gráficos
    pub sales_chart: ChartSeries,
    pub rentals_chart: ChartSeries,

    // Pendências operacionais
    pub total_alerts_count: i32,
    pub total_alerts_label: String,
    pub alerts: Vec<DashboardAlert>,

    // Visão Geral — Estoque e Logística
    pub critical_products_count: String,
    pub pending_deliveries_count: String,
    pub awaiting_delivery_count: String,
    pub awaiting_delivery_label: String,
}

impl Controller {
    /// Monta todos os indicadores, séries gráficas e alertas do Painel.
    ///
    /// - `scope_index`: `0` = Ver todas, `1` = Somente Vendas, `2` = Somente Locações.
    /// - `period_index`: `0` = Hoje, `1` = Últimos 7 dias, `2` = Este mês.
    /// - `sales_chart_period`: `0` = Hoje, `1` = Semana, `2` = Mês.
    /// - `rentals_chart_period`: `0` = Hoje, `1` = Semana, `2` = Mês.
    pub fn dashboard_overview(
        &mut self,
        scope_index: i32,
        period_index: i32,
        sales_chart_period: i32,
        rentals_chart_period: i32,
    ) -> Result<DashboardOverview, String> {
        let now = self.now();
        let today = now.date();
        let updated_at = now.format("%d/%m/%Y às %H:%M").to_string();

        let period_options = vec![
            format!("Hoje, {}", format_date_pt_br(today)),
            "Últimos 7 dias".to_owned(),
            "Este mês".to_owned(),
        ];

        // Carrega todas as vendas e locações em lote (2 consultas) para alimentar KPIs,
        // comparações com período anterior, títulos a receber e gráficos sem N+1.
        let all_sales = Sales::new(&mut self.db, &self.clock)
            .list_summaries(&SaleFilter::default())
            .map_err(msg)?;
        let all_rentals = Rentals::new(&mut self.db, &self.clock)
            .list_summaries(&RentalFilter::default())
            .map_err(msg)?;

        let (cur_from, cur_to, prev_from, prev_to, period_suffix, prev_label) =
            period_bounds(today, period_index);

        // ----- KPI 1 e KPI 2 (conforme escopo + período) -----
        let mut cur_sold = Money::ZERO;
        let mut cur_count = 0usize;
        let mut cur_received = Money::ZERO;
        let mut prev_received = Money::ZERO;
        let mut cur_payment_count = 0usize;

        if scope_index == 0 || scope_index == 1 {
            for s in all_sales
                .iter()
                .filter(|s| s.sale.status() != SaleStatus::Cancelled)
            {
                let created_date = s.sale.created_at().date();
                if created_date >= cur_from && created_date <= cur_to {
                    cur_sold = cur_sold.checked_add(s.total).map_err(msg)?;
                    cur_count += 1;
                }
                for pay in &s.payments {
                    let pd = pay.paid_at().date();
                    if pd >= cur_from && pd <= cur_to {
                        cur_received = cur_received.checked_add(pay.amount()).map_err(msg)?;
                        cur_payment_count += 1;
                    } else if pd >= prev_from && pd <= prev_to {
                        prev_received = prev_received.checked_add(pay.amount()).map_err(msg)?;
                    }
                }
            }
        }

        if scope_index == 2 {
            // Quando filtrado exclusivamente para Locações, KPI 1 e KPI 2 refletem locações.
            for r in all_rentals
                .iter()
                .filter(|r| r.rental.status() != RentalStatus::Cancelled)
            {
                let created_date = r.rental.created_at().date();
                if created_date >= cur_from && created_date <= cur_to {
                    cur_sold = cur_sold.checked_add(r.total).map_err(msg)?;
                    cur_count += 1;
                }
                for pay in &r.payments {
                    let pd = pay.paid_at().date();
                    if pd >= cur_from && pd <= cur_to {
                        cur_received = cur_received.checked_add(pay.amount()).map_err(msg)?;
                        cur_payment_count += 1;
                    } else if pd >= prev_from && pd <= prev_to {
                        prev_received = prev_received.checked_add(pay.amount()).map_err(msg)?;
                    }
                }
            }
        } else if scope_index == 0 {
            // Em "Ver todas", pagamentos de locação também entram no "Recebido" do período.
            for r in all_rentals
                .iter()
                .filter(|r| r.rental.status() != RentalStatus::Cancelled)
            {
                for pay in &r.payments {
                    let pd = pay.paid_at().date();
                    if pd >= cur_from && pd <= cur_to {
                        cur_received = cur_received.checked_add(pay.amount()).map_err(msg)?;
                        cur_payment_count += 1;
                    } else if pd >= prev_from && pd <= prev_to {
                        prev_received = prev_received.checked_add(pay.amount()).map_err(msg)?;
                    }
                }
            }
        }

        let sold_label = if scope_index == 2 {
            format!("Locado {period_suffix}")
        } else {
            format!("Vendido {period_suffix}")
        };
        let sold_badge = if scope_index == 2 {
            if cur_count == 1 {
                "+1 locação".to_owned()
            } else {
                format!("+{cur_count} locações")
            }
        } else if cur_count == 1 {
            "+1 pedido".to_owned()
        } else {
            format!("+{cur_count} pedidos")
        };

        let received_label = format!("Recebido {period_suffix}");
        let (received_badge, received_badge_positive) =
            format_delta_badge(cur_received, prev_received, prev_label, cur_payment_count);

        // ----- KPI 3: A receber (títulos em aberto conforme escopo) -----
        let mut receivable = Money::ZERO;
        let mut open_titles = 0usize;

        if scope_index == 0 || scope_index == 1 {
            for s in all_sales
                .iter()
                .filter(|s| s.sale.status() != SaleStatus::Cancelled && s.balance.cents() > 0)
            {
                receivable = receivable.checked_add(s.balance).map_err(msg)?;
                open_titles += 1;
            }
        }
        if scope_index == 0 || scope_index == 2 {
            for r in all_rentals
                .iter()
                .filter(|r| r.rental.status() != RentalStatus::Cancelled && r.balance.cents() > 0)
            {
                receivable = receivable.checked_add(r.balance).map_err(msg)?;
                open_titles += 1;
            }
        }

        let receivable_subtitle = match open_titles {
            0 => "Nenhum título em aberto".to_owned(),
            1 => "1 título".to_owned(),
            n => format!("{n} títulos"),
        };

        // ----- KPI 4: Locações ativas e alertas de locação -----
        let mut active_rentals = 0usize;
        let mut rented_units = 0i64;
        let mut late_rentals = 0usize;
        let mut returning_soon = 0usize;

        for summary in &all_rentals {
            if summary.rental.status() != RentalStatus::Active {
                continue;
            }
            active_rentals += 1;
            for line in summary.rental.lines() {
                rented_units += line.outstanding();
            }
            if summary.late {
                late_rentals += 1;
            }
            let end = summary.rental.period().end();
            if end >= now && end <= now + Duration::hours(24) {
                returning_soon += 1;
            }
        }

        let active_rentals_subtitle = match rented_units {
            0 => "Nenhum equipamento alugado".to_owned(),
            1 => "1 equipamento alugado".to_owned(),
            n => format!("{n} equipamentos alugados"),
        };

        // ----- Estoque e Logística -----
        let low_stock = StockControl::new(&mut self.db, &self.clock)
            .low_stock_products()
            .map_err(msg)?
            .len();
        let out_of_stock = Catalog::new(&mut self.db, &self.clock)
            .search_products(&ProductFilter {
                alert: Some(StockAlert::OutOfStock),
                ..ProductFilter::default()
            })
            .map_err(msg)?
            .len();
        let delivery_panel = Deliveries::new(&mut self.db, &self.clock)
            .panel()
            .map_err(msg)?;

        // ----- Pendências operacionais -----
        let pending_deliveries = delivery_panel.awaiting_deliverer;
        let total_alerts = late_rentals + pending_deliveries + out_of_stock + returning_soon;
        let total_alerts_label = match total_alerts {
            0 => "Tudo em dia".to_owned(),
            1 => "1 pendência".to_owned(),
            n => format!("{n} pendências"),
        };

        let alerts = vec![
            DashboardAlert {
                count: pad2(late_rentals).into(),
                title: "Locações atrasadas".into(),
                subtitle: "Equipamentos que deveriam ter sido devolvidos".into(),
                severity: "danger".into(),
                target: "late-rentals".into(),
            },
            DashboardAlert {
                count: pad2(pending_deliveries).into(),
                title: "Entregas pendentes".into(),
                subtitle: "Aguardando entregador".into(),
                severity: "warning".into(),
                target: "pending-deliveries".into(),
            },
            DashboardAlert {
                count: pad2(out_of_stock).into(),
                title: "Produtos sem estoque".into(),
                subtitle: "Itens críticos indisponíveis".into(),
                severity: "danger".into(),
                target: "out-of-stock".into(),
            },
            DashboardAlert {
                count: pad2(returning_soon).into(),
                title: "Devoluções próximas".into(),
                subtitle: "Previstas para as próximas 24h".into(),
                severity: "caution".into(),
                target: "returning-soon".into(),
            },
        ];

        // ----- Gráficos -----
        let sales_chart = build_sales_chart(&all_sales, now, sales_chart_period);
        let rentals_chart = build_rentals_chart(&all_rentals, now, rentals_chart_period);

        let awaiting_delivery_label = if delivery_panel.assigned == 1 {
            "Entrega aguardando".to_owned()
        } else {
            "Entregas aguardando".to_owned()
        };

        Ok(DashboardOverview {
            updated_at,
            period_options,
            sold_label,
            sold_value: cur_sold.to_string(),
            sold_badge,
            received_label,
            received_value: cur_received.to_string(),
            received_badge,
            received_badge_positive,
            receivable_value: receivable.to_string(),
            receivable_subtitle,
            active_rentals_value: pad2(active_rentals),
            active_rentals_subtitle,
            sales_chart,
            rentals_chart,
            total_alerts_count: total_alerts as i32,
            total_alerts_label,
            alerts,
            critical_products_count: pad2(low_stock),
            pending_deliveries_count: pad2(pending_deliveries),
            awaiting_delivery_count: pad2(delivery_panel.assigned),
            awaiting_delivery_label,
        })
    }
}

fn period_bounds(
    today: NaiveDate,
    period_index: i32,
) -> (
    NaiveDate,
    NaiveDate,
    NaiveDate,
    NaiveDate,
    &'static str,
    &'static str,
) {
    match period_index {
        1 => {
            let cur_from = today - Duration::days(6);
            let prev_to = cur_from - Duration::days(1);
            let prev_from = prev_to - Duration::days(6);
            (cur_from, today, prev_from, prev_to, "(7 dias)", "vs sem. ant.")
        }
        2 => {
            let cur_from = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today);
            let prev_to = cur_from - Duration::days(1);
            let prev_from =
                NaiveDate::from_ymd_opt(prev_to.year(), prev_to.month(), 1).unwrap_or(prev_to);
            (cur_from, today, prev_from, prev_to, "no mês", "vs mês ant.")
        }
        _ => {
            let yesterday = today - Duration::days(1);
            (today, today, yesterday, yesterday, "hoje", "vs ontem")
        }
    }
}

fn format_delta_badge(
    current: Money,
    previous: Money,
    prev_label: &str,
    payment_count: usize,
) -> (String, bool) {
    let cur = current.cents();
    let prev = previous.cents();
    if prev > 0 {
        let diff = cur - prev;
        let pct = ((diff as f64 / prev as f64) * 100.0).round() as i64;
        if pct >= 0 {
            (format!("↑ +{pct}% {prev_label}"), true)
        } else {
            (format!("↓ {pct}% {prev_label}"), false)
        }
    } else if payment_count == 1 {
        ("1 pagamento".to_owned(), true)
    } else {
        (format!("{payment_count} pagamentos"), true)
    }
}

fn build_sales_chart(sales: &[SaleSummary], now: NaiveDateTime, period_index: i32) -> ChartSeries {
    let today = now.date();
    let active_sales: Vec<&SaleSummary> = sales
        .iter()
        .filter(|s| s.sale.status() != SaleStatus::Cancelled)
        .collect();

    let (title, raw_buckets): (&str, Vec<(String, i64)>) = match period_index {
        1 => {
            // Últimos 7 dias (diário)
            let mut buckets = Vec::with_capacity(7);
            for offset in (0..7).rev() {
                let day = today - Duration::days(offset);
                let sum: i64 = active_sales
                    .iter()
                    .filter(|s| s.sale.created_at().date() == day)
                    .map(|s| s.total.cents())
                    .sum();
                buckets.push((weekday_short(day.weekday()).to_owned(), sum));
            }
            ("Vendas na semana", buckets)
        }
        2 => {
            // Mês atual dividido em 6 faixas de 5 dias (01, 06, 11, 16, 21, 26+)
            let start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today);
            let ranges: [(u32, u32, &str); 6] = [
                (1, 5, "01-05"),
                (6, 10, "06-10"),
                (11, 15, "11-15"),
                (16, 20, "16-20"),
                (21, 25, "21-25"),
                (26, 31, "26-31"),
            ];
            let mut buckets = Vec::with_capacity(6);
            for (d_from, d_to, label) in ranges {
                let sum: i64 = active_sales
                    .iter()
                    .filter(|s| {
                        let d = s.sale.created_at().date();
                        d >= start
                            && d.month() == today.month()
                            && d.year() == today.year()
                            && d.day() >= d_from
                            && d.day() <= d_to
                    })
                    .map(|s| s.total.cents())
                    .sum();
                buckets.push((label.to_owned(), sum));
            }
            ("Vendas no mês", buckets)
        }
        _ => {
            // Hoje: evolução acumulada nas janelas 08h, 10h, 12h, 14h, 16h, 18h+
            let slots: [(u32, &str); 6] = [
                (8, "08h"),
                (10, "10h"),
                (12, "12h"),
                (14, "14h"),
                (16, "16h"),
                (23, "18h"),
            ];
            let today_sales: Vec<&SaleSummary> = active_sales
                .iter()
                .copied()
                .filter(|s| s.sale.created_at().date() == today)
                .collect();
            let mut buckets = Vec::with_capacity(6);
            for (max_hour, label) in slots {
                let sum: i64 = today_sales
                    .iter()
                    .filter(|s| s.sale.created_at().hour() <= max_hour)
                    .map(|s| s.total.cents())
                    .sum();
                buckets.push((label.to_owned(), sum));
            }
            ("Vendas hoje", buckets)
        }
    };

    let max_cents = raw_buckets.iter().map(|(_, v)| *v).max().unwrap_or(0);
    let y_max = nice_money_ceiling(max_cents);
    let (line_path, area_path, points) = build_svg_series(&raw_buckets, y_max, |v| {
        Money::from_cents(v).to_string()
    });

    ChartSeries {
        title: title.to_owned(),
        line_path,
        area_path,
        y_label_3: compact_money_tick(y_max),
        y_label_2: compact_money_tick((y_max * 2) / 3),
        y_label_1: compact_money_tick(y_max / 3),
        points,
    }
}

fn build_rentals_chart(
    rentals: &[RentalSummary],
    now: NaiveDateTime,
    period_index: i32,
) -> ChartSeries {
    let today = now.date();
    let valid_rentals: Vec<&RentalSummary> = rentals
        .iter()
        .filter(|r| r.rental.status() != RentalStatus::Cancelled)
        .collect();

    let (title, raw_buckets): (&str, Vec<(String, i64)>) = match period_index {
        1 => {
            let mut buckets = Vec::with_capacity(7);
            for offset in (0..7).rev() {
                let day = today - Duration::days(offset);
                let count = valid_rentals
                    .iter()
                    .filter(|r| {
                        let p = r.rental.period();
                        p.start().date() <= day && p.end().date() >= day
                    })
                    .count() as i64;
                buckets.push((weekday_short(day.weekday()).to_owned(), count));
            }
            ("Locações na semana", buckets)
        }
        2 => {
            let ranges: [(u32, u32, &str); 6] = [
                (1, 5, "01-05"),
                (6, 10, "06-10"),
                (11, 15, "11-15"),
                (16, 20, "16-20"),
                (21, 25, "21-25"),
                (26, 31, "26-31"),
            ];
            let mut buckets = Vec::with_capacity(6);
            for (d_from, d_to, label) in ranges {
                let count = valid_rentals
                    .iter()
                    .filter(|r| {
                        let d = r.rental.created_at().date();
                        d.year() == today.year()
                            && d.month() == today.month()
                            && d.day() >= d_from
                            && d.day() <= d_to
                    })
                    .count() as i64;
                buckets.push((label.to_owned(), count));
            }
            ("Locações no mês", buckets)
        }
        _ => {
            let slots: [(u32, &str); 6] = [
                (8, "08h"),
                (10, "10h"),
                (12, "12h"),
                (14, "14h"),
                (16, "16h"),
                (18, "18h"),
            ];
            let mut buckets = Vec::with_capacity(6);
            for (hour, label) in slots {
                let slot_time = today
                    .and_hms_opt(hour, 59, 59)
                    .unwrap_or(now);
                let count = valid_rentals
                    .iter()
                    .filter(|r| {
                        let p = r.rental.period();
                        p.start() <= slot_time && p.end() >= today.and_hms_opt(hour, 0, 0).unwrap_or(now)
                    })
                    .count() as i64;
                buckets.push((label.to_owned(), count));
            }
            ("Locações hoje", buckets)
        }
    };

    let max_count = raw_buckets.iter().map(|(_, v)| *v).max().unwrap_or(0);
    let y_max = nice_count_ceiling(max_count);
    let (line_path, area_path, points) = build_svg_series(&raw_buckets, y_max, |v| {
        if v == 1 {
            "1 locação".to_owned()
        } else {
            format!("{v} locações")
        }
    });

    ChartSeries {
        title: title.to_owned(),
        line_path,
        area_path,
        y_label_3: y_max.to_string(),
        y_label_2: ((y_max * 2) / 3).to_string(),
        y_label_1: (y_max / 3).to_string(),
        points,
    }
}

fn build_svg_series<F>(
    buckets: &[(String, i64)],
    y_max: i64,
    format_val: F,
) -> (String, String, Vec<ChartPoint>)
where
    F: Fn(i64) -> String,
{
    if buckets.is_empty() {
        return (String::new(), String::new(), Vec::new());
    }

    let n = buckets.len();
    let denom = (n.saturating_sub(1)).max(1) as f32;
    let y_max_f = y_max.max(1) as f32;
    let has_non_zero = buckets.iter().any(|(_, v)| *v > 0);

    let mut line = String::new();
    let mut area = String::new();
    let mut points = Vec::with_capacity(n);

    for (idx, (label, value)) in buckets.iter().enumerate() {
        let x_pct = if n == 1 { 0.5 } else { idx as f32 / denom };
        let ratio = ((*value).max(0) as f32 / y_max_f).clamp(0.0, 1.0);
        // Margem de 6% no topo e 4% na base para não cortar pontos/stroke
        let y_pct = 0.96 - ratio * 0.90;

        let x = x_pct * 100.0;
        let y = y_pct * 100.0;

        if idx == 0 {
            line.push_str(&format!("M {x:.1} {y:.1}"));
            area.push_str(&format!("M {x:.1} 100.0 L {x:.1} {y:.1}"));
        } else {
            line.push_str(&format!(" L {x:.1} {y:.1}"));
            area.push_str(&format!(" L {x:.1} {y:.1}"));
        }

        points.push(ChartPoint {
            x_pct,
            y_pct,
            label: label.clone().into(),
            value_label: format_val(*value).into(),
        });
    }

    if has_non_zero {
        let last_x = if n == 1 { 50.0 } else { 100.0 };
        area.push_str(&format!(" L {last_x:.1} 100.0 Z"));
    } else {
        area.clear();
    }

    (line, area, points)
}

fn nice_money_ceiling(max_cents: i64) -> i64 {
    if max_cents <= 0 {
        return 300_000; // R$ 3k escala padrão vazia
    }
    let reais = (max_cents as f64 / 100.0).ceil() as i64;
    let step = match reais {
        0..=30 => 10,
        31..=150 => 50,
        151..=600 => 100,
        601..=3000 => 500,
        3001..=15_000 => 1000,
        _ => 5000,
    };
    let units = ((reais + step - 1) / step).max(3);
    // Garante múltiplo de 3 para os 3 ticks intermediários ficarem limpos
    let mult3 = ((units + 2) / 3) * 3;
    mult3 * step * 100
}

fn compact_money_tick(cents: i64) -> String {
    let reais = cents / 100;
    if reais >= 1000 {
        if reais % 1000 == 0 {
            format!("{}k", reais / 1000)
        } else {
            format!("{:.1}k", reais as f64 / 1000.0)
        }
    } else {
        format!("{reais}")
    }
}

fn nice_count_ceiling(max_count: i64) -> i64 {
    if max_count <= 3 {
        return 3;
    }
    let step = if max_count <= 12 { 3 } else { 6 };
    ((max_count + step - 1) / step) * step
}

fn pad2(value: usize) -> String {
    format!("{value:02}")
}

fn weekday_short(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "Seg",
        Weekday::Tue => "Ter",
        Weekday::Wed => "Qua",
        Weekday::Thu => "Qui",
        Weekday::Fri => "Sex",
        Weekday::Sat => "Sáb",
        Weekday::Sun => "Dom",
    }
}

fn format_date_pt_br(date: NaiveDate) -> String {
    let month = match date.month() {
        1 => "jan.",
        2 => "fev.",
        3 => "mar.",
        4 => "abr.",
        5 => "mai.",
        6 => "jun.",
        7 => "jul.",
        8 => "ago.",
        9 => "set.",
        10 => "out.",
        11 => "nov.",
        _ => "dez.",
    };
    format!("{:02} de {month} de {}", date.day(), date.year())
}

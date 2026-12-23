//! Expenses and income: a searchable ledger with period totals and a
//! create editor. Wire contract: the `/api/expenses` block of the worker;
//! the validation mirrors `validateExpenseWrite` (amount >= 0.01,
//! description <= 300 characters). Deletes stay password-gated and are
//! handled in a later phase alongside the other destructive endpoints.

use atlas_api::ApiError;
use atlas_api::models::{Expense, ExpenseWrite};
use atlas_core::format::money;
use atlas_core::jobs::Job;
use egui::{RichText, Sense, vec2};

use crate::dialogs::{Confirm, ConfirmAction};
use crate::icons::Icon;
use crate::state::AtlasApp;
use crate::theme::Palette;
use crate::widgets::{
    card, empty_state, error_banner, icon, labelled_field, page_title, primary_button,
    secondary_button,
};
use crate::{t, widgets};

/// Worker payment-method keys and their interface labels.
const PAYMENT_METHODS: [(&str, &str); 5] = [
    ("cash", "Cash"),
    ("card", "Card"),
    ("bank_company", "Company transfer"),
    ("check_company", "Company check"),
    ("other", "Other"),
];

/// Create form for an expense or an income entry.
#[derive(Default)]
pub struct ExpenseEditor {
    /// Worker ledger entry type, including owner contributions and draws.
    pub entry_type: String,
    pub description: String,
    pub category: String,
    pub amount: String,
    pub payment_method: String,
    pub expense_date: String,
    pub vendor_name: String,
    pub reference: String,
    pub notes: String,
    pub saving: bool,
    pub error: Option<String>,
    pub job: Option<Job<Result<Expense, ApiError>>>,
}

impl ExpenseEditor {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entry_type: "expense".to_owned(),
            payment_method: "cash".to_owned(),
            expense_date: chrono::Local::now().format("%Y-%m-%d").to_string(),
            ..Self::default()
        }
    }

    fn validate(&self) -> Option<&'static str> {
        if self.description.trim().is_empty() {
            return Some("The description is required.");
        }
        if self.description.chars().count() > 300 {
            return Some("The description must be 300 characters or fewer.");
        }
        match self.amount.trim().replace(',', ".").parse::<f64>() {
            Ok(amount) if amount.is_finite() && (0.01..=1_000_000_000_000.0).contains(&amount) => {
                None
            }
            _ => Some("The amount must be a positive number."),
        }
    }

    fn to_write(&self) -> ExpenseWrite {
        ExpenseWrite {
            category: if self.category.trim().is_empty() {
                "General".to_owned()
            } else {
                self.category.trim().to_owned()
            },
            description: self.description.trim().to_owned(),
            amount: self.amount.trim().replace(',', ".").parse().unwrap_or(0.0),
            payment_method: self.payment_method.clone(),
            expense_date: self.expense_date.trim().to_owned(),
            vendor_name: self.vendor_name.trim().to_owned(),
            reference: self.reference.trim().to_owned(),
            notes: self.notes.trim().to_owned(),
            entry_type: self.entry_type.clone(),
        }
    }
}

pub fn draw(app: &mut AtlasApp, ui: &mut egui::Ui, palette: &Palette) {
    poll_editor(app);
    if app.finance_report_open && app.role_policy().can_view_reports() {
        ui.add_space(8.0);
        page_title(ui, t!(app.locale, "Reports and closing"), palette);
        ui.add_space(12.0);
        draw_finance_reports(app, ui, palette);
        return;
    }

    ui.add_space(8.0);
    page_title(ui, t!(app.locale, "Balance and income"), palette);
    ui.add_space(12.0);

    if app.ledger_uncertain {
        error_banner(
            ui,
            t!(
                app.locale,
                "The server may have recorded this entry. Verify the ledger before trying again; retrying can create a duplicate."
            ),
            palette,
        );
        if secondary_button(ui, t!(app.locale, "Review uncertain write"), palette) {
            warn_uncertain_write(app);
        }
        ui.add_space(10.0);
    }
    if let Some(error) = app.expenses.error.clone() {
        error_banner(ui, &error, palette);
        ui.add_space(10.0);
    }

    ui.horizontal_wrapped(|ui| {
        if secondary_button(ui, t!(app.locale, "Supplier bills"), palette) {
            app.bills_open = !app.bills_open;
            if app.bills_open && app.bills.data.is_none() && !app.bills.loading {
                app.load_bills();
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if secondary_button(ui, t!(app.locale, "Ledger reconciliation"), palette) {
            app.ledger_reconciliation_open = !app.ledger_reconciliation_open;
            if app.ledger_reconciliation_open
                && app.ledger_reconciliation.data.is_none()
                && !app.ledger_reconciliation.loading
            {
                app.load_ledger_reconciliation();
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if secondary_button(ui, t!(app.locale, "Bank reconciliation"), palette) {
            app.bank_reconciliation_open = !app.bank_reconciliation_open;
        }
    });
    if app.bank_reconciliation_open {
        ui.add_space(10.0);
        draw_bank_reconciliation(app, ui, palette);
        ui.add_space(12.0);
    }
    if app.ledger_reconciliation_open {
        ui.add_space(10.0);
        draw_ledger_reconciliation(app, ui, palette);
        ui.add_space(12.0);
    }
    if app.bills_open {
        ui.add_space(10.0);
        draw_bills(app, ui, palette);
        ui.add_space(12.0);
    }
    if app.role_policy().can_view_reports() {
        // The existing report view stays server-backed; do not imply that
        // exports unavailable in this client have been implemented.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if secondary_button(ui, t!(app.locale, "Reports and closing"), palette) {
                app.finance_report_open = true;
                app.bills_open = false;
            }
        });
        ui.add_space(8.0);
    }
    if app.expenses.loading && app.expenses.data.is_none() {
        let time = ui.input(|input| input.time);
        widgets::draw_page_skeleton(
            ui,
            palette,
            widgets::PageSkeleton::Balance,
            time,
            app.settings.reduced_motion,
        );
        return;
    }
    if app.expenses.error.is_some() && app.expenses.data.is_none() {
        return;
    }
    draw_totals(app, ui, palette);
    ui.label(RichText::new(t!(app.locale, "Treasury totals come from the server dashboard and may be cached; the movements list is separate.")).color(palette.dim).size(11.5));
    ui.add_space(12.0);

    card(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            icon(ui, Icon::Search, palette.secondary, 16.0);
            let field_width = ui.available_width() - 24.0;
            widgets::search_field(
                ui,
                &mut app.expense_search,
                t!(
                    app.locale,
                    "Search by description, category, vendor or reference"
                ),
                field_width,
            );
        });
        ui.add_space(10.0);

        let expenses = app.expenses.data.clone().unwrap_or_default();
        if expenses.is_empty() {
            empty_state(
                ui,
                Icon::Wallet,
                t!(app.locale, "No expense yet"),
                t!(app.locale, "Recorded expenses and income appear here."),
                palette,
            );
            return;
        }

        let query = app.expense_search.to_lowercase();
        let currency = app
            .dashboard
            .data
            .as_ref()
            .map(|data| data.currency())
            .unwrap_or("MAD");
        let mut matches = 0;
        for expense in &expenses {
            let q = query.as_str();
            if !query.is_empty()
                && !expense.description.to_lowercase().contains(q)
                && !expense.category.to_lowercase().contains(q)
                && !expense.vendor_name.to_lowercase().contains(q)
                && !expense.reference.to_lowercase().contains(q)
            {
                continue;
            }
            matches += 1;
            expense_row(ui, palette, app.locale, expense, currency);
            ui.separator();
        }
        if matches == 0 {
            empty_state(
                ui,
                Icon::Search,
                t!(app.locale, "No matching entry"),
                t!(app.locale, "Try another search term."),
                palette,
            );
        }
    });
}

pub(super) fn has_dialogs(app: &AtlasApp) -> bool {
    app.expense_editor.is_some()
}

pub(super) fn draw_dialogs(app: &mut AtlasApp, ui: &mut egui::Ui, palette: &Palette) {
    if app.expense_editor.is_some() {
        draw_editor(app, ui, palette);
    }
}

/// Server-generated report content is parsed into native text and tables.
/// No browser, script execution or local financial recalculation is involved.
fn draw_finance_reports(app: &mut AtlasApp, ui: &mut egui::Ui, palette: &Palette) {
    const SECTIONS: [(&str, &str); 7] = [
        ("balance", "Balance and movements"),
        ("stock", "Stock valuation report"),
        ("receivables", "Client receivables report"),
        ("payables", "Supplier payables report"),
        ("employees", "Employees and payroll"),
        ("aging", "Aged balance"),
        ("tva", "VAT summary"),
    ];
    const PERIODS: [(&str, &str); 5] = [
        ("month", "Current month"),
        ("3m", "Last 3 months"),
        ("6m", "Last 6 months"),
        ("12m", "Last 12 months"),
        ("year", "Current year"),
    ];
    card(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(t!(app.locale, "Finance reports")).color(palette.text).strong().size(17.0));
        ui.label(RichText::new(t!(app.locale, "Period applies to balance and VAT; stock, receivables, payables, employees and aging are current server views.")).color(palette.secondary).size(12.5));
        let before = (app.finance_report_section.clone(), app.finance_report_period.clone());
        ui.add_enabled_ui(!app.finance_report.loading, |ui| {
            ui.horizontal_wrapped(|ui| {
                let section = SECTIONS.iter().find(|(key, _)| *key == app.finance_report_section).map_or("Balance and movements", |(_, label)| *label);
                egui::ComboBox::from_id_salt("finance-report-section").selected_text(crate::i18n::gettext(app.locale, section)).show_ui(ui, |ui| {
                    for (key, label) in SECTIONS { ui.selectable_value(&mut app.finance_report_section, key.to_owned(), crate::i18n::gettext(app.locale, label)); }
                });
                let period = PERIODS.iter().find(|(key, _)| *key == app.finance_report_period).map_or("Current month", |(_, label)| *label);
                egui::ComboBox::from_id_salt("finance-report-period").selected_text(crate::i18n::gettext(app.locale, period)).show_ui(ui, |ui| {
                    for (key, label) in PERIODS { ui.selectable_value(&mut app.finance_report_period, key.to_owned(), crate::i18n::gettext(app.locale, label)); }
                });
            });
        });
        if before != (app.finance_report_section.clone(), app.finance_report_period.clone()) {
            app.finance_report = Default::default();
        }
        ui.add_space(8.0);
        if primary_button(ui, t!(app.locale, "Load report"), palette, !app.finance_report.loading) {
            app.load_finance_report();
        }
        if app.finance_report.loading { super::centered_spinner(ui, palette); }
        else if let Some(error) = &app.finance_report.error { error_banner(ui, error, palette); }
        else if let Some(report) = &app.finance_report.data { super::clients::draw_report_blocks(ui, palette, report); }
    });
}

fn expense_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: crate::i18n::Locale,
    expense: &Expense,
    currency: &str,
) {
    let direction = entry_direction(&expense.entry_type);
    let is_income = direction == Some(true);
    let height = 56.0;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    if response.hovered() {
        ui.painter().rect_filled(rect, 10.0, palette.surface_hover);
    }
    widgets::overlay_at(
        ui,
        egui::Rect::from_min_size(rect.min + vec2(8.0, 0.0), rect.size() - vec2(16.0, 0.0)),
        |ui| {
            ui.horizontal_centered(|ui| {
                icon(
                    ui,
                    if is_income {
                        Icon::TrendingUp
                    } else {
                        Icon::Wallet
                    },
                    palette.secondary,
                    18.0,
                );
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(expense.description.clone())
                            .color(palette.text)
                            .strong()
                            .size(13.5),
                    );
                    let method = crate::i18n::gettext(
                        locale,
                        payment_source(expense.payment_method.as_str()),
                    )
                    .to_string();
                    let kind = match expense.entry_type.as_str() {
                        "income" => "Income",
                        "owner_contrib" => "Owner contribution",
                        "owner_draw" => "Owner draw",
                        "expense" | "" => "Expense",
                        _ => "Other",
                    };
                    let subline = [
                        crate::i18n::gettext(locale, kind).into_owned(),
                        expense.expense_date.clone(),
                        expense.category.clone(),
                        method,
                        expense.vendor_name.clone(),
                    ]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                    ui.label(RichText::new(subline).color(palette.dim).size(11.5));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let sign = match direction {
                        Some(true) => "+",
                        Some(false) => "−",
                        None => "",
                    };
                    ui.label(
                        RichText::new(format!("{sign}{}", money(expense.amount, currency)))
                            .color(palette.text)
                            .font(crate::fonts::mono_semibold(13.0)),
                    );
                });
            });
        },
    );
}

/// Submit a user-provided CSV to the documented matching endpoint and show
/// proposals. No matching is confirmed, persisted or automatically repaired.
fn draw_bank_reconciliation(app: &mut AtlasApp, ui: &mut egui::Ui, palette: &Palette) {
    card(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(t!(app.locale, "Bank reconciliation")).color(palette.text).strong());
        ui.label(RichText::new(t!(app.locale, "Paste a CSV: date;description;amount. Results are suggestions, not confirmed entries.")).color(palette.secondary));
        let editing = ui.add_enabled(
            !app.bank_reconciliation.loading,
            egui::TextEdit::multiline(&mut app.bank_csv).desired_width(ui.available_width()).desired_rows(5).char_limit(1_000_000),
        );
        if editing.changed() {
            // A previous proposal belongs to the previous statement only.
            app.bank_reconciliation = Default::default();
        }
        ui.horizontal_wrapped(|ui| {
            if primary_button(ui, t!(app.locale, "Find matches"), palette, !app.bank_reconciliation.loading && !app.bank_csv.trim().is_empty() && app.bank_csv.len() <= 1024 * 1024) { app.reconcile_bank_csv(); }
            ui.add_enabled_ui(!app.bank_reconciliation.loading, |ui| {
                if secondary_button(ui, t!(app.locale, "Clear"), palette) {
                    app.bank_csv.clear();
                    app.bank_reconciliation = Default::default();
                }
            });
        });
        if app.bank_reconciliation.loading { super::centered_spinner(ui, palette); return; }
        if let Some(error) = &app.bank_reconciliation.error { error_banner(ui, error, palette); return; }
        let Some(result) = &app.bank_reconciliation.data else { return; };
        ui.label(RichText::new(format!("{} : {} · {} : {} · {} : {}", t!(app.locale, "Lines read"), result.parsed, t!(app.locale, "Proposed matches"), result.matched, t!(app.locale, "Unmatched"), result.unmatched_count)).color(palette.text).strong());
        for entry in &result.matches {
            ui.separator();
            ui.label(RichText::new(format!("#{} · {} · {} · {}", entry.bank.line, entry.bank.date, entry.bank.label, entry.bank.amount)).color(palette.text));
            ui.label(RichText::new(format!("{} #{} · {} · {} {}", entry.candidate.kind, entry.candidate.id, entry.candidate.label, t!(app.locale, "Score"), entry.score)).color(palette.secondary));
        }
        for entry in &result.unmatched {
            ui.separator();
            ui.label(RichText::new(format!("{} · #{} · {} · {} · {}", t!(app.locale, "Unmatched"), entry.line, entry.date, entry.label, entry.amount)).color(palette.secondary));
        }
        if result.matched > result.matches.len() as u64 || result.unmatched_count > result.unmatched.len() as u64 {
            ui.label(RichText::new(t!(app.locale, "Only the first 150 results of each kind are shown.")).color(palette.secondary));
        }
    });
}

/// Shows the server's diagnostic without making repairs or equating this
/// ledger check with bank statement reconciliation.
fn draw_ledger_reconciliation(app: &mut AtlasApp, ui: &mut egui::Ui, palette: &Palette) {
    card(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(t!(app.locale, "Ledger reconciliation"))
                    .color(palette.text)
                    .strong(),
            );
            if crate::buttons::refresh_button(ui, t!(app.locale, "Refresh"), palette) {
                app.load_ledger_reconciliation();
            }
        });
        if app.ledger_reconciliation.loading {
            super::centered_spinner(ui, palette);
            return;
        }
        if let Some(error) = &app.ledger_reconciliation.error {
            error_banner(ui, error, palette);
            return;
        }
        let Some(data) = &app.ledger_reconciliation.data else {
            return;
        };
        let has_discrepancies = !data.summary.ok || !data.paid_without_receipt.is_empty();
        ui.label(
            RichText::new(&data.summary.message).color(if has_discrepancies {
                palette.warning
            } else {
                palette.secondary
            }),
        );
        ui.horizontal_wrapped(|ui| {
            for (label, value) in [
                (t!(app.locale, "Invoice payments"), data.payments_count),
                (t!(app.locale, "Ledger receipts"), data.ledger_income_count),
                (t!(app.locale, "Receipts"), data.receipts_count),
                (
                    t!(app.locale, "Unmatched payments"),
                    data.unmatched_payments.len() as u64,
                ),
                (
                    t!(app.locale, "Orphan ledger entries"),
                    data.orphan_ledger.len() as u64,
                ),
                (
                    t!(app.locale, "Paid without receipt"),
                    data.paid_without_receipt.len() as u64,
                ),
            ] {
                ui.label(RichText::new(format!("{label} : {value}")).color(palette.text));
                ui.add_space(12.0);
            }
        });
    });
}

/// Read-only supplier bills from the worker. Creating, paying, cancelling,
/// and reconciling bills remain separate workflows and are not inferred.
fn draw_bills(app: &mut AtlasApp, ui: &mut egui::Ui, palette: &Palette) {
    card(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(t!(app.locale, "Supplier bills"))
                    .color(palette.text)
                    .strong(),
            );
            if crate::buttons::refresh_button(ui, t!(app.locale, "Refresh"), palette) {
                app.load_bills();
            }
        });
        let width = ui.available_width();
        widgets::search_field(
            ui,
            &mut app.bill_search,
            t!(app.locale, "Search by number or vendor"),
            width,
        );
        if app.bills.loading {
            super::centered_spinner(ui, palette);
            return;
        }
        if let Some(error) = &app.bills.error {
            error_banner(ui, error, palette);
            return;
        }
        let Some(bills) = app.bills.data.clone() else {
            return;
        };
        if bills.is_empty() {
            ui.label(RichText::new(t!(app.locale, "No supplier bills.")).color(palette.secondary));
            return;
        }
        let currency = app
            .dashboard
            .data
            .as_ref()
            .map(|d| d.currency().to_owned())
            .unwrap_or_else(|| "MAD".to_owned());
        let query = crate::shortcuts::normalize(app.bill_search.trim());
        let mut found = false;
        for bill in bills {
            if !crate::shortcuts::normalize(&format!(
                "{} {}",
                bill.number.as_deref().unwrap_or(""),
                bill.vendor_name.as_deref().unwrap_or("")
            ))
            .contains(&query)
            {
                continue;
            }
            found = true;
            ui.separator();
            ui.label(
                RichText::new(
                    bill.number
                        .clone()
                        .unwrap_or_else(|| format!("#{}", bill.id)),
                )
                .color(palette.text)
                .strong(),
            );
            ui.label(
                RichText::new(format!(
                    "{} · {} · {}",
                    bill.vendor_name.as_deref().unwrap_or("—"),
                    bill.issue_date.as_deref().unwrap_or("—"),
                    bill.status.as_deref().unwrap_or("—")
                ))
                .color(palette.secondary),
            );
            ui.label(
                RichText::new(format!(
                    "{} : {} · {} : {}",
                    t!(app.locale, "Total"),
                    money(bill.total, &currency),
                    t!(app.locale, "Paid"),
                    money(bill.amount_paid.unwrap_or(0.0), &currency)
                ))
                .color(palette.text),
            );
            ui.horizontal_wrapped(|ui| {
                if secondary_button(ui, t!(app.locale, "Print"), palette) {
                    app.open_printable(&format!("/api/bills/{}/print", bill.id), &[]);
                }
                if secondary_button(ui, t!(app.locale, "PDF"), palette) {
                    app.open_printable(&format!("/api/bills/{}/pdf", bill.id), &[]);
                }
            });
        }
        if !found {
            ui.label(
                RichText::new(t!(app.locale, "No matching supplier bill."))
                    .color(palette.secondary),
            );
        }
    });
}

fn entry_direction(entry_type: &str) -> Option<bool> {
    match entry_type {
        "income" | "owner_contrib" => Some(true),
        "expense" | "owner_draw" | "" => Some(false),
        _ => None,
    }
}

/// The Worker dashboard is the source of truth; never substitute a partial
/// expenses list for treasury-wide figures or silently turn missing data into zero.
fn treasury_totals(data: &atlas_api::models::Dashboard) -> [Option<f64>; 4] {
    if data.operational_only {
        return [None; 4];
    }
    let finite = |value: Option<f64>| value.filter(|v| v.is_finite());
    let inflow = finite(data.sales_received)
        .zip(finite(data.other_income_total))
        .zip(finite(data.owner_contrib_total))
        .map(|((sales, other), contribution)| sales + other + contribution)
        .filter(|v| v.is_finite());
    let outflow = finite(data.purchases_paid)
        .zip(finite(data.expenses_total))
        .zip(finite(data.owner_draw_total))
        .map(|((purchases, expenses), draw)| purchases + expenses + draw)
        .filter(|v| v.is_finite());
    let net = inflow
        .zip(outflow)
        .map(|(incoming, outgoing)| incoming - outgoing)
        .filter(|v| v.is_finite());
    [finite(data.current_balance), inflow, outflow, net]
}

fn draw_totals(app: &AtlasApp, ui: &mut egui::Ui, palette: &Palette) {
    if let Some(error) = &app.dashboard.error {
        error_banner(ui, error, palette);
    }
    let currency = app
        .dashboard
        .data
        .as_ref()
        .map(|data| data.currency())
        .unwrap_or("MAD");
    let values = app
        .dashboard
        .data
        .as_ref()
        .map(treasury_totals)
        .unwrap_or([None; 4]);
    let totals = [
        (t!(app.locale, "Current balance"), values[0]),
        (t!(app.locale, "Inflows"), values[1]),
        (t!(app.locale, "Outflows"), values[2]),
        (t!(app.locale, "Net cash flow"), values[3]),
    ];
    let width = ui.available_width();
    let columns = if width >= 850.0 {
        4
    } else if width >= 400.0 {
        2
    } else {
        1
    };
    for row in totals.chunks(columns) {
        ui.columns(columns, |items| {
            for (column, (label, value)) in items.iter_mut().zip(row.iter()) {
                let inner_width = (column.available_width() - 32.0).max(1.0);
                let value = value
                    .map(|amount| money(amount, currency))
                    .unwrap_or_else(|| "—".to_owned());
                stat_card(column, palette, inner_width, label, &value);
            }
        });
        ui.add_space(8.0);
    }
}

fn stat_card(ui: &mut egui::Ui, palette: &Palette, width: f32, label: &str, value: &str) {
    card(palette).show(ui, |ui| {
        ui.set_width(width);
        ui.label(RichText::new(label).color(palette.secondary).size(12.0));
        ui.add_space(4.0);
        ui.label(
            RichText::new(value)
                .color(palette.text)
                .font(crate::fonts::mono_semibold(17.0)),
        );
    });
}

/// Maps a worker payment key to the static English source the i18n
/// catalog translates. `gettext` only accepts `&'static str`, so unknown
/// keys collapse to the generic label (the worker itself defaults
/// unrecognised methods to `cash`).
fn payment_source(key: &str) -> &'static str {
    PAYMENT_METHODS
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map_or("Other", |(_, label)| label)
}

fn draw_editor(app: &mut AtlasApp, ui: &mut egui::Ui, palette: &Palette) {
    let screen = ui.ctx().input(|input| input.viewport_rect());
    let rect = egui::Rect::from_center_size(
        screen.center(),
        vec2(520.0, 620.0_f32.min((screen.height() - 32.0).max(1.0))),
    );
    if widgets::scrim_clicked(ui, screen, rect, egui::Id::unique("expense-editor-scrim"))
        && !app
            .expense_editor
            .as_ref()
            .is_some_and(|editor| editor.saving)
    {
        app.expense_editor = None;
        return;
    }

    let locale = app.locale;
    widgets::overlay_at(ui, rect, |ui| {
        widgets::dialog_frame(palette).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height((rect.height() - 46.0).max(1.0))
                .show(ui, |ui| {
                    ui.set_min_size(vec2(476.0, 0.0));
                    ui.label(
                        RichText::new(t!(locale, "New entry"))
                            .color(palette.text)
                            .font(crate::fonts::semibold(17.0)),
                    );
                    ui.add_space(10.0);

                    if let Some(editor) = app.expense_editor.as_mut() {
                        segmented_type(ui, editor, palette, locale);
                        ui.add_space(10.0);
                        labelled_field(
                            ui,
                            t!(locale, "Description"),
                            &mut editor.description,
                            palette,
                            false,
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                labelled_field(
                                    ui,
                                    t!(locale, "Amount"),
                                    &mut editor.amount,
                                    palette,
                                    false,
                                );
                            });
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(t!(locale, "Payment method"))
                                        .color(palette.secondary)
                                        .size(12.5),
                                );
                                egui::ComboBox::from_id_salt("expense-payment-method")
                                    .selected_text(crate::i18n::gettext(
                                        locale,
                                        payment_source(editor.payment_method.as_str()),
                                    ))
                                    .show_ui(ui, |ui| {
                                        for (key, label) in PAYMENT_METHODS {
                                            ui.selectable_value(
                                                &mut editor.payment_method,
                                                key.to_owned(),
                                                crate::i18n::gettext(locale, label),
                                            );
                                        }
                                    });
                            });
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                labelled_field(
                                    ui,
                                    t!(locale, "Category"),
                                    &mut editor.category,
                                    palette,
                                    false,
                                );
                            });
                            ui.vertical(|ui| {
                                labelled_field(
                                    ui,
                                    t!(locale, "Date"),
                                    &mut editor.expense_date,
                                    palette,
                                    false,
                                );
                            });
                        });
                        ui.add_space(8.0);
                        labelled_field(
                            ui,
                            t!(locale, "Vendor (optional)"),
                            &mut editor.vendor_name,
                            palette,
                            false,
                        );
                        ui.add_space(8.0);
                        labelled_field(
                            ui,
                            t!(locale, "Reference (optional)"),
                            &mut editor.reference,
                            palette,
                            false,
                        );
                        ui.add_space(8.0);
                        labelled_field(
                            ui,
                            t!(locale, "Notes (optional)"),
                            &mut editor.notes,
                            palette,
                            false,
                        );
                    }

                    if let Some(error) = app
                        .expense_editor
                        .as_ref()
                        .and_then(|editor| editor.error.clone())
                    {
                        ui.add_space(8.0);
                        error_banner(ui, &error, palette);
                    }

                    ui.add_space(12.0);
                    widgets::dialog_actions(ui, |ui| {
                        let saving = app
                            .expense_editor
                            .as_ref()
                            .is_some_and(|editor| editor.saving);
                        let save = primary_button(ui, t!(locale, "Save"), palette, !saving);
                        let cancel = secondary_button(ui, t!(locale, "Cancel"), palette);
                        if cancel && !saving {
                            app.expense_editor = None;
                        }
                        if save {
                            submit_editor(app);
                        }
                    });
                });
        });
    });
}

fn segmented_type(
    ui: &mut egui::Ui,
    editor: &mut ExpenseEditor,
    palette: &Palette,
    locale: crate::i18n::Locale,
) {
    ui.horizontal_wrapped(|ui| {
        for (key, label) in [
            ("expense", "Expense"),
            ("income", "Income"),
            ("owner_contrib", "Owner contribution"),
            ("owner_draw", "Owner draw"),
        ] {
            let selected = editor.entry_type == key;
            let button = egui::Button::new(
                RichText::new(crate::i18n::gettext(locale, label))
                    .color(if selected {
                        palette.on_accent
                    } else {
                        palette.secondary
                    })
                    .strong(),
            )
            .wrap_mode(egui::TextWrapMode::Extend)
            .fill(if selected {
                palette.accent
            } else {
                palette.surface
            })
            .stroke(if selected {
                egui::Stroke::NONE
            } else {
                egui::Stroke::new(1.0, palette.outline)
            })
            .min_size(egui::vec2(0.0, crate::theme::TARGET_MIN_HEIGHT))
            .corner_radius(crate::theme::RADIUS_CONTROL as f32);
            if ui.add(button).clicked() {
                editor.entry_type = key.to_owned();
            }
        }
    });
}

fn warn_uncertain_write(app: &mut AtlasApp) {
    app.ledger_uncertain = true;
    app.confirm_dialog = Some(Confirm {
        title: t!(app.locale, "Ledger write outcome uncertain").into_owned(),
        body: t!(app.locale, "The server may have recorded this entry. Verify the ledger before trying again; retrying can create a duplicate.").into_owned(),
        confirm_label: t!(app.locale, "I will verify before retrying").into_owned(),
        danger: true,
        action: ConfirmAction::AcknowledgeLedgerUncertainty,
    });
    app.load_expenses();
}

fn poll_editor(app: &mut AtlasApp) {
    if let Some(editor) = app.expense_editor.as_mut()
        && let Some(job) = &editor.job
        && let Some(result) = job.poll()
    {
        editor.job = None;
        editor.saving = false;
        match result {
            Ok(_) => {
                app.expense_editor = None;
                app.notice(t!(app.locale, "Entry saved.").into_owned());
                app.load_expenses();
                app.load_dashboard();
            }
            Err(_error) => {
                app.expense_editor = None;
                warn_uncertain_write(app);
            }
        }
    }
}

fn submit_editor(app: &mut AtlasApp) {
    if !app.role_policy().can_write_ledger() || app.ledger_uncertain {
        return;
    }
    let Some(client) = app.client.clone() else {
        return;
    };
    let Some(editor) = app.expense_editor.as_mut() else {
        return;
    };
    if editor.saving {
        return;
    }
    if let Some(validation) = editor.validate() {
        editor.error = Some(crate::i18n::gettext(app.locale, validation).into_owned());
        return;
    }
    let body = editor.to_write();
    editor.saving = true;
    editor.error = None;
    let job = app
        .runner
        .spawn(async move { client.create_expense(&body).await });
    editor.job = Some(job);
}

#[cfg(test)]
mod ledger_tests {
    use super::{ExpenseEditor, entry_direction, treasury_totals};

    #[test]
    fn treasury_uses_complete_server_aggregates_and_never_fabricates_missing_values() {
        let data = atlas_api::models::Dashboard {
            current_balance: Some(50.0),
            sales_received: Some(100.0),
            other_income_total: Some(20.0),
            owner_contrib_total: Some(10.0),
            purchases_paid: Some(40.0),
            expenses_total: Some(5.0),
            owner_draw_total: Some(15.0),
            ..Default::default()
        };
        assert_eq!(
            treasury_totals(&data),
            [Some(50.0), Some(130.0), Some(60.0), Some(70.0)]
        );
        let incomplete = atlas_api::models::Dashboard {
            other_income_total: None,
            ..data
        };
        assert_eq!(
            treasury_totals(&incomplete),
            [Some(50.0), None, Some(60.0), None]
        );
        let restricted = atlas_api::models::Dashboard {
            operational_only: true,
            ..incomplete
        };
        assert_eq!(treasury_totals(&restricted), [None; 4]);
    }

    #[test]
    fn directions_match_worker_entry_types() {
        assert_eq!(entry_direction("income"), Some(true));
        assert_eq!(entry_direction("owner_contrib"), Some(true));
        assert_eq!(entry_direction("expense"), Some(false));
        assert_eq!(entry_direction("owner_draw"), Some(false));
        assert_eq!(entry_direction("unknown"), None);
    }

    #[test]
    fn owner_entries_are_sent_unchanged() {
        for kind in ["owner_contrib", "owner_draw"] {
            let mut editor = ExpenseEditor::new();
            editor.entry_type = kind.to_owned();
            editor.description = "Test".to_owned();
            editor.amount = "12.50".to_owned();
            assert!(editor.validate().is_none());
            assert_eq!(editor.to_write().entry_type, kind);
        }
    }
}

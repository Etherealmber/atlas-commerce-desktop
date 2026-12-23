//! Wire DTOs for the Atlas Commerce worker.
//!
//! Field names follow the worker's JSON exactly (snake_case); every field
//! gets a default so a server-side addition never breaks deserialization.

use serde::{Deserialize, Serialize};

// ── Generic envelope ─────────────────────────────────────────────────────

/// Most endpoints answer `{ success, data, meta? }`.
#[derive(Debug, Clone, Deserialize)]
pub struct Envelope<T> {
    pub success: bool,
    // `Option` fields are implicitly absent-equals-`None`; an explicit
    // `default` here would force a spurious `T: Default` bound.
    pub data: Option<T>,
    #[serde(default)]
    pub meta: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
}

/// Error answers without a `data` payload.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct ApiStatus {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
}

// ── Health / canary ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Health {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub d1: bool,
    #[serde(default)]
    pub kv: bool,
    #[serde(default)]
    pub r2: bool,
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub time: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Canary {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub total_ms: Option<u64>,
}

// ── Auth ─────────────────────────────────────────────────────────────────

#[derive(Debug, Serialize)]
pub struct LoginRequest<'a> {
    pub username: &'a str,
    pub password: &'a str,
    pub fingerprint: &'a str,
    /// The platform contract names the desktop client; the worker also
    /// receives an `X-Atlas-Client: native` header (see `client.rs`).
    pub client: &'a str,
}

#[derive(Debug, Serialize)]
pub struct OtpRequest<'a> {
    pub username: &'a str,
    pub password: &'a str,
    pub otp: &'a str,
    pub fingerprint: &'a str,
    pub client: &'a str,
}

#[derive(Debug, Serialize)]
pub struct VerifyLinkRequest<'a> {
    pub username: &'a str,
    pub otp: &'a str,
    pub sig: &'a str,
    pub exp: u64,
    pub fingerprint: &'a str,
    pub client: &'a str,
}

/// Top-level login / verify-otp answer (the token is not nested in `data`).
#[derive(Debug, Clone, Deserialize, Default)]
pub struct LoginResponse {
    #[serde(default)]
    pub success: bool,
    #[serde(default, rename = "needs_otp")]
    pub needs_otp: bool,
    #[serde(default)]
    pub trusted_device: bool,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub reputation_score: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Me {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default, rename = "is_owner")]
    pub is_owner: bool,
    #[serde(default, rename = "display_name")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default, rename = "avatar_url")]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct TrustedDevice {
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub full: String,
    #[serde(default, rename = "last_ip")]
    pub last_ip: Option<String>,
    #[serde(default, rename = "last_seen")]
    pub last_seen: Option<String>,
    #[serde(default, rename = "user_agent")]
    pub user_agent: Option<String>,
    #[serde(default, alias = "is_current")]
    pub current: bool,
}

impl TrustedDevice {
    /// The identifier the revoke endpoint expects (full hash, not the
    /// truncated display value).
    #[must_use]
    pub fn revoke_id(&self) -> &str {
        if self.full.is_empty() {
            &self.fingerprint
        } else {
            &self.full
        }
    }
}

// ── QR pairing (desktop is the PC side) ──────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
pub struct QrSessionCreated {
    pub token: String,
    #[serde(rename = "expires_at")]
    pub expires_at: String,
    #[serde(rename = "expires_in")]
    pub expires_in: u64,
    /// `https://host/login/qr?t=…&mode=pc` — what the phone scans.
    #[serde(rename = "qr_url")]
    pub qr_url: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct QrSessionStatus {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default, rename = "display_name")]
    pub display_name: Option<String>,
    #[serde(default, rename = "avatar_url")]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default, rename = "expires_at")]
    pub expires_at: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct QrCompleteRequest<'a> {
    pub fingerprint: &'a str,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct QrComplete {
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default, rename = "display_name")]
    pub display_name: Option<String>,
    #[serde(default, rename = "avatar_url")]
    pub avatar_url: Option<String>,
}

// ── Dashboard ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UnpaidSummary {
    #[serde(default)]
    pub count: i64,
    #[serde(default)]
    pub total: f64,
    #[serde(default)]
    pub open: f64,
    #[serde(default)]
    pub overdue: f64,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct MonthlyPoint {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub sales: f64,
    #[serde(default)]
    pub expenses: f64,
    #[serde(default)]
    pub profit: f64,
    #[serde(default)]
    pub invoices_fa: Option<f64>,
    #[serde(default)]
    pub sales_vr: Option<f64>,
    #[serde(default)]
    pub bills: Option<f64>,
    #[serde(default)]
    pub salaries: Option<f64>,
    #[serde(default)]
    pub receipts: Option<f64>,
    #[serde(default)]
    pub clients_new: Option<f64>,
}

/// Category totals returned by the dashboard's all-time expense breakdown.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct DashboardExpenseCategory {
    pub category: String,
    pub total: f64,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Dashboard {
    /// Restricted inventory roles receive operational counts instead of money.
    #[serde(default)]
    pub operational_only: bool,
    #[serde(default)]
    pub products: i64,
    #[serde(default)]
    pub low_stock: Vec<Product>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(rename = "currentBalance", default)]
    pub current_balance: Option<f64>,
    #[serde(rename = "startingBalance", default)]
    pub starting_balance: f64,
    #[serde(
        rename = "todayRevenue",
        alias = "today_revenue",
        alias = "salesToday",
        default
    )]
    pub today_revenue: Option<f64>,
    #[serde(rename = "stockValue", default)]
    pub stock_value: f64,
    #[serde(rename = "productCount", default)]
    pub product_count: i64,
    #[serde(rename = "lowStockCount", default)]
    pub low_stock_count: i64,
    #[serde(rename = "salesReceived", default)]
    pub sales_received: Option<f64>,
    #[serde(rename = "expensesTotal", default)]
    pub expenses_total: Option<f64>,
    #[serde(rename = "otherIncomeTotal", default)]
    pub other_income_total: Option<f64>,
    #[serde(rename = "ownerDrawTotal", default)]
    pub owner_draw_total: Option<f64>,
    #[serde(rename = "ownerContribTotal", default)]
    pub owner_contrib_total: Option<f64>,
    #[serde(rename = "refundsTotal", default)]
    pub refunds_total: f64,
    #[serde(rename = "purchasesPaid", default)]
    pub purchases_paid: Option<f64>,
    #[serde(rename = "unpaidSales", default)]
    pub unpaid_sales: UnpaidSummary,
    #[serde(rename = "unpaidPurchases", default)]
    pub unpaid_purchases: Option<UnpaidSummary>,
    #[serde(rename = "recentInvoices", default)]
    pub recent_invoices: Vec<Invoice>,
    #[serde(rename = "monthlySeries", default)]
    pub monthly_series: Vec<MonthlyPoint>,
    #[serde(rename = "expenseCategories", default)]
    pub expense_categories: Option<Vec<DashboardExpenseCategory>>,
}

impl Dashboard {
    #[must_use]
    pub fn currency(&self) -> &str {
        self.currency.as_deref().unwrap_or("MAD")
    }
}

// ── Products ─────────────────────────────────────────────────────────────

/// Values from the Worker's product stock-movement history.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct StockMovement {
    pub id: i64,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub quantity: Option<f64>,
    #[serde(default)]
    pub previous_quantity: Option<f64>,
    #[serde(default)]
    pub new_quantity: Option<f64>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Product {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub sku: Option<String>,
    #[serde(default)]
    pub barcode: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub price: f64,
    /// The server can omit cost for roles without financial access.
    #[serde(default)]
    pub cost: Option<f64>,
    #[serde(rename = "stock_quantity", default)]
    pub stock: f64,
    #[serde(rename = "low_stock_threshold", default)]
    pub low_stock_threshold: Option<f64>,
    #[serde(rename = "track_inventory", default = "default_one")]
    pub track_inventory: i64,
    #[serde(rename = "is_active", default = "default_one")]
    pub is_active: i64,
    #[serde(rename = "image_url", default)]
    pub image_url: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Worker may return a JSON string or an array, depending on deployment.
    #[serde(default)]
    pub bulk_discounts: Option<serde_json::Value>,
}

/// The worker's tier format, in product units and percentage points.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BulkDiscount {
    pub min_qty: f64,
    pub percent: f64,
}

fn default_one() -> i64 {
    1
}

impl Product {
    #[must_use]
    pub fn threshold(&self) -> f64 {
        self.low_stock_threshold.unwrap_or(0.0)
    }

    #[must_use]
    pub fn tracks_inventory(&self) -> bool {
        self.track_inventory != 0
    }

    #[must_use]
    pub fn is_low_stock(&self) -> bool {
        self.tracks_inventory() && self.stock <= self.threshold()
    }

    #[must_use]
    pub fn is_out_of_stock(&self) -> bool {
        self.tracks_inventory() && self.stock <= 0.0
    }

    #[must_use]
    pub fn subtitle(&self) -> String {
        [
            self.sku.clone(),
            self.barcode.clone(),
            self.category.clone(),
        ]
        .into_iter()
        .flatten()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CreateProduct {
    pub name: String,
    pub sku: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub barcode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    pub unit: String,
    pub price: f64,
    pub stock_quantity: f64,
    pub low_stock_threshold: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bulk_discounts: Option<Vec<BulkDiscount>>,
}

/// Editable catalogue fields accepted by `PUT /api/products/:id`.
/// Stock is deliberately absent: it is changed through adjust-stock.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateProduct {
    pub name: String,
    pub sku: String,
    pub barcode: String,
    pub category: String,
    pub unit: String,
    pub price: f64,
    pub low_stock_threshold: f64,
    pub description: String,
    pub force_duplicate: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bulk_discounts: Option<Vec<BulkDiscount>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProductImage {
    pub id: i64,
    pub url: String,
    #[serde(default)]
    pub is_primary: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AddProductImage {
    pub data_url: String,
    pub is_primary: bool,
}

/// Minimal projection for the product variant route; cost is intentionally
/// omitted because the variant endpoint does not scrub it for all roles.
#[derive(Debug, Clone, Deserialize)]
pub struct ProductVariant {
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub variant_label: Option<String>,
    #[serde(default)]
    pub sku: Option<String>,
    #[serde(default)]
    pub barcode: Option<String>,
    #[serde(default)]
    pub price: f64,
    #[serde(default, rename = "stock_quantity")]
    pub stock: f64,
    #[serde(default = "default_one")]
    pub track_inventory: i64,
    #[serde(default = "default_one")]
    pub is_active: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateVariant {
    pub variant_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub barcode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    pub stock_quantity: f64,
}

/// `in` (entrée), `out` (sortie) or `adjustment` (signed quantity).
#[derive(Debug, Clone, Serialize)]
pub struct StockAdjust {
    pub quantity: f64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

// ── Invoices / quick sales ───────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Invoice {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub number: Option<String>,
    #[serde(rename = "client_name", default)]
    pub client_name: Option<String>,
    #[serde(rename = "issue_date", default)]
    pub issue_date: Option<String>,
    #[serde(rename = "due_date", default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub total: f64,
    #[serde(rename = "amount_paid", default)]
    pub amount_paid: Option<f64>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(rename = "doc_kind", default)]
    pub doc_kind: Option<String>,
}

impl Invoice {
    #[must_use]
    pub fn remaining(&self) -> f64 {
        (self.total - self.amount_paid.unwrap_or(0.0)).max(0.0)
    }

    #[must_use]
    pub fn is_quick_sale(&self) -> bool {
        matches!(
            self.doc_kind.as_deref(),
            Some("quick_sale") | Some("ticket")
        ) || self
            .number
            .as_deref()
            .is_some_and(|number| number.starts_with("VR"))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct QuickSaleItem {
    pub product_id: i64,
    pub product_name: String,
    pub quantity: f64,
    pub unit_price: f64,
    #[serde(rename = "tax_rate")]
    pub tax_rate: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuickSale {
    pub client_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_phone: Option<String>,
    pub issue_date: String,
    pub status: String,
    pub quick_sale: bool,
    pub doc_kind: String,
    pub tax_exempt: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub items: Vec<QuickSaleItem>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct CreatedInvoice {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub number: Option<String>,
    #[serde(default)]
    pub total: f64,
    #[serde(default)]
    pub status: Option<String>,
}

// ── Alerts / notifications ───────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Alert {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub href: Option<String>,
    #[serde(default)]
    pub count: Option<i64>,
}

// ── Atlas Agent IA ───────────────────────────────────────────────────────

/// `GET /api/nav-badges` — the shell's badge counters. The worker always
/// answers 200 and zero-fills anything its database version does not have.
#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
pub struct NavBadges {
    #[serde(rename = "invoices_unpaid", default)]
    pub invoices_unpaid: i64,
    #[serde(rename = "bills_unpaid", default)]
    pub bills_unpaid: i64,
    #[serde(rename = "bills_receive", default)]
    pub bills_receive: i64,
    #[serde(rename = "products_low", default)]
    pub products_low: i64,
    #[serde(rename = "actions_pending", default)]
    pub actions_pending: i64,
    #[serde(rename = "quotes_open", default)]
    pub quotes_open: i64,
    #[serde(rename = "vr_open", default)]
    pub vr_open: i64,
    #[serde(rename = "employees_pay_due", default)]
    pub employees_pay_due: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentChat {
    pub message: String,
    pub user_message: String,
    pub task: String,
    pub timezone: String,
    pub thread_id: String,
    pub source: String,
    pub response_language: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct AgentReply {
    #[serde(default)]
    pub reply: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub proposals: Vec<serde_json::Value>,
    #[serde(default)]
    pub tool_trace: Vec<AgentToolTrace>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct AgentToolTrace {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub ok: bool,
}

/// A conversation stored by the web client's per-user thread endpoint.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct AgentThreadSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct AgentThread {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub messages: Vec<AgentThreadMessage>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct AgentThreadMessage {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct AgentPolicy {
    #[serde(default)]
    pub blocked: bool,
    #[serde(rename = "isAdmin", default)]
    pub is_admin: bool,
    #[serde(rename = "dailyUsed", default)]
    pub daily_used: u64,
    #[serde(rename = "weeklyUsed", default)]
    pub weekly_used: u64,
    #[serde(rename = "dailyLimit", default = "default_daily_limit")]
    pub daily_limit: u64,
    #[serde(rename = "weeklyLimit", default = "default_weekly_limit")]
    pub weekly_limit: u64,
}

const fn default_daily_limit() -> u64 {
    25_000
}

const fn default_weekly_limit() -> u64 {
    100_000
}

// ── Clients (CRM) ────────────────────────────────────────────────────────

/// One row of `GET /api/clients`. The worker adds the computed
/// `balance_due` (unpaid, non-cancelled invoices); every column gets a
/// default so server-side additions never break deserialization.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Client {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub ice: String,
    #[serde(default)]
    pub if_number: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub email: String,
    /// Worker integer flag (0/1); the desktop presents it as a checkbox.
    #[serde(default)]
    pub tax_exempt: i64,
    #[serde(default)]
    pub credit_limit: f64,
    /// Computed server-side: sum of unpaid invoice remainders.
    #[serde(default)]
    pub balance_due: f64,
}

/// Create/update payload for `POST` and `PUT /api/clients[/:id]`.
/// Field names and validation mirror `validateClientWrite` in the worker:
/// name 1..=200, optional valid email, credit limit in 0..=1e12, phone and
/// ICE capped at 40 characters.
#[derive(Debug, Clone, Serialize, Default)]
pub struct ClientWrite {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub ice: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub if_number: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub address: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub city: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub phone: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub email: String,
    pub tax_exempt: bool,
    pub credit_limit: f64,
}

// ── Vendors (purchasing) ─────────────────────────────────────────────────

/// One row of `GET /api/vendors`, with the worker-computed `balance_due`
/// across unpaid bills. Same identity fields as a client, without the tax
/// or credit-limit columns.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Vendor {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub ice: String,
    #[serde(default)]
    pub if_number: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub email: String,
    /// Computed server-side: sum of unpaid bill remainders.
    #[serde(default)]
    pub balance_due: f64,
}

/// Create/update payload for `POST` and `PUT /api/vendors[/:id]`.
/// `validateVendorWrite` only requires a 1..=200 character name and an
/// optional valid email; the worker stores the other strings verbatim.
#[derive(Debug, Clone, Serialize, Default)]
pub struct VendorWrite {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub ice: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub if_number: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub address: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub city: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub phone: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub email: String,
}

/// The vendor PUT answer only carries the identifier, so the list is
/// reloaded after an edit rather than patched locally.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct VendorId {
    #[serde(default)]
    pub id: i64,
}

// ── Catalog: categories and units ────────────────────────────────────────

/// A product category. Rows with `id == None` are virtual labels derived
/// from products that have no matching row in `product_categories` yet
/// (`from_products: true`); they cannot be edited through the API.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Category {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub from_products: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CategoryWrite {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub description: String,
    pub sort_order: i64,
}

/// A product measurement unit. Same virtual-label rule as [`Category`].
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Unit {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub symbol: String,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub from_products: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct UnitWrite {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub symbol: String,
    pub sort_order: i64,
}

// ── Expenses ──────────────────────────────────────────────────────────────

/// One row of the `expenses` table. `entry_type` distinguishes real expenses
/// from income and owner movements; the worker defaults it to `"expense"`.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Expense {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub amount: f64,
    #[serde(default)]
    pub payment_method: String,
    #[serde(default)]
    pub expense_date: String,
    #[serde(default)]
    pub vendor_name: String,
    #[serde(default)]
    pub reference: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub entry_type: String,
}

/// Create payload for `POST /api/expenses`; mirrors the worker's
/// `validateExpenseWrite` inputs.
#[derive(Debug, Clone, Serialize, Default)]
pub struct ExpenseWrite {
    pub category: String,
    pub description: String,
    pub amount: f64,
    pub payment_method: String,
    pub expense_date: String,
    pub vendor_name: String,
    pub reference: String,
    pub notes: String,
    pub entry_type: String,
}

// ── Delivery notes ────────────────────────────────────────────────────────

/// A delivery note (`bon de livraison`); the worker assigns the
/// `BL-YYYY-NNNN` number and forces the status to `confirmed`.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct DeliveryNote {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub number: String,
    #[serde(default)]
    pub invoice_id: Option<i64>,
    #[serde(default)]
    pub client_name: String,
    #[serde(default)]
    pub issue_date: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub status: String,
}

/// Create payload for `POST /api/delivery-notes`. A zero `invoice_id` means
/// the note is standalone; items are copied from the invoice server-side.
#[derive(Debug, Clone, Serialize, Default)]
pub struct DeliveryNoteWrite {
    pub invoice_id: i64,
    pub client_name: String,
    pub issue_date: String,
    pub notes: String,
}

// ── Barcode scan ──────────────────────────────────────────────────────────

/// The flattened product returned by `GET /api/scan/barcode/:code`. The
/// worker adds `parent`, `stock_status`, `display_name` and `invoice_line`
/// alongside these columns; the extra fields are ignored on decode.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct ScannedProduct {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub sku: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub barcode: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub price: f64,
    #[serde(default)]
    pub stock_quantity: f64,
    #[serde(default)]
    pub low_stock_threshold: Option<f64>,
    #[serde(rename = "track_inventory", default = "default_one")]
    pub track_inventory: i64,
    #[serde(rename = "is_active", default = "default_one")]
    pub is_active: i64,
    #[serde(default)]
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub variant_label: Option<String>,
    #[serde(default)]
    pub tax_rate: Option<f64>,
    #[serde(default)]
    pub stock_status: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

/// Payload for `POST /api/scan/quick-product`. On a 409
/// `DUPLICATE_PRODUCT` the same body is retried with `force_duplicate`.
#[derive(Debug, Clone, Serialize, Default)]
pub struct QuickProductWrite {
    pub barcode: String,
    pub name: String,
    pub price: f64,
    pub cost: f64,
    pub category: String,
    pub unit: String,
    pub stock_quantity: f64,
    pub sku: String,
    pub force_duplicate: bool,
    #[serde(rename = "low_stock_threshold")]
    pub low_stock_threshold: f64,
}

// ── Profile (PATCH /api/auth/me) ───────────────────────────────────────────

/// Self profile edit. The worker rejects role, username and password changes
/// on this endpoint (`ROLE_LOCKED` / `USERNAME_LOCKED` / `PASSWORD_LOCKED`),
/// so none of those fields are ever sent here.
#[derive(Debug, Clone, Serialize, Default)]
pub struct MeUpdate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "avatar_url")]
    pub avatar_url: Option<String>,
}

// ── Public API keys (owner/admin integrations) ─────────────────────────────

/// One row of `GET /api/integrations/keys`. The raw secret is never returned
/// again after creation; only the 12-character prefix survives.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct ApiKey {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "key_prefix")]
    pub key_prefix: String,
    #[serde(default)]
    pub scopes: String,
    /// D1 returns the SQLite integer (0/1), not a JSON boolean.
    #[serde(default, rename = "is_active")]
    pub is_active: i64,
    #[serde(default, rename = "last_used_at")]
    pub last_used_at: Option<String>,
    #[serde(default, rename = "created_at")]
    pub created_at: Option<String>,
}

/// The 201 response of `POST /api/integrations/keys`, carrying the full
/// secret exactly once.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct CreatedApiKey {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "key_prefix")]
    pub key_prefix: String,
    #[serde(default)]
    pub scopes: Option<String>,
    // The raw secret is returned exactly once by the worker; no default: a
    // missing secret must fail loudly instead of showing an empty modal.
    pub key: String,
    #[serde(default, rename = "created_at")]
    pub created_at: Option<String>,
}

/// `GET /api/settings/assist-provider` — the AI provider is configured with
/// a server-side Worker secret; the client can only display its state.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct AssistProvider {
    #[serde(default)]
    pub provider: String,
    #[serde(default, rename = "groqConfigured")]
    pub groq_configured: bool,
    #[serde(default, rename = "mistralConfigured")]
    pub mistral_configured: bool,
    #[serde(default, rename = "geminiConfigured")]
    pub gemini_configured: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_envelope_parses_otp_and_token_answers() {
        let otp: LoginResponse =
            serde_json::from_str(r#"{"success":true,"needs_otp":true,"emailed":true}"#).unwrap();
        assert!(otp.needs_otp && otp.token.is_none());

        let ok: LoginResponse = serde_json::from_str(
            r#"{"success":true,"needs_otp":false,"token":"jwt","username":"admin","role":"owner"}"#,
        )
        .unwrap();
        assert_eq!(ok.token.as_deref(), Some("jwt"));
        assert_eq!(ok.role.as_deref(), Some("owner"));
    }

    #[test]
    fn unknown_fields_are_forgiven() {
        let product: Product = serde_json::from_str(
            r#"{"id":3,"name":"Café","price":12.5,"stock_quantity":4,"future_field":true}"#,
        )
        .unwrap();
        assert_eq!(product.id, 3);
        assert_eq!(product.name, "Café");
        assert_eq!(product.cost, None);
        let priced: Product = serde_json::from_str(r#"{"cost": 8.5}"#).unwrap();
        assert_eq!(priced.cost, Some(8.5));
        assert!(product.tracks_inventory());
        assert!(!product.is_out_of_stock());
    }

    #[test]
    fn nav_badges_zero_fill_missing_counters() {
        let badges: NavBadges = serde_json::from_str(r#"{"products_low":3,"vr_open":1}"#).unwrap();
        assert_eq!(badges.products_low, 3);
        assert_eq!(badges.vr_open, 1);
        assert_eq!(badges.invoices_unpaid, 0);
        assert_eq!(NavBadges::default().employees_pay_due, 0);
    }

    #[test]
    fn client_accepts_partial_payload_and_writes_worker_fields() {
        let client: Client =
            serde_json::from_str(r#"{"id":7,"name":"SARL Atlas","tax_exempt":1}"#).unwrap();
        assert_eq!(client.id, 7);
        assert_eq!(client.name, "SARL Atlas");
        assert_eq!(client.tax_exempt, 1);
        assert_eq!(client.balance_due, 0.0);
        let write = ClientWrite {
            name: "Nouveau".to_owned(),
            credit_limit: 1500.0,
            tax_exempt: true,
            ..ClientWrite::default()
        };
        let json = serde_json::to_value(&write).unwrap();
        assert_eq!(json["name"], "Nouveau");
        assert_eq!(json["tax_exempt"], true);
        assert_eq!(json["credit_limit"], 1500.0);
        // Empty optional strings are omitted so a PUT stays a partial update.
        assert!(json.get("ice").is_none());
        assert!(json.get("email").is_none());
    }

    #[test]
    fn vendor_accepts_partial_payload_and_writes_worker_fields() {
        let vendor: Vendor =
            serde_json::from_str(r#"{"id":3,"name":"Grossiste SARL","balance_due":420.5}"#)
                .unwrap();
        assert_eq!(vendor.id, 3);
        assert_eq!(vendor.name, "Grossiste SARL");
        assert_eq!(vendor.balance_due, 420.5);
        assert_eq!(vendor.phone, "");
        let write = VendorWrite {
            name: "Nouveau fournisseur".to_owned(),
            city: "Casablanca".to_owned(),
            ..VendorWrite::default()
        };
        let json = serde_json::to_value(&write).unwrap();
        assert_eq!(json["name"], "Nouveau fournisseur");
        assert_eq!(json["city"], "Casablanca");
        assert!(json.get("email").is_none());
        let id: VendorId = serde_json::from_str(r#"{"id":9}"#).unwrap();
        assert_eq!(id.id, 9);
    }

    #[test]
    fn catalog_rows_accept_virtual_labels_and_writes_omit_empty_fields() {
        let category: Category =
            serde_json::from_str(r#"{"id":null,"name":"Boissons","from_products":true}"#).unwrap();
        assert_eq!(category.id, None);
        assert!(category.from_products);
        let unit: Unit = serde_json::from_str(r#"{"id":4,"name":"Kg","symbol":"kg"}"#).unwrap();
        assert_eq!(unit.id, Some(4));
        assert_eq!(unit.symbol, "kg");
        let category_write = CategoryWrite {
            name: "Snacks".to_owned(),
            sort_order: 2,
            ..CategoryWrite::default()
        };
        let json = serde_json::to_value(&category_write).unwrap();
        assert_eq!(json["name"], "Snacks");
        assert!(json.get("description").is_none());
        let unit_write = UnitWrite {
            name: "Litre".to_owned(),
            symbol: "L".to_owned(),
            sort_order: 0,
        };
        assert_eq!(serde_json::to_value(&unit_write).unwrap()["symbol"], "L");
    }

    #[test]
    fn integration_models_match_worker_shapes() {
        // D1 hands is_active back as an integer, mirroring the SELECT in
        // GET /api/integrations/keys.
        let key: ApiKey = serde_json::from_str(
            r#"{"id":7,"name":"Caisse","key_prefix":"atlas_abc123","scopes":"read","is_active":1,"last_used_at":null,"created_at":"2026-10-23 10:00:00"}"#,
        )
        .unwrap();
        assert_eq!(key.id, 7);
        assert_eq!(key.is_active, 1);
        assert!(key.last_used_at.is_none());

        let created: CreatedApiKey = serde_json::from_str(
            r#"{"id":8,"name":"Atelier","key_prefix":"atlas_zzz","scopes":"read,write","key":"atlas_secret","created_at":null}"#,
        )
        .unwrap();
        assert_eq!(created.key, "atlas_secret");

        // The assist provider answers with camelCase booleans.
        let assist: AssistProvider =
            serde_json::from_str(r#"{"provider":"groq","groqConfigured":true,"mistralConfigured":false,"geminiConfigured":false}"#)
                .unwrap();
        assert!(assist.groq_configured);
        assert!(!assist.gemini_configured);

        // Absent optional fields must not break a partial PATCH response.
        let me: Me = serde_json::from_str(r#"{"username":"lox","role":"owner"}"#).unwrap();
        assert_eq!(me.username.as_deref(), Some("lox"));
        assert!(me.email.is_none());

        let update = MeUpdate {
            display_name: Some("Lox".to_owned()),
            ..MeUpdate::default()
        };
        let json = serde_json::to_value(&update).unwrap();
        assert_eq!(json["display_name"], "Lox");
        assert!(json.get("email").is_none());
    }

    #[test]
    fn alerts_and_dashboard_accept_partial_payloads() {
        let alert: Alert = serde_json::from_str(r#"{"kind":"rupture","label":"x"}"#).unwrap();
        assert_eq!(alert.severity, None);
        let dashboard: Dashboard = serde_json::from_str(r#"{"productCount":12}"#).unwrap();
        assert_eq!(dashboard.product_count, 12);
        assert_eq!(dashboard.today_revenue, None);
        assert_eq!(dashboard.currency(), "MAD");
        for field in ["todayRevenue", "today_revenue", "salesToday"] {
            let json = format!(r#"{{"{field}":42.5}}"#);
            let dashboard: Dashboard = serde_json::from_str(&json).unwrap();
            assert_eq!(dashboard.today_revenue, Some(42.5));
        }
    }
}

#[cfg(test)]
mod trusted_device_contract_tests {
    use super::TrustedDevice;

    #[test]
    fn worker_device_fields_keep_full_identifier_and_current_flag() {
        let device: TrustedDevice = serde_json::from_str(
            r#"{"fingerprint":"abc123","label":"Atlas Desktop","last_ip":"192.0.2.1","is_current":true}"#,
        )
        .unwrap();
        assert_eq!(device.label, "Atlas Desktop");
        assert_eq!(device.revoke_id(), "abc123");
        assert_eq!(device.last_ip.as_deref(), Some("192.0.2.1"));
        assert!(device.current);
    }
}

#[cfg(test)]
mod operational_dashboard_tests {
    use super::Dashboard;

    #[test]
    fn expense_categories_are_optional_and_keep_server_values() {
        let absent: Dashboard = serde_json::from_str("{}").unwrap();
        let present: Dashboard = serde_json::from_str(
            r#"{"expenseCategories":[{"category":"Transport","total":12.5}],"expenseByCategory":[{"category":"Transport","total":12.5}]}"#,
        ).unwrap();
        assert!(absent.expense_categories.is_none());
        let categories = present.expense_categories.unwrap();
        assert_eq!(categories[0].category, "Transport");
        assert_eq!(categories[0].total, 12.5);
    }

    #[test]
    fn unpaid_purchases_distinguish_absent_from_zero() {
        let absent: Dashboard = serde_json::from_str("{}").unwrap();
        let present: Dashboard = serde_json::from_str(
            r#"{"unpaidPurchases":{"count":2,"total":15,"open":10,"overdue":5}}"#,
        )
        .unwrap();
        assert!(absent.unpaid_purchases.is_none());
        let summary = present.unpaid_purchases.unwrap();
        assert_eq!(summary.count, 2);
        assert_eq!(summary.total, 15.0);
        assert_eq!(summary.overdue, 5.0);
    }

    #[test]
    fn operational_response_keeps_counts_and_hides_financial_section() {
        let response: Dashboard = serde_json::from_str(
            r#"{"operational_only":true,"products":14,"low_stock":[{"id":1,"name":"Vis","sku":"V1","stock_quantity":2,"low_stock_threshold":5,"unit":"pièce","track_inventory":1},{"id":2}]}"#,
        )
        .unwrap();
        assert!(response.operational_only);
        assert_eq!(response.products, 14);
        assert_eq!(response.low_stock.len(), 2);
        assert_eq!(response.low_stock[0].id, 1);
        assert_eq!(response.low_stock[0].stock, 2.0);
        assert_eq!(response.low_stock[0].low_stock_threshold, Some(5.0));
        assert!(response.unpaid_purchases.is_none());
    }
}

#[cfg(test)]
mod dashboard_series_contract_tests {
    use super::MonthlyPoint;
    #[test]
    fn preserves_optional_worker_breakdowns_without_inventing_zeroes() {
        let p: MonthlyPoint = serde_json::from_str(r#"{"key":"2026-01","sales":8,"invoices_fa":3,"sales_vr":5,"bills":7,"salaries":2,"receipts":4,"clients_new":1}"#).unwrap();
        assert_eq!(p.invoices_fa, Some(3.0));
        assert_eq!(p.sales_vr, Some(5.0));
        assert_eq!(p.bills, Some(7.0));
        assert_eq!(p.salaries, Some(2.0));
        assert_eq!(p.receipts, Some(4.0));
        assert_eq!(p.clients_new, Some(1.0));
        let p: MonthlyPoint = serde_json::from_str("{}").unwrap();
        assert!(p.salaries.is_none());
    }
}

#[cfg(test)]
mod stock_history_contract_tests {
    use super::StockMovement;

    #[test]
    fn movement_keeps_missing_values_and_server_fields() {
        let row: StockMovement = serde_json::from_str(r#"{"id":3,"type":"sale","quantity":1,"previous_quantity":51,"new_quantity":50,"reason":"Vente rapide","reference":"VR-5","created_at":"2026-10-22 14:15:00"}"#).unwrap();
        assert_eq!(row.kind, "sale");
        assert_eq!(row.previous_quantity, Some(51.0));
        assert_eq!(row.new_quantity, Some(50.0));
        assert_eq!(row.reference.as_deref(), Some("VR-5"));
        let missing: StockMovement = serde_json::from_str(r#"{"id":4}"#).unwrap();
        assert_eq!(missing.quantity, None);
    }
}

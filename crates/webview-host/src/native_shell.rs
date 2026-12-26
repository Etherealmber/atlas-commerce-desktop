//! Native Windows shell chrome for the Wry desktop window.
//!
//! The tab strip, quick actions, overflow menu and account menu are drawn with
//! Win32/GDI in a Rust-owned child window. The web bundle is never modified by
//! JavaScript chrome: it only reports non-secret theme/profile/route state.

use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, OnceLock, mpsc};

use serde::{Deserialize, Serialize};
use tao::event_loop::EventLoopProxy;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, ClientToScreen, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    FF_DONTCARE, FONT_QUALITY, FillRect, GetObjectW, GetStockObject, GetTextExtentPoint32W, HBRUSH,
    HDC, HFONT, HGDIOBJ, InvalidateRect, LOGFONTW, NULL_BRUSH, NULL_PEN, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, PS_SOLID, RestoreDC, RoundRect, SRCCOPY, SaveDC, ScreenToClient, SelectClipRgn,
    SelectObject, SetBkMode, SetTextColor, SetWindowRgn, StretchDIBits, TRANSPARENT, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F5, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DLGC_WANTALLKEYS,
    DLGC_WANTARROWS, DLGC_WANTTAB, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, IDC_ARROW, IsWindow,
    IsWindowVisible, KillTimer, LoadCursorW, MSG, RegisterClassExW, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOWNA,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_ACTIVATEAPP, WM_ERASEBKGND, WM_GETDLGCODE, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_SETFOCUS, WM_SIZE,
    WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::atlas_icons::{self, AtlasIcon};

pub const TOOLBAR_HEIGHT_LOGICAL: f64 = 40.0;
pub const TOOLBAR_CLASS: &str = "AtlasNativeShellTabs";
pub const SIDEBAR_WIDTH_LOGICAL: f64 = 56.0;
const HIT_SIDEBAR_BASE: u32 = 6000;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const GWLP_USERDATA_INDEX: windows::Win32::UI::WindowsAndMessaging::WINDOW_LONG_PTR_INDEX =
    windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA;

const ID_NEW_TAB: u32 = 100;
const ID_RESET_TABS: u32 = 101;
const ID_HOME: u32 = 102;
const ID_SETTINGS: u32 = 103;
const ID_RELOAD: u32 = 104;
const ID_LOGOUT: u32 = 115;
const ID_ADD_ACCOUNT: u32 = 116;
const ID_LANGUAGE: u32 = 117;
const ID_COPY_USERNAME: u32 = 118;
const ID_COOKIE_PREFS: u32 = 119;
const ID_LANGUAGE_BASE: u32 = 130;
const ID_CANCEL_LOGOUT: u32 = 150;
const ID_CONFIRM_LOGOUT: u32 = 151;
const ID_ACTIVE_NEW_GROUP: u32 = 400;
const ID_ACTIVE_UNGROUP: u32 = 401;
const ID_ACTIVE_GROUP_MENU: u32 = 402;
const ID_ACTIVE_CLOSE_TAB: u32 = 403;
const ID_ACTIVE_DETACH_TAB: u32 = 404;
const ID_ACTIVE_GROUP_BASE: u32 = 420;
const ID_TAB_NEW_GROUP: u32 = 200;
const ID_TAB_UNGROUP: u32 = 201;
const ID_TAB_CLOSE: u32 = 202;
const ID_TAB_DETACH: u32 = 203;
const ID_TAB_GROUP_BASE: u32 = 220;
const ID_GROUP_TOGGLE: u32 = 300;
const ID_GROUP_DISSOLVE: u32 = 301;
const ID_GROUP_COLOR_BASE: u32 = 320;
const ID_NOTIF_ALL: u32 = 599;
const ID_NOTIF_BASE: u32 = 600;
pub(crate) const SETTINGS_ROUTE: &str = "/settings?tab=desktop";
const MENU_WIDTH_LOGICAL: f64 = 276.0;
const NOTIFICATIONS_MENU_WIDTH_LOGICAL: f64 = 318.0;
const ACCOUNT_MENU_WIDTH_LOGICAL: f64 = 304.0;
const MENU_RADIUS_LOGICAL: f64 = 12.0;

const HIT_TAB_BASE: u32 = 1;
const HIT_CLOSE_BASE: u32 = 1000;
const HIT_NEW_TAB: u32 = 2000;
const HIT_HOME: u32 = 2001;
const HIT_THEME: u32 = 2002;
const HIT_RELOAD: u32 = 2003;
const HIT_OVERFLOW: u32 = 2004;
const HIT_PROFILE: u32 = 2005;
const HIT_BACK: u32 = 2006;
const HIT_FORWARD: u32 = 2007;
const HIT_MINIMIZE_WINDOW: u32 = 2008;
const HIT_MAXIMIZE_WINDOW: u32 = 2009;
const HIT_CLOSE_WINDOW: u32 = 2010;
const HIT_SEARCH: u32 = 2011;
const HIT_NOTIFICATIONS: u32 = 2012;
const HIT_LOGIN_LANGUAGE: u32 = 2013;
const HIT_SETTINGS: u32 = 2014;
const QUICK_ACTION_COUNT: usize = 9; // back, forward, home, search, notifications, theme, reload, settings, overflow
const HIT_GROUP_BASE: u32 = 5000;
const WM_MOUSEWHEEL_MSG: u32 = 0x020A;
const WM_MOUSEHWHEEL_MSG: u32 = 0x020E;
const WM_MBUTTONUP_MSG: u32 = 0x0208;
const WM_RBUTTONUP_MSG: u32 = 0x0205;
const WM_CAPTURECHANGED_MSG: u32 = 0x0215;
const WM_DPICHANGED_AFTERPARENT_MSG: u32 = 0x02E3;
const WM_TIMER_MSG: u32 = 0x0113;
const WM_MOUSEACTIVATE_MSG: u32 = 0x0021;
const TOOLTIP_TIMER_ID: usize = 0x4100;
const GROUP_COLORS: [(u8, u8, u8); 6] = [
    (37, 99, 235),
    (124, 58, 237),
    (219, 39, 119),
    (180, 83, 9),
    (4, 120, 87),
    (185, 28, 28),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShellTheme {
    #[default]
    Light,
    Dark,
}

impl ShellTheme {
    fn from_label(label: &str) -> Self {
        if label.eq_ignore_ascii_case("dark") {
            Self::Dark
        } else {
            Self::Light
        }
    }

    fn palette(self) -> Palette {
        match self {
            Self::Light => Palette {
                paper: color(255, 255, 255),
                ink: color(15, 23, 42),
                muted: color(100, 116, 139),
                line: color(232, 234, 239),
                hover: color(241, 245, 249),
                background: color(244, 245, 247),
                accent: color(10, 10, 10),
                brand: color(37, 99, 235),
            },
            Self::Dark => Palette {
                paper: color(24, 24, 27),
                ink: color(228, 228, 231),
                muted: color(161, 161, 170),
                line: color(48, 48, 54),
                hover: color(39, 39, 42),
                background: color(17, 17, 19),
                accent: color(228, 228, 231),
                brand: color(96, 165, 250),
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Palette {
    paper: COLORREF,
    ink: COLORREF,
    muted: COLORREF,
    line: COLORREF,
    hover: COLORREF,
    background: COLORREF,
    accent: COLORREF,
    brand: COLORREF,
}

const fn color(red: u8, green: u8, blue: u8) -> COLORREF {
    COLORREF((red as u32) | ((green as u32) << 8) | ((blue as u32) << 16))
}

fn colorref_to_rgb(value: COLORREF) -> u32 {
    let raw = value.0;
    ((raw & 0xff) << 16) | (raw & 0xff00) | ((raw >> 16) & 0xff)
}

fn round_top_level_window(hwnd: HWND, fallback_radius: i32) {
    let preference = DWMWCP_ROUND;
    let dwm_result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &preference as *const _ as *const std::ffi::c_void,
            std::mem::size_of_val(&preference) as u32,
        )
    };
    if dwm_result.is_err() {
        unsafe {
            let mut rect = RECT::default();
            if GetClientRect(hwnd, &mut rect).is_ok() {
                let region = CreateRoundRectRgn(
                    0,
                    0,
                    rect.right + 1,
                    rect.bottom + 1,
                    (fallback_radius * 2).max(2),
                    (fallback_radius * 2).max(2),
                );
                let _ = SetWindowRgn(hwnd, Some(region), true);
            }
        }
    }
}

fn group_color(index: usize) -> COLORREF {
    let (red, green, blue) = GROUP_COLORS[index % GROUP_COLORS.len()];
    color(red, green, blue)
}

fn visible_tab_indices(model: &ShellModel) -> Vec<usize> {
    let mut indices = Vec::new();
    let mut index = 0;
    while index < model.tabs.len() {
        indices.push(index);
        let group = model.tabs[index].group.and_then(|group| {
            model
                .groups
                .get(group)
                .map(|entry| (group, entry.collapsed))
        });
        if let Some((group_id, true)) = group {
            index += 1;
            while index < model.tabs.len() && model.tabs[index].group == Some(group_id) {
                index += 1;
            }
        } else {
            index += 1;
        }
    }
    indices
}

/// Non-secret status reported by the preload. It never contains a token,
/// password, OTP, or vault material.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ShellPreferences {
    pub compact_tabs: bool,
    pub wheel_cycles_tabs: bool,
    pub new_tab: String,
}

impl Default for ShellPreferences {
    fn default() -> Self {
        Self {
            compact_tabs: false,
            wheel_cycles_tabs: true,
            new_tab: "dashboard".to_owned(),
        }
    }
}

impl ShellPreferences {
    fn new_tab_path(&self) -> &'static str {
        match self.new_tab.as_str() {
            "products" => "/products",
            "settings" => SETTINGS_ROUTE,
            _ => "/dashboard",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShellStatus {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub nav: Vec<ShellNavItem>,
    #[serde(default)]
    pub actions: Vec<ShellPageAction>,
    #[serde(default)]
    pub authenticated: bool,
    #[serde(default)]
    pub prefs: ShellPreferences,
}

impl Default for ShellStatus {
    fn default() -> Self {
        Self {
            path: "/".to_owned(),
            theme: "light".to_owned(),
            name: String::new(),
            role: String::new(),
            username: String::new(),
            lang: "fr".to_owned(),
            nav: Vec::new(),
            actions: Vec::new(),
            authenticated: false,
            prefs: ShellPreferences::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationTone {
    Danger,
    Warning,
    Neutral,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellNotification {
    pub title: String,
    pub subtitle: String,
    pub href: Option<String>,
    pub glyph: &'static str,
    pub tone: NotificationTone,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShellNavItem {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShellPageAction {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShellNotifications {
    pub total: usize,
    pub available: bool,
    pub items: Vec<ShellNotification>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellTab {
    pub path: String,
    pub title: String,
    pub group: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabGroup {
    pub name: String,
    pub color: usize,
    pub collapsed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BitmapImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl BitmapImage {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let image = image::load_from_memory(bytes).ok()?.to_rgba8();
        Some(Self {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellModel {
    pub status: ShellStatus,
    pub theme: ShellTheme,
    pub visible: bool,
    pub minimal: bool,
    pub tabs: Vec<ShellTab>,
    pub active: usize,
    pub groups: Vec<TabGroup>,
    avatar: Option<BitmapImage>,
    notifications: ShellNotifications,
}

impl ShellModel {
    pub fn new(status: ShellStatus) -> Self {
        let mut model = Self {
            status: ShellStatus::default(),
            theme: ShellTheme::default(),
            visible: false,
            minimal: false,
            tabs: Vec::new(),
            active: 0,
            groups: Vec::new(),
            avatar: None,
            notifications: ShellNotifications::default(),
        };
        model.apply_status(status);
        model
    }

    /// Applies a non-secret route/theme/profile report. Returns true when the
    /// toolbar visibility changed and the WebView bounds must be re-laid-out.
    pub fn apply_status(&mut self, status: ShellStatus) -> bool {
        let was_visible = self.visible;
        let was_minimal = self.minimal;
        self.theme = ShellTheme::from_label(&status.theme);
        let path = status.path.clone();
        let minimal = is_chrome_hidden_route(&path);
        self.status = status;
        if minimal {
            // Public/auth pages keep an in-shell minimal title bar so the
            // frameless window always has its window controls.
            // The Atlas auth surface is always dark; match it before the web
            // theme attribute settles.
            self.theme = ShellTheme::Dark;
            self.visible = true;
            self.minimal = true;
            self.tabs.clear();
            self.active = 0;
            self.groups.clear();
            return was_visible != self.visible || was_minimal != self.minimal;
        }
        self.minimal = false;
        let title = route_title(&path);
        let group = self
            .tabs
            .get(self.active.min(self.tabs.len().saturating_sub(1)))
            .and_then(|tab| tab.group);
        let tab = ShellTab { path, title, group };
        if self.tabs.is_empty() {
            self.tabs.push(ShellTab { group: None, ..tab });
            self.active = 0;
        } else if self.tabs.len() == 1 {
            self.tabs[0] = tab;
            self.active = 0;
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
            self.tabs[self.active] = tab;
        }
        self.visible = true;
        was_visible != self.visible || was_minimal != self.minimal
    }

    pub fn new_tab(&mut self) -> String {
        let path = self.status.prefs.new_tab_path().to_owned();
        self.tabs.push(ShellTab {
            title: route_title(&path),
            path: path.clone(),
            group: None,
        });
        self.active = self.tabs.len() - 1;
        path
    }

    pub fn reset_tabs(&mut self) {
        let current = self
            .tabs
            .get(self.active)
            .cloned()
            .unwrap_or_else(|| ShellTab {
                path: self.status.path.clone(),
                title: route_title(&self.status.path),
                group: None,
            });
        let mut current = current;
        current.group = None;
        self.tabs = vec![current];
        self.active = 0;
        self.groups.clear();
    }

    pub fn activate_tab(&mut self, index: usize) -> Option<String> {
        let tab = self.tabs.get(index)?;
        self.active = index;
        Some(tab.path.clone())
    }

    /// Closes a tab and returns the route to show only when the active tab was
    /// the one removed.
    pub fn close_tab(&mut self, index: usize) -> Option<String> {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return None;
        }
        let closing_active = index == self.active;
        self.tabs.remove(index);
        if self.active > index {
            self.active -= 1;
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        self.prune_groups();
        closing_active.then(|| self.tabs[self.active].path.clone())
    }

    /// Removes a tab for tear-off and returns its route plus the route the
    /// primary window should show when the active tab was removed.
    pub fn detach_tab(&mut self, index: usize) -> Option<(String, Option<String>)> {
        if index >= self.tabs.len() {
            return None;
        }
        let closing_active = index == self.active;
        let removed = self.tabs.remove(index);
        if self.tabs.is_empty() {
            let path = self.status.prefs.new_tab_path().to_owned();
            self.tabs.push(ShellTab {
                title: route_title(&path),
                path: path.clone(),
                group: None,
            });
            self.active = 0;
        } else if self.active > index {
            self.active -= 1;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        self.prune_groups();
        let next = closing_active.then(|| self.tabs[self.active].path.clone());
        Some((removed.path, next))
    }

    /// Moves a tab into the insertion slot before removal. `drop_slot` is an
    /// index in the original vector in `0..=len()`.
    pub fn move_tab(&mut self, from: usize, drop_slot: usize) -> bool {
        if from >= self.tabs.len() || drop_slot > self.tabs.len() {
            return false;
        }
        let new_index = if drop_slot > from {
            drop_slot - 1
        } else {
            drop_slot
        };
        if new_index == from {
            return false;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(new_index, tab);
        if self.active == from {
            self.active = new_index;
        } else {
            let mut active = self.active;
            if from < active {
                active -= 1;
            }
            if new_index <= active {
                active += 1;
            }
            self.active = active.min(self.tabs.len() - 1);
        }
        true
    }

    pub fn create_group_for_tab(&mut self, tab: usize) -> Option<usize> {
        if tab >= self.tabs.len() {
            return None;
        }
        let group = self.groups.len();
        self.groups.push(TabGroup {
            name: format!("Groupe {}", group + 1),
            color: group % GROUP_COLORS.len(),
            collapsed: false,
        });
        self.tabs[tab].group = Some(group);
        self.prune_groups();
        Some(group)
    }

    pub fn assign_group(&mut self, tab: usize, group: Option<usize>) -> bool {
        if tab >= self.tabs.len() {
            return false;
        }
        if let Some(group) = group
            && group >= self.groups.len()
        {
            return false;
        }
        self.tabs[tab].group = group;
        self.prune_groups();
        true
    }

    pub fn toggle_group(&mut self, group: usize) -> bool {
        if let Some(entry) = self.groups.get_mut(group) {
            entry.collapsed = !entry.collapsed;
            true
        } else {
            false
        }
    }

    pub fn set_group_color(&mut self, group: usize, color: usize) -> bool {
        if color >= GROUP_COLORS.len() {
            return false;
        }
        if let Some(entry) = self.groups.get_mut(group) {
            entry.color = color;
            true
        } else {
            false
        }
    }

    pub fn dissolve_group(&mut self, group: usize) -> bool {
        if group >= self.groups.len() {
            return false;
        }
        self.groups.remove(group);
        for tab in &mut self.tabs {
            if tab.group == Some(group) {
                tab.group = None;
            } else if let Some(current) = tab.group.as_mut()
                && *current > group
            {
                *current -= 1;
            }
        }
        true
    }

    fn prune_groups(&mut self) {
        let mut used = vec![false; self.groups.len()];
        for tab in &self.tabs {
            if let Some(group) = tab.group
                && group < used.len()
            {
                used[group] = true;
            }
        }
        let mut remap = vec![None; self.groups.len()];
        let mut groups = Vec::new();
        for (old, group) in self.groups.drain(..).enumerate() {
            if used.get(old).copied().unwrap_or(false) {
                remap[old] = Some(groups.len());
                groups.push(group);
            }
        }
        self.groups = groups;
        for tab in &mut self.tabs {
            tab.group = tab
                .group
                .and_then(|group| remap.get(group).copied().flatten());
        }
    }
}

fn is_chrome_hidden_route(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or("/");
    path == "/"
        || path == "/login"
        || path == "/register"
        || path == "/welcome"
        || path.starts_with("/auth/")
        || path.starts_with("/download")
}

fn route_title(path: &str) -> String {
    let raw_path = path;
    let path = path.split('?').next().unwrap_or("/");
    let path = path.trim_end_matches('/');
    if path == "/settings" && raw_path.contains("tab=desktop") {
        return "Application de bureau".to_owned();
    }
    let title = match path {
        "" | "/" | "/dashboard" => "Tableau de bord",
        "/settings" => "Réglages",
        "/products" => "Produits",
        "/stock" => "Stock",
        "/inventory" => "Inventaire",
        "/sales" => "Ventes",
        "/invoices" => "Factures",
        "/clients" => "Clients",
        "/suppliers" | "/vendors" => "Fournisseurs",
        "/expenses" => "Dépenses",
        "/employees" => "Employés",
        "/payroll" => "Paie",
        "/reports" => "Rapports",
        "/accounting" => "Comptabilité",
        "/agent" => "Agent IA",
        "/appointments" => "Rendez-vous",
        _ => "",
    };
    if !title.is_empty() {
        return title.to_owned();
    }
    let tail = path.rsplit('/').next().unwrap_or("Accueil");
    let tail = tail.replace(['-', '_'], " ");
    let mut chars = tail.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Accueil".to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellAction {
    NewTab,
    ActivateTab(usize),
    CloseTab(usize),
    Navigate(String),
    Reload,
    ToggleTheme,
    OpenOverflow,
    OpenProfile,
    Back,
    Forward,
    OpenTabMenu(usize),
    ToggleGroup(usize),
    OpenGroupMenu(usize),
    MinimizeWindow,
    ToggleMaximizeWindow,
    CloseWindow,
    DragWindow,
    Search,
    Notifications,
    OpenNotifications,
    OpenLanguages,
    CloseActiveTab,
    SelectNextTab,
    SelectPreviousTab,
    InvokePageAction(String),
    DetachTab(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    Status(ShellStatus),
    Action(ShellAction),
    Avatar(Vec<u8>),
    Notifications(ShellNotifications),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellMenuResult {
    NewTab,
    ResetTabs,
    Navigate(String),
    Reload,
    Logout,
    CopyText(String),
    OpenCookiePreferences,
    SetLanguage(String),
    CreateGroup { tab: usize },
    AssignGroup { tab: usize, group: usize },
    UngroupTab { tab: usize },
    CloseTab(usize),
    ToggleGroup(usize),
    SetGroupColor { group: usize, color: usize },
    DissolveGroup { group: usize },
    DetachTab(usize),
}

#[derive(Clone)]
struct HitRegion {
    id: u32,
    rect: RECT,
    action: ShellAction,
}

struct UiLayout {
    scale: f64,
    width: i32,
    height: i32,
    hits: Vec<HitRegion>,
    hovered: Option<u32>,
    focused: Option<u32>,
    has_focus: bool,
    keyboard_focus: bool,
    drag: Option<TabDrag>,
    sidebar_hits: Vec<HitRegion>,
    sidebar_hovered: Option<u32>,
    maximized: bool,
}

#[derive(Clone, Copy)]
struct TabDrag {
    source: usize,
    start_x: i32,
    moved: bool,
    drop_slot: usize,
}

#[derive(Default)]
struct TooltipState {
    hwnd: isize,
    source_hwnd: isize,
    pending: Option<u32>,
    shown: Option<u32>,
    label: String,
    scale: f64,
    theme: ShellTheme,
}

struct ToolbarContext {
    model: Mutex<ShellModel>,
    ui: Mutex<UiLayout>,
    tooltip: Mutex<TooltipState>,
    events: mpsc::Sender<ShellEvent>,
    wake: EventLoopProxy<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A live native toolbar child window. It owns the HWND and drops it on
/// destruction; the Tao parent remains the owner of the top-level window.
pub struct NativeShell {
    hwnd: HWND,
    sidebar_hwnd: HWND,
    context: Rc<ToolbarContext>,
}

impl NativeShell {
    pub fn create(
        parent: isize,
        model: ShellModel,
        width_px: i32,
        height_px: i32,
        scale: f64,
        events: mpsc::Sender<ShellEvent>,
        wake: EventLoopProxy<()>,
    ) -> Result<Self, String> {
        let visible = model.visible;
        let context = Rc::new(ToolbarContext {
            model: Mutex::new(model),
            ui: Mutex::new(UiLayout {
                scale: scale.max(0.5),
                width: width_px.max(1),
                height: height_px.max(1),
                hits: Vec::new(),
                hovered: None,
                focused: None,
                has_focus: false,
                keyboard_focus: false,
                drag: None,
                sidebar_hits: Vec::new(),
                sidebar_hovered: None,
                maximized: false,
            }),
            tooltip: Mutex::new(TooltipState {
                scale: scale.max(0.5),
                ..TooltipState::default()
            }),
            events,
            wake,
        });
        let hinstance = unsafe {
            let module = GetModuleHandleW(None).map_err(|error| error.to_string())?;
            HINSTANCE(module.0)
        };
        register_class(hinstance)?;
        let style = WS_CHILD
            | WS_CLIPCHILDREN
            | WS_CLIPSIBLINGS
            | if visible { WS_VISIBLE } else { WINDOW_STYLE(0) };
        let toolbar_height = px(TOOLBAR_HEIGHT_LOGICAL, scale.max(0.5));
        let raw = Rc::as_ptr(&context).cast::<c_void>();
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("AtlasNativeShellTabs"),
                w!("Atlas Native Shell"),
                style,
                0,
                0,
                width_px.max(1),
                toolbar_height,
                Some(HWND(parent as *mut c_void)),
                None,
                Some(hinstance),
                Some(raw),
            )
            .map_err(|error| format!("native toolbar unavailable: {error}"))?
        };
        register_sidebar_class(hinstance)?;
        let show_sidebar = {
            let model = lock(&context.model);
            model.visible && !model.minimal
        };
        let sidebar_style = WS_CHILD
            | WS_CLIPSIBLINGS
            | if show_sidebar {
                WS_VISIBLE
            } else {
                WINDOW_STYLE(0)
            };
        let sidebar_width = px(SIDEBAR_WIDTH_LOGICAL, scale.max(0.5));
        let sidebar_height = (height_px - toolbar_height).max(1);
        let sidebar_hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("AtlasNativeSidebar"),
                w!("Atlas Native Sidebar"),
                sidebar_style,
                0,
                toolbar_height,
                sidebar_width,
                sidebar_height,
                Some(HWND(parent as *mut c_void)),
                None,
                Some(hinstance),
                Some(raw),
            )
            .map_err(|error| format!("native sidebar unavailable: {error}"))?
        };
        register_tooltip_class(hinstance)?;
        let tooltip_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("AtlasNativeTooltip"),
                w!(""),
                WS_POPUP,
                0,
                0,
                10,
                10,
                Some(HWND(parent as *mut c_void)),
                None,
                Some(hinstance),
                Some(raw),
            )
            .map_err(|error| format!("native tooltip unavailable: {error}"))?
        };
        round_top_level_window(tooltip_hwnd, px(8.0, scale.max(0.5)));
        lock(&context.tooltip).hwnd = tooltip_hwnd.0 as isize;
        Ok(Self {
            hwnd,
            sidebar_hwnd,
            context,
        })
    }

    pub fn visible(&self) -> bool {
        lock(&self.context.model).visible
    }

    pub fn show_sidebar(&self) -> bool {
        let model = lock(&self.context.model);
        model.visible && !model.minimal
    }

    pub fn theme(&self) -> ShellTheme {
        lock(&self.context.model).theme
    }

    pub fn background_rgb(&self) -> (u8, u8, u8) {
        let background = lock(&self.context.model).theme.palette().background.0;
        (
            (background & 0xff) as u8,
            ((background >> 8) & 0xff) as u8,
            ((background >> 16) & 0xff) as u8,
        )
    }

    pub fn tab_count(&self) -> usize {
        lock(&self.context.model).tabs.len()
    }

    pub fn set_avatar(&self, bytes: Vec<u8>) {
        let next = if bytes.is_empty() {
            None
        } else {
            match BitmapImage::decode(&bytes) {
                Some(image) => Some(image),
                None => return,
            }
        };
        let changed = {
            let mut model = lock(&self.context.model);
            let changed = model.avatar != next;
            model.avatar = next;
            changed
        };
        if changed {
            self.invalidate();
        }
    }

    pub fn set_notifications(&self, notifications: ShellNotifications) {
        let changed = {
            let mut model = lock(&self.context.model);
            let changed = model.notifications != notifications;
            model.notifications = notifications;
            changed
        };
        if changed {
            self.invalidate();
        }
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, true);
            let _ = InvalidateRect(Some(self.sidebar_hwnd), None, true);
        }
    }

    pub fn new_tab(&self) -> String {
        let path = {
            let mut model = lock(&self.context.model);
            model.new_tab()
        };
        self.invalidate();
        path
    }

    pub fn reset_tabs(&self) {
        {
            let mut model = lock(&self.context.model);
            model.reset_tabs();
        }
        self.invalidate();
    }

    pub fn activate_tab(&self, index: usize) -> Option<String> {
        let path = {
            let mut model = lock(&self.context.model);
            model.activate_tab(index)
        };
        if path.is_some() {
            self.invalidate();
        }
        path
    }

    pub fn close_tab(&self, index: usize) -> Option<String> {
        let path = {
            let mut model = lock(&self.context.model);
            model.close_tab(index)
        };
        self.invalidate();
        path
    }

    pub fn close_active_tab(&self) -> Option<String> {
        let index = lock(&self.context.model).active;
        self.close_tab(index)
    }

    pub fn detach_tab(&self, index: usize) -> Option<(String, Option<String>)> {
        let detached = lock(&self.context.model).detach_tab(index);
        if detached.is_some() {
            self.invalidate();
        }
        detached
    }

    pub fn cycle_tab(&self, step: isize) -> Option<String> {
        let (path, changed) = {
            let mut model = lock(&self.context.model);
            let count = model.tabs.len();
            if count < 2 {
                return None;
            }
            let next = (model.active as isize + step).rem_euclid(count as isize) as usize;
            if next == model.active {
                return None;
            }
            model.active = next;
            (model.tabs[next].path.clone(), true)
        };
        if changed {
            self.invalidate();
        }
        Some(path)
    }

    pub fn move_tab(&self, from: usize, drop_slot: usize) -> bool {
        let moved = {
            let mut model = lock(&self.context.model);
            model.move_tab(from, drop_slot)
        };
        if moved {
            self.invalidate();
        }
        moved
    }

    pub fn create_group_for_tab(&self, tab: usize) -> bool {
        let created = {
            let mut model = lock(&self.context.model);
            model.create_group_for_tab(tab).is_some()
        };
        if created {
            self.invalidate();
        }
        created
    }

    pub fn assign_group(&self, tab: usize, group: Option<usize>) -> bool {
        let assigned = {
            let mut model = lock(&self.context.model);
            model.assign_group(tab, group)
        };
        if assigned {
            self.invalidate();
        }
        assigned
    }

    pub fn toggle_group(&self, group: usize) -> bool {
        let toggled = lock(&self.context.model).toggle_group(group);
        if toggled {
            self.invalidate();
        }
        toggled
    }

    pub fn set_group_color(&self, group: usize, color: usize) -> bool {
        let changed = lock(&self.context.model).set_group_color(group, color);
        if changed {
            self.invalidate();
        }
        changed
    }

    pub fn dissolve_group(&self, group: usize) -> bool {
        let dissolved = lock(&self.context.model).dissolve_group(group);
        if dissolved {
            self.invalidate();
        }
        dissolved
    }

    pub fn update_status(&self, status: ShellStatus) -> bool {
        let mut model = lock(&self.context.model);
        let was_visible = model.visible;
        let was_sidebar = model.visible && !model.minimal;
        model.apply_status(status);
        let visible = model.visible;
        let sidebar = model.visible && !model.minimal;
        let changed = was_visible != visible || was_sidebar != sidebar;
        drop(model);
        unsafe {
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
            let _ = ShowWindow(self.sidebar_hwnd, if sidebar { SW_SHOWNA } else { SW_HIDE });
        }
        self.invalidate();
        changed
    }

    pub fn resize(&self, width_px: i32, height_px: i32, scale: f64) {
        let scale = scale.max(0.5);
        let scale_changed = {
            let mut ui = lock(&self.context.ui);
            let changed = (ui.scale - scale).abs() > 0.001;
            ui.width = width_px.max(1);
            ui.height = height_px.max(1);
            ui.scale = scale;
            changed
        };
        if scale_changed {
            atlas_icons::retain_sizes(&[px(20.0, scale), px(18.0, scale)]);
        }
        let toolbar_height = px(TOOLBAR_HEIGHT_LOGICAL, scale);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                width_px.max(1),
                toolbar_height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = SetWindowPos(
                self.sidebar_hwnd,
                None,
                0,
                toolbar_height,
                px(SIDEBAR_WIDTH_LOGICAL, scale).max(1),
                (height_px - toolbar_height).max(1),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = InvalidateRect(Some(self.hwnd), None, true);
            let _ = InvalidateRect(Some(self.sidebar_hwnd), None, true);
        }
    }

    pub fn open_overflow_menu(&self) -> Option<ShellMenuResult> {
        let (entries, active, active_group) = {
            let model = lock(&self.context.model);
            let active = model.active;
            let active_group = model.tabs.get(active).and_then(|tab| tab.group);
            let mut entries = overflow_menu_entries();
            entries.extend(active_tab_menu_entries(&model));
            (entries, active, active_group)
        };
        let command = unsafe {
            show_custom_menu(self.hwnd, &self.context, ShellAction::OpenOverflow, entries)
        }?;
        match command {
            ID_ACTIVE_NEW_GROUP => Some(ShellMenuResult::CreateGroup { tab: active }),
            ID_ACTIVE_UNGROUP => Some(ShellMenuResult::UngroupTab { tab: active }),
            ID_ACTIVE_CLOSE_TAB => Some(ShellMenuResult::CloseTab(active)),
            ID_ACTIVE_DETACH_TAB => Some(ShellMenuResult::DetachTab(active)),
            ID_ACTIVE_GROUP_MENU => active_group.and_then(|group| self.open_group_menu(group)),
            command if command >= ID_ACTIVE_GROUP_BASE => Some(ShellMenuResult::AssignGroup {
                tab: active,
                group: (command - ID_ACTIVE_GROUP_BASE) as usize,
            }),
            _ => menu_result(command),
        }
    }

    pub fn open_profile_menu(&self) -> Option<ShellMenuResult> {
        let (status, avatar) = {
            let model = lock(&self.context.model);
            (model.status.clone(), model.avatar.clone())
        };
        let mut entries = profile_menu_entries(&status);
        if let Some(MenuEntry::AccountHeader {
            avatar: header_avatar,
            ..
        }) = entries.first_mut()
        {
            *header_avatar = avatar;
        }
        let command = unsafe {
            show_custom_menu(self.hwnd, &self.context, ShellAction::OpenProfile, entries)
        }?;
        if command == ID_LANGUAGE {
            return self.open_language_menu(ShellAction::OpenProfile);
        }
        if command == ID_COPY_USERNAME {
            let username = if status.username.trim().is_empty() {
                status.name.clone()
            } else {
                status.username.clone()
            };
            return Some(ShellMenuResult::CopyText(username));
        }
        if command == ID_LOGOUT {
            return self.open_logout_confirm_menu();
        }
        menu_result(command)
    }

    pub fn open_logout_confirm_menu(&self) -> Option<ShellMenuResult> {
        let entries = vec![
            MenuEntry::Header {
                initials: "!".to_owned(),
                title: "Se déconnecter ?".to_owned(),
                subtitle: "La session actuelle sera fermée.".to_owned(),
                avatar: None,
            },
            MenuEntry::Separator,
            MenuEntry::AccountAction {
                id: ID_CANCEL_LOGOUT,
                title: "Annuler".to_owned(),
                subtitle: "Rester connecté".to_owned(),
                glyph: "\u{E711}",
                danger: false,
                chevron: false,
            },
            MenuEntry::AccountAction {
                id: ID_CONFIRM_LOGOUT,
                title: "Se déconnecter".to_owned(),
                subtitle: "Les données du serveur sont conservées".to_owned(),
                glyph: "\u{E7E8}",
                danger: true,
                chevron: false,
            },
        ];
        let command = unsafe {
            show_custom_menu(self.hwnd, &self.context, ShellAction::OpenProfile, entries)
        }?;
        (command == ID_CONFIRM_LOGOUT).then_some(ShellMenuResult::Logout)
    }

    pub fn open_language_menu(&self, anchor: ShellAction) -> Option<ShellMenuResult> {
        let current = lock(&self.context.model).status.lang.clone();
        let entries = vec![
            MenuEntry::Header {
                initials: "L".to_owned(),
                title: "Langue".to_owned(),
                subtitle: "Choisissez la langue de l’interface".to_owned(),
                avatar: None,
            },
            MenuEntry::Separator,
            MenuEntry::Action {
                id: ID_LANGUAGE_BASE,
                label: if current == "fr" {
                    "✓ Français".to_owned()
                } else {
                    "Français".to_owned()
                },
                icon: None,
            },
            MenuEntry::Action {
                id: ID_LANGUAGE_BASE + 1,
                label: if current == "en" {
                    "✓ English".to_owned()
                } else {
                    "English".to_owned()
                },
                icon: None,
            },
            MenuEntry::Action {
                id: ID_LANGUAGE_BASE + 2,
                label: if current == "ar" {
                    "✓ العربية".to_owned()
                } else {
                    "العربية".to_owned()
                },
                icon: None,
            },
        ];
        let command = unsafe { show_custom_menu(self.hwnd, &self.context, anchor, entries) }?;
        match command {
            ID_LANGUAGE_BASE => Some(ShellMenuResult::SetLanguage("fr".to_owned())),
            id if id == ID_LANGUAGE_BASE + 1 => Some(ShellMenuResult::SetLanguage("en".to_owned())),
            id if id == ID_LANGUAGE_BASE + 2 => Some(ShellMenuResult::SetLanguage("ar".to_owned())),
            _ => None,
        }
    }

    pub fn open_notifications_menu(&self) -> Option<ShellMenuResult> {
        let notifications = lock(&self.context.model).notifications.clone();
        let badge = if !notifications.available {
            "Indisponible".to_owned()
        } else if notifications.total == 0 {
            "À jour".to_owned()
        } else {
            format!(
                "{} alerte{}",
                notifications.total,
                if notifications.total > 1 { "s" } else { "" }
            )
        };
        let mut entries = vec![MenuEntry::NotificationsHeader {
            badge,
            active: notifications.available && notifications.total > 0,
        }];
        let mut hrefs = Vec::with_capacity(notifications.items.len());
        for (index, item) in notifications.items.iter().enumerate() {
            entries.push(MenuEntry::Notification {
                id: ID_NOTIF_BASE + index as u32,
                title: item.title.clone(),
                subtitle: item.subtitle.clone(),
                glyph: item.glyph,
                tone: item.tone,
            });
            hrefs.push(item.href.clone());
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Action {
            id: ID_NOTIF_ALL,
            label: "Voir la boîte d’actions".to_owned(),
            icon: Some("\u{E72A}"),
        });
        let command = unsafe {
            show_custom_menu(
                self.hwnd,
                &self.context,
                ShellAction::OpenNotifications,
                entries,
            )
        }?;
        if command == ID_NOTIF_ALL {
            Some(ShellMenuResult::Navigate("/actions".to_owned()))
        } else if command >= ID_NOTIF_BASE {
            hrefs
                .get((command - ID_NOTIF_BASE) as usize)
                .cloned()
                .flatten()
                .map(ShellMenuResult::Navigate)
        } else {
            None
        }
    }

    pub fn open_tab_menu(&self, tab_index: usize) -> Option<ShellMenuResult> {
        let (tab, groups) = {
            let model = lock(&self.context.model);
            let tab = model.tabs.get(tab_index)?.clone();
            (tab, model.groups.clone())
        };
        let mut entries = vec![MenuEntry::Action {
            id: ID_TAB_NEW_GROUP,
            label: "Nouveau groupe".to_owned(),
            icon: None,
        }];
        for (group, entry) in groups.iter().enumerate() {
            entries.push(MenuEntry::Action {
                id: ID_TAB_GROUP_BASE + group as u32,
                label: if tab.group == Some(group) {
                    format!("✓ {}", entry.name)
                } else {
                    entry.name.clone()
                },
                icon: None,
            });
        }
        if tab.group.is_some() {
            entries.push(MenuEntry::Action {
                id: ID_TAB_UNGROUP,
                label: "Quitter le groupe".to_owned(),
                icon: None,
            });
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Action {
            id: ID_TAB_CLOSE,
            label: "Fermer l’onglet".to_owned(),
            icon: Some("\u{E8BB}"),
        });
        entries.push(MenuEntry::Action {
            id: ID_TAB_DETACH,
            label: "Ouvrir dans une nouvelle fenêtre".to_owned(),
            icon: None,
        });
        let command = unsafe {
            show_custom_menu(
                self.hwnd,
                &self.context,
                ShellAction::OpenTabMenu(tab_index),
                entries,
            )
        }?;
        match command {
            ID_TAB_NEW_GROUP => Some(ShellMenuResult::CreateGroup { tab: tab_index }),
            ID_TAB_UNGROUP => Some(ShellMenuResult::UngroupTab { tab: tab_index }),
            ID_TAB_CLOSE => Some(ShellMenuResult::CloseTab(tab_index)),
            ID_TAB_DETACH => Some(ShellMenuResult::DetachTab(tab_index)),
            command if command >= ID_TAB_GROUP_BASE => Some(ShellMenuResult::AssignGroup {
                tab: tab_index,
                group: (command - ID_TAB_GROUP_BASE) as usize,
            }),
            _ => None,
        }
    }

    pub fn open_group_menu(&self, group_index: usize) -> Option<ShellMenuResult> {
        let group = lock(&self.context.model).groups.get(group_index)?.clone();
        let mut entries = vec![
            MenuEntry::Header {
                initials: "G".to_owned(),
                title: group.name.clone(),
                subtitle: "Groupe d’onglets".to_owned(),
                avatar: None,
            },
            MenuEntry::Separator,
            MenuEntry::Action {
                id: ID_GROUP_TOGGLE,
                label: if group.collapsed {
                    "Déplier le groupe".to_owned()
                } else {
                    "Replier le groupe".to_owned()
                },
                icon: None,
            },
        ];
        for (color_index, label) in ["Bleu", "Violet", "Rose", "Ambre", "Vert", "Rouge"]
            .iter()
            .enumerate()
        {
            entries.push(MenuEntry::Action {
                id: ID_GROUP_COLOR_BASE + color_index as u32,
                label: if group.color == color_index {
                    format!("✓ {label}")
                } else {
                    (*label).to_owned()
                },
                icon: None,
            });
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Action {
            id: ID_GROUP_DISSOLVE,
            label: "Dissoudre le groupe".to_owned(),
            icon: None,
        });
        let command = unsafe {
            show_custom_menu(
                self.hwnd,
                &self.context,
                ShellAction::OpenGroupMenu(group_index),
                entries,
            )
        }?;
        match command {
            ID_GROUP_TOGGLE => Some(ShellMenuResult::ToggleGroup(group_index)),
            ID_GROUP_DISSOLVE => Some(ShellMenuResult::DissolveGroup { group: group_index }),
            command if command >= ID_GROUP_COLOR_BASE => {
                let color = (command - ID_GROUP_COLOR_BASE) as usize;
                (color < GROUP_COLORS.len()).then_some(ShellMenuResult::SetGroupColor {
                    group: group_index,
                    color,
                })
            }
            _ => None,
        }
    }
}

impl Drop for NativeShell {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MenuEntry {
    Header {
        title: String,
        subtitle: String,
        initials: String,
        avatar: Option<BitmapImage>,
    },
    AccountHeader {
        title: String,
        role: String,
        avatar: Option<BitmapImage>,
    },
    NotificationsHeader {
        badge: String,
        active: bool,
    },
    Notification {
        id: u32,
        title: String,
        subtitle: String,
        glyph: &'static str,
        tone: NotificationTone,
    },
    AccountAction {
        id: u32,
        title: String,
        subtitle: String,
        glyph: &'static str,
        danger: bool,
        chevron: bool,
    },
    Action {
        id: u32,
        label: String,
        icon: Option<&'static str>,
    },
    Separator,
}

fn initials_for(name: &str) -> String {
    let initials = name
        .split_whitespace()
        .take(2)
        .filter_map(|part| part.chars().next())
        .flat_map(char::to_uppercase)
        .collect::<String>();
    if initials.is_empty() {
        "A".to_owned()
    } else {
        initials
    }
}

fn role_label(role: &str) -> String {
    match role.to_lowercase().as_str() {
        "owner" => "Propriétaire".to_owned(),
        "admin" => "Admin".to_owned(),
        "secretaire" => "Secrétaire".to_owned(),
        "stock" => "Magasinier".to_owned(),
        _ => "Utilisateur".to_owned(),
    }
}

fn language_label(language: &str) -> &'static str {
    match language.to_lowercase().as_str() {
        "en" => "English",
        "ar" => "العربية",
        _ => "Français",
    }
}

fn overflow_menu_entries() -> Vec<MenuEntry> {
    vec![
        MenuEntry::Action {
            id: ID_NEW_TAB,
            label: "Nouvel onglet".to_owned(),
            icon: Some("\u{E710}"),
        },
        MenuEntry::Action {
            id: ID_RESET_TABS,
            label: "Réinitialiser les onglets".to_owned(),
            icon: Some("\u{E72C}"),
        },
        MenuEntry::Separator,
        MenuEntry::Action {
            id: ID_HOME,
            label: "Accueil (tableau de bord)".to_owned(),
            icon: Some("\u{E80F}"),
        },
        MenuEntry::Action {
            id: ID_ACTIVE_DETACH_TAB,
            label: "Ouvrir l’onglet dans une nouvelle fenêtre".to_owned(),
            icon: None,
        },
        MenuEntry::Separator,
        MenuEntry::Action {
            id: ID_RELOAD,
            label: "Recharger la fenêtre".to_owned(),
            icon: Some("\u{E72C}"),
        },
    ]
}

fn active_tab_menu_entries(model: &ShellModel) -> Vec<MenuEntry> {
    let Some(tab) = model.tabs.get(model.active) else {
        return Vec::new();
    };
    let mut entries = vec![MenuEntry::Separator];
    if model.tabs.len() > 1 {
        entries.push(MenuEntry::Action {
            id: ID_ACTIVE_CLOSE_TAB,
            label: "Fermer l’onglet actif".to_owned(),
            icon: Some("\u{E8BB}"),
        });
    }
    entries.push(MenuEntry::Action {
        id: ID_ACTIVE_DETACH_TAB,
        label: "Ouvrir l’onglet dans une nouvelle fenêtre".to_owned(),
        icon: None,
    });
    if tab.group.is_some() {
        entries.push(MenuEntry::Action {
            id: ID_ACTIVE_GROUP_MENU,
            label: "Gérer le groupe actif…".to_owned(),
            icon: Some("\u{E712}"),
        });
        entries.push(MenuEntry::Action {
            id: ID_ACTIVE_UNGROUP,
            label: "Quitter le groupe".to_owned(),
            icon: None,
        });
    } else {
        entries.push(MenuEntry::Action {
            id: ID_ACTIVE_NEW_GROUP,
            label: "Créer un groupe pour l’onglet actif".to_owned(),
            icon: None,
        });
    }
    for (index, group) in model.groups.iter().enumerate() {
        if Some(index) == tab.group {
            continue;
        }
        entries.push(MenuEntry::Action {
            id: ID_ACTIVE_GROUP_BASE + index as u32,
            label: format!("Déplacer vers {}", group.name),
            icon: None,
        });
    }
    entries
}

fn profile_menu_entries(status: &ShellStatus) -> Vec<MenuEntry> {
    let name = if status.name.trim().is_empty() {
        "Compte Atlas".to_owned()
    } else {
        status.name.clone()
    };
    let role = if status.role.trim().is_empty() {
        "Session Atlas".to_owned()
    } else {
        role_label(&status.role)
    };
    let mut entries = vec![MenuEntry::AccountHeader {
        title: name,
        role,
        avatar: None,
    }];
    if status.path != "/dashboard" {
        entries.push(MenuEntry::AccountAction {
            id: ID_HOME,
            title: "Tableau de bord".to_owned(),
            subtitle: "Ouvrir l’espace de travail".to_owned(),
            glyph: "\u{E80F}",
            danger: false,
            chevron: true,
        });
    }
    entries.extend([
        MenuEntry::AccountAction {
            id: ID_ADD_ACCOUNT,
            title: "Ajouter un compte".to_owned(),
            subtitle: "Se connecter avec un autre compte".to_owned(),
            glyph: "\u{E710}",
            danger: false,
            chevron: true,
        },
        MenuEntry::Separator,
        MenuEntry::AccountAction {
            id: ID_LANGUAGE,
            title: "Langue".to_owned(),
            subtitle: language_label(&status.lang).to_owned(),
            glyph: "\u{E774}",
            danger: false,
            chevron: true,
        },
        MenuEntry::AccountAction {
            id: ID_COPY_USERNAME,
            title: "Copier mon identifiant".to_owned(),
            subtitle: "Identifiant du compte actuel".to_owned(),
            glyph: "\u{E8C8}",
            danger: false,
            chevron: false,
        },
        MenuEntry::AccountAction {
            id: ID_COOKIE_PREFS,
            title: "Préférences cookies".to_owned(),
            subtitle: "Gérer mes choix".to_owned(),
            glyph: "\u{E72E}",
            danger: false,
            chevron: true,
        },
        MenuEntry::Separator,
        MenuEntry::AccountAction {
            id: ID_LOGOUT,
            title: "Déconnexion".to_owned(),
            subtitle: "Terminer la session".to_owned(),
            glyph: "\u{E7E8}",
            danger: true,
            chevron: false,
        },
    ]);
    entries
}

fn menu_result(command: u32) -> Option<ShellMenuResult> {
    match command {
        ID_NEW_TAB => Some(ShellMenuResult::NewTab),
        ID_RESET_TABS => Some(ShellMenuResult::ResetTabs),
        ID_HOME => Some(ShellMenuResult::Navigate("/dashboard".to_owned())),
        ID_SETTINGS => Some(ShellMenuResult::Navigate(SETTINGS_ROUTE.to_owned())),
        ID_RELOAD => Some(ShellMenuResult::Reload),
        ID_LOGOUT => Some(ShellMenuResult::Logout),
        ID_ADD_ACCOUNT => Some(ShellMenuResult::Logout),
        ID_COOKIE_PREFS => Some(ShellMenuResult::OpenCookiePreferences),
        _ => None,
    }
}

struct MenuContext {
    entries: Vec<MenuEntry>,
    palette: Palette,
    scale: f64,
    width: i32,
    height: i32,
    item_rects: Vec<RECT>,
    selected: Option<usize>,
    hovered: Option<usize>,
    keyboard_focus: bool,
    result: Option<u32>,
    closed: bool,
}

impl MenuContext {
    fn new(entries: Vec<MenuEntry>, palette: Palette, scale: f64) -> Self {
        let width = px(
            if entries
                .iter()
                .any(|entry| matches!(entry, MenuEntry::NotificationsHeader { .. }))
            {
                NOTIFICATIONS_MENU_WIDTH_LOGICAL
            } else if entries.iter().any(|entry| {
                matches!(
                    entry,
                    MenuEntry::AccountHeader { .. } | MenuEntry::AccountAction { .. }
                )
            }) {
                ACCOUNT_MENU_WIDTH_LOGICAL
            } else {
                MENU_WIDTH_LOGICAL
            },
            scale,
        );
        let (item_rects, height) = layout_menu_items(&entries, width, scale);
        let selected = entries.iter().position(entry_is_actionable);
        Self {
            entries,
            palette,
            scale,
            width,
            height,
            item_rects,
            selected,
            hovered: None,
            keyboard_focus: false,
            result: None,
            closed: false,
        }
    }

    fn action_at(&self, x: i32, y: i32) -> Option<usize> {
        self.item_rects
            .iter()
            .enumerate()
            .find_map(|(index, rect)| {
                (entry_is_actionable(&self.entries[index])
                    && x >= rect.left
                    && x < rect.right
                    && y >= rect.top
                    && y < rect.bottom)
                    .then_some(index)
            })
    }

    fn move_selection(&mut self, delta: i32) {
        let count = self.entries.len() as i32;
        if count == 0 {
            return;
        }
        let mut index = self.selected.unwrap_or(0) as i32;
        for _ in 0..count {
            index = (index + delta).rem_euclid(count);
            if entry_is_actionable(&self.entries[index as usize]) {
                self.selected = Some(index as usize);
                self.keyboard_focus = true;
                self.hovered = None;
                return;
            }
        }
    }

    fn choose_selected(&mut self) {
        if let Some(
            MenuEntry::Action { id, .. }
            | MenuEntry::Notification { id, .. }
            | MenuEntry::AccountAction { id, .. },
        ) = self.selected.and_then(|index| self.entries.get(index))
        {
            self.result = Some(*id);
            self.closed = true;
        }
    }
}

fn entry_is_actionable(entry: &MenuEntry) -> bool {
    matches!(
        entry,
        MenuEntry::Action { .. } | MenuEntry::Notification { .. } | MenuEntry::AccountAction { .. }
    )
}

fn layout_menu_items(entries: &[MenuEntry], width: i32, scale: f64) -> (Vec<RECT>, i32) {
    let pad = px(6.0, scale);
    let left = px(6.0, scale);
    let right = (width - px(6.0, scale)).max(left + 1);
    let mut y = pad;
    let mut rects = Vec::with_capacity(entries.len());
    for entry in entries {
        let height = match entry {
            MenuEntry::Header { .. } => px(62.0, scale),
            MenuEntry::AccountHeader { .. } => px(82.0, scale),
            MenuEntry::NotificationsHeader { .. } => px(54.0, scale),
            MenuEntry::Notification { .. } => px(58.0, scale),
            MenuEntry::AccountAction { .. } => px(52.0, scale),
            MenuEntry::Action { .. } => px(34.0, scale),
            MenuEntry::Separator => px(9.0, scale),
        };
        rects.push(RECT {
            left,
            top: y,
            right,
            bottom: y + height,
        });
        y += height;
    }
    (rects, y + pad)
}

fn anchor_matches(open: &ShellAction, hit: &ShellAction) -> bool {
    if open == hit {
        return true;
    }
    match (open, hit) {
        (ShellAction::OpenTabMenu(tab), ShellAction::ActivateTab(index))
        | (ShellAction::OpenTabMenu(tab), ShellAction::CloseTab(index)) => tab == index,
        (ShellAction::OpenGroupMenu(group), ShellAction::ToggleGroup(index)) => group == index,
        (ShellAction::OpenNotifications, ShellAction::Notifications) => true,
        _ => false,
    }
}

unsafe fn show_custom_menu(
    owner: HWND,
    owner_context: &ToolbarContext,
    open_action: ShellAction,
    entries: Vec<MenuEntry>,
) -> Option<u32> {
    unsafe {
        let left_aligned = matches!(
            open_action,
            ShellAction::OpenTabMenu(_) | ShellAction::OpenGroupMenu(_)
        );
        let (palette, scale, anchor) = {
            let palette = lock(&owner_context.model).theme.palette();
            let ui = lock(&owner_context.ui);
            (
                palette,
                ui.scale,
                ui.hits
                    .iter()
                    .rev()
                    .find(|hit| anchor_matches(&open_action, &hit.action))
                    .map(|hit| hit.rect),
            )
        };
        let mut menu = Box::new(MenuContext::new(entries, palette, scale));
        let menu_ptr = (&mut *menu) as *mut MenuContext;
        let width = (*menu_ptr).width;
        let height = (*menu_ptr).height;
        let mut point = POINT { x: 0, y: 0 };
        if let Some(rect) = anchor {
            point.x = if left_aligned { rect.left } else { rect.right };
            point.y = rect.bottom + px(4.0, scale);
        } else {
            let _ = GetCursorPos(&mut point);
        }
        let _ = ClientToScreen(owner, &mut point);
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(width);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(height);
        let raw_x = if left_aligned {
            point.x
        } else {
            point.x - width
        };
        let x = raw_x.clamp(vx, (vx + vw - width).max(vx));
        let mut y = point.y;
        if y + height > vy + vh {
            y = (point.y - height - px(48.0, scale)).max(vy);
        }
        y = y.clamp(vy, (vy + vh - height).max(vy));
        let hinstance = HINSTANCE(GetModuleHandleW(None).ok()?.0);
        register_menu_class(hinstance).ok()?;
        let _ = SetForegroundWindow(owner);
        let raw = menu_ptr.cast::<c_void>();
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("AtlasNativeShellMenu"),
            w!(""),
            WS_POPUP,
            x,
            y,
            width,
            height,
            Some(owner),
            None,
            Some(hinstance),
            Some(raw),
        )
        .ok()?;
        let radius = px(MENU_RADIUS_LOGICAL, scale);
        round_top_level_window(hwnd, radius);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetFocus(Some(hwnd));
        let _ = SetCapture(hwnd);
        let _ = UpdateWindow(hwnd);
        let mut message = MSG::default();
        while !(*menu_ptr).closed {
            let got = GetMessageW(&mut message, None, 0, 0);
            if got.0 <= 0 {
                (*menu_ptr).closed = true;
                break;
            }
            let _ = TranslateMessage(&message);
            let _ = DispatchMessageW(&message);
        }
        let _ = ReleaseCapture();
        let _ = DestroyWindow(hwnd);
        let _ = SetFocus(Some(owner));
        (*menu_ptr).result
    }
}

#[cfg(test)]
fn nav_glyph(path: &str) -> &'static str {
    let path = path.split('?').next().unwrap_or(path).trim_end_matches('/');
    match path {
        "" | "/" | "/dashboard" => "\u{E80F}",
        "/products" | "/stock" | "/inventory" | "/inventory-ops" => "\u{E7B8}",
        "/invoices" | "/quotes" | "/receipts" | "/reimbursements" | "/bills" | "/reports"
        | "/balance" | "/cash-shifts" => "\u{E8A5}",
        "/clients" => "\u{E77B}",
        "/vendors" | "/suppliers" | "/employees" | "/payroll" => "\u{E716}",
        "/attendance" => "\u{E823}",
        "/sales" | "/quick-sale" | "/orders" => "\u{E7BF}",
        "/settings" => "\u{E713}",
        _ => "\u{E8A5}",
    }
}

fn nav_path_active(current: &str, item: &str) -> bool {
    let current = current
        .split('?')
        .next()
        .unwrap_or(current)
        .trim_end_matches('/');
    let item = item.split('?').next().unwrap_or(item).trim_end_matches('/');
    if item.is_empty() || item == "/dashboard" {
        current.is_empty() || current == "/" || current == "/dashboard"
    } else {
        current == item || current.starts_with(&format!("{item}/"))
    }
}

fn default_nav_items() -> Vec<ShellNavItem> {
    [
        ("/dashboard", "Tableau de bord"),
        ("/products", "Produits"),
        ("/invoices", "Factures"),
        ("/clients", "Clients"),
        ("/quotes", "Devis"),
        ("/sales", "Ventes"),
        ("/employees", "Employés"),
        ("/attendance", "Présence"),
        ("/reports", "Rapports"),
        ("/settings", "Paramètres"),
    ]
    .into_iter()
    .filter(|(path, _)| *path != "/settings")
    .map(|(path, label)| ShellNavItem {
        path: path.to_owned(),
        label: label.to_owned(),
    })
    .collect()
}

fn tooltip_label(context: &ToolbarContext, id: u32) -> Option<String> {
    if (HIT_SIDEBAR_BASE..HIT_SIDEBAR_BASE + 1000).contains(&id) {
        let index = (id - HIT_SIDEBAR_BASE) as usize;
        let model = lock(&context.model);
        let mut nav = if model.status.nav.is_empty() {
            default_nav_items()
        } else {
            model.status.nav.clone()
        };
        nav.retain(|item| !item.path.starts_with("/settings"));
        return nav.get(index).map(|item| item.label.clone());
    }
    if (7000..8000).contains(&id) {
        let index = (id - 7000) as usize;
        return lock(&context.model)
            .status
            .actions
            .get(index)
            .map(|action| action.label.clone());
    }
    if (HIT_CLOSE_BASE..HIT_CLOSE_BASE + 1000).contains(&id) {
        return Some("Fermer l’onglet".to_owned());
    }
    if (HIT_TAB_BASE..1000).contains(&id) {
        let index = (id - HIT_TAB_BASE) as usize;
        return lock(&context.model)
            .tabs
            .get(index)
            .map(|tab| tab.title.clone());
    }
    let label = match id {
        HIT_NEW_TAB => "Nouvel onglet",
        HIT_BACK => "Retour",
        HIT_FORWARD => "Avancer",
        HIT_HOME => "Tableau de bord",
        HIT_SEARCH => "Rechercher",
        HIT_NOTIFICATIONS => "Notifications",
        HIT_THEME => "Changer de thème",
        HIT_RELOAD => "Recharger",
        HIT_OVERFLOW => "Plus d’options",
        HIT_PROFILE => "Compte Atlas",
        HIT_LOGIN_LANGUAGE => "Langue",
        HIT_MINIMIZE_WINDOW => "Réduire",
        HIT_MAXIMIZE_WINDOW => "Agrandir",
        HIT_CLOSE_WINDOW => "Fermer",
        HIT_SETTINGS => "Paramètres",
        _ => return None,
    };
    Some(label.to_owned())
}

unsafe fn hide_tooltip(context: &ToolbarContext) {
    let mut tooltip = lock(&context.tooltip);
    tooltip.pending = None;
    tooltip.shown = None;
    let hwnd = tooltip.hwnd;
    let source_hwnd = tooltip.source_hwnd;
    drop(tooltip);
    if source_hwnd != 0 {
        unsafe {
            let _ = KillTimer(Some(HWND(source_hwnd as *mut c_void)), TOOLTIP_TIMER_ID);
        }
    }
    if hwnd != 0 {
        unsafe {
            let _ = ShowWindow(HWND(hwnd as *mut c_void), SW_HIDE);
        }
    }
}

unsafe fn update_tooltip(context: &ToolbarContext, source_hwnd: HWND, hovered_id: Option<u32>) {
    let changed = {
        let mut tooltip = lock(&context.tooltip);
        let visible = tooltip.hwnd != 0
            && unsafe { IsWindowVisible(HWND(tooltip.hwnd as *mut c_void)) }.as_bool();
        if tooltip.pending == hovered_id && (hovered_id.is_none() || visible) {
            false
        } else {
            tooltip.pending = hovered_id;
            tooltip.shown = None;
            if hovered_id.is_some() {
                tooltip.source_hwnd = source_hwnd.0 as isize;
            }
            true
        }
    };
    if !changed {
        return;
    }
    unsafe {
        if hovered_id.is_some() {
            let _ = ShowWindow(HWND(lock(&context.tooltip).hwnd as *mut c_void), SW_HIDE);
            let _ = SetTimer(Some(source_hwnd), TOOLTIP_TIMER_ID, 520, None);
        } else {
            hide_tooltip(context);
        }
    }
}

unsafe fn show_pending_tooltip(context: &ToolbarContext) {
    let pending = {
        let tooltip = lock(&context.tooltip);
        let Some(pending) = tooltip.pending else {
            return;
        };
        if tooltip.hwnd == 0
            || (tooltip.shown == Some(pending)
                && unsafe { IsWindowVisible(HWND(tooltip.hwnd as *mut c_void)) }.as_bool())
        {
            return;
        }
        pending
    };
    let (hovered, sidebar_hovered, scale) = {
        let ui = lock(&context.ui);
        (ui.hovered, ui.sidebar_hovered, ui.scale)
    };
    if hovered != Some(pending) && sidebar_hovered != Some(pending) {
        return;
    }
    let Some(label) = tooltip_label(context, pending) else {
        return;
    };
    let theme = lock(&context.model).theme;
    let hwnd = {
        let mut tooltip = lock(&context.tooltip);
        tooltip.shown = Some(pending);
        tooltip.label = label.clone();
        tooltip.scale = scale;
        tooltip.theme = theme;
        tooltip.hwnd
    };
    let source_hwnd = lock(&context.tooltip).source_hwnd;
    if source_hwnd != 0 {
        unsafe {
            let _ = KillTimer(Some(HWND(source_hwnd as *mut c_void)), TOOLTIP_TIMER_ID);
        }
    }
    let width = px((label.chars().count() as f64 * 6.8 + 24.0).max(44.0), scale);
    let height = px(28.0, scale);
    let mut cursor = POINT::default();
    let _ = unsafe { GetCursorPos(&mut cursor) };
    let mut left = cursor.x + px(10.0, scale);
    let mut top = cursor.y + px(18.0, scale);
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if left + width > vx + vw - 4 {
        left = (vx + vw - width - 4).max(vx);
    }
    if top + height > vy + vh - 4 {
        top = (cursor.y - height - 8).max(vy);
    }
    unsafe {
        let _ = SetWindowPos(
            HWND(hwnd as *mut c_void),
            None,
            left,
            top,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        let _ = ShowWindow(HWND(hwnd as *mut c_void), SW_SHOWNOACTIVATE);
        let _ = InvalidateRect(Some(HWND(hwnd as *mut c_void)), None, true);
    }
}

unsafe fn paint_tooltip(hwnd: HWND, context: &ToolbarContext) {
    unsafe {
        let mut paint_struct = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut paint_struct);
        let mut rect = RECT::default();
        if GetClientRect(hwnd, &mut rect).is_err() || rect.right <= 0 || rect.bottom <= 0 {
            let _ = EndPaint(hwnd, &paint_struct);
            return;
        }
        let (label, scale, theme) = {
            let tooltip = lock(&context.tooltip);
            (tooltip.label.clone(), tooltip.scale.max(0.5), tooltip.theme)
        };
        let palette = theme.palette();
        let fonts = Fonts::new(scale);
        // Draw the opaque tooltip directly on the window DC with ClearType.
        // DWM rounds the top-level popup corners with anti-aliasing; the old
        // off-screen GDI bitmap path made 1px text look jagged/striped.
        fill(hdc, 0, 0, rect.right, rect.bottom, palette.ink);
        text(
            hdc,
            &label,
            &rect,
            fonts.overlay,
            palette.paper,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        fonts.delete();
        let _ = EndPaint(hwnd, &paint_struct);
    }
}

unsafe extern "system" fn tooltip_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX) as *const ToolbarContext;
        if raw.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let context = &*raw;
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint_tooltip(hwnd, context);
                LRESULT(0)
            }
            WM_MOUSEACTIVATE_MSG => LRESULT(3), // MA_NOACTIVATE
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn register_tooltip_class(hinstance: HINSTANCE) -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    let result = REGISTERED.get_or_init(|| {
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(tooltip_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: w!("AtlasNativeTooltip"),
            hIconSm: Default::default(),
        };
        let atom = unsafe { RegisterClassExW(&class) };
        if atom == 0 {
            Err("native tooltip window class registration failed".to_owned())
        } else {
            Ok(())
        }
    });
    result.clone()
}

fn sidebar_hit_test(context: &ToolbarContext, x: i32, y: i32) -> Option<HitRegion> {
    lock(&context.ui)
        .sidebar_hits
        .iter()
        .rev()
        .find(|hit| {
            x >= hit.rect.left && x < hit.rect.right && y >= hit.rect.top && y < hit.rect.bottom
        })
        .cloned()
}

unsafe fn paint_sidebar(hwnd: HWND, context: &ToolbarContext) {
    unsafe {
        let mut paint_struct = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut paint_struct);
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client).is_err() || client.right <= 0 || client.bottom <= 0 {
            let _ = EndPaint(hwnd, &paint_struct);
            return;
        }
        let width = client.right;
        let height = client.bottom;
        let (theme, current, nav) = {
            let model = lock(&context.model);
            (
                model.theme,
                model.status.path.clone(),
                model.status.nav.clone(),
            )
        };
        let mut nav = if nav.is_empty() {
            default_nav_items()
        } else {
            nav
        };
        nav.retain(|item| !item.path.starts_with("/settings"));
        let (scale, hovered) = {
            let ui = lock(&context.ui);
            (ui.scale, ui.sidebar_hovered)
        };
        let palette = theme.palette();
        let fonts = Fonts::new(scale);
        let memory = CreateCompatibleDC(Some(hdc));
        let bitmap = CreateCompatibleBitmap(hdc, width, height);
        let old_bitmap = SelectObject(memory, HGDIOBJ(bitmap.0));
        fill(memory, 0, 0, width, height, palette.paper);
        fill(
            memory,
            (width - px(1.0, scale).max(1)).max(0),
            0,
            width,
            height,
            palette.line,
        );
        let button = px(40.0, scale);
        let gap = px(2.0, scale);
        let left = ((width - button) / 2).max(0);
        let mut top = px(8.0, scale);
        let mut hits = Vec::new();
        for (index, item) in nav.iter().enumerate() {
            if top + button > height - px(4.0, scale) {
                break;
            }
            let id = HIT_SIDEBAR_BASE + index as u32;
            let rect = RECT {
                left,
                top,
                right: left + button,
                bottom: top + button,
            };
            let active = nav_path_active(&current, &item.path);
            let hot = hovered == Some(id);
            if active {
                rounded_fill(memory, &rect, px(10.0, scale), palette.hover);
                rounded_stroke(
                    memory,
                    &rect,
                    px(10.0, scale),
                    palette.line,
                    px(1.0, scale).max(1),
                );
                fill(
                    memory,
                    px(2.0, scale),
                    rect.top + px(9.0, scale),
                    px(4.0, scale).max(px(2.0, scale) + 1),
                    rect.bottom - px(9.0, scale),
                    palette.brand,
                );
            } else if hot {
                rounded_fill(memory, &rect, px(10.0, scale), palette.hover);
            }
            let icon_color = if active {
                palette.brand
            } else if hot {
                palette.ink
            } else {
                palette.muted
            };
            atlas_icons::draw_icon(
                memory,
                atlas_icons::sidebar_icon(&item.path),
                &rect,
                colorref_to_rgb(icon_color),
                px(20.0, scale),
            );
            hits.push(HitRegion {
                id,
                rect,
                action: ShellAction::Navigate(if item.path == "/settings" {
                    SETTINGS_ROUTE.to_owned()
                } else {
                    item.path.clone()
                }),
            });
            top += button + gap;
        }
        fonts.delete();
        let _ = BitBlt(hdc, 0, 0, width, height, Some(memory), 0, 0, SRCCOPY);
        let _ = SelectObject(memory, old_bitmap);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        let _ = EndPaint(hwnd, &paint_struct);
        lock(&context.ui).sidebar_hits = hits;
    }
}

unsafe extern "system" fn sidebar_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX) as *const ToolbarContext;
        if raw.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let context = &*raw;
        match msg {
            WM_DPICHANGED_AFTERPARENT_MSG => {
                // Tao delivers ScaleFactorChanged for the top-level window and
                // native.rs resyncs both child rects + the WebView. Invalidate
                // immediately so the first frame at the new DPI is crisp.
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint_sidebar(hwnd, context);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse_position(lparam);
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut track);
                let hovered = sidebar_hit_test(context, x, y).map(|hit| hit.id);
                let changed = {
                    let mut ui = lock(&context.ui);
                    let changed = ui.sidebar_hovered != hovered;
                    ui.sidebar_hovered = hovered;
                    changed
                };
                update_tooltip(context, hwnd, hovered);
                if changed {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE_MSG => {
                let changed = {
                    let mut ui = lock(&context.ui);
                    let changed = ui.sidebar_hovered.is_some();
                    ui.sidebar_hovered = None;
                    changed
                };
                if changed {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                hide_tooltip(context);
                LRESULT(0)
            }
            WM_TIMER_MSG => {
                show_pending_tooltip(context);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = mouse_position(lparam);
                hide_tooltip(context);
                if let Some(hit) = sidebar_hit_test(context, x, y) {
                    let _ = context.events.send(ShellEvent::Action(hit.action));
                    let _ = context.wake.send_event(());
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX, 0);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn register_sidebar_class(hinstance: HINSTANCE) -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    let result = REGISTERED.get_or_init(|| {
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(sidebar_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: w!("AtlasNativeSidebar"),
            hIconSm: Default::default(),
        };
        let atom = unsafe { RegisterClassExW(&class) };
        if atom == 0 {
            Err("native sidebar window class registration failed".to_owned())
        } else {
            Ok(())
        }
    });
    result.clone()
}

fn register_menu_class(hinstance: HINSTANCE) -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    let result = REGISTERED.get_or_init(|| {
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(menu_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: w!("AtlasNativeShellMenu"),
            hIconSm: Default::default(),
        };
        let atom = unsafe { RegisterClassExW(&class) };
        if atom == 0 {
            Err("native menu window class registration failed".to_owned())
        } else {
            Ok(())
        }
    });
    result.clone()
}

unsafe extern "system" fn menu_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX) as *mut MenuContext;
        if raw.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let context = &mut *raw;
        if menu_should_dismiss(msg, wparam.0) {
            context.closed = true;
            return LRESULT(0);
        }
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint_menu(hwnd, context);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse_position(lparam);
                let index = context.action_at(x, y);
                if context.hovered != index || context.keyboard_focus {
                    context.hovered = index;
                    context.keyboard_focus = false;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = mouse_position(lparam);
                if let Some(index) = context.action_at(x, y) {
                    match &context.entries[index] {
                        MenuEntry::Action { id, .. }
                        | MenuEntry::Notification { id, .. }
                        | MenuEntry::AccountAction { id, .. } => {
                            context.result = Some(*id);
                        }
                        _ => {}
                    }
                }
                context.closed = true;
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let key = wparam.0 as u16;
                if key == VK_ESCAPE.0 {
                    context.closed = true;
                } else if key == VK_DOWN.0 {
                    context.move_selection(1);
                } else if key == VK_UP.0 {
                    context.move_selection(-1);
                } else if key == VK_RETURN.0 || key == VK_SPACE.0 {
                    context.choose_selected();
                } else if key == VK_TAB.0 {
                    let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                    context.move_selection(if shift { -1 } else { 1 });
                } else if key == VK_LEFT.0 {
                    context.move_selection(-1);
                } else if key == VK_RIGHT.0 {
                    context.move_selection(1);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_GETDLGCODE => LRESULT((DLGC_WANTALLKEYS | DLGC_WANTARROWS | DLGC_WANTTAB) as isize),
            WM_NCDESTROY => {
                let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX, 0);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn notification_tone_colors(tone: NotificationTone, palette: Palette) -> (COLORREF, COLORREF) {
    let dark = palette.paper == color(24, 24, 27);
    match (tone, dark) {
        (NotificationTone::Warning, false) => (color(254, 243, 199), color(180, 83, 9)),
        (NotificationTone::Warning, true) => (color(66, 49, 25), color(251, 191, 36)),
        (NotificationTone::Danger, false) => (color(254, 226, 226), color(185, 28, 28)),
        (NotificationTone::Danger, true) => (color(63, 30, 30), color(248, 113, 113)),
        (NotificationTone::Neutral, false) => (color(226, 232, 240), color(71, 85, 105)),
        (NotificationTone::Neutral, true) => (color(39, 39, 42), color(161, 161, 170)),
    }
}

fn menu_should_dismiss(msg: u32, wparam: usize) -> bool {
    // Windows delivers transient focus/capture messages while the popup is
    // being created, so those must not close it. App deactivation is the
    // reliable top-level lifecycle signal.
    msg == WM_ACTIVATEAPP && wparam == 0
}

#[cfg(test)]
fn danger_color(palette: Palette) -> COLORREF {
    if palette.paper == color(24, 24, 27) {
        color(248, 113, 113)
    } else {
        color(185, 28, 28)
    }
}

fn semantic_tint(kind: u8, palette: Palette) -> (COLORREF, COLORREF) {
    let dark = palette.paper == color(24, 24, 27);
    match (kind, dark) {
        (0, false) => (color(219, 234, 254), color(37, 99, 235)),
        (0, true) => (color(30, 58, 138), color(147, 197, 253)),
        (1, false) => (color(209, 250, 229), color(5, 150, 105)),
        (1, true) => (color(6, 78, 59), color(110, 231, 183)),
        (2, false) => (color(237, 233, 254), color(124, 58, 237)),
        (2, true) => (color(46, 16, 101), color(196, 181, 253)),
        (3, false) => (color(254, 243, 199), color(180, 83, 9)),
        (3, true) => (color(69, 26, 3), color(252, 211, 77)),
        (_, false) => (color(254, 226, 226), color(185, 28, 28)),
        (_, true) => (color(63, 30, 30), color(248, 113, 113)),
    }
}

fn account_action_tint(glyph: &str, danger: bool, palette: Palette) -> (COLORREF, COLORREF) {
    if danger {
        return semantic_tint(4, palette);
    }
    let kind = match glyph {
        "\u{E710}" => 1,
        "\u{E774}" | "\u{E72E}" => 2,
        "\u{E8C8}" => 3,
        _ => 0,
    };
    semantic_tint(kind, palette)
}

unsafe fn paint_menu(hwnd: HWND, context: &MenuContext) {
    unsafe {
        let mut paint_struct = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut paint_struct);
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client).is_err() || client.right <= 0 || client.bottom <= 0 {
            let _ = EndPaint(hwnd, &paint_struct);
            return;
        }
        let width = client.right;
        let height = client.bottom;
        let memory = CreateCompatibleDC(Some(hdc));
        let bitmap = CreateCompatibleBitmap(hdc, width, height);
        let old_bitmap = SelectObject(memory, HGDIOBJ(bitmap.0));
        let fonts = Fonts::new(context.scale);
        let palette = context.palette;
        let scale = context.scale;
        fill(memory, 0, 0, width, height, palette.paper);
        let border = RECT {
            left: 0,
            top: 0,
            right: width - 1,
            bottom: height - 1,
        };
        rounded_stroke(
            memory,
            &border,
            px(MENU_RADIUS_LOGICAL, scale),
            palette.line,
            px(1.0, scale).max(1),
        );
        for (index, entry) in context.entries.iter().enumerate() {
            let rect = context.item_rects[index];
            match entry {
                MenuEntry::AccountHeader {
                    title,
                    role,
                    avatar: header_avatar,
                } => {
                    let avatar = px(42.0, scale);
                    let avatar_rect = RECT {
                        left: rect.left + px(12.0, scale),
                        top: rect.top + (rect.bottom - rect.top - avatar) / 2,
                        right: rect.left + px(12.0, scale) + avatar,
                        bottom: rect.top + (rect.bottom - rect.top - avatar) / 2 + avatar,
                    };
                    let (avatar_backdrop, avatar_accent) = semantic_tint(0, palette);
                    if let Some(avatar_image) = header_avatar {
                        let saved = SaveDC(memory);
                        if saved != 0 {
                            let region = CreateRoundRectRgn(
                                avatar_rect.left,
                                avatar_rect.top,
                                avatar_rect.right + 1,
                                avatar_rect.bottom + 1,
                                avatar,
                                avatar,
                            );
                            let _ = SelectClipRgn(memory, Some(region));
                            stretch_bitmap(memory, &avatar_rect, avatar_image, avatar_backdrop);
                            let _ = RestoreDC(memory, saved);
                            let _ = DeleteObject(HGDIOBJ(region.0));
                        } else {
                            stretch_bitmap(memory, &avatar_rect, avatar_image, avatar_backdrop);
                        }
                        rounded_stroke(
                            memory,
                            &avatar_rect,
                            avatar / 2,
                            palette.line,
                            px(1.0, scale).max(1),
                        );
                    } else {
                        rounded_fill(memory, &avatar_rect, avatar / 2, avatar_backdrop);
                        rounded_stroke(
                            memory,
                            &avatar_rect,
                            avatar / 2,
                            palette.line,
                            px(1.0, scale).max(1),
                        );
                        text(
                            memory,
                            &initials_for(title),
                            &avatar_rect,
                            fonts.semibold,
                            avatar_accent,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                    let content_left = avatar_rect.right + px(12.0, scale);
                    let hello_rect = RECT {
                        left: content_left,
                        top: rect.top + px(8.0, scale),
                        right: rect.right - px(12.0, scale),
                        bottom: rect.top + px(26.0, scale),
                    };
                    text(
                        memory,
                        "Bonjour",
                        &hello_rect,
                        fonts.caption,
                        palette.muted,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    let name_rect = RECT {
                        left: content_left,
                        top: rect.top + px(23.0, scale),
                        right: rect.right - px(12.0, scale),
                        bottom: rect.top + px(48.0, scale),
                    };
                    text(
                        memory,
                        title,
                        &name_rect,
                        fonts.semibold,
                        palette.ink,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    let role_width = text_width(memory, role, fonts.caption) + px(20.0, scale);
                    let role_rect = RECT {
                        left: content_left,
                        top: rect.top + px(49.0, scale),
                        right: content_left + role_width,
                        bottom: rect.top + px(71.0, scale),
                    };
                    rounded_fill(memory, &role_rect, px(10.0, scale), avatar_backdrop);
                    text(
                        memory,
                        role,
                        &role_rect,
                        fonts.caption,
                        avatar_accent,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
                MenuEntry::NotificationsHeader { badge, active } => {
                    let badge_width = text_width(memory, badge, fonts.caption) + px(18.0, scale);
                    let badge_rect = RECT {
                        left: (rect.right - px(12.0, scale) - badge_width)
                            .max(rect.left + px(100.0, scale)),
                        top: rect.top + (rect.bottom - rect.top - px(24.0, scale)) / 2,
                        right: rect.right - px(12.0, scale),
                        bottom: rect.top
                            + (rect.bottom - rect.top - px(24.0, scale)) / 2
                            + px(24.0, scale),
                    };
                    let (badge_background, badge_foreground) = if *active {
                        notification_tone_colors(NotificationTone::Warning, palette)
                    } else {
                        (palette.hover, palette.muted)
                    };
                    let title_rect = RECT {
                        left: rect.left + px(12.0, scale),
                        top: rect.top,
                        right: badge_rect.left - px(8.0, scale),
                        bottom: rect.bottom,
                    };
                    text(
                        memory,
                        "Notifications",
                        &title_rect,
                        fonts.semibold,
                        palette.ink,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    rounded_fill(memory, &badge_rect, px(10.0, scale), badge_background);
                    text(
                        memory,
                        badge,
                        &badge_rect,
                        fonts.caption,
                        badge_foreground,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
                MenuEntry::Notification {
                    title,
                    subtitle,
                    glyph,
                    tone,
                    ..
                } => {
                    let active = (context.keyboard_focus && context.selected == Some(index))
                        || context.hovered == Some(index);
                    let inset = RECT {
                        left: rect.left + px(1.0, scale),
                        top: rect.top + px(1.0, scale),
                        right: rect.right - px(1.0, scale),
                        bottom: rect.bottom - px(1.0, scale),
                    };
                    if active {
                        rounded_fill(memory, &inset, px(8.0, scale), palette.hover);
                    }
                    let icon_size = px(34.0, scale);
                    let icon_rect = RECT {
                        left: rect.left + px(12.0, scale),
                        top: rect.top + (rect.bottom - rect.top - icon_size) / 2,
                        right: rect.left + px(12.0, scale) + icon_size,
                        bottom: rect.top + (rect.bottom - rect.top - icon_size) / 2 + icon_size,
                    };
                    let (icon_background, icon_foreground) =
                        notification_tone_colors(*tone, palette);
                    rounded_fill(memory, &icon_rect, px(9.0, scale), icon_background);
                    text(
                        memory,
                        glyph,
                        &icon_rect,
                        fonts.icons,
                        icon_foreground,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    let content_left = icon_rect.right + px(12.0, scale);
                    let title_rect = RECT {
                        left: content_left,
                        top: rect.top + px(8.0, scale),
                        right: rect.right - px(32.0, scale),
                        bottom: rect.top + px(31.0, scale),
                    };
                    text(
                        memory,
                        title,
                        &title_rect,
                        fonts.semibold,
                        palette.ink,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    let subtitle_rect = RECT {
                        left: content_left,
                        top: rect.top + px(29.0, scale),
                        right: rect.right - px(32.0, scale),
                        bottom: rect.bottom - px(7.0, scale),
                    };
                    text(
                        memory,
                        subtitle,
                        &subtitle_rect,
                        fonts.caption,
                        palette.muted,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    let chevron_rect = RECT {
                        left: rect.right - px(30.0, scale),
                        top: rect.top,
                        right: rect.right - px(8.0, scale),
                        bottom: rect.bottom,
                    };
                    text(
                        memory,
                        "\u{E76C}",
                        &chevron_rect,
                        fonts.icons,
                        palette.muted,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
                MenuEntry::Header {
                    title,
                    subtitle,
                    initials,
                    avatar: header_avatar,
                } => {
                    let avatar = px(32.0, scale);
                    let avatar_rect = RECT {
                        left: rect.left + px(10.0, scale),
                        top: rect.top + (rect.bottom - rect.top - avatar) / 2,
                        right: rect.left + px(10.0, scale) + avatar,
                        bottom: rect.top + (rect.bottom - rect.top - avatar) / 2 + avatar,
                    };
                    if let Some(avatar_image) = header_avatar {
                        let saved = SaveDC(memory);
                        if saved != 0 {
                            let region = CreateRoundRectRgn(
                                avatar_rect.left,
                                avatar_rect.top,
                                avatar_rect.right + 1,
                                avatar_rect.bottom + 1,
                                avatar,
                                avatar,
                            );
                            let _ = SelectClipRgn(memory, Some(region));
                            stretch_bitmap(memory, &avatar_rect, avatar_image, palette.hover);
                            let _ = RestoreDC(memory, saved);
                            let _ = DeleteObject(HGDIOBJ(region.0));
                        } else {
                            stretch_bitmap(memory, &avatar_rect, avatar_image, palette.hover);
                        }
                        rounded_stroke(
                            memory,
                            &avatar_rect,
                            avatar / 2,
                            palette.line,
                            px(1.0, scale).max(1),
                        );
                    } else {
                        rounded_fill(memory, &avatar_rect, avatar / 2, palette.hover);
                        rounded_stroke(
                            memory,
                            &avatar_rect,
                            avatar / 2,
                            palette.line,
                            px(1.0, scale).max(1),
                        );
                        text(
                            memory,
                            initials,
                            &avatar_rect,
                            fonts.small,
                            palette.ink,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                    let content_left = avatar_rect.right + px(10.0, scale);
                    let title_rect = RECT {
                        left: content_left,
                        top: rect.top + px(8.0, scale),
                        right: rect.right - px(12.0, scale),
                        bottom: rect.top + px(31.0, scale),
                    };
                    text(
                        memory,
                        title,
                        &title_rect,
                        fonts.semibold,
                        palette.ink,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    let sub_rect = RECT {
                        left: content_left,
                        top: rect.top + px(30.0, scale),
                        right: rect.right - px(12.0, scale),
                        bottom: rect.bottom - px(7.0, scale),
                    };
                    text(
                        memory,
                        subtitle,
                        &sub_rect,
                        fonts.caption,
                        palette.muted,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }
                MenuEntry::AccountAction {
                    title,
                    subtitle,
                    glyph,
                    danger,
                    chevron,
                    ..
                } => {
                    let active = (context.keyboard_focus && context.selected == Some(index))
                        || context.hovered == Some(index);
                    let inset = RECT {
                        left: rect.left + px(1.0, scale),
                        top: rect.top + px(1.0, scale),
                        right: rect.right - px(1.0, scale),
                        bottom: rect.bottom - px(1.0, scale),
                    };
                    if active {
                        rounded_fill(memory, &inset, px(8.0, scale), palette.hover);
                    }
                    let icon_size = px(32.0, scale);
                    let icon_rect = RECT {
                        left: rect.left + px(12.0, scale),
                        top: rect.top + (rect.bottom - rect.top - icon_size) / 2,
                        right: rect.left + px(12.0, scale) + icon_size,
                        bottom: rect.top + (rect.bottom - rect.top - icon_size) / 2 + icon_size,
                    };
                    let (icon_backdrop, foreground) = account_action_tint(glyph, *danger, palette);
                    rounded_fill(memory, &icon_rect, icon_size / 2, icon_backdrop);
                    text(
                        memory,
                        glyph,
                        &icon_rect,
                        fonts.icons,
                        foreground,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    let content_left = icon_rect.right + px(12.0, scale);
                    let title_rect = RECT {
                        left: content_left,
                        top: rect.top + px(7.0, scale),
                        right: rect.right - px(32.0, scale),
                        bottom: rect.top + px(29.0, scale),
                    };
                    text(
                        memory,
                        title,
                        &title_rect,
                        fonts.semibold,
                        if *danger { foreground } else { palette.ink },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    let subtitle_rect = RECT {
                        left: content_left,
                        top: rect.top + px(27.0, scale),
                        right: rect.right - px(32.0, scale),
                        bottom: rect.bottom - px(6.0, scale),
                    };
                    text(
                        memory,
                        subtitle,
                        &subtitle_rect,
                        fonts.caption,
                        palette.muted,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    if *chevron {
                        let chevron_rect = RECT {
                            left: rect.right - px(30.0, scale),
                            top: rect.top,
                            right: rect.right - px(8.0, scale),
                            bottom: rect.bottom,
                        };
                        text(
                            memory,
                            "\u{E76C}",
                            &chevron_rect,
                            fonts.icons,
                            palette.muted,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                }
                MenuEntry::Action { label, icon, .. } => {
                    let active = (context.keyboard_focus && context.selected == Some(index))
                        || context.hovered == Some(index);
                    let inset = RECT {
                        left: rect.left + px(1.0, scale),
                        top: rect.top + px(1.0, scale),
                        right: rect.right - px(1.0, scale),
                        bottom: rect.bottom - px(1.0, scale),
                    };
                    if active {
                        rounded_fill(memory, &inset, px(6.0, scale), palette.hover);
                    }
                    if let Some(glyph) = icon {
                        let icon_rect = RECT {
                            left: rect.left + px(9.0, scale),
                            top: rect.top,
                            right: rect.left + px(33.0, scale),
                            bottom: rect.bottom,
                        };
                        text(
                            memory,
                            glyph,
                            &icon_rect,
                            fonts.icons,
                            if active { palette.ink } else { palette.muted },
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                    let label_rect = RECT {
                        left: rect.left + px(39.0, scale),
                        top: rect.top,
                        right: rect.right - px(10.0, scale),
                        bottom: rect.bottom,
                    };
                    text(
                        memory,
                        label,
                        &label_rect,
                        if active {
                            fonts.semibold
                        } else {
                            fonts.regular
                        },
                        palette.ink,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    if context.keyboard_focus && context.selected == Some(index) {
                        let ring = RECT {
                            left: rect.left + px(2.0, scale),
                            top: rect.top + px(2.0, scale),
                            right: rect.right - px(2.0, scale),
                            bottom: rect.bottom - px(2.0, scale),
                        };
                        rounded_stroke_width(
                            memory,
                            &ring,
                            px(6.0, scale),
                            palette.accent,
                            px(1.5, scale).max(1),
                        );
                    }
                }
                MenuEntry::Separator => {
                    let y = (rect.top + rect.bottom) / 2;
                    fill(
                        memory,
                        rect.left + px(8.0, scale),
                        y,
                        rect.right - px(8.0, scale),
                        y + px(1.0, scale).max(1),
                        palette.line,
                    );
                }
            }
        }
        fonts.delete();
        let _ = BitBlt(hdc, 0, 0, width, height, Some(memory), 0, 0, SRCCOPY);
        let _ = SelectObject(memory, old_bitmap);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        let _ = EndPaint(hwnd, &paint_struct);
    }
}

fn register_class(hinstance: HINSTANCE) -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    let result = REGISTERED.get_or_init(|| {
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: w!("AtlasNativeShellTabs"),
            hIconSm: Default::default(),
        };
        let atom = unsafe { RegisterClassExW(&class) };
        if atom == 0 {
            Err("native toolbar window class registration failed".to_owned())
        } else {
            Ok(())
        }
    });
    result.clone()
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX) as *const ToolbarContext;
        if raw.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let context = &*raw;
        match msg {
            WM_DPICHANGED_AFTERPARENT_MSG => {
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint(hwnd, context);
                LRESULT(0)
            }
            WM_SIZE => {
                lock(&context.ui).maximized = wparam.0 as u32 == 2;
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_SETFOCUS => {
                {
                    let mut ui = lock(&context.ui);
                    ui.has_focus = true;
                    if ui.focused.is_none() || !ui.hits.iter().any(|hit| Some(hit.id) == ui.focused)
                    {
                        ui.focused = ui.hits.first().map(|hit| hit.id);
                    }
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                lock(&context.ui).has_focus = false;
                hide_tooltip(context);
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_GETDLGCODE => LRESULT((DLGC_WANTALLKEYS | DLGC_WANTARROWS | DLGC_WANTTAB) as isize),
            WM_LBUTTONDOWN => {
                let (x, y) = mouse_position(lparam);
                lock(&context.ui).keyboard_focus = false;
                hide_tooltip(context);
                let hit = hit_test(context, x, y);
                if let Some(hit) = &hit {
                    let mut ui = lock(&context.ui);
                    ui.focused = Some(hit.id);
                    ui.has_focus = true;
                    if let ShellAction::ActivateTab(index) = &hit.action {
                        ui.drag = Some(TabDrag {
                            source: *index,
                            start_x: x,
                            moved: false,
                            drop_slot: *index,
                        });
                    }
                }
                if hit
                    .as_ref()
                    .is_some_and(|hit| matches!(&hit.action, ShellAction::ActivateTab(_)))
                {
                    let _ = SetCapture(hwnd);
                }
                if hit.is_none() {
                    // Empty chrome is the drag surface of the frameless window.
                    let _ = context
                        .events
                        .send(ShellEvent::Action(ShellAction::DragWindow));
                    let _ = context.wake.send_event(());
                }
                let _ = SetFocus(Some(hwnd));
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse_position(lparam);
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut track);
                let drag_moved = {
                    let mut ui = lock(&context.ui);
                    if let Some(mut drag) = ui.drag {
                        if (x - drag.start_x).abs() >= px(4.0, ui.scale) {
                            drag.moved = true;
                        }
                        if drag.moved {
                            drag.drop_slot = tab_drop_slot(&ui, x);
                        }
                        let moved = drag.moved;
                        ui.drag = Some(drag);
                        moved
                    } else {
                        false
                    }
                };
                if drag_moved {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    return LRESULT(0);
                }
                let id = hit_test(context, x, y).map(|hit| hit.id);
                let changed = {
                    let mut ui = lock(&context.ui);
                    let changed = ui.hovered != id;
                    ui.hovered = id;
                    changed
                };
                update_tooltip(context, hwnd, id);
                if changed {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE_MSG => {
                let changed = {
                    let mut ui = lock(&context.ui);
                    let changed = ui.hovered.is_some();
                    ui.hovered = None;
                    changed
                };
                if changed {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                hide_tooltip(context);
                LRESULT(0)
            }
            WM_TIMER_MSG => {
                show_pending_tooltip(context);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                lock(&context.ui).keyboard_focus = true;
                if let Some(action) = keyboard_shortcut(wparam) {
                    let _ = context.events.send(ShellEvent::Action(action));
                    let _ = context.wake.send_event(());
                    return LRESULT(0);
                }
                let key = wparam.0 as u16;
                let direction = if key == VK_LEFT.0 || key == VK_UP.0 {
                    -1
                } else if key == VK_TAB.0 {
                    if (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 {
                        -1
                    } else {
                        1
                    }
                } else if key == VK_RIGHT.0 || key == VK_DOWN.0 {
                    1
                } else {
                    0
                };
                let mut activate = None;
                {
                    let mut ui = lock(&context.ui);
                    if !ui.hits.is_empty() {
                        if direction != 0 {
                            let ids: Vec<u32> = ui.hits.iter().map(|hit| hit.id).collect();
                            let index = ui
                                .focused
                                .and_then(|id| ids.iter().position(|candidate| *candidate == id))
                                .map_or(0, |index| {
                                    (index as i32 + direction).rem_euclid(ids.len() as i32) as usize
                                });
                            ui.focused = Some(ids[index]);
                        } else if key == VK_RETURN.0 || key == VK_SPACE.0 {
                            activate = ui
                                .focused
                                .and_then(|id| ui.hits.iter().find(|hit| hit.id == id))
                                .map(|hit| hit.action.clone());
                        }
                        ui.has_focus = true;
                    }
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                if let Some(action) = activate {
                    let _ = context.events.send(ShellEvent::Action(action));
                    let _ = context.wake.send_event(());
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = mouse_position(lparam);
                let outside_strip = {
                    let ui = lock(&context.ui);
                    x < 0 || y < 0 || x >= ui.width || y >= ui.height
                };
                let drag = lock(&context.ui).drag.take();
                if let Some(drag) = drag {
                    let _ = ReleaseCapture();
                    if drag.moved {
                        if outside_strip {
                            let _ = context
                                .events
                                .send(ShellEvent::Action(ShellAction::DetachTab(drag.source)));
                            let _ = context.wake.send_event(());
                            return LRESULT(0);
                        }
                        let moved = {
                            let mut model = lock(&context.model);
                            model.move_tab(drag.source, drag.drop_slot)
                        };
                        if moved {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                        return LRESULT(0);
                    }
                }
                if let Some(action) = hit_test(context, x, y).map(|hit| hit.action.clone()) {
                    let _ = context.events.send(ShellEvent::Action(action));
                    let _ = context.wake.send_event(());
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED_MSG => {
                lock(&context.ui).drag = None;
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_MBUTTONUP_MSG => {
                let (x, y) = mouse_position(lparam);
                let index = hit_test(context, x, y).and_then(|hit| match hit.action {
                    ShellAction::ActivateTab(index) | ShellAction::CloseTab(index) => Some(index),
                    _ => None,
                });
                if let Some(index) = index {
                    let _ = context
                        .events
                        .send(ShellEvent::Action(ShellAction::CloseTab(index)));
                    let _ = context.wake.send_event(());
                }
                LRESULT(0)
            }
            WM_RBUTTONUP_MSG => {
                let (x, y) = mouse_position(lparam);
                let action = hit_test(context, x, y).and_then(|hit| match hit.action {
                    ShellAction::ActivateTab(index) | ShellAction::CloseTab(index) => {
                        Some(ShellAction::OpenTabMenu(index))
                    }
                    ShellAction::ToggleGroup(group) => Some(ShellAction::OpenGroupMenu(group)),
                    _ => None,
                });
                if let Some(action) = action {
                    let _ = context.events.send(ShellEvent::Action(action));
                    let _ = context.wake.send_event(());
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL_MSG | WM_MOUSEHWHEEL_MSG => {
                let mut point = POINT {
                    x: (lparam.0 as i16) as i32,
                    y: (((lparam.0 as u32) >> 16) as i16) as i32,
                };
                let _ = ScreenToClient(hwnd, &mut point);
                let mut client = RECT::default();
                let inside = GetClientRect(hwnd, &mut client).is_ok()
                    && point.x >= 0
                    && point.y >= 0
                    && point.x < client.right
                    && point.y < client.bottom;
                if !inside {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                let delta = ((wparam.0 >> 16) as i16) as i32;
                if delta == 0 {
                    return LRESULT(0);
                }
                let target = {
                    let model = lock(&context.model);
                    if !model.status.prefs.wheel_cycles_tabs || model.tabs.len() < 2 {
                        None
                    } else {
                        let step = if msg == WM_MOUSEWHEEL_MSG {
                            if delta > 0 { -1 } else { 1 }
                        } else if delta > 0 {
                            1
                        } else {
                            -1
                        };
                        Some(
                            (model.active as i32 + step).rem_euclid(model.tabs.len() as i32)
                                as usize,
                        )
                    }
                };
                if let Some(index) = target {
                    let _ = context
                        .events
                        .send(ShellEvent::Action(ShellAction::ActivateTab(index)));
                    let _ = context.wake.send_event(());
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA_INDEX, 0);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn mouse_position(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 as i16) as i32,
        (((lparam.0 as u32) >> 16) as i16) as i32,
    )
}

fn shortcut_modifier(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn keyboard_shortcut(wparam: WPARAM) -> Option<ShellAction> {
    shortcut_action(
        wparam.0 as u16,
        shortcut_modifier(VK_CONTROL.0),
        shortcut_modifier(VK_MENU.0),
        shortcut_modifier(VK_SHIFT.0),
    )
}

fn shortcut_action(key: u16, ctrl: bool, alt: bool, shift: bool) -> Option<ShellAction> {
    if ctrl && !alt {
        return match key {
            k if k == b'K' as u16 => Some(ShellAction::Search),
            k if k == b'R' as u16 => Some(ShellAction::Reload),
            k if k == b'T' as u16 => Some(ShellAction::NewTab),
            k if k == b'W' as u16 => Some(ShellAction::CloseActiveTab),
            0xBC => Some(ShellAction::Navigate(SETTINGS_ROUTE.to_owned())),
            k if k == VK_TAB.0 => Some(if shift {
                ShellAction::SelectPreviousTab
            } else {
                ShellAction::SelectNextTab
            }),
            0x31..=0x39 => Some(ShellAction::ActivateTab((key - 0x31) as usize)),
            _ => None,
        };
    }
    if alt && !ctrl && key == VK_LEFT.0 {
        return Some(ShellAction::Back);
    }
    if alt && !ctrl && key == VK_RIGHT.0 {
        return Some(ShellAction::Forward);
    }
    if key == VK_F5.0 {
        return Some(ShellAction::Reload);
    }
    None
}

fn action_button_rect(action_x: i32, button_top: i32, button_size: i32) -> RECT {
    RECT {
        left: action_x,
        top: button_top,
        right: action_x + button_size,
        bottom: button_top + button_size,
    }
}

fn hit_test(context: &ToolbarContext, x: i32, y: i32) -> Option<HitRegion> {
    lock(&context.ui)
        .hits
        .iter()
        .rev()
        .find(|hit| {
            x >= hit.rect.left && x < hit.rect.right && y >= hit.rect.top && y < hit.rect.bottom
        })
        .cloned()
}

fn tab_drop_slot(ui: &UiLayout, x: i32) -> usize {
    let mut slot = 0;
    for hit in &ui.hits {
        if matches!(&hit.action, ShellAction::ActivateTab(_))
            && x >= (hit.rect.left + hit.rect.right) / 2
        {
            slot += 1;
        }
    }
    slot
}

unsafe fn paint(hwnd: HWND, context: &ToolbarContext) {
    unsafe {
        let mut paint_struct = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut paint_struct);
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client).is_err() || client.right <= 0 || client.bottom <= 0 {
            let _ = EndPaint(hwnd, &paint_struct);
            return;
        }
        let width = client.right;
        let height = client.bottom;
        let memory = CreateCompatibleDC(Some(hdc));
        let bitmap = CreateCompatibleBitmap(hdc, width, height);
        let old_bitmap = SelectObject(memory, HGDIOBJ(bitmap.0));
        let (model, ui) = (lock(&context.model).clone(), {
            let ui = lock(&context.ui);
            (
                ui.scale,
                ui.hovered,
                ui.focused,
                ui.has_focus,
                ui.keyboard_focus,
                ui.maximized,
                ui.drag,
            )
        });
        let (scale, hovered, focused, has_focus, keyboard_focus, maximized, drag) = ui;
        let palette = model.theme.palette();
        fill(memory, 0, 0, width, height, palette.paper);
        fill(
            memory,
            0,
            height - px(1.0, scale).max(1),
            width,
            height,
            palette.line,
        );
        let mut hits = Vec::new();
        draw_chrome(
            memory,
            &model,
            palette,
            width,
            height,
            scale,
            hovered,
            focused,
            has_focus,
            keyboard_focus,
            maximized,
            drag,
            &mut hits,
        );
        {
            let mut ui = lock(&context.ui);
            ui.width = width;
            ui.height = height;
            ui.hits = hits;
        }
        let _ = BitBlt(hdc, 0, 0, width, height, Some(memory), 0, 0, SRCCOPY);
        let _ = SelectObject(memory, old_bitmap);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        let _ = EndPaint(hwnd, &paint_struct);
    }
}

fn px(value: f64, scale: f64) -> i32 {
    (value * scale).round().max(1.0) as i32
}

/// Window chrome controls grow on maximized/wide windows and stay compact on
/// snapped/narrow ones. Everything is physical-pixel DPI-scaled and clamped so
/// the three controls stay on one row without clipping the profile strip.
fn window_control_metrics(width: i32, scale: f64, maximized: bool) -> (i32, i32) {
    let base = px(40.0, scale);
    let delta = if maximized {
        px(8.0, scale)
    } else if width >= px(1400.0, scale) {
        px(4.0, scale)
    } else if width < px(980.0, scale) {
        -px(6.0, scale)
    } else {
        0
    };
    let width = (base + delta).clamp(px(32.0, scale), px(52.0, scale));
    let icon = if maximized {
        px(21.0, scale)
    } else if width < px(38.0, scale) {
        px(15.0, scale)
    } else {
        px(18.0, scale)
    };
    (width, icon.clamp(px(14.0, scale), px(24.0, scale)))
}

unsafe fn fill(hdc: HDC, left: i32, top: i32, right: i32, bottom: i32, color: COLORREF) {
    if right <= left || bottom <= top {
        return;
    }
    unsafe {
        let brush = CreateSolidBrush(color);
        let rect = RECT {
            left,
            top,
            right,
            bottom,
        };
        let _ = FillRect(hdc, &rect, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

unsafe fn rounded_fill(hdc: HDC, rect: &RECT, radius: i32, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let old = SelectObject(hdc, HGDIOBJ(brush.0));
        // RoundRect always strokes with the selected pen; without NULL_PEN a
        // rounded fill inherited the default black 1px pen and produced the
        // dark outline boxes around tint pills, avatars and buttons.
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        let _ = RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius * 2,
            radius * 2,
        );
        let _ = SelectObject(hdc, old_pen);
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

unsafe fn rounded_stroke(hdc: HDC, rect: &RECT, radius: i32, color: COLORREF, width: i32) {
    unsafe { rounded_stroke_width(hdc, rect, radius, color, width.max(1)) };
}

unsafe fn rounded_stroke_width(hdc: HDC, rect: &RECT, radius: i32, color: COLORREF, width: i32) {
    unsafe {
        let pen = CreatePen(PS_SOLID, width.max(1), color);
        let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        let _ = RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius * 2,
            radius * 2,
        );
        let _ = SelectObject(hdc, old_brush);
        let _ = SelectObject(hdc, old_pen);
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }
}

struct Fonts {
    regular: HFONT,
    overlay: HFONT,
    semibold: HFONT,
    icons: HFONT,
    small: HFONT,
    caption: HFONT,
}

impl Fonts {
    unsafe fn new(scale: f64) -> Self {
        unsafe {
            Self {
                regular: font(13.0, 400, scale, w!("Segoe UI")),
                overlay: font_with_quality(12.5, 500, scale, w!("Segoe UI"), CLEARTYPE_QUALITY),
                semibold: font(13.0, 600, scale, w!("Segoe UI")),
                icons: font(15.0, 400, scale, w!("Segoe MDL2 Assets")),
                small: font(10.0, 600, scale, w!("Segoe UI")),
                caption: font(11.0, 400, scale, w!("Segoe UI")),
            }
        }
    }

    unsafe fn delete(&self) {
        unsafe {
            for handle in [
                self.regular,
                self.overlay,
                self.semibold,
                self.icons,
                self.small,
                self.caption,
            ] {
                let _ = DeleteObject(HGDIOBJ(handle.0));
            }
        }
    }
}

unsafe fn font(size: f64, weight: i32, scale: f64, face: PCWSTR) -> HFONT {
    unsafe { font_with_quality(size, weight, scale, face, ANTIALIASED_QUALITY) }
}

unsafe fn font_with_quality(
    size: f64,
    weight: i32,
    scale: f64,
    face: PCWSTR,
    quality: FONT_QUALITY,
) -> HFONT {
    unsafe {
        CreateFontW(
            -px(size, scale),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            quality,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            face,
        )
    }
}

unsafe fn text(
    hdc: HDC,
    value: &str,
    rect: &RECT,
    font: HFONT,
    color: COLORREF,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    unsafe {
        let mut logfont = LOGFONTW::default();
        let got_font = GetObjectW(
            HGDIOBJ(font.0),
            std::mem::size_of::<LOGFONTW>() as i32,
            Some((&mut logfont as *mut LOGFONTW).cast::<c_void>()),
        );
        let face_end = logfont
            .lfFaceName
            .iter()
            .position(|character| *character == 0)
            .unwrap_or(logfont.lfFaceName.len());
        let face = String::from_utf16_lossy(&logfont.lfFaceName[..face_end]);
        if got_font > 0 && face.eq_ignore_ascii_case("Segoe UI") {
            let style = crate::dwrite_text::TextStyle {
                size_px: (-logfont.lfHeight).max(1) as f32,
                weight: logfont.lfWeight,
                center: flags.0 & DT_CENTER.0 != 0,
                ellipsis: flags.0 & DT_END_ELLIPSIS.0 != 0,
            };
            if crate::dwrite_text::draw_text(hdc, value, rect, color, style) {
                return;
            }
        }
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let _ = SetBkMode(hdc, TRANSPARENT);
        let _ = SetTextColor(hdc, color);
        let mut wide_value: Vec<u16> = value.encode_utf16().collect();
        if !wide_value.is_empty() {
            let mut rect = *rect;
            let _ = DrawTextW(hdc, &mut wide_value, &mut rect, flags);
        }
        let _ = SelectObject(hdc, old);
    }
}

unsafe fn text_width(hdc: HDC, value: &str, font: HFONT) -> i32 {
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let wide_value: Vec<u16> = value.encode_utf16().collect();
        let mut size = windows::Win32::Foundation::SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &wide_value, &mut size);
        let _ = SelectObject(hdc, old);
        size.cx
    }
}

fn atlas_logo_image(theme: ShellTheme) -> Option<&'static BitmapImage> {
    static LIGHT: OnceLock<Option<BitmapImage>> = OnceLock::new();
    static DARK: OnceLock<Option<BitmapImage>> = OnceLock::new();
    let slot = match theme {
        ShellTheme::Light => &LIGHT,
        ShellTheme::Dark => &DARK,
    };
    slot.get_or_init(|| {
        BitmapImage::decode(match theme {
            ShellTheme::Light => include_bytes!("../web-dist/atlas-icon-light.png"),
            ShellTheme::Dark => include_bytes!("../web-dist/atlas-icon-dark.png"),
        })
    })
    .as_ref()
}

/// Draws a decoded RGBA image into the destination rectangle, alpha-blending
/// transparent pixels against the active shell surface.
unsafe fn stretch_bitmap(hdc: HDC, rect: &RECT, image: &BitmapImage, background: COLORREF) {
    unsafe {
        if image.width == 0
            || image.height == 0
            || rect.right <= rect.left
            || rect.bottom <= rect.top
        {
            return;
        }
        let target_w = (rect.right - rect.left).max(1) as u32;
        let target_h = (rect.bottom - rect.top).max(1) as u32;
        let bg_r = background.0 & 0xff;
        let bg_g = (background.0 >> 8) & 0xff;
        let bg_b = (background.0 >> 16) & 0xff;
        // Resize in Rust with Lanczos to the exact physical target first,
        // then flatten alpha against the current shell surface. Stretching
        // the full 128px source inside GDI at 20px made avatars look blocky
        // and allocated a background-flattened copy of the full source on
        // every repaint.
        let resized;
        let source_pixels: &[u8] = if image.width != target_w || image.height != target_h {
            let Some(source) =
                image::RgbaImage::from_raw(image.width, image.height, image.rgba.clone())
            else {
                return;
            };
            resized = image::imageops::resize(
                &source,
                target_w,
                target_h,
                image::imageops::FilterType::Lanczos3,
            );
            resized.as_raw()
        } else {
            &image.rgba
        };
        let mut pixels = Vec::with_capacity((target_w * target_h * 4) as usize);
        for pixel in source_pixels.chunks_exact(4) {
            let alpha = pixel[3] as u32;
            let inverse = 255 - alpha;
            let red = (pixel[0] as u32 * alpha + bg_r * inverse + 127) / 255;
            let green = (pixel[1] as u32 * alpha + bg_g * inverse + 127) / 255;
            let blue = (pixel[2] as u32 * alpha + bg_b * inverse + 127) / 255;
            pixels.extend_from_slice(&[blue as u8, green as u8, red as u8, 255]);
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: target_w as i32,
                biHeight: -(target_h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [Default::default()],
        };
        let _ = StretchDIBits(
            hdc,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            0,
            0,
            target_w as i32,
            target_h as i32,
            Some(pixels.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}

unsafe fn draw_atlas_logo(
    hdc: HDC,
    left: i32,
    top: i32,
    size: i32,
    theme: ShellTheme,
    background: COLORREF,
) {
    unsafe {
        let Some(image) = atlas_logo_image(theme) else {
            return;
        };
        let rect = RECT {
            left,
            top,
            right: left + size,
            bottom: top + size,
        };
        stretch_bitmap(hdc, &rect, image, background);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_chrome(
    hdc: HDC,
    model: &ShellModel,
    palette: Palette,
    width: i32,
    height: i32,
    scale: f64,
    hovered: Option<u32>,
    focused: Option<u32>,
    has_focus: bool,
    keyboard_focus: bool,
    maximized: bool,
    drag: Option<TabDrag>,
    hits: &mut Vec<HitRegion>,
) {
    unsafe {
        if model.minimal {
            let fonts = Fonts::new(scale);
            let centered = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
            let pad = px(12.0, scale);
            let brand_size = px(26.0, scale);
            fill(
                hdc,
                0,
                (height - px(1.0, scale).max(1)).max(0),
                width,
                height,
                palette.line,
            );
            draw_atlas_logo(
                hdc,
                pad,
                (height - brand_size) / 2,
                brand_size,
                model.theme,
                palette.paper,
            );
            let (window_control_width, window_icon_size) =
                window_control_metrics(width, scale, maximized);
            let controls_left = width - window_control_width * 3;
            let language_button = RECT {
                left: controls_left - px(40.0, scale),
                top: 0,
                right: controls_left,
                bottom: height,
            };
            if hovered == Some(HIT_LOGIN_LANGUAGE) {
                fill(
                    hdc,
                    language_button.left,
                    language_button.top,
                    language_button.right,
                    language_button.bottom,
                    palette.hover,
                );
            }
            text(
                hdc,
                "\u{E774}",
                &language_button,
                fonts.icons,
                if hovered == Some(HIT_LOGIN_LANGUAGE) {
                    palette.ink
                } else {
                    palette.muted
                },
                centered,
            );
            hits.push(HitRegion {
                id: HIT_LOGIN_LANGUAGE,
                rect: language_button,
                action: ShellAction::OpenLanguages,
            });
            for (index, (id, glyph, action, danger)) in [
                (
                    HIT_MINIMIZE_WINDOW,
                    AtlasIcon::Minimize,
                    ShellAction::MinimizeWindow,
                    false,
                ),
                (
                    HIT_MAXIMIZE_WINDOW,
                    AtlasIcon::Maximize,
                    ShellAction::ToggleMaximizeWindow,
                    false,
                ),
                (
                    HIT_CLOSE_WINDOW,
                    AtlasIcon::Close,
                    ShellAction::CloseWindow,
                    true,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let button = RECT {
                    left: controls_left + window_control_width * index as i32,
                    top: 0,
                    right: controls_left + window_control_width * (index as i32 + 1),
                    bottom: height,
                };
                if hovered == Some(id) {
                    fill(
                        hdc,
                        button.left,
                        button.top,
                        button.right,
                        button.bottom,
                        if danger {
                            color(196, 43, 28)
                        } else {
                            palette.hover
                        },
                    );
                }
                let icon_color = if hovered == Some(id) {
                    if danger {
                        color(255, 255, 255)
                    } else {
                        palette.ink
                    }
                } else {
                    palette.muted
                };
                atlas_icons::draw_icon(
                    hdc,
                    glyph,
                    &button,
                    colorref_to_rgb(icon_color),
                    window_icon_size,
                );
                hits.push(HitRegion {
                    id,
                    rect: button,
                    action,
                });
            }
            fonts.delete();
            return;
        }
        let fonts = Fonts::new(scale);
        let pad = px(10.0, scale);
        let tiny_gap = px(2.0, scale);
        let button_size = px(28.0, scale);
        let plus_size = px(30.0, scale);
        let tab_height = px(30.0, scale);
        let tab_gap = px(2.0, scale);
        let tab_radius = px(8.0, scale);
        let text_flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX;
        let centered = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
        let display_name = if model.status.name.trim().is_empty() {
            "Compte".to_owned()
        } else {
            model.status.name.clone()
        };
        let label_max = px(112.0, scale);
        let label_width =
            text_width(hdc, &display_name, fonts.regular).clamp(px(36.0, scale), label_max);
        let profile_pad = px(8.0, scale);
        let avatar_size = px(20.0, scale);
        let inner_gap = px(6.0, scale);
        let profile_width = profile_pad * 2 + avatar_size + inner_gap + label_width;
        let action_gap = tiny_gap;
        let action_count = QUICK_ACTION_COUNT as i32;
        let actions_width = action_count * (button_size + action_gap) + profile_width;
        let (window_control_width, window_icon_size) =
            window_control_metrics(width, scale, maximized);
        let window_controls_width = window_control_width * 3;
        let content_right = (width - window_controls_width).max(pad);
        let group_left = (content_right - pad - actions_width).max(pad);
        let separator_x = group_left - px(8.0, scale);
        if separator_x > pad {
            fill(
                hdc,
                separator_x,
                px(8.0, scale),
                separator_x + px(1.0, scale).max(1),
                height - px(8.0, scale),
                palette.line,
            );
        }
        let tab_y = ((height - tab_height) / 2).max(0);
        let strip_right = separator_x - px(8.0, scale);
        let brand_size = px(30.0, scale);
        let brand_gap = px(10.0, scale);
        let tab_origin = pad + brand_size + brand_gap;
        draw_atlas_logo(
            hdc,
            pad,
            (height - brand_size) / 2,
            brand_size,
            model.theme,
            palette.paper,
        );
        let available = (strip_right - tab_origin).max(1);
        let visible_tabs = visible_tab_indices(model);
        let tab_count = visible_tabs.len().max(1) as i32;
        let max_tab_width = if model.status.prefs.compact_tabs {
            px(160.0, scale)
        } else {
            px(200.0, scale)
        };
        let tab_width = if model.tabs.is_empty() {
            0
        } else {
            ((available - plus_size - tab_gap - tab_gap * (tab_count - 1)) / tab_count)
                .clamp(px(72.0, scale), max_tab_width)
        };
        let mut x = tab_origin;
        for index in visible_tabs {
            let tab = &model.tabs[index];
            if x + tab_width > strip_right {
                break;
            }
            let active = index == model.active;
            let tab_id = HIT_TAB_BASE + index as u32;
            let close_id = HIT_CLOSE_BASE + index as u32;
            let rect = RECT {
                left: x,
                top: tab_y,
                right: x + tab_width,
                bottom: tab_y + tab_height,
            };
            let collapsed_group = tab
                .group
                .and_then(|group| model.groups.get(group).map(|entry| (group, entry)))
                .filter(|(_, entry)| entry.collapsed);
            if let Some((group_id, group)) = collapsed_group {
                let group_active = model.tabs.iter().enumerate().any(|(tab_index, tab)| {
                    tab_index == model.active && tab.group == Some(group_id)
                });
                let group_color = group_color(group.color);
                rounded_fill(hdc, &rect, tab_radius, group_color);
                if group_active {
                    let accent_h = px(2.0, scale).max(1);
                    fill(
                        hdc,
                        rect.left + px(4.0, scale),
                        rect.bottom - accent_h,
                        rect.right - px(4.0, scale),
                        rect.bottom,
                        palette.accent,
                    );
                }
                let count = model
                    .tabs
                    .iter()
                    .filter(|tab| tab.group == Some(group_id))
                    .count();
                let label = format!("{} ({count})", group.name);
                let text_rect = RECT {
                    left: rect.left + px(9.0, scale),
                    top: rect.top,
                    right: rect.right - px(7.0, scale),
                    bottom: rect.bottom,
                };
                text(
                    hdc,
                    &label,
                    &text_rect,
                    fonts.semibold,
                    color(255, 255, 255),
                    text_flags,
                );
                hits.push(HitRegion {
                    id: HIT_GROUP_BASE + group_id as u32,
                    rect,
                    action: ShellAction::ToggleGroup(group_id),
                });
                x += tab_width + tab_gap;
                continue;
            }
            let tab_hovered = hovered == Some(tab_id) || hovered == Some(close_id);
            if active {
                rounded_fill(hdc, &rect, tab_radius, palette.background);
                rounded_stroke(hdc, &rect, tab_radius, palette.line, px(1.0, scale).max(1));
                let accent_h = px(2.0, scale).max(1);
                fill(
                    hdc,
                    rect.left + px(4.0, scale),
                    rect.bottom - accent_h,
                    rect.right - px(4.0, scale),
                    rect.bottom,
                    palette.brand,
                );
            } else if tab_hovered {
                rounded_fill(hdc, &rect, tab_radius, palette.hover);
            }
            let closable = model.tabs.len() > 1;
            let group = tab
                .group
                .and_then(|group| model.groups.get(group).map(|value| (group, value)));
            let group_start =
                group.is_some() && (index == 0 || model.tabs[index - 1].group != tab.group);
            let mut title_left = rect.left + px(9.0, scale);
            let mut group_hit: Option<(u32, RECT, usize)> = None;
            if let Some((group_id, group)) = group {
                let group_color = group_color(group.color);
                if group_start {
                    let pill_width = (text_width(hdc, &group.name, fonts.caption)
                        + px(12.0, scale))
                    .min(px(92.0, scale));
                    let pill = RECT {
                        left: rect.left + px(5.0, scale),
                        top: rect.top + px(5.0, scale),
                        right: rect.left + px(5.0, scale) + pill_width,
                        bottom: rect.bottom - px(5.0, scale),
                    };
                    rounded_fill(hdc, &pill, px(4.0, scale), group_color);
                    let pill_text = RECT {
                        left: pill.left + px(5.0, scale),
                        top: pill.top,
                        right: pill.right - px(5.0, scale),
                        bottom: pill.bottom,
                    };
                    text(
                        hdc,
                        &group.name,
                        &pill_text,
                        fonts.caption,
                        color(255, 255, 255),
                        text_flags,
                    );
                    title_left = pill.right + px(6.0, scale);
                    group_hit = Some((HIT_GROUP_BASE + group_id as u32, pill, group_id));
                } else {
                    let dot = px(6.0, scale);
                    let dot_rect = RECT {
                        left: rect.left + px(9.0, scale),
                        top: rect.top + (tab_height - dot) / 2,
                        right: rect.left + px(9.0, scale) + dot,
                        bottom: rect.top + (tab_height - dot) / 2 + dot,
                    };
                    rounded_fill(hdc, &dot_rect, dot / 2, group_color);
                    title_left = rect.left + px(21.0, scale);
                }
            }
            let text_rect = RECT {
                left: title_left,
                top: rect.top,
                right: rect.right
                    - if closable {
                        px(29.0, scale)
                    } else {
                        px(9.0, scale)
                    },
                bottom: rect.bottom,
            };
            text(
                hdc,
                &tab.title,
                &text_rect,
                if active {
                    fonts.semibold
                } else {
                    fonts.regular
                },
                if active || tab_hovered {
                    palette.ink
                } else {
                    palette.muted
                },
                text_flags,
            );
            hits.push(HitRegion {
                id: tab_id,
                rect,
                action: ShellAction::ActivateTab(index),
            });
            if let Some((id, rect, group_id)) = group_hit {
                hits.push(HitRegion {
                    id,
                    rect,
                    action: ShellAction::ToggleGroup(group_id),
                });
            }
            if closable {
                let close = RECT {
                    left: rect.right - px(25.0, scale),
                    top: rect.top + px(4.0, scale),
                    right: rect.right - px(3.0, scale),
                    bottom: rect.bottom - px(4.0, scale),
                };
                if hovered == Some(close_id) {
                    rounded_fill(hdc, &close, tab_radius, palette.hover);
                }
                let icon_rect = RECT {
                    left: close.left,
                    top: close.top,
                    right: close.right,
                    bottom: close.bottom,
                };
                text(
                    hdc,
                    "\u{E8BB}",
                    &icon_rect,
                    fonts.icons,
                    if active || hovered == Some(close_id) {
                        palette.ink
                    } else {
                        palette.muted
                    },
                    centered,
                );
                hits.push(HitRegion {
                    id: close_id,
                    rect: close,
                    action: ShellAction::CloseTab(index),
                });
            }
            x += tab_width + tab_gap;
        }
        if x + plus_size <= strip_right || model.tabs.is_empty() {
            let plus = RECT {
                left: x,
                top: tab_y + px(1.0, scale),
                right: x + plus_size,
                bottom: tab_y + tab_height - px(1.0, scale),
            };
            if hovered == Some(HIT_NEW_TAB) {
                rounded_fill(hdc, &plus, tab_radius, palette.hover);
            }
            let icon_rect = RECT {
                left: plus.left,
                top: plus.top,
                right: plus.right,
                bottom: plus.bottom,
            };
            text(
                hdc,
                "\u{E710}",
                &icon_rect,
                fonts.icons,
                if hovered == Some(HIT_NEW_TAB) {
                    palette.ink
                } else {
                    palette.muted
                },
                centered,
            );
            hits.push(HitRegion {
                id: HIT_NEW_TAB,
                rect: plus,
                action: ShellAction::NewTab,
            });
        }
        let button_top = ((height - button_size) / 2).max(0);
        let mut action_x = group_left;
        let quick = [
            (HIT_BACK, AtlasIcon::Back, ShellAction::Back),
            (HIT_FORWARD, AtlasIcon::Forward, ShellAction::Forward),
            (
                HIT_HOME,
                AtlasIcon::Home,
                ShellAction::Navigate("/dashboard".to_owned()),
            ),
            (HIT_SEARCH, AtlasIcon::Search, ShellAction::Search),
            (
                HIT_NOTIFICATIONS,
                AtlasIcon::Notifications,
                ShellAction::Notifications,
            ),
            (
                HIT_THEME,
                if model.theme == ShellTheme::Dark {
                    AtlasIcon::Sun
                } else {
                    AtlasIcon::Moon
                },
                ShellAction::ToggleTheme,
            ),
            (HIT_RELOAD, AtlasIcon::Reload, ShellAction::Reload),
            (
                HIT_SETTINGS,
                AtlasIcon::Settings,
                ShellAction::Navigate(SETTINGS_ROUTE.to_owned()),
            ),
            (HIT_OVERFLOW, AtlasIcon::Overflow, ShellAction::OpenOverflow),
        ];
        for (id, icon, action) in quick {
            let button = action_button_rect(action_x, button_top, button_size);
            if hovered == Some(id) {
                rounded_fill(hdc, &button, tab_radius, palette.hover);
            }
            let icon_color = if hovered == Some(id) {
                palette.ink
            } else {
                palette.muted
            };
            atlas_icons::draw_icon(
                hdc,
                icon,
                &button,
                colorref_to_rgb(icon_color),
                px(18.0, scale),
            );
            hits.push(HitRegion {
                id,
                rect: button,
                action,
            });
            action_x += button_size + action_gap;
        }
        let profile_rect = RECT {
            left: action_x,
            top: button_top,
            right: (action_x + profile_width).min(content_right - px(8.0, scale).max(pad)),
            bottom: button_top + button_size,
        };
        if hovered == Some(HIT_PROFILE) {
            rounded_fill(hdc, &profile_rect, tab_radius, palette.hover);
        }
        let avatar_rect = RECT {
            left: profile_rect.left + profile_pad,
            top: profile_rect.top + (button_size - avatar_size) / 2,
            right: profile_rect.left + profile_pad + avatar_size,
            bottom: profile_rect.top + (button_size - avatar_size) / 2 + avatar_size,
        };
        if let Some(avatar) = &model.avatar {
            let saved = SaveDC(hdc);
            if saved != 0 {
                let region = CreateRoundRectRgn(
                    avatar_rect.left,
                    avatar_rect.top,
                    avatar_rect.right + 1,
                    avatar_rect.bottom + 1,
                    avatar_size,
                    avatar_size,
                );
                let _ = SelectClipRgn(hdc, Some(region));
                stretch_bitmap(hdc, &avatar_rect, avatar, palette.hover);
                let _ = RestoreDC(hdc, saved);
                let _ = DeleteObject(HGDIOBJ(region.0));
            } else {
                stretch_bitmap(hdc, &avatar_rect, avatar, palette.hover);
            }
            rounded_stroke(
                hdc,
                &avatar_rect,
                avatar_size / 2,
                palette.line,
                px(1.0, scale).max(1),
            );
        } else {
            rounded_fill(hdc, &avatar_rect, avatar_size / 2, palette.hover);
            rounded_stroke(
                hdc,
                &avatar_rect,
                avatar_size / 2,
                palette.line,
                px(1.0, scale).max(1),
            );
            let initials = initials_for(&display_name);
            text(
                hdc,
                &initials,
                &avatar_rect,
                fonts.small,
                palette.ink,
                centered,
            );
        }
        let label_rect = RECT {
            left: avatar_rect.right + inner_gap,
            top: profile_rect.top,
            right: avatar_rect.right + inner_gap + label_width,
            bottom: profile_rect.bottom,
        };
        text(
            hdc,
            &display_name,
            &label_rect,
            fonts.regular,
            palette.ink,
            text_flags,
        );
        hits.push(HitRegion {
            id: HIT_PROFILE,
            rect: profile_rect,
            action: ShellAction::OpenProfile,
        });
        let controls_left = width - window_controls_width;
        fill(
            hdc,
            controls_left,
            px(8.0, scale),
            controls_left + px(1.0, scale).max(1),
            height - px(8.0, scale),
            palette.line,
        );
        for (index, (id, glyph, action, danger)) in [
            (
                HIT_MINIMIZE_WINDOW,
                AtlasIcon::Minimize,
                ShellAction::MinimizeWindow,
                false,
            ),
            (
                HIT_MAXIMIZE_WINDOW,
                AtlasIcon::Maximize,
                ShellAction::ToggleMaximizeWindow,
                false,
            ),
            (
                HIT_CLOSE_WINDOW,
                AtlasIcon::Close,
                ShellAction::CloseWindow,
                true,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let button = RECT {
                left: controls_left + window_control_width * index as i32,
                top: 0,
                right: controls_left + window_control_width * (index as i32 + 1),
                bottom: height,
            };
            if hovered == Some(id) {
                fill(
                    hdc,
                    button.left,
                    button.top,
                    button.right,
                    button.bottom,
                    if danger {
                        color(196, 43, 28)
                    } else {
                        palette.hover
                    },
                );
            }
            let icon_color = if hovered == Some(id) {
                if danger {
                    color(255, 255, 255)
                } else {
                    palette.ink
                }
            } else {
                palette.muted
            };
            atlas_icons::draw_icon(
                hdc,
                glyph,
                &button,
                colorref_to_rgb(icon_color),
                window_icon_size,
            );
            hits.push(HitRegion {
                id,
                rect: button,
                action,
            });
        }
        if has_focus
            && keyboard_focus
            && let Some(hit) = hits.iter().rev().find(|hit| Some(hit.id) == focused)
        {
            let inset = px(2.0, scale);
            let ring = RECT {
                left: hit.rect.left + inset,
                top: hit.rect.top + inset,
                right: hit.rect.right - inset,
                bottom: hit.rect.bottom - inset,
            };
            rounded_stroke_width(hdc, &ring, tab_radius, palette.brand, px(1.0, scale).max(1));
        }
        if let Some(drag) = drag
            && drag.moved
        {
            let mut tab_rects: Vec<(usize, RECT)> = hits
                .iter()
                .filter_map(|hit| match hit.action {
                    ShellAction::ActivateTab(index) => Some((index, hit.rect)),
                    _ => None,
                })
                .collect();
            tab_rects.sort_by_key(|(index, _)| *index);
            if let Some((_, first)) = tab_rects.first() {
                let marker_x = if drag.drop_slot == 0 {
                    first.left - px(2.0, scale)
                } else if let Some((_, rect)) = tab_rects.get(drag.drop_slot) {
                    rect.left - px(1.0, scale)
                } else {
                    tab_rects
                        .last()
                        .map(|(_, rect)| rect.right + px(1.0, scale))
                        .unwrap_or(first.left)
                };
                fill(
                    hdc,
                    marker_x,
                    tab_y,
                    marker_x + px(2.0, scale).max(1),
                    tab_y + tab_height,
                    palette.accent,
                );
            }
        }
        fonts.delete();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(path: &str, authenticated: bool) -> ShellStatus {
        ShellStatus {
            path: path.to_owned(),
            theme: "dark".to_owned(),
            name: "Owner Démo".to_owned(),
            role: "owner".to_owned(),
            username: "owner.demo".to_owned(),
            lang: "fr".to_owned(),
            nav: Vec::new(),
            actions: Vec::new(),
            authenticated,
            prefs: ShellPreferences::default(),
        }
    }

    #[test]
    fn native_model_shows_minimal_login_chrome_and_opens_dashboard_tab() {
        let mut login_status = status("/login", false);
        login_status.theme = "light".to_owned();
        let mut model = ShellModel::new(login_status);
        assert!(model.visible);
        assert!(model.minimal);
        assert!(model.tabs.is_empty());
        assert_eq!(model.theme, ShellTheme::Dark);
        assert!(model.apply_status(status("/dashboard", true)));
        assert!(model.visible);
        assert!(!model.minimal);
        assert_eq!(
            model.tabs,
            vec![ShellTab {
                path: "/dashboard".into(),
                title: "Tableau de bord".into(),
                group: None,
            }]
        );
        assert_eq!(model.active, 0);
    }

    #[test]
    fn native_model_tab_lifecycle_and_route_restoration() {
        let mut model = ShellModel::new(status("/dashboard", true));
        assert_eq!(model.new_tab(), "/dashboard");
        assert_eq!(model.tabs.len(), 2);
        assert_eq!(model.active, 1);
        model.apply_status(status("/settings", true));
        assert_eq!(model.tabs[1].title, "Réglages");
        assert_eq!(model.activate_tab(0).as_deref(), Some("/dashboard"));
        assert_eq!(model.close_tab(0).as_deref(), Some("/settings"));
        assert_eq!(model.tabs.len(), 1);
        assert_eq!(model.tabs[0].path, "/settings");
        assert_eq!(model.active, 0);
        model.apply_status(status("/dashboard", true));
        assert_eq!(model.new_tab(), "/dashboard");
        assert!(model.close_tab(0).is_none());
        assert_eq!(model.tabs.len(), 1);
        assert_eq!(model.tabs[0].path, "/dashboard");
        model.reset_tabs();
        assert_eq!(model.tabs.len(), 1);
        assert_eq!(model.active, 0);
    }

    #[test]
    fn hidden_routes_do_not_keep_stale_tabs() {
        for path in [
            "/",
            "/login",
            "/register",
            "/welcome",
            "/auth/callback",
            "/download",
        ] {
            let mut model = ShellModel::new(status("/dashboard", true));
            assert!(model.apply_status(status(path, false)));
            assert!(model.visible, "{path}");
            assert!(model.minimal, "{path}");
            assert!(model.tabs.is_empty(), "{path}");
        }
    }

    #[test]
    fn app_settings_route_selects_the_application_face() {
        assert_eq!(
            route_title("/settings?tab=desktop"),
            "Application de bureau"
        );
        assert_eq!(route_title("/settings"), "Réglages");
        let model = ShellModel::new(status("/settings?tab=desktop", true));
        assert_eq!(model.tabs[0].title, "Application de bureau");
    }

    #[test]
    fn profile_menu_matches_web_account_options_and_sidebar_owns_settings() {
        let profile = profile_menu_entries(&status("/dashboard", true));
        assert!(matches!(
            profile.first(),
            Some(MenuEntry::AccountHeader { title, role, .. })
                if title == "Owner Démo" && role == "Propriétaire"
        ));
        let ids: Vec<_> = profile
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::AccountAction { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(
            ids,
            vec![
                ID_ADD_ACCOUNT,
                ID_LANGUAGE,
                ID_COPY_USERNAME,
                ID_COOKIE_PREFS,
                ID_LOGOUT
            ]
        );
        assert!(profile.iter().any(|entry| matches!(
            entry,
            MenuEntry::AccountAction {
                title,
                subtitle,
                chevron: true,
                ..
            } if title == "Langue" && subtitle == "Français"
        )));
        assert!(profile.iter().any(|entry| matches!(
            entry,
            MenuEntry::AccountAction {
                title,
                danger: true,
                ..
            } if title == "Déconnexion"
        )));
        assert!(!profile.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                id: ID_SETTINGS,
                ..
            }
        )));

        let overflow = overflow_menu_entries();
        assert!(!overflow.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                id: ID_SETTINGS,
                ..
            }
        )));
        assert_eq!(
            menu_result(ID_SETTINGS),
            Some(ShellMenuResult::Navigate(SETTINGS_ROUTE.to_owned()))
        );
    }

    #[test]
    fn native_sidebar_route_metadata_matches_web_navigation() {
        let items = default_nav_items();
        assert!(items.iter().any(|item| item.path == "/dashboard"));
        assert!(!items.iter().any(|item| item.path == "/settings"));
        assert_eq!(nav_glyph("/dashboard"), "\u{E80F}");
        assert_eq!(nav_glyph("/products"), "\u{E7B8}");
        assert_eq!(nav_glyph("/settings"), "\u{E713}");
        assert!(nav_path_active("/products/42", "/products"));
        assert!(nav_path_active("/settings?tab=desktop", "/settings"));
        assert!(!nav_path_active("/dashboard", "/products"));
    }

    #[test]
    fn page_action_metadata_round_trips_in_shell_status() {
        let mut state = status("/products", true);
        state.actions.push(ShellPageAction {
            id: "/products::ajouter-un-produit::1".to_owned(),
            label: "Ajouter un produit".to_owned(),
            primary: true,
        });
        let json = serde_json::to_string(&state).unwrap();
        let parsed: ShellStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.actions, state.actions);
        assert!(parsed.actions[0].primary);
        assert_eq!(parsed.actions[0].label, "Ajouter un produit");
    }

    #[test]
    fn tab_detach_removes_tab_and_keeps_primary_route_valid() {
        let mut model = ShellModel::new(status("/dashboard", true));
        model.new_tab();
        model.new_tab();
        model.tabs[1].path = "/products".to_owned();
        model.tabs[1].title = "Produits & stock".to_owned();
        model.active = 1;
        let detached = model.detach_tab(1).expect("tab should detach");
        assert_eq!(detached.0, "/products");
        assert_eq!(detached.1.as_deref(), Some("/dashboard"));
        assert_eq!(model.tabs.len(), 2);
        assert_eq!(model.tabs[model.active].path, "/dashboard");
    }

    #[test]
    fn detaching_the_last_tab_replaces_it_with_a_valid_dashboard_tab() {
        let mut model = ShellModel::new(status("/dashboard", true));
        model.active = 0;
        let detached = model.detach_tab(0).expect("last tab should detach");
        assert_eq!(detached.0, "/dashboard");
        assert!(detached.1.is_some());
        assert_eq!(model.tabs.len(), 1);
        assert_eq!(model.tabs[0].path, "/dashboard");
    }

    #[test]
    fn active_tab_menu_exposes_window_detach_command() {
        let model = ShellModel::new(status("/dashboard", true));
        let entries = active_tab_menu_entries(&model);
        assert!(entries.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                id: ID_ACTIVE_DETACH_TAB,
                ..
            }
        )));
        assert!(menu_result(ID_ACTIVE_DETACH_TAB).is_none());
    }

    #[test]
    fn account_menu_uses_semantic_tinted_icons_not_flat_monochrome() {
        for theme in [ShellTheme::Light, ShellTheme::Dark] {
            let palette = theme.palette();
            let (blue_bg, blue_fg) = semantic_tint(0, palette);
            let (red_bg, red_fg) = account_action_tint("\u{E7E8}", true, palette);
            let (green_bg, _) = account_action_tint("\u{E710}", false, palette);
            let (violet_bg, _) = account_action_tint("\u{E774}", false, palette);
            assert_ne!(blue_bg, palette.hover);
            assert_ne!(red_bg, palette.hover);
            assert_ne!(red_fg, palette.muted);
            assert_ne!(green_bg, blue_bg);
            assert_ne!(violet_bg, green_bg);
            assert_ne!(blue_fg, palette.muted);
        }
    }

    #[test]
    fn topbar_reserves_room_for_all_quick_actions_before_profile_divider() {
        assert_eq!(QUICK_ACTION_COUNT, 9);
        for scale in [1.0_f64, 1.25, 1.5, 2.0] {
            let pad = px(10.0, scale);
            let tiny_gap = px(2.0, scale);
            let button_size = px(28.0, scale);
            let profile_width =
                px(8.0, scale) * 2 + px(20.0, scale) + px(6.0, scale) + px(112.0, scale);
            let actions_width =
                QUICK_ACTION_COUNT as i32 * (button_size + tiny_gap) + profile_width;
            let width = px(1280.0, scale);
            let controls_left = width - px(40.0, scale) * 3;
            let content_right = controls_left.max(pad);
            let group_left = (content_right - pad - actions_width).max(pad);
            let profile_left = group_left + QUICK_ACTION_COUNT as i32 * (button_size + tiny_gap);
            let profile_right =
                (profile_left + profile_width).min(content_right - px(8.0, scale).max(pad));
            assert!(
                group_left > pad,
                "quick actions must not clamp at scale {scale}"
            );
            assert!(
                profile_left + profile_width <= content_right - pad,
                "profile content must fit before the divider at scale {scale}: left={profile_left}, width={profile_width}, content_right={content_right}, pad={pad}"
            );
            assert!(
                profile_right + px(8.0, scale).max(pad) <= controls_left,
                "profile must keep a clean gap before window controls at scale {scale}"
            );
        }
    }

    #[test]
    fn window_controls_grow_on_maximized_windows_and_shrink_when_snapped() {
        for scale in [1.0_f64, 1.25, 1.5, 2.0] {
            let small = window_control_metrics(px(900.0, scale), scale, false);
            let normal = window_control_metrics(px(1280.0, scale), scale, false);
            let large = window_control_metrics(px(1600.0, scale), scale, false);
            let maximized = window_control_metrics(px(1600.0, scale), scale, true);
            assert!(small.0 < normal.0, "narrow should compact at {scale}");
            assert!(normal.0 < large.0, "wide should grow at {scale}");
            assert!(
                large.0 < maximized.0,
                "maximized should be largest at {scale}"
            );
            assert!(small.1 <= normal.1 && normal.1 <= maximized.1);
            assert!(maximized.0 <= px(52.0, scale));
        }
    }

    #[test]
    fn native_topbar_rejects_page_body_action_pills() {
        let source = include_str!("native_shell.rs");
        let painter = source
            .split("unsafe fn draw_chrome(")
            .nth(1)
            .unwrap_or(source);
        let page_actions = ["model.status", "actions", "iter"].join(".");
        let page_cursor = ["page_action", "cursor"].join("_");
        assert!(!painter.contains(&page_actions));
        assert!(!painter.contains(&page_cursor));
        assert!(!painter.contains("InvokePageAction"));
    }

    #[test]
    fn tab_and_group_actions_are_available_in_overflow_and_right_click_menus() {
        let mut model = ShellModel::new(status("/dashboard", true));
        model.new_tab();
        let entries = active_tab_menu_entries(&model);
        assert!(entries.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                id: ID_ACTIVE_CLOSE_TAB,
                ..
            }
        )));
        assert!(entries.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                id: ID_ACTIVE_NEW_GROUP,
                ..
            }
        )));
        let active = model.active;
        let _group = model.create_group_for_tab(active).expect("group");
        let entries = active_tab_menu_entries(&model);
        assert!(entries.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                id: ID_ACTIVE_GROUP_MENU,
                ..
            }
        )));
        assert!(entries.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                id: ID_ACTIVE_UNGROUP,
                ..
            }
        )));
        assert!(!entries.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                id: ID_ACTIVE_NEW_GROUP,
                ..
            }
        )));
    }

    #[test]
    fn atlas_palette_covers_both_themes() {
        let light = ShellTheme::Light.palette();
        assert_eq!(light.paper, color(255, 255, 255));
        assert_eq!(light.ink, color(15, 23, 42));
        assert_eq!(light.line, color(232, 234, 239));
        assert_eq!(light.accent, color(10, 10, 10));
        assert_eq!(light.brand, color(37, 99, 235));
        let dark = ShellTheme::Dark.palette();
        assert_eq!(dark.paper, color(24, 24, 27));
        assert_eq!(dark.ink, color(228, 228, 231));
        assert_eq!(dark.line, color(48, 48, 54));
        assert_eq!(dark.accent, color(228, 228, 231));
        assert_eq!(dark.brand, color(96, 165, 250));
    }

    #[test]
    fn tabs_can_be_reordered_and_the_active_tab_follows() {
        let mut model = ShellModel::new(status("/dashboard", true));
        model.new_tab();
        model.apply_status(status("/products", true));
        model.new_tab();
        model.apply_status(status("/settings?tab=desktop", true));
        assert_eq!(
            model
                .tabs
                .iter()
                .map(|tab| tab.path.as_str())
                .collect::<Vec<_>>(),
            vec!["/dashboard", "/products", "/settings?tab=desktop"]
        );
        assert!(model.move_tab(0, 3));
        assert_eq!(model.active, 1);
        assert_eq!(model.tabs[0].path, "/products");
        assert_eq!(model.tabs[1].path, "/settings?tab=desktop");
        assert_eq!(model.tabs[2].path, "/dashboard");
        model.activate_tab(0);
        assert!(model.move_tab(0, 2));
        assert_eq!(model.active, 1);
        assert_eq!(model.tabs[1].path, "/products");
    }

    #[test]
    fn tabs_can_be_grouped_ungrouped_and_pruned() {
        let mut model = ShellModel::new(status("/dashboard", true));
        model.new_tab();
        model.apply_status(status("/products", true));
        assert_eq!(model.create_group_for_tab(0), Some(0));
        assert_eq!(model.create_group_for_tab(1), Some(1));
        assert_eq!(model.groups[0].name, "Groupe 1");
        assert_eq!(model.groups[1].color, 1);
        assert!(model.assign_group(1, Some(0)));
        assert_eq!(model.tabs[1].group, Some(0));
        assert_eq!(model.close_tab(1).as_deref(), Some("/dashboard"));
        assert_eq!(model.groups.len(), 1);
        assert!(model.assign_group(0, None));
        model.prune_groups();
        assert!(model.groups.is_empty());
    }

    #[test]
    fn shell_preferences_control_new_tab_destination_and_roundtrip() {
        let mut model = ShellModel::new(status("/dashboard", true));
        model.status.prefs.new_tab = "products".to_owned();
        assert_eq!(model.new_tab(), "/products");
        let parsed: ShellStatus = serde_json::from_str(
            r#"{"path":"/dashboard","theme":"light","prefs":{"compactTabs":true,"wheelCyclesTabs":false,"newTab":"settings"}}"#,
        )
        .unwrap();
        assert!(parsed.prefs.compact_tabs);
        assert!(!parsed.prefs.wheel_cycles_tabs);
        assert_eq!(parsed.prefs.new_tab_path(), SETTINGS_ROUTE);
        assert!(ShellPreferences::default().wheel_cycles_tabs);
    }

    #[test]
    fn collapsed_groups_render_as_one_pill_and_dissolve_restores_members() {
        let mut model = ShellModel::new(status("/dashboard", true));
        model.new_tab();
        model.apply_status(status("/products", true));
        let group = model.create_group_for_tab(0).expect("group");
        assert!(model.assign_group(1, Some(group)));
        assert_eq!(visible_tab_indices(&model), vec![0, 1]);
        assert!(model.toggle_group(group));
        assert_eq!(visible_tab_indices(&model), vec![0]);
        assert!(model.toggle_group(group));
        assert_eq!(visible_tab_indices(&model), vec![0, 1]);
        assert!(model.set_group_color(group, 2));
        assert_eq!(model.groups[0].color, 2);
        assert!(model.dissolve_group(group));
        assert!(model.groups.is_empty());
        assert!(model.tabs.iter().all(|tab| tab.group.is_none()));
    }

    #[test]
    fn chrome_is_native_not_javascript() {
        let source = include_str!("native_shell.rs");
        assert!(source.contains("CreateWindowExW"));
        assert!(source.contains("DrawTextW"));
        assert!(source.contains("atlas-icon-light.png"));
        assert!(source.contains("atlas-icon-dark.png"));
        assert!(source.contains("HIT_LOGIN_LANGUAGE"));
        assert!(source.contains("fn open_logout_confirm_menu"));
    }

    #[test]
    fn embedded_png_brand_assets_decode_and_follow_theme() {
        let light = atlas_logo_image(ShellTheme::Light).expect("light PNG logo");
        let dark = atlas_logo_image(ShellTheme::Dark).expect("dark PNG logo");
        assert_eq!((light.width, light.height), (253, 253));
        assert_eq!((dark.width, dark.height), (253, 253));
        assert_ne!(light.rgba, dark.rgba);
        assert!(light.rgba.chunks_exact(4).any(|pixel| pixel[3] == 255));
    }

    #[test]
    fn keyboard_shortcuts_map_to_native_shell_actions() {
        assert_eq!(
            shortcut_action(b'K' as u16, true, false, false),
            Some(ShellAction::Search)
        );
        assert_eq!(
            shortcut_action(b'T' as u16, true, false, false),
            Some(ShellAction::NewTab)
        );
        assert_eq!(
            shortcut_action(b'W' as u16, true, false, false),
            Some(ShellAction::CloseActiveTab)
        );
        assert_eq!(
            shortcut_action(VK_TAB.0, true, false, true),
            Some(ShellAction::SelectPreviousTab)
        );
        assert_eq!(
            shortcut_action(VK_TAB.0, true, false, false),
            Some(ShellAction::SelectNextTab)
        );
        assert_eq!(
            shortcut_action(VK_F5.0, false, false, false),
            Some(ShellAction::Reload)
        );
        assert_eq!(
            shortcut_action(b'3' as u16, true, false, false),
            Some(ShellAction::ActivateTab(2))
        );
        assert_eq!(
            shortcut_action(0xBC, true, false, false),
            Some(ShellAction::Navigate(SETTINGS_ROUTE.to_owned()))
        );
    }

    #[test]
    fn focus_loss_messages_dismiss_native_menus() {
        assert!(menu_should_dismiss(WM_ACTIVATEAPP, 0));
        assert!(!menu_should_dismiss(WM_ACTIVATEAPP, 1));
        assert!(!menu_should_dismiss(WM_KILLFOCUS, 0));
        assert!(!menu_should_dismiss(WM_CAPTURECHANGED_MSG, 0));
        assert!(!menu_should_dismiss(WM_PAINT, 0));
    }

    #[test]
    fn dpi_scaling_keeps_hairlines_and_menu_metrics_crisp() {
        assert_eq!(px(1.0, 1.0), 1);
        assert_eq!(px(1.0, 1.25), 1);
        assert_eq!(px(1.0, 1.5), 2);
        assert_eq!(px(1.0, 2.0), 2);
        let entries = vec![MenuEntry::Action {
            id: ID_HOME,
            label: "Accueil".to_owned(),
            icon: None,
        }];
        let context = MenuContext::new(entries, ShellTheme::Dark.palette(), 1.5);
        assert_eq!(context.scale, 1.5);
        assert_eq!(context.width, px(MENU_WIDTH_LOGICAL, 1.5));
        assert!(context.height > px(34.0, 1.5));
    }

    #[test]
    fn toolbar_actions_share_one_row_and_never_overlap() {
        for scale in [1.0_f64, 1.25, 1.5, 2.0] {
            let height = px(TOOLBAR_HEIGHT_LOGICAL, scale);
            let button_size = px(28.0, scale);
            let gap = px(2.0, scale);
            let button_top = ((height - button_size) / 2).max(0);
            let mut cursor = px(800.0, scale);
            let mut previous_right = i32::MIN;
            for _ in 0..8 {
                let rect = action_button_rect(cursor, button_top, button_size);
                assert_eq!(rect.top, button_top, "scale {scale}");
                assert_eq!(rect.bottom, button_top + button_size, "scale {scale}");
                assert!(rect.left >= previous_right, "scale {scale}");
                previous_right = rect.right;
                cursor = rect.right + gap;
            }
            let profile = action_button_rect(cursor, button_top, button_size);
            assert_eq!(profile.top, button_top, "profile pill aligned at {scale}");
            assert_eq!(profile.bottom, button_top + button_size);
        }
    }

    #[test]
    fn native_menu_palettes_change_with_the_active_shell_theme() {
        let light = ShellTheme::Light.palette();
        let dark = ShellTheme::Dark.palette();
        assert_eq!(light.background, color(244, 245, 247));
        assert_eq!(dark.background, color(17, 17, 19));
        assert_ne!(light.paper, dark.paper);
        assert_ne!(light.ink, dark.ink);
        assert_ne!(
            notification_tone_colors(NotificationTone::Danger, light).0,
            notification_tone_colors(NotificationTone::Danger, dark).0
        );
        assert_ne!(danger_color(light), danger_color(dark));
    }
}

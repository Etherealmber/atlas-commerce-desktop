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
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, ClientToScreen,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateRoundRectRgn,
    CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    FF_DONTCARE, FillRect, GetStockObject, GetTextExtentPoint32W, HBRUSH, HDC, HFONT, HGDIOBJ,
    InvalidateRect, NULL_BRUSH, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, RoundRect, SRCCOPY,
    SelectObject, SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DLGC_WANTALLKEYS,
    DLGC_WANTARROWS, DLGC_WANTTAB, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, IDC_ARROW, IsWindow,
    LoadCursorW, MSG, RegisterClassExW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOWNA, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_ERASEBKGND, WM_GETDLGCODE, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_SETFOCUS,
    WM_SIZE, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

pub const TOOLBAR_HEIGHT_LOGICAL: f64 = 40.0;
pub const TOOLBAR_CLASS: &str = "AtlasNativeShellTabs";
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const GWLP_USERDATA_INDEX: windows::Win32::UI::WindowsAndMessaging::WINDOW_LONG_PTR_INDEX =
    windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA;

const ID_NEW_TAB: u32 = 100;
const ID_RESET_TABS: u32 = 101;
const ID_HOME: u32 = 102;
const ID_SETTINGS: u32 = 103;
const ID_RELOAD: u32 = 104;
const ID_LOGOUT: u32 = 115;
const SETTINGS_ROUTE: &str = "/settings?tab=app";
const MENU_WIDTH_LOGICAL: f64 = 276.0;

const HIT_TAB_BASE: u32 = 1;
const HIT_CLOSE_BASE: u32 = 1000;
const HIT_NEW_TAB: u32 = 2000;
const HIT_HOME: u32 = 2001;
const HIT_SETTINGS: u32 = 2002;
const HIT_RELOAD: u32 = 2003;
const HIT_OVERFLOW: u32 = 2004;
const HIT_PROFILE: u32 = 2005;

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
            },
            Self::Dark => Palette {
                paper: color(24, 24, 27),
                ink: color(228, 228, 231),
                muted: color(161, 161, 170),
                line: color(48, 48, 54),
                hover: color(39, 39, 42),
                background: color(17, 17, 19),
                accent: color(228, 228, 231),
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
}

const fn color(red: u8, green: u8, blue: u8) -> COLORREF {
    COLORREF((red as u32) | ((green as u32) << 8) | ((blue as u32) << 16))
}

/// Non-secret status reported by the preload. It never contains a token,
/// password, OTP, or vault material.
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
    pub authenticated: bool,
}

impl Default for ShellStatus {
    fn default() -> Self {
        Self {
            path: "/".to_owned(),
            theme: "light".to_owned(),
            name: String::new(),
            role: String::new(),
            authenticated: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellTab {
    pub path: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellModel {
    pub status: ShellStatus,
    pub theme: ShellTheme,
    pub visible: bool,
    pub tabs: Vec<ShellTab>,
    pub active: usize,
}

impl ShellModel {
    pub fn new(status: ShellStatus) -> Self {
        let mut model = Self {
            status: ShellStatus::default(),
            theme: ShellTheme::default(),
            visible: false,
            tabs: Vec::new(),
            active: 0,
        };
        model.apply_status(status);
        model
    }

    /// Applies a non-secret route/theme/profile report. Returns true when the
    /// toolbar visibility changed and the WebView bounds must be re-laid-out.
    pub fn apply_status(&mut self, status: ShellStatus) -> bool {
        let was_visible = self.visible;
        self.theme = ShellTheme::from_label(&status.theme);
        let path = status.path.clone();
        let visible = !is_chrome_hidden_route(&path);
        self.status = status;
        if !visible {
            self.visible = false;
            self.tabs.clear();
            self.active = 0;
            return was_visible != self.visible;
        }
        let title = route_title(&path);
        let tab = ShellTab { path, title };
        if self.tabs.is_empty() {
            self.tabs.push(tab);
            self.active = 0;
        } else if self.tabs.len() == 1 {
            self.tabs[0] = tab;
            self.active = 0;
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
            self.tabs[self.active] = tab;
        }
        self.visible = true;
        was_visible != self.visible
    }

    pub fn new_tab(&mut self) -> String {
        let path = "/dashboard".to_owned();
        self.tabs.push(ShellTab {
            title: route_title(&path),
            path: path.clone(),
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
            });
        self.tabs = vec![current];
        self.active = 0;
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
        closing_active.then(|| self.tabs[self.active].path.clone())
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
    if path == "/settings" && raw_path.contains("tab=app") {
        return "Paramètres de l’application".to_owned();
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
    OpenOverflow,
    OpenProfile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    Status(ShellStatus),
    Action(ShellAction),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellMenuResult {
    NewTab,
    ResetTabs,
    Navigate(String),
    Reload,
    Logout,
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
}

struct ToolbarContext {
    model: Mutex<ShellModel>,
    ui: Mutex<UiLayout>,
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
        Ok(Self { hwnd, context })
    }

    pub fn visible(&self) -> bool {
        lock(&self.context.model).visible
    }

    pub fn tab_count(&self) -> usize {
        lock(&self.context.model).tabs.len()
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, true);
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

    pub fn update_status(&self, status: ShellStatus) -> bool {
        let mut model = lock(&self.context.model);
        let was_visible = model.visible;
        model.apply_status(status);
        let visible = model.visible;
        let changed = was_visible != visible;
        drop(model);
        unsafe {
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
        }
        self.invalidate();
        changed
    }

    pub fn resize(&self, width_px: i32, height_px: i32, scale: f64) {
        let scale = scale.max(0.5);
        {
            let mut ui = lock(&self.context.ui);
            ui.width = width_px.max(1);
            ui.height = height_px.max(1);
            ui.scale = scale;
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
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub fn open_overflow_menu(&self) -> Option<ShellMenuResult> {
        let command = unsafe {
            show_custom_menu(
                self.hwnd,
                &self.context,
                ShellAction::OpenOverflow,
                overflow_menu_entries(),
            )
        }?;
        menu_result(command)
    }

    pub fn open_profile_menu(&self) -> Option<ShellMenuResult> {
        let status = lock(&self.context.model).status.clone();
        let command = unsafe {
            show_custom_menu(
                self.hwnd,
                &self.context,
                ShellAction::OpenProfile,
                profile_menu_entries(&status),
            )
        }?;
        menu_result(command)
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

fn settings_entry() -> MenuEntry {
    MenuEntry::Action {
        id: ID_SETTINGS,
        label: "Paramètres de l’application".to_owned(),
        icon: Some("\u{E713}"),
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
        settings_entry(),
        MenuEntry::Separator,
        MenuEntry::Action {
            id: ID_RELOAD,
            label: "Recharger la fenêtre".to_owned(),
            icon: Some("\u{E72C}"),
        },
    ]
}

fn profile_menu_entries(status: &ShellStatus) -> Vec<MenuEntry> {
    let name = if status.name.trim().is_empty() {
        "Compte Atlas".to_owned()
    } else {
        status.name.clone()
    };
    let subtitle = if status.role.trim().is_empty() {
        "Session Atlas".to_owned()
    } else {
        status.role.clone()
    };
    vec![
        MenuEntry::Header {
            initials: initials_for(&name),
            title: name,
            subtitle,
        },
        MenuEntry::Separator,
        settings_entry(),
        MenuEntry::Separator,
        MenuEntry::Action {
            id: ID_LOGOUT,
            label: "Fermer la session".to_owned(),
            icon: None,
        },
    ]
}

fn menu_result(command: u32) -> Option<ShellMenuResult> {
    match command {
        ID_NEW_TAB => Some(ShellMenuResult::NewTab),
        ID_RESET_TABS => Some(ShellMenuResult::ResetTabs),
        ID_HOME => Some(ShellMenuResult::Navigate("/dashboard".to_owned())),
        ID_SETTINGS => Some(ShellMenuResult::Navigate(SETTINGS_ROUTE.to_owned())),
        ID_RELOAD => Some(ShellMenuResult::Reload),
        ID_LOGOUT => Some(ShellMenuResult::Logout),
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
        let width = px(MENU_WIDTH_LOGICAL, scale);
        let (item_rects, height) = layout_menu_items(&entries, width, scale);
        let selected = entries
            .iter()
            .position(|entry| matches!(entry, MenuEntry::Action { .. }));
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
                (matches!(self.entries[index], MenuEntry::Action { .. })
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
            if matches!(self.entries[index as usize], MenuEntry::Action { .. }) {
                self.selected = Some(index as usize);
                self.keyboard_focus = true;
                self.hovered = None;
                return;
            }
        }
    }

    fn choose_selected(&mut self) {
        if let Some(MenuEntry::Action { id, .. }) =
            self.selected.and_then(|index| self.entries.get(index))
        {
            self.result = Some(*id);
            self.closed = true;
        }
    }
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

unsafe fn show_custom_menu(
    owner: HWND,
    owner_context: &ToolbarContext,
    open_action: ShellAction,
    entries: Vec<MenuEntry>,
) -> Option<u32> {
    unsafe {
        let (palette, scale, anchor) = {
            let palette = lock(&owner_context.model).theme.palette();
            let ui = lock(&owner_context.ui);
            (
                palette,
                ui.scale,
                ui.hits
                    .iter()
                    .rev()
                    .find(|hit| hit.action == open_action)
                    .map(|hit| hit.rect),
            )
        };
        let mut menu = Box::new(MenuContext::new(entries, palette, scale));
        let menu_ptr = (&mut *menu) as *mut MenuContext;
        let width = (*menu_ptr).width;
        let height = (*menu_ptr).height;
        let mut point = POINT { x: 0, y: 0 };
        if let Some(rect) = anchor {
            point.x = rect.right;
            point.y = rect.bottom + px(4.0, scale);
        } else {
            let _ = GetCursorPos(&mut point);
        }
        let _ = ClientToScreen(owner, &mut point);
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(width);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(height);
        let x = (point.x - width).clamp(vx, (vx + vw - width).max(vx));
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
        let radius = px(8.0, scale);
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius * 2, radius * 2);
        let _ = SetWindowRgn(hwnd, Some(region), true);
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
                if let Some(index) = context.action_at(x, y)
                    && let MenuEntry::Action { id, .. } = &context.entries[index]
                {
                    context.result = Some(*id);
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
        rounded_stroke(memory, &border, px(8.0, scale), palette.line);
        for (index, entry) in context.entries.iter().enumerate() {
            let rect = context.item_rects[index];
            match entry {
                MenuEntry::Header {
                    title,
                    subtitle,
                    initials,
                } => {
                    let avatar = px(32.0, scale);
                    let avatar_rect = RECT {
                        left: rect.left + px(10.0, scale),
                        top: rect.top + (rect.bottom - rect.top - avatar) / 2,
                        right: rect.left + px(10.0, scale) + avatar,
                        bottom: rect.top + (rect.bottom - rect.top - avatar) / 2 + avatar,
                    };
                    rounded_fill(memory, &avatar_rect, avatar / 2, palette.hover);
                    rounded_stroke(memory, &avatar_rect, avatar / 2, palette.line);
                    text(
                        memory,
                        initials,
                        &avatar_rect,
                        fonts.small,
                        palette.ink,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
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
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint(hwnd, context);
                LRESULT(0)
            }
            WM_SIZE => {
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
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_GETDLGCODE => LRESULT((DLGC_WANTALLKEYS | DLGC_WANTARROWS | DLGC_WANTTAB) as isize),
            WM_LBUTTONDOWN => {
                let (x, y) = mouse_position(lparam);
                if let Some(id) = hit_test(context, x, y).map(|hit| hit.id) {
                    let mut ui = lock(&context.ui);
                    ui.focused = Some(id);
                    ui.has_focus = true;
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
                let id = hit_test(context, x, y).map(|hit| hit.id);
                let changed = {
                    let mut ui = lock(&context.ui);
                    let changed = ui.hovered != id;
                    ui.hovered = id;
                    changed
                };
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
                LRESULT(0)
            }
            WM_KEYDOWN => {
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
                if let Some(action) = hit_test(context, x, y).map(|hit| hit.action.clone()) {
                    let _ = context.events.send(ShellEvent::Action(action));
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
            (ui.scale, ui.hovered, ui.focused, ui.has_focus)
        });
        let (scale, hovered, focused, has_focus) = ui;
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
            memory, &model, palette, width, height, scale, hovered, focused, has_focus, &mut hits,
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
        let _ = RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius * 2,
            radius * 2,
        );
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

unsafe fn rounded_stroke(hdc: HDC, rect: &RECT, radius: i32, color: COLORREF) {
    unsafe { rounded_stroke_width(hdc, rect, radius, color, 1) };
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
            CLEARTYPE_QUALITY,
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
    hits: &mut Vec<HitRegion>,
) {
    unsafe {
        let fonts = Fonts::new(scale);
        let pad = px(10.0, scale);
        let tiny_gap = px(2.0, scale);
        let button_size = px(28.0, scale);
        let plus_size = px(30.0, scale);
        let tab_height = px(30.0, scale);
        let tab_gap = px(2.0, scale);
        let tab_radius = px(4.0, scale);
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
        let action_count = 4; // home, settings, refresh, overflow
        let actions_width = action_count * (button_size + action_gap) + profile_width;
        let group_left = (width - pad - actions_width).max(pad);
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
        let available = (strip_right - pad).max(1);
        let tab_count = model.tabs.len().max(1) as i32;
        let tab_width = if model.tabs.is_empty() {
            0
        } else {
            ((available - plus_size - tab_gap - tab_gap * (tab_count - 1)) / tab_count)
                .clamp(px(72.0, scale), px(200.0, scale))
        };
        let mut x = pad;
        for (index, tab) in model.tabs.iter().enumerate() {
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
            let tab_hovered = hovered == Some(tab_id) || hovered == Some(close_id);
            if active {
                rounded_fill(hdc, &rect, tab_radius, palette.background);
                rounded_stroke(hdc, &rect, tab_radius, palette.line);
                let accent_h = px(2.0, scale).max(1);
                fill(
                    hdc,
                    rect.left + px(4.0, scale),
                    rect.bottom - accent_h,
                    rect.right - px(4.0, scale),
                    rect.bottom,
                    palette.accent,
                );
            } else if tab_hovered {
                rounded_fill(hdc, &rect, tab_radius, palette.hover);
            }
            let closable = model.tabs.len() > 1;
            let text_rect = RECT {
                left: rect.left + px(9.0, scale),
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
            (
                HIT_HOME,
                "\u{E80F}",
                ShellAction::Navigate("/dashboard".to_owned()),
            ),
            (
                HIT_SETTINGS,
                "\u{E713}",
                ShellAction::Navigate(SETTINGS_ROUTE.to_owned()),
            ),
            (HIT_RELOAD, "\u{E72C}", ShellAction::Reload),
            (HIT_OVERFLOW, "\u{E712}", ShellAction::OpenOverflow),
        ];
        for (id, glyph, action) in quick {
            let button = RECT {
                left: action_x,
                top: button_top,
                right: action_x + button_size,
                bottom: button_top + button_size,
            };
            if hovered == Some(id) {
                rounded_fill(hdc, &button, tab_radius, palette.hover);
            }
            let icon_rect = RECT {
                left: button.left,
                top: button.top,
                right: button.right,
                bottom: button.bottom,
            };
            text(
                hdc,
                glyph,
                &icon_rect,
                fonts.icons,
                if hovered == Some(id) {
                    palette.ink
                } else {
                    palette.muted
                },
                centered,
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
            right: (action_x + profile_width).min(width - px(2.0, scale)),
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
        rounded_fill(hdc, &avatar_rect, avatar_size / 2, palette.hover);
        rounded_stroke(hdc, &avatar_rect, avatar_size / 2, palette.line);
        let initials = initials_for(&display_name);
        text(
            hdc,
            &initials,
            &avatar_rect,
            fonts.small,
            palette.ink,
            centered,
        );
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
        if has_focus && let Some(hit) = hits.iter().rev().find(|hit| Some(hit.id) == focused) {
            let inset = px(2.0, scale);
            let ring = RECT {
                left: hit.rect.left + inset,
                top: hit.rect.top + inset,
                right: hit.rect.right - inset,
                bottom: hit.rect.bottom - inset,
            };
            rounded_stroke_width(
                hdc,
                &ring,
                tab_radius,
                palette.accent,
                px(1.5, scale).max(1),
            );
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
            authenticated,
        }
    }

    #[test]
    fn native_model_hides_on_login_and_opens_dashboard_tab() {
        let mut model = ShellModel::new(status("/login", false));
        assert!(!model.visible);
        assert!(model.tabs.is_empty());
        assert_eq!(model.theme, ShellTheme::Dark);
        assert!(model.apply_status(status("/dashboard", true)));
        assert!(model.visible);
        assert_eq!(
            model.tabs,
            vec![ShellTab {
                path: "/dashboard".into(),
                title: "Tableau de bord".into()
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
            assert!(!model.visible, "{path}");
            assert!(model.tabs.is_empty(), "{path}");
        }
    }

    #[test]
    fn app_settings_route_selects_the_application_face() {
        assert_eq!(
            route_title("/settings?tab=app"),
            "Paramètres de l’application"
        );
        assert_eq!(route_title("/settings"), "Réglages");
        let model = ShellModel::new(status("/settings?tab=app", true));
        assert_eq!(model.tabs[0].title, "Paramètres de l’application");
    }

    #[test]
    fn profile_and_overflow_menus_share_one_settings_destination() {
        for entries in [
            profile_menu_entries(&status("/dashboard", true)),
            overflow_menu_entries(),
        ] {
            let settings: Vec<_> = entries
                .iter()
                .filter_map(|entry| match entry {
                    MenuEntry::Action { id, label, .. } if *id == ID_SETTINGS => {
                        Some((*id, label.as_str()))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(settings.len(), 1);
            assert_eq!(settings[0], (ID_SETTINGS, "Paramètres de l’application"));
            for entry in entries {
                if let MenuEntry::Action { label, .. } = entry {
                    let lower = label.to_lowercase();
                    assert!(!lower.contains("mise à jour"), "{lower}");
                    assert!(!lower.contains("démarrer atlas"), "{lower}");
                    assert!(!lower.contains("mise à jour automatique"), "{lower}");
                }
            }
        }
        assert_eq!(
            menu_result(ID_SETTINGS),
            Some(ShellMenuResult::Navigate(SETTINGS_ROUTE.to_owned()))
        );
    }

    #[test]
    fn atlas_palette_covers_both_themes() {
        let light = ShellTheme::Light.palette();
        assert_eq!(light.paper, color(255, 255, 255));
        assert_eq!(light.ink, color(15, 23, 42));
        assert_eq!(light.line, color(232, 234, 239));
        assert_eq!(light.accent, color(10, 10, 10));
        let dark = ShellTheme::Dark.palette();
        assert_eq!(dark.paper, color(24, 24, 27));
        assert_eq!(dark.ink, color(228, 228, 231));
        assert_eq!(dark.line, color(48, 48, 54));
        assert_eq!(dark.accent, color(228, 228, 231));
    }

    #[test]
    fn chrome_is_native_not_javascript() {
        let source = include_str!("native_shell.rs");
        assert!(source.contains("CreateWindowExW"));
        assert!(source.contains("DrawTextW"));
    }
}

#![cfg_attr(windows, windows_subsystem = "windows")]

mod form;
mod icon;
#[cfg(target_os = "linux")]
mod launcher;
mod realm;
mod settings;
mod store;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    Animation, AnimationExt, App, Bounds, Context, Decorations, Div, FocusHandle, FontWeight,
    Image, ImageFormat, KeyDownEvent, MouseButton, ScrollHandle, Stateful, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, img, prelude::*, px, rgb, size,
};
use realm::{Realm, Scan};

const CONFIG: &str = "realms.toml";
const STATE: &str = ".hearthstoned/state.toml";

struct Picker {
    dir: PathBuf,
    realms: Vec<Realm>,
    selected: usize,
    /// Set while a scan runs; true once it has moved on to the wider network.
    scanning: Option<bool>,
    /// Stops the running scan.
    scan_cancel: Arc<AtomicBool>,
    /// The highlighted choice, while the settings are open.
    settings: Option<usize>,
    /// Whether "Yes" is highlighted when asking to scan.
    consent_yes: bool,
    message: String,
    /// The "add realm" form, while it is open.
    form: Option<form::Form>,
    /// By host; absent while the check is still running.
    online: HashMap<String, bool>,
    state: store::State,
    /// How many realms the scan found.
    lan_found: usize,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// Downloaded icons by realm host.
    icons: HashMap<String, Arc<Image>>,
}

impl Picker {
    /// `dir` holds the configuration, the icon cache and the game.
    fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let file = dir.join(CONFIG);
        // A new install has no file yet; adding or finding a realm creates it.
        let config = std::fs::read_to_string(&file)
            .or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(String::new()),
                _ => Err(e),
            })
            .map_err(|e| e.to_string())
            .and_then(|text| realm::parse(&text).map_err(|e| e.to_string()));
        let (mut realms, message) = match config {
            Ok((realms, bad)) if bad.is_empty() => (realms, String::new()),
            Ok((realms, bad)) => (
                realms,
                format!("realms.toml: ignored invalid realms: {}", bad.join(", ")),
            ),
            Err(e) => (Vec::new(), format!("Cannot load realms.toml: {e}")),
        };
        realm::sort(&mut realms);

        Self {
            online: HashMap::new(),
            state: store::State::load(&dir.join(STATE)),
            dir,
            realms,
            selected: 0,
            scanning: None,
            scan_cancel: Arc::default(),
            settings: None,
            consent_yes: false,
            message,
            form: None,
            lan_found: 0,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            icons: HashMap::new(),
        }
    }

    /// Starts the background work: downloading icons and scanning the network.
    fn start(&mut self, cx: &mut Context<Self>) {
        for host in self.realms.iter().map(|r| r.host.clone()) {
            self.load_icon(host, cx);
        }
        let hosts: Vec<String> = self.realms.iter().map(|r| r.host.clone()).collect();
        self.state.forget_unlisted(&hosts);
        self.check(hosts, cx);

        self.start_scan(cx);
    }

    /// Replaces any running scan with one that follows the current setting.
    fn start_scan(&mut self, cx: &mut Context<Self>) {
        self.scan_cancel.store(true, Ordering::Relaxed);
        self.scan_cancel = Arc::default();
        self.scanning = None;
        self.lan_found = 0;
        // The nearby addresses go first, so their realms show up without waiting for the rest.
        let passes: &[bool] = match self.state.scan {
            None | Some(Scan::Off) => return,
            Some(Scan::Local) => &[false],
            Some(Scan::Wide) => &[false, true],
        };
        self.scanning = Some(false);
        let cancel = self.scan_cancel.clone();
        cx.spawn(async move |this, cx| {
            for &wide in passes {
                let flag = cancel.clone();
                let found = cx
                    .background_executor()
                    .spawn(async move { realm::scan_lan(wide, &flag) })
                    .await;
                // Fails only if the window is already gone.
                let more = this.update(cx, |this, cx| {
                    if cancel.load(Ordering::Relaxed) {
                        return false;
                    }
                    cx.notify();
                    match found {
                        Ok(found) => {
                            this.add_found(found);
                            this.scanning = passes.last().filter(|&&last| last != wide).copied();
                        }
                        Err(e) => {
                            this.message = format!("LAN scan failed: {e}");
                            this.scanning = None;
                        }
                    }
                    this.scanning.is_some()
                });
                if !more.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn add_found(&mut self, found: Vec<Realm>) {
        self.lan_found += found.len();
        // Keep the "add realm" row selected if it was.
        let on_add = self.selected == self.realms.len();
        for realm in found {
            self.discovered(realm);
        }
        if on_add {
            self.selected = self.realms.len();
        }
        self.save_state();
    }

    /// Saves a realm the scan found, unless the user removed it earlier.
    fn discovered(&mut self, realm: Realm) {
        if self.state.hidden.contains(&realm.host) {
            return;
        }
        self.state.seen(&realm.host);
        self.online.insert(realm.host.clone(), true);
        if self.realms.iter().any(|r| r.host == realm.host) {
            return;
        }
        let file = self.dir.join(CONFIG);
        if let Err(e) = store::save_realm(&file, None, &realm.name, &realm.host, "", true) {
            self.message = e;
        }
        // The selection follows its realm, not its position.
        let selected = self.realms.get(self.selected).map(|r| r.host.clone());
        self.realms.push(realm);
        realm::sort(&mut self.realms);
        if let Some(host) = selected {
            self.selected = self.realms.iter().position(|r| r.host == host).unwrap_or(0);
        }
    }

    /// Updates the online indicators, and removes realms that have been gone too long.
    fn check(&self, hosts: Vec<String>, cx: &mut Context<Self>) {
        let checks = cx
            .background_executor()
            .spawn(async move { realm::check(hosts) });
        cx.spawn(async move |this, cx| {
            let results = checks.await;
            let _ = this.update(cx, |this, cx| {
                this.apply_checks(results);
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_checks(&mut self, results: Vec<(String, bool)>) {
        // A single re-check after an edit says nothing about this computer's connection,
        // so it can start a realm's week but not end it.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let expired = self.state.expired(&results, now);
        self.online.extend(results);
        let mut removed = Vec::new();
        for host in expired {
            match store::remove_realm(&self.dir.join(CONFIG), &host) {
                Ok(()) => {
                    if let Some(i) = self.realms.iter().position(|r| r.host == host) {
                        removed.push(self.realms.remove(i).name);
                    }
                }
                Err(e) => self.message = e,
            }
        }
        if !removed.is_empty() {
            self.selected = self.selected.min(self.realms.len());
            self.message = format!("Removed after 7 days offline: {}", removed.join(", "));
        }
        self.save_state();
    }

    fn save_state(&mut self) {
        if let Err(e) = self.state.save(&self.dir.join(STATE)) {
            self.message = format!("Cannot save .hearthstoned/state.toml: {e}");
        }
    }

    fn load_icon(&self, host: String, cx: &mut Context<Self>) {
        let cache = self.dir.join(".hearthstoned");
        let fetch = cx.background_executor().spawn({
            let host = host.clone();
            async move { icon::fetch(&host, &cache) }
        });
        cx.spawn(async move |this, cx| {
            // Without an icon the row keeps showing the realm's initial.
            if let Some(image) = fetch.await {
                let _ = this.update(cx, |this, cx| {
                    this.icons.insert(host, Arc::new(image));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(realm) = self.realms.get(index) else {
            return;
        };
        let result = if self.dir.join("Wow.exe").is_file() {
            realm::write_realmlist(&self.dir, &realm.host).map_err(|e| e.to_string())
        } else {
            Err("Wow.exe not found. Put this program in the game folder.".into())
        };
        match result {
            Ok(()) => cx.quit(),
            Err(e) => {
                self.message = e;
                cx.notify();
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.state.scan.is_none() {
            return self.consent_key(event, cx);
        }
        if self.form.is_some() {
            return self.form_key(event, cx);
        }
        if self.settings.is_some() {
            return self.settings_key(event, cx);
        }
        match event.keystroke.key.as_str() {
            "up" => self.selected = self.selected.saturating_sub(1),
            // The row after the last realm is "add realm".
            "down" => self.selected = (self.selected + 1).min(self.realms.len()),
            "enter" if self.selected == self.realms.len() => self.open_form(cx),
            "enter" => self.pick(self.selected, cx),
            "e" | "f2" => self.open_edit(self.selected, cx),
            "s" => self.open_settings(cx),
            "escape" => cx.quit(),
            _ => return,
        }
        // Or a key that opens the form would also be typed into it.
        cx.stop_propagation();
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }
}

// Slate stone and the blue glow of a hearthstone.
const GROUND: u32 = 0x121417;
const SURFACE: u32 = 0x1a1d22;
const LINE: u32 = 0x2a2f37;
const TEXT: u32 = 0xe7e9ec;
const MUTED: u32 = 0x858d99;
const GLOW: u32 = 0x55b7e6;
const ERROR: u32 = 0xf07f72;
const ONLINE: u32 = 0x6cc98a;
const CLOSE: u32 = 0xc42b1c;

const MONO: &str = if cfg!(windows) {
    "Consolas"
} else {
    "Noto Sans Mono"
};

static LOGO: LazyLock<Arc<Image>> = LazyLock::new(|| {
    let svg = include_bytes!("../assets/logo.svg").to_vec();
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg))
});

/// Some Linux compositors (GNOME) draw no window frame, so we draw the title bar ourselves.
fn titlebar(window: &Window) -> Div {
    let button = |id: &'static str, label: &'static str, hover: u32| -> Stateful<Div> {
        div()
            .id(id)
            .w(px(40.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(MUTED))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(hover)).text_color(rgb(TEXT)))
            .child(label)
    };
    let controls = window.window_controls();

    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(px(36.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .text_sm()
                .child(img(LOGO.clone()).size(px(18.)))
                .child("Hearthstoned")
                .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
        )
        .when(controls.minimize, |d| {
            d.child(button("minimize", "–", LINE).on_click(|_, window, _| window.minimize_window()))
        })
        .when(controls.maximize, |d| {
            d.child(button("maximize", "□", LINE).on_click(|_, window, _| window.zoom_window()))
        })
        .child(button("close", "✕", CLOSE).on_click(|_, _, cx| cx.quit()))
}

fn tile() -> Div {
    div()
        .relative()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(40.))
        .bg(rgb(GROUND))
        .border_1()
        .border_color(rgb(LINE))
}

/// Three machines on a wire.
fn lan_icon() -> Div {
    let block = |x: f32, y: f32, w: f32, h: f32| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .bg(rgb(GLOW))
    };
    tile()
        .child(block(15., 7., 8., 8.))
        .child(block(18., 15., 2., 5.))
        .child(block(8., 19., 22., 2.))
        .child(block(8., 21., 2., 3.))
        .child(block(28., 21., 2., 3.))
        .child(block(5., 23., 8., 8.))
        .child(block(25., 23., 8., 8.))
}

fn realm_icon(realm: &Realm, image: Option<&Arc<Image>>) -> Div {
    if realm.lan {
        return lan_icon();
    }
    let initial: String = realm.name.chars().take(1).collect();
    let letter = move || {
        div()
            .text_color(rgb(MUTED))
            .font_weight(FontWeight::BOLD)
            .child(initial.clone())
    };
    match image {
        Some(image) => tile().child(
            img(image.clone())
                .size(px(32.))
                .with_fallback(move || letter().into_any_element()),
        ),
        None => tile().child(letter()),
    }
}

fn version_label(version: String) -> Div {
    div()
        .flex_shrink_0()
        .px_1()
        .border_1()
        .border_color(rgb(LINE))
        .font_family(MONO)
        .text_xs()
        .text_color(rgb(MUTED))
        .child(version)
}

/// Shape and word as well as colour, for those who cannot tell the colours apart.
fn status(online: Option<bool>) -> Div {
    let (label, color) = match online {
        Some(true) => ("Online", ONLINE),
        Some(false) => ("Offline", ERROR),
        None => ("Checking", MUTED),
    };
    let square = div().size(px(7.)).border_1().border_color(rgb(color));
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(rgb(color))
        .child(if online == Some(true) {
            square.bg(rgb(color))
        } else {
            square
        })
        .child(label)
}

/// A segmented cast bar that sweeps for as long as the scan runs.
fn scan_bar() -> impl IntoElement {
    const SEGMENTS: usize = 24;
    div().flex().gap(px(2.)).h(px(6.)).with_animation(
        "scan",
        Animation::new(Duration::from_millis(900)).repeat(),
        |bar, t| {
            let head = (t * SEGMENTS as f32) as usize;
            bar.children((0..SEGMENTS).map(|i| {
                let behind = (head + SEGMENTS - i) % SEGMENTS;
                div()
                    .flex_1()
                    .h_full()
                    .bg(rgb(if behind < 6 { GLOW } else { LINE }))
            }))
        },
    )
}

impl Picker {
    fn row(&self, i: usize, realm: &Realm, cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = i == self.selected;
        let image = self.icons.get(&realm.host);
        div()
            .id(i)
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_3()
            .p_2()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(if selected { GLOW } else { SURFACE }))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(LINE)))
            .child(realm_icon(realm, image))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(realm.name.clone()),
                            )
                            .children(realm.version.clone().map(version_label)),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(MONO)
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(realm.host.clone()),
                    ),
            )
            .child(status(self.online.get(&realm.host).copied()))
            .child(
                div()
                    .id(("edit", i))
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .border_1()
                    .border_color(rgb(LINE))
                    .hover(|s| s.border_color(rgb(TEXT)).text_color(rgb(TEXT)))
                    .child("Edit")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Editing must not also pick the realm.
                        cx.stop_propagation();
                        this.open_edit(i, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.pick(i, cx)))
    }

    fn add_row(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = self.selected == self.realms.len();
        div()
            .id("add")
            .flex()
            .flex_shrink_0()
            .justify_center()
            .p_3()
            .border_1()
            .border_dashed()
            .border_color(rgb(if selected { GLOW } else { LINE }))
            .text_color(rgb(MUTED))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(SURFACE)).text_color(rgb(TEXT)))
            .child("+ Add realm")
            .on_click(cx.listener(|this, _, _, cx| this.open_form(cx)))
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let status = match (self.scanning, self.lan_found) {
            (Some(false), _) => "Scanning the local network…".into(),
            (Some(true), _) => "Scanning the wider network…".into(),
            (None, _) if matches!(self.state.scan, None | Some(Scan::Off)) => {
                "Network scan is off".into()
            }
            (None, 0) => "No LAN realms found".into(),
            (None, 1) => "1 LAN realm found".into(),
            (None, n) => format!("{n} LAN realms found"),
        };
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_2()
            .p_3()
            .border_t_1()
            .border_color(rgb(LINE))
            .text_xs()
            .when(!self.message.is_empty(), |d| {
                d.child(div().text_color(rgb(ERROR)).child(self.message.clone()))
            })
            .when(self.scanning.is_some(), |d| d.child(scan_bar()))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_color(rgb(MUTED))
                    .child(status)
                    .when(
                        self.state.scan.is_some() && self.form.is_none() && self.settings.is_none(),
                        |d| {
                            d.child(
                                div()
                                    .id("settings")
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(rgb(TEXT)))
                                    .child("Settings")
                                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
                            )
                        },
                    ),
            )
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.form {
            _ if self.state.scan.is_none() => self.consent_view(cx),
            Some(form) => self.form_view(form, cx),
            None if self.settings.is_some() => self.settings_view(cx),
            None => {
                let rows: Vec<_> = self
                    .realms
                    .iter()
                    .enumerate()
                    .map(|(i, realm)| self.row(i, realm, cx))
                    .collect();
                div()
                    .id("realms")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .children(rows)
                    .child(self.add_row(cx))
            }
        };

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(GROUND))
            .text_color(rgb(TEXT))
            .when(
                matches!(window.window_decorations(), Decorations::Client { .. }),
                |d| d.child(titlebar(window)),
            )
            .child(content.flex_1().min_h_0())
            .child(self.text_input(cx))
            .child(self.footer(cx))
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(420.), px(480.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("Hearthstoned".into()),
                ..Default::default()
            }),
            // Matches the window to its launcher entry and icon on Linux.
            app_id: Some("hearthstoned".into()),
            ..Default::default()
        };
        // Everything is looked up beside the executable, not in the working directory.
        let dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(PathBuf::from))
            .unwrap_or_default();
        #[cfg(target_os = "linux")]
        launcher::register(&dir);
        cx.open_window(options, |window, cx| {
            let picker = cx.new(|cx| {
                let mut picker = Picker::new(dir, cx);
                picker.start(cx);
                picker
            });
            window.focus(&picker.read(cx).focus.clone(), cx);
            picker
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

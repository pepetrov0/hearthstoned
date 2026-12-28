#![cfg_attr(windows, windows_subsystem = "windows")]

mod form;
mod icon;
mod realm;
mod settings;
mod store;

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, App, Bounds, Context, CursorStyle, Decorations, Div, FocusHandle,
    FontWeight, Image, ImageFormat, KeyDownEvent, MouseButton, ResizeEdge, ScrollHandle, Stateful,
    Task, TitlebarOptions, Window, WindowBounds, WindowOptions, div, img, prelude::*, px, rgb,
    size,
};
use realm::Realm;
use store::Scan;

/// What the window shows.
enum Screen {
    /// Asks where the game is, on first launch.
    Game,
    /// Asks whether to scan. `yes` is whether "Yes" is highlighted.
    Consent {
        yes: bool,
    },
    List,
    /// "Add realm" or "Edit realm".
    Form(form::Form),
    Settings(settings::Settings),
}

struct Picker {
    dir: PathBuf,
    realms: Vec<Realm>,
    selected: usize,
    /// The host the game is set to now.
    current: Option<String>,
    scanning: bool,
    /// Stops the running scan.
    scan_cancel: Arc<AtomicBool>,
    screen: Screen,
    message: String,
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
    /// `dir` holds the realms and the state.
    fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let (mut realms, message) = match store::load_realms(&dir) {
            Ok((realms, bad)) if bad.is_empty() => (realms, String::new()),
            Ok((realms, bad)) => (
                realms,
                format!("realms.toml: ignored invalid realms: {}", bad.join(", ")),
            ),
            Err(e) => (Vec::new(), format!("Cannot load realms.toml: {e}")),
        };
        realm::sort(&mut realms);
        let state = store::State::load(&dir);
        let current = state.game.as_deref().and_then(realm::read_realmlist);
        let selected = realms
            .iter()
            .position(|r| current.as_deref().is_some_and(|host| r.is_at(host)))
            .unwrap_or(0);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(selected);

        Self {
            online: HashMap::new(),
            screen: match (&state.game, state.scan) {
                (None, _) => Screen::Game,
                (_, None) => Screen::Consent { yes: false },
                _ => Screen::List,
            },
            state,
            dir,
            realms,
            selected,
            current,
            scanning: false,
            scan_cancel: Arc::default(),
            message,
            lan_found: 0,
            focus: cx.focus_handle(),
            scroll,
            icons: HashMap::new(),
        }
    }

    /// Starts the background work: checking the realms, scanning the network and
    /// downloading icons. Waits until the game folder is known, as that can bring realms.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.state.game.is_none() {
            return;
        }
        let hosts: Vec<String> = self.realms.iter().map(|r| r.host.clone()).collect();
        self.check(hosts.clone(), cx);
        self.keep_checking(cx);
        self.start_scan(cx);
        // Last, as slow websites would hold up the others on a computer with few cores.
        for host in hosts {
            self.load_icon(host, cx);
        }
    }

    /// The addresses to scan, as text.
    fn scan_ranges(&self) -> Result<String, String> {
        if self.state.scan_ranges.is_empty() {
            realm::own_ranges().map_err(|e| e.to_string())
        } else {
            Ok(self.state.scan_ranges.clone())
        }
    }

    /// Replaces any running scan with one that follows the current setting.
    fn start_scan(&mut self, cx: &mut Context<Self>) {
        self.scan_cancel.store(true, Ordering::Relaxed);
        self.scan_cancel = Arc::default();
        self.scanning = false;
        self.lan_found = 0;
        if self.state.scan != Some(Scan::On) {
            return;
        }
        let targets = match self.scan_ranges().and_then(|r| realm::targets(&r)) {
            Ok(targets) => targets,
            Err(e) => {
                self.message = format!("Network scan failed: {e}");
                return;
            }
        };
        self.scanning = true;
        let cancel = self.scan_cancel.clone();
        cx.spawn(async move |this, cx| {
            // In parts, so that realms show up while a large scan still runs.
            for part in targets.chunks(1024) {
                let (part, flag) = (part.to_vec(), cancel.clone());
                let scan = async move { realm::scan_lan(part, &flag).await };
                let found = cx.update(|cx| network(cx, scan)).await;
                // Fails only if the window is already gone.
                let more = this.update(cx, |this, cx| {
                    let running = !cancel.load(Ordering::Relaxed);
                    if running {
                        this.add_found(found);
                        cx.notify();
                    }
                    running
                });
                if !more.unwrap_or(false) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if !cancel.load(Ordering::Relaxed) {
                    this.scanning = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn add_found(&mut self, found: Vec<Realm>) {
        self.lan_found += found.len();
        for realm in found {
            self.discovered(realm);
        }
    }

    /// Saves a realm the scan found, unless the user removed it earlier.
    fn discovered(&mut self, realm: Realm) {
        // The user may have written the port that the scan leaves out.
        let with_port = format!("{}:{}", realm.host, realm::AUTH_PORT);
        let same = |host: &String| *host == realm.host || *host == with_port;
        if self.state.hidden.iter().any(same) {
            return;
        }
        self.online.insert(realm.host.clone(), true);
        if self.realms.iter().any(|r| same(&r.host)) {
            return;
        }
        if let Err(e) = store::save_realm(&self.dir, None, &realm.name, &realm.host, "", true) {
            self.message = e;
        }
        // The selection follows its realm, not its position.
        let selected = self.realms.get(self.selected).map(|r| r.host.clone());
        self.realms.push(realm);
        self.sort_and_select(selected.as_deref());
    }

    /// Sorts the realms and selects the one at `host`; without one, the "add realm" row.
    fn sort_and_select(&mut self, host: Option<&str>) {
        realm::sort(&mut self.realms);
        self.selected = host
            .and_then(|host| self.realms.iter().position(|r| r.host == host))
            .unwrap_or(self.realms.len());
    }

    /// Takes a realm off the list. The selection stays on its realm, or moves to the next
    /// one if that is the realm removed.
    fn unlist(&mut self, host: &str) {
        // The file can list a host twice, and both entries are removed from it.
        while let Some(i) = self.realms.iter().position(|r| r.is_at(host)) {
            self.realms.remove(i);
            if i < self.selected {
                self.selected -= 1;
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::List;
        cx.notify();
    }

    /// Updates the online indicators, each as soon as it is known.
    fn check(&self, hosts: Vec<String>, cx: &mut Context<Self>) {
        for host in hosts {
            let online = network(cx, realm::is_online(host.clone()));
            cx.spawn(async move |this, cx| {
                let online = online.await;
                // Fails only if the window is already gone.
                let _ = this.update(cx, |this, cx| {
                    this.online.insert(host, online);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Checks the realms again about once a minute, for as long as the window is open.
    fn keep_checking(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(check_delay()).await;
                let checked = this.update(cx, |this, cx| {
                    let hosts = this.realms.iter().map(|r| r.host.clone()).collect();
                    this.check(hosts, cx);
                });
                if checked.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn save_state(&mut self) {
        if let Err(e) = self.state.save(&self.dir) {
            self.message = format!("Cannot save state.toml: {e}");
        }
    }

    fn load_icon(&self, host: String, cx: &mut Context<Self>) {
        let cache = store::cache_dir();
        let fetch = cx.background_spawn({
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
        let result = match &self.state.game {
            Some(game) if realm::has_game(game) => {
                realm::write_realmlist(game, &realm.host).map_err(|e| e.to_string())
            }
            _ => Err("Wow.exe not found. Choose the game folder in Settings.".into()),
        };
        match result {
            Ok(()) => {
                self.current = Some(realm.host.clone());
                self.selected = index;
                self.message.clear();
            }
            Err(e) => self.message = e,
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.screen {
            Screen::Game => return self.game_key(event, cx),
            Screen::Consent { .. } => return self.consent_key(event, cx),
            Screen::Form(_) => return self.form_key(event, cx),
            Screen::Settings(_) => return self.settings_key(event, cx),
            Screen::List => {}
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

/// Runs network I/O in the background.
fn network<T: Send + 'static>(cx: &App, io: impl Future<Output = T> + Send + 'static) -> Task<T> {
    // GPUI's test scheduler rejects wake-ups from the I/O thread, so tests wait in place.
    #[cfg(test)]
    let io = async move { smol::block_on(io) };
    cx.background_spawn(io)
}

/// 50 to 70 seconds, so that players who started together do not ping a server together.
fn check_delay() -> Duration {
    // The standard library's hasher is seeded randomly, which is enough here.
    let random = RandomState::new().hash_one(0);
    Duration::from_millis(50_000 + random % 20_001)
}

// The facets and the rune of the hearthstone in the logo. TEXT and MUTED stay readable
// (WCAG AA) on GROUND, SURFACE and LINE.
const GROUND: u32 = 0x262c38;
const SURFACE: u32 = 0x333a49;
const LINE: u32 = 0x495263;
const TEXT: u32 = 0xf1f4f8;
const MUTED: u32 = 0xc3cbd7;
const GLOW: u32 = 0x7ccbf0;
const ERROR: u32 = 0xffb0a6;
const ONLINE: u32 = 0x93e0ae;
const CLOSE: u32 = 0xc42b1c;
const WHITE: u32 = 0xffffff;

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
            .hover(move |s| s.bg(rgb(hover)).text_color(rgb(WHITE)))
            .child(label)
    };
    let controls = window.window_controls();

    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(px(36.))
        .bg(rgb(SURFACE))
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

/// Without a frame there is nothing to drag, so these strips along the edges resize the window.
fn resize_handles(window: &Window) -> Vec<Div> {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return Vec::new();
    };
    const EDGE: f32 = 5.;
    const CORNER: f32 = 12.;
    let handle = |edge: ResizeEdge, cursor: CursorStyle| {
        div()
            .absolute()
            .occlude()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                window.start_window_resize(edge)
            })
    };
    let (ns, ew) = (CursorStyle::ResizeUpDown, CursorStyle::ResizeLeftRight);
    let nwse = CursorStyle::ResizeUpLeftDownRight;
    let nesw = CursorStyle::ResizeUpRightDownLeft;
    // Corners come last, to lie on top of the edges. A tiled side cannot be dragged.
    [
        (!tiling.top).then(|| handle(ResizeEdge::Top, ns).top_0().w_full().h(px(EDGE))),
        (!tiling.bottom).then(|| {
            handle(ResizeEdge::Bottom, ns)
                .bottom_0()
                .w_full()
                .h(px(EDGE))
        }),
        (!tiling.left).then(|| handle(ResizeEdge::Left, ew).left_0().h_full().w(px(EDGE))),
        (!tiling.right).then(|| handle(ResizeEdge::Right, ew).right_0().h_full().w(px(EDGE))),
        (!tiling.top && !tiling.left).then(|| {
            handle(ResizeEdge::TopLeft, nwse)
                .top_0()
                .left_0()
                .size(px(CORNER))
        }),
        (!tiling.top && !tiling.right).then(|| {
            handle(ResizeEdge::TopRight, nesw)
                .top_0()
                .right_0()
                .size(px(CORNER))
        }),
        (!tiling.bottom && !tiling.left).then(|| {
            handle(ResizeEdge::BottomLeft, nesw)
                .bottom_0()
                .left_0()
                .size(px(CORNER))
        }),
        (!tiling.bottom && !tiling.right).then(|| {
            handle(ResizeEdge::BottomRight, nwse)
                .bottom_0()
                .right_0()
                .size(px(CORNER))
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The one button of the app. `focused` marks the one that Enter presses.
fn button(id: &'static str, label: &'static str, focused: bool) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(|| id.into())
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(px(40.))
        .px_4()
        .bg(rgb(SURFACE))
        .border_2()
        .border_color(rgb(if focused { GLOW } else { LINE }))
        .cursor_pointer()
        .hover(|s| s.border_color(rgb(TEXT)))
        .child(label)
}

/// The button that Enter presses, filled in.
fn primary_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    button(id, label, true)
        .bg(rgb(GLOW))
        .text_color(rgb(GROUND))
}

fn title(text: &'static str) -> Div {
    div()
        .text_xl()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

fn error_text(text: &str) -> Option<Div> {
    (!text.is_empty()).then(|| div().text_color(rgb(ERROR)).child(text.to_owned()))
}

/// The keys that work on a screen, as (key, action).
fn key_hints(hints: &[(&'static str, &'static str)]) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_x_4()
        .text_sm()
        .text_color(rgb(MUTED))
        .children(hints.iter().map(|&(key, action)| {
            div()
                .flex()
                .gap_1()
                .child(
                    div()
                        .text_color(rgb(TEXT))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(key),
                )
                .child(action)
        }))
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
        .px(px(6.))
        .bg(rgb(GROUND))
        .text_sm()
        .child(version)
}

/// Shape and word as well as colour, for those who cannot tell the colours apart.
fn status(online: Option<bool>) -> Div {
    let (label, color) = match online {
        Some(true) => ("Online", ONLINE),
        Some(false) => ("Offline", ERROR),
        None => ("Checking…", MUTED),
    };
    let dot = div().size(px(9.)).border_2().border_color(rgb(color));
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .text_sm()
        .text_color(rgb(color))
        .child(if online == Some(true) {
            dot.bg(rgb(color))
        } else {
            dot
        })
        .child(label)
}

/// A segmented cast bar that sweeps for as long as the scan runs.
fn scan_bar() -> impl IntoElement {
    const SEGMENTS: usize = 24;
    div().flex().gap(px(2.)).h(px(6.)).with_animation(
        "scan",
        Animation::new(Duration::from_millis(900))
            .repeat()
            .with_steps(SEGMENTS),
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
    /// The realm the game is set to now, beside the stone that takes you home.
    fn current_view(&self) -> Div {
        let host = self.current.as_deref();
        let realm = self
            .realms
            .iter()
            .find(|r| host.is_some_and(|host| r.is_at(host)));
        // A host that is not in the list stands in for its own name.
        let name = match (realm, host) {
            (Some(realm), _) => realm.name.clone(),
            (None, Some(host)) => host.to_owned(),
            (None, None) => "No realm yet".into(),
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_4()
            .p_4()
            .bg(rgb(SURFACE))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(img(LOGO.clone()).flex_shrink_0().size(px(72.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(GLOW))
                            .child("Your game is set to"),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .child(name),
                    )
                    .children(realm.map(|r| host_label(&r.host))),
            )
    }

    fn row(&self, i: usize, realm: &Realm, cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = i == self.selected;
        let image = self.icons.get(&realm.host);
        div()
            .id(i)
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_3()
            .p(px(10.))
            .bg(rgb(SURFACE))
            .border_2()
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
                    .child(host_label(&realm.host)),
            )
            .child(status(self.online.get(&realm.host).copied()))
            .child(
                div()
                    .id(("edit", i))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .h(px(36.))
                    .px_3()
                    .text_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .hover(|s| s.bg(rgb(GROUND)).border_color(rgb(TEXT)))
                    .child("Edit")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Editing must not also pick the realm.
                        cx.stop_propagation();
                        this.open_edit(i, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.pick(i, cx)))
    }

    fn list_view(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let hint = if self.realms.is_empty() {
            "No realms yet. Add one with the address your server gave you."
        } else {
            "Choose a realm to set it, then start the game."
        };
        let rows: Vec<_> = self
            .realms
            .iter()
            .enumerate()
            .map(|(i, realm)| self.row(i, realm, cx))
            .collect();
        div()
            .id("list")
            .flex()
            .flex_col()
            .child(self.current_view())
            .child(div().flex_shrink_0().px_4().pt_3().text_sm().child(hint))
            .child(
                div()
                    .id("realms")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .children(rows),
            )
    }

    /// Always in view, however long the list is.
    fn actions(&self, cx: &mut Context<Self>) -> Div {
        let scan = match (self.scanning, self.lan_found) {
            (true, _) => "Scanning your network…".into(),
            (false, _) if self.state.scan != Some(Scan::On) => "Network scan is off".into(),
            (false, 0) => "No realms found on your network".into(),
            (false, 1) => "1 realm found on your network".into(),
            (false, n) => format!("{n} realms found on your network"),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .children(error_text(&self.message))
            .child(div().text_sm().text_color(rgb(MUTED)).child(scan))
            .when(self.scanning, |d| d.child(scan_bar()))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        button("add", "Add realm", self.selected == self.realms.len())
                            .on_click(cx.listener(|this, _, _, cx| this.open_form(cx))),
                    )
                    .child(
                        button("settings", "Settings", false)
                            .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
                    ),
            )
    }
}

fn host_label(host: &str) -> Div {
    div()
        .truncate()
        .font_family(MONO)
        .text_sm()
        .text_color(rgb(MUTED))
        .child(host.to_owned())
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut actions = None;
        let (content, hints): (_, &[_]) = match &self.screen {
            Screen::Game => (
                self.game_view(cx),
                &[("Enter", "Choose folder"), ("Esc", "Quit")],
            ),
            Screen::Consent { yes } => (
                self.consent_view(*yes, cx),
                &[("← →", "Move"), ("Enter", "Choose"), ("Esc", "Quit")],
            ),
            Screen::Form(form) => (
                self.form_view(form, cx),
                &[("Tab", "Next field"), ("Enter", "Save"), ("Esc", "Cancel")],
            ),
            Screen::Settings(settings) => (
                self.settings_view(settings, cx),
                &[
                    ("↑ ↓", "Move"),
                    ("Ctrl+O", "Game folder"),
                    ("Enter", "Save"),
                    ("Esc", "Cancel"),
                ],
            ),
            Screen::List => {
                actions = Some(self.actions(cx));
                (
                    self.list_view(cx),
                    &[
                        ("↑ ↓", "Move"),
                        ("Enter", "Choose"),
                        ("E", "Edit"),
                        ("S", "Settings"),
                        ("Esc", "Quit"),
                    ],
                )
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
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap_3()
                    .p_4()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .children(actions)
                    .child(key_hints(hints)),
            )
            // Last, to lie on top of everything else.
            .children(resize_handles(window))
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(480.), px(640.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("Hearthstoned".into()),
                ..Default::default()
            }),
            window_min_size: Some(size(px(400.), px(560.))),
            // Matches the window to its launcher entry and icon on Linux.
            app_id: Some("hearthstoned".into()),
            ..Default::default()
        };
        let dir = store::config_dir();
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

/// A new, empty folder for one test.
#[cfg(test)]
fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hearthstoned-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_about_once_a_minute() {
        let delays: Vec<_> = (0..100).map(|_| check_delay().as_secs()).collect();
        assert!(delays.iter().all(|s| (50..=70).contains(s)), "{delays:?}");
        assert!(delays.iter().any(|s| *s != delays[0]), "no variation");
    }

    #[gpui::test]
    fn picking_updates_the_current_realm(cx: &mut gpui::TestAppContext) {
        let dir = test_dir("pick");
        let config = "[[realm]]\nname = \"a\"\nhost = \"a.org\"\n\
                      [[realm]]\nname = \"b\"\nhost = \"b.org\"\n";
        std::fs::write(dir.join("realms.toml"), config).unwrap();

        let (picker, cx) = cx.add_window_view(|_, cx| Picker::new(dir.clone(), cx));
        picker.update(cx, |picker, cx| {
            picker.state.game = Some(dir.clone());
            picker.pick(1, cx);
            assert!(picker.message.contains("Wow.exe not found"));
            assert_eq!(picker.current, None);

            std::fs::write(dir.join("Wow.exe"), "").unwrap();
            picker.pick(1, cx);
            let host = picker.realms[1].host.clone();
            assert_eq!(realm::read_realmlist(&dir), Some(host.clone()));
            assert_eq!(picker.current, Some(host));
            assert_eq!((picker.selected, picker.message.as_str()), (1, ""));
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[gpui::test]
    fn selection_follows_its_realm(cx: &mut gpui::TestAppContext) {
        let dir = test_dir("selection");
        let config = "[[realm]]\nname = \"m\"\nhost = \"m.org\"\n";
        std::fs::write(dir.join("realms.toml"), config).unwrap();
        let found = |name: &str, host: &str| {
            vec![Realm {
                name: name.into(),
                host: host.into(),
                version: None,
                lan: true,
            }]
        };

        let (picker, cx) = cx.add_window_view(|_, cx| Picker::new(dir.clone(), cx));
        picker.update(cx, |picker, _| {
            picker.add_found(found("a", "10.0.0.1"));
            assert_eq!(picker.realms[picker.selected].host, "m.org");
            // The "add realm" row stays selected too.
            picker.selected = picker.realms.len();
            picker.add_found(found("b", "10.0.0.2"));
            assert_eq!(picker.realms.len(), 3);
            assert_eq!(picker.selected, 3);

            // Removing a realm above keeps the selection on its realm, whatever the case.
            picker.selected = 2;
            picker.unlist("10.0.0.1");
            assert_eq!(picker.realms[picker.selected].host, "m.org");
            // Removing the selected one selects what comes next.
            picker.unlist("M.ORG");
            assert_eq!((picker.realms.len(), picker.selected), (1, 1));

            // The scan knows a realm that is listed or hidden with the default port.
            picker.realms[0].host = "10.0.0.2:3724".into();
            picker.state.hidden.insert("10.0.0.3:3724".into());
            picker.add_found(found("b", "10.0.0.2"));
            picker.add_found(found("c", "10.0.0.3"));
            assert_eq!(picker.realms.len(), 1);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

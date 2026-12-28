//! The settings screen, and the first-launch questions about the game folder and scanning.

use std::path::PathBuf;

use gpui::{Context, Div, KeyDownEvent, PathPromptOptions, Stateful, div, prelude::*, px, rgb};

use crate::form::TextField;
use crate::realm;
use crate::store::{self, Scan};
use crate::{
    GLOW, LINE, MONO, MUTED, Picker, SURFACE, Screen, button, error_text, primary_button, title,
};

/// The settings as shown; nothing changes until they are saved.
pub struct Settings {
    pub game: PathBuf,
    pub on: bool,
    pub ranges: TextField,
    pub error: String,
}

impl Picker {
    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        let (ranges, error) = match self.scan_ranges() {
            Ok(ranges) => (ranges, String::new()),
            Err(e) => (
                String::new(),
                format!("Cannot read your network address: {e}"),
            ),
        };
        self.screen = Screen::Settings(Settings {
            game: self.state.game.clone().unwrap_or_default(),
            on: self.state.scan == Some(Scan::On),
            ranges: TextField::new(ranges),
            error,
        });
        cx.notify();
    }

    fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Screen::Settings(settings) = &mut self.screen else {
            return;
        };
        let mut scan = Scan::Off;
        let mut ranges = self.state.scan_ranges.clone();
        if settings.on {
            settings.ranges.commit();
            scan = Scan::On;
            ranges = settings.ranges.value.trim().to_owned();
            if let Err(e) = realm::targets(&ranges) {
                settings.error = e;
                return cx.notify();
            }
            // Left at the default, it keeps following the network this computer is on.
            if realm::own_ranges().is_ok_and(|own| own == ranges) {
                ranges.clear();
            }
        }
        let game = Some(settings.game.clone());
        self.screen = Screen::List;
        if game != self.state.game {
            self.message.clear();
            self.current = game.as_deref().and_then(realm::read_realmlist);
            self.state.game = game;
            self.save_state();
        }
        if Some(scan) != self.state.scan || ranges != self.state.scan_ranges {
            self.state.scan_ranges = ranges;
            self.set_scan(scan, cx);
        }
        cx.notify();
    }

    /// Opens the system's folder dialog.
    fn choose_game(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = match answer.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(game) => Ok(game),
                    None => return,
                },
                Ok(Err(e)) => Err(format!("Cannot open the folder dialog: {e}")),
                // Cancelled.
                _ => return,
            };
            let _ = this.update(cx, |this, cx| {
                let result = result.and_then(|game| this.set_game(game, cx));
                let error = result.err().unwrap_or_default();
                match &mut this.screen {
                    Screen::Settings(settings) => settings.error = error,
                    Screen::Game => this.message = error,
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// In the settings, `game` is only shown until they are saved.
    fn set_game(&mut self, game: PathBuf, cx: &mut Context<Self>) -> Result<(), String> {
        if !realm::has_game(&game) {
            return Err(format!("Wow.exe not found in {}", game.display()));
        }
        match &mut self.screen {
            Screen::Settings(settings) => settings.game = game,
            Screen::Game => {
                store::import(&game, &self.dir)
                    .map_err(|e| format!("Cannot copy your realms from the game folder: {e}"))?;
                let mut state = store::State::load(&self.dir);
                state.game = Some(game);
                state
                    .save(&self.dir)
                    .map_err(|e| format!("Cannot save state.toml: {e}"))?;
                // Loads what was copied. The window keeps its focus.
                let focus = self.focus.clone();
                *self = Self::new(self.dir.clone(), cx);
                self.focus = focus;
                self.start(cx);
            }
            // The screen was closed while the dialog was open.
            _ => {}
        }
        Ok(())
    }

    pub fn game_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "enter" => self.choose_game(cx),
            "escape" => cx.quit(),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub fn game_view(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("game")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .child(title("Where is your game?"))
            .child(div().child("Choose your World of Warcraft folder, the one with Wow.exe."))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child("You can change this in Settings."),
            )
            .children(error_text(&self.message))
            .child(
                div().flex().child(
                    primary_button("choose-game", "Choose folder")
                        .on_click(cx.listener(|this, _, _, cx| this.choose_game(cx))),
                ),
            )
    }

    fn turn_scan(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Screen::Settings(settings) = &mut self.screen {
            settings.on = on;
            cx.notify();
        }
    }

    fn set_scan(&mut self, scan: Scan, cx: &mut Context<Self>) {
        self.state.scan = Some(scan);
        self.save_state();
        self.start_scan(cx);
        cx.notify();
    }

    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        self.screen = Screen::List;
        self.set_scan(if yes { Scan::On } else { Scan::Off }, cx);
    }

    pub fn consent_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Screen::Consent { yes } = &mut self.screen else {
            return;
        };
        match event.keystroke.key.as_str() {
            "left" | "right" | "up" | "down" | "tab" => *yes = !*yes,
            "enter" => {
                let yes = *yes;
                self.answer(yes, cx);
            }
            // Unanswered, so it asks again next time.
            "escape" => cx.quit(),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn consent_view(&self, highlighted: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let answer = |yes: bool, label: &'static str| {
            button(label, label, highlighted == yes)
                .on_click(cx.listener(move |this, _, _, cx| this.answer(yes, cx)))
        };

        div()
            .id("consent")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .child(title("Scan your network for servers?"))
            .child(div().child(
                "Hearthstoned can look for servers by trying port 3724 on the 254 addresses \
                 around yours, each time it starts. On a work, school or public network this \
                 may be against the rules.",
            ))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child("You can change this, and the addresses to try, in Settings."),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(answer(true, "Scan"))
                    .child(answer(false, "Don’t scan")),
            )
    }

    /// Keys that are not handled here go on to the text input.
    pub fn settings_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Screen::Settings(settings) = &mut self.screen else {
            return;
        };
        match event.keystroke.key.as_str() {
            "o" if event.keystroke.modifiers.secondary(cx) => self.choose_game(cx),
            "up" => settings.on = false,
            "down" => settings.on = true,
            "tab" => settings.on = !settings.on,
            "enter" => self.save_settings(cx),
            "escape" => self.screen = Screen::List,
            _ if settings.on && settings.ranges.key(&event.keystroke, cx) => {
                settings.error.clear();
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn settings_view(&self, settings: &Settings, cx: &mut Context<Self>) -> Stateful<Div> {
        let choice = |on: bool, label: &'static str, note: &'static str| {
            let current = settings.on == on;
            div()
                .id(label)
                .flex()
                .flex_shrink_0()
                .gap_3()
                .p_3()
                .bg(rgb(SURFACE))
                .border_2()
                .border_color(rgb(if current { GLOW } else { SURFACE }))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(LINE)))
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .mt(px(3.))
                        .size(px(18.))
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(if current { GLOW } else { MUTED }))
                        .when(current, |d| {
                            d.child(div().size(px(8.)).rounded_full().bg(rgb(GLOW)))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(label)
                        .child(div().text_sm().text_color(rgb(MUTED)).child(note)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.turn_scan(on, cx)))
        };

        div()
            .id("settings-view")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(title("Game folder"))
            .child(
                div()
                    .font_family(MONO)
                    .text_sm()
                    .child(settings.game.display().to_string()),
            )
            .child(
                div().flex().pb_2().child(
                    button("choose-game", "Change folder", false)
                        .on_click(cx.listener(|this, _, _, cx| this.choose_game(cx))),
                ),
            )
            .child(title("Network scan"))
            .child(choice(false, "Off", "Do not look for servers."))
            .child(choice(
                true,
                "On",
                "Look for servers each time Hearthstoned starts.",
            ))
            .child(div().pt_2().text_sm().child("Addresses to scan"))
            .child(
                settings
                    .ranges
                    .view("ranges", settings.on)
                    .on_click(cx.listener(|this, _, _, cx| this.turn_scan(true, cx))),
            )
            .child(div().text_sm().text_color(rgb(MUTED)).child(
                "X stands for every number. Separate several with commas: 10.7.1.X, 10.7.2.X. \
                 Two X, as in 10.7.X.X, take about 6 minutes and may trigger security alerts.",
            ))
            .children(error_text(&settings.error))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pt_2()
                    .child(
                        primary_button("save-settings", "Save changes")
                            .on_click(cx.listener(|this, _, _, cx| this.save_settings(cx))),
                    )
                    .child(
                        button("cancel-settings", "Cancel", false)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn asks_for_the_game_then_the_scan(cx: &mut TestAppContext) {
        let dir = crate::test_dir("consent");
        // A game folder with the files of an older version.
        let game = crate::test_dir("consent-game");
        let realms = "[[realm]]\nname = \"m\"\nhost = \"127.0.0.1:1\"\n";
        std::fs::write(game.join("realms.toml"), realms).unwrap();
        std::fs::create_dir(game.join(".hearthstoned")).unwrap();
        let old_state = "hidden = [\"a.org\"]";
        std::fs::write(game.join(".hearthstoned/state.toml"), old_state).unwrap();
        std::fs::write(game.join("realmlist.wtf"), "set realmlist 127.0.0.1:1").unwrap();

        let (picker, cx) = cx.add_window_view(|_, cx| {
            let mut picker = Picker::new(dir.clone(), cx);
            picker.start(cx);
            picker
        });
        cx.update(|window, cx| window.focus(&picker.read(cx).focus.clone(), cx));

        // Without Wow.exe the folder is refused.
        cx.simulate_keystrokes("enter");
        cx.simulate_path_prompt_response(|_| Some(vec![game.clone()]));
        cx.run_until_parked();
        picker.read_with(cx, |picker, _| {
            assert!(matches!(picker.screen, Screen::Game));
            assert!(picker.message.contains("Wow.exe not found"));
        });
        std::fs::write(game.join("Wow.exe"), "").unwrap();
        cx.simulate_keystrokes("enter");
        cx.simulate_path_prompt_response(|_| Some(vec![game.clone()]));
        cx.run_until_parked();

        picker.read_with(cx, |picker, _| {
            assert_eq!(picker.realms[0].name, "m");
            assert_eq!(picker.current.as_deref(), Some("127.0.0.1:1"));
            assert!(picker.state.hidden.contains("a.org"));
            assert!(matches!(picker.screen, Screen::Consent { yes: false }));
            assert!(!picker.scanning);
        });

        // "Don't scan" is highlighted to begin with.
        cx.simulate_keystrokes("enter");
        picker.read_with(cx, |picker, _| assert!(!picker.scanning));
        let state = crate::store::State::load(&dir);
        assert_eq!(state.scan, Some(Scan::Off));
        assert_eq!(state.game.as_ref(), Some(&game));

        // In the settings, another folder counts once they are saved.
        let other = crate::test_dir("consent-other");
        std::fs::write(other.join("Wow.exe"), "").unwrap();
        cx.simulate_keystrokes("s ctrl-o");
        cx.simulate_path_prompt_response(|_| Some(vec![other.clone()]));
        cx.run_until_parked();
        picker.read_with(cx, |picker, _| {
            assert_eq!(picker.state.game.as_ref(), Some(&game))
        });
        cx.simulate_keystrokes("enter");
        picker.read_with(cx, |picker, _| assert_eq!(picker.current, None));
        let state = crate::store::State::load(&dir);
        assert_eq!(state.game.as_ref(), Some(&other));
        for dir in [dir, game, other] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[gpui::test]
    fn turns_the_scan_off(cx: &mut TestAppContext) {
        let dir = crate::test_dir("settings");
        std::fs::write(
            dir.join(crate::store::STATE),
            "game = \"wow\"\nscan = \"local\"",
        )
        .unwrap();

        let (picker, cx) = cx.add_window_view(|_, cx| Picker::new(dir.clone(), cx));
        cx.update(|window, cx| window.focus(&picker.read(cx).focus.clone(), cx));
        cx.run_until_parked();

        // A range that cannot be used is not saved. (Saving a usable one would really scan.)
        cx.simulate_keystrokes("s");
        cx.run_until_parked();
        cx.simulate_input(", 8.8.8.X");
        cx.simulate_keystrokes("enter");
        picker.read_with(cx, |picker, _| {
            let Screen::Settings(settings) = &picker.screen else {
                panic!("the settings closed");
            };
            assert!(settings.ranges.value.ends_with(", 8.8.8.X"));
            assert!(settings.error.contains("8.8.8.X"));
            assert!(picker.state.scan_ranges.is_empty());
        });
        cx.simulate_keystrokes("up enter");

        picker.read_with(cx, |picker, _| {
            assert!(matches!(picker.screen, Screen::List));
            assert!(!picker.scanning);
        });
        let state = crate::store::State::load(&dir);
        assert_eq!(state.scan, Some(Scan::Off));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

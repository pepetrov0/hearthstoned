//! The settings screen, and the first-launch question about scanning.

use gpui::{Context, Div, KeyDownEvent, Stateful, div, prelude::*, px, rgb};

use crate::form::TextField;
use crate::realm::{self, Scan};
use crate::{ERROR, GLOW, GROUND, LINE, MUTED, Picker, SURFACE, button, title};

/// The settings as shown; nothing changes until they are saved.
pub struct Settings {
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
        self.settings = Some(Settings {
            on: self.state.scan == Some(Scan::On),
            ranges: TextField::new(ranges),
            error,
        });
        cx.notify();
    }

    fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else {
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
        self.settings = None;
        if Some(scan) != self.state.scan || ranges != self.state.scan_ranges {
            self.state.scan_ranges = ranges;
            self.set_scan(scan, cx);
        }
        cx.notify();
    }

    fn turn_scan(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(settings) = &mut self.settings {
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
        self.set_scan(if yes { Scan::On } else { Scan::Off }, cx);
    }

    pub fn consent_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "left" | "right" | "up" | "down" | "tab" => self.consent_yes = !self.consent_yes,
            "enter" => self.answer(self.consent_yes, cx),
            // Unanswered, so it asks again next time.
            "escape" => cx.quit(),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn consent_view(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let answer = |yes: bool, label: &'static str| {
            button(label, label, self.consent_yes == yes)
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
        let Some(settings) = &mut self.settings else {
            return;
        };
        match event.keystroke.key.as_str() {
            "up" => settings.on = false,
            "down" => settings.on = true,
            "tab" => settings.on = !settings.on,
            "enter" => self.save_settings(cx),
            "escape" => self.settings = None,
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
            .when(!settings.error.is_empty(), |d| {
                d.child(div().text_color(rgb(ERROR)).child(settings.error.clone()))
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pt_2()
                    .child(
                        button("save-settings", "Save changes", true)
                            .bg(rgb(GLOW))
                            .text_color(rgb(GROUND))
                            .on_click(cx.listener(|this, _, _, cx| this.save_settings(cx))),
                    )
                    .child(
                        button("cancel-settings", "Cancel", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.settings = None;
                                cx.notify();
                            },
                        )),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn asks_before_scanning(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("hearthstoned-consent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let (picker, cx) = cx.add_window_view(|_, cx| {
            let mut picker = Picker::new(dir.clone(), cx);
            picker.start(cx);
            picker
        });
        cx.update(|window, cx| window.focus(&picker.read(cx).focus.clone(), cx));
        picker.read_with(cx, |picker, _| {
            assert!(picker.state.scan.is_none());
            assert!(!picker.scanning);
        });

        // "Don't scan" is highlighted to begin with.
        cx.simulate_keystrokes("enter");
        picker.read_with(cx, |picker, _| assert!(!picker.scanning));
        let state = crate::store::State::load(&dir.join(crate::STATE));
        assert_eq!(state.scan, Some(Scan::Off));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[gpui::test]
    fn turns_the_scan_off(cx: &mut TestAppContext) {
        let dir =
            std::env::temp_dir().join(format!("hearthstoned-settings-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".hearthstoned")).unwrap();
        std::fs::write(dir.join(crate::STATE), "scan = \"local\"").unwrap();

        let (picker, cx) = cx.add_window_view(|_, cx| Picker::new(dir.clone(), cx));
        cx.update(|window, cx| window.focus(&picker.read(cx).focus.clone(), cx));
        cx.run_until_parked();

        // A range that cannot be used is not saved. (Saving a usable one would really scan.)
        cx.simulate_keystrokes("s");
        cx.run_until_parked();
        cx.simulate_input(", 8.8.8.X");
        cx.simulate_keystrokes("enter");
        picker.read_with(cx, |picker, _| {
            let settings = picker.settings.as_ref().unwrap();
            assert!(settings.ranges.value.ends_with(", 8.8.8.X"));
            assert!(settings.error.contains("8.8.8.X"));
            assert!(picker.state.scan_ranges.is_empty());
        });
        cx.simulate_keystrokes("up enter");

        picker.read_with(cx, |picker, _| {
            assert!(picker.settings.is_none());
            assert!(!picker.scanning);
        });
        let state = crate::store::State::load(&dir.join(crate::STATE));
        assert_eq!(state.scan, Some(Scan::Off));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

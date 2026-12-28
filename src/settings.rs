//! The settings screen, and the first-launch question about scanning.

use gpui::{Context, Div, KeyDownEvent, Stateful, div, prelude::*, px, rgb};

use crate::realm::Scan;
use crate::{GLOW, LINE, MUTED, Picker, SURFACE, button, title};

const CHOICES: [(Scan, &str, &str); 3] = [
    (Scan::Off, "Off", "Do not look for servers."),
    (
        Scan::Local,
        "This network",
        "The 254 addresses around yours.",
    ),
    (
        Scan::Wide,
        "Wider network",
        "About 65,000 addresses. Takes several minutes and may trigger security alerts.",
    ),
];

impl Picker {
    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings = CHOICES.iter().position(|c| Some(c.0) == self.state.scan);
        cx.notify();
    }

    fn choose_scan(&mut self, index: usize, cx: &mut Context<Self>) {
        self.settings = None;
        let scan = CHOICES[index].0;
        if Some(scan) != self.state.scan {
            self.set_scan(scan, cx);
        }
        cx.notify();
    }

    fn set_scan(&mut self, scan: Scan, cx: &mut Context<Self>) {
        self.state.scan = Some(scan);
        self.save_state();
        self.start_scan(cx);
        cx.notify();
    }

    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        self.set_scan(if yes { Scan::Local } else { Scan::Off }, cx);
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
                    .child("You can change this later in Settings."),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(answer(true, "Scan"))
                    .child(answer(false, "Don’t scan")),
            )
    }

    pub fn settings_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(cursor) = self.settings else { return };
        match event.keystroke.key.as_str() {
            "up" => self.settings = Some(cursor.saturating_sub(1)),
            "down" => self.settings = Some((cursor + 1).min(CHOICES.len() - 1)),
            "enter" => self.choose_scan(cursor, cx),
            "escape" => self.settings = None,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn settings_view(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let choices = CHOICES.iter().enumerate().map(|(i, &(scan, label, note))| {
            let current = Some(scan) == self.state.scan;
            let highlighted = self.settings == Some(i);
            div()
                .id(i)
                .flex()
                .flex_shrink_0()
                .gap_3()
                .p_3()
                .bg(rgb(SURFACE))
                .border_2()
                .border_color(rgb(if highlighted { GLOW } else { SURFACE }))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(LINE)))
                // A mark as well as the highlight, to show which one is in force.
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
                .on_click(cx.listener(move |this, _, _, cx| this.choose_scan(i, cx)))
        });

        div()
            .id("settings-view")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(title("Network scan"))
            .child(
                div()
                    .pb_2()
                    .child("How far to look for servers each time Hearthstoned starts."),
            )
            .children(choices)
            .child(
                div()
                    .flex()
                    .pt_2()
                    .child(button("back", "Back", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.settings = None;
                            cx.notify();
                        },
                    ))),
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
            assert!(picker.scanning.is_none());
        });

        // "Don't scan" is highlighted to begin with.
        cx.simulate_keystrokes("enter");
        picker.read_with(cx, |picker, _| assert!(picker.scanning.is_none()));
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
        cx.simulate_keystrokes("s up enter");

        picker.read_with(cx, |picker, _| {
            assert!(picker.settings.is_none());
            assert!(picker.scanning.is_none());
        });
        let state = crate::store::State::load(&dir.join(crate::STATE));
        assert_eq!(state.scan, Some(Scan::Off));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

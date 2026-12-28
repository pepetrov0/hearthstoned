//! The "add realm" and "edit realm" form and its two text fields.

use std::ops::Range;

use gpui::{
    App, Bounds, Context, Div, ElementId, ElementInputHandler, EntityInputHandler, IntoElement,
    KeyDownEvent, Keystroke, Pixels, Point, Stateful, Styled, UTF16Selection, Window, canvas, div,
    prelude::*, px, rgb,
};

use crate::{CONFIG, ERROR, GLOW, GROUND, LINE, Picker, SURFACE, button, store, title};

const LABELS: [&str; 3] = [
    "Name",
    "Address, such as logon.example.com or 192.168.1.20",
    "Client version, such as 3.3.5a (optional)",
];

// shortcut: typing, pasting and deleting at the end only. Use a text input component
// if users need a cursor or selection.
#[derive(Default)]
pub struct TextField {
    pub value: String,
    /// Text an input method is still composing, shown after the value.
    composing: String,
}

impl TextField {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            composing: String::new(),
        }
    }

    /// Keeps the text that is still being composed.
    pub fn commit(&mut self) {
        self.value.push_str(&std::mem::take(&mut self.composing));
    }

    fn type_text(&mut self, text: &str) {
        self.composing.clear();
        self.value.extend(text.chars().filter(|c| !c.is_control()));
    }

    /// Handles deleting and pasting. Returns whether the key was one of those.
    pub fn key(&mut self, key: &Keystroke, cx: &mut App) -> bool {
        match key.key.as_str() {
            "backspace" => {
                self.value.pop();
            }
            "v" if key.modifiers.secondary(cx) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.type_text(text.trim());
                }
            }
            _ => return false,
        }
        true
    }

    pub fn view(&self, id: impl Into<ElementId>, focused: bool) -> Stateful<Div> {
        let text = div().flex_shrink_0().whitespace_nowrap();
        let field = div()
            .id(id)
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(px(44.))
            .px_3()
            .overflow_hidden()
            .bg(rgb(SURFACE))
            .border_2()
            .border_color(rgb(if focused { GLOW } else { LINE }))
            .cursor_text();
        if !focused {
            return field.child(text.child(self.value.clone()));
        }
        // Laid out from the right, so that text too long for the field keeps its end and
        // the caret in view.
        field
            .flex_row_reverse()
            .child(div().flex_1())
            .child(div().flex_shrink_0().w(px(2.)).h(px(20.)).bg(rgb(GLOW)))
            .child(text.child(format!("{}{}", self.value, self.composing)))
    }
}

#[derive(Default)]
pub struct Form {
    /// Name, address and client version.
    values: [TextField; 3],
    field: usize,
    /// The host of the realm being edited; `None` when adding one.
    editing: Option<String>,
    error: String,
    /// The Remove button was clicked once and now asks to confirm.
    confirm_remove: bool,
}

impl Form {
    fn focus(&mut self, field: usize) {
        self.values[self.field].commit();
        self.field = field;
    }
}

impl Picker {
    pub fn open_form(&mut self, cx: &mut Context<Self>) {
        self.form = Some(Form::default());
        cx.notify();
    }

    pub fn open_edit(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(realm) = self.realms.get(index) else {
            return;
        };
        self.form = Some(Form {
            values: [
                TextField::new(&realm.name),
                TextField::new(&realm.host),
                TextField::new(realm.version.clone().unwrap_or_default()),
            ],
            editing: Some(realm.host.clone()),
            ..Form::default()
        });
        cx.notify();
    }

    fn remove_realm(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else { return };
        let Some(host) = form.editing.clone() else {
            return;
        };
        match store::remove_realm(&self.dir.join(CONFIG), &host) {
            Ok(()) => {
                self.form = None;
                self.realms.retain(|r| r.host != host);
                self.selected = self.selected.min(self.realms.len());
                self.state.seen(&host);
                self.state.hidden.insert(host);
                self.save_state();
            }
            Err(e) => form.error = e,
        }
        cx.notify();
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        cx.notify();
    }

    fn save_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else { return };
        form.focus(form.field);
        let [name, host, version] = form.values.each_ref().map(|f| f.value.as_str());
        let old = form.editing.as_deref();
        match store::save_realm(&self.dir.join(CONFIG), old, name, host, version, false) {
            Ok(realm) => {
                let old = form.editing.take();
                self.form = None;
                self.load_icon(realm.host.clone(), cx);
                self.check(vec![realm.host.clone()], cx);
                self.state.hidden.remove(&realm.host);
                if old.as_deref() != Some(realm.host.as_str()) {
                    self.state.seen(&realm.host);
                }
                self.save_state();
                let replaced = old.as_deref().unwrap_or(&realm.host);
                let host = realm.host.clone();
                match self.realms.iter().position(|r| r.host == replaced) {
                    Some(i) => self.realms[i] = realm,
                    None => self.realms.push(realm),
                }
                crate::realm::sort(&mut self.realms);
                let saved = self.realms.iter().position(|r| r.host == host);
                self.selected = saved.unwrap_or(0);
                self.scroll.scroll_to_item(self.selected);
            }
            Err(e) => form.error = e,
        }
        cx.notify();
    }

    /// Keys that are not handled here go on to the text input.
    pub fn form_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else { return };
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" => self.close_form(cx),
            "tab" if key.modifiers.shift => form.focus(form.field.checked_sub(1).unwrap_or(2)),
            "up" => form.focus((form.field + LABELS.len() - 1) % LABELS.len()),
            "tab" | "down" => form.focus((form.field + 1) % LABELS.len()),
            "enter" if form.field == 0 => form.focus(1),
            "enter" => self.save_form(cx),
            "delete" if key.modifiers.secondary(cx) => self.remove_realm(cx),
            _ if form.values[form.field].key(key, cx) => form.error.clear(),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The text field that has the keyboard, if any.
    fn text_field(&self) -> Option<&TextField> {
        match (&self.form, &self.settings) {
            (Some(form), _) => Some(&form.values[form.field]),
            (None, Some(settings)) if settings.on => Some(&settings.ranges),
            _ => None,
        }
    }

    /// The same, with the error message that typing clears.
    fn text_field_mut(&mut self) -> Option<(&mut TextField, &mut String)> {
        match (&mut self.form, &mut self.settings) {
            (Some(form), _) => Some((&mut form.values[form.field], &mut form.error)),
            (None, Some(settings)) if settings.on => {
                Some((&mut settings.ranges, &mut settings.error))
            }
            _ => None,
        }
    }

    /// Connects the window's text input (keyboard layouts, input methods) to the text field.
    pub fn text_input(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (view, focus) = (cx.entity(), self.focus.clone());
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
            },
        )
        .size_0()
    }

    pub fn form_view(&self, form: &Form, cx: &mut Context<Self>) -> Stateful<Div> {
        let field = |i: usize, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().child(LABELS[i]))
                .child(
                    form.values[i]
                        .view(i, form.field == i)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(form) = &mut this.form {
                                form.focus(i);
                                cx.notify();
                            }
                        })),
                )
        };
        let editing = form.editing.is_some();
        let (heading, save) = if editing {
            ("Edit realm", "Save changes")
        } else {
            ("Add realm", "Add realm")
        };
        let remove = if form.confirm_remove {
            "Confirm removal"
        } else {
            "Remove"
        };

        div()
            .id("form")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .child(title(heading))
            .child(field(0, cx))
            .child(field(1, cx))
            .child(field(2, cx))
            .when(!form.error.is_empty(), |d| {
                d.child(div().text_color(rgb(ERROR)).child(form.error.clone()))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("save", save, true)
                            .bg(rgb(GLOW))
                            .text_color(rgb(GROUND))
                            .on_click(cx.listener(|this, _, _, cx| this.save_form(cx))),
                    )
                    .child(
                        button("cancel", "Cancel", false)
                            .on_click(cx.listener(|this, _, _, cx| this.close_form(cx))),
                    )
                    .when(editing, |d| {
                        d.child(div().flex_1()).child(
                            button("remove", remove, false)
                                .text_color(rgb(ERROR))
                                .on_click(cx.listener(|this, _, _, cx| match &mut this.form {
                                    Some(form) if !form.confirm_remove => {
                                        form.confirm_remove = true;
                                        cx.notify();
                                    }
                                    _ => this.remove_realm(cx),
                                })),
                        )
                    }),
            )
    }
}

/// The fields are append-only, so ranges are ignored and the caret is always at the end.
impl EntityInputHandler for Picker {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let field = self.text_field()?;
        let end = field.value.encode_utf16().count() + field.composing.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let field = self.text_field().filter(|f| !f.composing.is_empty())?;
        let start = field.value.encode_utf16().count();
        Some(start..start + field.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((field, _)) = self.text_field_mut() {
            field.commit();
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((field, error)) = self.text_field_mut() {
            field.type_text(text);
            error.clear();
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((field, _)) = self.text_field_mut() {
            field.composing = text.into();
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.text_field().is_some()
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn adds_a_realm_by_keyboard(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("hearthstoned-form-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("realms.toml"), "").unwrap();
        std::fs::create_dir_all(dir.join(".hearthstoned")).unwrap();
        std::fs::write(dir.join(crate::STATE), "scan = \"off\"").unwrap();

        let (picker, cx) = cx.add_window_view(|_, cx| Picker::new(dir.clone(), cx));
        cx.update(|window, cx| window.focus(&picker.read(cx).focus.clone(), cx));
        cx.run_until_parked();

        // With no realms the "add" row is already selected.
        cx.simulate_keystrokes("enter");
        cx.simulate_input("Homex");
        cx.simulate_keystrokes("backspace tab tab shift-tab");
        cx.simulate_input("127.0.0.1:1");
        cx.simulate_keystrokes("enter");

        picker.read_with(cx, |picker, _| {
            assert!(picker.form.is_none());
            assert_eq!(picker.realms[0].name, "Home");
            assert_eq!(picker.realms[0].host, "127.0.0.1:1");
        });
        let saved = std::fs::read_to_string(dir.join("realms.toml")).unwrap();
        assert_eq!(crate::realm::parse(&saved).unwrap().0.len(), 1);

        // Edit it, then remove it.
        cx.simulate_keystrokes("e");
        cx.run_until_parked();
        cx.simulate_input("2");
        cx.simulate_keystrokes("enter enter");
        picker.read_with(cx, |picker, _| assert_eq!(picker.realms[0].name, "Home2"));

        // The Remove button asks first; Ctrl+Delete does not.
        cx.simulate_keystrokes("e");
        cx.run_until_parked();
        let remove = cx.debug_bounds("remove").unwrap().center();
        cx.simulate_click(remove, gpui::Modifiers::default());
        picker.read_with(cx, |picker, _| assert_eq!(picker.realms.len(), 1));
        cx.simulate_keystrokes("ctrl-delete");
        picker.read_with(cx, |picker, _| {
            assert!(picker.realms.is_empty());
            assert!(picker.state.hidden.contains("127.0.0.1:1"));
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! Text an input method is composing, tied to the input it is composed in.
//!
//! The input method does not know that a prompt closed or that another pane has the keyboard,
//! and would finish its text in whatever input comes next. A secret meant for a hidden prompt
//! would then show up in the shell. So text only ever goes to the input it was begun in.

use winit::event::Ime;

/// The input that typed and composed text goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyboardInput {
    /// The window does not have the keyboard.
    #[default]
    None,
    Pane(u64),
    Search,
    Palette,
    /// A prompt for one placeholder of a playbook command.
    Prompt {
        index: usize,
        secret: bool,
    },
}

#[derive(Debug, Default)]
pub struct Composition {
    input: KeyboardInput,
    /// The text so far, and the caret's byte offset in it.
    text: Option<(String, Option<usize>)>,
    /// The text was thrown away. What the input method still sends belongs to it, until it
    /// begins anew.
    dropping: bool,
}

impl Composition {
    /// `input` has the keyboard now. If it is another one than before, what was being composed
    /// is thrown away. Returns whether the input method has to be told to give up.
    #[must_use]
    pub fn move_to(&mut self, input: KeyboardInput) -> bool {
        if input == self.input {
            return false;
        }
        let left = std::mem::replace(&mut self.input, input);
        // The input method may hold keys of a secret that it has not reported yet.
        let was_secret = matches!(left, KeyboardInput::Prompt { secret: true, .. });
        let give_up = self.text.take().is_some() || was_secret;
        self.dropping |= give_up;
        give_up
    }

    /// Take an event of the input method. Returns finished text to insert.
    pub fn handle(&mut self, event: Ime) -> Option<String> {
        match event {
            Ime::Enabled => {
                self.text = None;
                self.dropping = false;
            }
            Ime::Preedit(text, caret) => {
                self.text = (!text.is_empty() && !self.dropping)
                    .then(|| (text, caret.map(|(start, _)| start)));
            }
            Ime::Commit(text) => {
                self.text = None;
                return (!self.dropping).then_some(text);
            }
            Ime::Disabled => self.text = None,
        }
        None
    }

    /// The text being composed in `input`, and the caret's byte offset in it.
    pub fn text_in(&self, input: KeyboardInput) -> Option<(&str, Option<usize>)> {
        let (text, caret) = self.text.as_ref()?;
        (input == self.input).then_some((text.as_str(), *caret))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: KeyboardInput = KeyboardInput::Prompt {
        index: 0,
        secret: true,
    };
    const SHELL: KeyboardInput = KeyboardInput::Pane(1);

    fn composing(input: KeyboardInput) -> Composition {
        let mut composition = Composition::default();
        assert!(!composition.move_to(input));
        composition.handle(Ime::Enabled);
        composition.handle(Ime::Preedit("geh".into(), Some((3, 3))));
        assert_eq!(composition.text_in(input), Some(("geh", Some(3))));
        composition
    }

    #[test]
    fn finished_text_goes_to_the_input_it_was_composed_in() {
        let mut composition = composing(SHELL);
        assert!(!composition.move_to(SHELL));
        assert_eq!(composition.handle(Ime::Preedit(String::new(), None)), None);
        assert_eq!(
            composition.handle(Ime::Commit("geheim".into())).as_deref(),
            Some("geheim")
        );
        assert_eq!(composition.text_in(SHELL), None);
        // Some input methods commit without composing first.
        assert_eq!(
            composition.handle(Ime::Commit("é".into())).as_deref(),
            Some("é")
        );
    }

    #[test]
    fn nothing_of_a_composition_outlives_its_input() {
        for left in [SECRET, SHELL, KeyboardInput::Palette, KeyboardInput::Search] {
            let mut composition = composing(left);
            let next = KeyboardInput::Pane(2);
            // Even before the move is noticed the text is not shown anywhere else.
            assert_eq!(composition.text_in(next), None);
            assert!(composition.move_to(next));
            for late in [
                Ime::Preedit("gehe".into(), None),
                Ime::Preedit(String::new(), None),
                Ime::Commit("geheim".into()),
                Ime::Disabled,
                Ime::Commit("geheim".into()),
            ] {
                assert_eq!(composition.handle(late), None);
                assert_eq!(composition.text_in(next), None);
            }
            // Also when the first input has the keyboard again.
            assert!(!composition.move_to(left));
            assert_eq!(composition.handle(Ime::Commit("geheim".into())), None);

            composition.handle(Ime::Enabled);
            assert_eq!(
                composition.handle(Ime::Commit("ü".into())).as_deref(),
                Some("ü")
            );
        }
    }

    #[test]
    fn a_secret_prompt_ends_its_composition_also_when_none_is_known() {
        let mut composition = Composition::default();
        assert!(!composition.move_to(SECRET));
        assert!(composition.move_to(SHELL));
        assert_eq!(composition.handle(Ime::Commit("geheim".into())), None);

        // Other inputs have nothing to hide, so the input method is left alone.
        let mut composition = Composition::default();
        for input in [SHELL, KeyboardInput::Search, KeyboardInput::Palette] {
            assert!(!composition.move_to(input));
        }
    }
}

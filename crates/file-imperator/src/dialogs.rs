//! Small dialogs of our own.

use fi_core::fileop::ConflictChoice;
use patois::t;
use wx_utils::{add_ok_cancel_footer, bind_enter_confirms, build_ok_cancel_buttons, dialog_padding};
use wxdragon::prelude::*;

/// Asks for one line of text, starting from `initial`, fully selected so typing replaces it.
/// `None` when cancelled; otherwise the text as typed, which may be empty.
pub fn prompt(parent: &dyn WxWidget, title: &str, label: &str, initial: &str) -> Option<String> {
	let dialog = Dialog::builder(parent, title).build();
	let padding = dialog_padding(&dialog);
	// Made before the edit box, so screen readers take it as the box's name.
	let caption = StaticText::builder(&dialog).with_label(label).build();
	let text = TextCtrl::builder(&dialog)
		.with_value(initial)
		.with_style(TextCtrlStyle::ProcessEnter)
		.with_size(dialog.from_dip(Size::new(420, -1)))
		.build();
	bind_enter_confirms(&dialog, text);
	// TRANSLATORS: Button that accepts what was typed in a small dialog
	let (ok_button, cancel_button) = build_ok_cancel_buttons(&dialog, &t("OK"));
	let content = BoxSizer::builder(Orientation::Vertical).build();
	content.add(&caption, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, padding);
	content.add(&text, 0, SizerFlag::Expand | SizerFlag::All, padding);
	add_ok_cancel_footer(content, ok_button, cancel_button);
	dialog.set_sizer_and_fit(content, true);
	dialog.centre();
	text.set_focus();
	text.select_all();
	let answer = (dialog.show_modal() == ID_OK).then(|| text.get_value());
	dialog.destroy();
	answer
}

const ID_REPLACE: i32 = ID_HIGHEST + 1;
const ID_KEEP_BOTH: i32 = ID_HIGHEST + 2;
const ID_SKIP: i32 = ID_HIGHEST + 3;
const ID_SEPARATELY: i32 = ID_HIGHEST + 4;

/// The answer to [`ask_conflict`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictAnswer {
	/// For the items the question was about.
	Choice(ConflictChoice),
	/// For the item asked about and every one after it ("Apply to all" was checked).
	ToAll(ConflictChoice),
	/// Ask again about each item on its own.
	Separately,
}

/// The checkbox [`ask_conflict`] offers, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictCheckbox {
	/// None: the question is about one item only.
	None,
	/// "Decide separately for each item", when asking about several items at once: checking it ends the question
	/// with [`ConflictAnswer::Separately`].
	Separately,
	/// "Apply to all", when asking about one item of several: the choice stands for the items after it too.
	ApplyToAll,
}

/// Asks what to do about pasted items whose names are taken where they go: replace them, keep both, or skip them.
/// `checkbox` adds a way to decide for each item, or to answer for the rest. `None` when cancelled. Replace is the
/// default.
pub fn ask_conflict(parent: &dyn WxWidget, message: &str, checkbox: ConflictCheckbox) -> Option<ConflictAnswer> {
	// TRANSLATORS: Title of the question asked when pasted items have the same names as items already there
	let dialog = Dialog::builder(parent, &t("Items already there")).build();
	let padding = dialog_padding(&dialog);
	let label = StaticText::builder(&dialog).with_label(message).build();
	// Made before the buttons, so it comes before them in the tab order, as it does on screen.
	let check = match checkbox {
		ConflictCheckbox::None => None,
		// TRANSLATORS: Checkbox in the question about several pasted items whose names are taken: checking it asks about each one in turn
		ConflictCheckbox::Separately => Some(t("&Decide separately for each item")),
		// TRANSLATORS: Checkbox in the question about one pasted item whose name is taken: the choice is used for the items after it too
		ConflictCheckbox::ApplyToAll => Some(t("&Apply to all")),
	}
	.map(|text| CheckBox::builder(&dialog).with_label(&text).build());
	if let Some(check) = check
		&& checkbox == ConflictCheckbox::Separately
	{
		check.on_toggled(move |event| {
			if event.is_checked() {
				dialog.end_modal(ID_SEPARATELY);
			}
		});
	}
	let button = |id: i32, label: &str| Button::builder(&dialog).with_id(id).with_label(label).build();
	// TRANSLATORS: Button that replaces the items already there with the pasted ones (folders are merged)
	let replace = button(ID_REPLACE, &t("&Replace"));
	// TRANSLATORS: Button that pastes the items under new names, keeping the ones already there
	let keep_both = button(ID_KEEP_BOTH, &t("&Keep both"));
	// TRANSLATORS: Button that leaves out the items whose names are taken, pasting the rest
	let skip = button(ID_SKIP, &t("&Skip"));
	// TRANSLATORS: Label for the cancellation button
	let cancel = button(ID_CANCEL, &t("Cancel"));
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	for (button, id) in [(replace, ID_REPLACE), (keep_both, ID_KEEP_BOTH), (skip, ID_SKIP)] {
		button.on_click(move |_| dialog.end_modal(id));
		buttons.add(&button, 0, SizerFlag::Left, padding);
	}
	buttons.add(&cancel, 0, SizerFlag::Left, padding);
	dialog.set_escape_id(ID_CANCEL);
	dialog.set_affirmative_id(ID_REPLACE);
	replace.set_default();
	let content = BoxSizer::builder(Orientation::Vertical).build();
	content.add(&label, 0, SizerFlag::All, padding);
	if let Some(check) = &check {
		content.add(check, 0, SizerFlag::Left | SizerFlag::Right, padding);
	}
	content.add_sizer(&buttons, 0, SizerFlag::AlignRight | SizerFlag::All, padding);
	dialog.set_sizer_and_fit(content, true);
	dialog.centre();
	replace.set_focus();
	let id = dialog.show_modal();
	let to_all = checkbox == ConflictCheckbox::ApplyToAll && check.is_some_and(|check| check.is_checked());
	let answer_with = if to_all { ConflictAnswer::ToAll } else { ConflictAnswer::Choice };
	let answer = match id {
		ID_REPLACE => Some(answer_with(ConflictChoice::Replace)),
		ID_KEEP_BOTH => Some(answer_with(ConflictChoice::KeepBoth)),
		ID_SKIP => Some(answer_with(ConflictChoice::Skip)),
		ID_SEPARATELY => Some(ConflictAnswer::Separately),
		_ => None,
	};
	dialog.destroy();
	answer
}

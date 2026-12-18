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
	/// The same for every item whose name is taken.
	All(ConflictChoice),
	/// Ask again about each item on its own.
	Separately,
}

/// Asks what to do about pasted items whose names are taken where they go: replace them, keep both, or skip them,
/// or (with `separately`, when several names are taken) decide for each one. `None` when cancelled. Replace is the
/// default.
pub fn ask_conflict(parent: &dyn WxWidget, message: &str, separately: bool) -> Option<ConflictAnswer> {
	// TRANSLATORS: Title of the question asked when pasted items have the same names as items already there
	let dialog = Dialog::builder(parent, &t("Items already there")).build();
	let padding = dialog_padding(&dialog);
	let label = StaticText::builder(&dialog).with_label(message).build();
	let button = |id: i32, label: &str| Button::builder(&dialog).with_id(id).with_label(label).build();
	// TRANSLATORS: Button that replaces the items already there with the pasted ones (folders are merged)
	let replace = button(ID_REPLACE, &t("&Replace"));
	// TRANSLATORS: Button that pastes the items under new names, keeping the ones already there
	let keep_both = button(ID_KEEP_BOTH, &t("&Keep both"));
	// TRANSLATORS: Button that leaves out the items whose names are taken, pasting the rest
	let skip = button(ID_SKIP, &t("&Skip"));
	let mut choices = vec![(replace, ID_REPLACE), (keep_both, ID_KEEP_BOTH), (skip, ID_SKIP)];
	if separately {
		// TRANSLATORS: Button that asks again about each pasted item whose name is taken, one at a time
		choices.push((button(ID_SEPARATELY, &t("&Decide separately for each item")), ID_SEPARATELY));
	}
	// TRANSLATORS: Label for the cancellation button
	let cancel = button(ID_CANCEL, &t("Cancel"));
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	for &(button, id) in &choices {
		button.on_click(move |_| dialog.end_modal(id));
		buttons.add(&button, 0, SizerFlag::Left, padding);
	}
	buttons.add(&cancel, 0, SizerFlag::Left, padding);
	dialog.set_escape_id(ID_CANCEL);
	dialog.set_affirmative_id(ID_REPLACE);
	replace.set_default();
	let content = BoxSizer::builder(Orientation::Vertical).build();
	content.add(&label, 0, SizerFlag::All, padding);
	content.add_sizer(&buttons, 0, SizerFlag::AlignRight | SizerFlag::All, padding);
	dialog.set_sizer_and_fit(content, true);
	dialog.centre();
	replace.set_focus();
	let answer = match dialog.show_modal() {
		ID_REPLACE => Some(ConflictAnswer::All(ConflictChoice::Replace)),
		ID_KEEP_BOTH => Some(ConflictAnswer::All(ConflictChoice::KeepBoth)),
		ID_SKIP => Some(ConflictAnswer::All(ConflictChoice::Skip)),
		ID_SEPARATELY => Some(ConflictAnswer::Separately),
		_ => None,
	};
	dialog.destroy();
	answer
}

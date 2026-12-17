//! Small dialogs of our own.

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

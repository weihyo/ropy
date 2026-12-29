use gpui_kit::{
    Context, Window,
    component::{
        WindowExt,
        button::ButtonVariant,
        dialog::{DialogButtonProps, DialogId},
    },
};
use rust_i18n::t;

use super::RopyBoard;

pub(super) fn open(window: &mut Window, cx: &mut Context<'_, RopyBoard>) -> DialogId {
    let owner = cx.weak_entity();
    window.open_alert_dialog(cx, move |dialog, _, _cx| {
        let confirm_owner = owner.clone();
        let close_owner = owner.clone();
        dialog
            .confirm()
            .title(t!("delete_confirm_title"))
            .description(t!("delete_confirm_message"))
            .button_props(
                DialogButtonProps::default()
                    .ok_variant(ButtonVariant::Danger)
                    .ok_text(t!("delete_confirm_button"))
                    .cancel_text(t!("delete_confirm_cancel")),
            )
            .on_ok(move |_, window, cx| {
                let _ =
                    confirm_owner.update(cx, |board, cx| board.confirm_pending_delete(window, cx));
                true
            })
            .on_close(move |_, _, cx| {
                let _ = close_owner.update(cx, RopyBoard::cancel_pending_delete);
            })
    })
}

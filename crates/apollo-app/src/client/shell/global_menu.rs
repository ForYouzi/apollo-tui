use super::*;

use crate::input::KeybindAction;

pub(super) fn global_menu_attention(snapshot: &ClientShellSnapshot) -> bool {
    snapshot.integration_updates_available
}

pub(super) fn global_menu_item_has_badge(
    snapshot: &ClientShellSnapshot,
    action: KeybindAction,
) -> bool {
    action == KeybindAction::Settings && snapshot.integration_updates_available
}

pub(super) const GLOBAL_MENU_ITEMS: [(&str, KeybindAction); 4] = [
    ("settings", KeybindAction::Settings),
    ("keybinds", KeybindAction::Help),
    ("reload config", KeybindAction::ReloadConfig),
    ("detach", KeybindAction::Detach),
];

impl ClientShellState {
    pub(super) fn toggle_global_menu(&mut self) {
        if matches!(self.overlay, Some(ClientShellOverlay::GlobalMenu(_))) {
            self.overlay = None;
        } else {
            self.overlay = Some(ClientShellOverlay::GlobalMenu(ClientGlobalMenuOverlay {
                highlighted: 0,
            }));
        }
    }

    pub(super) fn move_global_menu_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::GlobalMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        menu.highlighted = (menu.highlighted as isize + delta)
            .clamp(0, GLOBAL_MENU_ITEMS.len() as isize - 1) as usize;
    }

    pub(super) fn activate_global_menu_item(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let Some((_, action)) = GLOBAL_MENU_ITEMS
            .get(index)
            .filter(|_| self.snapshot.is_some())
        else {
            return;
        };
        self.overlay = None;
        self.record_binding(crate::input::KeybindMatch::Action(*action), outcome);
        outcome.repaint = true;
    }
}

//! Presentation preferences never change the underlying transcript or runtime.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct Visibility {
    pub tools: bool,
    pub reasoning: bool,
}

impl Default for Visibility {
    fn default() -> Self {
        Self {
            tools: true,
            reasoning: true,
        }
    }
}

impl From<&crate::store::UiSettings> for Visibility {
    fn from(settings: &crate::store::UiSettings) -> Self {
        Self {
            tools: settings.show_tool_calls,
            reasoning: settings.show_reasoning,
        }
    }
}

impl Visibility {
    pub fn includes(self, item: &ChatItem, provider: Provider) -> bool {
        if !super::should_render_message_item(item, provider) {
            return false;
        }
        match item.kind {
            ItemKind::Reasoning => self.reasoning,
            // Required interaction and failures stay available even in a quiet transcript.
            ItemKind::Tool => {
                self.tools
                    || super::super::tools::is_tool_edit(item)
                    || tool_waiting_for_approval(item)
                    || super::super::user_input::history(item).is_some()
                    || tool_failed(item)
            }
            _ => true,
        }
    }
}

impl ConduitApp {
    pub(in crate::app) fn set_tool_calls_visible(&mut self, visible: bool) {
        self.store.ui.show_tool_calls = visible;
        self.refresh_chat_visibility();
    }

    pub(in crate::app) fn set_reasoning_visible(&mut self, visible: bool) {
        self.store.ui.show_reasoning = visible;
        self.refresh_chat_visibility();
    }

    fn refresh_chat_visibility(&mut self) {
        self.sync_chat_rows();
        self.scroll.remeasure_items(0..self.scroll.item_count());
        self.session_control.agent_navigation.remeasure_messages();
    }
}

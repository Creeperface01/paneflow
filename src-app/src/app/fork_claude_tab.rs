use gpui::{Context, Window};

use crate::PaneFlowApp;
use crate::agent_launcher::{AgentLaunch, TerminalAgent};
use crate::app::pane_palette::{Preset, PresetSource};

pub(crate) const CLAUDE_HIDDEN: &str = "Claude Code is hidden in Settings > Agents";

pub(crate) fn claude_preset_index(presets: &[Preset]) -> Option<usize> {
    let is_claude = |preset: &Preset| matches!(&preset.source, PresetSource::Agent(launch) if launch.agent() == TerminalAgent::ClaudeCode);
    presets
        .iter()
        .position(|preset| {
            matches!(
                &preset.source,
                PresetSource::Agent(AgentLaunch::Builtin(TerminalAgent::ClaudeCode))
            )
        })
        .or_else(|| presets.iter().position(is_claude))
}

impl PaneFlowApp {
    pub(crate) fn open_claude_tab(
        &mut self,
        ws_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_pane_palette(ws_idx, window, cx);
        if self.pane_palette.is_none() {
            return;
        }
        match claude_preset_index(&self.pane_palette_presets(ws_idx)) {
            Some(idx) => self.pane_palette_launch(idx, window, cx),
            None => self.pane_palette_set_error(CLAUDE_HIDDEN, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell() -> Preset {
        Preset {
            label: "Terminal".to_string(),
            source: PresetSource::Shell,
        }
    }

    fn builtin(agent: TerminalAgent) -> Preset {
        Preset {
            label: agent.display_name().to_string(),
            source: PresetSource::Agent(AgentLaunch::Builtin(agent)),
        }
    }

    fn claude_variant() -> Option<Preset> {
        let preset = TerminalAgent::ClaudeCode
            .runtime()
            .suggested_presets
            .first()?;
        Some(Preset {
            label: "Claude variant".to_string(),
            source: PresetSource::Agent(AgentLaunch::Preset(TerminalAgent::ClaudeCode, preset)),
        })
    }

    #[test]
    fn the_builtin_claude_entry_is_picked() {
        let presets = [
            shell(),
            builtin(TerminalAgent::Codex),
            builtin(TerminalAgent::ClaudeCode),
        ];
        assert_eq!(claude_preset_index(&presets), Some(2));
    }

    #[test]
    fn the_builtin_entry_wins_over_a_suggested_preset() {
        let Some(variant) = claude_variant() else {
            return;
        };
        let presets = [shell(), variant, builtin(TerminalAgent::ClaudeCode)];
        assert_eq!(claude_preset_index(&presets), Some(2));
    }

    #[test]
    fn another_claude_entry_is_used_when_the_builtin_is_hidden() {
        let Some(variant) = claude_variant() else {
            return;
        };
        let presets = [shell(), builtin(TerminalAgent::Codex), variant];
        assert_eq!(claude_preset_index(&presets), Some(2));
    }

    #[test]
    fn no_claude_entry_gives_none() {
        let presets = [shell(), builtin(TerminalAgent::Codex)];
        assert_eq!(claude_preset_index(&presets), None);
    }
}

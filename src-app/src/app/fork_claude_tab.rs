use std::collections::HashMap;

use gpui::{Context, Window};
use paneflow_config::schema::TabTitleSource;
use paneflow_fork::LinkValue;

use crate::PaneFlowApp;
use crate::agent_launcher::{AgentLaunch, TerminalAgent};
use crate::app::pane_palette::{PalettePlacement, Preset, PresetSource};
use crate::app::workspace_ops::SurfaceLaunch;
use crate::terminal::shell::resolve_default_shell;
use crate::terminal::types::ShellQuoting;

pub(crate) const CLAUDE_HIDDEN: &str = "Claude Code is hidden in Settings > Agents";
pub(crate) const FIRST_MESSAGE_ENV: &str = "PANEFLOW_FORK_FIRST_MESSAGE";

pub(crate) struct ClaudeStart {
    pub message: String,
    pub title: String,
    pub link: LinkValue,
}

pub(crate) fn first_message_argument(quoting: ShellQuoting) -> Option<&'static str> {
    match quoting {
        ShellQuoting::Posix => Some("\"$PANEFLOW_FORK_FIRST_MESSAGE\""),
        ShellQuoting::PowerShell => Some("$env:PANEFLOW_FORK_FIRST_MESSAGE"),
        ShellQuoting::Cmd | ShellQuoting::Wsl => None,
    }
}

pub(crate) fn first_message_quoting(shell: &str) -> Option<ShellQuoting> {
    let mut parts = shell.rsplit(['/', '\\']);
    let basename = parts.next().unwrap_or(shell).to_ascii_lowercase();
    let parent = parts.next().unwrap_or_default();
    match basename.trim_end_matches(".exe") {
        "bash" if parent.eq_ignore_ascii_case("system32") => None,
        "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "ash" | "mksh" => {
            Some(ShellQuoting::Posix)
        }
        "pwsh" | "powershell" => Some(ShellQuoting::PowerShell),
        _ => None,
    }
}

pub(crate) fn with_first_message(
    command: String,
    mut env: HashMap<String, String>,
    message: &str,
    quoting: ShellQuoting,
) -> (String, HashMap<String, String>) {
    let Some(argument) = first_message_argument(quoting) else {
        return (command, env);
    };
    let value = match quoting {
        ShellQuoting::PowerShell => format!(" {}", windows_argument_safe(message).trim_start()),
        _ if message.starts_with('-') => format!(" {message}"),
        _ => message.to_string(),
    };
    env.insert(FIRST_MESSAGE_ENV.to_string(), value);
    (format!("{command} {argument}"), env)
}

pub(crate) fn windows_argument_safe(message: &str) -> String {
    let mapped: String = message
        .chars()
        .map(|c| match c {
            '"' => '\'',
            '\r' | '\n' => ' ',
            '%' => '\u{FF05}',
            '!' => '\u{FF01}',
            c => c,
        })
        .collect();
    mapped.trim_end_matches('\\').to_string()
}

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

    pub(crate) fn open_claude_tab_with(
        &mut self,
        ws_idx: usize,
        start: ClaudeStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if ws_idx >= self.workspaces.len() {
            return false;
        }
        let presets = self.pane_palette_presets(ws_idx);
        let Some(preset) =
            claude_preset_index(&presets).and_then(|idx| presets.into_iter().nth(idx))
        else {
            self.open_claude_tab(ws_idx, window, cx);
            return false;
        };
        if let Err(message) = preset.ensure_launchable() {
            self.show_toast(message, cx);
            return false;
        }
        let Some(command) = preset.command(&self.cached_config) else {
            return false;
        };
        self.commit_rename(cx);
        self.dismiss_transient_surfaces();
        let mut env = preset.env().unwrap_or_default();
        if preset.opens_a_team() {
            env.insert(
                crate::tmux_compat::TEAM_ENV.to_string(),
                self.tmux_teams.issue(),
            );
        }
        let configured = self
            .cached_config
            .default_shell
            .as_deref()
            .map(str::trim)
            .filter(|shell| !shell.is_empty());
        let (command, env) = match first_message_quoting(&resolve_default_shell(configured)) {
            Some(quoting) => with_first_message(command, env, &start.message, quoting),
            None => (command, env),
        };
        let launch = SurfaceLaunch {
            command: Some(command),
            env: (!env.is_empty()).then_some(env),
        };
        self.fork_discard_palette_in_active_tab(ws_idx);
        if !self.open_tab_with_surface(
            ws_idx,
            start.title.clone(),
            preset.profile(),
            launch,
            window,
            cx,
        ) {
            return false;
        }
        let pane = self.workspaces.get_mut(ws_idx).and_then(|ws| {
            let tab = ws.active_tab_mut();
            tab.set_title(&start.title, TabTitleSource::User);
            tab.root.as_ref().and_then(|root| root.first_leaf())
        });
        let surface = pane.and_then(|pane| {
            pane.read(cx)
                .terminals()
                .next()
                .map(|terminal| terminal.entity_id().as_u64())
        });
        if let Some(surface) = surface {
            self.fork_links.hold_launch(surface, start.link);
        }
        self.save_session(cx);
        true
    }

    fn fork_discard_palette_in_active_tab(&mut self, ws_idx: usize) {
        let Some(ws) = self.workspaces.get(ws_idx) else {
            return;
        };
        let active = ws.active_tab().id;
        let fills_palette_tab = self.pane_palette.as_ref().is_some_and(|palette| {
            palette.ws_id == ws.id
                && matches!(palette.placement, PalettePlacement::Tab { tab_id } if tab_id == active)
        });
        if fills_palette_tab {
            self.pane_palette = None;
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

    fn claude_variant() -> Preset {
        let preset = TerminalAgent::ClaudeCode
            .runtime()
            .suggested_presets
            .first()
            .expect("Claude Code ships a suggested preset");
        Preset {
            label: "Claude variant".to_string(),
            source: PresetSource::Agent(AgentLaunch::Preset(TerminalAgent::ClaudeCode, preset)),
        }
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
        let presets = [
            shell(),
            claude_variant(),
            builtin(TerminalAgent::ClaudeCode),
        ];
        assert_eq!(claude_preset_index(&presets), Some(2));
    }

    #[test]
    fn another_claude_entry_is_used_when_the_builtin_is_hidden() {
        let presets = [shell(), builtin(TerminalAgent::Codex), claude_variant()];
        assert_eq!(claude_preset_index(&presets), Some(2));
    }

    #[test]
    fn no_claude_entry_gives_none() {
        let presets = [shell(), builtin(TerminalAgent::Codex)];
        assert_eq!(claude_preset_index(&presets), None);
    }

    #[test]
    fn the_typed_command_never_contains_the_message() {
        let message = "Fix \"x\"; rm -rf ~ $(whoami) `id`\nmore";
        let env = HashMap::from([("KEEP".to_string(), "1".to_string())]);
        let (command, env) =
            with_first_message("clear && claude".into(), env, message, ShellQuoting::Posix);
        assert_eq!(command, "clear && claude \"$PANEFLOW_FORK_FIRST_MESSAGE\"");
        assert_eq!(
            env.get(FIRST_MESSAGE_ENV).map(String::as_str),
            Some(message)
        );
        assert_eq!(env.get("KEEP").map(String::as_str), Some("1"));
        for fragment in ["rm", "$(", "`", "\n"] {
            assert!(
                !command.contains(fragment),
                "{fragment:?} reached the typed command"
            );
        }
    }

    #[test]
    fn powershell_reads_the_message_from_its_env_drive() {
        let message = "Fix \"x\"; Remove-Item -Recurse ~ $(whoami)";
        let (command, env) = with_first_message(
            "Clear-Host; claude".into(),
            HashMap::new(),
            message,
            ShellQuoting::PowerShell,
        );
        assert_eq!(
            command,
            "Clear-Host; claude $env:PANEFLOW_FORK_FIRST_MESSAGE"
        );
        assert_eq!(
            env.get(FIRST_MESSAGE_ENV).map(String::as_str),
            Some(" Fix 'x'; Remove-Item -Recurse ~ $(whoami)")
        );
        assert!(!command.contains("Remove-Item"));
    }

    #[test]
    fn powershell_gets_one_argument_without_quotes_breaks_or_a_trailing_backslash() {
        let message = "Fix \"x\" in C:\\dir\r\nthen \"y\"\\\\";
        assert_eq!(
            windows_argument_safe(message),
            "Fix 'x' in C:\\dir  then 'y'"
        );
        let (command, env) = with_first_message(
            "Clear-Host; claude".into(),
            HashMap::new(),
            message,
            ShellQuoting::PowerShell,
        );
        assert_eq!(
            command,
            "Clear-Host; claude $env:PANEFLOW_FORK_FIRST_MESSAGE"
        );
        let stored = env.get(FIRST_MESSAGE_ENV).expect("the message");
        assert_eq!(stored, " Fix 'x' in C:\\dir  then 'y'");
        assert!(!stored.contains(['"', '\r', '\n']));
        assert!(!stored.ends_with('\\'));
    }

    #[test]
    fn posix_keeps_quotes_and_line_breaks_in_the_message() {
        let message = "Fix \"x\"\nC:\\dir\\";
        let (_, env) = with_first_message(
            "clear && claude".into(),
            HashMap::new(),
            message,
            ShellQuoting::Posix,
        );
        assert_eq!(
            env.get(FIRST_MESSAGE_ENV).map(String::as_str),
            Some(message)
        );
    }

    #[test]
    fn a_message_that_starts_with_a_dash_is_never_read_as_a_flag() {
        let stored = |message: &str, quoting| {
            let (_, env) = with_first_message("claude".into(), HashMap::new(), message, quoting);
            env.get(FIRST_MESSAGE_ENV).cloned().expect("the message")
        };
        for quoting in [ShellQuoting::Posix, ShellQuoting::PowerShell] {
            assert_eq!(
                stored("--dangerously-skip-permissions", quoting),
                " --dangerously-skip-permissions",
                "{quoting:?}"
            );
        }
        assert_eq!(stored("Fix -x now", ShellQuoting::Posix), "Fix -x now");
        assert_eq!(stored("\n-x", ShellQuoting::PowerShell), " -x");
    }

    #[test]
    fn cmd_never_expands_a_variable_in_the_powershell_message() {
        let message = "x %CMDCMDLINE:~-1% & calc & rem !x!";
        let safe = windows_argument_safe(message);
        assert_eq!(
            safe,
            "x \u{FF05}CMDCMDLINE:~-1\u{FF05} & calc & rem \u{FF01}x\u{FF01}"
        );
        assert!(!safe.contains(['%', '!']));
        let (command, env) = with_first_message(
            "Clear-Host; claude".into(),
            HashMap::new(),
            message,
            ShellQuoting::PowerShell,
        );
        assert_eq!(
            command,
            "Clear-Host; claude $env:PANEFLOW_FORK_FIRST_MESSAGE"
        );
        let stored = env.get(FIRST_MESSAGE_ENV).expect("the message");
        assert!(!stored.contains(['%', '!', '"']));
    }

    #[test]
    fn only_known_shells_get_a_first_message() {
        for shell in [
            "nu",
            "/opt/homebrew/bin/nu",
            "elvish",
            "xonsh",
            "/usr/local/bin/some-shell",
            "cmd.exe",
            "C:\\Windows\\System32\\wsl.exe",
            "C:\\Windows\\System32\\bash.exe",
            "c:\\windows\\SYSTEM32\\BASH.EXE",
        ] {
            assert_eq!(first_message_quoting(shell), None, "{shell}");
        }
        for shell in [
            "/bin/zsh",
            "/opt/homebrew/bin/fish",
            "bash",
            "/bin/sh",
            "C:\\Program Files\\Git\\bin\\bash.exe",
        ] {
            assert_eq!(
                first_message_quoting(shell),
                Some(ShellQuoting::Posix),
                "{shell}"
            );
        }
        for shell in [
            "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
            "powershell.exe",
            "/usr/local/bin/pwsh",
        ] {
            assert_eq!(
                first_message_quoting(shell),
                Some(ShellQuoting::PowerShell),
                "{shell}"
            );
        }
    }

    #[test]
    fn powershell_always_wraps_the_message_in_quotes() {
        let message = "x&calc|y<z>^w";
        let (command, env) = with_first_message(
            "Clear-Host; claude".into(),
            HashMap::new(),
            message,
            ShellQuoting::PowerShell,
        );
        assert_eq!(
            command,
            "Clear-Host; claude $env:PANEFLOW_FORK_FIRST_MESSAGE"
        );
        let stored = env.get(FIRST_MESSAGE_ENV).expect("the message");
        assert_eq!(stored, " x&calc|y<z>^w");
        assert!(stored.starts_with(' ') && !stored.starts_with("  "));
        assert!(!stored.contains('"'));
        let (_, env) = with_first_message(
            "claude".into(),
            HashMap::new(),
            "  Fix x",
            ShellQuoting::PowerShell,
        );
        assert_eq!(
            env.get(FIRST_MESSAGE_ENV).map(String::as_str),
            Some(" Fix x")
        );
    }

    #[test]
    fn cmd_gets_no_first_message() {
        for quoting in [ShellQuoting::Cmd, ShellQuoting::Wsl] {
            assert_eq!(first_message_argument(quoting), None);
            let env = HashMap::from([("KEEP".to_string(), "1".to_string())]);
            let (command, kept) =
                with_first_message("cls && claude".into(), env.clone(), "Fix x", quoting);
            assert_eq!(command, "cls && claude");
            assert_eq!(kept, env);
        }
    }

    #[test]
    fn the_host_never_records_the_first_message() {
        assert!(paneflow_host::env::is_launch_only_env_key(
            FIRST_MESSAGE_ENV
        ));
    }

    #[test]
    fn the_shell_reference_and_the_host_name_the_same_variable() {
        for quoting in [ShellQuoting::Posix, ShellQuoting::PowerShell] {
            let argument = first_message_argument(quoting).expect("an argument");
            assert!(argument.contains(FIRST_MESSAGE_ENV), "{argument}");
        }
        assert!(paneflow_host::env::LAUNCH_ONLY_ENV.contains(&FIRST_MESSAGE_ENV));
    }
}

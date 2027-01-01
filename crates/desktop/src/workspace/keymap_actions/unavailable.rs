pub(super) fn action(name: &str) -> Option<&'static str> {
    let reason = match name {
        "zed::Unbind" => "A targeted unbind is valid only as a top-level keymap binding",
        "workspace::SendKeystrokes" => "Revers does not send arbitrary keystrokes from imported bindings",
        "zed::OpenKeymapFile" | "zed::OpenSettingsFile" | "zed::OpenDefaultKeymap" => {
            "This command opens a Zed-owned file. Use Revers Keyboard Shortcuts to review imported bindings"
        }
        "menu::Restart" => "No Revers menu exposes the Zed menu restart action",
        "menu::SecondaryConfirm" => "No Revers menu exposes a secondary confirmation action",
        "git_panel::FocusEditor" => "Revers Git Changes has no commit message editor",
        "editor::Fold" | "editor::ToggleFold" | "editor::UnfoldLines" | "editor::FoldRecursive"
        | "editor::ToggleFoldRecursive" | "editor::UnfoldRecursive" | "editor::FoldSelectedRanges" => {
            "Source exposes gutter folding and fold levels. It has no matching selection or cursor-based folding command"
        }
        "editor::GoToDiagnostic" | "editor::GoToPreviousDiagnostic" => {
            "Source opens a diagnostic list. It does not cycle diagnostics from the caret by severity"
        }
        "editor::ConfirmCompletion" | "editor::ConfirmCompletionReplace" | "editor::ComposeCompletion" => {
            "Language server completion uses a separate focused result list. Confirm a selected item there"
        }
        "editor::SignatureHelpNext" | "editor::SignatureHelpPrevious" => "Source has no signature help provider",
        "buffer_search::UseSelectionForFind" => {
            "Source Find can seed the query from a selection when opening. It cannot do so while retaining editor focus"
        }
        "project_search::SearchInNew" | "project_search::OpenTextFinder" => {
            "Revers project search uses one dialog and has no separate search results editor"
        }
        "pane::SplitUp" | "pane::SplitDown" | "pane::SplitLeft" | "pane::SplitRight"
        | "project_panel::OpenSplitVertical" | "project_panel::OpenSplitHorizontal"
        | "editor::OpenExcerptsSplit" | "editor::GoToDefinitionSplit" => {
            "Revers does not open Source tabs or search results in editor splits"
        }
        "workspace::FollowNextCollaborator" | "workspace::Unfollow" => "Revers does not have collaborator-following sessions",
        "workspace::NewWindow" | "workspace::ActivatePaneLeft" | "workspace::ActivatePaneRight"
        | "workspace::ActivatePaneUp" | "workspace::ActivatePaneDown" | "workspace::ActivateNextPane"
        | "workspace::ActivatePreviousPane" | "pane::SplitHorizontal" | "pane::SplitVertical" => {
            "Revers has fixed workspace layouts and does not create or navigate these editor panes"
        }
        "workspace::ResetActiveDockSize" | "workspace::DecreaseActiveDockSize" | "workspace::IncreaseActiveDockSize"
        | "workspace::ResetOpenDocksSize" | "workspace::DecreaseOpenDocksSize" | "workspace::IncreaseOpenDocksSize" => {
            "Revers docks can be resized with their handles. This dock size command has no keyboard adapter"
        }
        "file_finder::SelectPrevious" => "Select Previous requires an explicit File Finder context",
        "picker::TogglePreview" | "picker::ToggleMultiSelect" | "picker::MultiSelectNext" => {
            "Revers pickers do not provide this preview or multi-selection command"
        }
        "search::PreviousHistoryQuery" | "search::NextHistoryQuery" => {
            "The active search dialog does not maintain a navigable query history"
        }
        "project_panel::Copy" | "project_panel::Cut" | "project_panel::Paste" | "project_panel::Delete"
        | "project_panel::Duplicate" | "project_panel::Rename" | "project_panel::NewDirectory" | "project_panel::NewFile" => {
            "The Revers Files panel does not expose this project-file mutation"
        }
        "git::StageFile" | "git::UnstageFile" | "git::RestoreFile" | "git::ToggleStaged"
        | "git::StageAll" | "git::UnstageAll" | "git::StageRange" | "git::Commit" | "git::Amend"
        | "git::Fetch" | "git::Pull" | "git::Push" | "git::ForcePush" | "git::PullRebase" => {
            "Revers Git Changes only reads working-tree changes and does not change repository state"
        }
        "debugger::ToggleExpandItem" => "Debug can read children of a stopped variable. It has no generic selected-item expansion",
        "agent::AllowAlways" | "agent::AllowOnce" | "agent::RejectOnce" | "agent::RejectAlways" => {
            "Agent permissions use the active request's explicit controls and cannot be answered by an imported shortcut"
        }
        "agent::ArchiveSelectedThread" | "agent::RenameSelectedThread" | "agent::RemoveSelectedThread" => {
            "Revers Threads can select and filter sessions. These Zed thread management actions are unavailable"
        }
        "editor::InsertSnippet" | "editor::NextSnippetTabstop" | "editor::PreviousSnippetTabstop" => {
            "Source does not support Zed snippet insertion or snippet tabstops"
        }
        "editor::GoToTypeDefinition" | "editor::GoToTypeDefinitionSplit" | "editor::GoToImplementation"
        | "editor::GoToImplementationSplit" | "editor::GoToDeclaration" | "editor::GoToDeclarationSplit" | "editor::ToggleCodeActions"
        | "editor::ConfirmCodeAction" | "editor::Format" | "editor::FormatSelections" => {
            "The Revers language server client does not expose this command"
        }
        "workspace::OpenRemote" | "workspace::OpenRemoteProject" | "projects::OpenRemote" => {
            "Remote projects are a Zed feature. Revers opens a local project folder"
        }
        _ => return None,
    };
    Some(reason)
}

pub(super) fn asset_action(name: &str) -> Option<&'static str> {
    Some(match name.split_once("::")?.0 {
        "editor" => "This editor operation has no matching Source adapter",
        "vim" | "helix" | "emacs" => "This modal command has no matching operation in the Revers Source editor",
        "workspace" | "pane" | "multi_workspace" | "tab_switcher" => {
            "This workspace, editor pane or tab operation has no equivalent in the current layouts"
        }
        "project_panel" => "The Revers Files panel does not expose this file or tree operation",
        "project_search" | "search" | "buffer_search" | "text_finder" => {
            "Revers search does not expose this option or result operation"
        }
        "picker" | "file_finder" | "command_palette" => "The corresponding Revers picker does not expose this menu operation",
        "settings_editor" | "settings_profile_selector" | "theme_selector" | "theme" => {
            "Revers Settings has no matching control for this Zed settings or theme action"
        }
        "debugger" | "debug_panel" => "Debug does not expose this session or selection action in an owned session",
        "task" => "Revers project tasks use their own Run review and do not expose this task operation",
        "terminal" | "terminal_panel" => "The embedded Bash console does not expose this terminal operation",
        "agent" | "agents_sidebar" => "The Revers agent session or Threads surface does not expose this action",
        "outline" | "outline_panel" | "project_symbols" | "call_hierarchy" => {
            "Revers does not expose this Zed outline, symbol, or hierarchy view"
        }
        "toolchain" | "lsp_tool" | "language_selector" | "encoding_selector" => {
            "Revers does not expose this Zed configuration picker as a keyboard action"
        }
        "welcome" | "projects" | "branches" => "Revers has no matching recent-project or branch picker action",
        "app_menu" | "toast" | "which_key" | "zed" => "This Zed application action has no equivalent in Revers",
        "collab" | "collab_panel" | "channel" | "channel_notes" => "Revers does not have Zed collaboration or channels",
        "git" | "git_panel" | "git_graph" | "git_ui" => {
            "Revers Git Changes exposes read-only diffs and source navigation, without repository mutations or history views"
        }
        "remote" | "remote_projects" | "ssh" | "worktree" => "Revers does not provide Zed remote project or worktree services",
        "notebook" | "jupyter" | "repl" => "Revers does not provide notebook or interactive kernel actions",
        "markdown" | "markdown_preview" => "Revers does not provide Zed's Markdown preview actions",
        "edit_prediction" | "assistant" | "inline_assistant" | "zeta" => {
            "Revers ACP sessions do not expose Zed assistant or edit prediction commands"
        }
        "keymap_editor" | "keystroke_input" => {
            "Revers reviews imported shortcuts in Settings. This action belongs to Zed's shortcut editor"
        }
        "dev" => "This action inspects or controls Zed internals",
        _ => return None,
    })
}

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
Remove-Item Env:REVERS_BASH -ErrorAction SilentlyContinue

$revision = git rev-parse HEAD
if ($LASTEXITCODE -or $revision -cne $env:GITHUB_SHA) { throw 'The checked out revision differs from the event SHA.' }
$temporary = Join-Path $env:RUNNER_TEMP 'revers-fixtures'
New-Item -ItemType Directory -Force -Path $temporary | Out-Null
$env:TEMP = $temporary
$env:TMP = $temporary
New-Item -ItemType Directory -Force -Path 'target' | Out-Null

$desktopTests = @(
    'workspace::git::tests::git_changes_postlogic',
    'workspace::editor_workflow_tests::editor_workflow_postlogic',
    'keymaps::tests::keyboard_profile_local_roundtrip',
    'workspace::keymap_actions::tests::imported_open_files_and_recent_tabs_use_live_source_history',
    'workspace::keymap_actions::tests::imported_source_keys_match_kit_focus_and_preserve_modal_and_search_input',
    'workspace::keymap_actions::tests::keyboard_profile_masks_incompatible_fallback_and_waits_for_another_window',
    'workspace::keymap_actions::debug::tests::imported_debug_keys_open_review_and_preserve_owned_phase_guards',
    'workspace::keymap_actions::tests::typed_source_sequences_preserve_args_focus_and_validate_before_dispatch',
    'workspace::keymap_actions::tests::keymap_context_keeps_known_absence_and_exact_menu_ownership',
    'workspace::keymap_actions::agent::tests::prepared_acp_shortcuts_match_the_focused_agent_draft',
    'workspace::keymap_actions::workbench::tests::imported_workbench_tabs_and_picker_actions_use_the_live_owner',
    'keymaps::tests::task_family_unbind_removes_both_native_forms_at_one_context',
    'keymaps::tests::generated_user_keymap_rows_keep_origin_and_reject_nested_sequence_atomically',
    'editor::tests::modal_insert_exits_on_normal_before_and_keeps_native_undo',
    'editor::tests::modal_source_ranges_and_emacs_region_preserve_undo',
    'editor::tests::source_line_shortcuts_preserve_directed_selections_and_local_wrap',
    'editor::keymap::comments::tests::imported_toggle_comments_preserves_selections_and_history',
    'workspace::tests::keyboard_save_and_mode_switch_share_editor_and_preserve_layout',
    'zed_jsonc::tests::zed_jsonc_round_trips_generated_unicode_and_preserves_layer_duplicates'
)
$environmentTests = @(
    'snapshot::tests::controlled_start_cancels_before_provider_on_stop_or_drop',
    'backend::docker::tests::docker_reconciles_owned_removal_and_requires_builtin_seccomp'
)

function Assert-FixtureResult([string]$package, [string[]]$selection, [string[]]$report, [int]$exitCode) {
    if ($exitCode) { throw "Fixture tests failed for $package (exit $exitCode)." }
    if (@($report | Where-Object { $_ -match "^test result: ok\. $($selection.Count) passed; 0 failed; 0 ignored;" }).Count -ne 1) {
        throw "Expected $($selection.Count) passing fixture tests for $package."
    }
}

function Invoke-FixtureTests([string]$package, [string[]]$selection) {
    rustup run $env:REVERS_TOOLCHAIN cargo test -p $package --lib --locked --offline -- --exact --test-threads=1 @selection |
        Tee-Object -Variable report
    Assert-FixtureResult $package $selection $report $LASTEXITCODE
}

Invoke-FixtureTests 'revers' $desktopTests
Invoke-FixtureTests 'revers-environments' $environmentTests
Invoke-FixtureTests 'revers-bash' @(
    'tests::bundled_bash_and_child_path_follow_the_application_directory',
    'tests::rejecting_a_relative_explicit_path_does_not_fall_back',
    'tests::rejecting_another_executable_does_not_fall_back'
)
Invoke-FixtureTests 'revers-agents-ui' @('panel::tests::filtering_preserves_the_original_thread_and_its_draft')

# The bundled resolver follows the running executable, including Cargo's lib-test executable.
$desktop = (Get-Item -LiteralPath 'crates/desktop').FullName
$desktopManifest = Join-Path $desktop 'Cargo.toml'
$target = (Get-Item -LiteralPath 'target').FullName
$buildMessages = @(rustup run $env:REVERS_TOOLCHAIN cargo test -p revers --lib --locked --offline --no-run --message-format=json)
if ($LASTEXITCODE) { throw 'Cannot locate the compiled Revers library test executable.' }
$testExecutables = @($buildMessages | Where-Object { $_.StartsWith('{') } | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
    $_.reason -ceq 'compiler-artifact' -and $_.target.name -ceq 'revers' -and $_.target.kind -ccontains 'lib' -and
        $_.profile.test -and $_.executable -and $_.manifest_path -and
        [IO.Path]::GetFullPath($_.manifest_path) -ieq $desktopManifest
} | Select-Object -ExpandProperty executable -Unique)
if ($testExecutables.Count -ne 1 -or ![IO.Path]::IsPathFullyQualified($testExecutables[0])) {
    throw 'Expected one absolute Revers library test executable.'
}
$testPath = [IO.Path]::GetFullPath($testExecutables[0])
$relativeTest = [IO.Path]::GetRelativePath($target, $testPath)
if ([IO.Path]::IsPathRooted($relativeTest) -or $relativeTest -match '^\.\.(?:[\\/]|$)' -or
    [IO.Path]::GetFileName($testPath) -cnotmatch '^revers(?:-[0-9a-f]+)?\.exe$') {
    throw 'The Revers library test executable must be under the workspace target with its Windows artifact name.'
}
$testExecutable = Get-Item -Force -LiteralPath $testPath
if ($testExecutable.PSIsContainer -or ($testExecutable.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'The Revers library test executable must be an ordinary file.'
}
$programFilesX86 = [Environment]::GetEnvironmentVariable('ProgramFiles(x86)')
$vswhere = Join-Path $programFilesX86 'Microsoft Visual Studio/Installer/vswhere.exe'
$dumpbinPaths = @(& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
    -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe')
$discoveryExit = $LASTEXITCODE
if ($discoveryExit -or !$dumpbinPaths.Count -or ![IO.Path]::IsPathFullyQualified($dumpbinPaths[0])) {
    throw "MSVC dumpbin.exe discovery failed (vswhere exit $discoveryExit)."
}
$dumpbinFile = Get-Item -Force -LiteralPath $dumpbinPaths[0]
if ($dumpbinFile.PSIsContainer -or ($dumpbinFile.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    $dumpbinFile.Name -ine 'dumpbin.exe') { throw 'MSVC discovery must return an ordinary dumpbin.exe.' }
$dumpbin = $dumpbinFile.FullName
& (Join-Path $PSScriptRoot '../release/stage-bash.ps1') `
    -Destination (Join-Path $testExecutable.DirectoryName 'bash') -Dumpbin $dumpbin
$bashTests = @(
    'shell::script_tests::run_uses_only_packaged_tools_from_a_unicode_working_directory',
    'shell::script::tasks::tests::project_tasks_local_postlogic'
)
Push-Location -LiteralPath $desktop
try {
    & $testExecutable.FullName --exact --test-threads=1 --ignored @bashTests | Tee-Object -Variable report
    Assert-FixtureResult 'revers' $bashTests $report $LASTEXITCODE
} finally {
    Pop-Location
}

rustup run $env:REVERS_TOOLCHAIN cargo build -p revers -p revers-environments --locked --offline
if ($LASTEXITCODE) { exit $LASTEXITCODE }
foreach ($program in 'revers.exe','revers-wsb-launcher.exe') {
    if ((Get-Item -LiteralPath (Join-Path 'target/debug' $program)).Length -le 0) { throw "Empty build artifact: $program" }
}
"tested_sha=$revision" | Add-Content -LiteralPath $env:GITHUB_OUTPUT -Encoding utf8

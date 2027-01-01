[CmdletBinding(DefaultParameterSetName='Release')]
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Cargo,
    [Parameter(Mandatory, ParameterSetName='Release')][string]$Commit,
    [Parameter(Mandatory, ParameterSetName='Fixture')][switch]$LocalFixture
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
if ($Version -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.+-]+)?$' -or
    (!$LocalFixture -and $Commit -cnotmatch '^[a-f0-9]{40}$') -or
    ![IO.Path]::IsPathFullyQualified($Cargo) -or !(Test-Path -LiteralPath $Cargo -PathType Leaf)) {
    throw 'Windows delivery requires an absolute project Cargo path, a version and, for release, its verified SHA.'
}
$root = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '../..')).FullName
$target = Join-Path $root 'target'
if ((Get-Item -Force -LiteralPath $target).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'The Windows package requires an ordinary target directory.'
}
$packageName = if ($LocalFixture) { 'release-fixture-' + [guid]::NewGuid().ToString('N') } else { 'release-artifact' }
$packageDirectory = Join-Path $target $packageName
if (Test-Path -LiteralPath $packageDirectory) { throw 'Release artifact directory must be fresh.' }
$versionDirectory = 'revers-v' + $Version.Replace('+', '_')
$stage = Join-Path $target ('release-stage-' + [guid]::NewGuid().ToString('N'))
$bundle = Join-Path $stage $versionDirectory
$sources = Join-Path $stage 'gnu-corresponding-source'
New-Item -ItemType Directory -Path $bundle, $sources | Out-Null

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
$programs = @('revers.exe', 'revers-wsb-launcher.exe')
foreach ($program in $programs) {
    $builtProgram = Join-Path $target "x86_64-pc-windows-msvc/release/$program"
    $imports = @(& $dumpbin /headers /dependents $builtProgram)
    if ($LASTEXITCODE -or !($imports -match '^\s*8664\s')) { throw "Unable to verify x64 Release binary: $program" }
    if ($imports -match '(?i)^\s+(?:vcruntime\d.*|msvcp\d.*|msvcr\d.*)\.dll\s*$') {
        throw "The binary $program imports a dynamic MSVC runtime. Build the Windows release with the static CRT."
    }
    Copy-Item -LiteralPath $builtProgram -Destination $bundle
}

& (Join-Path $PSScriptRoot 'stage-bash.ps1') -Destination (Join-Path $bundle 'bash') -Dumpbin $dumpbin
$verifier = Join-Path $env:ProgramFiles 'Git/usr/bin/gpgv.exe'
$runtimeRepository = & (Join-Path $PSScriptRoot 'stage-sources.ps1') -Verifier $verifier
$sourceCache = Join-Path $target 'msys2-corresponding-source'
$verifiedSources = Get-Content -Raw -LiteralPath (Join-Path $sourceCache 'verified-sources.json') | ConvertFrom-Json
$packageLock = Join-Path $PSScriptRoot 'msys2-x64.json'
$expectedSources = @((Get-Content -Raw -LiteralPath $packageLock | ConvertFrom-Json).source | Sort-Object -Unique)
if (@(Compare-Object -CaseSensitive $expectedSources @($verifiedSources.filename)).Count) {
    throw 'Corresponding-source receipt does not cover the packaged components.'
}
foreach ($entry in $verifiedSources) {
    $archive = Join-Path $sourceCache "archives/$($entry.filename)"
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ine $entry.sha256) {
        throw "Verified source archive changed: $($entry.filename)"
    }
    Copy-Item -LiteralPath $archive, "$archive.sig" -Destination $sources
}
Copy-Item -LiteralPath (Join-Path $sourceCache 'verified-sources.json'), $packageLock -Destination $sources

$notices = Join-Path $bundle 'licenses'
$ghidra = Join-Path $notices 'ghidra-decompiler'
$desktopAssets = Join-Path $notices 'desktop-assets'
New-Item -ItemType Directory -Path $notices, $ghidra, $desktopAssets | Out-Null
Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination $bundle
foreach ($name in @('LICENSE', 'NOTICE')) {
    Copy-Item -LiteralPath (Join-Path $root "third-party/ghidra-decompiler/$name") -Destination $ghidra
}
Get-ChildItem -LiteralPath (Join-Path $root 'crates/desktop/assets') -File -Recurse |
    Where-Object { $_.Name -match '^(LICENSE|NOTICE)(?:[-._].*)?$' } |
    ForEach-Object {
        $relative = [IO.Path]::GetRelativePath((Join-Path $root 'crates/desktop/assets'), $_.FullName)
        $destination = Join-Path $desktopAssets $relative
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
        Copy-Item -LiteralPath $_.FullName -Destination $destination
    }
& (Join-Path $PSScriptRoot 'collect-notices.ps1') -Destination $notices -Cargo $Cargo
$msysNotices = @{
    BashRoot = Join-Path $bundle 'bash'
    SourceRoot = Join-Path $sourceCache 'archives'
    RuntimeRepository = $runtimeRepository
    Git = Join-Path $env:ProgramFiles 'Git/cmd/git.exe'
    Destination = Join-Path $notices 'msys2'
}
& (Join-Path $PSScriptRoot 'collect-msys-notices.ps1') @msysNotices

$guide = @'
# Revers for Windows x64

Extract the archive into a folder, then open revers.exe. Keep revers-wsb-launcher.exe and the bash
directory in the extracted layout. The launcher is for use with the optional Windows Sandbox feature.

GNU Bash and its utilities come from the [pinned MSYS2 packages](bash/msys2-x64.json). The matching GNU
corresponding-source archive and SHA256SUMS are available alongside this download.

See the [Revers license](LICENSE), [MSYS2 component terms](licenses/msys2/COMPONENTS.md),
[Rust dependency notices](licenses/rust-dependencies.json), and [Ghidra port license](licenses/ghidra-decompiler/LICENSE)
and [notice](licenses/ghidra-decompiler/NOTICE).
'@
if (!$LocalFixture) {
    $guide += "`n`n[Third-party source guide](https://github.com/z2net/revers/blob/$Commit/third-party/README.md)"
}
$guide | Set-Content -LiteralPath (Join-Path $bundle 'PORTABLE.md') -Encoding utf8

New-Item -ItemType Directory -Path $packageDirectory | Out-Null
$binaryArchive = "$versionDirectory-windows-x64.zip"
$sourceArchive = "$versionDirectory-gnu-source.zip"
$binaryArchivePath = Join-Path $packageDirectory $binaryArchive
[IO.Compression.ZipFile]::CreateFromDirectory($bundle, $binaryArchivePath, [IO.Compression.CompressionLevel]::Optimal, $true)
$zip = [IO.Compression.ZipFile]::OpenRead($binaryArchivePath)
try {
    $temporaryEntry = "$versionDirectory/bash/tmp/"
    $entries = @($zip.Entries | Where-Object { $_.FullName.StartsWith($temporaryEntry, [StringComparison]::Ordinal) })
    if ($entries.Count -ne 1 -or $entries[0].FullName -cne $temporaryEntry -or $entries[0].Length) {
        throw 'The Windows archive must contain the empty Bash tmp directory.'
    }
} finally {
    $zip.Dispose()
}
Compress-Archive -LiteralPath $sources -DestinationPath (Join-Path $packageDirectory $sourceArchive) -CompressionLevel NoCompression
$checksums = foreach ($name in @($binaryArchive, $sourceArchive)) {
    $hash = (Get-FileHash -LiteralPath (Join-Path $packageDirectory $name) -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $name"
}
$checksums | Set-Content -LiteralPath (Join-Path $packageDirectory 'SHA256SUMS') -Encoding utf8
$assets = foreach ($name in @($binaryArchive, $sourceArchive, 'SHA256SUMS')) {
    $file = Get-Item -LiteralPath (Join-Path $packageDirectory $name)
    [pscustomobject]@{
        name = $name
        size = $file.Length
        sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}
$receipt = @{ version = $Version; assets = @($assets); local_fixture = [bool]$LocalFixture }
if (!$LocalFixture) { $receipt.commit = $Commit }
$receipt | ConvertTo-Json -Depth 4 |
    Set-Content -LiteralPath (Join-Path $packageDirectory 'release-manifest.json') -Encoding utf8
Write-Host "Verified Windows archives: $packageDirectory"

#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$BashRoot,
    [Parameter(Mandatory)][string]$SourceRoot,
    [Parameter(Mandatory)][string]$RuntimeRepository,
    [Parameter(Mandatory)][string]$Git,
    [Parameter(Mandatory)][string]$Destination
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$tar = Join-Path $env:SystemRoot 'System32/tar.exe'
$commit = 'ed54dcfd953ac0798802d3ef9deec5ff11edb47b'
$pins = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'msys2-x64.json') | ConvertFrom-Json
$receipt = Get-Content -Raw -LiteralPath (Join-Path (Split-Path -Parent $SourceRoot) 'verified-sources.json') |
    ConvertFrom-Json
$expected = @($pins.source | Sort-Object -Unique)
if (@(Compare-Object -CaseSensitive $expected @($receipt.filename)).Count) {
    throw 'The signed MSYS2 source receipt does not cover the package lock.'
}
if (Test-Path -LiteralPath $Destination) { throw 'MSYS2 notices require a fresh destination.' }
New-Item -ItemType Directory -Path $Destination | Out-Null

function Copy-SourceTerms {
    param([string]$Source, [string]$Inner, [string]$Component, [hashtable]$Files)

    $entry = $receipt | Where-Object filename -CEQ $Source
    $archive = Join-Path $SourceRoot $Source
    if ((Get-Item -Force -LiteralPath $archive).Attributes -band [IO.FileAttributes]::ReparsePoint -or
        (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ine $entry.sha256) {
        throw "The verified source archive changed: $Source"
    }
    $outer = @(& $tar -tvf $archive -- $Inner)
    if ($outer.Count -ne 1 -or $outer[0] -notmatch ('^-.+\s' + [regex]::Escape($Inner) + '$')) {
        throw "Expected one ordinary original archive: $Inner"
    }
    $folder = Join-Path $Destination $Component
    New-Item -ItemType Directory -Path $folder | Out-Null
    foreach ($file in $Files.GetEnumerator()) {
        $term = $file.Value
        $member = @(& $tar -xOf $archive -- $Inner | & $tar -tvf - -- $term)
        if ($member.Count -ne 1 -or $member[0] -notmatch ('^-.+\s' + [regex]::Escape($term) + '$')) {
            throw "Expected one ordinary original notice: $term"
        }
        $output = Join-Path $folder $file.Key
        & $tar -xOf $archive -- $Inner | & $tar -xOf - -- $term > $output
        if ((Get-Item -LiteralPath $output).Length -eq 0) { throw "Empty original notice: $term" }
    }
}

Copy-SourceTerms 'gettext-0.22.5-2.src.tar.zst' 'gettext/gettext-0.22.5.tar.gz' 'libintl' @{
    'COPYING.LIB' = 'gettext-0.22.5/gettext-runtime/intl/COPYING.LIB'
}
Copy-SourceTerms 'libiconv-1.19.1-1.src.tar.zst' 'libiconv/libiconv-1.19.1.tar.gz' 'libiconv' @{
    'COPYING' = 'libiconv-1.19.1/COPYING'
    'COPYING.LIB' = 'libiconv-1.19.1/COPYING.LIB'
    'COPYING.libcharset' = 'libiconv-1.19.1/libcharset/COPYING.LIB'
}
Copy-SourceTerms 'pcre2-10.50-1.src.tar.zst' 'pcre2/pcre2-10.50.tar.bz2' 'libpcre2_8' @{
    'LICENCE.md' = 'pcre2-10.50/LICENCE.md'
}
Copy-SourceTerms 'gmp-6.3.0-2.src.tar.zst' 'gmp/gmp-6.3.0.tar.xz' 'gmp' @{
    'COPYING' = 'gmp-6.3.0/COPYING'
    'COPYINGv2' = 'gmp-6.3.0/COPYINGv2'
    'COPYINGv3' = 'gmp-6.3.0/COPYINGv3'
    'COPYING.LESSERv3' = 'gmp-6.3.0/COPYING.LESSERv3'
}
Copy-SourceTerms 'ncurses-6.6-3.src.tar.zst' 'ncurses/ncurses-6.6.tar.gz' 'ncurses' @{
    'terminfo.src' = 'ncurses-6.6/misc/terminfo.src'
}

# The delivery owner prepares this isolated pack/index only after authenticating the signed archive.
# Never read the archive's repository config, invoke hooks, check out a tree or fetch objects.
$runtime = Join-Path $Destination 'msys2-runtime'
New-Item -ItemType Directory -Path $runtime | Out-Null
$runtimeTerms = @{
    'CYGWIN_LICENSE' = 'winsup/CYGWIN_LICENSE'
    'COPYING3.LIB' = 'COPYING3.LIB'
    'COPYING.NEWLIB' = 'COPYING.NEWLIB'
    'COPYRIGHT.posix' = 'newlib/libc/posix/COPYRIGHT'
    'COPYRIGHT.regex' = 'winsup/cygwin/regex/COPYRIGHT'
}
$gitEnvironment = @(Get-ChildItem Env:GIT_*)
try {
    foreach ($item in $gitEnvironment) { Remove-Item -LiteralPath "Env:$($item.Name)" }
    $env:GIT_CONFIG_NOSYSTEM = '1'
    $env:GIT_CONFIG_GLOBAL = 'NUL'
    $env:GIT_CONFIG_SYSTEM = 'NUL'
    $env:GIT_NO_LAZY_FETCH = '1'
    if ((& $Git "--git-dir=$RuntimeRepository" cat-file -t $commit) -cne 'commit') {
        throw 'The verified runtime source commit is missing.'
    }
    foreach ($term in $runtimeTerms.GetEnumerator()) {
        $member = @(& $Git "--git-dir=$RuntimeRepository" ls-tree -r $commit -- $term.Value)
        if ($member.Count -ne 1 -or $member[0] -notmatch '^100644 blob ([a-f0-9]{40})\t') {
            throw "Expected one ordinary runtime notice: $($term.Value)"
        }
        $output = Join-Path $runtime $term.Key
        & $Git "--git-dir=$RuntimeRepository" cat-file blob $Matches[1] > $output
        if ((Get-Item -LiteralPath $output).Length -eq 0) { throw "Empty runtime notice: $($term.Value)" }
    }
} finally {
    foreach ($item in @(Get-ChildItem Env:GIT_*)) { Remove-Item -LiteralPath "Env:$($item.Name)" }
    foreach ($item in $gitEnvironment) { Set-Item -LiteralPath "Env:$($item.Name)" -Value $item.Value }
}

$terms = @{
    'bash' = '../../bash/usr/share/doc/Cygwin/COPYING'
    'msys2-runtime' = 'msys2-runtime/'
    'coreutils' = '../../bash/usr/share/doc/Cygwin/COPYING'
    'grep' = '../../bash/usr/share/doc/Cygwin/COPYING'
    'sed' = '../../bash/usr/share/doc/Cygwin/COPYING'
    'findutils' = '../../bash/usr/share/doc/Cygwin/COPYING'
    'gawk' = '../../bash/usr/share/doc/Cygwin/COPYING'
    'libintl' = 'libintl/'
    'libiconv' = 'libiconv/'
    'libpcre2_8' = 'libpcre2_8/'
    'gcc-libs' = '../../bash/usr/share/licenses/gcc-libs/'
    'gmp' = 'gmp/'
    'mpfr' = '../../bash/usr/share/doc/mpfr/'
    'libreadline' = '../../bash/usr/share/doc/Cygwin/COPYING'
    'ncurses' = 'ncurses/'
}
$rows = foreach ($pin in $pins) {
    $component = $pin.package -replace '-\d[^-]*-[^-]+-x86_64\.pkg\.tar\.zst$', ''
    $notice = $terms[$component]
    if (!$notice) { throw "Missing notice mapping for $($pin.package)" }
    $relative = [IO.Path]::GetFullPath((Join-Path $Destination $notice))
    if ($notice.StartsWith('../../bash/')) {
        $relative = Join-Path $BashRoot $notice.Substring('../../bash/'.Length)
    }
    if (!(Test-Path -LiteralPath $relative)) { throw "Missing packaged notice: $notice" }
    $files = @($pin.bin)
    if ($component -eq 'gawk') { $files += 'gawk.exe' }
    if ($component -eq 'ncurses') { $files += @($pin.data | Where-Object { $_ -notlike '*/COPYING' }) }
    '| {0} | {1} | {2} | [Terms]({3}) |' -f $pin.package, ($files -join ', '), $pin.source, $notice
}
$index = @(
    '# MSYS2 components',
    '',
    'Programs and libraries are included from the pinned MSYS2 binary packages. The same release provides their',
    'verified corresponding-source archives, including package recipes and patches, in the GNU source download.',
    '',
    'The full Cygwin GPL text is in [the original runtime file](../../bash/usr/share/doc/Cygwin/COPYING).',
    'The original ncurses terms are in [the package notice](../../bash/usr/share/licenses/ncurses/COPYING).',
    '',
    '| Binary package | Included programs, libraries and data | Corresponding source | License files |',
    '|---|---|---|---|'
)
@($index + $rows) | Set-Content -Encoding utf8 -LiteralPath (Join-Path $Destination 'COMPONENTS.md')

param(
    [Parameter(Mandatory)][string]$Archive,
    [Parameter(Mandatory)][string]$Digest,
    [Parameter(Mandatory)][string[]]$Members,
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory)][string]$Tar,
    [Parameter(Mandatory)][string]$Git
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$digestPin = 'b1d64fe8012f5e665fb20313d24016d9c617fe40a80c9ce05e2dd9acbd790437'
$tag = 'c0d2c13e42bf22b2902bd08790b10b52d57ad746'
$commit = 'ed54dcfd953ac0798802d3ef9deec5ff11edb47b'
$buildCommit = '50c44b7c03c8a3298dc838b8768973e2020b9ed6'
$treeRoot = 'msys2-runtime'
$objectRoot = "$treeRoot/msys2-runtime"
$packBase = "$objectRoot/objects/pack/pack-d0b054cb48cad33ca569b1b68959e7d89ce6eead"
if ($Digest -cne $digestPin -or ![IO.Path]::IsPathFullyQualified($Git) -or !(Test-Path -LiteralPath $Git -PathType Leaf) -or
    (Test-Path -LiteralPath $Destination)) {
    throw 'Runtime source verification requires the exact signed archive, official local Git and a fresh object directory.'
}
if ($Members -cmatch '^msys2-runtime/msys2-runtime/(?:objects/info/(?:http-)?alternates|commondir|shallow)$') {
    throw 'The packaged runtime source uses unsupported Git object indirection.'
}

$recipePath = "$treeRoot/PKGBUILD"
$metadataPath = "$treeRoot/.SRCINFO"
$buildPath = "$treeRoot/msys2-runtime.commit"
$refsPath = "$objectRoot/packed-refs"
$pack = "$packBase.pack"
$index = "$packBase.idx"
$metadata = @(& $Tar -xOf $Archive -- $metadataPath | ForEach-Object { $_.Trim() })
if ($LASTEXITCODE -or $metadata -cnotcontains 'pkgbase = msys2-runtime' -or $metadata -cnotcontains 'pkgver = 3.6.12' -or
    $metadata -cnotcontains 'pkgrel = 2' -or
    $metadata -cnotcontains 'source = msys2-runtime::git://sourceware.org/git/newlib-cygwin.git#tag=cygwin-3.6.12') {
    throw 'The signed MSYS2 runtime archive has unexpected package metadata.'
}
$patches = @($metadata | Where-Object { $_ -cmatch '^source = [0-9]{4}-[A-Za-z0-9._-]+\.patch$' } |
    ForEach-Object { $_.Substring('source = '.Length) })
if ($patches.Count -ne 47) { throw 'The signed MSYS2 runtime source must declare all 47 patches.' }
for ($i = 0; $i -lt $patches.Count; $i++) {
    if (!$patches[$i].StartsWith(('{0:D4}-' -f ($i + 1)), [StringComparison]::Ordinal)) {
        throw 'The signed MSYS2 runtime patch list changed order.'
    }
}
$required = @($recipePath, $metadataPath, $buildPath, $refsPath, $pack, $index) +
    @($patches | ForEach-Object { "$treeRoot/$_" })
$regular = @(& $Tar -tvf $Archive -- @required)
if ($LASTEXITCODE -or $regular.Count -ne $required.Count -or @($regular | Where-Object { !($_.StartsWith('-')) }).Count) {
    throw 'The signed MSYS2 runtime recipe, patches or pack/index are missing or nonregular.'
}
foreach ($path in $required) {
    if (@($Members | Where-Object { $_ -ceq $path }).Count -ne 1) {
        throw "The signed MSYS2 runtime source has a missing or duplicate member: $path"
    }
}
$recipe = (@(& $Tar -xOf $Archive -- $recipePath) -join "`n")
if ($LASTEXITCODE -or $recipe -cnotmatch '(?m)^pkgbase=msys2-runtime$' -or $recipe -cnotmatch '(?m)^pkgver=3\.6\.12$' -or
    $recipe -cnotmatch '(?m)^pkgrel=2$' -or !$recipe.Contains('#tag=cygwin-${pkgver}') -or
    @($patches | Where-Object { !$recipe.Contains($_) }).Count) {
    throw 'The signed MSYS2 runtime recipe does not select the audited tag and patches.'
}
$provenance = (@(& $Tar -xOf $Archive -- $buildPath) -join '').Trim()
if ($LASTEXITCODE -or $provenance -cne $buildCommit) { throw 'The MSYS2 runtime build provenance changed.' }
$refs = @(& $Tar -xOf $Archive -- $refsPath)
$refIndex = [Array]::IndexOf($refs, "$tag refs/tags/cygwin-3.6.12")
if ($LASTEXITCODE -or $refIndex -lt 0 -or $refs[$refIndex + 1] -cne "^$commit") {
    throw 'The signed MSYS2 runtime packed tag does not select the audited upstream commit.'
}

$packDirectory = Join-Path $Destination 'objects/pack'
New-Item -ItemType Directory -Path $packDirectory, (Join-Path $Destination 'refs') | Out-Null
& $Tar -xf $Archive --strip-components 4 -C $packDirectory -- $pack $index
if ($LASTEXITCODE) { throw 'Cannot extract the signed MSYS2 runtime pack and index.' }
foreach ($path in $pack, $index) {
    $item = Get-Item -Force -LiteralPath (Join-Path $packDirectory (Split-Path -Leaf $path))
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or !$item.Length) {
        throw 'The isolated MSYS2 runtime pack and index must be regular files.'
    }
}
Set-Content -LiteralPath (Join-Path $Destination 'HEAD') -Value $commit -Encoding ascii
$emptyConfig = Join-Path $Destination 'empty-config'
New-Item -ItemType File -Path $emptyConfig | Out-Null

function Invoke-VerifiedGit([string[]]$arguments) {
    $start = [Diagnostics.ProcessStartInfo]::new($Git)
    $start.WorkingDirectory = $Destination
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($name in @($start.Environment.Keys | Where-Object { $_ -imatch '^GIT_' })) {
        [void]$start.Environment.Remove($name)
    }
    $start.Environment['GIT_CONFIG_NOSYSTEM'] = '1'
    $start.Environment['GIT_CONFIG_GLOBAL'] = $emptyConfig
    $start.Environment['GIT_NO_REPLACE_OBJECTS'] = '1'
    $start.Environment['GIT_NO_LAZY_FETCH'] = '1'
    $start.Environment['GIT_TERMINAL_PROMPT'] = '0'
    $start.Environment['GIT_OPTIONAL_LOCKS'] = '0'
    $start.Environment['GIT_ALLOW_PROTOCOL'] = ''
    $start.ArgumentList.Add('--git-dir')
    $start.ArgumentList.Add($Destination)
    foreach ($argument in $arguments) { $start.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::Start($start)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $process.WaitForExit()
        $output = $stdout.GetAwaiter().GetResult().Trim()
        $diagnostic = $stderr.GetAwaiter().GetResult().Trim()
        if ($process.ExitCode) {
            throw "Offline MSYS2 runtime object verification failed ($($arguments[0]), exit $($process.ExitCode)):`n$output`n$diagnostic"
        }
        return $output
    } finally {
        $process.Dispose()
    }
}

$indexPath = Join-Path $packDirectory (Split-Path -Leaf $index)
Invoke-VerifiedGit @('verify-pack', '--', $indexPath) | Out-Null
if ((Invoke-VerifiedGit @('cat-file', '-t', $tag)) -cne 'tag' -or
    (Invoke-VerifiedGit @('rev-parse', '--verify', "${tag}^{commit}")) -cne $commit) {
    throw 'The authenticated MSYS2 runtime tag object does not select the expected commit.'
}
$tree = Invoke-VerifiedGit @('rev-parse', '--verify', "${commit}^{tree}")
if ($tree -cnotmatch '^[0-9a-f]{40}$') { throw 'The authenticated runtime commit does not select a local tree.' }
Invoke-VerifiedGit @('fsck', '--connectivity-only', '--no-reflogs', '--no-dangling', $commit) | Out-Null
[pscustomobject]@{ repository = $Destination; commit = $commit; tree = $tree }

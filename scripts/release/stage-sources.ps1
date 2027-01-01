param([Parameter(Mandatory)][string]$Verifier)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
if (![IO.Path]::IsPathFullyQualified($Verifier) -or !(Test-Path -LiteralPath $Verifier -PathType Leaf)) {
    throw 'An absolute gpgv.exe is required to verify MSYS2 source archives.'
}
$gpg = Join-Path (Split-Path -LiteralPath $Verifier) 'gpg.exe'
if (!(Test-Path -LiteralPath $gpg -PathType Leaf)) { throw 'The verifier requires its adjacent gpg.exe.' }
$project = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '../..')).FullName
$root = Join-Path $project 'target/msys2-corresponding-source'
foreach ($directory in @((Join-Path $project 'target'), $root, (Join-Path $root 'trust'), (Join-Path $root 'archives'))) {
    New-Item -ItemType Directory -Force -Path $directory | Out-Null
    if ((Get-Item -Force -LiteralPath $directory).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Linked corresponding-source directory: $directory"
    }
}
$tar = Join-Path $env:SystemRoot 'System32/tar.exe'
$trust = Join-Path $root 'trust'
$archives = Join-Path $root 'archives'
$keyringPackage = 'msys2-keyring-1~20261208-1-any.pkg.tar.zst'
$keyringDigest = 'c4ae3241ebf20f7f4a5843ec415e161b1609cae381f960b15b523d499edf1982'

function Receive-OfficialFile([string]$url, [string]$destination) {
    if (Test-Path -LiteralPath $destination) {
        $item = Get-Item -Force -LiteralPath $destination
        if ($item.PSIsContainer -or $item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'The verified source cache contains an invalid entry.'
        }
        return
    }
    $incoming = "$destination.partial"
    if (Test-Path -LiteralPath $incoming) { throw 'A prior partial source download needs inspection.' }
    Invoke-WebRequest -Uri $url -OutFile $incoming -TimeoutSec 300
    Move-Item -LiteralPath $incoming -Destination $destination
}

$keyring = Join-Path $trust $keyringPackage
Receive-OfficialFile "https://repo.msys2.org/msys/x86_64/$keyringPackage" $keyring
if ((Get-FileHash -LiteralPath $keyring -Algorithm SHA256).Hash -ine $keyringDigest) {
    throw 'The MSYS2 keyring archive differs from the official SHA256 pin.'
}
$keyringPaths = @('usr/share/pacman/keyrings/msys2.gpg','usr/share/pacman/keyrings/msys2-revoked')
$trustCopy = Join-Path $trust ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $trustCopy | Out-Null
& $tar -xf $keyring -C $trustCopy -- @keyringPaths
if ($LASTEXITCODE) { throw 'Unable to extract the pinned MSYS2 trust material.' }
$armor = Get-Content -Raw -LiteralPath (Join-Path $trustCopy $keyringPaths[0])
$armorPattern = '(?m)^-----BEGIN PGP PUBLIC KEY BLOCK-----\r?\n(?:[^\r\n]+\r?\n)*?\r?\n' +
    '(?<body>(?:[A-Za-z0-9+/=]+\r?\n)+?)(?:=[A-Za-z0-9+/]{4}\r?\n)?-----END PGP PUBLIC KEY BLOCK-----\r?$'
$blocks = [regex]::Matches($armor, $armorPattern)
if ($blocks.Count -ne 12) { throw 'The pinned MSYS2 keyring should contain 12 complete public key blocks.' }
Push-Location -LiteralPath $trustCopy
try {
    $diagnostic = @(& $gpg --no-options --homedir . --batch --no-auto-key-retrieve --output msys2.gpg --dearmor $keyringPaths[0] 2>&1)
    if ($LASTEXITCODE) { throw "Cannot decode the pinned MSYS2 public keyring:`n$($diagnostic -join "`n")" }
} finally {
    Pop-Location
}
[byte[]]$expectedPackets = foreach ($block in $blocks) { [Convert]::FromBase64String($block.Groups['body'].Value) }
$actualPackets = [IO.File]::ReadAllBytes((Join-Path $trustCopy 'msys2.gpg'))
if ([Convert]::ToHexString($actualPackets) -cne [Convert]::ToHexString($expectedPackets)) {
    throw 'The binary keyring does not preserve all original MSYS2 public key packets.'
}
$revoked = @(Get-Content -LiteralPath (Join-Path $trustCopy $keyringPaths[1]) | ForEach-Object {
    if ($_ -match '^\s*([0-9a-f]{16,64})\b') { $Matches[1] }
})
$packages = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'msys2-x64.json') | ConvertFrom-Json
$runtime = $null
$receipt = foreach ($source in $packages.source | Sort-Object -Unique) {
    if ($source -notmatch '^[A-Za-z0-9_~.-]+\.src\.tar\.zst$') { throw 'Invalid upstream source archive name.' }
    $archive = Join-Path $archives $source
    $signature = "$archive.sig"
    $url = "https://repo.msys2.org/msys/sources/$source"
    Receive-OfficialFile "$url.sig" $signature
    Receive-OfficialFile $url $archive
    Push-Location -LiteralPath $trustCopy
    try {
        $diagnostic = @(& $Verifier --homedir . --keyring msys2.gpg --status-fd 1 "../../archives/$source.sig" "../../archives/$source" 2>&1)
        $verifierExit = $LASTEXITCODE
    } finally {
        Pop-Location
    }
    $status = @($diagnostic | ForEach-Object { $_.ToString() })
    if ($verifierExit -or ($status -match '^\[GNUPG:\] (BADSIG|ERRSIG|EXPKEYSIG|EXPSIG|REVKEYSIG|KEYREVOKED|KEYEXPIRED|SIGEXPIRED)\b')) {
        throw "The official source signature failed or is no longer valid for $source (gpgv exit $verifierExit):`n$($status -join "`n")"
    }
    $valid = @($status | Where-Object { $_ -match '^\[GNUPG:\] VALIDSIG\b' })
    if ($valid.Count -ne 1) { throw "Expected one valid signature for $source." }
    $fields = $valid[0] -split '\s+'
    $signer = $fields[2]
    $primary = $fields[-1]
    if ($signer -notmatch '^[0-9A-F]{40,64}$' -or $primary -notmatch '^[0-9A-F]{40,64}$' -or
        @($revoked | Where-Object { $signer.EndsWith($_, 'OrdinalIgnoreCase') -or $primary.EndsWith($_, 'OrdinalIgnoreCase') }).Count) {
        throw "The source signer is missing or revoked: $source"
    }
    $files = @(& $tar -tf $archive)
    if ($LASTEXITCODE -or @($files | Where-Object { $_ -match '(^|/)PKGBUILD$' }).Count -ne 1) {
        throw "Corresponding source does not contain its recipe and an upstream source archive: $source"
    }
    $digest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    $verifiedRuntime = $null
    if ($source -ceq 'msys2-runtime-3.6.12-2.src.tar.zst') {
        $git = [IO.Path]::GetFullPath((Join-Path (Split-Path -LiteralPath $Verifier) '../../cmd/git.exe'))
        $runtimeSource = @{
            Archive = $archive; Digest = $digest; Members = $files; Tar = $tar; Git = $git
            Destination = Join-Path $trustCopy 'runtime-repository'
        }
        $runtime = & (Join-Path $PSScriptRoot 'verify-msys-runtime-source.ps1') @runtimeSource
        $verifiedRuntime = $runtime
        Write-Host "Verified isolated MSYS2 runtime tree $($runtime.tree) in $($runtime.repository)"
    } elseif (!($files -match '\.(?:tar\.(?:gz|xz|zst|bz2)|tgz|zip)$')) {
        throw "Corresponding source does not contain its recipe and an upstream source archive: $source"
    }
    Write-Host "Verified MSYS2 source and recipe: $source"
    [pscustomobject]@{
        filename = $source
        source = $url
        sha256 = $digest
        signing_key = $primary
        runtime_commit = $verifiedRuntime.commit
        runtime_tree = $verifiedRuntime.tree
    }
}
if (!$runtime) { throw 'The verified MSYS2 runtime source is required.' }
$receipt | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $root 'verified-sources.json') -Encoding utf8
$runtime.repository

param(
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory)][string]$Dumpbin
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$project = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '../..')).FullName
$target = Join-Path $project 'target'
New-Item -ItemType Directory -Force -Path $target | Out-Null
$destinationPath = [IO.Path]::GetFullPath($Destination)
$relative = [IO.Path]::GetRelativePath($target, $destinationPath)
if ([IO.Path]::IsPathRooted($relative) -or $relative -eq '..' -or $relative -match '^\.\.[\\/]' -or
    [IO.Path]::GetFileName($destinationPath) -cne 'bash') {
    throw 'The portable Bash destination must be a bash directory under this workspace target.'
}
for ($parent = $destinationPath; $parent.Length -ge $target.Length; $parent = Split-Path -Parent $parent) {
    if ((Test-Path -LiteralPath $parent) -and
        ((Get-Item -Force -LiteralPath $parent).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Linked packaging destination: $parent"
    }
    if ($parent -eq $target) { break }
}
if (![IO.Path]::IsPathFullyQualified($Dumpbin) -or !(Test-Path -LiteralPath $Dumpbin -PathType Leaf)) {
    throw 'An absolute MSVC dumpbin.exe is required for static PE import inspection.'
}
$tar = Join-Path $env:SystemRoot 'System32/tar.exe'
$cache = Join-Path $target 'portable-bash-downloads'
New-Item -ItemType Directory -Force -Path $cache | Out-Null
if ((Get-Item -Force -LiteralPath $cache).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'The package cache must be an ordinary directory.'
}
$staging = Join-Path $target ('portable-bash-stage-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $staging | Out-Null
$lockfile = Join-Path $PSScriptRoot 'msys2-x64.json'
$packages = Get-Content -Raw -LiteralPath $lockfile | ConvertFrom-Json
foreach ($package in $packages) {
    if ($package.package -notmatch '^[A-Za-z0-9_~.-]+-x86_64\.pkg\.tar\.zst$' -or $package.sha256 -notmatch '^[a-f0-9]{64}$') {
        throw 'Invalid MSYS2 package pin.'
    }
    $archive = Join-Path $cache $package.package
    if (!(Test-Path -LiteralPath $archive)) {
        $download = Join-Path $staging $package.package
        Invoke-WebRequest -Uri "https://repo.msys2.org/msys/x86_64/$($package.package)" -OutFile $download -TimeoutSec 90
        if ((Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash -ine $package.sha256) {
            throw "MSYS2 package hash does not match the official pin: $($package.package)"
        }
        Move-Item -LiteralPath $download -Destination $archive
    }
    if ((Get-Item -Force -LiteralPath $archive).Attributes -band [IO.FileAttributes]::ReparsePoint -or
        (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ine $package.sha256) {
        throw "MSYS2 package cache contains a linked or modified input: $($package.package)"
    }
    $members = @($package.bin | ForEach-Object { "usr/bin/$_" }) + @($package.data | Where-Object { $_ })
    foreach ($member in $members) {
        if ($member -notmatch '^usr/(?:bin|share)/(?:[A-Za-z0-9_.+-]+/)*[A-Za-z0-9_.+-]+$' -or
            ($member.Split('/') | Where-Object { $_ -in @('.', '..') }) -or
            (Test-Path -LiteralPath (Join-Path $staging $member))) {
            throw "Unsafe or duplicate package member: $member"
        }
    }
    $archiveEntries = @(& $tar -tvf $archive -- @members)
    if ($LASTEXITCODE -or $archiveEntries.Count -ne $members.Count) { throw "Incorrect package member count: $($package.package)" }
    foreach ($member in $members) {
        if (@($archiveEntries | Where-Object { $_ -match ('^-.+\s' + [regex]::Escape($member) + '$') }).Count -ne 1) {
            throw "Expected an ordinary archive member: $member"
        }
    }
    & $tar -xf $archive -C $staging -- @members
    if ($LASTEXITCODE) { throw "Failed to extract $($package.package)." }
}

$programDirectory = Join-Path $staging 'usr/bin'
# MSYS2 ships this name as a hard link to awk.exe. Use ordinary files in the portable distribution.
Copy-Item -LiteralPath (Join-Path $programDirectory 'awk.exe') -Destination (Join-Path $programDirectory 'gawk.exe')
$programs = Get-ChildItem -LiteralPath $programDirectory -File
foreach ($program in $programs) {
    $inspection = @(& $Dumpbin /headers /dependents $program.FullName)
    if ($LASTEXITCODE -or !($inspection -match '^\s*8664\s')) { throw "Failed to inspect x64 PE file $($program.Name)." }
    foreach ($line in $inspection) {
        if ($line -notmatch '^\s{4}([A-Za-z0-9._-]+\.dll)\s*$') { continue }
        $dependency = $Matches[1]
        $inside = Test-Path -LiteralPath (Join-Path $programDirectory $dependency) -PathType Leaf
        $system = $dependency -notmatch '^msys-|^cyg' -and
            ($dependency -match '^api-ms-win-' -or (Test-Path -LiteralPath (Join-Path $env:SystemRoot "System32/$dependency") -PathType Leaf))
        if (!$inside -and !$system) { throw "Missing import $dependency for $($program.Name)." }
    }
}
Copy-Item -LiteralPath $lockfile -Destination (Join-Path $staging 'msys2-x64.json')
$temporaryDirectory = Join-Path $destinationPath 'tmp'
New-Item -ItemType Directory -Path (Join-Path $staging 'tmp') | Out-Null

if (Test-Path -LiteralPath $destinationPath) {
    $existingTemporary = if (Test-Path -LiteralPath $temporaryDirectory) {
        Get-Item -Force -LiteralPath $temporaryDirectory
    }
    if ($existingTemporary -and (!$existingTemporary.PSIsContainer -or
        ($existingTemporary.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        @(Get-ChildItem -Force -LiteralPath $temporaryDirectory).Count)) {
        throw 'Existing portable Bash tmp must be an empty ordinary directory.'
    }
    $expected = @(Get-ChildItem -LiteralPath $staging -File -Recurse | ForEach-Object {
        "$(Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256 | Select-Object -ExpandProperty Hash) $([IO.Path]::GetRelativePath($staging, $_.FullName))"
    })
    $existing = @(Get-ChildItem -LiteralPath $destinationPath -Force -Recurse | ForEach-Object {
        if ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Existing portable Bash contains a linked member.' }
        if (!$_.PSIsContainer) {
            "$(Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256 | Select-Object -ExpandProperty Hash) $([IO.Path]::GetRelativePath($destinationPath, $_.FullName))"
        }
    })
    if (@(Compare-Object -CaseSensitive $expected $existing).Count) {
        throw 'Existing portable Bash differs from this package. Review it before replacement.'
    }
    $verifiedStaging = Get-Item -LiteralPath $staging -Force
    if ($verifiedStaging.Parent.FullName -ne $target -or $verifiedStaging.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Portable Bash staging moved outside the verified build directory.'
    }
    if (!$existingTemporary) { New-Item -ItemType Directory -Path $temporaryDirectory | Out-Null }
    Remove-Item -LiteralPath $verifiedStaging.FullName -Recurse
} else {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destinationPath) | Out-Null
    Move-Item -LiteralPath $staging -Destination $destinationPath
}
Write-Output "Verified $($programs.Count) portable GNU Bash programs and libraries at $destinationPath"

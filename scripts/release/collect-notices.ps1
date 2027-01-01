param(
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory)][string]$Cargo
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$pins = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'rust-notices.json') | ConvertFrom-Json -AsHashtable
$upstream = [Collections.Generic.Dictionary[string, object]]::new([StringComparer]::Ordinal)
foreach ($group in $pins.upstream) {
    foreach ($component in $group.packages) { $upstream.Add($component, $group) }
}

function Save-VerifiedNotice([string]$uri, [string]$sha256, [string]$output) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $output) | Out-Null
    Invoke-WebRequest -Uri $uri -OutFile $output -MaximumRedirection 0 -ConnectionTimeoutSeconds 30 -OperationTimeoutSeconds 30
    if ((Get-FileHash -LiteralPath $output -Algorithm SHA256).Hash -ine $sha256) {
        throw "The upstream notice differs from the pinned SHA256: $uri"
    }
}

function Get-PinnedCrate([string]$root, [string]$component, [string]$sha256) {
    $registry = Split-Path -Leaf (Split-Path -Parent $root)
    $crate = Join-Path $env:CARGO_HOME "registry/cache/$registry/$component.crate"
    $item = Get-Item -Force -LiteralPath $crate
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-FileHash -LiteralPath $crate -Algorithm SHA256).Hash -ine $sha256) {
        throw "The source archive for $component differs from the locked registry package."
    }
    return $crate
}

function Copy-UpstreamNotices($group, [string]$label, [string]$directory) {
    if ($group.repository -cnotmatch '^[\w.-]+/[\w.-]+$' -or $group.revision -cnotmatch '^[0-9a-f]{40}$') {
        throw "Invalid upstream notice revision: $label"
    }
    foreach ($path in $group.files.Keys) {
        $crcReuseLicense = $label -ceq 'crc-catalog-2.5.0' -and $path -cin @('LICENSES/Apache-2.0.txt', 'LICENSES/MIT.txt')
        if (!$crcReuseLicense -and $path -cnotmatch '^(?:(?:LICENSES/)?LICENSE|COPYRIGHT)[\w.-]*$') {
            throw "Invalid upstream notice path: $label"
        }
        $uri = "https://raw.githubusercontent.com/$($group.repository)/$($group.revision)/$path"
        Save-VerifiedNotice $uri $group.files[$path] (Join-Path $directory $path)
        "$label/$path"
    }
}

function Copy-SeaHashNotice($package, [string]$component, [string]$root, [string]$directory) {
    $pin = $pins.seahash
    if ($component -cne $pin.package -or $package.license -cne 'MIT' -or $package.license_file -or !$package.authors -or
        $pin.spdx_revision -cnotmatch '^[0-9a-f]{40}$') {
        throw 'The SeaHash release or its license metadata changed and requires review.'
    }
    $archive = Get-PinnedCrate $root $component $pin.crate_sha256
    $uri = "https://raw.githubusercontent.com/spdx/license-list-data/$($pin.spdx_revision)/json/details/MIT.json"
    $response = Invoke-WebRequest -Uri $uri -MaximumRedirection 0 -ConnectionTimeoutSeconds 30 -OperationTimeoutSeconds 30
    $bytes = $response.RawContentStream.ToArray()
    if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)) -ine $pin.spdx_sha256) {
        throw 'The standard SPDX MIT text differs from the verified license record.'
    }
    $license = [Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json
    $start = $license.licenseText.IndexOf('Permission is hereby granted', [StringComparison]::Ordinal)
    if ($license.licenseId -cne 'MIT' -or $start -lt 0) { throw 'The pinned SPDX MIT license body is missing.' }
    New-Item -ItemType Directory -Force -Path $directory | Out-Null
    @(
        'MIT License'
        ''
        "Package: $component"
        "Authors as published: $($package.authors -join ', ')"
        'The original package has no separate copyright or NOTICE file.'
        "Standard MIT permission, condition and disclaimer text from $uri"
        ''
        $license.licenseText.Substring($start)
    ) | Set-Content -LiteralPath (Join-Path $directory 'LICENSE-MIT') -Encoding utf8
    $tar = Join-Path $env:SystemRoot 'System32/tar.exe'
    & $tar -xf $archive --strip-components 1 -C $directory -- "$component/Cargo.toml" "$component/Cargo.toml.orig"
    if ($LASTEXITCODE) { throw 'Cannot preserve the SeaHash registry manifests.' }
    Copy-Item -LiteralPath $archive -Destination $directory
}

if (![IO.Path]::IsPathFullyQualified($Cargo) -or !(Test-Path -LiteralPath $Cargo -PathType Leaf)) {
    throw 'Notice collection requires the absolute Cargo path from the provisioned toolchain.'
}
$bin = Split-Path -LiteralPath $Cargo
$rustc = Join-Path $bin 'rustc.exe'
$rustdoc = Join-Path $bin 'rustdoc.exe'
if (!(Test-Path -LiteralPath $rustc -PathType Leaf) -or !(Test-Path -LiteralPath $rustdoc -PathType Leaf)) {
    throw 'Cargo must have the matching compiler and Rustdoc beside it.'
}
$previousRustc = $env:RUSTC
$previousRustdoc = $env:RUSTDOC
try {
    $env:RUSTC = $rustc
    $env:RUSTDOC = $rustdoc
    $metadata = @(& $Cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc --locked --offline)
    if ($LASTEXITCODE) { throw 'Cannot determine the locked Windows dependency closure.' }
} finally {
    $env:RUSTC = $previousRustc
    $env:RUSTDOC = $previousRustdoc
}
$metadata = ($metadata -join [char]10) | ConvertFrom-Json -Depth 100
$packages = [Collections.Generic.Dictionary[string, object]]::new([StringComparer]::Ordinal)
foreach ($package in $metadata.packages) { $packages.Add($package.id, $package) }
$nodes = [Collections.Generic.Dictionary[string, object]]::new([StringComparer]::Ordinal)
foreach ($node in $metadata.resolve.nodes) { $nodes.Add($node.id, $node) }
$pending = [Collections.Generic.Queue[string]]::new()
foreach ($package in $metadata.packages | Where-Object { !$_.source -and $_.name -in @('revers', 'revers-environments') }) {
    $pending.Enqueue($package.id)
}
if ($pending.Count -ne 2) { throw 'Could not identify both Windows output packages.' }
$seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
$notices = while ($pending.Count) {
    $id = $pending.Dequeue()
    if (!$seen.Add($id)) { continue }
    $package = $packages[$id]
    foreach ($dependency in $nodes[$id].deps) {
        if (@($dependency.dep_kinds | Where-Object { $_.kind -ne 'dev' }).Count) { $pending.Enqueue($dependency.pkg) }
    }
    if (!$package.source) { continue }
    $root = Split-Path -Parent $package.manifest_path
    $files = @(Get-ChildItem -LiteralPath $root -File | Where-Object { $_.Name -match '^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT)(?:[-._].*)?$' })
    if ($package.license_file) {
        $licensePath = [IO.Path]::GetFullPath((Join-Path $root $package.license_file))
        if (!$licensePath.StartsWith($root + [IO.Path]::DirectorySeparatorChar, 'OrdinalIgnoreCase')) {
            throw "License path escapes its package: $($package.name) $($package.version)."
        }
        $files += Get-Item -LiteralPath $licensePath
    }
    if ($package.name -ceq 'libgit2-sys') {
        $files += Get-Item -LiteralPath (Join-Path $root 'libgit2/COPYING'), (Join-Path $root 'libgit2/AUTHORS')
        $files += Get-ChildItem -LiteralPath (Join-Path $root 'libgit2/deps') -File -Recurse |
            Where-Object { $_.Name -match '^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT)(?:[-._].*)?$' }
    }
    if ($package.name -ceq 'libz-sys') {
        $files += Get-Item -LiteralPath (Join-Path $root 'src/zlib/LICENSE'), (Join-Path $root 'src/zlib-ng/LICENSE.md')
    }
    if ($package.name -ceq 'ring') {
        $files += Get-Item -LiteralPath (Join-Path $root 'third_party/fiat/LICENSE')
        $files += Get-ChildItem -LiteralPath (Join-Path $root 'src/polyfill/once_cell') -File -Filter 'LICENSE-*'
    }
    $files = @($files | Sort-Object FullName -Unique)
    $component = "$($package.name)-$($package.version)"
    $directory = Join-Path $Destination $component
    $group = $null
    $source = $null
    $noticePaths = @(
        foreach ($file in $files) {
            if ($file.PSIsContainer -or $file.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw "Invalid license material for $component."
            }
            $relative = [IO.Path]::GetRelativePath($root, $file.FullName)
            $output = Join-Path $directory $relative
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $output) | Out-Null
            Copy-Item -LiteralPath $file.FullName -Destination $output
            "$component/$($relative.Replace('\', '/'))"
        }
        if ($upstream.TryGetValue($component, [ref]$group)) {
            $vcs = Get-Content -Raw -LiteralPath (Join-Path $root '.cargo_vcs_info.json') | ConvertFrom-Json
            if ($vcs.git.sha1 -cne $group.revision) {
                throw "The upstream notice revision does not match the published crate: $component"
            }
            Copy-UpstreamNotices $group $component $directory
        }
        if ($pins.apache.packages.Contains($component)) {
            $archive = Get-PinnedCrate $root $component $pins.apache.packages[$component]
            Save-VerifiedNotice 'https://www.apache.org/licenses/LICENSE-2.0.txt' $pins.apache.sha256 (Join-Path $directory 'LICENSE-APACHE')
            $tar = Join-Path $env:SystemRoot 'System32/tar.exe'
            & $tar -xf $archive --strip-components 1 -C $directory -- "$component/README.md"
            if ($LASTEXITCODE) { throw "Cannot preserve the original registry README for $component." }
            "$component/LICENSE-APACHE"
            "$component/README.md"
            if ($component -ceq 'boltz-terminal-0.5.0') {
                foreach ($vendor in $pins.boltz_vendor) {
                    if ($vendor.directory -cnotmatch '^[a-z-]+$') { throw 'Invalid Boltz vendor notice directory.' }
                    Copy-UpstreamNotices $vendor "$component/$($vendor.directory)" (Join-Path $directory $vendor.directory)
                }
                Copy-Item -LiteralPath $archive -Destination $directory
                $source = "$component/$component.crate"
            }
        }
        if ($package.name -ceq 'seahash') {
            Copy-SeaHashNotice $package $component $root $directory
            "$component/LICENSE-MIT"
            "$component/Cargo.toml"
            "$component/Cargo.toml.orig"
            $source = "$component/$component.crate"
        }
    )
    if (!$noticePaths.Count) { throw "Verified license material is missing for $component ($($package.license))." }
    if ($package.license -cmatch '^MPL-2\.0\+?$') {
        if (!$pins.mpl_sources.Contains($component)) { throw "The MPL source archive is unreviewed: $component" }
        $archive = Get-PinnedCrate $root $component $pins.mpl_sources[$component]
        Copy-Item -LiteralPath $archive -Destination $directory
        $source = "$component/$component.crate"
    }
    [pscustomobject]@{
        name = $package.name; version = $package.version; license = $package.license
        notices = $noticePaths; covered_source = $source
    }
}
$notices | Sort-Object name, version | ConvertTo-Json -Depth 4 |
    Set-Content -LiteralPath (Join-Path $Destination 'rust-dependencies.json') -Encoding utf8

# The zgx app (release.yml's stable, zgx-beta.yml's beta), with -ZgxVersion
# and -ZgxEngine: the zgx interface (apps/zgx, its `beta` feature) as
# zeron.exe, and beside it beta\<version>\ (the name for every release:
# crates/update/src/windows.rs `BETA`) with its scripts, plugins and the
# zeron.exe it's given, built from the same commit, as engine\zeron.exe (a Windows release has no separate engine: it
# runs as `zeron.exe engine`). Users keep their data and device. The engine
# must be built with LUAU_CXXFLAGS=-DNDEBUG (checked below).
#
# A stable release also gets the standalone .exe, which is all the old app's
# updater installs: that zeron.exe brings in its folder from the zip when it
# first runs (apps/zgx/src/windows_install.rs). A beta has none.
#
# Without -ZgxVersion: the old app (apps/zeron), one self-contained zeron.exe,
# kept for a release that has to go back to it.
param(
    [Parameter(Mandatory)][string]$ReleasesUrl,
    [string]$ZgxVersion,
    [string]$ZgxEngine
)
$ErrorActionPreference = 'Stop'
if (-not $ReleasesUrl.StartsWith('https://')) { throw 'Release feed must use HTTPS' }
if ($ZgxVersion -and -not (Test-Path -LiteralPath $ZgxEngine -PathType Leaf)) {
    throw "-ZgxEngine: the engine's zeron.exe"
}
$beta = $ZgxVersion -match '-beta\.\d+$'

$root = Split-Path $PSScriptRoot -Parent

function Find-InnoSetupCompiler {
    # Inno Setup 6 ships on GitHub's Windows runners; locally, install it with
    # `winget install JRSoftware.InnoSetup`.
    $command = Get-Command 'ISCC.exe' -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    $bases = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, "$env:LOCALAPPDATA/Programs") |
        Where-Object { $_ }
    foreach ($base in $bases) {
        $candidate = Join-Path $base 'Inno Setup 6/ISCC.exe'
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    throw 'Inno Setup 6 (ISCC.exe) is required to build the installer: winget install JRSoftware.InnoSetup'
}

function Get-WindowsPackageArch([string]$Path) {
    # Match zeron-update's `std::env::consts::ARCH` so the standalone .exe
    # name agrees with crates/update/src/windows.rs::artifact. Read the built
    # executable's PE machine type rather than this PowerShell process's
    # architecture: x64 PowerShell under ARM64 emulation reports X64 no matter
    # which toolchain rustc used.
    $stream = [IO.File]::OpenRead($Path)
    try {
        $reader = [IO.BinaryReader]::new($stream)
        $stream.Position = 0x3C
        $stream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550) { throw "Not a PE executable: $Path" }
        $machine = $reader.ReadUInt16()
    } finally { $stream.Dispose() }
    switch ($machine) {
        0x8664 { 'x86_64' }
        0xAA64 { 'aarch64' }
        default { throw ('Unsupported Windows executable machine type: 0x{0:X4}' -f $machine) }
    }
}

function Get-ZeronVersion([string]$Path) {
    # Explicit pipes also work for the GUI-subsystem executable in CI. A
    # PowerShell collection match does not populate the scalar $Matches map.
    $probe = [Diagnostics.ProcessStartInfo]::new()
    $probe.FileName = $Path
    $probe.Arguments = '--version'
    $probe.UseShellExecute = $false
    $probe.CreateNoWindow = $true
    $probe.RedirectStandardOutput = $true
    $probe.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($probe)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(10000)) {
            $process.Kill()
            throw 'Executable version probe timed out'
        }
        $versionMatch = [regex]::Match($stdout.Result.Trim(), '\Azeron (\d+\.\d+\.\d+(?:-beta\.\d+)?)\z')
        if ($process.ExitCode -ne 0 -or -not $versionMatch.Success) {
            throw "Cannot read executable version: $($stderr.Result)"
        }
        $versionMatch.Groups[1].Value
    } finally { $process.Dispose() }
}

function Copy-Scripts([string]$From, [string]$To) {
    # zgx's generated types stay out. Robocopy's codes below 8 are success.
    robocopy $From $To /E /NFL /NDL /NJH /NJS /NP /XD .zgx /XF .lock .DS_Store | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "Copying $From failed ($LASTEXITCODE)" }
    $global:LASTEXITCODE = 0
}

function Copy-BuiltinPlugins([string]$From, [string]$To) {
    # Exclude all dot-named files and directories in built-in plugins to match
    # runtime plugin hashing/snapshot inspection (`crates/engine/src/plugins/files.rs`).
    robocopy $From $To /E /NFL /NDL /NJH /NJS /NP /XD .zgx /XF .lock .DS_Store | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "Copying $From failed ($LASTEXITCODE)" }
    $global:LASTEXITCODE = 0
    # Deterministically strip every dot-named file or folder at any depth
    # (e.g. nested `.editorconfig` or `.hidden/`) before manifest hashing.
    Get-ChildItem -Force -Recurse -LiteralPath $To |
        Where-Object { $_.Name.StartsWith('.') } |
        Sort-Object { $_.FullName.Length } -Descending |
        ForEach-Object {
            if (Test-Path -LiteralPath $_.FullName) {
                Remove-Item -LiteralPath $_.FullName -Recurse -Force
            }
        }
}

Push-Location $root
try {
    if ($ZgxVersion) {
        # A workspace of its own (its own lock, patches). Built from its
        # folder: cargo reads .cargo/config.toml by where it runs, not by the
        # manifest, and the build's flags are there (Luau's NDEBUG), as
        # scripts/package-zgx-macos.sh. Its target stays apps/zgx/target.
        $env:ZERON_BETA_VERSION = $ZgxVersion
        Push-Location (Join-Path $root 'apps/zgx')
        try {
            cargo build --release --locked --features beta --manifest-path Cargo.toml --target-dir target
        } finally { Pop-Location }
        if ($LASTEXITCODE -ne 0) { throw 'Windows build failed' }
        $built = (Resolve-Path -LiteralPath './apps/zgx/target/release/zeron-zgx.exe').Path
    } else {
        # Luau (the engine's visuals and plugin services) without its asserts.
        $env:LUAU_CXXFLAGS = '-DNDEBUG'
        cargo build --release --locked -p zeron
        if ($LASTEXITCODE -ne 0) { throw 'Windows build failed' }
        $built = (Resolve-Path -LiteralPath './target/release/zeron.exe').Path
    }
    $version = Get-ZeronVersion $built
    if ($ZgxVersion) {
        if ($version -ne $ZgxVersion) { throw "$built isn't the $ZgxVersion app (it says $version)" }
        # Production's only, and an engine with the shared command line, as
        # scripts/package-zgx-macos.sh requires of macOS's.
        $stagingMarks = 'staging\.zeron\.sh|zeron-edge-staging|client_01KWD0E9SYPV2WE4QN9TP9DP0W'
        foreach ($binary in @($built, $ZgxEngine)) {
            $text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($binary))
            if ($text -match $stagingMarks) { throw "$binary carries staging's edge or sign-in client: $($Matches[0])" }
            # Luau without its asserts (a fifth of script time): zgx-script
            # compiles its warning about them in only when they're on.
            if ($binary -eq $built -and $text.Contains('Luau was built with its asserts')) {
                throw "$built was built with Luau's asserts: LUAU_CXXFLAGS=-DNDEBUG (apps/zgx/.cargo/config.toml) didn't reach it"
            }
            if ($binary -eq $ZgxEngine -and -not $text.Contains('Multi-device controller for coding agents')) {
                throw 'The engine predates the shared command line'
            }
        }
        $text = $null
    }
    # The engine's Luau (visuals, plugin services) without its asserts: with
    # them, each LUAU_ASSERT keeps its Luau source file's path (Luau/Common.h's
    # __FILE__), VM\src\l*.cpp; with NDEBUG, none. The zgx app's engine is
    # the zeron.exe it's given; the old app's is the zeron.exe built here.
    $engine = if ($ZgxVersion) { $ZgxEngine } else { $built }
    $engineText = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($engine))
    if ($engineText -match 'VM[\\/]src[\\/]l[a-z]+\.cpp') {
        throw "$engine was built with Luau's asserts: build it with LUAU_CXXFLAGS=-DNDEBUG"
    }
    $engineText = $null
    $out = Join-Path $root 'target/package'
    $arch = Get-WindowsPackageArch $built
    $stage = Join-Path $out "zeron-$version-windows-$arch"
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    Copy-Item -LiteralPath $built -Destination (Join-Path $stage 'zeron.exe')
    @{ releases_url = $ReleasesUrl } | ConvertTo-Json | Set-Content -Encoding utf8NoBOM -LiteralPath (Join-Path $stage 'zeron-update.json')
    Copy-Item -LiteralPath 'LICENSE','THIRD_PARTY_NOTICES.md' -Destination $stage
    $licenses = Join-Path $stage 'licenses/fonts'
    New-Item -ItemType Directory -Force -Path $licenses | Out-Null
    Copy-Item -Path 'assets/fonts/licenses/*' -Destination $licenses
    Copy-Item -LiteralPath 'crates/voice/NOTICE.md' -Destination (Join-Path $stage 'licenses/speech-models.txt')
    if ($ZgxVersion) {
        $files = Join-Path $stage "beta/$version"
        Copy-Scripts 'apps/zgx/ui' (Join-Path $files 'ui')
        Remove-Item -LiteralPath (Join-Path $files 'ui/tests') -Recurse -Force
        Copy-BuiltinPlugins 'apps/zgx/plugins-builtin' (Join-Path $files 'plugins-builtin')
        # Each ships the canonical SDK, as scripts/package-zgx-macos.sh.
        foreach ($dir in Get-ChildItem -Directory -LiteralPath (Join-Path $files 'plugins-builtin')) {
            Copy-Item -LiteralPath 'apps/zgx/plugins-sdk/zeron.luau' -Destination (Join-Path $dir.FullName 'zeron.luau') -Force
        }
        New-Item -ItemType Directory -Force -Path (Join-Path $files 'engine') | Out-Null
        Copy-Item -LiteralPath $ZgxEngine -Destination (Join-Path $files 'engine/zeron.exe')
        $engineVersion = Get-ZeronVersion $ZgxEngine
        $engineSha256 = (Get-FileHash -LiteralPath (Join-Path $files 'engine/zeron.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
        $uiRoot = ((Resolve-Path -LiteralPath (Join-Path $files 'ui')).Path).TrimEnd('\', '/')
        $uiFiles = @()
        $uiSha256 = [ordered]@{}
        foreach ($fileObj in (Get-ChildItem -File -Force -Recurse -LiteralPath $uiRoot | Sort-Object FullName)) {
            $rel = $fileObj.FullName.Substring($uiRoot.Length + 1).Replace('\', '/')
            $uiFiles += $rel
            $uiSha256[$rel] = (Get-FileHash -LiteralPath $fileObj.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        }
        $uiFiles = @($uiFiles | Sort-Object)
        $builtinsMap = [ordered]@{}
        $builtinsSha256 = [ordered]@{}
        foreach ($dir in Get-ChildItem -Directory -Force -LiteralPath (Join-Path $files 'plugins-builtin') | Sort-Object Name) {
            $pluginRoot = $dir.FullName.TrimEnd('\', '/')
            $pluginFiles = @()
            $pluginDigests = [ordered]@{}
            foreach ($fileObj in (Get-ChildItem -File -Force -Recurse -LiteralPath $pluginRoot | Sort-Object FullName)) {
                $rel = $fileObj.FullName.Substring($pluginRoot.Length + 1).Replace('\', '/')
                $pluginFiles += $rel
                $pluginDigests[$rel] = (Get-FileHash -LiteralPath $fileObj.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
            }
            $builtinsMap[$dir.Name] = @($pluginFiles | Sort-Object)
            $builtinsSha256[$dir.Name] = $pluginDigests
        }
        [ordered]@{
            engine_version = $engineVersion
            engine_sha256 = $engineSha256
            ui = $uiFiles
            ui_sha256 = $uiSha256
            builtins = $builtinsMap
            builtins_sha256 = $builtinsSha256
        } | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8NoBOM -LiteralPath (Join-Path $files 'package-manifest.json')
        Copy-Item -Path 'apps/zgx/fonts/*-OFL.txt' -Destination $licenses
    }
    # Build the portable ZIP with .NET ZipFile rather than Compress-Archive:
    # Compress-Archive omits hidden files/directories, which would diverge from
    # package-manifest.json (`Get-ChildItem -Force`) and fail exact inventory
    # verification after extraction.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zipPath = "$stage.zip"
    if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
    [IO.Compression.ZipFile]::CreateFromDirectory(
        $stage,
        $zipPath,
        [IO.Compression.CompressionLevel]::Optimal,
        $false
    )
    if ($ZgxVersion) {
        $verifyDir = Join-Path $out ".verify-zip-$version-$arch"
        if (Test-Path -LiteralPath $verifyDir) { Remove-Item -LiteralPath $verifyDir -Recurse -Force }
        try {
            [IO.Compression.ZipFile]::ExtractToDirectory($zipPath, $verifyDir)
            $extractedRoot = Join-Path $verifyDir "beta/$version"
            $manifestPath = Join-Path $extractedRoot 'package-manifest.json'
            if (-not (Test-Path -LiteralPath (Join-Path $verifyDir 'zeron.exe') -PathType Leaf)) { throw 'ZIP missing zeron.exe' }
            if (-not (Test-Path -LiteralPath (Join-Path $verifyDir 'zeron-update.json') -PathType Leaf)) { throw 'ZIP missing zeron-update.json' }
            if (-not (Test-Path -LiteralPath (Join-Path $extractedRoot 'engine/zeron.exe') -PathType Leaf)) { throw 'ZIP missing engine/zeron.exe' }
            if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) { throw 'ZIP missing package-manifest.json' }
            $manifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json
            $extEngineSha = (Get-FileHash -LiteralPath (Join-Path $extractedRoot 'engine/zeron.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($extEngineSha -ne $manifest.engine_sha256) {
                throw 'Extracted ZIP engine/zeron.exe SHA-256 does not match package-manifest.json'
            }
            $extUiRoot = ((Resolve-Path -LiteralPath (Join-Path $extractedRoot 'ui')).Path).TrimEnd('\', '/')
            $extUi = @(Get-ChildItem -File -Force -Recurse -LiteralPath $extUiRoot | ForEach-Object {
                $_.FullName.Substring($extUiRoot.Length + 1).Replace('\', '/')
            } | Sort-Object)
            $wantUi = @($manifest.ui | Sort-Object)
            if (@(Compare-Object $wantUi $extUi -CaseSensitive).Count -ne 0) {
                throw 'Extracted ZIP ui/ files do not match package-manifest.json'
            }
            foreach ($rel in $wantUi) {
                $actualUiHash = (Get-FileHash -LiteralPath (Join-Path $extUiRoot $rel) -Algorithm SHA256).Hash.ToLowerInvariant()
                if ($actualUiHash -ne $manifest.ui_sha256.$rel) {
                    throw "Extracted ZIP ui/$rel digest mismatch"
                }
            }
            $extPluginsRoot = Join-Path $extractedRoot 'plugins-builtin'
            if (@(Get-ChildItem -File -Force -LiteralPath $extPluginsRoot).Count -ne 0) {
                throw 'Extracted ZIP plugins-builtin/ contains unexpected stray files'
            }
            $extPluginNames = @(Get-ChildItem -Directory -Force -LiteralPath $extPluginsRoot | ForEach-Object { $_.Name } | Sort-Object)
            $wantPluginNames = @($manifest.builtins.PSObject.Properties.Name | Sort-Object)
            if (@(Compare-Object $wantPluginNames $extPluginNames -CaseSensitive).Count -ne 0) {
                throw 'Extracted ZIP plugins-builtin/ folders do not match package-manifest.json'
            }
            foreach ($prop in $manifest.builtins.PSObject.Properties) {
                $pRoot = ((Resolve-Path -LiteralPath (Join-Path $extPluginsRoot $prop.Name)).Path).TrimEnd('\', '/')
                $extFiles = @(Get-ChildItem -File -Force -Recurse -LiteralPath $pRoot | ForEach-Object {
                    $_.FullName.Substring($pRoot.Length + 1).Replace('\', '/')
                } | Sort-Object)
                $wantFiles = @($prop.Value | Sort-Object)
                if (@(Compare-Object $wantFiles $extFiles -CaseSensitive).Count -ne 0) {
                    throw "Extracted ZIP plugins-builtin/$($prop.Name) files do not match package-manifest.json"
                }
                $wantDigests = $manifest.builtins_sha256.($prop.Name)
                foreach ($rel in $wantFiles) {
                    $actualHash = (Get-FileHash -LiteralPath (Join-Path $pRoot $rel) -Algorithm SHA256).Hash.ToLowerInvariant()
                    if ($actualHash -ne $wantDigests.$rel) {
                        throw "Extracted ZIP plugins-builtin/$($prop.Name)/$rel digest mismatch"
                    }
                }
            }
        } finally {
            if (Test-Path -LiteralPath $verifyDir) { Remove-Item -LiteralPath $verifyDir -Recurse -Force }
        }
    }
    if (-not $beta) {
        Copy-Item -LiteralPath $built -Destination "$stage.exe"
    }
    # The per-user installer wraps the same staged directory (zeron-update.json
    # included), so installed copies update in place like the portable zip.
    $iscc = Find-InnoSetupCompiler
    $zgxDefines = if ($ZgxVersion) { @('/DZgx=1', "/DFileVersion=$(($version -split '-')[0])") } else { @() }
    & $iscc /Qp "/DAppVersion=$version" "/DArch=$arch" @zgxDefines `
        "/DPackageDir=$([IO.Path]::GetFullPath($stage))" `
        "/DOutputDir=$([IO.Path]::GetFullPath($out))" `
        ([IO.Path]::GetFullPath((Join-Path $root 'dist/windows/zeron.iss')))
    if ($LASTEXITCODE -ne 0) { throw 'Installer build failed' }
    $setup = Join-Path $out "zeron-$version-windows-$arch-setup.exe"
    if (-not (Test-Path -LiteralPath $setup)) { throw "Installer not produced: $setup" }
    if (-not $beta) {
        $file = Split-Path "$stage.exe" -Leaf
        $hash = (Get-FileHash -LiteralPath "$stage.exe" -Algorithm SHA256).Hash.ToLowerInvariant()
        @{ version = $version; files = @{ $file = @{ sha256 = $hash } } } |
            ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8NoBOM -LiteralPath (Join-Path $out 'manifest.json')
    }
    Write-Host "Packaged $stage.zip and $setup"
} finally { Pop-Location }

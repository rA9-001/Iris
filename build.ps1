# Builds Iris as one exe with everything inside.
#
#   .\build.ps1                  dist\Iris.exe
#   .\build.ps1 -Output C:\Iris  somewhere else
param([string]$Output = 'dist')

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$vlc = '3.0.23.1'
$sha256 = '70927afa9ad34b77e7d9a5e6d02cae099771f6eb3114da18111a4b76f65b836f'
$Output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)

# Rust writes the path of every library source file into the exe, home folder included.
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
$remap = "target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix=$cargo=cargo']"
cargo build --release --bin Iris --example pack --config $remap
if ($LASTEXITCODE) { throw 'The build failed.' }

# libvlc comes from VideoLAN's own NuGet package: the copy NuGet already has, or a download.
$packages = if ($env:NUGET_PACKAGES) { $env:NUGET_PACKAGES } else { "$HOME\.nuget\packages" }
$libvlc = "$packages\videolan.libvlc.windows\$vlc\build\x64"
if (-not (Test-Path "$libvlc\libvlc.dll")) {
    $folder = "$PSScriptRoot\target\libvlc-$vlc"
    $libvlc = "$folder\build\x64"
    if (-not (Test-Path "$libvlc\libvlc.dll")) {
        Write-Host "Downloading libvlc $vlc ..."
        $zip = "$folder.zip"
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest "https://www.nuget.org/api/v2/package/VideoLAN.LibVLC.Windows/$vlc" -OutFile $zip -UseBasicParsing
        if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $sha256) { throw 'The libvlc download is damaged.' }
        Expand-Archive $zip $folder -Force
        Remove-Item $zip
    }
}

$stage = "$PSScriptRoot\target\stage"
$target = "$stage\libvlc\win-x64"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory $target | Out-Null
Copy-Item 'target\release\Iris.exe' $stage
Copy-Item "$libvlc\libvlc.dll", "$libvlc\libvlccore.dll", "$libvlc\hrtfs", "$libvlc\plugins" $target -Recurse
# What a player never does: read web pages with scripts, send or record streams, look for
# them on the network, draw patterns to music. No decoder is among them.
foreach ($unused in 'lua', 'access_output', 'stream_out', 'mux', 'services_discovery', 'visualization') {
    Remove-Item "$target\plugins\$unused" -Recurse -Force
}

# The plugin cache is what lets libvlc start in 30 ms. See docs\internals.md.
$cache = Start-Process "$stage\Iris.exe" '--build-cache' -Wait -PassThru
if ($cache.ExitCode) { throw 'The plugin cache could not be written.' }

& 'target\release\examples\pack.exe' "$stage\Iris.exe" $target "$stage\Finished.exe"
if ($LASTEXITCODE) { throw 'libvlc could not be packed.' }
New-Item -ItemType Directory $Output -Force | Out-Null
Copy-Item "$stage\Finished.exe" "$Output\Iris.exe" -Force
Write-Host ('Done: {0}\Iris.exe ({1:N1} MB)' -f $Output, ((Get-Item "$Output\Iris.exe").Length / 1MB))

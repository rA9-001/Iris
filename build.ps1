# Builds Iris and puts everything it needs into one folder.
#
#   .\build.ps1                  into dist\
#   .\build.ps1 -Output C:\Iris  somewhere else
param([string]$Output = 'dist')

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$vlc = '3.0.23.1'
$sha256 = '70927afa9ad34b77e7d9a5e6d02cae099771f6eb3114da18111a4b76f65b836f'

# The output is emptied first, so it has to be a build of Iris or nothing at all.
$Output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
if ((Test-Path "$Output\*") -and -not (Test-Path "$Output\Iris.exe")) {
    throw "$Output is not empty and holds no Iris.exe, so it is left alone."
}
if (Get-Process Iris -ErrorAction SilentlyContinue | Where-Object Path -eq "$Output\Iris.exe") {
    throw "Iris is running from $Output. Close it first."
}

# Rust writes the path of every library source file into the exe, home folder included.
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
cargo build --release --config "target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix=$cargo=cargo']"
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

if (Test-Path $Output) { Remove-Item $Output -Recurse -Force }
$target = "$Output\libvlc\win-x64"
New-Item -ItemType Directory $target | Out-Null
Copy-Item 'target\release\Iris.exe' $Output
Copy-Item "$libvlc\libvlc.dll", "$libvlc\libvlccore.dll", "$libvlc\hrtfs", "$libvlc\plugins" $target -Recurse
# Scripts for reading web pages. Iris plays files.
Remove-Item "$target\plugins\lua" -Recurse -Force

# The plugin cache is what lets libvlc start in 30 ms. See docs\internals.md.
$cache = Start-Process "$Output\Iris.exe" '--build-cache' -Wait -PassThru
if ($cache.ExitCode) { throw 'The plugin cache could not be written.' }

$size = (Get-ChildItem $Output -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
Write-Host ('Done: {0}\Iris.exe ({1:N0} MB with libvlc)' -f $Output, $size)

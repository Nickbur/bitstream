# Gets the native libraries of spec 10 besides the player's FFmpeg for
# Bitstream on Windows x64 (BUILD.md, "Native libraries") and puts each into
# native/<library>: libopenmpt and FluidSynth as their projects build them,
# Game_Music_Emu and vgmstream built here from their source as DLLs, and the
# general-purpose FFmpeg the tests make their audio files with
# (native/ffmpeg-tools, never shipped). Every download is checked against its
# SHA-256. The player's own FFmpeg comes from scripts/build-ffmpeg-windows.sh
# and the MIDI SoundFont is part of the repository.
#
# Licences (spec 10, BS17, E3-G4): libopenmpt BSD-3-Clause, Game_Music_Emu
# LGPL-2.1+ (built with the Nuked YM2612 core, never the GPL MAME one),
# vgmstream ISC with its own LGPL-2.1 FFmpeg and mpg123, FluidSynth and
# libsndfile LGPL-2.1+ (libsndfile with FLAC, Vorbis and Opus inside, BSD).
# All DLLs are used unmodified.
#
# Needs CMake (winget install Kitware.CMake) and the Visual Studio C++ build
# tools, 2022 or newer, which Rust already needs for its linker. CMake picks
# the newest Visual Studio it finds: GitHub's Windows runners no longer have
# 2022, so the generator isn't named.
#
# Usage, from the repository folder:
#   powershell -ExecutionPolicy Bypass -File scripts\get-native-windows.ps1
param(
    [string]$Destination = (Join-Path (Split-Path $PSScriptRoot -Parent) "native")
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

if (-not (Get-Command cmake -ErrorAction SilentlyContinue)) {
    Write-Error "FAIL: CMake is missing: winget install Kitware.CMake"
}

$work = Join-Path $env:TEMP "bitstream-native-$PID"
New-Item -ItemType Directory -Force $work | Out-Null

# Download $url to $file and stop unless its SHA-256 is $sha256.
function Get-Checked([string]$url, [string]$file, [string]$sha256) {
    Write-Output "Downloading $url"
    Invoke-WebRequest $url -OutFile $file -UseBasicParsing
    $actual = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $sha256) {
        Write-Error "FAIL: $file has SHA-256 $actual, expected $sha256"
    }
}

function New-Folders([string[]]$paths) {
    foreach ($path in $paths) {
        New-Item -ItemType Directory -Force $path | Out-Null
    }
}

# libopenmpt 0.8.10: the DLLs for Windows 10 2004 and later ("amd64"), the
# MSVC import library and the headers.
$openmpt = Join-Path $Destination "openmpt"
Get-Checked "https://lib.openmpt.org/files/libopenmpt/dev/libopenmpt-0.8.10+release.dev.windows.vs2022.zip" `
    "$work\libopenmpt.zip" "52481ca47d5386616adabd8048d0e7161f8abef9063afc9b241daca1e00251db"
Expand-Archive "$work\libopenmpt.zip" "$work\openmpt" -Force
New-Folders "$openmpt\bin", "$openmpt\lib", "$openmpt\include"
Copy-Item "$work\openmpt\bin\amd64\*.dll" "$openmpt\bin"
Copy-Item "$work\openmpt\lib\amd64\libopenmpt.lib" "$openmpt\lib"
Copy-Item "$work\openmpt\inc\libopenmpt" "$openmpt\include" -Recurse -Force
Copy-Item "$work\openmpt\LICENSE.txt", "$work\openmpt\Licenses" $openmpt -Recurse -Force

# Game_Music_Emu 0.6.6 from source. Without zlib: the player unpacks VGZ
# files itself.
$gme = Join-Path $Destination "gme"
Get-Checked "https://github.com/libgme/game-music-emu/releases/download/0.6.6/libgme-0.6.6-src.zip" `
    "$work\libgme.zip" "2d25cb6da40afbd7c93f65c60f93888ac4265507b36681cee800bac537bd3231"
Expand-Archive "$work\libgme.zip" "$work\gme" -Force
$source = "$work\gme\libgme-0.6.6"
cmake -S $source -B "$work\gme-build" -A x64 `
    -DGME_BUILD_SHARED=ON -DGME_BUILD_STATIC=OFF -DGME_ZLIB=OFF -DGME_YM2612_EMU=Nuked `
    -DGME_BUILD_EXAMPLES=OFF -DGME_BUILD_TESTING=OFF
if ($LASTEXITCODE -ne 0) { Write-Error "FAIL: Game_Music_Emu didn't configure" }
cmake --build "$work\gme-build" --config Release
if ($LASTEXITCODE -ne 0) { Write-Error "FAIL: Game_Music_Emu didn't build" }
cmake --install "$work\gme-build" --config Release --prefix $gme
Copy-Item "$source\license.txt" "$gme\LICENSE.txt"
Copy-Item "$source\gme\ext\LICENSE" "$gme\LICENSE.emu2413.txt"

# vgmstream r2168 from source, as a DLL. FFMPEG_PATH makes its CMake take
# the FFmpeg DLLs vgmstream keeps in ext_libs (an audio-only LGPL 2.1 build,
# renamed *-vgmstream-*); on macOS and Linux the same option builds FFmpeg
# with --enable-gpl, so it is set on Windows only.
$vgmstream = Join-Path $Destination "vgmstream"
Get-Checked "https://github.com/vgmstream/vgmstream/archive/refs/tags/r2168.zip" `
    "$work\vgmstream.zip" "a21c2936029b605d919688b80179c21d24e22a5c519a6e6246067063de546380"
Expand-Archive "$work\vgmstream.zip" "$work\vgmstream" -Force
$source = "$work\vgmstream\vgmstream-r2168"
cmake -S $source -B "$work\vgmstream-build" -A x64 `
    -DBUILD_CLI=OFF -DBUILD_FB2K=OFF -DBUILD_WINAMP=OFF -DBUILD_XMPLAY=OFF `
    -DBUILD_SHARED_LIBS=ON -DUSE_FFMPEG=ON "-DFFMPEG_PATH=$source\ext_libs"
if ($LASTEXITCODE -ne 0) { Write-Error "FAIL: vgmstream didn't configure" }
cmake --build "$work\vgmstream-build" --config Release --target libvgmstream_shared
if ($LASTEXITCODE -ne 0) { Write-Error "FAIL: vgmstream didn't build" }
New-Folders "$vgmstream\bin", "$vgmstream\lib", "$vgmstream\include", "$vgmstream\licenses"
Copy-Item "$work\vgmstream-build\src\Release\libvgmstream.dll" "$vgmstream\bin"
Copy-Item "$work\vgmstream-build\src\Release\libvgmstream.lib" "$vgmstream\lib"
# The DLLs libvgmstream.dll loads; swresample is not one of them.
foreach ($name in "avcodec-vgmstream-63", "avformat-vgmstream-63", "avutil-vgmstream-61",
    "libcelt-0061", "libcelt-0110", "libmpg123-0", "libspeex-1", "libvorbis") {
    Copy-Item "$source\ext_libs\dll-x64\$name.dll" "$vgmstream\bin"
}
Copy-Item "$source\src\libvgmstream.h", "$source\src\libvgmstream_streamfile.h" "$vgmstream\include"
Copy-Item "$source\COPYING" "$vgmstream\LICENSE.txt"
Copy-Item "$source\ext_libs\licenses\*" "$vgmstream\licenses"

# FluidSynth 2.6.4, the build without glib. Its DLL needs sndfile.dll only;
# SDL3.dll belongs to the fluidsynth program.
$fluidsynth = Join-Path $Destination "fluidsynth"
Get-Checked "https://github.com/FluidSynth/fluidsynth/releases/download/v2.6.4/fluidsynth-v2.6.4-win10-x64-cpp11.zip" `
    "$work\fluidsynth.zip" "c61d0a5df1228b67efed6d7265ca51075153f6d7edb5d38bbb5fc4b806282ac4"
Expand-Archive "$work\fluidsynth.zip" "$work\fluidsynth" -Force
$source = "$work\fluidsynth\fluidsynth-v2.6.4-win10-x64-cpp11"
New-Folders "$fluidsynth\bin", "$fluidsynth\lib"
Copy-Item "$source\bin\libfluidsynth-3.dll", "$source\bin\sndfile.dll" "$fluidsynth\bin"
Copy-Item "$source\lib\libfluidsynth-3.lib" "$fluidsynth\lib"
Copy-Item "$source\include" $fluidsynth -Recurse -Force
# FluidSynth and libsndfile are under the LGPL 2.1, the text Game_Music_Emu
# ships too; the zip carries none. sndfile.dll holds libFLAC 1.4.2, whose
# licence text comes from FLAC's own repository (NATIVE-NOTICES).
Copy-Item "$gme\LICENSE.txt" "$fluidsynth\LICENSE.txt"
Get-Checked "https://raw.githubusercontent.com/xiph/flac/1.4.2/COPYING.Xiph" "$fluidsynth\LICENSE.FLAC.txt" `
    "6e58d3036f05e2a0d58af854c12a505ddbe75011d71a598a2170987f3b15408d"

# The tests' FFmpeg: BtbN's general-purpose LGPL build with the encoders the
# player's own FFmpeg leaves out (MP3, Vorbis, Opus...). It is a test tool and
# never ships. The "latest" release is rebuilt every day, so the download is
# checked against that release's own checksums instead of a fixed hash.
$tools = Join-Path $Destination "ffmpeg-tools"
$name = "ffmpeg-n8.1-latest-win64-lgpl-shared-8.1"
$release = "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest"
Invoke-WebRequest "$release/checksums.sha256" -OutFile "$work\ffmpeg-checksums.sha256" -UseBasicParsing
$listed = Select-String -Path "$work\ffmpeg-checksums.sha256" -Pattern " $name.zip" -SimpleMatch | Select-Object -First 1
if (-not $listed) { Write-Error "FAIL: $name.zip is not in the release's checksums" }
Get-Checked "$release/$name.zip" "$work\ffmpeg-tools.zip" ($listed.Line -split "\s+")[0]
Expand-Archive "$work\ffmpeg-tools.zip" "$work\ffmpeg-tools" -Force
if (Test-Path $tools) { Remove-Item $tools -Recurse -Force }
Move-Item "$work\ffmpeg-tools\$name" $tools

Remove-Item $work -Recurse -Force
Write-Output "ok: the native libraries are in $Destination"

# Builds cannotcut for release and makes what is handed to people: the program, the FFmpeg
# libraries it reads and writes video with, its MCP server, and every licence those and the rest
# of it come under, as
#
#   cannotcut-<version>-windows\         the files, gathered
#   cannotcut-<version>-portable.zip     unzip anywhere and run; keeps its settings beside it
#   cannotcut-<version>-setup.exe        the installer (needs Inno Setup 6, see below)
#
#   powershell -ExecutionPolicy Bypass -File package.ps1 [-SkipBuild] [-SkipInstaller]
#
# Needs the same setup as any build (CARGO_HOME, FFMPEG_DIR and the rest, see the project
# notes). The build runs at low priority and on 3 jobs so that the laptop stays usable; it takes
# a while the first time. The result goes under $env:CARGO_TARGET_DIR\dist (or target\dist).
#
# The installer is made with Inno Setup 6's ISCC.exe, looked for in $env:ISCC, then where Inno
# Setup installs itself, then on the Path. Without it the installer is left out, with a note.

param([switch]$SkipBuild, [switch]$SkipInstaller)

$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
$version = (Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$name = "cannotcut-$version-windows"
$dist = Join-Path $target "dist"
$out = Join-Path $dist $name

if (-not $SkipBuild) {
    Push-Location $root
    try {
        cmd /c "start /belownormal /wait /b cargo build --release -p cannotcut-app -p cannotcut-mcp -j 3"
        if ($LASTEXITCODE -ne 0) { throw "the build failed" }
    } finally {
        Pop-Location
    }
}

$exe = Join-Path $target "release\cannotcut.exe"
if (-not (Test-Path $exe)) { throw "no release build at $exe" }
$mcp = Join-Path $target "release\cannotcut-mcp.exe"
if (-not (Test-Path $mcp)) { throw "no release build at $mcp" }
if (-not $env:FFMPEG_DIR) { throw "FFMPEG_DIR is not set" }

if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force (Join-Path $out "licences") | Out-Null

Copy-Item $exe $out
Copy-Item $mcp $out
# The FFmpeg libraries, beside the program, where Windows looks for them first.
Get-ChildItem (Join-Path $env:FFMPEG_DIR "bin") -Filter *.dll | Copy-Item -Destination $out

$app = Join-Path $root "crates\cannotcut-app"
$licences = Join-Path $out "licences"
Copy-Item (Join-Path $root "LICENSE") (Join-Path $licences "cannotcut-MIT.txt")
Copy-Item (Join-Path $app "licences\*.txt") $licences
Copy-Item (Join-Path $app "fonts\*-OFL.txt") $licences
Copy-Item (Join-Path $app "icons\LICENSE") (Join-Path $licences "TablerIcons-MIT.txt")

@"
cannotcut $version

A video editor. Start it with cannotcut.exe; keep the .dll files beside it, as it needs them.

cannotcut-mcp.exe lets an AI agent (Claude Code, opencode, or any MCP client) edit your
projects: add it to the agent as an MCP server. See the README on GitHub for how.

It is built with the work of others, under the licences in the licences folder (also shown in
the app: Menu > About and licences):

- FFmpeg (the av*.dll and sw*.dll files): GNU LGPL 3.0, see FFmpeg-LGPL-3.0.txt and
  GPL-3.0.txt. Its source is at https://ffmpeg.org.
- The fonts Anton SC (changed so that its small capitals show), Antonio, Oswald, Inter and
  Roboto: SIL Open Font License 1.1, see the *-OFL.txt files.
- Tabler Icons: MIT, see TablerIcons-MIT.txt.
- The Rust libraries it is made of: see rust-libraries.txt.
"@ | Set-Content -Path (Join-Path $out "README.txt") -Encoding utf8

# The portable copy: the same files and a portable.txt, which makes it keep its settings in a
# settings folder beside it instead of in AppData.
$portableName = "cannotcut-$version-portable"
$portable = Join-Path $dist $portableName
if (Test-Path $portable) { Remove-Item -Recurse -Force $portable }
Copy-Item -Recurse $out $portable
@"
This copy of cannotcut is portable: it keeps its settings in the "settings" folder here, not
in your user profile, so it can run from anywhere (a USB stick, say) and leaves nothing behind.

Delete this file to make it keep its settings in %APPDATA%\cannotcut like an installed copy.
"@ | Set-Content -Path (Join-Path $portable "portable.txt") -Encoding utf8
$zip = Join-Path $dist "$portableName.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $portable -DestinationPath $zip
Remove-Item -Recurse -Force $portable
"Portable: $zip ({0:N1} MB)" -f ((Get-Item $zip).Length / 1MB)

if ($SkipInstaller) { return }
$iscc = @(
    $env:ISCC,
    (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"),
    (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"),
    (Join-Path $env:ProgramFiles "Inno Setup 6\ISCC.exe")
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) { $iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source }
if (-not $iscc) {
    "No installer: Inno Setup 6 is not installed (https://jrsoftware.org/isdl.php), or set ISCC"
    return
}
& $iscc /Q "/DAppVersion=$version" "/DSourceDir=$out" "/DOutputDir=$dist" (Join-Path $root "installer\cannotcut.iss")
if ($LASTEXITCODE -ne 0) { throw "the installer could not be made" }
$setup = Join-Path $dist "cannotcut-$version-setup.exe"
"Installer: $setup ({0:N1} MB)" -f ((Get-Item $setup).Length / 1MB)

# Installs Hefest on Windows from its GitHub releases.
#
#   powershell -ExecutionPolicy Bypass -c "irm https://github.com/illindima/hefest/releases/latest/download/install.ps1 | iex"
#
# Settings (environment variables):
#   HEFEST_VERSION      a release tag such as v0.2.0 (default: the latest release)
#   HEFEST_INSTALL_DIR  where hefest.exe goes (default: %LOCALAPPDATA%\Programs\hefest)
#   HEFEST_DOWNLOAD_URL where the archives are (default: the release on GitHub)
#   HEFEST_LICENCE      your licence, where one is needed
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$Repo = 'illindima/hefest'
# The copy on Hefest's own server has its address here.
$Server = ''

function Install-Hefest {
    # x64 build; Windows on Arm runs it through emulation.
    $target = 'x86_64-pc-windows-msvc'
    $headers = @{}
    if ($env:HEFEST_DOWNLOAD_URL) {
        $base = $env:HEFEST_DOWNLOAD_URL
    } elseif ($Server) {
        $version = if ($env:HEFEST_VERSION) { $env:HEFEST_VERSION } else { 'latest' }
        $base = "$Server/download/$version"
        if ($env:HEFEST_LICENCE) { $headers['Authorization'] = "Bearer $($env:HEFEST_LICENCE)" }
    } elseif ($env:HEFEST_VERSION) {
        $base = "https://github.com/$Repo/releases/download/$($env:HEFEST_VERSION)"
    } else {
        $base = "https://github.com/$Repo/releases/latest/download"
    }
    $dir = if ($env:HEFEST_INSTALL_DIR) { $env:HEFEST_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\hefest' }
    $archive = "hefest-$target.zip"

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("hefest-" + [Guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-Host "hefest: downloading $archive"
        Invoke-WebRequest -UseBasicParsing -Headers $headers "$base/$archive" -OutFile (Join-Path $tmp $archive)
        Invoke-WebRequest -UseBasicParsing "$base/$archive.sha256" -OutFile (Join-Path $tmp "$archive.sha256")
        $expected = ((Get-Content (Join-Path $tmp "$archive.sha256") -Raw).Trim() -split '\s+')[0].ToLower()
        $actual = (Get-FileHash (Join-Path $tmp $archive) -Algorithm SHA256).Hash.ToLower()
        if ($expected -ne $actual) {
            throw "checksum mismatch for $archive (expected $expected, got $actual)"
        }

        Expand-Archive (Join-Path $tmp $archive) -DestinationPath $tmp -Force
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        $exe = Join-Path $dir 'hefest.exe'
        # A running hefest.exe cannot be overwritten, but it can be renamed out of the way.
        if (Test-Path $exe) {
            Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
            Rename-Item $exe 'hefest.exe.old' -Force
        }
        Copy-Item (Join-Path $tmp "hefest-$target\hefest.exe") $exe -Force
        Write-Host "hefest: installed $(& $exe --version) to $exe"

        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if (-not (($userPath -split ';') -contains $dir)) {
            # An empty entry would stand for whatever folder a program is started in.
            $newPath = if ($userPath) { "$($userPath.TrimEnd(';'));$dir" } else { $dir }
            [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
            Write-Host "hefest: added $dir to your PATH; open a new terminal, then run: hefest"
        } else {
            Write-Host 'hefest: run: hefest'
        }
    } finally {
        Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Install-Hefest

[CmdletBinding()]
param([string]$Iscc, [switch]$Offline)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if (-not $Iscc) {
        $candidates = @(
            "$env:ProgramFiles\Inno Setup 7\ISCC.exe"
            "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe"
            "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
            "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
            ([Environment]::GetFolderPath('ProgramFilesX86') + '\Inno Setup 6\ISCC.exe')
        )
        $Iscc = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
        if (-not $Iscc) { $Iscc = (Get-Command iscc.exe -ErrorAction Stop).Source }
    }
    $flags = @('--locked')
    if ($Offline) { $flags += '--offline' }
    $meta = cargo metadata --no-deps --format-version 1 @flags | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed' }
    $pkg = $meta.packages | Where-Object { $_.name -eq 'yukilume' }
    $version = $pkg.version
    $numeric = ($version -split '[-+]')[0] + '.0'
    $build = cargo build @flags --release --message-format=json-render-diagnostics
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
    $ours = $build | ConvertFrom-Json | Where-Object {
        $_.reason -in @('compiler-artifact', 'build-script-executed') -and $_.package_id -eq $pkg.id
    }
    $binary = ($ours | Where-Object { $_.reason -eq 'compiler-artifact' -and $_.executable }).executable
    $icon = Join-Path ($ours | Where-Object { $_.reason -eq 'build-script-executed' }).out_dir 'atlas.ico'
    $file = Get-Item -LiteralPath $binary
    if ($file.VersionInfo.ProductVersion -ne $version) { throw 'PE version does not match Cargo' }
    $stream = [IO.BinaryReader]::new($file.OpenRead())
    try {
        $stream.BaseStream.Position = 60
        $stream.BaseStream.Position = $stream.ReadInt32() + 4
        if ($stream.ReadUInt16() -ne 0x8664) { throw 'Only x64 binaries can be packaged' }
    } finally { $stream.Dispose() }
    $p = Start-Process -FilePath $binary -ArgumentList '--check' -WindowStyle Hidden -PassThru -Wait
    if ($p.ExitCode -ne 0) { throw 'YukiLume --check failed' }
    $out = (New-Item -ItemType Directory -Path dist -Force).FullName
    $exe = Join-Path $out 'YukiLume.exe'
    Copy-Item -LiteralPath $binary -Destination $exe -Force
    $zip = Join-Path $out "YukiLume-$version-win-x64.zip"
    $setup = Join-Path $out "YukiLume-$version-setup-x64.exe"
    Compress-Archive -LiteralPath @($exe,'README.md','LICENSE','CHANGELOG.md','THIRD-PARTY-NOTICES.txt') -DestinationPath $zip -Force
    $archive = [System.IO.Compression.ZipFile]::Open($zip, 'Update')
    try {
        $guide = (Resolve-Path 'docs\updates-and-installer.md').Path
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $guide, 'docs/updates-and-installer.md') | Out-Null
    } finally { $archive.Dispose() }
    & $Iscc '/Qp' "/DAppVer=$version" "/DNumericVer=$numeric" "/DAppIcon=$icon" 'installer\YukiLume.iss'
    if ($LASTEXITCODE -ne 0) { throw 'Inno Setup failed' }
    $sums = foreach ($path in @($exe,$zip,$setup)) {
        $hash = Get-FileHash -LiteralPath $path -Algorithm SHA256
        '{0}  {1}' -f $hash.Hash.ToLowerInvariant(), (Split-Path $path -Leaf)
    }
    $sums | Set-Content -LiteralPath (Join-Path $out 'SHA256SUMS.txt') -Encoding ascii
    $sums
} finally {
    Pop-Location
}

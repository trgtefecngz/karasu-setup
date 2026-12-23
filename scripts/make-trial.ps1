# Makes two harmless setups to try, versions 1.0.0 and 1.1.0 of the sample app, in paket\deneme.
# They work without administrator rights and only in the folder "Trial PC" beside them.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root 'paket\deneme'
$stage = Join-Path $root 'target\trial-stage'
Push-Location $root
try {
    foreach ($version in '1.0.0', '1.1.0') {
        $env:SAMPLE_VERSION = $version
        cargo build --release --locked -p karasu-sample
        if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
        $files = Join-Path $stage "$version\files"
        New-Item -ItemType Directory -Force "$files\docs" | Out-Null
        Copy-Item target\release\karasu-sample.exe $files -Force
        [IO.File]::WriteAllText("$files\docs\about.txt", "Karasu Sample $version`n")
        $text = [IO.File]::ReadAllText("$root\sample\karasu-sample.toml").Replace('version = "1.0.0"', "version = `"$version`"")
        [IO.File]::WriteAllText("$stage\$version\sample.toml", $text)
        cargo run --release --locked -q -p karasu-pack -- --definition "$stage\$version\sample.toml" --files $files --icon sample\res\sample.ico --out $out --trial
        if ($LASTEXITCODE -ne 0) { throw 'pack failed' }
    }
} finally {
    Remove-Item Env:SAMPLE_VERSION -ErrorAction SilentlyContinue
    Pop-Location
}

param(
    [string]$Configuration = "release",
    [string]$WixBin = $env:WIX
)

$ErrorActionPreference = "Stop"
$ProjectDir = Split-Path -Parent $PSScriptRoot
$TargetDir = Join-Path $ProjectDir "target\$Configuration"
$DistDir = Join-Path $ProjectDir "dist"

function Resolve-WixTool([string]$Name) {
    if ($WixBin) {
        $candidate = Join-Path $WixBin "$Name.exe"
        if (Test-Path $candidate) { return $candidate }
    }
    $command = Get-Command "$Name.exe" -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    throw "$Name.exe was not found. Install WiX Toolset 3.14 or pass -WixBin."
}

$Candle = Resolve-WixTool "candle"
$Light = Resolve-WixTool "light"

Push-Location $ProjectDir
try {
    if ($Configuration -eq "release") {
        cargo build --release
    } else {
        cargo build
    }
    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
    $WixObject = Join-Path $DistDir "Product.wixobj"
    $MsiPath = Join-Path $DistDir "FluentTodo-0.1.8-x64.msi"

    & $Candle `
        -nologo `
        -arch x64 `
        "-dProjectDir=$ProjectDir" `
        "-dSourceDir=$TargetDir" `
        -out $WixObject `
        (Join-Path $PSScriptRoot "Product.wxs")
    if ($LASTEXITCODE -ne 0) { throw "WiX candle compilation failed." }

    # -sval skips MSI ICE validation. This keeps the build reproducible on
    # locked-down systems where the Windows Installer validation service is unavailable.
    & $Light -nologo -spdb -sval -out $MsiPath $WixObject
    if ($LASTEXITCODE -ne 0) { throw "WiX light linking failed." }

    Write-Host "Installer created: $MsiPath"
} finally {
    Pop-Location
}

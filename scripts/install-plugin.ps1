$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$pluginSrc = Join-Path $repoRoot "plugin"
$pluginDest = Join-Path $env:USERPROFILE ".gemini\config\plugins\chrome-bridge"
$binDestDir = Join-Path $pluginDest "bin"
$exeDest = Join-Path $binDestDir "antigravity-chrome-bridge.exe"

# Ensure Cargo and LLVM-MinGW are on PATH if installed in standard WinGet/Rustup locations
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $cargoBin) {
    $env:PATH = "$cargoBin;$env:PATH"
}
$llvmPkg = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Directory -Filter "MartinStorsjo.LLVM-MinGW*" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($llvmPkg) {
    $dlltool = Get-ChildItem $llvmPkg.FullName -Filter "dlltool.exe" -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($dlltool) {
        $env:PATH = "$($dlltool.DirectoryName);$env:PATH"
    }
}

Write-Host "[1/4] Building release binary (cargo build --release)..."
Push-Location $repoRoot
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

$exeSrc = Join-Path $repoRoot "target\release\antigravity-chrome-bridge.exe"
if (-not (Test-Path $exeSrc)) {
    throw "Release binary not found at $exeSrc"
}

Write-Host "[2/4] Stopping any running antigravity-chrome-bridge hub before updating binary..."
Get-Process -Name "antigravity-chrome-bridge" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300

Write-Host "[3/4] Installing Antigravity plugin bundle to $pluginDest..."
New-Item -ItemType Directory -Force -Path $pluginDest, $binDestDir, (Join-Path $pluginDest "assets"), (Join-Path $pluginDest "rules"), (Join-Path $pluginDest "skills\chrome-bridge"), (Join-Path $pluginDest "agents") | Out-Null

Copy-Item -Force $exeSrc $exeDest
Copy-Item -Force (Join-Path $pluginSrc "plugin.json") (Join-Path $pluginDest "plugin.json")
Copy-Item -Force (Join-Path $pluginSrc "assets\logo.svg") (Join-Path $pluginDest "assets\logo.svg")
Copy-Item -Force (Join-Path $pluginSrc "rules\AGENTS.md") (Join-Path $pluginDest "rules\AGENTS.md")
Copy-Item -Force (Join-Path $pluginSrc "skills\chrome-bridge\SKILL.md") (Join-Path $pluginDest "skills\chrome-bridge\SKILL.md")
if (Test-Path (Join-Path $pluginSrc "agents")) {
    Copy-Item -Force (Join-Path $pluginSrc "agents\*.md") (Join-Path $pluginDest "agents\")
}

# Generate mcp_config.json with JSON-escaped absolute executable path (UTF-8 without BOM)
$escapedExe = $exeDest.Replace('\', '\\')
$mcpTemplate = Get-Content -Raw (Join-Path $pluginSrc "mcp_config.json.template")
$mcpJson = $mcpTemplate.Replace("__EXE_PATH__", $escapedExe)
[System.IO.File]::WriteAllText((Join-Path $pluginDest "mcp_config.json"), $mcpJson, [System.Text.UTF8Encoding]::new($false))

Write-Host "[4/4] Initializing auth token and starting background Hub for zero-click Chrome Auto-Pair..."
$tokenOutput = & $exeDest token
Start-Process -FilePath $exeDest -ArgumentList "hub" -WindowStyle Hidden
Start-Sleep -Milliseconds 400
Write-Host ""
Write-Host "=========================================================="
Write-Host " Antigravity Chrome Bridge installed successfully!"
Write-Host "=========================================================="
Write-Host "Plugin path:    $pluginDest"
Write-Host "Extension path: $(Join-Path $repoRoot 'extension')"
Write-Host ""
Write-Host "Next steps in Google Chrome:"
Write-Host "  1. Open chrome://extensions"
Write-Host "  2. Enable 'Developer mode' (top right)"
Write-Host "  3. Click 'Load unpacked' and select: $(Join-Path $repoRoot 'extension')"
Write-Host "  4. Done! The extension automatically pairs with the local Hub (badge turns green ON)."
Write-Host ""
Write-Host "(Manual fallback credentials if needed:)"
$tokenOutput | ForEach-Object { Write-Host "  $_" }

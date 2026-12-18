param(
    [string]$Version = 'b4620',
    [ValidateSet('vulkan', 'cuda', 'avx2')]
    [string]$Variant = 'vulkan'
)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$targetDir = Join-Path $projectRoot "src-tauri\resources\local_ai\win-$Variant"
$archiveName = switch ($Variant) {
    'vulkan' { "llama-$Version-bin-win-vulkan-x64.zip" }
    'cuda'   { "llama-$Version-bin-win-cuda-cu12.4-x64.zip" }
    'avx2'   { "llama-$Version-bin-win-avx2-x64.zip" }
}
$url = "https://github.com/ggml-org/llama.cpp/releases/download/$Version/$archiveName"

New-Item -ItemType Directory -Force -Path $targetDir | Out-Null
$tmpZip = Join-Path $env:TEMP $archiveName
Write-Host "Downloading $url ..."
Invoke-WebRequest -Uri $url -OutFile $tmpZip

$extractTmp = Join-Path $env:TEMP "llama-extract-$Variant"
if (Test-Path $extractTmp) { Remove-Item -Recurse -Force $extractTmp }
Expand-Archive -Path $tmpZip -DestinationPath $extractTmp -Force

# Keep only llama-server.exe and required runtime DLLs to keep installer size small.
Get-ChildItem -Path $extractTmp -Recurse -File | Where-Object {
    $_.Name -eq 'llama-server.exe' -or $_.Extension -eq '.dll'
} | ForEach-Object {
    Copy-Item -Path $_.FullName -Destination (Join-Path $targetDir $_.Name) -Force
}

Remove-Item -Force $tmpZip
Remove-Item -Recurse -Force $extractTmp
Write-Host "Staged Windows $Variant runtime into $targetDir"

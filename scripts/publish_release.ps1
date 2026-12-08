param(
    [switch]$Auto,
    [string]$Version = "",
    [string]$Notes = ""
)

$ErrorActionPreference = "Stop"

function Read-CurrentVersion {
    $toml = Get-Content -Raw -Encoding UTF8 "src-tauri\Cargo.toml"
    if ($toml -match '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"') {
        return $Matches[1]
    }
    throw "No se pudo leer version desde src-tauri\Cargo.toml"
}

function Get-NextPatchVersion([string]$ver) {
    $parts = $ver.TrimStart('v', 'V').Split('.')
    if ($parts.Count -ne 3) {
        throw "Version invalida '$ver'. Usa formato X.Y.Z"
    }
    return "{0}.{1}.{2}" -f ([int]$parts[0]), ([int]$parts[1]), ([int]$parts[2] + 1)
}

function Get-GitHubToken {
    $credOut = "protocol=https`nhost=github.com`n`n" | git credential fill 2>$null
    $pwLine = ($credOut | Where-Object { $_ -like "password=*" }) | Select-Object -First 1
    if (-not $pwLine) {
        throw "No hay credenciales de GitHub guardadas en Git Credential Manager."
    }
    return $pwLine.Substring("password=".Length).Trim()
}

function Set-AllVersions([string]$NewVer) {
    $cargo = Get-Content -Raw -Encoding UTF8 "src-tauri\Cargo.toml"
    $cargo = [regex]::Replace($cargo, '(?m)^(version\s*=\s*")([0-9]+\.[0-9]+\.[0-9]+)(")', "`${1}$NewVer`$3", 1)
    [System.IO.File]::WriteAllText((Resolve-Path "src-tauri\Cargo.toml"), $cargo, (New-Object System.Text.UTF8Encoding($false)))

    $tauriConf = Get-Content -Raw -Encoding UTF8 "src-tauri\tauri.conf.json"
    $tauriConf = [regex]::Replace($tauriConf, '("version"\s*:\s*")([0-9]+\.[0-9]+\.[0-9]+)(")', "`${1}$NewVer`$3", 1)
    [System.IO.File]::WriteAllText((Resolve-Path "src-tauri\tauri.conf.json"), $tauriConf, (New-Object System.Text.UTF8Encoding($false)))

    $pkg = Get-Content -Raw -Encoding UTF8 "package.json"
    $pkg = [regex]::Replace($pkg, '("version"\s*:\s*")([0-9]+\.[0-9]+\.[0-9]+)(")', "`${1}$NewVer`$3", 1)
    [System.IO.File]::WriteAllText((Resolve-Path "package.json"), $pkg, (New-Object System.Text.UTF8Encoding($false)))
}

$curVer = Read-CurrentVersion
if ($Auto -and [string]::IsNullOrWhiteSpace($Version)) {
    $Version = Get-NextPatchVersion $curVer
} elseif ([string]::IsNullOrWhiteSpace($Version)) {
    $Version = Read-Host "Nueva version (actual: $curVer)"
}
$Version = $Version.TrimStart('v', 'V')
$Tag = "v$Version"
if ([string]::IsNullOrWhiteSpace($Notes)) {
    $Notes = "Actualización Sonora $Tag"
}

Write-Host "Actualizando version a $Version..."
Set-AllVersions $Version

Write-Host "Compilando instalador Tauri (NSIS/MSI)..."
npm run tauri build
if ($LASTEXITCODE -ne 0) { throw "Fallo npm run tauri build" }

$nsisDir = "src-tauri\target\release\bundle\nsis"
$installer = Get-ChildItem -Path $nsisDir -Filter "*-setup.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $installer) {
    throw "No se encontro el instalador NSIS en $nsisDir"
}

$hash = (Get-FileHash -Path $installer.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
$sumsPath = Join-Path (Resolve-Path $nsisDir).Path "SHA256SUMS.txt"
[System.IO.File]::WriteAllText($sumsPath, "$hash  $($installer.Name)`n", (New-Object System.Text.UTF8Encoding($false)))

Write-Host "Creando commit, tag $Tag y push a GitHub..."
git add -A
git commit -m "release: $Tag"
git tag -f $Tag
git push origin HEAD
git push -f origin $Tag

$token = Get-GitHubToken
$headers = @{
    Authorization = "Bearer $token"
    Accept        = "application/vnd.github+json"
    "User-Agent"  = "Sonora-ReleaseScript"
}
$owner = "J7pultra"
$repo = "SonoraMusic"

$releaseBody = @{
    tag_name         = $Tag
    name             = "Sonora $Tag"
    body             = $Notes
    draft            = $false
    prerelease       = $false
} | ConvertTo-Json

$utf8ReleaseBody = [System.Text.Encoding]::UTF8.GetBytes($releaseBody)
$release = Invoke-RestMethod -Method Post -Uri "https://api.github.com/repos/$owner/$repo/releases" -Headers $headers -Body $utf8ReleaseBody -ContentType "application/json; charset=utf-8"
$uploadBase = $release.upload_url -replace '\{\?name,label\}$', ''

foreach ($file in @($installer.FullName, $sumsPath)) {
    $name = [System.IO.Path]::GetFileName($file)
    Write-Host "Subiendo $name..."
    Invoke-RestMethod -Method Post -Uri "$uploadBase`?name=$name" -Headers $headers -InFile $file -ContentType "application/octet-stream" | Out-Null
}

Write-Host "Release $Tag publicado en https://github.com/$owner/$repo/releases/tag/$Tag"

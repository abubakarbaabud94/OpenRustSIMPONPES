# Runs the files of `windows/` as a double click does. For the machines of the CI
# only: it installs a real service and removes it again.
#
# Usage, in PowerShell 7 as an administrator:
#   $env:CI = 'true'; tests/service/windows-klik.ps1 target/release/openrustsimponpes.exe
param([Parameter(Mandatory)][string]$Built)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false

if ($env:CI -cne 'true') {
    Write-Host 'Uji ini memasang layanan sungguhan, jadi hanya jalan di CI (CI=true).'
    exit 2
}

$name = 'openrustsimponpes'
$port = 18081
if (Get-Service $name -ErrorAction SilentlyContinue) {
    Write-Host "Layanan $name sudah ada di PC ini."
    exit 2
}

# Signs that cmd.exe or PowerShell could trip over.
$base = "$env:SystemDrive\Uji Klik & 'Coba' (1) $PID"
$program = "$base\$name.exe"
$files = Join-Path $PSScriptRoot '..\..\windows'
$script:started = $null

function Assert([bool]$holds, [string]$what) {
    if (-not $holds) { throw "GAGAL: $what" }
    Write-Host "   ok: $what"
}
function Wait-Until([int]$seconds, [string]$what, [scriptblock]$holds) {
    $limit = (Get-Date).AddSeconds($seconds)
    while (-not (& $holds)) {
        if ((Get-Date) -ge $limit) { throw "GAGAL: $what (ditunggu $seconds detik)" }
        Start-Sleep -Milliseconds 500
    }
    Write-Host "   ok: $what"
}
function Get-Code([string]$url) {
    & curl.exe --silent --noproxy '*' --max-time 5 --output NUL --write-out '%{http_code}' $url
}
# Starts a file as Explorer does; `pause` gets an answer from the empty input.
function Start-File([string]$path) {
    $options = @{
        FilePath               = $env:ComSpec
        ArgumentList           = "/c `"`"$path`"`""
        WorkingDirectory       = $env:SystemRoot
        RedirectStandardInput  = "$base\kosong.txt"
        RedirectStandardOutput = "$base\keluaran.txt"
        PassThru               = $true
    }
    $process = Start-Process @options
    # Without this the exit code is lost.
    $null = $process.Handle
    $process
}
function Invoke-File([string]$path) {
    $process = Start-File $path
    if (-not $process.WaitForExit(120000)) {
        & taskkill.exe /PID $process.Id /T /F | Out-Host
        throw "GAGAL: $path tidak selesai"
    }
    $said = "$(Get-Content -LiteralPath "$base\keluaran.txt" -Raw)"
    Write-Host $said
    [pscustomobject]@{ Code = $process.ExitCode; Said = $said }
}
function Remove-Installed {
    & $program uninstall-service | Out-Host
    Wait-Until 60 'layanan hilang' { $null -eq (Get-Service $name -ErrorAction SilentlyContinue) }
}

$failed = $true
try {
    New-Item -ItemType Directory -Path "$base\data" | Out-Null
    Set-Content -LiteralPath "$base\kosong.txt" -Value ''
    Set-Content -LiteralPath "$base\data\config.toml" -Value "port = $port"
    Copy-Item -Path "$files\*.bat" -Destination $base
    $demo = "$base\Coba demo.bat"
    $install = "$base\Pasang layanan.bat"

    Write-Host "`n== Barisnya berakhir seperti di Windows"
    foreach ($file in $demo, $install) {
        $text = [IO.File]::ReadAllText($file)
        Assert ($text -notmatch "(?<!`r)`n") $file
    }

    Write-Host "`n== Tanpa program di folder yang sama"
    foreach ($file in $demo, $install) {
        $told = Invoke-File $file
        Assert ($told.Code -eq 1 -and $told.Said.Contains('Ekstrak dulu')) 'memberi tahu cara mengatasinya'
    }
    Copy-Item -LiteralPath $Built -Destination $program

    Write-Host "`n== Coba demo"
    $script:started = Start-File $demo
    Wait-Until 120 'demo menjawab' { (Get-Code 'http://127.0.0.1:8081/demo') -eq '200' }
    Assert (Test-Path -LiteralPath "$base\data-demo\data.db") 'datanya di folder data-demo'
    Assert (-not (Test-Path -LiteralPath "$base\data\data.db")) 'folder data yang asli tidak disentuh'
    & taskkill.exe /PID $script:started.Id /T /F | Out-Host
    $script:started = $null
    Wait-Until 30 'demo berhenti' { (Get-Code 'http://127.0.0.1:8081/demo') -eq '000' }

    Write-Host "`n== Pasang layanan"
    $told = Invoke-File $install
    Assert ($told.Code -eq 0 -and $told.Said.Contains('Layanan terpasang.')) 'layanan dipasang'
    Assert ((Get-Code "http://127.0.0.1:$port/health") -eq '200') 'layanan menjawab'
    $told = Invoke-File $install
    Assert ($told.Code -eq 0 -and $told.Said.Contains('Layanan sudah terpasang')) 'klik kedua tidak merusak apa pun'
    Assert ((Get-Code "http://127.0.0.1:$port/health") -eq '200') 'layanan tetap menjawab'
    Remove-Installed

    Write-Host "`n== Pasang layanan lewat permintaan izin"
    # The CI is an administrator already, so the check for that is made to fail.
    # Windows grants the permission here without asking.
    $asking = "$base\Minta izin.bat"
    $text = [IO.File]::ReadAllText($install)
    $check = 'fltmc.exe >nul 2>&1'
    Assert ($text.Contains($check)) 'pemeriksaan administrator ditemukan'
    [IO.File]::WriteAllText($asking, $text.Replace($check, 'cmd.exe /c exit 1'))
    $told = Invoke-File $asking
    Assert ($told.Code -eq 0 -and $told.Said.Contains('meminta izin')) 'izin diminta'
    Wait-Until 90 'layanan dari jendela kedua menjawab' { (Get-Code "http://127.0.0.1:$port/health") -eq '200' }
    # Its window waits for a key.
    Get-CimInstance Win32_Process -Filter "Name='cmd.exe'" |
        Where-Object { "$($_.CommandLine)".Contains('Minta izin.bat') } |
        ForEach-Object { & taskkill.exe /PID $_.ProcessId /T /F | Out-Host }
    Remove-Installed
    $failed = $false
}
catch {
    Write-Host "`n$_"
    Write-Host $_.ScriptStackTrace
    Get-Content -LiteralPath "$base\keluaran.txt", "$base\data\log\layanan.log" -ErrorAction SilentlyContinue | Out-Host
}
finally {
    $ErrorActionPreference = 'SilentlyContinue'
    if ($script:started) { & taskkill.exe /PID $script:started.Id /T /F | Out-Null }
    if (Get-Service $name) { & $program uninstall-service | Out-Null }
    Remove-Item -LiteralPath $base -Recurse -Force
}
if ($failed) {
    Write-Host "`nUji file klik GAGAL."
    exit 1
}
Write-Host "`nUji file klik lulus."
# Not that of the last program that was run.
exit 0

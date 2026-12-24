# Installs the program as a real Windows service, uses it as a pondok would, and
# removes it again. For the machines of the CI only: it changes the system.
#
# Usage, in PowerShell 7 as an administrator:
#   $env:CI = 'true'; tests/service/windows.ps1 target/release/openrustsimponpes.exe
param([Parameter(Mandatory)][string]$Built)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# The exit codes of programs are looked at one by one.
$PSNativeCommandUseErrorActionPreference = $false

if ($env:CI -cne 'true') {
    Write-Host 'Uji ini memasang layanan sungguhan, jadi hanya jalan di CI (CI=true).'
    exit 2
}

$name = 'openrustsimponpes'
$port = 18080
$url = "http://127.0.0.1:$port"
$localService = 'S-1-5-19'
$held = 'Folder data sedang dipakai program lain.'

if (Get-Service $name -ErrorAction SilentlyContinue) {
    Write-Host "Layanan $name sudah ada di PC ini."
    exit 2
}

# Not in a temporary folder, which the program refuses. Spaces on purpose.
$base = "$env:SystemDrive\Uji Layanan $PID"
$program = "$base\Program Pondok\$name.exe"
$data = "$base\Data Pondok"
$log = "$data\log\layanan.log"
$other = "$base\Program Lain\lain.exe"
$otherRule = "Uji program lain $PID"
$script:manual = $null

function Step([string]$what) { Write-Host "`n== $what" }
function Ok([string]$what) { Write-Host "   ok: $what" }
function Assert([bool]$holds, [string]$what) {
    if (-not $holds) { throw "GAGAL: $what" }
    Ok $what
}
function Wait-Until([int]$seconds, [string]$what, [scriptblock]$holds) {
    $limit = (Get-Date).AddSeconds($seconds)
    while (-not (& $holds)) {
        if ((Get-Date) -ge $limit) { throw "GAGAL: $what (ditunggu $seconds detik)" }
        Start-Sleep -Milliseconds 500
    }
    Ok $what
}
# Runs the program and returns its exit code and all it said.
function Invoke-Program([string[]]$arguments) {
    $said = & $program @arguments 2>&1 | Out-String
    $code = $LASTEXITCODE
    Write-Host $said
    [pscustomobject]@{ Code = $code; Said = $said }
}
function Invoke-Tool([string]$tool, [string[]]$arguments) {
    $said = & "$env:SystemRoot\System32\$tool" @arguments 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { throw "GAGAL: $tool $arguments`n$said" }
    Write-Host $said
    $said
}
function Test-Health {
    $answer = & curl.exe --silent --noproxy '*' --max-time 2 "$url/health"
    $LASTEXITCODE -eq 0 -and "$answer" -ceq 'ok'
}
# Where the first page leads: /setup for an empty database, /login otherwise.
function Get-FirstPage {
    & curl.exe --silent --noproxy '*' --max-time 5 --output NUL --write-out '%{redirect_url}' "$url/"
}
function Get-State { "$((Get-Service $name).Status)" }
function Get-ServiceProcess {
    [int](Get-CimInstance Win32_Service -Filter "Name='$name'").ProcessId
}
# The service itself answers: it runs, with a process other than $before.
function Test-Serving([int]$before = 0) {
    $process = Get-ServiceProcess
    (Get-State) -eq 'Running' -and $process -notin 0, $before -and (Test-Health)
}
function Get-FailedStart {
    if (-not (Test-Path -LiteralPath $log)) { return 0 }
    @(Select-String -LiteralPath $log -SimpleMatch $held).Count
}
function Stop-Installed {
    Stop-Service $name
    (Get-Service $name).WaitForStatus('Stopped', [timespan]::FromSeconds(90))
}
function Start-Manually {
    $options = @{
        FilePath               = $program
        ArgumentList           = "--data-dir `"$data`" --no-browser"
        RedirectStandardOutput = "$base\manual.log"
        RedirectStandardError  = "$base\manual-galat.log"
        PassThru               = $true
    }
    $script:manual = Start-Process @options
    Wait-Until 30 'program yang dijalankan sendiri menjawab' { Test-Health }
    Assert (-not $script:manual.HasExited) 'yang menjawab adalah program yang dijalankan sendiri'
}
function Stop-Manually {
    Stop-Process -InputObject $script:manual -Force
    $script:manual.WaitForExit()
    $script:manual = $null
}
# All firewall rules for a program, whatever they are called.
function Get-RuleFor([string]$exe) {
    Get-NetFirewallApplicationFilter |
        Where-Object { [Environment]::ExpandEnvironmentVariables("$($_.Program)") -ieq $exe } |
        ForEach-Object { Get-NetFirewallRule -AssociatedNetFirewallApplicationFilter $_ }
}
function Show-Diagnosis {
    $ErrorActionPreference = 'Continue'
    Write-Host '--- sc.exe ---'
    foreach ($what in 'queryex', 'qc', 'qfailure') { & sc.exe $what $name | Out-Host }
    Write-Host '--- layanan.log ---'
    Get-Content -LiteralPath $log -ErrorAction SilentlyContinue | Out-Host
    Write-Host '--- program yang dijalankan sendiri ---'
    Get-Content "$base\manual.log", "$base\manual-galat.log" -ErrorAction SilentlyContinue | Out-Host
    Write-Host '--- catatan Windows ---'
    Get-WinEvent -MaxEvents 30 -ErrorAction SilentlyContinue -FilterHashtable @{
        LogName = 'System'; ProviderName = 'Service Control Manager'
    } | Format-List TimeCreated, Message | Out-Host
    Write-Host '--- aturan firewall ---'
    Get-RuleFor $program | Out-Host
    Write-Host '--- folder ---'
    Get-ChildItem $base -Recurse -Force -ErrorAction SilentlyContinue |
        Format-Table Length, LastWriteTime, FullName -AutoSize | Out-Host
    & icacls.exe $data | Out-Host
}

$failed = $true
try {
    Step 'Menyiapkan folder program dan folder data dengan spasi'
    New-Item -ItemType Directory -Path (Split-Path $program), (Split-Path $other), $data | Out-Null
    Copy-Item -LiteralPath $Built -Destination $program
    # A rule must name a program; this one is never run.
    Copy-Item -LiteralPath $Built -Destination $other
    Set-Content -LiteralPath "$data\config.toml" -Value "port = $port"
    Assert (-not (Test-Health)) "belum ada program di port $port"

    Step 'Membuat aturan firewall yang sudah ada sebelum pemasangan'
    # As Windows makes them when its question is cancelled.
    foreach ($protocol in 'TCP', 'UDP') {
        $rule = @{
            DisplayName = "$name.exe"; Direction = 'Inbound'; Action = 'Block'
            Program = $program; Protocol = $protocol
        }
        New-NetFirewallRule @rule | Out-Null
    }
    New-NetFirewallRule -DisplayName $otherRule -Direction Inbound -Action Block -Program $other | Out-Null
    Assert (@(Get-RuleFor $program).Count -eq 2) 'dua aturan yang memblokir program ini ada'

    Step 'Memasang layanan'
    $told = Invoke-Program '--data-dir', $data, 'install-service'
    Assert ($told.Code -eq 0) 'install-service berhasil'
    Assert (Test-Serving) 'layanan berjalan dan /health menjawab ok'

    Step 'Pengaturan layanan di Windows'
    $config = Invoke-Tool 'sc.exe' 'qc', $name
    $command = "`"$program`" run-service --data-dir `"$data`""
    Assert ($config.Contains($command)) "perintahnya memakai tanda kutip: $command"
    Assert ($config -match 'START_TYPE\s*:\s*2\s+AUTO_START\s+\(DELAYED\)') 'mulai sendiri, dengan jeda'
    Assert ($config -match 'SERVICE_START_NAME\s*:\s*NT AUTHORITY\\LocalService') 'akunnya LocalService'
    $failure = Invoke-Tool 'sc.exe' 'qfailure', $name
    Assert ($failure -match 'RESTART\s*--\s*Delay\s*=\s*5000') 'dimulai lagi 5 detik setelah gagal'
    Assert ($failure -match 'RESET_PERIOD[^:]*:\s*86400') 'hitungan gagal diulang setiap hari'
    $flag = Invoke-Tool 'sc.exe' 'qfailureflag', $name
    Assert ($flag -match 'FAILURE_ACTIONS_ON_NONCRASH_FAILURES\s*:\s*TRUE') 'juga kalau berhenti dengan galat'

    Step 'LocalService bisa menulis ke folder data'
    foreach ($file in 'data.db', 'kunci') {
        $owner = (Get-Acl -LiteralPath "$data\$file").GetOwner([Security.Principal.SecurityIdentifier])
        Assert ($owner.Value -eq $localService) "$file dibuat oleh LocalService"
    }

    Step 'Aturan firewall'
    $rules = @(Get-RuleFor $program)
    Assert ($rules.Count -eq 1) 'hanya ada satu aturan untuk program ini, yang memblokir sudah hilang'
    $rule = $rules[0]
    $rule | Out-Host
    Assert ($rule.DisplayName -eq $name) "namanya $name"
    Assert ("$($rule.Action)" -eq 'Allow' -and "$($rule.Direction)" -eq 'Inbound') 'mengizinkan yang masuk'
    Assert ("$($rule.Enabled)" -eq 'True') 'menyala'
    Assert ("$($rule.Profile)" -eq 'Any') 'untuk semua jenis jaringan'
    $ports = $rule | Get-NetFirewallPortFilter
    Assert ("$($ports.Protocol)" -eq 'TCP' -and "$($ports.LocalPort)" -eq "$port") "hanya port TCP $port"
    $addresses = @(($rule | Get-NetFirewallAddressFilter).RemoteAddress)
    Assert ("$addresses" -match '^LocalSubnet4?$') "hanya dari jaringan yang sama: $addresses"
    Assert (@(Get-NetFirewallRule -DisplayName $otherRule).Count -eq 1) 'aturan program lain tetap ada'

    Step 'Pemasangan kedua ditolak'
    $told = Invoke-Program '--data-dir', $data, 'install-service'
    Assert ($told.Code -ne 0) 'install-service gagal'
    Assert ($told.Said.Contains('Layanan sudah terpasang.')) 'sebabnya disebut'
    Assert (Test-Serving) 'layanan yang sudah ada tetap berjalan'

    Step 'Mengisi pengaturan awal, sebagai tanda di database'
    Assert ((Get-FirstPage) -eq "$url/setup") 'database masih kosong'
    $fields = [ordered]@{
        pondok_name = 'Pondok Uji'; address = ''; full_name = 'Admin Uji'; username = 'admin'
        password = 'rahasia-uji-1'; password_confirm = 'rahasia-uji-1'
        bank_name = ''; account_number = ''; account_holder = ''
    }
    $form = foreach ($field in $fields.GetEnumerator()) { '--form-string'; "$($field.Key)=$($field.Value)" }
    $answer = & curl.exe --silent --noproxy '*' --output NUL --write-out '%{http_code}' @form "$url/setup"
    Assert ("$answer" -eq '303') "pengaturan awal dijawab $answer"
    Assert ((Get-FirstPage) -eq "$url/login") 'pengaturan awal tersimpan'

    Step 'Menghentikan layanan'
    Stop-Installed
    Assert ((Get-State) -eq 'Stopped') 'layanan berhenti'
    $exit = (Get-CimInstance Win32_Service -Filter "Name='$name'").ExitCode
    Assert ($exit -eq 0) "berakhir tanpa galat (kode $exit)"
    Start-Sleep -Seconds 7
    Assert ((Get-State) -eq 'Stopped') 'tetap berhenti, juga setelah jeda mulai ulang'
    Assert (-not (Test-Health)) '/health tidak menjawab'

    Step 'Memulai layanan lagi'
    Start-Service $name
    Wait-Until 30 'layanan menjawab' { Test-Serving }

    Step 'Mematikan prosesnya dengan paksa'
    $before = Get-ServiceProcess
    Stop-Process -Id $before -Force
    Wait-Until 60 'layanan hidup lagi dengan proses lain' { Test-Serving $before }

    Step 'Layanan dimulai saat program yang dijalankan sendiri memakai folder data'
    Stop-Installed
    Start-Manually
    # Does not wait, unlike Start-Service: the service soon ends.
    & sc.exe start $name | Out-Host
    Wait-Until 60 'layanan mencoba lagi sedikitnya 3 kali, dan LocalService menulis layanan.log' {
        (Get-FailedStart) -ge 3
    }
    Assert (-not $script:manual.HasExited -and (Test-Health)) 'program yang dijalankan sendiri tidak terganggu'
    Stop-Manually
    Wait-Until 60 'layanan mengambil alih setelah program itu ditutup' { Test-Serving }

    Step 'Mencopot layanan yang sedang berjalan'
    Set-Content -LiteralPath "$data\uploads\penanda.txt" -Value 'jangan dihapus'
    $told = Invoke-Program 'uninstall-service'
    Assert ($told.Code -eq 0) 'uninstall-service berhasil'
    Assert ($null -eq (Get-Service $name -ErrorAction SilentlyContinue)) 'layanan hilang'
    Assert (-not (Test-Health)) 'program berhenti'
    Assert (@(Get-RuleFor $program).Count -eq 0) 'aturan firewall program ini hilang'
    Assert (@(Get-NetFirewallRule -DisplayName $otherRule).Count -eq 1) 'aturan program lain tetap ada'
    $told = Invoke-Program 'uninstall-service'
    Assert ($told.Code -ne 0 -and $told.Said.Contains('Layanan belum terpasang.')) 'pencopotan kedua ditolak'

    Step 'Data masih utuh'
    Assert ((Get-Content -LiteralPath "$data\uploads\penanda.txt") -eq 'jangan dihapus') 'isi uploads tetap'
    Assert ((Get-Item -LiteralPath "$data\data.db").Length -gt 0) 'data.db tetap ada'
    Start-Manually
    Assert ((Get-FirstPage) -eq "$url/login") 'pengaturan awal masih tersimpan'
    Stop-Manually
    $failed = $false
}
catch {
    Write-Host "`n$_"
    Write-Host $_.ScriptStackTrace
    Show-Diagnosis
}
finally {
    $ErrorActionPreference = 'SilentlyContinue'
    if ($script:manual) { Stop-Process -InputObject $script:manual -Force }
    if (Get-Service $name) { & $program uninstall-service | Out-Null }
    foreach ($rule in @(Get-RuleFor $program)) { Remove-NetFirewallRule -InputObject $rule }
    Remove-NetFirewallRule -DisplayName $otherRule
    Remove-Item -LiteralPath $base -Recurse -Force
}
if ($failed) {
    Write-Host "`nUji layanan Windows GAGAL."
    exit 1
}
Write-Host "`nUji layanan Windows lulus."
# Not that of the last program that was run.
exit 0

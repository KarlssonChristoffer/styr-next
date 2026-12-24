# Windows PowerShell 5.1, in its own process. Supply the directory with the three release executables.
# powershell.exe -NoProfile -File tools/measure-window.ps1 -Bin target/release > samples.csv
# Default: one short run. -Day repeats every five minutes for eight hours on the same window and database.
# Run on an unlocked desktop. UI Automation stays on for every phase and can add work to WebView2.
# Each cycle includes twenty idle readings before and after the two twelve-sample streams.
# Group by Time for client totals, then compare samples in time order. Day mode reuses sample numbers.
# CPU is percent of one logical core. Add private MiB across the shell and its WebView2 children, not working sets.
# -Baseline leaves the startup view untouched, without accessibility automation.
param([Parameter(Mandatory)][string]$Bin, [switch]$Day, [switch]$Baseline, [switch]$Compare)
# -Compare reopens the same thread without automation and inspects the window only after sampling.
if (($Baseline -and $Day) -or ($Compare -and ($Baseline -or $Day))) { throw 'Choose one mode' }
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$Bin = (Resolve-Path -LiteralPath $Bin).Path
foreach ($exe in 'styrd.exe','styr.exe','fake_claude.exe') {
    if (!(Test-Path -LiteralPath "$Bin\$exe" -PathType Leaf)) { throw "Missing $exe" }
}
$root = Join-Path ([IO.Path]::GetTempPath()) ("hub-styr-measure-" + [guid]::NewGuid())
$project = "$root\project"
$env:STYR_HOME = "$root\data"
$env:STYR_PORT = '0'
$env:STYR_CLAUDE = "$Bin\fake_claude.exe"
$env:STYR_DEV_ORIGIN = $null
$env:WEBVIEW2_USER_DATA_FOLDER = "$root\profile"
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = if (!$Baseline) { '--force-renderer-accessibility' }
$env:FAKE_PACE = '32'
$env:HOME = $env:USERPROFILE = $root
$env:LOCALAPPDATA = $env:APPDATA = "$root\appdata"
$clock = [Diagnostics.Stopwatch]::StartNew()
$deadline = if ($Day) { 28800 } else { 300 }

function Wait-UntilReady($condition) {
    $limit = $clock.Elapsed.TotalSeconds + 35
    while (!( & $condition )) {
        if ($clock.Elapsed.TotalSeconds -gt $limit) { throw "Timed out waiting for $condition" }
        Start-Sleep -Milliseconds 200
    }
}
function Invoke-ProbeApi($route, $data) {
    $options = @{ Uri = "http://127.0.0.1:$port/api/$route"; Headers = $auth; TimeoutSec = 5; MaximumRedirection = 0 }
    if ($null -ne $data) {
        $options.Method = 'POST'
        $options.ContentType = 'application/json; charset=utf-8'
        $options.Body = [Text.Encoding]::UTF8.GetBytes(($data | ConvertTo-Json -Compress))
    }
    Invoke-RestMethod @options
}
function Test-Resting {
    $threads = (Invoke-ProbeApi state).threads
    if ($threads | Where-Object state -eq failed) { throw 'A sample thread failed' }
    $threads.Count -eq 20 -and !($threads | Where-Object state -ne idle)
}
function Find-Control($pattern) {
    $tree = [Windows.Automation.TreeScope]::Descendants
    $controls = $window.FindAll($tree, [Windows.Automation.Condition]::TrueCondition)
    foreach ($control in $controls) {
        if ($control.Current.Name -like $pattern) { return $control }
    }
}
function Get-ChildrenOf($parent, $name) {
    Get-CimInstance Win32_Process -Filter "ParentProcessId=$parent AND Name='$name.exe'" -Property ProcessId |
        ForEach-Object { Get-Process -Id $_.ProcessId }
}
function Get-ProbeProcesses {
    $server
    $client
    $browser = @(Get-ChildrenOf $client.Id msedgewebview2)
    if (!$browser.Count) { throw 'No isolated WebView2 browser' }
    foreach ($proc in $browser) {
        $proc
        Get-ChildrenOf $proc.Id msedgewebview2
    }
    Get-ChildrenOf $server.Id fake_claude
}
function Measure-Phase($phase, $intervals, $ms) {
    $processes = @(Get-ProbeProcesses)
    if ($phase -in 'stream','search' -and !($processes | Where-Object ProcessName -eq fake_claude)) { throw 'Expected a sample agent' }
    if (!($processes | Where-Object ProcessName -eq msedgewebview2 | Select-Object -Skip 1)) { throw 'No renderer' }
    $prev = @{}
    for ($i=0; $i -le $intervals; $i++) {
        $time = $clock.Elapsed.TotalSeconds
        $total = 0
        foreach ($proc in $processes) {
            $proc.Refresh()
            if ($proc.HasExited) { throw "Process left during $phase" }
            $cpu = $proc.TotalProcessorTime.TotalSeconds
            $total += $proc.PrivateMemorySize64
            if ($i) {
                [pscustomobject]@{
                    Phase=$phase; Sample=$i; Time=[math]::Round($time,3); Name=$proc.ProcessName; Id=$proc.Id
                    CorePct=[math]::Round(100*($cpu-$prev[$proc.Id])/($time-$last),3)
                    PrivateMiB=[math]::Round($proc.PrivateMemorySize64/1MB,3)
                    WorkingMiB=[math]::Round($proc.WorkingSet64/1MB,3)
                }
            }
            $prev[$proc.Id] = $cpu
        }
        if ($total -gt 1GB -or $time -gt $deadline) { throw 'Probe budget reached' }
        $last=$time
        if ($i -lt $intervals) {
            if ($phase -eq 'search') { $field.SetValue(@('stycke','andra')[$i%2]) }
            Start-Sleep -Milliseconds $ms
        }
    }
}
function Start-ProbeServer {
    if (Test-Path "$env:STYR_HOME\port") { Remove-Item -LiteralPath "$env:STYR_HOME\port" }
    $script:server = Start-Process "$Bin\styrd.exe" -WorkingDirectory $root -WindowStyle Hidden -PassThru
    Wait-UntilReady { Test-Path "$env:STYR_HOME\port" }
    $script:port = [int](Get-Content "$env:STYR_HOME\port" -Raw)
    $script:auth = @{Authorization='Bearer '+(Get-Content "$env:STYR_HOME\token" -Raw).Trim()}
}
function Invoke-Measurement {
    Start-ProbeServer
    $null = Invoke-ProbeApi trust @{cwd=$project}
    foreach ($n in 1..20) {
        $id = (Invoke-ProbeApi threads @{cwd=$project; text="Sample $n"; uuid=[guid]::NewGuid().ToString()}).id
        Start-Sleep -Milliseconds 150
    }
    Wait-UntilReady { Test-Resting }
    # Retain twenty histories without twenty idle workers. Only the displayed thread needs a running agent.
    $null = Invoke-ProbeApi quit @{}
    if (!$server.WaitForExit(10000) -or $server.ExitCode -ne 0) { throw 'Seed server did not stop' }
    Start-ProbeServer
    $script:client = Start-Process "$Bin\styr.exe" -WorkingDirectory $root -WindowStyle Hidden -PassThru
    if ($Baseline) {
        Start-Sleep -Seconds 15
        if (!(Test-Resting) -or !(Test-Path $env:WEBVIEW2_USER_DATA_FOLDER)) { throw 'No isolated baseline' }
        Measure-Phase idle 35 1000
        return
    }
    Connect-SampleWindow
    $target = Find-Control 'Sample 20*'
    $target.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    Wait-UntilReady { Find-Control 'Message' }
    if ($Compare) {
        Start-Sleep -Seconds 10
        Measure-Phase automated 15 1000
        $browser = @(Get-ChildrenOf $client.Id msedgewebview2)
        $window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
        if (!$client.WaitForExit(8000)) { throw 'Window stayed open' }
        foreach ($process in $browser) {
            if (!$process.WaitForExit(8000)) { throw 'Browser stayed open' }
        }
        $script:window = $null
        $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $null
        $script:client = Start-Process "$Bin\styr.exe" -WorkingDirectory $root -WindowStyle Hidden -PassThru
        Start-Sleep -Seconds 10
        Measure-Phase reopened 15 1000
        Connect-SampleWindow
        if (!(Find-Control 'Message') -or !(Find-Control 'Sample 20') -or !(Test-Resting)) {
            throw 'Cannot confirm the same idle thread after restart'
        }
        return
    }
    Start-SampleCycles $id
}
function Connect-SampleWindow {
    # The process main handle can point to Tao's event window instead of the app.
    $pidFilter = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ProcessIdProperty,$client.Id)
    $classFilter = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ClassNameProperty,'StyrIsolatedWindow')
    $filter = [Windows.Automation.AndCondition]::new($pidFilter,$classFilter)
    Wait-UntilReady {
        $script:window = [Windows.Automation.AutomationElement]::RootElement.FindFirst([Windows.Automation.TreeScope]::Children,$filter)
        $null -ne $window
    }
    Wait-UntilReady { Find-Control 'Sample 20*' }
    if (!(Test-Path -LiteralPath $env:WEBVIEW2_USER_DATA_FOLDER)) { throw 'No isolated browser profile' }
}
function Start-SampleCycles($id) {
    $field = (Find-Control 'Search threads').GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern)
    $field.SetValue('missing-sample')
    Wait-UntilReady { Find-Control 'No matches' }
    $field.SetValue('')
    Wait-UntilReady { Find-Control 'Sample 19*' }
    Start-Sleep -Seconds 15
    do {
        $cycle = $clock.Elapsed.TotalSeconds
        if (!(Test-Resting)) { throw 'Unexpected activity' }
        Measure-Phase idle 20 1000
        foreach ($phase in 'stream','search') {
            $null = Invoke-ProbeApi "threads/$id/send" @{text="l$([char]229)ng"; uuid=[guid]::NewGuid().ToString()}
            Start-Sleep -Seconds 1
            $working = @((Invoke-ProbeApi state).threads | Where-Object state -eq working)
            if ($working.Count -ne 1 -or $working[0].id -ne $id) { throw 'Expected one active thread' }
            $before = (Invoke-ProbeApi "threads/$id").items[-1].text.Length
            Measure-Phase $phase 12 750
            $item = (Invoke-ProbeApi "threads/$id").items[-1]
            if ($item.done -or !$before -or $item.text.Length -le $before) { throw 'No continuous stream' }
            if ($phase -eq 'search') {
                if ($field.Current.Value -ne 'andra' -or (Find-Control 'Sample 19*') -or !(Find-Control 'Sample 20 *')) {
                    throw 'Search did not filter by the streamed answer'
                }
            }
            $field.SetValue('')
            Wait-UntilReady { Test-Resting }
        }
        Start-Sleep -Seconds 15
        if (!(Test-Resting)) { throw 'Unexpected activity after streaming' }
        Measure-Phase rest 20 1000
        if (!$Day -or $cycle+500 -gt $deadline) { break }
        while ($clock.Elapsed.TotalSeconds -lt $cycle+300) { Start-Sleep -Seconds 1 }
    } while ($true)
}
New-Item -ItemType Directory -Path $project,$env:LOCALAPPDATA | Out-Null
try {
    Invoke-Measurement | ConvertTo-Csv -NoTypeInformation
} finally {
    if ($client -and !$client.HasExited) {
        if ($window) {
            try { $window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close() } catch {}
        }
        if (!$client.WaitForExit(5000)) { $client.Kill(); $client.WaitForExit() }
    }
    if ($server -and !$server.HasExited) {
        try { $null = Invoke-ProbeApi quit @{} } catch {}
        if (!$server.WaitForExit(5000)) { $server.Kill(); $server.WaitForExit() }
    }
    Start-Sleep -Seconds 3
    if ((Resolve-Path -LiteralPath $root).Path -eq $root -and !(Get-Item -LiteralPath $root).LinkType) {
        for ($retry=0; $retry -lt 12; $retry++) {
            try { Remove-Item -LiteralPath $root -Recurse -Force; break }
            catch { if ($retry -eq 11) { throw }; Start-Sleep -Seconds 1 }
        }
    }
}

# CI, on a machine that is thrown away: install Hunt from its installer, start it, and uninstall it.
# WebView2 is made to look missing first, so the installer has to fetch it. Never run this on your own PC.
param([string]$Setup, [string]$Version)
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'Only on a CI machine: it changes the registry and installs programs' }
$script:bad = 0
function Check($what, $ok) { if ($ok) { "ok    $what" } else { "MISS  $what"; $script:bad = 1 } }
function Until($test, $seconds = 60) { foreach ($i in 1..($seconds * 2)) { if (& $test) { return $true }; Start-Sleep -Milliseconds 500 }; $false }
$dir = "$env:LOCALAPPDATA\Hunt"; $exe = "$dir\Hunt.exe"
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Hunt'
$toasts = 'HKCU:\Software\Classes\AppUserModelId\com.hunt.desktop'
$link = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Hunt.lnk"
$client = '\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
$keys = "HKLM:\SOFTWARE\WOW6432Node$client", "HKLM:\SOFTWARE$client", "HKCU:\Software$client"
function Runtime { $keys | ForEach-Object { (Get-ItemProperty $_ -ErrorAction SilentlyContinue).pv } | Where-Object { $_ } | Select-Object -First 1 }

"$(Split-Path -Leaf $Setup): $([math]::Round((Get-Item $Setup).Length / 1MB, 1)) MB, signature: $((Get-AuthenticodeSignature $Setup).Status)"
# Microsoft's WebView2 installer is packed in. Tauri's other way downloads it over plain HTTP, with NSISdl, and runs it unchecked
Check 'the script is told to pack it' ([bool](Select-String -Path src-tauri\target\release\nsis\x64\installer.nsi -Pattern '^!define INSTALLWEBVIEW2MODE "embedBootstrapper"'))
$inside = Join-Path $env:RUNNER_TEMP 'inside'
7z x $Setup "-o$inside" -y | Out-Null
$files = Get-ChildItem $inside -Recurse -File -Force
Check "nothing in it downloads: plugins $(($files | Where-Object DirectoryName -like '*PLUGINSDIR*' | ForEach-Object Name) -join ' ')" ($files -and -not ($files | Where-Object Name -like 'NSISdl*'))
$packed = @($files | Where-Object Name -eq 'MicrosoftEdgeWebview2Setup.exe')
$sign = $packed | Get-AuthenticodeSignature
Check "$($packed.Count) $($packed.Name): $($sign.Status), $($sign.SignerCertificate.Subject)" ($packed.Count -eq 1 -and $sign.Status -eq 'Valid' -and $sign.SignerCertificate.Subject -like '*O=Microsoft Corporation,*')
"WebView2 $(Runtime)"
foreach ($k in $keys) { if (Test-Path $k) { Remove-ItemProperty $k pv -ErrorAction SilentlyContinue } }
Check 'WebView2 looks missing' (-not (Runtime))
$p = Start-Process $Setup '/S' -PassThru -Wait
Check "the installer ends with $($p.ExitCode)" ($p.ExitCode -eq 0)
Check "it fetched WebView2 $(Runtime)" ([bool](Runtime))
Check 'the program and its pages are there' ((Test-Path $exe) -and (Test-Path "$dir\public\index.html") -and (Test-Path "$dir\views") -and (Test-Path "$dir\build.json"))
Check "Installed apps lists $((Get-ItemProperty $entry).DisplayVersion)" ((Get-ItemProperty $entry).DisplayVersion -eq $Version)
Check 'the Start menu has it' (Test-Path $link)
# every file the two configurations bundle, and nothing else
$bundled = (Get-Content src-tauri\tauri.conf.json -Raw | ConvertFrom-Json).bundle.resources
$out = @((Get-Content src-tauri\tauri.windows.conf.json -Raw | ConvertFrom-Json).bundle.resources.PSObject.Properties | Where-Object { $null -eq $_.Value } | ForEach-Object Name)
$expected = @($bundled.PSObject.Properties | Where-Object { $_.Name -notin $out } | ForEach-Object {
  $from = (Resolve-Path "src-tauri\$($_.Name)").Path.TrimEnd('\'); $to = $_.Value.TrimEnd('/').Replace('/', '\')
  if (Test-Path $from -PathType Container) { Get-ChildItem $from -Recurse -File -Force | ForEach-Object { $to + $_.FullName.Substring($from.Length) } } else { $to }
}) + 'Hunt.exe', 'uninstall.exe'
$installed = @(Get-ChildItem $dir -Recurse -File -Force | ForEach-Object { $_.FullName.Substring($dir.Length + 1) })
$installed | Group-Object { if ($_ -like '*\*') { Split-Path $_ } else { '.' } } | ForEach-Object { "  $($_.Name): $(($_.Group | Split-Path -Leaf) -join ' ')" }
"left out on Windows: $($out -join ' ')"
$differ = @(Compare-Object $expected $installed | ForEach-Object { "$($_.InputObject) $(if ($_.SideIndicator -eq '<=') { 'is missing' } else { 'is extra' })" })
Check "$($installed.Count) files, as the configuration says $($differ -join ', ')" ($differ.Count -eq 0)

# a PC without WebView2: say so, don't open an empty window
$data = Join-Path $env:RUNNER_TEMP 'hunt installed'
New-Item -ItemType Directory $data, "$data\none" | Out-Null
'{"onboarded":true}' | Set-Content "$data\hunt-settings.json"
$env:HUNT_DATA = $data; $env:HUNT_PORT = '4605'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = "$data\none"
$p = Start-Process $exe -PassThru
$words = { [Windows.Automation.AutomationElement]::RootElement.FindAll('Children', (New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $p.Id))) |
  ForEach-Object { $_.FindAll('Descendants', [Windows.Automation.Condition]::TrueCondition) } | ForEach-Object { $_.Current.Name } | Where-Object { $_ -like '*WebView2*' } }
Check "without WebView2 it says: $(if (Until $words) { & $words })" ([bool](& $words))
$p.Refresh(); [void]$p.CloseMainWindow()
Check 'and ends' (Until { $p.HasExited })
Remove-Item Env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER

# from here on Hunt keeps its data where it does by itself. The installers are told of another folder, which is never theirs to touch
$own = "$env:APPDATA\Hunt"; $web = "$env:LOCALAPPDATA\com.hunt.desktop"
if (Test-Path $own) { throw "$own is already there" }
function Start-Hunt {
  Remove-Item Env:HUNT_DATA
  $script:p = Start-Process $exe -PassThru -RedirectStandardOutput "$data\out.txt"
  Check 'the page in its window connects' (Until { (Get-Content "$data\out.txt" -Raw) -match 'the page is connected' })
  $env:HUNT_DATA = $data
}
# to the tray, where nothing but its icon shows that it runs
function Hide-Hunt {
  Start-Sleep 3
  [void](Get-Process -Id $p.Id).CloseMainWindow()
  Check 'its window closes and Hunt runs on' ((Until { (Get-Process -Id $p.Id).MainWindowTitle -ne 'Hunt' }) -and -not $p.HasExited)
}
Start-Hunt
'mine' | Set-Content "$own\mine.txt"
function Check-Kept { Check 'the data stays' ((Test-Path "$own\mine.txt") -and (Test-Path $web) -and (Test-Path "$data\hunt-settings.json")) }
Check "it answers and is named Hunt" ((Invoke-RestMethod 'http://127.0.0.1:4605/api/ping').ok -and (Get-Process -Id $p.Id).MainWindowTitle -eq 'Hunt')
Check 'no console window' (-not (Get-CimInstance Win32_Process -Filter "Name='conhost.exe' AND ParentProcessId=$($p.Id)"))
Check 'its notifications have a name' ((Get-ItemProperty $toasts).DisplayName -eq 'Hunt')

# an update while it runs: the program is in use until Hunt ends
Hide-Hunt
'old' | Set-Content "$dir\public\index.html"
$u = Start-Process $Setup '/S' -PassThru -Wait
Check "installing over it ends with $($u.ExitCode)" ($u.ExitCode -eq 0)
Check 'Hunt was ended first' ($p.HasExited)
Check 'its files are new' ((Get-Item "$dir\public\index.html").Length -gt 1000)
Check-Kept
Start-Hunt

# uninstalled while it runs. The uninstaller goes on in a copy of itself, so wait for the folder
function Check-Gone {
  Check 'uninstalling removes the folder' (Until { -not (Test-Path $dir) })
  if (Test-Path $dir) { Get-ChildItem $dir -Recurse | Select-Object -First 20 FullName }
  Check 'and ends Hunt' ($p.HasExited)
  Check 'and leaves nothing listed' (Until { -not (Test-Path $entry) -and -not (Test-Path $link) -and -not (Test-Path $toasts) } 10)
}
Hide-Hunt
Start-Process "$dir\uninstall.exe" '/S' -Wait
Check-Gone
Check-Kept

# the uninstaller's own page. The Close in a window's title bar works before the end, and isn't of the class Button
function Click($window, $name, $type, $pattern) {
  $all = [Windows.Automation.Condition]::TrueCondition
  $find = { [Windows.Automation.AutomationElement]::RootElement.FindAll('Children', $all) | Where-Object { $_.Current.Name -like $window } |
    ForEach-Object { $_.FindAll('Descendants', $all) } | Where-Object { $_.Current.Name -match $name -and $_.Current.ControlType -eq [Windows.Automation.ControlType]::$type -and $_.Current.IsEnabled -and ($type -ne 'Button' -or $_.Current.ClassName -eq 'Button') } | Select-Object -First 1 }
  # a window that closes while it is searched isn't the one
  [void](Until { $script:hit = try { & $find } catch [Windows.Automation.ElementNotAvailableException] { $null }; $script:hit })
  Check "'$name' is there" ([bool]$script:hit)
  if (-not $script:hit -or $type -eq 'Text') { return }
  $o = $script:hit.GetCurrentPattern($pattern)
  if ($type -eq 'CheckBox') { Check 'and not ticked' ($o.Current.ToggleState -eq 'Off'); $o.Toggle() } elseif ($type -eq 'Button') { $o.Invoke() }
}
$push = [Windows.Automation.InvokePattern]::Pattern
# the uninstaller runs from a copy of itself in a folder like ~nsu.tmp
function Check-Ended { Check 'it ends' (Until { -not (Get-Process | Where-Object Path -like '*\~ns*') }) }

'uninstalling as an update does, with the box ticked'
Start-Process $Setup '/S' -Wait
Start-Process "$dir\uninstall.exe" '/UPDATE'
Click '*Hunt*' 'application data' CheckBox ([Windows.Automation.TogglePattern]::Pattern)
Click '*Hunt*' '^&?Uninstall$' Button $push
Check-Ended
Check 'the program is gone' (-not (Test-Path $dir))
Check-Kept

foreach ($round in 'keep the data', 'delete it', 'delete it with a file in use', 'delete it when its folder is a link') {
  "uninstalling by hand, $round"
  # what a link leads to is someone else's
  $kept = "$data\$round"
  New-Item -ItemType Directory $kept | Out-Null
  'yours' | Set-Content "$kept\file.txt"
  if ($round -like '*link') {
    New-Item -ItemType Junction $own -Target $kept | Out-Null
    New-Item -ItemType Directory "$data\web" | Out-Null
    New-Item -ItemType Junction $web -Target "$data\web" | Out-Null
  }
  Start-Process $Setup '/S' -Wait
  Start-Hunt
  if ($round -notlike '*link') {
    New-Item -ItemType Directory "$own\deep $round" | Out-Null
    New-Item -ItemType Junction "$web\junction $round" -Target $kept | Out-Null
    New-Item -ItemType Junction "$own\deep $round\junction" -Target $kept | Out-Null
    New-Item -ItemType SymbolicLink "$own\deep $round\folder" -Target $kept | Out-Null
    New-Item -ItemType SymbolicLink "$own\deep $round\file" -Target "$kept\file.txt" | Out-Null
  }
  Hide-Hunt
  $held = if ($round -like '*in use') { [IO.File]::Open("$own\held.txt", 'Create', 'Write', 'None') }
  Start-Process "$dir\uninstall.exe"
  if ($round -ne 'keep the data') { Click '*Hunt*' 'application data' CheckBox ([Windows.Automation.TogglePattern]::Pattern) }
  Click '*Hunt*' '^&?Uninstall$' Button $push
  Click '*Hunt*' 'is running' Text
  Click '*Hunt*' '^&?OK$' Button $push
  if ($round -like '*in use') { Click '*Hunt*' "couldn't be deleted.*\\Hunt$" Text; Click '*Hunt*' '^&?OK$' Button $push }
  if ($round -like '*link') { foreach ($f in 'Roaming\\Hunt', 'Local\\com\.hunt\.desktop') { Click '*Hunt*' "$f was a link" Text; Click '*Hunt*' '^&?OK$' Button $push } }
  Check-Gone
  Click '*Hunt*' '^&?(Close|Finish)$' Button $push
  if ($round -ne 'keep the data') { Check "its registry key goes too" (-not (Get-ChildItem HKCU:\Software -Recurse -Depth 1 -ErrorAction SilentlyContinue | Where-Object { $_.PSChildName -eq 'Hunt' })) }
  if ($round -eq 'keep the data') { Check-Kept }
  elseif ($held) {
    $held.Close()
    Check "only what is in use is left: $(Get-ChildItem $own -Recurse -Force -Name)" ("$(Get-ChildItem $own -Recurse -Force -Name)" -eq 'held.txt')
    Remove-Item $own -Recurse
  } else { Check "the data goes when you ask $($own, $web | Where-Object { Test-Path $_ } | Get-ChildItem -Recurse -Force | Select-Object -First 5 | ForEach-Object FullName)" (-not (Test-Path $own) -and -not (Test-Path $web)) }
  Check 'another folder in HUNT_DATA stays' (Test-Path "$data\hunt-settings.json")
  Check 'what a link leads to stays' ((Get-Content "$kept\file.txt" -ErrorAction SilentlyContinue) -eq 'yours' -and ($round -notlike '*link' -or (Get-ChildItem "$data\web")))
}

# another account, without administrator rights, whose name has a space and letters outside Latin (this file is read as ANSI)
$name = "Zo$([char]0xEB) $([char]0x422)$([char]0x435) $([char]0x540D)"
$word = ConvertTo-SecureString "Aa1!$([guid]::NewGuid())" -AsPlainText -Force
New-LocalUser $name -Password $word | Out-Null
Add-LocalGroupMember -SID S-1-5-32-545 -Member $name
$theirs = "C:\Users\$name\AppData"
# not Start-Process, which gives it this account's variables
function As-Them($file, $arguments) {
  $i = New-Object Diagnostics.ProcessStartInfo $file, $arguments
  $i.UserName = $name; $i.Password = $word; $i.Domain = $env:COMPUTERNAME; $i.LoadUserProfile = $true; $i.UseShellExecute = $false; $i.WorkingDirectory = 'C:\Windows'
  [Diagnostics.Process]::Start($i)
}
$copy = "$env:PUBLIC\hunt-setup.exe"; $said = "$env:PUBLIC\Documents\hunt-out.txt"
Copy-Item $Setup $copy
function Install-Theirs {
  $s = As-Them $copy '/S'; $s.WaitForExit()
  Check "installed for '$name', ends with $($s.ExitCode)" ($s.ExitCode -eq 0 -and (Test-Path "$theirs\Local\Hunt\Hunt.exe"))
}

'their uninstaller run by this account, which has a Hunt and data of its own'
Start-Process $Setup '/S' -Wait
Start-Hunt
'mine' | Set-Content "$own\mine.txt"
Stop-Process -Id $p.Id; $p.WaitForExit()
Install-Theirs
Start-Process "$theirs\Local\Hunt\uninstall.exe"
Click '*Hunt*' 'application data' CheckBox ([Windows.Automation.TogglePattern]::Pattern)
Click '*Hunt*' '^&?Uninstall$' Button $push
Click '*Hunt*' 'another Windows account' Text
Click '*Hunt*' '^&?OK$' Button $push
Check-Ended
Check 'their program stays, and so does this one in Installed apps' ((Test-Path "$theirs\Local\Hunt\Hunt.exe") -and (Test-Path "$dir\Hunt.exe") -and (Get-ItemProperty $entry).InstallLocation -eq "`"$dir`"")
Check-Kept

"uninstalling by hand as '$name', delete it"
[void](As-Them "$env:SystemRoot\System32\cmd.exe" "/d /c `"`"$theirs\Local\Hunt\Hunt.exe`" > `"$said`" 2>&1`"")
Check 'the page in its window connects' (Until { (Get-Content $said -Raw -ErrorAction SilentlyContinue) -match 'the page is connected' })
Check 'its data is in their profile' ((Test-Path "$theirs\Roaming\Hunt") -and (Test-Path "$theirs\Local\com.hunt.desktop"))
[void](As-Them "$theirs\Local\Hunt\uninstall.exe" '')
Click '*Hunt*' 'application data' CheckBox ([Windows.Automation.TogglePattern]::Pattern)
Click '*Hunt*' '^&?Uninstall$' Button $push
Click '*Hunt*' 'is running' Text
Click '*Hunt*' '^&?OK$' Button $push
Click '*Hunt*' '^&?(Close|Finish)$' Button $push
$left = @("$theirs\Local\Hunt", "$theirs\Roaming\Hunt", "$theirs\Local\com.hunt.desktop" | Where-Object { Test-Path $_ })
Check "the program and the data are gone $left" (-not $left)
Check-Kept
exit $script:bad

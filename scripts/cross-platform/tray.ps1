# What window.sh checks on Windows once the page is connected: closing to the tray, the notification
# about it, coming back, a second start, and quitting from the icon's menu. Shell messages stand in for the mouse.
param([int]$Port)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Win {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr w, uint msg, IntPtr wp, IntPtr lp);
}
'@
$script:bad = 0
function Check($what, $ok) { if ($ok) { "ok    $what" } else { "MISS  $what"; $script:bad = 1 } }
function Until($test) { foreach ($i in 1..60) { if (& $test) { return $true }; Start-Sleep -Milliseconds 500 }; $false }
$hunt = Get-Process hunt
$id = $hunt.Id
function Window { (Get-Process -Id $id).MainWindowTitle -eq 'Hunt' }
function Views { @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe' AND ParentProcessId=$id").Count }
function Answers { try { (Invoke-RestMethod "http://127.0.0.1:$Port/api/ping").ok } catch { $false } }

Check 'the window is open, with a web view' ((Until { Window }) -and (Views) -gt 0)
# the icon's own window; Windows says where the icon is before its click counts, so an answer means it's there
$icon = [IntPtr]::Zero
do { $icon = [Win]::FindWindowEx([IntPtr]::Zero, $icon, 'tray_icon_app', $null); $owner = 0; [void][Win]::GetWindowThreadProcessId($icon, [ref]$owner) } until ($owner -eq $id -or $icon -eq [IntPtr]::Zero)
Check 'the icon has a window' ($icon -ne [IntPtr]::Zero)

[void](Get-Process -Id $id).CloseMainWindow()
Check 'closing it takes the window away' (Until { -not (Window) })
Check 'and its web view' (Until { (Views) -eq 0 })
Start-Sleep 2
Check 'Hunt still runs and answers' ((Get-Process -Id $id -ErrorAction SilentlyContinue) -and (Answers))
[void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
$said = @([Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory('com.hunt.desktop'))
Check "one notification: $($said | ForEach-Object { $_.Content.InnerText })" ($said.Count -eq 1 -and $said[0].Content.InnerText -like 'Hunt is still running*')

[void][Win]::PostMessage($icon, 6002, [IntPtr]::Zero, [IntPtr]0x202) # the left button
Check 'a click on the icon brings it back' ((Until { Window }) -and (Until { (Views) -gt 0 }))
Start-Sleep 5
[void](Get-Process -Id $id).CloseMainWindow()
Check 'closing it again' (Until { -not (Window) })
Check 'says nothing the second time' (@([Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory('com.hunt.desktop')).Count -eq 1)

$second = Start-Process $hunt.Path -PassThru
Check 'starting Hunt again ends the second copy' ($second.WaitForExit(30000))
Check 'and brings the first one back' ((Until { Window }) -and @(Get-Process hunt).Count -eq 1)
Start-Sleep 5
[void](Get-Process -Id $id).CloseMainWindow()
[void](Until { -not (Window) })

[void][Win]::PostMessage($icon, 6002, [IntPtr]::Zero, [IntPtr]0x205) # the right button
$name = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::NameProperty, 'Quit Hunt')
$item = $null
[void](Until { $script:item = [Windows.Automation.AutomationElement]::RootElement.FindFirst('Descendants', $name); $script:item })
Check 'its menu has Quit Hunt' ($null -ne $script:item)
if ($script:item) { $script:item.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke() }
Check 'which quits' (Until { $hunt.HasExited })
exit $script:bad

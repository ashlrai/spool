param([Parameter(Mandatory = $true)][int]$ShopProcessId)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

$process = Get-Process -Id $ShopProcessId
$clock = [System.Diagnostics.Stopwatch]::StartNew()
$shop = $null
do {
    $process.Refresh()
    if ($process.HasExited) { throw 'Shop exited before publishing a window.' }
    if ($process.MainWindowHandle -ne [IntPtr]::Zero) {
        $candidate = [Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
        if ($candidate.Current.ProcessId -eq $ShopProcessId -and $candidate.Current.Name -eq 'Shop') {
            $shop = $candidate
            break
        }
    }
    Start-Sleep -Milliseconds 50
} while ($clock.Elapsed.TotalSeconds -lt 10)
if ($null -eq $shop) { throw 'Shop did not publish a UI Automation window.' }

function Find-Control([string]$name, [Windows.Automation.ControlType]$type) {
    $byName = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::NameProperty, $name)
    $byType = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::ControlTypeProperty, $type)
    $condition = [Windows.Automation.AndCondition]::new($byName, $byType)
    $shop.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
}

function Assert-Control([string]$name, [Windows.Automation.ControlType]$type) {
    $control = Find-Control $name $type
    if ($null -eq $control) { throw "Shop does not expose '$name' as $($type.ProgrammaticName)." }
}

Assert-Control 'Name' ([Windows.Automation.ControlType]::Edit)
Assert-Control 'Size' ([Windows.Automation.ControlType]::ComboBox)
Assert-Control 'Items' ([Windows.Automation.ControlType]::List)
Assert-Control 'Add order' ([Windows.Automation.ControlType]::Button)
Assert-Control 'Show details' ([Windows.Automation.ControlType]::Button)

$text = [Windows.Automation.ControlType]::Text
$load = Find-Control 'Load preview' ([Windows.Automation.ControlType]::Button)
if ($null -eq $load) { throw 'Shop does not expose the Load preview button.' }
Assert-Control 'No order' $text
if ($null -ne (Find-Control 'Preview ready' $text)) {
    throw 'Shop preview was ready before it was requested.'
}
$invoke = $load.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern)
$invoke.Invoke()

$clock.Restart()
do {
    $preview = Find-Control 'Preview ready' $text
    if ($null -ne $preview) { break }
    Start-Sleep -Milliseconds 50
} while ($clock.Elapsed.TotalSeconds -lt 5)
if ($null -eq $preview) { throw 'Shop preview did not become ready after UI Automation invoked it.' }
Assert-Control 'No order' $text
'Windows Shop UI Automation: OK'

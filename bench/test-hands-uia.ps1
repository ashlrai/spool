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

function Find-Control([string]$name, [Windows.Automation.ControlType]$type,
                      [Windows.Automation.AutomationElement]$window = $shop) {
    $byName = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::NameProperty, $name)
    $byType = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::ControlTypeProperty, $type)
    $condition = [Windows.Automation.AndCondition]::new($byName, $byType)
    $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
}

function Assert-Control([string]$name, [Windows.Automation.ControlType]$type) {
    $control = Find-Control $name $type
    if ($null -eq $control) { throw "Shop does not expose '$name' as $($type.ProgrammaticName)." }
}

Assert-Control 'Size' ([Windows.Automation.ControlType]::ComboBox)
Assert-Control 'Items' ([Windows.Automation.ControlType]::List)
Assert-Control 'Add order' ([Windows.Automation.ControlType]::Button)
Assert-Control 'Show details' ([Windows.Automation.ControlType]::Button)

$nameEntry = Find-Control 'Name' ([Windows.Automation.ControlType]::Edit)
if ($null -eq $nameEntry) { throw 'Shop does not expose the Name edit field.' }
$value = $nameEntry.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern)
if ($value.Current.Value -cne '') { throw 'Name did not start empty.' }
$unicodeName = 'Caf' + [char]0x00E9 + ' ' + [char]0x8336
foreach ($expectedName in $unicodeName, 'Sample', '') {
    $value.SetValue($expectedName)
    if (-not [string]::Equals($value.Current.Value, $expectedName, [StringComparison]::Ordinal)) {
        throw "Name did not read back as '$expectedName'."
    }
}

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

$element = [Windows.Automation.AutomationElement]
$byProcess = [Windows.Automation.PropertyCondition]::new($element::ProcessIdProperty, $ShopProcessId)
$byWindow = [Windows.Automation.PropertyCondition]::new(
    $element::ControlTypeProperty, [Windows.Automation.ControlType]::Window)

function Find-ShopWindow([string]$title) {
    $byTitle = [Windows.Automation.PropertyCondition]::new($element::NameProperty, $title)
    $condition = [Windows.Automation.AndCondition]::new($byTitle, $byProcess, $byWindow)
    $window = $element::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, $condition)
    if ($null -eq $window) {
        $window = $shop.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
    }
    $window
}

function Invoke-ShopButton([string]$name, [Windows.Automation.AutomationElement]$window = $shop) {
    $button = Find-Control $name ([Windows.Automation.ControlType]::Button) $window
    if ($null -eq $button) { throw "Shop does not expose the '$name' button." }
    $pattern = $button.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern)
    $pattern.Invoke()
}

if ($null -ne (Find-ShopWindow 'Order details')) { throw 'Order details was open before it was requested.' }
Invoke-ShopButton 'Show details'
$clock.Restart()
do {
    $details = Find-ShopWindow 'Order details'
    if ($null -ne $details) { break }
    Start-Sleep -Milliseconds 50
} while ($clock.Elapsed.TotalSeconds -lt 5)
if ($null -eq $details) { throw 'Shop did not publish its Order details window.' }

if ($null -eq (Find-Control 'No order' $text $details)) { throw 'Order details did not start empty.' }
$byId = [Windows.Automation.PropertyCondition]::new($element::AutomationIdProperty, 'Status')
$status = $shop.FindFirst([Windows.Automation.TreeScope]::Descendants, $byId)
if ($null -eq $status -or $status.Current.Name -ne 'No order') { throw 'Shop did not start empty.' }
Invoke-ShopButton 'Add order'
$clock.Restart()
do {
    $updated = $status.Current.Name -eq 'Enter a name' -and
        $null -ne (Find-Control 'Enter a name' $text $details)
    if ($updated) { break }
    Start-Sleep -Milliseconds 50
} while ($clock.Elapsed.TotalSeconds -lt 5)
if (-not $updated) { throw 'Shop and Order details did not both show the missing-name status.' }

$title = 'Confirm order'
if ($null -ne (Find-ShopWindow $title)) { throw 'An empty order opened the confirmation dialog.' }
$value.SetValue('Sample')
$order = 'Small for Sample'

foreach ($choice in 'Cancel', 'Confirm') {
    Invoke-ShopButton 'Add order'
    $clock.Restart()
    do {
        $dialog = Find-ShopWindow $title
        if ($null -ne $dialog) { break }
        Start-Sleep -Milliseconds 50
    } while ($clock.Elapsed.TotalSeconds -lt 5)
    if ($null -eq $dialog) { throw 'Shop did not open the confirmation dialog.' }
    if ($null -eq (Find-Control $order $text $dialog)) { throw "The dialog did not show '$order'." }

    Invoke-ShopButton $choice $dialog
    $clock.Restart()
    do {
        $closed = $null -eq (Find-ShopWindow $title)
        if ($closed) { break }
        Start-Sleep -Milliseconds 50
    } while ($clock.Elapsed.TotalSeconds -lt 5)
    if (-not $closed) { throw "$choice did not close the confirmation dialog." }
    $expected = if ($choice -eq 'Cancel') { 'Enter a name' } else { $order }
    if ($status.Current.Name -ne $expected) { throw "Shop did not show '$expected' after $choice." }
}

if ($null -eq (Find-Control $order $text $details)) { throw "Order details did not show '$order' before reset." }
$menuItem = [Windows.Automation.ControlType]::MenuItem
$orderMenu = Find-Control 'Order' $menuItem
if ($null -eq $orderMenu) { throw 'Shop does not expose the Order menu.' }
$expand = $orderMenu.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern)
$expand.Expand()

$clock.Restart()
do {
    $reset = Find-Control 'Reset summary' $menuItem $orderMenu
    if ($null -ne $reset) { break }
    Start-Sleep -Milliseconds 50
} while ($clock.Elapsed.TotalSeconds -lt 5)
if ($null -eq $reset) { throw 'The Order menu did not expose Reset summary.' }
$invoke = $reset.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern)
$invoke.Invoke()

$clock.Restart()
do {
    $updated = $status.Current.Name -eq 'No order' -and
        $null -ne (Find-Control 'No order' $text $details)
    if ($updated) { break }
    Start-Sleep -Milliseconds 50
} while ($clock.Elapsed.TotalSeconds -lt 5)
if (-not $updated) { throw 'Reset summary did not clear the order in both windows.' }

$items = Find-Control 'Items' ([Windows.Automation.ControlType]::List)
$container = $items.GetCurrentPattern([Windows.Automation.ItemContainerPattern]::Pattern)
$row = $container.FindItemByProperty($null, $element::NameProperty, 'Item 60')
if ($null -eq $row) { throw 'Shop did not expose Item 60 through its list.' }
$virtualized = $null
if ($row.TryGetCurrentPattern([Windows.Automation.VirtualizedItemPattern]::Pattern, [ref]$virtualized)) {
    $virtualized.Realize()
}
$scroll = $row.GetCurrentPattern([Windows.Automation.ScrollItemPattern]::Pattern)
$scroll.ScrollIntoView()
$selection = $row.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern)
if ($selection.Current.IsSelected) { throw 'Item 60 was selected before the list action.' }
$selection.Select()

$clock.Restart()
do {
    $updated = $selection.Current.IsSelected -and $status.Current.Name -eq 'Selected Item 60'
    if ($updated) { break }
    Start-Sleep -Milliseconds 50
} while ($clock.Elapsed.TotalSeconds -lt 5)
if (-not $updated) { throw 'Shop did not select Item 60 and report it in the summary.' }

$size = Find-Control 'Size' ([Windows.Automation.ControlType]::ComboBox)
if ($null -eq $size) { throw 'Shop does not expose the Size combo box.' }
$sizes = $size.GetCurrentPattern([Windows.Automation.SelectionPattern]::Pattern)
$selectedSize = $sizes.Current.GetSelection()
if ($selectedSize.Count -ne 1 -or $selectedSize[0].Current.Name -ne 'Small') {
    throw 'Size did not start with Small selected.'
}
$popup = $size.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern)
$popup.Expand()

$clock.Restart()
do {
    $large = Find-Control 'Large' ([Windows.Automation.ControlType]::ListItem) $size
    if ($null -ne $large -and -not $large.Current.IsOffscreen) { break }
    Start-Sleep -Milliseconds 50
} while ($clock.Elapsed.TotalSeconds -lt 5)
if ($null -eq $large -or $large.Current.IsOffscreen) { throw 'The Size popup did not show Large.' }
$largeSelection = $large.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern)
$largeSelection.Select()

$clock.Restart()
do {
    $selectedSize = $sizes.Current.GetSelection()
    $updated = $selectedSize.Count -eq 1 -and $selectedSize[0].Current.Name -eq 'Large'
    if ($updated) { break }
    Start-Sleep -Milliseconds 50
} while ($clock.Elapsed.TotalSeconds -lt 5)
if (-not $updated) { throw 'Size did not switch to Large.' }
$popup.Collapse()

'Windows Shop UI Automation: OK'

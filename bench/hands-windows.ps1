param([switch]$SelfTest)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationFramework

$reader = [System.Xml.XmlReader]::Create((Join-Path $PSScriptRoot 'hands-windows.xaml'))
try {
    $shop = [Windows.Markup.XamlReader]::Load($reader)
} finally {
    $reader.Close()
}
$name = $shop.FindName('NameEntry')
$size = $shop.FindName('SizeEntry')
$status = $shop.FindName('Status')
$items = $shop.FindName('Items')
$add = $shop.FindName('AddOrder')
$details = $shop.FindName('ShowDetails')
$reset = $shop.FindName('ResetSummary')
$load = $shop.FindName('LoadPreview')
$preview = $shop.FindName('Preview')
$previewTimer = [Windows.Threading.DispatcherTimer]::new()
$previewTimer.Interval = [TimeSpan]::FromSeconds(2)
$dragSource = $shop.FindName('DragSource')
$dropTarget = $shop.FindName('DropTarget')
$state = @{ DetailWindow = $null; DetailText = $null; DragStart = $null; Dragging = $false }
$dragFormat = 'Spool.Shop.SampleOrder'

function New-Text([string]$text) {
    $label = [Windows.Controls.TextBlock]::new()
    $label.Text = $text
    $label
}

function Set-ShopStatus([string]$text) {
    $status.Text = $text
    if ($null -ne $state.DetailText) { $state.DetailText.Text = $text }
}

function Test-SampleOrderDrag($data) {
    $state.Dragging -and $data.GetDataPresent($dragFormat, $false) -and
        $data.GetData($dragFormat, $false) -ceq 'sample-order'
}

function Receive-SampleOrder($data) {
    if (-not (Test-SampleOrderDrag $data)) { return [Windows.DragDropEffects]::None }
    Set-ShopStatus 'Sample order dropped'
    [Windows.DragDropEffects]::Copy
}

function Get-Order {
    $customer = $name.Text.Trim()
    if (-not $customer) {
        Set-ShopStatus 'Enter a name'
        return
    }
    "$($size.SelectedItem.Content) for $customer"
}

function New-Confirmation([string]$order) {
    $dialog = [Windows.Window]::new()
    $dialog.Title = 'Confirm order'
    $dialog.SizeToContent = 'WidthAndHeight'
    $dialog.WindowStartupLocation = 'CenterOwner'
    $panel = [Windows.Controls.StackPanel]::new()
    $panel.Margin = [Windows.Thickness]::new(12)
    $dialog.Content = $panel
    $panel.Children.Add((New-Text $order)) > $null
    $confirm = [Windows.Controls.Button]::new()
    $confirm.Content = 'Confirm'
    $confirm.IsDefault = $true
    $confirm.Tag = $order
    $confirm.Add_Click({
        param($sender, $eventArgs)
        Set-ShopStatus $sender.Tag
        [Windows.Window]::GetWindow($sender).Close()
    })
    $panel.Children.Add($confirm) > $null
    $cancel = [Windows.Controls.Button]::new()
    $cancel.Content = 'Cancel'
    $cancel.IsCancel = $true
    $cancel.Add_Click({
        param($sender, $eventArgs)
        [Windows.Window]::GetWindow($sender).Close()
    })
    $panel.Children.Add($cancel) > $null
    $dialog
}

function Show-Details {
    if ($null -ne $state.DetailWindow) {
        $state.DetailWindow.Activate() > $null
        return
    }
    $window = [Windows.Window]::new()
    $window.Title = 'Order details'
    $window.Width = 220
    $window.Height = 100
    if ($shop.IsVisible) { $window.Owner = $shop }
    $state.DetailText = New-Text $status.Text
    $state.DetailWindow = $window
    $window.Content = $state.DetailText
    $window.Add_Closed({
        $state.DetailWindow = $null
        $state.DetailText = $null
    })
    if (-not $SelfTest) { $window.Show() }
}

foreach ($number in 1..60) { $items.Items.Add("Item $number") > $null }
$items.Add_SelectionChanged({
    if ($items.SelectedIndex -ge 0) { Set-ShopStatus "Selected $($items.SelectedItem)" }
})
$add.Add_Click({
    $order = Get-Order
    if ($order) {
        $dialog = New-Confirmation $order
        $dialog.Owner = $shop
        $dialog.ShowDialog() > $null
    }
})
$details.Add_Click({ Show-Details })
$reset.Add_Click({ Set-ShopStatus 'No order' })
$load.Add_Click({
    if ($previewTimer.IsEnabled) { return }
    $load.IsEnabled = $false
    $preview.Text = 'Loading...'
    $previewTimer.Start()
})
$previewTimer.Add_Tick({
    $previewTimer.Stop()
    $preview.Text = 'Preview ready'
    $load.IsEnabled = $true
})
$shop.Add_Closed({ $previewTimer.Stop() })
$dragSource.Add_PreviewMouseLeftButtonDown({
    param($sender, $eventArgs)
    $state.DragStart = $eventArgs.GetPosition($sender)
})
$dragSource.Add_PreviewMouseLeftButtonUp({ $state.DragStart = $null })
$dragSource.Add_PreviewMouseMove({
    param($sender, $eventArgs)
    if ($eventArgs.LeftButton -ne 'Pressed') { $state.DragStart = $null }
    if ($null -eq $state.DragStart) { return }
    $at = $eventArgs.GetPosition($sender)
    if ([math]::Abs($at.X - $state.DragStart.X) -lt [Windows.SystemParameters]::MinimumHorizontalDragDistance -and
        [math]::Abs($at.Y - $state.DragStart.Y) -lt [Windows.SystemParameters]::MinimumVerticalDragDistance) { return }
    $state.DragStart = $null
    $state.Dragging = $true
    try {
        $data = [Windows.DataObject]::new($dragFormat, 'sample-order', $false)
        [Windows.DragDrop]::DoDragDrop($sender, $data, [Windows.DragDropEffects]::Copy) > $null
    } finally {
        $state.Dragging = $false
    }
})
$dropTarget.Add_DragOver({
    param($sender, $eventArgs)
    $eventArgs.Effects = if (Test-SampleOrderDrag $eventArgs.Data) {
        [Windows.DragDropEffects]::Copy
    } else {
        [Windows.DragDropEffects]::None
    }
    $eventArgs.Handled = $true
})
$dropTarget.Add_Drop({
    param($sender, $eventArgs)
    $eventArgs.Effects = Receive-SampleOrder $eventArgs.Data
    $eventArgs.Handled = $true
})

if ($SelfTest) {
    function Check($actual, $expected) {
        if ($actual -cne $expected) { throw "Expected '$expected', got '$actual'." }
    }

    Check $status.Text 'No order'
    $menuClick = [Windows.RoutedEventArgs]::new([Windows.Controls.MenuItem]::ClickEvent)
    $reset.RaiseEvent($menuClick)
    Check $status.Text 'No order'
    Check (Get-Order) $null
    Check $status.Text 'Enter a name'
    $name.Text = 'Ada'
    $size.SelectedIndex = 1
    $order = Get-Order
    $dialog = New-Confirmation $order
    $panel = $dialog.Content
    Check $dialog.Title 'Confirm order'
    Check $panel.Children[0].Text 'Large for Ada'
    $click = [Windows.RoutedEventArgs]::new([Windows.Controls.Primitives.ButtonBase]::ClickEvent)
    $panel.Children[2].RaiseEvent($click)
    Check $status.Text 'Enter a name'
    $dialog = New-Confirmation $order
    $dialog.Content.Children[1].RaiseEvent($click)
    Check $status.Text 'Large for Ada'
    Show-Details
    Check $state.DetailWindow.Title 'Order details'
    Check $state.DetailText.Text 'Large for Ada'
    $reset.RaiseEvent($menuClick)
    Check $status.Text 'No order'
    Check $state.DetailText.Text 'No order'
    Check $name.Text 'Ada'
    Check $size.SelectedIndex 1
    Check $items.Items.Count 60
    $items.SelectedIndex = 59
    Check $status.Text 'Selected Item 60'
    Check $state.DetailText.Text 'Selected Item 60'
    $sample = [Windows.DataObject]::new($dragFormat, 'sample-order', $false)
    Check (Receive-SampleOrder $sample) ([Windows.DragDropEffects]::None)
    $state.Dragging = $true
    Check (Receive-SampleOrder ([Windows.DataObject]::new())) ([Windows.DragDropEffects]::None)
    $other = [Windows.DataObject]::new($dragFormat, 'other-order', $false)
    Check (Receive-SampleOrder $other) ([Windows.DragDropEffects]::None)
    Check $status.Text 'Selected Item 60'
    Check (Receive-SampleOrder $sample) ([Windows.DragDropEffects]::Copy)
    Check $status.Text 'Sample order dropped'
    Check $state.DetailText.Text 'Sample order dropped'
    $state.Dragging = $false
    Check $preview.Text ''
    $load.RaiseEvent($click)
    Check $preview.Text 'Loading...'
    Check $load.IsEnabled $false
    Check $previewTimer.IsEnabled $true
    $frame = [Windows.Threading.DispatcherFrame]::new()
    $limit = [Windows.Threading.DispatcherTimer]::new()
    $limit.Interval = [TimeSpan]::FromSeconds(5)
    $limit.Add_Tick({ $frame.Continue = $false })
    $previewTimer.Add_Tick({ $frame.Continue = $false })
    $limit.Start()
    try {
        [Windows.Threading.Dispatcher]::PushFrame($frame)
    } finally {
        $limit.Stop()
    }
    Check $preview.Text 'Preview ready'
    Check $load.IsEnabled $true
    Check $previewTimer.IsEnabled $false
    Check $status.Text 'Sample order dropped'
    Check $state.DetailText.Text 'Sample order dropped'
    $load.RaiseEvent($click)
    Check $previewTimer.IsEnabled $true
    $state.DetailWindow.Close()
    Check $state.DetailWindow $null
    $shop.Close()
    Check $previewTimer.IsEnabled $false
    'Windows Shop fixture: OK'
} else {
    $shop.ShowDialog() > $null
}

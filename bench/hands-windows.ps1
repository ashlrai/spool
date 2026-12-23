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
$state = @{ DetailWindow = $null; DetailText = $null }

function New-Text([string]$text) {
    $label = [Windows.Controls.TextBlock]::new()
    $label.Text = $text
    $label
}

function Set-ShopStatus([string]$text) {
    $status.Text = $text
    if ($null -ne $state.DetailText) { $state.DetailText.Text = $text }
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

if ($SelfTest) {
    function Check($actual, $expected) {
        if ($actual -cne $expected) { throw "Expected '$expected', got '$actual'." }
    }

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
    Check $items.Items.Count 60
    $items.SelectedIndex = 59
    Check $status.Text 'Selected Item 60'
    Check $state.DetailText.Text 'Selected Item 60'
    $state.DetailWindow.Close()
    Check $state.DetailWindow $null
    $shop.Close()
    'Windows Shop fixture: OK'
} else {
    $shop.ShowDialog() > $null
}

# A window with the older kind of menu, which Windows itself draws and runs, for the tests of
# programs with windows.
Add-Type -AssemblyName System.Windows.Forms
$form = New-Object System.Windows.Forms.Form -Property @{ Text = 'Notes'; Width = 480; Height = 300 }
$said = New-Object System.Windows.Forms.Label -Property @{ Left = 10; Top = 20; Width = 400; Text = 'Welcome' }
$form.Controls.Add($said)

function Item($text, $does) {
    $item = New-Object System.Windows.Forms.MenuItem $text
    if ($does) { $item.add_Click($does) }
    $item
}

$recent = Item 'Re&cent'
foreach ($name in 'first.txt', 'second.txt') {
    [void]$recent.MenuItems.Add((Item $name { $said.Text = "Opened $($args[0].Text)" }))
}
$new = Item '&New' { $said.Text = 'New' }
$new.Shortcut = 'CtrlN'
$paste = Item '&Paste' { $said.Text = 'Pasted' }
$paste.Enabled = $false
$file = Item '&File'
$parts = $new, $paste, (Item '-'), $recent, (Item '-'), (Item 'E&xit' { $form.Close() })
$file.MenuItems.AddRange($parts)

# This one has no letter that opens it.
$tools = Item 'Tools'
[void]$tools.MenuItems.Add((Item 'Check' { $said.Text = 'Checked' }))

$help = Item '&Help'
[void]$help.MenuItems.Add((Item '&About' {
    $answer = [System.Windows.Forms.MessageBox]::Show($form, 'Argus', 'Who', 'OKCancel')
    $said.Text = "Answer: $answer"
}))

$form.Menu = New-Object System.Windows.Forms.MainMenu
$form.Menu.MenuItems.AddRange(@($file, $tools, $help))
# These have tabs and buttons that are no windows themselves.
$bar = New-Object System.Windows.Forms.ToolBar
foreach ($name in 'Bold', 'Large') {
    [void]$bar.Buttons.Add((New-Object System.Windows.Forms.ToolBarButton $name))
}
$bar.add_ButtonClick({ $said.Text = "Made it $($args[1].Button.Text)" })
$tabs = New-Object System.Windows.Forms.TabControl -Property @{ Left = 10; Top = 90; Width = 200; Height = 90 }
foreach ($name in 'Words', 'Pictures') {
    $page = New-Object System.Windows.Forms.TabPage $name
    $page.Controls.Add((New-Object System.Windows.Forms.Label -Property @{ Text = "All $($name.ToLower())" }))
    $tabs.TabPages.Add($page)
}
$list = New-Object System.Windows.Forms.ListView -Property @{ Left = 220; Top = 90; Width = 110; Height = 90; View = 'List' }
foreach ($name in 'Milk', 'Bread') { [void]$list.Items.Add($name) }
$list.add_SelectedIndexChanged({ foreach ($item in $list.SelectedItems) { $said.Text = "Chose $($item.Text)" } })
$tree = New-Object System.Windows.Forms.TreeView -Property @{ Left = 340; Top = 90; Width = 110; Height = 90 }
[void]$tree.Nodes.Add('Trees').Nodes.Add('Oak')
$tree.add_AfterSelect({ $said.Text = "Looked at $($args[1].Node.Text)" })
$link = New-Object System.Windows.Forms.LinkLabel -Property @{ Left = 10; Top = 185; Width = 200; Text = 'More about it' }
$link.add_LinkClicked({ $said.Text = 'There is more' })
$form.Controls.AddRange(@($bar, $tabs, $list, $tree, $link))
$said.Top = 60
[void]$form.ShowDialog()

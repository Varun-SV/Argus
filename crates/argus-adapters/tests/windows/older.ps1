# A window with the older kind of menu, which Windows itself draws and runs, for the tests of
# programs with windows.
Add-Type -AssemblyName System.Windows.Forms
$form = New-Object System.Windows.Forms.Form -Property @{ Text = 'Notes'; Width = 480; Height = 260 }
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
[void]$form.ShowDialog()

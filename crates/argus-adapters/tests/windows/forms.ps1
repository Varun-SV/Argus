# A window that is made with Windows Forms, for the tests of programs with windows.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()
$form = New-Object System.Windows.Forms.Form -Property @{ Text = 'Shop'; Width = 560; Height = 420 }

function Add($kind, $left, $top, $properties) {
    $control = New-Object "System.Windows.Forms.$kind" -Property $properties
    $control.Left = $left
    $control.Top = $top
    $form.Controls.Add($control)
    $control
}

$menu = New-Object System.Windows.Forms.MenuStrip
$file = New-Object System.Windows.Forms.ToolStripMenuItem 'File'
$exit = New-Object System.Windows.Forms.ToolStripMenuItem 'Exit'
$exit.add_Click({ $form.Close() })
[void]$file.DropDownItems.Add($exit)
$empty = New-Object System.Windows.Forms.ToolStripMenuItem 'Empty'
$empty.add_Click({
    $answer = [System.Windows.Forms.MessageBox]::Show($form, 'Empty the basket?', 'Question', 'YesNo')
    $said.Text = "Emptied: $answer"
})
[void]$file.DropDownItems.Add($empty)
[void]$menu.Items.Add($file)
$form.Controls.Add($menu)

[void](Add Label 10 40 @{ Text = 'Name'; Width = 80 })
$name = Add TextBox 100 40 @{ Name = 'customer'; Width = 200 }
[void](Add Label 10 70 @{ Text = 'Word'; Width = 80 })
$word = Add TextBox 100 70 @{ UseSystemPasswordChar = $true; Width = 200 }
$agree = Add CheckBox 100 100 @{ Text = 'I agree'; Width = 200 }
[void](Add Label 10 130 @{ Text = 'Size'; Width = 80 })
$size = Add ComboBox 100 130 @{ DropDownStyle = 'DropDownList'; Width = 200 }
[void]$size.Items.AddRange(@('Small', 'Large'))
$fast = Add RadioButton 320 100 @{ Text = 'Fast'; Width = 80 }
$slow = Add RadioButton 420 100 @{ Text = 'Slow'; Width = 80 }
$notes = Add TextBox 100 160 @{ Multiline = $true; Width = 200; Height = 50; AccessibleName = 'Notes' }
$log = Add TextBox 320 160 @{ ReadOnly = $true; Width = 200; AccessibleName = 'Log'; Text = 'nothing yet' }
$said = Add Label 10 220 @{ Width = 500; Text = 'Welcome' }

$save = Add Button 10 250 @{ Text = 'Save' }
$save.add_Click({
    $said.Text = "Saved $($name.Text), $($word.Text.Length), $($agree.Checked), $($size.Text), $($slow.Checked)"
    $log.Text = $notes.Text
})
$ask = Add Button 100 250 @{ Text = 'Ask' }
$ask.add_Click({
    $answer = [System.Windows.Forms.MessageBox]::Show($form, 'Delete all?', 'Question', 'YesNo')
    $said.Text = "Answer: $answer"
})
$open = Add Button 190 250 @{ Text = 'Open a file' }
$open.add_Click({ [void](New-Object System.Windows.Forms.OpenFileDialog).ShowDialog($form) })
$off = Add Button 280 250 @{ Text = 'Not now'; Enabled = $false }
$other = Add Button 370 250 @{ Text = 'Another window' }
$other.add_Click({
    $second = New-Object System.Windows.Forms.Form -Property @{ Text = 'Basket'; Width = 300; Height = 200 }
    $second.Controls.Add((New-Object System.Windows.Forms.Label -Property @{ Text = 'It is empty' }))
    $second.Show()
})
[void]$form.ShowDialog()

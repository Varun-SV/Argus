# A window that is made with Windows Presentation Foundation, for the tests of programs with
# windows.
Add-Type -AssemblyName PresentationFramework
[xml]$page = @'
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
        xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
        Title="Garden" Width="560" Height="420">
  <DockPanel>
    <Menu DockPanel.Dock="Top">
      <MenuItem Header="Plants"><MenuItem x:Name="water" Header="Water all"/></MenuItem>
    </Menu>
    <TabControl x:Name="tabs">
      <TabItem Header="Beds">
        <StackPanel>
          <TextBox x:Name="plant"/>
          <PasswordBox x:Name="secret"/>
          <ComboBox x:Name="color" AutomationProperties.Name="Color">
            <ComboBoxItem Content="Red"/><ComboBoxItem Content="Blue"/>
          </ComboBox>
          <ListBox x:Name="beds" Height="80">
            <ListBoxItem><StackPanel Orientation="Horizontal">
              <TextBlock Text="Roses"/><Button Content="Cut"/></StackPanel></ListBoxItem>
            <ListBoxItem><StackPanel Orientation="Horizontal">
              <TextBlock Text="Tulips"/><Button x:Name="tulips" Content="Cut"/></StackPanel></ListBoxItem>
          </ListBox>
          <TreeView x:Name="tree" Height="80"><TreeViewItem Header="Trees">
            <TreeViewItem Header="Oak"/></TreeViewItem></TreeView>
          <TextBlock x:Name="said" Text="Nothing grows yet"/>
        </StackPanel>
      </TabItem>
      <TabItem Header="Tools"><CheckBox x:Name="spade" Content="Spade" IsThreeState="True"/></TabItem>
    </TabControl>
  </DockPanel>
</Window>
'@
$window = [Windows.Markup.XamlReader]::Load((New-Object System.Xml.XmlNodeReader $page))
$said = $window.FindName('said')
$window.FindName('water').add_Click({ $said.Text = "Watered " + $window.FindName('plant').Text })
$window.FindName('tulips').add_Click({ $said.Text = 'No tulips any more' })
[void]$window.ShowDialog()

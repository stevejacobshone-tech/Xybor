$ErrorActionPreference = 'Stop'

$window = $null
$script:busy = $false
$script:state = 'idle'
$script:proc = $null
$script:timer = $null

try {
    Add-Type -AssemblyName PresentationFramework
    Add-Type -AssemblyName PresentationCore
    Add-Type -AssemblyName WindowsBase
    Add-Type -AssemblyName System.Drawing

    $xaml = @'
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
        xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
        Title="Xybor Setup" Width="600" Height="540" WindowStyle="None" AllowsTransparency="True"
        Background="Transparent" WindowStartupLocation="CenterScreen" ResizeMode="NoResize"
        ShowInTaskbar="True" FontFamily="Segoe UI" TextOptions.TextFormattingMode="Display">
  <Window.Resources>
    <Style x:Key="PrimaryButton" TargetType="Button">
      <Setter Property="Background" Value="#FF2BE4EA"/>
      <Setter Property="Foreground" Value="#FF071014"/>
      <Setter Property="FontSize" Value="13"/>
      <Setter Property="FontWeight" Value="SemiBold"/>
      <Setter Property="Padding" Value="22,11"/>
      <Setter Property="Cursor" Value="Hand"/>
      <Setter Property="Template">
        <Setter.Value>
          <ControlTemplate TargetType="Button">
            <Border x:Name="Bd" Background="{TemplateBinding Background}" CornerRadius="18" Padding="{TemplateBinding Padding}">
              <ContentPresenter HorizontalAlignment="Center" VerticalAlignment="Center"/>
            </Border>
            <ControlTemplate.Triggers>
              <Trigger Property="IsMouseOver" Value="True"><Setter TargetName="Bd" Property="Background" Value="#FF67EEF2"/></Trigger>
              <Trigger Property="IsPressed" Value="True"><Setter TargetName="Bd" Property="Background" Value="#FF1BBFC4"/></Trigger>
              <Trigger Property="IsEnabled" Value="False"><Setter TargetName="Bd" Property="Opacity" Value="0.45"/></Trigger>
            </ControlTemplate.Triggers>
          </ControlTemplate>
        </Setter.Value>
      </Setter>
    </Style>
    <Style x:Key="SecondaryButton" TargetType="Button">
      <Setter Property="Background" Value="#14FFFFFF"/>
      <Setter Property="Foreground" Value="#FFE4E7EE"/>
      <Setter Property="FontSize" Value="13"/>
      <Setter Property="FontWeight" Value="SemiBold"/>
      <Setter Property="Padding" Value="18,11"/>
      <Setter Property="Cursor" Value="Hand"/>
      <Setter Property="Template">
        <Setter.Value>
          <ControlTemplate TargetType="Button">
            <Border x:Name="Bd" Background="{TemplateBinding Background}" BorderBrush="#1FFFFFFF" BorderThickness="1" CornerRadius="18" Padding="{TemplateBinding Padding}">
              <ContentPresenter HorizontalAlignment="Center" VerticalAlignment="Center"/>
            </Border>
            <ControlTemplate.Triggers>
              <Trigger Property="IsMouseOver" Value="True"><Setter TargetName="Bd" Property="Background" Value="#22FFFFFF"/></Trigger>
              <Trigger Property="IsPressed" Value="True"><Setter TargetName="Bd" Property="Background" Value="#0DFFFFFF"/></Trigger>
            </ControlTemplate.Triggers>
          </ControlTemplate>
        </Setter.Value>
      </Setter>
    </Style>
    <Style x:Key="CloseButton" TargetType="Button">
      <Setter Property="Width" Value="30"/>
      <Setter Property="Height" Value="30"/>
      <Setter Property="Foreground" Value="#FF8E95A5"/>
      <Setter Property="Background" Value="Transparent"/>
      <Setter Property="FontSize" Value="12"/>
      <Setter Property="Cursor" Value="Hand"/>
      <Setter Property="Template">
        <Setter.Value>
          <ControlTemplate TargetType="Button">
            <Border x:Name="Bd" Background="{TemplateBinding Background}" CornerRadius="15">
              <ContentPresenter HorizontalAlignment="Center" VerticalAlignment="Center"/>
            </Border>
            <ControlTemplate.Triggers>
              <Trigger Property="IsMouseOver" Value="True">
                <Setter TargetName="Bd" Property="Background" Value="#1AFFFFFF"/>
                <Setter Property="Foreground" Value="#FFF4F5F7"/>
              </Trigger>
              <Trigger Property="IsPressed" Value="True"><Setter TargetName="Bd" Property="Background" Value="#0DFFFFFF"/></Trigger>
            </ControlTemplate.Triggers>
          </ControlTemplate>
        </Setter.Value>
      </Setter>
    </Style>
  </Window.Resources>
  <Border x:Name="Root" Margin="18" CornerRadius="22" BorderThickness="1">
    <Border.Background>
      <LinearGradientBrush StartPoint="0,0" EndPoint="1,1">
        <GradientStop Color="#FF1B1D26" Offset="0"/>
        <GradientStop Color="#FF111219" Offset="0.55"/>
        <GradientStop Color="#FF0A0B0F" Offset="1"/>
      </LinearGradientBrush>
    </Border.Background>
    <Border.BorderBrush>
      <LinearGradientBrush StartPoint="0,0" EndPoint="0,1">
        <GradientStop Color="#44FFFFFF" Offset="0"/>
        <GradientStop Color="#12FFFFFF" Offset="1"/>
      </LinearGradientBrush>
    </Border.BorderBrush>
    <Border.Effect>
      <DropShadowEffect BlurRadius="30" ShadowDepth="0" Opacity="0.58" Color="#FF000000"/>
    </Border.Effect>
    <Grid>
      <Grid.RowDefinitions>
        <RowDefinition Height="76"/>
        <RowDefinition Height="*"/>
        <RowDefinition Height="76"/>
      </Grid.RowDefinitions>
      <Border x:Name="DragArea" Grid.Row="0" Background="Transparent" Margin="26,18,18,0">
        <Grid>
          <StackPanel Orientation="Horizontal" VerticalAlignment="Center">
            <Border Width="52" Height="18" CornerRadius="9" Background="#FF050609" BorderBrush="#26FFFFFF" BorderThickness="1" VerticalAlignment="Center">
              <Ellipse Width="6" Height="6" Fill="#FF2BE4EA" HorizontalAlignment="Right" VerticalAlignment="Center" Margin="0,0,6,0"/>
            </Border>
            <TextBlock Text="Xybor" Foreground="#FFF4F5F7" FontSize="19" FontWeight="SemiBold" Margin="10,0,0,0" VerticalAlignment="Center"/>
            <TextBlock Text="Setup" Foreground="#FF8E95A5" FontSize="13" Margin="6,3,0,0" VerticalAlignment="Center"/>
          </StackPanel>
          <Button x:Name="CloseButton" Content="&#x2715;" Style="{StaticResource CloseButton}" HorizontalAlignment="Right" VerticalAlignment="Top"/>
        </Grid>
      </Border>
      <Grid Grid.Row="1" Margin="26,2,26,0">
        <StackPanel x:Name="MainPanel">
          <TextBlock Text="Set up Xybor" Foreground="#FFF4F5F7" FontSize="26" FontWeight="SemiBold"/>
          <TextBlock Text="Dynamic island, synced lyrics, glass dock and quick controls - one click and it is ready." Foreground="#FF9CA3B3" FontSize="13" TextWrapping="Wrap" Margin="0,8,0,0"/>
          <Border Background="#12FFFFFF" BorderBrush="#18FFFFFF" BorderThickness="1" CornerRadius="14" Margin="0,18,0,0" Padding="18,14">
            <StackPanel>
              <TextBlock Text="What you get" Foreground="#FFE8EAEE" FontSize="12.5" FontWeight="SemiBold" Margin="0,0,0,10"/>
              <Grid Margin="0,0,0,7">
                <Grid.ColumnDefinitions><ColumnDefinition Width="18"/><ColumnDefinition Width="*"/></Grid.ColumnDefinitions>
                <Ellipse Width="6" Height="6" Fill="#FF2BE4EA" VerticalAlignment="Center"/>
                <TextBlock Grid.Column="1" Text="Dock with Start and your pinned apps" Foreground="#FFCFD3DC" FontSize="12.5"/>
              </Grid>
              <Grid Margin="0,0,0,7">
                <Grid.ColumnDefinitions><ColumnDefinition Width="18"/><ColumnDefinition Width="*"/></Grid.ColumnDefinitions>
                <Ellipse Width="6" Height="6" Fill="#FF2BE4EA" VerticalAlignment="Center"/>
                <TextBlock Grid.Column="1" Text="Synced lyrics on the closed island, word by word" Foreground="#FFCFD3DC" FontSize="12.5"/>
              </Grid>
              <Grid Margin="0,0,0,7">
                <Grid.ColumnDefinitions><ColumnDefinition Width="18"/><ColumnDefinition Width="*"/></Grid.ColumnDefinitions>
                <Ellipse Width="6" Height="6" Fill="#FF2BE4EA" VerticalAlignment="Center"/>
                <TextBlock Grid.Column="1" Text="Notifications, calendar, quick controls and search" Foreground="#FFCFD3DC" FontSize="12.5"/>
              </Grid>
              <Grid>
                <Grid.ColumnDefinitions><ColumnDefinition Width="18"/><ColumnDefinition Width="*"/></Grid.ColumnDefinitions>
                <Ellipse Width="6" Height="6" Fill="#FF2BE4EA" VerticalAlignment="Center"/>
                <TextBlock Grid.Column="1" Text="Your existing settings are kept when updating" Foreground="#FFCFD3DC" FontSize="12.5"/>
              </Grid>
            </StackPanel>
          </Border>
          <TextBlock Text="INSTALL LOCATION" Foreground="#FF7D8494" FontSize="10.5" FontWeight="SemiBold" Margin="2,16,0,0"/>
          <Border Background="#0CFFFFFF" BorderBrush="#14FFFFFF" BorderThickness="1" CornerRadius="9" Margin="0,7,0,0" Padding="11,8">
            <TextBlock x:Name="PathText" Foreground="#FFB9C0CE" FontFamily="Consolas" FontSize="11.5" TextTrimming="CharacterEllipsis"/>
          </Border>
        </StackPanel>
        <StackPanel x:Name="BusyPanel" Visibility="Collapsed" VerticalAlignment="Center">
          <TextBlock Text="Installing Xybor" Foreground="#FFF4F5F7" FontSize="24" FontWeight="SemiBold" HorizontalAlignment="Center"/>
          <TextBlock Text="Setting up the app, dock helper and notifications." Foreground="#FF9CA3B3" FontSize="13" HorizontalAlignment="Center" Margin="0,10,0,0"/>
          <ProgressBar IsIndeterminate="True" Height="5" Margin="24,30,24,0" Foreground="#FF2BE4EA" Background="#22FFFFFF" BorderThickness="0"/>
        </StackPanel>
        <StackPanel x:Name="DonePanel" Visibility="Collapsed" VerticalAlignment="Center">
          <Border Width="54" Height="54" CornerRadius="27" Background="#222BE4EA" BorderBrush="#552BE4EA" BorderThickness="1" HorizontalAlignment="Center" Margin="0,0,0,16">
            <TextBlock x:Name="DoneIcon" Text="&#x2713;" Foreground="#FF2BE4EA" FontSize="22" FontWeight="Bold" HorizontalAlignment="Center" VerticalAlignment="Center"/>
          </Border>
          <TextBlock x:Name="DoneTitle" Text="Xybor is ready" Foreground="#FFF4F5F7" FontSize="24" FontWeight="SemiBold" HorizontalAlignment="Center"/>
          <TextBlock x:Name="DoneText" Text="The island is running now. Your existing settings were kept." Foreground="#FF9CA3B3" FontSize="13" TextAlignment="Center" TextWrapping="Wrap" Margin="24,10,24,0"/>
        </StackPanel>
      </Grid>
      <Grid x:Name="Footer" Grid.Row="2" Margin="26,12,26,20">
        <TextBlock Text="Per-user install - no admin needed" Foreground="#FF6F7685" FontSize="11.5" VerticalAlignment="Center"/>
        <StackPanel Orientation="Horizontal" HorizontalAlignment="Right" VerticalAlignment="Center">
          <Button x:Name="CancelButton" Content="Cancel" Style="{StaticResource SecondaryButton}"/>
          <Button x:Name="InstallButton" Content="Install Xybor" Style="{StaticResource PrimaryButton}" Margin="10,0,0,0"/>
        </StackPanel>
      </Grid>
    </Grid>
  </Border>
</Window>
'@

    $window = [Windows.Markup.XamlReader]::Parse($xaml)
    $script:window = $window
    $window.FindName('PathText').Text = Join-Path $env:LOCALAPPDATA 'Programs\Xybor\Xybor'

    try {
        $ico = [System.Drawing.Icon]::ExtractAssociatedIcon($env:XYBOR_SETUP_EXE)
        if ($ico) {
            $window.Icon = [System.Windows.Interop.Imaging]::CreateBitmapSourceFromHIcon($ico.Handle, [System.Windows.Int32Rect]::Empty, [System.Windows.Media.Imaging.BitmapSizeOptions]::FromEmptyOptions())
        }
    } catch { }

    $window.FindName('DragArea').Add_MouseLeftButtonDown({
        try { $script:window.DragMove() } catch { }
    })
    $window.FindName('CloseButton').Add_Click({
        if (-not $script:busy) { $script:window.Close() }
    })
    $window.FindName('CancelButton').Add_Click({
        if (-not $script:busy) { $script:window.Close() }
    })
    $window.Add_Closing({
        param($sender, $e)
        if ($script:busy) { $e.Cancel = $true }
    })

    $showResult = {
        param([bool]$ok, [string]$detail)
        $w = $script:window
        $script:busy = $false
        $script:state = 'done'
        $w.FindName('BusyPanel').Visibility = 'Collapsed'
        $w.FindName('DonePanel').Visibility = 'Visible'
        if ($ok) {
            $w.FindName('DoneIcon').Text = [string][char]0x2713
            $w.FindName('DoneTitle').Text = 'Xybor is ready'
            $w.FindName('DoneText').Text = 'The island is running now. Your existing settings were kept.'
        } else {
            $w.FindName('DoneIcon').Text = '!'
            $w.FindName('DoneTitle').Text = "Setup didn't finish"
            $w.FindName('DoneText').Text = 'Run Xybor-Setup again, or check setup-error.txt in the Xybor data folder.'
            if ($detail) { $w.FindName('DoneText').Text = $detail }
        }
        $w.FindName('Footer').Visibility = 'Visible'
        $w.FindName('CancelButton').Visibility = 'Collapsed'
        $btn = $w.FindName('InstallButton')
        $btn.Content = 'Close'
        $btn.IsEnabled = $true
    }

    $window.FindName('InstallButton').Add_Click({
        if ($script:busy) { return }
        if ($script:state -eq 'done') { $script:window.Close(); return }
        $w = $script:window
        $w.FindName('MainPanel').Visibility = 'Collapsed'
        $w.FindName('DonePanel').Visibility = 'Collapsed'
        $w.FindName('BusyPanel').Visibility = 'Visible'
        $w.FindName('Footer').Visibility = 'Collapsed'
        $script:busy = $true
        try {
            $psi = New-Object System.Diagnostics.ProcessStartInfo
            $psi.FileName = $env:XYBOR_SETUP_EXE
            $psi.Arguments = '--silent'
            $psi.UseShellExecute = $false
            $psi.CreateNoWindow = $true
            $script:proc = [System.Diagnostics.Process]::Start($psi)
            $script:timer = New-Object System.Windows.Threading.DispatcherTimer
            $script:timer.Interval = [TimeSpan]::FromMilliseconds(150)
            $script:timer.Add_Tick({
                if ($script:proc.HasExited) {
                    $script:timer.Stop()
                    $ok = ($script:proc.ExitCode -eq 0)
                    & $script:showResult $ok ''
                }
            })
            $script:timer.Start()
        } catch {
            & $script:showResult $false ("Setup couldn't start: " + $_.Exception.Message)
        }
    })
    $script:showResult = $showResult

    $window.ShowDialog() | Out-Null
} catch {
    try {
        Add-Type -AssemblyName PresentationFramework
        [System.Windows.MessageBox]::Show("Xybor Setup couldn't open: " + $_.Exception.Message, 'Xybor Setup', 'OK', 'Error') | Out-Null
    } catch { }
    exit 1
}

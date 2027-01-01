# This test installs a published application. Run only on disposable hosted runners.
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_OS -ne 'Windows' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Requires a GitHub-hosted Windows runner'
}
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--force-renderer-accessibility'
$exe = "$env:LOCALAPPDATA\Burmalda AI Code\burmalda-ai-code.exe"
if (Test-Path $exe) { throw 'Expected a clean profile' }
$setup = Start-Process .\previous.exe -ArgumentList '/S' -PassThru -Wait
if ($setup.ExitCode -or (Get-Item $exe).VersionInfo.ProductVersion -ne $env:FROM_VERSION) { throw 'Installation failed' }
Write-Host "Installed $env:FROM_VERSION"

function Find-Control($name, $button = $false) {
    $deadline = [datetime]::UtcNow.AddSeconds(45)
    do {
        $app.Refresh()
        if ($app.HasExited) { throw 'Application closed unexpectedly' }
        # Windows PowerShell treats even IntPtr.Zero as true while the window is starting.
        $handle = $app.MainWindowHandle
        if ($handle -ne [IntPtr]::Zero) {
            $window = [Windows.Automation.AutomationElement]::FromHandle($handle)
            $elements = $window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
            $found = $elements | Where-Object {
                $_.Current.Name -like $name -and (!$button -or ($_.Current.IsEnabled -and $_.Current.ControlType.ProgrammaticName -eq 'ControlType.Button'))
            } | Select-Object -First 1
            if ($found) { return $found }
        }
        $null = $app.WaitForExit(300)
    } until ([datetime]::UtcNow -gt $deadline)
    $elements | ForEach-Object { Write-Host $_.Current.Name }
    throw "Missing control: $name"
}
function Click-Button($name) {
    $control = Find-Control $name $true
    $control.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    Write-Host "Clicked: $name"
}

$app = Start-Process $exe -PassThru
$null = Find-Control "Доступна версия $env:EXPECTED_VERSION"
Click-Button 'Позже'
Click-Button 'Настройки*'
Click-Button 'Проверить обновления'
$null = Find-Control "Доступна версия $env:EXPECTED_VERSION"
Click-Button 'Обновить'
if (!$app.WaitForExit(120000)) {
    $null = Find-Control 'Ошибка обновления'
    throw 'Installer did not take over'
}
$deadline = [datetime]::UtcNow.AddSeconds(90)
do {
    $app = Get-Process burmalda-ai-code -ErrorAction SilentlyContinue | Where-Object Path -eq $exe | Select-Object -First 1
    if ($app) { break }
    Start-Sleep -Milliseconds 500
} until ([datetime]::UtcNow -gt $deadline)
if (!$app -or (Get-Item $exe).VersionInfo.ProductVersion -ne $env:EXPECTED_VERSION) { throw 'Restart or version check failed' }
& .\.github\scripts\test-cli-install.ps1 -VerifyUpgradeVersion $env:EXPECTED_VERSION
$null = Find-Control 'Подключите ChatGPT'
Click-Button 'Настройки*'
# Chromium can expose the product name and dynamic version as separate text nodes.
$null = Find-Control "*$env:EXPECTED_VERSION"
Click-Button 'Проверить обновления'
$null = Find-Control "Установлена последняя версия: $env:EXPECTED_VERSION"
Write-Host "Verified automatic restart and manual check on $env:EXPECTED_VERSION"
$null = $app.CloseMainWindow()

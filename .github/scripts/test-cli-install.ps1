# Run from the repository root on a disposable runner. The upgrade test uses
# only the read-only checks, also under Windows PowerShell 5.1.
param(
    [Parameter(Mandatory, ParameterSetName = 'Install')][string]$Installer,
    [Parameter(Mandatory, ParameterSetName = 'Install')][string]$Cli,
    [Parameter(Mandatory, ParameterSetName = 'Upgrade')][string]$VerifyUpgradeVersion
)

$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_OS -ne 'Windows' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Requires a GitHub-hosted Windows runner'
}

$installDir = "$env:LOCALAPPDATA\Burmalda AI Code"
$bin = "$installDir\bin"
$installedCli = "$bin\burmalda.exe"
$uninstaller = "$installDir\uninstall.exe"
$legacyDir = "$env:LOCALAPPDATA\Programs\Burmalda CLI"
$legacyCli = "$legacyDir\burmalda.exe"

function Get-RawPath {
    $environmentKey.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
}

function Assert-InstalledCli($version, $hash) {
    foreach ($file in @("$installDir\burmalda-ai-code.exe", $uninstaller, $installedCli)) {
        if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing $file" }
    }
    if ($hash -and (Get-FileHash -LiteralPath $installedCli).Hash -ne $hash) { throw 'Bundled CLI differs from standalone CLI' }
    $entries = (Get-RawPath) -split ';'
    if ($entries[0] -ne $bin -or @($entries -eq $bin).Count -ne 1) { throw 'Expected bin exactly once, first in HKCU Path' }

    # Do not inherit the build's PATH or run from a directory containing a build artifact.
    $cmd = [Diagnostics.ProcessStartInfo]::new($env:ComSpec, '/d /c where.exe burmalda && burmalda --version')
    $cmd.UseShellExecute = $false
    $cmd.RedirectStandardOutput = $true
    $cmd.WorkingDirectory = [Environment]::SystemDirectory
    $cmd.EnvironmentVariables['Path'] = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + $environmentKey.GetValue('Path')
    $process = [Diagnostics.Process]::Start($cmd)
    try {
        if (!$process.WaitForExit(15000)) { $process.Kill(); throw 'CLI version check timed out' }
        $lines = $process.StandardOutput.ReadToEnd().TrimEnd() -split '\r?\n'
        if ($process.ExitCode -or $lines[0] -ne $installedCli -or $lines[-1] -cne "burmalda $version") {
            throw "Unexpected command resolution or CLI version: $lines"
        }
    } finally {
        $process.Dispose()
    }
    Write-Host "Verified $installedCli via cmd: burmalda $version"
}

function Invoke-Nsis($file, $arguments) {
    $setup = Start-Process -FilePath $file -ArgumentList $arguments -PassThru -Wait
    if ($setup.ExitCode) { throw "$file $arguments failed: $($setup.ExitCode)" }
}

function Assert-TestPath($expected) {
    if ((Get-RawPath) -cne $expected -or $environmentKey.GetValueKind('Path') -ne 'ExpandString') {
        throw 'Unexpected raw HKCU Path or registry value type'
    }
    if ((Get-FileHash -LiteralPath $legacyCli).Hash -ne $legacyHash) { throw 'Separate CLI modified' }
}

$install = $PSCmdlet.ParameterSetName -eq 'Install'
$environmentKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $install)
$fixtureCreated = $false
try {
    if (!$install) {
        Assert-InstalledCli $VerifyUpgradeVersion
        return
    }

    if ((Test-Path -LiteralPath $installDir) -or (Test-Path -LiteralPath $legacyDir) -or
        (Test-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Burmalda AI Code')) {
        throw 'Expected a clean profile'
    }
    $installerFile = Get-Item -LiteralPath $Installer
    if ($installerFile.Extension -ne '.exe' -or $installerFile.PSIsContainer) { throw 'Expected an NSIS executable' }
    $cliHash = (Get-FileHash -LiteralPath $Cli -Algorithm SHA256).Hash
    $version = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).version
    $savedPath = Get-RawPath
    if ($null -ne $savedPath) { $savedKind = $environmentKey.GetValueKind('Path') }

    # A distinct executable exposes shadowing, overwrites and skipped updates.
    $null = New-Item -ItemType Directory -Path $legacyDir
    $fixtureCreated = $true
    Copy-Item -LiteralPath "$env:SystemRoot\System32\where.exe" -Destination $legacyCli
    $legacyHash = (Get-FileHash -LiteralPath $legacyCli).Hash
    # Exceed NSIS's default 1024-character string limit, keeping literal variables.
    $padding = (1..40 | ForEach-Object { "%LOCALAPPDATA%\Burmalda test\$_" }) -join ';'
    $testPath = "$legacyDir;$padding"
    $environmentKey.SetValue('Path', $testPath, [Microsoft.Win32.RegistryValueKind]::ExpandString)
    try {
        # Tauri only starts the GUI in silent mode if /R is passed.
        Invoke-Nsis $installerFile.FullName '/S'
        Assert-TestPath "$bin;$testPath"
        Assert-InstalledCli $version $cliHash

        Copy-Item -LiteralPath $legacyCli -Destination $installedCli -Force
        Invoke-Nsis $installerFile.FullName '/S /UPDATE'
        Assert-TestPath "$bin;$testPath"
        Assert-InstalledCli $version $cliHash
    } finally {
        if (Test-Path -LiteralPath $uninstaller) { Invoke-Nsis $uninstaller '/S' }
    }
    if ((Test-Path -LiteralPath $installedCli) -or (Test-Path -LiteralPath "$installDir\burmalda-ai-code.exe")) {
        throw 'Uninstall left installed executables behind'
    }
    Assert-TestPath $testPath

    # Never claim a matching entry that was configured by the user before setup.
    $preconfigured = "$bin;$testPath"
    $environmentKey.SetValue('Path', $preconfigured, [Microsoft.Win32.RegistryValueKind]::ExpandString)
    try {
        Invoke-Nsis $installerFile.FullName '/S'
        Assert-TestPath $preconfigured
        Assert-InstalledCli $version $cliHash
    } finally {
        if (Test-Path -LiteralPath $uninstaller) { Invoke-Nsis $uninstaller '/S' }
    }
    Assert-TestPath $preconfigured
    Write-Host 'Verified silent installation, update and uninstall'
} finally {
    if ($fixtureCreated) {
        if ($null -eq $savedPath) { $environmentKey.DeleteValue('Path', $false) }
        else { $environmentKey.SetValue('Path', $savedPath, $savedKind) }
        [IO.File]::Delete($legacyCli)
        if (Test-Path -LiteralPath $legacyDir) { [IO.Directory]::Delete($legacyDir) }
    }
    $environmentKey.Dispose()
}
